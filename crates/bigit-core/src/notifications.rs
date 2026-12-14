//! Notification rules and realtime topics (no IO).
//!
//! Recipient selection follows GitLab CE's `NotificationRecipient#notifiable?`: a user is
//! considered once per way they relate to the event (participant, mentioned, project
//! watcher, explicit subscriber), and is notified if any of those relations passes their
//! effective notification level. Access, account state and the actor exclusion are
//! enforced in SQL, at fan-out and again at send time.

/// The notification level a user has in effect for a project. `global` never reaches
/// these rules: the database resolves project → nearest group → account default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Watch,
    Participating,
    Mention,
    Disabled,
}

impl Level {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "watch" => Some(Self::Watch),
            "participating" => Some(Self::Participating),
            "mention" => Some(Self::Mention),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }
}

/// What happened to an issue or merge request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    NewIssue,
    NewMergeRequest,
    NewNote,
    /// Assignees changed: previous and current assignees are treated as mentioned.
    Reassign,
    /// Reviewers changed: previous and current reviewers are treated as mentioned.
    ReviewRequested,
    Close,
    Reopen,
    Merge,
    Approve,
    Unapprove,
    /// New commits on the source branch (GitLab's `push_to_merge_request`).
    Push,
    /// An edited description mentions users it did not mention before.
    NewMentions,
}

impl Action {
    pub const ALL: [Action; 12] = [
        Self::NewIssue,
        Self::NewMergeRequest,
        Self::NewNote,
        Self::Reassign,
        Self::ReviewRequested,
        Self::Close,
        Self::Reopen,
        Self::Merge,
        Self::Approve,
        Self::Unapprove,
        Self::Push,
        Self::NewMentions,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NewIssue => "new_issue",
            Self::NewMergeRequest => "new_merge_request",
            Self::NewNote => "new_note",
            Self::Reassign => "reassign",
            Self::ReviewRequested => "review_requested",
            Self::Close => "close",
            Self::Reopen => "reopen",
            Self::Merge => "merge",
            Self::Approve => "approve",
            Self::Unapprove => "unapprove",
            Self::Push => "push",
            Self::NewMentions => "new_mentions",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == value)
    }

    /// Whether participants of the target are candidates.
    pub fn includes_participants(self) -> bool {
        !matches!(self, Self::NewMentions)
    }

    /// Whether project watchers are candidates. GitLab excludes watchers from push
    /// notifications (`EXCLUDED_WATCHER_EVENTS`).
    pub fn includes_watchers(self) -> bool {
        !matches!(self, Self::NewMentions | Self::Push)
    }

    /// Whether explicit subscribers are candidates. GitLab skips them for reassignment.
    pub fn includes_subscribers(self) -> bool {
        !matches!(self, Self::Reassign | Self::NewMentions)
    }

    /// Notes and new targets quote user text in the email.
    pub fn quotes_text(self) -> bool {
        matches!(
            self,
            Self::NewIssue | Self::NewMergeRequest | Self::NewNote | Self::NewMentions
        )
    }

    /// Emails that open a thread carry its root `Message-ID`; the rest reply to it.
    pub fn starts_thread(self) -> bool {
        matches!(self, Self::NewIssue | Self::NewMergeRequest)
    }
}

/// Why a recipient gets an email (the `X-BiGit-NotificationReason` header).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Assigned,
    ReviewRequested,
    Mentioned,
    Subscribed,
    /// Participating or watching: no header, as in GitLab.
    Default,
}

impl Reason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Assigned => "assigned",
            Self::ReviewRequested => "review_requested",
            Self::Mentioned => "mentioned",
            Self::Subscribed => "subscribed",
            Self::Default => "",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        [
            Self::Assigned,
            Self::ReviewRequested,
            Self::Mentioned,
            Self::Subscribed,
            Self::Default,
        ]
        .into_iter()
        .find(|r| r.as_str() == value)
    }
    /// Direct reasons survive an explicit unsubscribe (GitLab: "except if they were
    /// mentioned"; assignment and review requests are mentions of the user).
    pub fn is_direct(self) -> bool {
        matches!(
            self,
            Self::Assigned | Self::ReviewRequested | Self::Mentioned
        )
    }
}

