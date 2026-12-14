//! Realtime event stream: `GET /-/events/stream?topics=issue:1,mr:2,todos` (server-sent
//! events, session cookie only).
//!
//! Database triggers `NOTIFY bigit_events` with ids only, in the writing transaction, so
//! events are published on commit. One listener connection per server process feeds a hub
//! that fans events out to bounded per-connection queues; a slow client never blocks the
//! others: its overflow is dropped and it is told to `resync` (refetch everything).
//!
//! Authorization runs when a stream subscribes (targets the user cannot read are dropped
//! silently, exactly like targets that do not exist) and again for every event, in one
//! query per event for all subscribers, so a user who loses access stops receiving events
//! for that target. Sessions are re-validated periodically and streams have a maximum
//! lifetime; the browser's EventSource reconnects and re-authenticates.
//!
//! Page areas (`project:<id>[:<family>]`, `group:<id>[:<family>]`, `user:<id>`,
//! `instance:<family>`) tell every page that shows server state to refetch it. Their
//! triggers fire from every writer (server and worker), the listener coalesces bursts per
//! area over a short window, and receivers are checked against the same rules as the
//! read endpoints (`live_visible`), plus the gated item for confidential issues and merge
//! requests, AI tasks and private snippets (`live_gate`).
use crate::identity::{Authorized, Session};
use axum::{
    Extension, Router,
    extract::Query,
    http::{HeaderValue, StatusCode as Status, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use bigit_core::notifications::{self as rules, Area, Change, Channel, Gate, Scope, Topic};
use bigit_db::{PgPool, events as db};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{sync::mpsc, time::Instant};
use tokio_util::sync::CancellationToken;

pub fn register(router: Router) -> Router {
    bigit_server::notifications::event_stream(router, stream)
}

/// Caps and timings of the event stream.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Limits {
    pub per_user: usize,
    pub per_ip: usize,
    pub total: usize,
    /// Queued events per connection before it is marked lagging.
    pub buffer: usize,
    pub heartbeat: Duration,
    pub lifetime: Duration,
    pub session_check: Duration,
    /// Open streams per browser session (one per tab is the norm).
    pub per_session: usize,
    /// Streams a user may open per minute (topic changes reopen the stream).
    pub opens_per_minute: u32,
    /// Bursts of changes within this window reach a stream as one event per area.
    pub coalesce: Duration,
    /// Distinct changes held in one window; beyond it every stream is told to resync.
    pub pending: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            per_user: 10,
            per_ip: 50,
            total: 5000,
            buffer: 64,
            heartbeat: Duration::from_secs(20),
            lifetime: Duration::from_secs(30 * 60),
            session_check: Duration::from_secs(30),
            per_session: 8,
            opens_per_minute: 120,
            coalesce: Duration::from_millis(150),
            pending: 4096,
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Message {
    Update(Topic, Change),
    Resync,
}

struct Conn {
    user: i64,
    session: i64,
    ip: String,
    tx: mpsc::Sender<Message>,
    lagged: Arc<AtomicBool>,
    channels: Vec<Channel>,
}

#[derive(Default)]
struct Registry {
    next: u64,
    conns: HashMap<u64, Conn>,
    channels: HashMap<Channel, HashSet<u64>>,
    users: HashMap<i64, usize>,
    sessions: HashMap<i64, usize>,
    ips: HashMap<String, usize>,
    /// Stream opens per user in the current minute.
    opens: HashMap<i64, (Instant, u32)>,
    closed: bool,
}

impl Registry {
    fn remove(&mut self, id: u64) {
        let Some(conn) = self.conns.remove(&id) else {
            return;
        };
        for channel in &conn.channels {
            if let Some(set) = self.channels.get_mut(channel) {
                set.remove(&id);
                if set.is_empty() {
                    self.channels.remove(channel);
                }
            }
        }
        if let Some(n) = self.users.get_mut(&conn.user) {
            *n -= 1;
            if *n == 0 {
                self.users.remove(&conn.user);
            }
        }
        if let Some(n) = self.ips.get_mut(&conn.ip) {
            *n -= 1;
            if *n == 0 {
                self.ips.remove(&conn.ip);
            }
        }
        if let Some(n) = self.sessions.get_mut(&conn.session) {
            *n -= 1;
            if *n == 0 {
                self.sessions.remove(&conn.session);
            }
        }
    }

    /// Count one stream open of `user`; false beyond the per-minute budget.
    fn opened(&mut self, user: i64, budget: u32) -> bool {
        let now = Instant::now();
        // Forget finished windows now and then so the map stays small.
        if self.opens.len() > 10_000 {
            self.opens
                .retain(|_, (start, _)| now.duration_since(*start) < Duration::from_secs(60));
        }
        let (start, count) = self.opens.entry(user).or_insert((now, 0));
        if now.duration_since(*start) >= Duration::from_secs(60) {
            *start = now;
            *count = 0;
        }
        *count += 1;
        *count <= budget
    }

    fn unsubscribe(&mut self, id: u64, channel: Channel) {
        if let Some(conn) = self.conns.get_mut(&id) {
            conn.channels.retain(|c| *c != channel);
        }
        if let Some(set) = self.channels.get_mut(&channel) {
            set.remove(&id);
            if set.is_empty() {
                self.channels.remove(&channel);
            }
        }
    }
}

fn deliver(conn: &Conn, message: Message) {
    if let Err(mpsc::error::TrySendError::Full(_)) = conn.tx.try_send(message) {
        // Dropped: the client refetches everything once it catches up.
        conn.lagged.store(true, Ordering::Release);
    }
}

/// The most gated items one coalesced area event checks per receiver.
const MAX_GATES: usize = 1000;

/// Changes received during one coalescing window, distinct and in arrival order.
#[derive(Default)]
struct Window {
    payloads: Vec<String>,
    seen: HashSet<String>,
    due: Option<Instant>,
}

impl Window {
    fn open(&self) -> bool {
        self.due.is_some()
    }
    async fn due(&self) {
        if let Some(due) = self.due {
            tokio::time::sleep_until(due).await;
        }
    }
    /// False when the window overflowed: it is emptied and everyone must resync.
    fn add(&mut self, payload: String, limits: &Limits) -> bool {
        if self.seen.len() >= limits.pending {
            self.take();
            return false;
        }
        if self.seen.insert(payload.clone()) {
            self.payloads.push(payload);
        }
        self.due
            .get_or_insert_with(|| Instant::now() + limits.coalesce);
        true
    }
    fn take(&mut self) -> Vec<String> {
        self.seen.clear();
        self.due = None;
        std::mem::take(&mut self.payloads)
    }
}

pub(crate) struct Hub {
    pool: PgPool,
    limits: Limits,
    registry: Mutex<Registry>,
    stop: CancellationToken,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    TooMany,
    Closed,
}

impl Hub {
    pub(crate) fn new(pool: PgPool, limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            pool,
            limits,
            registry: Mutex::default(),
            stop: CancellationToken::new(),
        })
    }

    fn registry(&self) -> MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Run the shared listener (on its own pool) and the session sweeper until `close`.
    pub(crate) fn start(self: &Arc<Self>, listener: PgPool) {
        tokio::spawn(self.clone().listen(listener));
        tokio::spawn(self.clone().sweep_loop());
    }

    /// End every stream and stop the background tasks (graceful shutdown).
    pub(crate) fn close(&self) {
        self.stop.cancel();
        let mut r = self.registry();
        r.closed = true;
        let ids: Vec<u64> = r.conns.keys().copied().collect();
        for id in ids {
            r.remove(id);
        }
    }

    async fn listen(self: Arc<Self>, pool: PgPool) {
        let mut backoff = Duration::from_secs(1);
        let mut first = true;
        loop {
            let connected = tokio::select! {
                _ = self.stop.cancelled() => return,
                connected = db::Listener::connect(&pool) => connected,
            };
            match connected {
                Ok(mut listener) => {
                    backoff = Duration::from_secs(1);
                    if !first {
                        // Changes committed while nobody listened are unknown.
                        self.resync_all();
                    }
                    first = false;
                    let mut window = Window::default();
                    loop {
                        let next = tokio::select! {
                            _ = self.stop.cancelled() => return,
                            () = window.due(), if window.open() => None,
                            next = listener.next() => Some(next),
                        };
                        let Some(next) = next else {
                            let batch = window.take();
                            self.dispatch_all(&batch).await;
                            continue;
                        };
                        match next {
                            Ok(Some(payload)) => {
                                if !window.add(payload, &self.limits) {
                                    tracing::warn!("event burst too large, streams resync");
                                    self.resync_all();
                                }
                            }
                            Ok(None) => {
                                tracing::warn!("event listener reconnected");
                                window.take();
                                self.resync_all();
                            }
                            Err(_) => break,
                        }
                    }
                    tracing::warn!("event listener lost its connection");
                }
                Err(_) => tracing::warn!("event listener cannot connect"),
            }
            tokio::select! {
                _ = self.stop.cancelled() => return,
                _ = tokio::time::sleep(backoff) => {}
            }
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    }

    async fn sweep_loop(self: Arc<Self>) {
        let mut tick = tokio::time::interval(self.limits.session_check);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = self.stop.cancelled() => return,
                _ = tick.tick() => self.sweep().await,
            }
        }
    }

    /// Close streams whose session ended (sign-out, revocation, expiry, blocked account).
    pub(crate) async fn sweep(&self) {
        let sessions: Vec<i64> = {
            let r = self.registry();
            let mut s: Vec<i64> = r.conns.values().map(|c| c.session).collect();
            s.sort_unstable();
            s.dedup();
            s
        };
        if sessions.is_empty() {
            return;
        }
        let Ok(ended) = db::ended_sessions(&self.pool, &sessions).await else {
            tracing::warn!("event stream session check failed");
            return;
        };
        if ended.is_empty() {
            return;
        }
        let mut r = self.registry();
        let ids: Vec<u64> = r
            .conns
            .iter()
            .filter(|(_, c)| ended.contains(&c.session))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            r.remove(id);
        }
    }

    fn resync_all(&self) {
        let r = self.registry();
        for conn in r.conns.values() {
            deliver(conn, Message::Resync);
        }
    }

    /// Route one `NOTIFY` payload to the streams allowed to see it (the listener
    /// routes coalesced batches through `dispatch_all`).
    #[cfg(test)]
    pub(crate) async fn dispatch(&self, payload: &str) {
        self.dispatch_all(&[payload.to_owned()]).await;
    }

    /// Route a coalesced batch: item events one by one, area events once per area with
    /// their gates united (an ungated change of the area makes the whole batch ungated).
    pub(crate) async fn dispatch_all(&self, payloads: &[String]) {
        let mut areas: Vec<(Area, Option<Vec<Gate>>)> = Vec::new();
        for payload in payloads {
            let Some((area, gate)) = rules::area_change(payload) else {
                self.dispatch_item(payload).await;
                continue;
            };
            match areas.iter_mut().find(|(a, _)| *a == area) {
                None => areas.push((area, gate.map(|g| vec![g]))),
                Some((_, gates)) => match (gates.as_mut(), gate) {
                    (Some(list), Some(gate)) => {
                        if !list.contains(&gate) && list.len() < MAX_GATES {
                            list.push(gate);
                        }
                    }
                    _ => *gates = None,
                },
            }
        }
        for (area, gates) in areas {
            self.dispatch_area(area, gates.as_deref()).await;
        }
    }

    async fn dispatch_area(&self, area: Area, gates: Option<&[Gate]>) {
        let channel = Channel::Area(area);
        let message = Message::Update(Topic::Area(area), Change::Updated);
        if let Scope::User(_) = area.scope() {
            // Only that user can have subscribed (see `authorize`).
            let r = self.registry();
            for id in r.channels.get(&channel).into_iter().flatten() {
                if let Some(conn) = r.conns.get(id) {
                    deliver(conn, message);
                }
            }
            return;
        }
        let users = self.subscribers(channel);
        if users.is_empty() {
            return;
        }
        let (kinds, ids): (Vec<String>, Vec<i64>) = gates
            .unwrap_or_default()
            .iter()
            .map(|g| (g.kind.to_owned(), g.id))
            .unzip();
        let scope = area.scope();
        let Ok(readers) = db::area_readers(
            &self.pool,
            (scope.kind(), scope.id(), area.family().as_str()),
            (&kinds, &ids),
            &users,
        )
        .await
        else {
            tracing::warn!("event authorization failed");
            return;
        };
        let mut r = self.registry();
        let ids: Vec<u64> = r
            .channels
            .get(&channel)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        for id in ids {
            let Some(conn) = r.conns.get(&id) else {
                continue;
            };
            if readers.contains(&conn.user) {
                deliver(conn, message);
            } else if gates.is_none() && users.contains(&conn.user) {
                // Lost access to the area. A failed gate only hides that one item.
                r.unsubscribe(id, channel);
            }
        }
    }

    /// The distinct users subscribed to `channel`.
    fn subscribers(&self, channel: Channel) -> Vec<i64> {
        let r = self.registry();
        let mut users: Vec<i64> = r
            .channels
            .get(&channel)
            .into_iter()
            .flatten()
            .filter_map(|id| r.conns.get(id).map(|c| c.user))
            .collect();
        users.sort_unstable();
        users.dedup();
        users
    }

    /// An issue, merge request, pipeline, job, board or to-do count change.
    async fn dispatch_item(&self, payload: &str) {
        let Some((channel, change)) = rules::change(payload) else {
            return;
        };
        let message = Message::Update(channel.topic(), change);
        let (kind, target) = match channel {
            Channel::Todos(_) => {
                let r = self.registry();
                for id in r.channels.get(&channel).into_iter().flatten() {
                    if let Some(conn) = r.conns.get(id) {
                        deliver(conn, message);
                    }
                }
                return;
            }
            Channel::Issue(id) => ("issue", id),
            Channel::MergeRequest(id) => ("mr", id),
            Channel::Pipeline(id) => ("pipeline", id),
            Channel::Job(id) => ("job", id),
            Channel::Board(id) => ("board", id),
            Channel::Area(_) => return,
        };
        let users = self.subscribers(channel);
        if users.is_empty() {
            return;
        }
        // Access is checked for every event: revoked readers stop receiving it.
        let Ok(readers) = db::readers(&self.pool, kind, target, &users).await else {
            tracing::warn!("event authorization failed");
            return;
        };
        let mut r = self.registry();
        let ids: Vec<u64> = r
            .channels
            .get(&channel)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        for id in ids {
            let Some(conn) = r.conns.get(&id) else {
                continue;
            };
            if readers.contains(&conn.user) {
                deliver(conn, message);
            } else if users.contains(&conn.user) {
                r.unsubscribe(id, channel);
            }
        }
    }

    /// The channels a user may subscribe to among `topics`. Unreadable and missing
    /// targets are dropped alike.
    async fn authorize(&self, user: i64, topics: &[Topic]) -> Result<Vec<Channel>, Status> {
        let ids = |want: fn(&Topic) -> Option<i64>| -> Vec<i64> {
            topics.iter().filter_map(want).collect()
        };
        let issues = ids(|t| match t {
            Topic::Issue(id) => Some(*id),
            _ => None,
        });
        let mrs = ids(|t| match t {
            Topic::MergeRequest(id) => Some(*id),
            _ => None,
        });
        let pipelines = ids(|t| match t {
            Topic::Pipeline(id) => Some(*id),
            _ => None,
        });
        let jobs = ids(|t| match t {
            Topic::Job(id) => Some(*id),
            _ => None,
        });
        let boards = ids(|t| match t {
            Topic::Board(id) => Some(*id),
            _ => None,
        });
        // Areas other than the caller's own: one query for all of them.
        let areas: Vec<Area> = topics
            .iter()
            .filter_map(|t| match t {
                Topic::Area(a) if !matches!(a.scope(), Scope::User(_)) => Some(*a),
                _ => None,
            })
            .collect();
        let scopes: Vec<String> = areas.iter().map(|a| a.scope().kind().into()).collect();
        let targets: Vec<i64> = areas.iter().map(|a| a.scope().id()).collect();
        let families: Vec<String> = areas.iter().map(|a| a.family().as_str().into()).collect();
        let (issues, mrs, pipelines, jobs, boards, followed) = tokio::try_join!(
            db::readable(&self.pool, user, "issue", &issues),
            db::readable(&self.pool, user, "mr", &mrs),
            db::readable(&self.pool, user, "pipeline", &pipelines),
            db::readable(&self.pool, user, "job", &jobs),
            db::readable(&self.pool, user, "board", &boards),
            async {
                if areas.is_empty() {
                    return Ok(Vec::new());
                }
                db::area_readable(&self.pool, user, &scopes, &targets, &families).await
            },
        )
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)?;
        let followed: Vec<Area> = followed
            .into_iter()
            .filter_map(|i| usize::try_from(i).ok().and_then(|i| areas.get(i).copied()))
            .collect();
        Ok(topics
            .iter()
            .filter(|t| match t {
                Topic::Issue(id) => issues.contains(id),
                Topic::MergeRequest(id) => mrs.contains(id),
                Topic::Todos => true,
                Topic::Pipeline(id) => pipelines.contains(id),
                Topic::Job(id) => jobs.contains(id),
                Topic::Board(id) => boards.contains(id),
                Topic::Area(a) => match a.scope() {
                    Scope::User(id) => id == user,
                    _ => followed.contains(a),
                },
            })
            .map(|t| Channel::of(*t, user))
            .collect())
    }

    fn register(
        self: &Arc<Self>,
        user: i64,
        session: i64,
        ip: &str,
        channels: Vec<Channel>,
    ) -> Result<Subscription, Refused> {
        let mut r = self.registry();
        if r.closed {
            return Err(Refused::Closed);
        }
        let l = self.limits;
        if r.conns.len() >= l.total
            || r.users.get(&user).copied().unwrap_or(0) >= l.per_user
            || r.sessions.get(&session).copied().unwrap_or(0) >= l.per_session
            || r.ips.get(ip).copied().unwrap_or(0) >= l.per_ip
            || !r.opened(user, l.opens_per_minute)
        {
            return Err(Refused::TooMany);
        }
        r.next += 1;
        let id = r.next;
        let (tx, rx) = mpsc::channel(l.buffer.max(1));
        let lagged = Arc::new(AtomicBool::new(false));
        for channel in &channels {
            r.channels.entry(*channel).or_default().insert(id);
        }
        *r.users.entry(user).or_default() += 1;
        *r.sessions.entry(session).or_default() += 1;
        *r.ips.entry(ip.to_owned()).or_default() += 1;
        r.conns.insert(
            id,
            Conn {
                user,
                session,
                ip: ip.to_owned(),
                tx,
                lagged: lagged.clone(),
                channels,
            },
        );
        Ok(Subscription {
            id,
            rx,
            lagged,
            hub: self.clone(),
        })
    }

    #[cfg(test)]
    pub(crate) fn connections(&self) -> usize {
        self.registry().conns.len()
    }
}

