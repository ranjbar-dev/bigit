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
    /// `project:<id>:pipelines`: a project's pipeline list (created or changed status).
    ProjectPipelines(i64),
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
        if let Some(id) = value
            .strip_prefix("project:")
            .and_then(|rest| rest.strip_suffix(":pipelines"))
        {
            return positive_id(id).map(Self::ProjectPipelines);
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
            Self::ProjectPipelines(id) => format!("project:{id}:pipelines"),
        }
    }
}

/// Parse `topics=a,b,c`: 1 to `MAX_TOPICS` distinct, well-formed topics.
pub fn topics(list: &str) -> Option<Vec<Topic>> {
    if list.len() > MAX_TOPICS * 32 {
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
    ProjectPipelines(i64),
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
            Topic::ProjectPipelines(id) => Self::ProjectPipelines(id),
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
            Self::ProjectPipelines(id) => Topic::ProjectPipelines(id),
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
        ("project", Change::Pipelines) => Channel::ProjectPipelines(id),
        _ => return None,
    };
    Some((channel, change))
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
        assert_eq!(
            change("project:7:pipelines"),
            Some((Channel::ProjectPipelines(7), Change::Pipelines))
        );
        assert_eq!(change("project:7:updated"), None);
        assert_eq!(
            topics("project:7:pipelines,pipeline:1"),
            Some(vec![Topic::ProjectPipelines(7), Topic::Pipeline(1)])
        );
        assert_eq!(Topic::ProjectPipelines(7).name(), "project:7:pipelines");
        for bad in [
            "project:0:pipelines",
            "project:7",
            "project:x:pipelines",
            "project:7:jobs",
        ] {
            assert_eq!(Topic::parse(bad), None, "{bad}");
        }
        assert_eq!(Channel::of(Topic::Todos, 8), Channel::Todos(8));
        assert_eq!(Channel::Todos(8).topic(), Topic::Todos);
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
