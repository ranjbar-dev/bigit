//! The GitLab importer: REST API v4 through `SafeClient` (pagination by `x-next-page`,
//! `Retry-After` on 429, retries on 5xx, response size caps), the repository through the
//! hardened Git path. GitLab FOSS `Gitlab::ImportExport` and `lib/gitlab/github_import`
//! informed the stages and the user mapping; the code is BiGit's own.
//!
//! Users are mapped only when an instance administrator imports, and only by the source
//! user's public email against a verified primary email (GitLab's `MembersMapper`).
//! Anything by an unmapped user is attributed to the importing user with the original
//! username in the text (code-formatted, so it never mentions anyone). Assignees must be
//! project members; system notes are not imported, and no timestamp lies in the future.
//! Imported Markdown is stored as Markdown and rendered by the sanitizing renderer like any other content.
use super::{Run, Stop};
use axum::http::{HeaderMap, Method};
use bigit_core::net::{
    client::{Error as NetError, Request},
    target,
};
use bigit_db::imports as db;
use bigit_git::remote as git;
use secrecy::ExposeSecret;
use serde::{Deserialize, de::DeserializeOwned};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

const PER_PAGE: usize = 100;
const MAX_LABELS: usize = 1000;
const MAX_MILESTONES: usize = 1000;
const MAX_ISSUES: usize = 10_000;
const MAX_MERGE_REQUESTS: usize = 10_000;
const MAX_NOTES: usize = 2000;
const MAX_USER_LOOKUPS: usize = 500;
const MAX_TEXT: usize = 102_400;
const RETRIES: u32 = 5;

#[derive(Deserialize, Clone)]
struct User {
    id: i64,
    username: String,
}

#[derive(Deserialize)]
struct Profile {
    #[serde(default)]
    public_email: Option<String>,
}

#[derive(Deserialize)]
struct Project {
    #[serde(default)]
    default_branch: Option<String>,
    #[serde(default)]
    http_url_to_repo: Option<String>,
}