/// How a candidate relates to one event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Involvement {
    pub participant: bool,
    pub watcher: bool,
    /// Mentioned in the new text, or a (previous or new) assignee or reviewer the
    /// event is about.
    pub mentioned: bool,
    pub assigned: bool,
    pub review_requested: bool,
    /// Explicit subscription state, if any.
    pub subscribed: Option<bool>,
}

/// GitLab's `notifiable?` for one candidate; `Some(reason)` when an email is due.
pub fn decide(level: Level, action: Action, who: &Involvement) -> Option<Reason> {
    let direct = if who.assigned {
        Reason::Assigned
    } else if who.review_requested {
        Reason::ReviewRequested
    } else {
        Reason::Mentioned
    };
    // Explicit subscriptions are honoured even at the disabled level.
    if who.subscribed == Some(true) && action.includes_subscribers() {
        return Some(if who.mentioned {
            direct
        } else {
            Reason::Subscribed
        });
    }
    if who.mentioned && level != Level::Disabled {
        return Some(direct);
    }
    if who.subscribed == Some(false) {
        return None;
    }
    let participant = who.participant && action.includes_participants();
    let watcher = who.watcher && action.includes_watchers();
    let passes = match level {
        Level::Disabled | Level::Mention => false,
        Level::Participating => participant,
        Level::Watch => participant || watcher,
    };
    passes.then_some(Reason::Default)
}

/// Send-time re-check: the level or subscription may have changed since fan-out.
pub fn still_wanted(level: Level, subscribed: Option<bool>, reason: Reason) -> bool {
    if subscribed == Some(true) {
        return true;
    }
    if level == Level::Disabled {
        return false;
    }
    subscribed != Some(false) || reason.is_direct()
}

// ---------------------------------------------------------------------------------------
// Realtime topics.

/// The most topics one event stream may subscribe to.
pub const MAX_TOPICS: usize = 50;

/// A topic a client subscribes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Topic {
    Issue(i64),
    MergeRequest(i64),
    /// The signed-in user's to-do count.
    Todos,
    Pipeline(i64),
    Job(i64),
    /// An issue board (its lists and the issues on them).
    Board(i64),
    /// A coarse page area: a project, group or user and one of its lists
    /// (`project:<id>:pipelines` is the project's pipeline list).
    Area(Area),
}

fn positive_id(id: &str) -> Option<i64> {
    if id.is_empty() || id.len() > 18 || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    id.parse().ok().filter(|id| *id > 0)
}

impl Topic {
    pub fn parse(value: &str) -> Option<Self> {
        if value == "todos" {
            return Some(Self::Todos);
        }
        if let Some(area) = Area::parse(value) {
            return Some(Self::Area(area));
        }
        let (kind, id) = value.split_once(':')?;
        let id = positive_id(id)?;
        match kind {
            "issue" => Some(Self::Issue(id)),
            "mr" => Some(Self::MergeRequest(id)),
            "pipeline" => Some(Self::Pipeline(id)),
            "job" => Some(Self::Job(id)),
            "board" => Some(Self::Board(id)),
            _ => None,
        }
    }

    pub fn name(self) -> String {
        match self {
            Self::Issue(id) => format!("issue:{id}"),
            Self::MergeRequest(id) => format!("mr:{id}"),
            Self::Todos => "todos".into(),
            Self::Pipeline(id) => format!("pipeline:{id}"),
            Self::Job(id) => format!("job:{id}"),
            Self::Board(id) => format!("board:{id}"),
            Self::Area(area) => area.name(),
        }
    }
}

/// Parse `topics=a,b,c`: 1 to `MAX_TOPICS` distinct, well-formed topics.
pub fn topics(list: &str) -> Option<Vec<Topic>> {
    if list.len() > MAX_TOPICS * 40 {
        return None;
    }
    let mut out: Vec<Topic> = Vec::new();
    for item in list.split(',') {
        let topic = Topic::parse(item.trim())?;
        if !out.contains(&topic) {
            out.push(topic);
        }
    }
    (!out.is_empty() && out.len() <= MAX_TOPICS).then_some(out)
}

