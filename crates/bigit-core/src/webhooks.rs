//! Webhook rules (HOOK-1), following GitLab's project and group hooks: event triggers,
//! the push branch filter, who may manage hooks, retries, and automatic disabling after
//! consecutive failures (GitLab's `WebHooks::AutoDisabling`).

/// A hook trigger. The names are GitLab's API field names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Event {
    Push,
    TagPush,
    Issues,
    ConfidentialIssues,
    Note,
    ConfidentialNote,
    MergeRequests,
    Pipeline,
    Job,
}

impl Event {
    pub const ALL: [Event; 9] = [
        Self::Push,
        Self::TagPush,
        Self::Issues,
        Self::ConfidentialIssues,
        Self::Note,
        Self::ConfidentialNote,
        Self::MergeRequests,
        Self::Pipeline,
        Self::Job,
    ];

    /// The hook field and stored trigger name (`push_events`, …).
    pub fn field(self) -> &'static str {
        match self {
            Self::Push => "push_events",
            Self::TagPush => "tag_push_events",
            Self::Issues => "issues_events",
            Self::ConfidentialIssues => "confidential_issues_events",
            Self::Note => "note_events",
            Self::ConfidentialNote => "confidential_note_events",
            Self::MergeRequests => "merge_requests_events",
            Self::Pipeline => "pipeline_events",
            Self::Job => "job_events",
        }
    }

    pub fn parse(field: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.field() == field)
    }

    /// The `X-BiGit-Event` header value (GitLab's `X-Gitlab-Event` names).
    pub fn header(self) -> &'static str {
        match self {
            Self::Push => "Push Hook",
            Self::TagPush => "Tag Push Hook",
            Self::Issues => "Issue Hook",
            Self::ConfidentialIssues => "Confidential Issue Hook",
            Self::Note => "Note Hook",
            Self::ConfidentialNote => "Confidential Note Hook",
            Self::MergeRequests => "Merge Request Hook",
            Self::Pipeline => "Pipeline Hook",
            Self::Job => "Job Hook",
        }
    }
}

/// How `push_events_branch_filter` is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strategy {
    /// A branch name, or a pattern where `*` matches any characters (protected-branch
    /// syntax). An empty filter matches every branch.
    Wildcard,
    /// A regular expression (linear-time engine) that must match the whole name.
    Regex,
    AllBranches,
}

impl Strategy {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "wildcard" => Some(Self::Wildcard),
            "regex" => Some(Self::Regex),
            "all_branches" => Some(Self::AllBranches),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Wildcard => "wildcard",
            Self::Regex => "regex",
            Self::AllBranches => "all_branches",
        }
    }
}

/// Longest branch filter.
pub const MAX_FILTER: usize = 1000;

fn regex(pattern: &str) -> Option<regex::Regex> {
    regex::RegexBuilder::new(&format!("^(?:{pattern})$"))
        .size_limit(1 << 20)
        .dfa_size_limit(1 << 20)
        .nest_limit(64)
        .build()
        .ok()
}

/// Whether a filter can be stored.
pub fn filter_valid(strategy: Strategy, pattern: &str) -> bool {
    pattern.len() <= MAX_FILTER
        && !pattern.chars().any(char::is_control)
        && match strategy {
            Strategy::Wildcard => pattern.is_empty() || crate::refs::valid(pattern, true),
            Strategy::Regex => !pattern.is_empty() && regex(pattern).is_some(),
            Strategy::AllBranches => pattern.is_empty(),
        }
}

/// Whether a push to `branch` passes the filter (tags and other events are not filtered).
pub fn branch_matches(strategy: Strategy, pattern: &str, branch: &str) -> bool {
    match strategy {
        Strategy::AllBranches => true,
        Strategy::Wildcard => pattern.is_empty() || crate::refs::matches(pattern, branch),
        Strategy::Regex => regex(pattern).is_some_and(|r| r.is_match(branch)),
    }
}

/// Project hooks need Maintainer, group hooks Owner (GitLab).
pub fn can_manage(level: i16, group: bool) -> bool {
    if group { level >= 50 } else { level >= 40 }
}

/// Hooks per project or group (GitLab's default plan limit is 100 for projects).
pub const MAX_HOOKS: i64 = 100;

/// Attempts per delivery, including the first.
pub const MAX_ATTEMPTS: i32 = 4;

/// Seconds to wait after failed attempt `attempt` (1-based) before the next one; `None`
/// when no attempt is left.
pub fn retry_delay(attempt: i32) -> Option<i64> {
    match attempt {
        1 => Some(60),
        2 => Some(600),
        3 => Some(3600),
        _ => None,
    }
}

/// Whether a failed attempt is worth repeating: network trouble, timeouts, server errors
/// and throttling. Blocked destinations, invalid URLs and client errors are final.
pub fn retryable(class: &str, status: Option<u16>) -> bool {
    match class {
        "dns" | "connect" | "tls" | "timeout" | "protocol" => true,
        "http_status" => status.is_some_and(|s| s >= 500 || s == 408 || s == 429),
        _ => false,
    }
}

/// Consecutive failures after which a hook pauses (GitLab: 4).
pub const TEMPORARY_THRESHOLD: i32 = 4;
/// Consecutive failures after which a hook stays disabled until it is saved or tested
/// again (GitLab: 40).
pub const PERMANENT_THRESHOLD: i32 = 40;