#[derive(Deserialize)]
struct Label {
    id: i64,
    name: String,
    #[serde(default)]
    color: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
struct Milestone {
    id: i64,
    iid: i64,
    title: String,
    #[serde(default)]
    description: Option<String>,
    state: String,
    #[serde(default)]
    start_date: Option<String>,
    #[serde(default)]
    due_date: Option<String>,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct Reference {
    id: i64,
}

#[derive(Deserialize)]
struct Issue {
    id: i64,
    iid: i64,
    title: String,
    #[serde(default)]
    description: Option<String>,
    state: String,
    #[serde(default)]
    confidential: bool,
    author: User,
    #[serde(default)]
    assignees: Vec<User>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    milestone: Option<Reference>,
    #[serde(default)]
    due_date: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
    created_at: String,
    updated_at: String,
}

#[derive(Deserialize)]
struct DiffRefs {
    base_sha: Option<String>,
    head_sha: Option<String>,
    start_sha: Option<String>,
}

#[derive(Deserialize)]
struct MergeRequest {
    id: i64,
    iid: i64,
    title: String,
    #[serde(default)]
    description: Option<String>,
    state: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    work_in_progress: bool,
    source_branch: String,
    target_branch: String,
    #[serde(default)]
    source_project_id: Option<i64>,
    #[serde(default)]
    target_project_id: Option<i64>,
    author: User,
    #[serde(default)]
    assignees: Vec<User>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    milestone: Option<Reference>,
    #[serde(default)]
    merge_commit_sha: Option<String>,
    #[serde(default)]
    squash_commit_sha: Option<String>,
    #[serde(default)]
    merged_at: Option<String>,
    #[serde(default)]
    closed_at: Option<String>,
    created_at: String,
    updated_at: String,
    #[serde(default)]
    sha: Option<String>,
    #[serde(default)]
    diff_refs: Option<DiffRefs>,
}

#[derive(Deserialize)]
struct Discussion {
    #[serde(default)]
    individual_note: bool,
    #[serde(default)]
    notes: Vec<Note>,
}

#[derive(Deserialize)]
struct Note {
    #[serde(default)]
    body: String,
    author: User,
    #[serde(default)]
    system: bool,
    created_at: String,
    updated_at: String,
}

/// `https://host[/prefix]/api/v4/projects/<encoded>`.
fn project_base(run: &Run<'_>) -> Result<String, Stop> {
    let path = run
        .import
        .source_project
        .as_deref()
        .ok_or(Stop::Fatal("the source project is missing"))?;
    Ok(format!(
        "{}/api/v4/projects/{}",
        run.import.source_url,
        path.replace('/', "%2F")
    ))
}

/// One GET with retries: `Retry-After` on 429 (at most a minute), backoff on 5xx and
/// connection failures. Only the status class and fixed messages leave this function.
async fn get(run: &Run<'_>, url: &str) -> Result<bigit_core::net::client::Response, Stop> {
    let url = target::parse(url).map_err(|_| Stop::Fatal("the source URL is not allowed"))?;
    let mut attempt = 0;
    loop {
        attempt += 1;
        let mut request = Request {
            method: Method::GET,
            url: url.clone(),
            headers: HeaderMap::new(),
            body: Default::default(),
        }
        .header("accept", "application/json")
        .map_err(|_| Stop::Fatal("the request could not be built"))?;
        if let Some(c) = &run.credentials {
            // A bearer token: stripped by the client on a cross-origin redirect.
            request = request
                .header(
                    "authorization",
                    &format!("Bearer {}", c.password.expose_secret()),
                )
                .map_err(|_| Stop::Fatal("the stored credentials are unusable"))?;
        }
        let wait = match run.client.send(request).await {
            Ok(response) if (200..300).contains(&response.status) => {
                if response.truncated {
                    return Err(Stop::Fatal(
                        "a response from the source exceeds the size limit",
                    ));
                }
                return Ok(response);
            }
            Ok(response) if matches!(response.status, 401 | 403) => {
                return Err(Stop::Fatal("authentication with the source failed"));
            }
            Ok(response) if response.status == 404 => {
                return Err(Stop::Fatal("the source project was not found"));
            }
            Ok(response) if response.status == 429 => {
                let after = header(&response, "retry-after")
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .unwrap_or(10)
                    .min(60);
                Duration::from_secs(after)
            }
            Ok(response) if response.status >= 500 => backoff(attempt),
            Ok(_) => return Err(Stop::Fatal("the source answered with an unexpected status")),
            Err(NetError::Url(_) | NetError::Blocked(_)) => {
                return Err(Stop::Fatal("the source URL is not allowed"));
            }
            Err(NetError::Redirects) => {
                return Err(Stop::Fatal("the source redirected too often"));
            }
            Err(_) => backoff(attempt),
        };
        if attempt >= RETRIES {
            return Err(Stop::Transient("the source is unavailable or rate limited"));
        }
        tokio::time::sleep(wait).await;
    }
}

/// Exponential backoff between retries (short in tests).
fn backoff(attempt: u32) -> Duration {
    if cfg!(test) {
        Duration::from_millis(10)
    } else {
        Duration::from_secs(1 << attempt.min(5))
    }
}

fn header<'a>(response: &'a bigit_core::net::client::Response, name: &str) -> Option<&'a str> {
    response
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn parse<T: DeserializeOwned>(response: &bigit_core::net::client::Response) -> Result<T, Stop> {
    serde_json::from_slice(&response.body)
        .map_err(|_| Stop::Fatal("the source answered with an unexpected document"))
}

/// Every page of a list (`x-next-page`), at most `max` items.
async fn pages<T: DeserializeOwned>(
    run: &Run<'_>,
    base: &str,
    query: &str,
    max: usize,
) -> Result<Vec<T>, Stop> {
    let mut items = Vec::new();
    let mut page = 1usize;
    loop {
        let separator = if query.is_empty() { "" } else { "&" };
        let url = format!("{base}?{query}{separator}per_page={PER_PAGE}&page={page}");
        let response = get(run, &url).await?;
        let batch: Vec<T> = parse(&response)?;
        let empty = batch.is_empty();
        items.extend(batch);
        if items.len() > max {
            return Err(Stop::Fatal(
                "the source has more entities than an import accepts",
            ));
        }
        let next = header(&response, "x-next-page")
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|n| *n > page);
        match next {
            Some(n) if !empty => page = n,
            _ => return Ok(items),
        }
    }
}

/// A source timestamp, never later than now: the source cannot date entities in the future
/// (they would sort above everything created here).
fn rfc3339(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    time::OffsetDateTime::parse(raw, &time::format_description::well_known::Rfc3339)
        .ok()?
        .min(time::OffsetDateTime::now_utc())
        .format(&time::format_description::well_known::Rfc3339)
        .ok()
}