/// One open stream; leaving the registry when dropped (client gone or stream ended).
struct Subscription {
    id: u64,
    rx: mpsc::Receiver<Message>,
    lagged: Arc<AtomicBool>,
    hub: Arc<Hub>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.hub.registry().remove(self.id);
    }
}

fn update_event(topic: Topic, change: Change) -> Event {
    Event::default()
        .event("update")
        .data(serde_json::json!({"topic": topic.name(), "change": change.as_str()}).to_string())
}

fn resync_event() -> Event {
    Event::default().event("resync").data("{}")
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    topics: String,
}

async fn stream(
    auth: Authorized<Session>,
    hub: Option<Extension<Arc<Hub>>>,
    Query(params): Query<Params>,
) -> Result<Response, Status> {
    let principal = auth.principal()?;
    let Some(Extension(hub)) = hub else {
        return Err(Status::SERVICE_UNAVAILABLE);
    };
    let topics = rules::topics(&params.topics).ok_or(Status::BAD_REQUEST)?;
    let channels = hub.authorize(principal.user_id, &topics).await?;
    let subscription = hub
        .register(principal.user_id, principal.id, auth.ip(), channels)
        .map_err(|refused| match refused {
            Refused::TooMany => Status::TOO_MANY_REQUESTS,
            Refused::Closed => Status::SERVICE_UNAVAILABLE,
        })?;
    // The requested topics are echoed as given, so hidden and missing targets look alike.
    let names: Vec<String> = topics.iter().map(|t| t.name()).collect();
    let ready = Event::default()
        .event("ready")
        .retry(Duration::from_secs(5))
        .data(serde_json::json!({ "topics": names }).to_string());
    let deadline = Instant::now() + hub.limits.lifetime;
    let state = (Some(ready), subscription);
    let events = futures_util::stream::unfold(state, move |(ready, mut sub)| async move {
        if let Some(event) = ready {
            return Some((Ok::<Event, Infallible>(event), (None, sub)));
        }
        if sub.lagged.swap(false, Ordering::AcqRel) {
            return Some((Ok(resync_event()), (None, sub)));
        }
        let message = tokio::select! {
            message = sub.rx.recv() => message?,
            _ = tokio::time::sleep_until(deadline) => return None,
        };
        let event = match message {
            Message::Update(topic, change) => update_event(topic, change),
            Message::Resync => resync_event(),
        };
        Some((Ok(event), (None, sub)))
    });
    let mut response = Sse::new(events)
        .keep_alive(KeepAlive::new().interval(hub.limits.heartbeat))
        .into_response();
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(response)
}

#[cfg(test)]
mod tests;