/// What changed. Clients refetch the matching resource through the API.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// The issue or merge request itself (state, title, labels, assignees, merge status…).
    Updated,
    /// Discussions or notes (including resolving threads).
    Notes,
    Reactions,
    Approvals,
    /// A new merge request version (push to the source branch).
    Versions,
    /// The to-do count.
    Count,
    /// A pipeline's jobs (status, retries).
    Jobs,
    /// A job's log grew.
    Trace,
    /// A pipeline of the merge request's head commit was created or changed status.
    Pipelines,
}

impl Change {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::Notes => "notes",
            Self::Reactions => "reactions",
            Self::Approvals => "approvals",
            Self::Versions => "versions",
            Self::Count => "count",
            Self::Jobs => "jobs",
            Self::Trace => "trace",
            Self::Pipelines => "pipelines",
        }
    }
}

/// Who may receive a change: readers of an issue or merge request, or one user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Channel {
    Issue(i64),
    MergeRequest(i64),
    Todos(i64),
    Pipeline(i64),
    Job(i64),
    Board(i64),
    Area(Area),
}

impl Channel {
    /// The channel a subscription listens on, for the given user.
    pub fn of(topic: Topic, user: i64) -> Self {
        match topic {
            Topic::Issue(id) => Self::Issue(id),
            Topic::MergeRequest(id) => Self::MergeRequest(id),
            Topic::Todos => Self::Todos(user),
            Topic::Pipeline(id) => Self::Pipeline(id),
            Topic::Job(id) => Self::Job(id),
            Topic::Board(id) => Self::Board(id),
            Topic::Area(area) => Self::Area(area),
        }
    }
    pub fn topic(self) -> Topic {
        match self {
            Self::Issue(id) => Topic::Issue(id),
            Self::MergeRequest(id) => Topic::MergeRequest(id),
            Self::Todos(_) => Topic::Todos,
            Self::Pipeline(id) => Topic::Pipeline(id),
            Self::Job(id) => Topic::Job(id),
            Self::Board(id) => Topic::Board(id),
            Self::Area(area) => Topic::Area(area),
        }
    }
}

/// Parse a `NOTIFY bigit_events` payload written by the database triggers.
pub fn change(payload: &str) -> Option<(Channel, Change)> {
    let mut parts = payload.splitn(3, ':');
    let (kind, id, change) = (parts.next()?, parts.next()?, parts.next()?);
    let id: i64 = id.parse().ok().filter(|id| *id > 0)?;
    let change = match change {
        "updated" => Change::Updated,
        "notes" => Change::Notes,
        "reactions" => Change::Reactions,
        "approvals" => Change::Approvals,
        "versions" => Change::Versions,
        "count" => Change::Count,
        "jobs" => Change::Jobs,
        "trace" => Change::Trace,
        "pipelines" => Change::Pipelines,
        _ => return None,
    };
    let channel = match (kind, change) {
        ("issue", Change::Updated | Change::Notes | Change::Reactions) => Channel::Issue(id),
        // Only merge request channels carry `pipelines`.
        ("mr", c) if !matches!(c, Change::Count | Change::Jobs | Change::Trace) => {
            Channel::MergeRequest(id)
        }
        ("pipeline", Change::Updated | Change::Jobs) => Channel::Pipeline(id),
        ("job", Change::Updated | Change::Trace) => Channel::Job(id),
        ("todos", Change::Count) => Channel::Todos(id),
        ("board", Change::Updated) => Channel::Board(id),
        _ => return None,
    };
    Some((channel, change))
}

// ---------------------------------------------------------------------------------------
// Page areas: coarse "something changed" topics for every page that shows server state.

/// Whose page an area belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scope {
    Project(i64),
    Group(i64),
    /// One user's own lists (dashboards, keys, tokens, sessions, profile).
    User(i64),
    /// Instance-wide lists (administration, explore, instance runners).
    Instance,
}

impl Scope {
    pub fn kind(self) -> &'static str {
        match self {
            Self::Project(_) => "project",
            Self::Group(_) => "group",
            Self::User(_) => "user",
            Self::Instance => "instance",
        }
    }
    /// The database id (0 for the instance).
    pub fn id(self) -> i64 {
        match self {
            Self::Project(id) | Self::Group(id) | Self::User(id) => id,
            Self::Instance => 0,
        }
    }
}