fn timestamp(raw: &str) -> String {
    rfc3339(Some(raw)).unwrap_or_else(|| {
        time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap_or_default()
    })
}

fn date(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let mut parts = raw.split('-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || year.len() != 4 || month.len() != 2 || day.len() != 2 {
        return None;
    }
    let month = time::Month::try_from(month.parse::<u8>().ok()?).ok()?;
    let date = time::Date::from_calendar_date(year.parse().ok()?, month, day.parse().ok()?).ok()?;
    Some(format!(
        "{:04}-{:02}-{:02}",
        date.year(),
        u8::from(date.month()),
        date.day()
    ))
}

/// Cuts text to `max` bytes on a character boundary and removes NUL characters.
fn clip(text: &str, max: usize) -> String {
    let clean: String = text.chars().filter(|c| *c != '\0').collect();
    if clean.len() <= max {
        return clean;
    }
    let mut end = max;
    while !clean.is_char_boundary(end) {
        end -= 1;
    }
    clean[..end].to_owned()
}

fn title(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).take(255).collect();
    let trimmed = clean.trim();
    if trimmed.is_empty() {
        "Untitled".into()
    } else {
        trimmed.to_owned()
    }
}

/// Resolves source users to BiGit users, following GitLab's own importer: only when the
/// importing user is an instance administrator, and only by the source's public email
/// against a local verified primary email. Never by username (anyone can register a
/// username on the source), never for a non-admin importer (who could otherwise make
/// content appear authored by anyone and probe which email belongs to whom).
struct Users {
    /// Whether this import may map at all.
    maps: bool,
    project: i64,
    by_source: HashMap<i64, Option<i64>>,
    /// Mapped users who are members of the target project (Reporter+).
    assignable: HashSet<i64>,
    lookups: usize,
}

impl Users {
    async fn new(run: &Run<'_>) -> Result<Self, Stop> {
        let maps = db::maps_users(run.pool, run.import.created_by)
            .await
            .map_err(|_| Stop::Transient("users could not be read"))?;
        Ok(Self {
            maps,
            project: run.import.project_id,
            by_source: HashMap::new(),
            assignable: HashSet::new(),
            lookups: 0,
        })
    }

    async fn resolve(&mut self, run: &Run<'_>, users: &[&User]) -> Result<(), Stop> {
        let mut pending: Vec<&User> = Vec::new();
        let mut seen = HashSet::new();
        for user in users {
            if !self.by_source.contains_key(&user.id) && seen.insert(user.id) {
                pending.push(user);
            }
        }
        if pending.is_empty() {
            return Ok(());
        }
        if !self.maps {
            for user in pending {
                self.by_source.insert(user.id, None);
            }
            return Ok(());
        }
        let mut emails: HashMap<i64, String> = HashMap::new();
        for user in &pending {
            if self.lookups >= MAX_USER_LOOKUPS {
                break;
            }
            self.lookups += 1;
            let url = format!("{}/api/v4/users/{}", run.import.source_url, user.id);
            // A missing or private profile is not an error: the user stays unmapped.
            if let Ok(response) = get(run, &url).await
                && let Ok(profile) = parse::<Profile>(&response)
                && let Some(email) = profile
                    .public_email
                    .filter(|e| e.contains('@') && e.len() <= 254)
            {
                emails.insert(user.id, email);
            }
        }
        let addresses: Vec<String> = emails.values().cloned().collect();
        let found = if addresses.is_empty() {
            Vec::new()
        } else {
            db::users(run.pool, &addresses)
                .await
                .map_err(|_| Stop::Transient("users could not be read"))?
        };
        let mut mapped = Vec::new();
        for user in pending {
            let id = emails.get(&user.id).and_then(|email| {
                found
                    .iter()
                    .find(|(_, e)| e.eq_ignore_ascii_case(email))
                    .map(|(id, _)| *id)
            });
            mapped.extend(id);
            self.by_source.insert(user.id, id);
        }
        if !mapped.is_empty() {
            let members = db::assignable(run.pool, self.project, &mapped)
                .await
                .map_err(|_| Stop::Transient("users could not be read"))?;
            self.assignable.extend(members);
        }
        Ok(())
    }

    fn get(&self, user: &User) -> Option<i64> {
        self.by_source.get(&user.id).copied().flatten()
    }