/// How long a hook pauses after `failures` consecutive failures: one minute after the
/// fourth, doubling up to a day; `None` below the threshold.
pub fn pause_seconds(failures: i32) -> Option<i64> {
    if failures < TEMPORARY_THRESHOLD {
        return None;
    }
    let exponent = u32::try_from(failures - TEMPORARY_THRESHOLD)
        .unwrap_or(0)
        .min(20);
    Some((60i64 << exponent).min(86_400))
}

/// GitLab's `alert_status`: `executable`, `temporarily_disabled` or `disabled`.
pub fn alert_status(failures: i32, paused: bool) -> &'static str {
    if failures >= PERMANENT_THRESHOLD {
        "disabled"
    } else if paused {
        "temporarily_disabled"
    } else {
        "executable"
    }
}

/// Secret token length bounds.
pub fn token_valid(token: &str) -> bool {
    (8..=256).contains(&token.chars().count()) && !token.chars().any(char::is_control)
}

/// Optional name (255) and description (2048) without control characters except newlines
/// in the description.
pub fn text_valid(value: &str, max: usize, multiline: bool) -> bool {
    value.chars().count() <= max
        && !value
            .chars()
            .any(|c| c.is_control() && !(multiline && (c == '\n' || c == '\r' || c == '\t')))
}

/// Delivery headers.
pub mod headers {
    pub const EVENT: &str = "x-bigit-event";
    pub const DELIVERY: &str = "x-bigit-delivery";
    pub const TIMESTAMP: &str = "x-bigit-timestamp";
    /// `sha256=<hex HMAC-SHA256(secret, raw body)>`.
    pub const SIGNATURE: &str = "x-bigit-signature";
    /// `t=<timestamp>,sha256=<hex HMAC-SHA256(secret, "<timestamp>.<delivery>.<raw body>")>`:
    /// binds the timestamp and delivery id, so receivers can refuse replays.
    pub const SIGNATURE_V2: &str = "x-bigit-signature-v2";
    pub const HOOK_ID: &str = "x-bigit-webhook-id";
}

/// The string signed by [`headers::SIGNATURE_V2`].
pub fn signed_v2(timestamp: i64, delivery: &str, body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 64);
    out.extend_from_slice(timestamp.to_string().as_bytes());
    out.push(b'.');
    out.extend_from_slice(delivery.as_bytes());
    out.push(b'.');
    out.extend_from_slice(body);
    out
}

/// Lowercase hexadecimal.
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[usize::from(b >> 4)] as char);
        s.push(DIGITS[usize::from(b & 15)] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_round_trip() {
        for e in Event::ALL {
            assert_eq!(Event::parse(e.field()), Some(e));
            assert!(e.header().ends_with("Hook"));
        }
        assert_eq!(Event::parse("wiki_page_events"), None);
    }

    #[test]
    fn branch_filters() {
        use Strategy::*;
        assert!(branch_matches(Wildcard, "", "anything"));
        assert!(branch_matches(Wildcard, "main", "main"));
        assert!(!branch_matches(Wildcard, "main", "main2"));
        assert!(branch_matches(Wildcard, "release/*", "release/1.0"));
        assert!(!branch_matches(Wildcard, "release/*", "hotfix/1"));
        assert!(branch_matches(Regex, "feat-[0-9]+", "feat-12"));
        assert!(!branch_matches(Regex, "feat-[0-9]+", "xfeat-12"));
        assert!(branch_matches(AllBranches, "", "x"));
        assert!(filter_valid(Wildcard, "release/*"));
        assert!(!filter_valid(Wildcard, "bad..name"));
        assert!(!filter_valid(Regex, "("));
        assert!(!filter_valid(Regex, ""));
        assert!(!filter_valid(AllBranches, "main"));
        assert!(!filter_valid(Regex, &"a".repeat(MAX_FILTER + 1)));
        // Huge repetition is refused by the size limit, never backtracks.
        assert!(!filter_valid(Regex, "(a{1000}){1000}"));
    }

    #[test]
    fn roles_retries_and_pauses() {
        assert!(!can_manage(30, false));
        assert!(can_manage(40, false));
        assert!(!can_manage(40, true));
        assert!(can_manage(50, true));
        assert_eq!(retry_delay(1), Some(60));
        assert_eq!(retry_delay(MAX_ATTEMPTS), None);
        assert!(retryable("timeout", None));
        assert!(retryable("http_status", Some(503)));
        assert!(retryable("http_status", Some(429)));
        assert!(!retryable("http_status", Some(404)));
        assert!(!retryable("blocked", None));
        assert_eq!(pause_seconds(3), None);
        assert_eq!(pause_seconds(4), Some(60));
        assert_eq!(pause_seconds(5), Some(120));
        assert_eq!(pause_seconds(39), Some(86_400));
        assert_eq!(pause_seconds(i32::MAX), Some(86_400));
        assert_eq!(alert_status(0, false), "executable");
        assert_eq!(alert_status(5, true), "temporarily_disabled");
        assert_eq!(alert_status(40, true), "disabled");
    }

    #[test]
    fn signing_input_and_hex() {
        assert_eq!(signed_v2(10, "d", b"{}"), b"10.d.{}".to_vec());
        assert_eq!(hex(&[0, 15, 255]), "000fff");
        assert!(token_valid("12345678"));
        assert!(!token_valid("short"));
        assert!(!token_valid("bad\ntoken1"));
        assert!(text_valid("line\nline", 20, true));
        assert!(!text_valid("line\nline", 20, false));
    }
}