/// What changed in a scope: the scope itself (`Root`: settings, members, labels,
/// milestones, its own lists of projects and groups) or one of its lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Family {
    Root,
    Repository,
    Issues,
    MergeRequests,
    Pipelines,
    Releases,
    Wiki,
    Snippets,
    Registry,
    Packages,
    Webhooks,
    Mirrors,
    Import,
    AiTasks,
    Runners,
    Settings,
    Admin,
    Explore,
}

impl Family {
    pub const ALL: [Self; 18] = [
        Self::Root,
        Self::Repository,
        Self::Issues,
        Self::MergeRequests,
        Self::Pipelines,
        Self::Releases,
        Self::Wiki,
        Self::Snippets,
        Self::Registry,
        Self::Packages,
        Self::Webhooks,
        Self::Mirrors,
        Self::Import,
        Self::AiTasks,
        Self::Runners,
        Self::Settings,
        Self::Admin,
        Self::Explore,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Root => "root",
            Self::Repository => "repository",
            Self::Issues => "issues",
            Self::MergeRequests => "merge_requests",
            Self::Pipelines => "pipelines",
            Self::Releases => "releases",
            Self::Wiki => "wiki",
            Self::Snippets => "snippets",
            Self::Registry => "registry",
            Self::Packages => "packages",
            Self::Webhooks => "webhooks",
            Self::Mirrors => "mirrors",
            Self::Import => "import",
            Self::AiTasks => "ai_tasks",
            Self::Runners => "runners",
            Self::Settings => "settings",
            Self::Admin => "admin",
            Self::Explore => "explore",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.as_str() == value)
    }
}

/// A scope and one of its families; only meaningful combinations exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Area {
    scope: Scope,
    family: Family,
}

impl Area {
    pub fn new(scope: Scope, family: Family) -> Option<Self> {
        use Family::*;
        let valid = match scope {
            Scope::Project(id) => id > 0 && !matches!(family, Admin | Explore),
            Scope::Group(id) => {
                id > 0
                    && matches!(
                        family,
                        Root | Issues | MergeRequests | Registry | Runners | Webhooks | Settings
                    )
            }
            Scope::User(id) => id > 0 && family == Root,
            Scope::Instance => matches!(family, Runners | Admin | Explore),
        };
        valid.then_some(Self { scope, family })
    }
    pub fn scope(self) -> Scope {
        self.scope
    }
    pub fn family(self) -> Family {
        self.family
    }

    /// A topic name: `project:<id>`, `project:<id>:<family>`, `group:<id>[:<family>]`,
    /// `user:<id>` or `instance:<family>`. The root family is never spelled out.
    pub fn parse(value: &str) -> Option<Self> {
        let parts: Vec<&str> = value.split(':').collect();
        match parts.as_slice() {
            ["instance", family] => Self::new(Scope::Instance, Family::parse(family)?),
            [kind, id] | [kind, id, _] => {
                let id = positive_id(id)?;
                let scope = match *kind {
                    "project" => Scope::Project(id),
                    "group" => Scope::Group(id),
                    "user" => Scope::User(id),
                    _ => return None,
                };
                let family = match parts.get(2) {
                    None => Family::Root,
                    Some(&"root") => return None,
                    Some(family) => Family::parse(family)?,
                };
                Self::new(scope, family)
            }
            _ => None,
        }
    }

    pub fn name(self) -> String {
        match (self.scope, self.family) {
            (Scope::Instance, f) => format!("instance:{}", f.as_str()),
            (s, Family::Root) => format!("{}:{}", s.kind(), s.id()),
            (s, f) => format!("{}:{}:{}", s.kind(), s.id(), f.as_str()),
        }
    }

    /// The `NOTIFY` payload the database triggers write for this area (ungated).
    pub fn payload(self) -> String {
        format!(
            "{}:{}:{}",
            self.scope.kind(),
            self.scope.id(),
            self.family.as_str()
        )
    }
}

/// An item a receiver of an area event must also be able to read (a confidential issue,
/// an AI pipeline…). The event itself never names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Gate {
    pub kind: &'static str,
    pub id: i64,
}