    /// The BiGit users to assign: mapped users who are members of the project.
    fn assignees(&self, users: &[User]) -> Vec<i64> {
        let mut out: Vec<i64> = users
            .iter()
            .filter_map(|u| self.get(u))
            .filter(|id| self.assignable.contains(id))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// The author of an entity, and its text with an attribution when the author is unmapped:
/// the importing user, with `*Created by: `name`*` appended (code-formatted, so it never
/// mentions anyone, and kept intact when the text is clipped).
fn attributed(users: &Users, run: &Run<'_>, author: &User, body: &str) -> (i64, String) {
    match users.get(author) {
        Some(id) => (id, clip(body, MAX_TEXT)),
        None => (
            run.import.created_by,
            with_attribution(&author.username, body),
        ),
    }
}

fn with_attribution(username: &str, body: &str) -> String {
    let name: String = username
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(255)
        .collect();
    let suffix = format!("*Created by: `{name}` (imported from GitLab)*");
    let body = clip(body, MAX_TEXT - suffix.len() - 2);
    if body.trim().is_empty() {
        suffix
    } else {
        format!("{body}\n\n{suffix}")
    }
}

pub(super) async fn repository(run: &mut Run<'_>) -> Result<(), Stop> {
    let base = project_base(run)?;
    let response = get(run, &base).await?;
    let project: Project = parse(&response)?;
    let instance = target::parse(&run.import.source_url)
        .map_err(|_| Stop::Fatal("the source URL is not allowed"))?;
    // The repository must live on the same origin as the API: a source cannot point the
    // clone (and the credentials) at another host, port or scheme.
    let url = match project.http_url_to_repo.as_deref().map(target::parse) {
        Some(Ok(repo)) if repo.origin() == instance.origin() => repo.to_string(),
        Some(_) => {
            return Err(Stop::Fatal(
                "the source repository is on another host or port",
            ));
        }
        None => format!(
            "{}/{}.git",
            run.import.source_url,
            run.import.source_project.as_deref().unwrap_or_default()
        ),
    };
    let _ = project.default_branch;
    super::repository(run, &url, true).await
}

pub(super) async fn labels(run: &mut Run<'_>) -> Result<(), Stop> {
    let base = format!("{}/labels", project_base(run)?);
    let labels: Vec<Label> = pages(run, &base, "", MAX_LABELS).await?;
    let done: HashSet<i64> = mapped(run, "label").await?.into_keys().collect();
    for label in labels.iter().filter(|l| !done.contains(&l.id)) {
        let title: String = title(&label.name).replace(',', " ");
        let color = label
            .color
            .as_deref()
            .map(str::to_ascii_lowercase)
            .filter(|c| {
                c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())
            })
            .unwrap_or_else(|| "#6699cc".into());
        let description: String = label
            .description
            .as_deref()
            .unwrap_or_default()
            .chars()
            .filter(|c| *c != '\0')
            .take(500)
            .collect();
        let saved = async {
            let mut tx = run.pool.begin().await?;
            let id =
                db::label(&mut tx, run.import.project_id, &title, &color, &description).await?;
            db::record(&mut tx, run.import.id, "label", label.id, id).await?;
            tx.commit().await
        }
        .await;
        saved.map_err(|_| Stop::Transient("a label could not be saved"))?;
        run.count("labels", 1);
        run.tick().await?;
    }
    Ok(())
}

async fn mapped(run: &Run<'_>, kind: &str) -> Result<HashMap<i64, i64>, Stop> {
    Ok(db::mapped(run.pool, run.import.id, kind)
        .await
        .map_err(|_| Stop::Transient("the import state could not be read"))?
        .into_iter()
        .collect())
}

pub(super) async fn milestones(run: &mut Run<'_>) -> Result<(), Stop> {
    let base = format!("{}/milestones", project_base(run)?);
    let milestones: Vec<Milestone> = pages(run, &base, "", MAX_MILESTONES).await?;
    let done: HashSet<i64> = mapped(run, "milestone").await?.into_keys().collect();
    for m in milestones.iter().filter(|m| !done.contains(&m.id)) {
        if m.iid <= 0 {
            run.count("skipped_milestones", 1);
            continue;
        }
        let (start, due) = (date(m.start_date.as_deref()), date(m.due_date.as_deref()));
        let (start, due) = match (start, due) {
            (Some(s), Some(d)) if s > d => (None, Some(d)),
            other => other,
        };
        let (title, description) = (
            title(&m.title),
            clip(m.description.as_deref().unwrap_or_default(), MAX_TEXT),
        );
        let (created, updated) = (timestamp(&m.created_at), timestamp(&m.updated_at));
        let state = if m.state == "closed" {
            "closed"
        } else {
            "active"
        };
        let saved = async {
            let mut tx = run.pool.begin().await?;
            let id = db::milestone(
                &mut tx,
                run.import.project_id,
                &db::NewMilestone {
                    iid: m.iid,
                    title: &title,
                    description: &description,
                    state,
                    start_date: start.as_deref(),
                    due_date: due.as_deref(),
                    created_at: &created,
                    updated_at: &updated,
                },
            )
            .await?;
            if let Some(id) = id {
                db::record(&mut tx, run.import.id, "milestone", m.id, id).await?;
            }
            tx.commit().await?;
            Ok::<_, bigit_db::Error>(id.is_some())
        }
        .await;
        match saved {
            Ok(true) => run.count("milestones", 1),
            Ok(false) => run.count("skipped_milestones", 1),
            Err(_) => return Err(Stop::Transient("a milestone could not be saved")),
        }
        run.tick().await?;
    }
    Ok(())
}

/// Label ids by title, for linking.
async fn label_ids(run: &Run<'_>) -> Result<HashMap<String, i64>, Stop> {
    Ok(db::project_labels(run.pool, run.import.project_id)
        .await
        .map_err(|_| Stop::Transient("labels could not be read"))?
        .into_iter()
        .map(|(id, title)| (title, id))
        .collect())
}

fn label_list(names: &[String], ids: &HashMap<String, i64>) -> Vec<i64> {
    let mut out: Vec<i64> = names
        .iter()
        .filter_map(|n| ids.get(&title(n).replace(',', " ")).copied())
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// A discussion: whether it is a single comment, and its notes as (author, body, created, updated).
type Thread = (bool, Vec<(i64, String, String, String)>);

async fn discussions(run: &Run<'_>, users: &mut Users, url: &str) -> Result<Vec<Thread>, Stop> {
    let threads: Vec<Discussion> = pages(run, url, "", MAX_NOTES).await?;
    let authors: Vec<&User> = threads
        .iter()
        .flat_map(|d| d.notes.iter().map(|n| &n.author))
        .collect();
    users.resolve(run, &authors).await?;
    let mut out = Vec::new();
    for thread in &threads {
        let notes: Vec<_> = thread
            .notes
            .iter()
            .filter(|n| !n.system && !n.body.trim().is_empty())
            .map(|n| {
                let (author, body) = attributed(users, run, &n.author, &n.body);
                (
                    author,
                    body,
                    timestamp(&n.created_at),
                    timestamp(&n.updated_at),
                )
            })
            .collect();
        if !notes.is_empty() {
            out.push((thread.individual_note, notes));
        }
    }
    Ok(out)
}

async fn save_discussions(
    tx: &mut bigit_db::PgConnection,
    project: i64,
    kind: &str,
    id: i64,
    threads: &[Thread],
) -> std::result::Result<usize, bigit_db::Error> {
    let mut count = 0;
    for (individual, notes) in threads {
        let notes: Vec<db::NewNote<'_>> = notes
            .iter()
            .map(|(author, body, created, updated)| db::NewNote {
                author_id: *author,
                body,
                created_at: created,
                updated_at: updated,
            })
            .collect();
        count += notes.len();
        db::discussion(tx, project, kind, id, *individual, &notes).await?;
    }
    Ok(count)
}

pub(super) async fn issues(run: &mut Run<'_>) -> Result<(), Stop> {
    let base = format!("{}/issues", project_base(run)?);
    let issues: Vec<Issue> = pages(
        run,
        &base,
        "scope=all&order_by=created_at&sort=asc",
        MAX_ISSUES,
    )
    .await?;
    let done: HashSet<i64> = mapped(run, "issue").await?.into_keys().collect();
    let milestones = mapped(run, "milestone").await?;
    let labels = label_ids(run).await?;
    let mut users = Users::new(run).await?;
    for issue in issues.iter().filter(|i| !done.contains(&i.id)) {
        if issue.iid <= 0 {
            run.count("skipped_issues", 1);
            continue;
        }
        let mut people: Vec<&User> = vec![&issue.author];
        people.extend(issue.assignees.iter());
        users.resolve(run, &people).await?;
        let threads = discussions(
            run,
            &mut users,
            &format!("{base}/{}/discussions", issue.iid),
        )
        .await?;
        let (author, description) = attributed(
            &users,
            run,
            &issue.author,
            issue.description.as_deref().unwrap_or_default(),
        );
        let assignees = users.assignees(&issue.assignees);
        let label_ids = label_list(&issue.labels, &labels);
        let title = title(&issue.title);
        let (created, updated) = (timestamp(&issue.created_at), timestamp(&issue.updated_at));
        let closed_at = rfc3339(issue.closed_at.as_deref());
        let due = date(issue.due_date.as_deref());
        let project = run.import.project_id;
        let saved = async {
            let mut tx = run.pool.begin().await?;
            let id = db::issue(
                &mut tx,
                project,
                &db::NewIssue {
                    iid: issue.iid,
                    title: &title,
                    description: &description,
                    author_id: author,
                    closed: issue.state == "closed",
                    confidential: issue.confidential,
                    milestone_id: issue
                        .milestone
                        .as_ref()
                        .and_then(|m| milestones.get(&m.id).copied()),
                    due_date: due.as_deref(),
                    closed_at: closed_at.as_deref(),
                    created_at: &created,
                    updated_at: &updated,
                    assignees: &assignees,
                    labels: &label_ids,
                },
            )
            .await?;
            let notes = match id {
                Some(id) => {
                    let notes = save_discussions(&mut tx, project, "issue", id, &threads).await?;
                    db::record(&mut tx, run.import.id, "issue", issue.id, id).await?;
                    Some(notes)
                }
                None => None,
            };
            tx.commit().await?;
            Ok::<_, bigit_db::Error>(notes)
        }
        .await;
        match saved {
            Ok(Some(notes)) => {
                run.count("issues", 1);
                run.count("notes", notes as i64);
            }
            Ok(None) => run.count("skipped_issues", 1),
            Err(_) => return Err(Stop::Transient("an issue could not be saved")),
        }
        run.tick().await?;
    }
    Ok(())
}

fn oid(value: Option<&str>) -> Option<String> {
    value
        .filter(|v| bigit_core::refs::oid(v) && *v != bigit_core::refs::ZERO)
        .map(str::to_owned)
}

pub(super) async fn merge_requests(run: &mut Run<'_>) -> Result<(), Stop> {
    let base = format!("{}/merge_requests", project_base(run)?);
    let requests: Vec<MergeRequest> = pages(
        run,
        &base,
        "state=all&scope=all&order_by=created_at&sort=asc",
        MAX_MERGE_REQUESTS,
    )
    .await?;
    let done: HashSet<i64> = mapped(run, "merge_request").await?.into_keys().collect();
    let milestones = mapped(run, "milestone").await?;
    let labels = label_ids(run).await?;
    let mut users = Users::new(run).await?;
    let project = run.import.project_id;
    for mr in requests.iter().filter(|m| !done.contains(&m.id)) {
        // Only merge requests within the project: fork sources are not imported.
        let same_project =
            mr.source_project_id.is_none() || mr.source_project_id == mr.target_project_id;
        let refs = mr.diff_refs.as_ref();
        let head = oid(refs
            .and_then(|r| r.head_sha.as_deref())
            .or(mr.sha.as_deref()));
        let base_sha = oid(refs.and_then(|r| r.base_sha.as_deref()));
        let start = oid(refs.and_then(|r| r.start_sha.as_deref())).or_else(|| base_sha.clone());
        let branches_ok = bigit_core::refs::valid(&mr.source_branch, false)
            && bigit_core::refs::valid(&mr.target_branch, false)
            && mr.source_branch.len() <= 255
            && mr.target_branch.len() <= 255;
        let (Some(head), Some(base_sha), Some(start), true, true, true) =
            (head, base_sha, start, same_project, branches_ok, mr.iid > 0)
        else {
            run.count("skipped_merge_requests", 1);
            continue;
        };
        // The commits must have been fetched (branches or merge request heads).
        let check = (head.clone(), base_sha.clone(), start.clone());
        let counted = crate::refs::storage::run(move || {
            let repo = crate::refs::storage::root(project)?;
            let present = [&check.0, &check.1, &check.2]
                .iter()
                .all(|sha| git::has_commit(&repo, sha).unwrap_or(false));
            Ok(present
                .then(|| git::count_commits(&repo, &check.1, &check.0).ok())
                .flatten())
        })
        .await
        .map_err(|_| Stop::Transient("the repository could not be read"))?;
        let Some(commits) = counted else {
            run.count("skipped_merge_requests", 1);
            continue;
        };
        let mut people: Vec<&User> = vec![&mr.author];
        people.extend(mr.assignees.iter());
        users.resolve(run, &people).await?;
        let threads =
            discussions(run, &mut users, &format!("{base}/{}/discussions", mr.iid)).await?;
        let (author, description) = attributed(
            &users,
            run,
            &mr.author,
            mr.description.as_deref().unwrap_or_default(),
        );
        let assignees = users.assignees(&mr.assignees);
        let label_ids = label_list(&mr.labels, &labels);
        let title = title(&mr.title);
        let state = match mr.state.as_str() {
            "merged" => "merged",
            "closed" => "closed",
            _ => "opened",
        };
        let merge_commit = oid(mr
            .merge_commit_sha
            .as_deref()
            .or(mr.squash_commit_sha.as_deref()));
        let (created, updated) = (timestamp(&mr.created_at), timestamp(&mr.updated_at));
        let (merged_at, closed_at) = (
            rfc3339(mr.merged_at.as_deref()),
            rfc3339(mr.closed_at.as_deref()),
        );
        let saved = async {
            let mut tx = run.pool.begin().await?;
            let id = db::merge_request(
                &mut tx,
                project,
                &db::NewMergeRequest {
                    iid: mr.iid,
                    title: &title,
                    description: &description,
                    author_id: author,
                    source_branch: &mr.source_branch,
                    target_branch: &mr.target_branch,
                    state,
                    draft: mr.draft || mr.work_in_progress,
                    head_sha: &head,
                    base_sha: &base_sha,
                    start_sha: &start,
                    commits_count: i32::try_from(commits).unwrap_or(i32::MAX),
                    merge_commit_sha: merge_commit.as_deref(),
                    milestone_id: mr
                        .milestone
                        .as_ref()
                        .and_then(|m| milestones.get(&m.id).copied()),
                    merged_at: merged_at.as_deref(),
                    closed_at: closed_at.as_deref(),
                    created_at: &created,
                    updated_at: &updated,
                    assignees: &assignees,
                    labels: &label_ids,
                },
            )
            .await?;
            let notes = match id {
                Some(id) => {
                    let notes = save_discussions(&mut tx, project, "mr", id, &threads).await?;
                    db::record(&mut tx, run.import.id, "merge_request", mr.id, id).await?;
                    Some(notes)
                }
                None => None,
            };
            tx.commit().await?;
            Ok::<_, bigit_db::Error>(notes)
        }
        .await;
        match saved {
            Ok(Some(notes)) => {
                run.count("merge_requests", 1);
                run.count("notes", notes as i64);
            }
            Ok(None) => run.count("skipped_merge_requests", 1),
            Err(_) => return Err(Stop::Transient("a merge request could not be saved")),
        }
        run.tick().await?;
    }
    Ok(())
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn imported_timestamps_are_not_in_the_future() {
        let future = timestamp("2999-01-01T00:00:00Z");
        let parsed =
            time::OffsetDateTime::parse(&future, &time::format_description::well_known::Rfc3339)
                .unwrap();
        assert!(parsed <= time::OffsetDateTime::now_utc(), "{future}");
        assert!(rfc3339(Some("2999-01-01T00:00:00Z")).unwrap().as_str() < "2999");
        assert_eq!(timestamp("2020-01-02T09:30:00Z"), "2020-01-02T09:30:00Z");
    }

    #[test]
    fn attribution_is_appended_and_survives_clipping() {
        let text = with_attribution("ev<i>l `x`", "hello");
        assert_eq!(
            text,
            "hello\n\n*Created by: `evilx` (imported from GitLab)*"
        );
        assert_eq!(
            with_attribution("bob", "  "),
            "*Created by: `bob` (imported from GitLab)*"
        );
        let long = with_attribution("bob", &"a".repeat(MAX_TEXT * 2));
        assert!(long.len() <= MAX_TEXT);
        assert!(long.ends_with("*Created by: `bob` (imported from GitLab)*"));
    }
}