/// Parse an area payload: `<scope>:<id>:<family>[:<gate kind>:<gate id>]` (instance id 0).
pub fn area_change(payload: &str) -> Option<(Area, Option<Gate>)> {
    let parts: Vec<&str> = payload.split(':').collect();
    let (head, gate) = match parts.as_slice() {
        [a, b, c] => ([*a, *b, *c], None),
        [a, b, c, kind, id] => ([*a, *b, *c], Some((*kind, *id))),
        _ => return None,
    };
    let family = Family::parse(head[2])?;
    let scope = match head[0] {
        "instance" if head[1] == "0" => Scope::Instance,
        "project" => Scope::Project(positive_id(head[1])?),
        "group" => Scope::Group(positive_id(head[1])?),
        "user" => Scope::User(positive_id(head[1])?),
        _ => return None,
    };
    let area = Area::new(scope, family)?;
    let gate = match gate {
        None => None,
        Some((kind, id)) => Some(Gate {
            kind: ["issue", "mr", "ai_task", "snippet"]
                .into_iter()
                .find(|k| *k == kind)?,
            id: positive_id(id)?,
        }),
    };
    Some((area, gate))
}

// ---------------------------------------------------------------------------------------
// Email text.

/// Strip control characters from a one-line value (titles, names) so user text cannot
/// break out of a header or a line, and bound its length.
pub fn line(value: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(value.len().min(max_chars * 4));
    for (count, c) in value.chars().enumerate() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        out.push(if c.is_control() { ' ' } else { c });
    }
    out.trim().to_owned()
}

/// Multi-line user text for a plain-text body: newlines kept, every other control
/// character dropped, bounded to `max_chars`.
pub fn excerpt(value: &str, max_chars: usize) -> String {
    let normalized = value.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len().min(max_chars * 4));
    let mut count = 0;
    for c in normalized.chars() {
        if count >= max_chars {
            out.push_str("\n…");
            break;
        }
        if c == '\n' || c == '\t' || !c.is_control() {
            out.push(c);
            count += 1;
        }
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn who() -> Involvement {
        Involvement::default()
    }

    #[test]
    fn level_matrix() {
        use Level::*;
        let participant = Involvement {
            participant: true,
            ..who()
        };
        let watcher = Involvement {
            watcher: true,
            ..who()
        };
        let mentioned = Involvement {
            mentioned: true,
            ..who()
        };
        for (level, p, w, m) in [
            (Watch, true, true, true),
            (Participating, true, false, true),
            (Mention, false, false, true),
            (Disabled, false, false, false),
        ] {
            let n = Action::NewNote;
            assert_eq!(decide(level, n, &participant).is_some(), p, "{level:?}");
            assert_eq!(decide(level, n, &watcher).is_some(), w, "{level:?}");
            assert_eq!(decide(level, n, &mentioned).is_some(), m, "{level:?}");
        }
    }

    #[test]
    fn subscriptions_and_actions() {
        let subscribed = Involvement {
            subscribed: Some(true),
            ..who()
        };
        // Manual subscriptions are honoured even when notifications are disabled.
        assert_eq!(
            decide(Level::Disabled, Action::Close, &subscribed),
            Some(Reason::Subscribed)
        );
        // ...but not for reassignment, as in GitLab.
        assert_eq!(decide(Level::Disabled, Action::Reassign, &subscribed), None);
        let unsubscribed = Involvement {
            participant: true,
            watcher: true,
            subscribed: Some(false),
            ..who()
        };
        assert_eq!(decide(Level::Watch, Action::NewNote, &unsubscribed), None);
        let mentioned = Involvement {
            mentioned: true,
            ..unsubscribed
        };
        assert_eq!(
            decide(Level::Participating, Action::NewNote, &mentioned),
            Some(Reason::Mentioned)
        );
        let assigned = Involvement {
            mentioned: true,
            assigned: true,
            ..who()
        };
        assert_eq!(
            decide(Level::Mention, Action::Reassign, &assigned),
            Some(Reason::Assigned)
        );
        // Watchers do not get push notifications; participants do.
        let watcher = Involvement {
            watcher: true,
            ..who()
        };
        assert_eq!(decide(Level::Watch, Action::Push, &watcher), None);
        let participant = Involvement {
            participant: true,
            ..who()
        };
        assert!(decide(Level::Participating, Action::Push, &participant).is_some());
        // New mentions reach only the newly mentioned.
        assert_eq!(
            decide(Level::Watch, Action::NewMentions, &participant),
            None
        );
        assert_eq!(decide(Level::Watch, Action::NewMentions, &watcher), None);
    }

    #[test]
    fn send_time_recheck() {
        use Level::*;
        assert!(still_wanted(Participating, None, Reason::Default));
        assert!(!still_wanted(Disabled, None, Reason::Mentioned));
        assert!(still_wanted(Disabled, Some(true), Reason::Subscribed));
        assert!(!still_wanted(Watch, Some(false), Reason::Default));
        assert!(still_wanted(Watch, Some(false), Reason::Assigned));
    }

    #[test]
    fn names_round_trip() {
        for a in Action::ALL {
            assert_eq!(Action::parse(a.as_str()), Some(a));
        }
        for r in [
            "assigned",
            "review_requested",
            "mentioned",
            "subscribed",
            "",
        ] {
            assert_eq!(Reason::parse(r).unwrap().as_str(), r);
        }
        assert_eq!(Action::parse("unknown"), None);
        assert_eq!(Level::parse("global"), None);
    }

    #[test]
    fn topic_parsing() {
        assert_eq!(
            topics("mr:7, issue:3,todos,mr:7"),
            Some(vec![Topic::MergeRequest(7), Topic::Issue(3), Topic::Todos])
        );
        for bad in [
            "",
            "mr:",
            "mr:0",
            "mr:-1",
            "mr:+1",
            "mr:1x",
            "pipeline:0",
            "job:x",
            "runner:2",
            "todos:1",
            "issue:99999999999999999999",
            "mr:1,,mr:2",
        ] {
            assert_eq!(topics(bad), None, "{bad}");
        }
        let many: Vec<String> = (1..=51).map(|i| format!("mr:{i}")).collect();
        assert_eq!(topics(&many.join(",")), None);
        assert_eq!(topics(&many[..50].join(",")).map(|t| t.len()), Some(50));
        assert_eq!(Topic::MergeRequest(5).name(), "mr:5");
        assert_eq!(
            topics("pipeline:4,job:9"),
            Some(vec![Topic::Pipeline(4), Topic::Job(9)])
        );
        assert_eq!(Topic::Job(9).name(), "job:9");
        assert_eq!(Topic::parse("board:4"), Some(Topic::Board(4)));
        assert_eq!(Topic::Board(4).name(), "board:4");
        assert_eq!(
            change("board:4:updated"),
            Some((Channel::Board(4), Change::Updated))
        );
        assert_eq!(change("board:4:notes"), None);
    }

    #[test]
    fn notify_payloads() {
        assert_eq!(
            change("mr:12:notes"),
            Some((Channel::MergeRequest(12), Change::Notes))
        );
        assert_eq!(
            change("todos:4:count"),
            Some((Channel::Todos(4), Change::Count))
        );
        assert_eq!(
            change("issue:9:updated"),
            Some((Channel::Issue(9), Change::Updated))
        );
        for bad in [
            "issue:9:approvals",
            "todos:4:notes",
            "mr:x:notes",
            "mr:1",
            "pipeline:1:trace",
            "job:1:jobs",
            "mr:1:trace",
            "mr:1:count",
            "issue:1:pipelines",
            "pipeline:1:pipelines",
        ] {
            assert_eq!(change(bad), None, "{bad}");
        }
        assert_eq!(
            change("pipeline:3:jobs"),
            Some((Channel::Pipeline(3), Change::Jobs))
        );
        assert_eq!(
            change("job:5:trace"),
            Some((Channel::Job(5), Change::Trace))
        );
        assert_eq!(
            change("mr:6:pipelines"),
            Some((Channel::MergeRequest(6), Change::Pipelines))
        );
        // A project's pipeline list is a page area (see `area_topics`); its
        // notifications use the area payload, never the item one.
        assert_eq!(change("project:7:pipelines"), None);
        assert_eq!(change("project:7:updated"), None);
        let list = Area::new(Scope::Project(7), Family::Pipelines).unwrap();
        assert_eq!(
            topics("project:7:pipelines,pipeline:1"),
            Some(vec![Topic::Area(list), Topic::Pipeline(1)])
        );
        assert_eq!(Topic::Area(list).name(), "project:7:pipelines");
        for bad in [
            "project:0:pipelines",
            "project:x:pipelines",
            "project:7:jobs",
        ] {
            assert_eq!(Topic::parse(bad), None, "{bad}");
        }
        assert_eq!(Channel::of(Topic::Todos, 8), Channel::Todos(8));
        assert_eq!(Channel::Todos(8).topic(), Topic::Todos);
    }

    #[test]
    fn area_topics() {
        let area = |s, f| Area::new(s, f).unwrap();
        for (name, expected) in [
            ("project:5", area(Scope::Project(5), Family::Root)),
            (
                "project:5:repository",
                area(Scope::Project(5), Family::Repository),
            ),
            (
                "project:5:merge_requests",
                area(Scope::Project(5), Family::MergeRequests),
            ),
            ("group:3", area(Scope::Group(3), Family::Root)),
            ("group:3:issues", area(Scope::Group(3), Family::Issues)),
            ("user:7", area(Scope::User(7), Family::Root)),
            ("instance:runners", area(Scope::Instance, Family::Runners)),
            ("instance:admin", area(Scope::Instance, Family::Admin)),
            ("instance:explore", area(Scope::Instance, Family::Explore)),
        ] {
            assert_eq!(Topic::parse(name), Some(Topic::Area(expected)), "{name}");
            assert_eq!(Topic::Area(expected).name(), name);
        }
        for bad in [
            "project",
            "project:0",
            "project:x",
            "project:5:root",
            "project:5:admin",
            "project:5:nope",
            "project:5:issues:1",
            "group:3:wiki",
            "user:7:issues",
            "user:0",
            "instance",
            "instance:0",
            "instance:issues",
            "instance:admin:1",
            "namespace:1",
        ] {
            assert_eq!(Topic::parse(bad), None, "{bad}");
        }
        // Fifty long topic names fit in one request.
        let many: Vec<String> = (100_000..100_050)
            .map(|i| format!("project:{i}:merge_requests"))
            .collect();
        assert_eq!(topics(&many.join(",")).map(|t| t.len()), Some(50));
    }

    #[test]
    fn area_payloads() {
        let issues = Area::new(Scope::Project(4), Family::Issues).unwrap();
        assert_eq!(issues.payload(), "project:4:issues");
        assert_eq!(area_change("project:4:issues"), Some((issues, None)));
        assert_eq!(
            area_change("project:4:issues:issue:9"),
            Some((
                issues,
                Some(Gate {
                    kind: "issue",
                    id: 9
                })
            ))
        );
        assert_eq!(
            area_change("instance:0:admin"),
            Some((Area::new(Scope::Instance, Family::Admin).unwrap(), None))
        );
        assert_eq!(
            area_change("user:2:root"),
            Some((Area::new(Scope::User(2), Family::Root).unwrap(), None))
        );
        for bad in [
            "project:4",
            "project:0:issues",
            "project:4:admin",
            "instance:1:admin",
            "user:2:issues",
            "project:4:issues:issue",
            "project:4:issues:label:9",
            "project:4:issues:issue:0",
            "project:4:issues:issue:9:x",
            "issue:4:updated",
        ] {
            assert_eq!(area_change(bad), None, "{bad}");
        }
        // Existing payloads are not areas, and areas are not legacy changes.
        assert_eq!(change("project:4:issues"), None);
    }

    #[test]
    fn email_text_is_neutralised() {
        assert_eq!(
            line("Fix\r\nBcc: victim@example.test", 100),
            "Fix  Bcc: victim@example.test"
        );
        assert_eq!(line(&"x".repeat(10), 4), "xxxx…");
        assert_eq!(excerpt("a\r\nb\u{7}c\rd", 100), "a\nbc\nd");
        assert_eq!(excerpt("abcdef", 3), "abc\n…");
    }
}
