//! Tag cleanup policies (PRD REG-5), evaluated the way GitLab's cleanup policy service does:
//!
//! 1. Only tags whose whole name matches `name_regex_delete` are candidates (no delete
//!    pattern: nothing is deleted).
//! 2. Tags matching `name_regex_keep` and the `latest` tag are always kept.
//! 3. Of the remaining candidates, the `keep_n` most recently pushed are kept.
//! 4. Only candidates pushed more than `older_than_days` ago are deleted.
//!
//! Patterns use the `regex` crate (linear time, no backtracking) with size limits and are
//! anchored to the whole tag name.

use regex::{Regex, RegexBuilder};

/// Longest accepted pattern.
pub const MAX_PATTERN: usize = 255;
/// Accepted `keep_n` values.
pub const KEEP_N: [i32; 6] = [1, 5, 10, 25, 50, 100];
/// Accepted `older_than_days` values.
pub const OLDER_THAN_DAYS: [i32; 5] = [7, 14, 30, 60, 90];
/// Accepted cadences and their period in days.
pub const CADENCES: [(&str, i32); 5] = [
    ("1d", 1),
    ("7d", 7),
    ("14d", 14),
    ("1month", 30),
    ("3month", 90),
];

/// The policy is invalid (the message names the field).
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid cleanup policy: {0}")]
pub struct InvalidPolicy(pub &'static str);

/// A policy's rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Rules {
    pub keep_n: Option<i32>,
    pub older_than_days: Option<i32>,
    pub name_regex_delete: Option<String>,
    pub name_regex_keep: Option<String>,
}

/// Compiled rules.
#[derive(Debug, Clone)]
pub struct Compiled {
    delete: Option<Regex>,
    keep: Option<Regex>,
    keep_n: usize,
    older_than_seconds: Option<i64>,
}

fn pattern(text: &Option<String>, field: &'static str) -> Result<Option<Regex>, InvalidPolicy> {
    let Some(p) = text.as_deref().filter(|p| !p.is_empty()) else {
        return Ok(None);
    };
    if p.len() > MAX_PATTERN || p.chars().any(char::is_control) {
        return Err(InvalidPolicy(field));
    }
    RegexBuilder::new(&format!("^(?:{p})$"))
        .size_limit(1 << 16)
        .dfa_size_limit(1 << 20)
        .nest_limit(32)
        .build()
        .map(Some)
        .map_err(|_| InvalidPolicy(field))
}

/// Validate and compile the rules.
pub fn compile(rules: &Rules) -> Result<Compiled, InvalidPolicy> {
    if rules.keep_n.is_some_and(|n| !KEEP_N.contains(&n)) {
        return Err(InvalidPolicy("keep_n"));
    }
    if rules
        .older_than_days
        .is_some_and(|d| !OLDER_THAN_DAYS.contains(&d))
    {
        return Err(InvalidPolicy("older_than"));
    }
    Ok(Compiled {
        delete: pattern(&rules.name_regex_delete, "name_regex")?,
        keep: pattern(&rules.name_regex_keep, "name_regex_keep")?,
        keep_n: rules.keep_n.unwrap_or(0).max(0) as usize,
        older_than_seconds: rules.older_than_days.map(|d| i64::from(d) * 86_400),
    })
}

/// Whether a cadence is valid; returns its period in days.
pub fn cadence_days(cadence: &str) -> Option<i32> {
    CADENCES
        .iter()
        .find(|(c, _)| *c == cadence)
        .map(|(_, d)| *d)
}

/// A tag of one repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    /// When it was last pushed (Unix seconds).
    pub pushed_at: i64,
}

/// The indexes (into `tags`) of the tags the policy deletes at time `now`.
pub fn select(rules: &Compiled, tags: &[Tag], now: i64) -> Vec<usize> {
    let Some(delete) = &rules.delete else {
        return Vec::new();
    };
    let mut candidates: Vec<usize> = (0..tags.len())
        .filter(|&i| {
            let name = tags[i].name.as_str();
            name != "latest"
                && delete.is_match(name)
                && !rules.keep.as_ref().is_some_and(|k| k.is_match(name))
        })
        .collect();
    // Newest first; ties broken by name so the result is deterministic.
    candidates.sort_by(|&a, &b| {
        tags[b]
            .pushed_at
            .cmp(&tags[a].pushed_at)
            .then_with(|| tags[a].name.cmp(&tags[b].name))
    });
    candidates
        .into_iter()
        .skip(rules.keep_n)
        .filter(|&i| {
            rules
                .older_than_seconds
                .is_none_or(|age| tags[i].pushed_at < now - age)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(list: &[(&str, i64)]) -> Vec<Tag> {
        list.iter()
            .map(|(n, t)| Tag {
                name: (*n).into(),
                pushed_at: *t,
            })
            .collect()
    }

    fn names(t: &[Tag], idx: Vec<usize>) -> Vec<String> {
        let mut v: Vec<String> = idx.into_iter().map(|i| t[i].name.clone()).collect();
        v.sort();
        v
    }

    #[test]
    fn evaluates_like_gitlab() {
        let day = 86_400;
        let now = 100 * day;
        let t = tags(&[
            ("latest", 0),
            ("v1", now - 60 * day),
            ("v2", now - 40 * day),
            ("v3", now - 20 * day),
            ("v4", now - day),
            ("stable", now - 90 * day),
            ("main-abc", now - 50 * day),
        ]);
        let all = Rules {
            name_regex_delete: Some(".*".into()),
            ..Default::default()
        };
        assert_eq!(
            names(&t, select(&compile(&all).unwrap(), &t, now)),
            vec!["main-abc", "stable", "v1", "v2", "v3", "v4"]
        );
        let r = Rules {
            keep_n: Some(1),
            older_than_days: Some(30),
            name_regex_delete: Some("v.*".into()),
            name_regex_keep: Some("v1".into()),
        };
        // v4 is the newest candidate (kept), v1 matches keep, v3 is too young.
        assert_eq!(
            names(&t, select(&compile(&r).unwrap(), &t, now)),
            vec!["v2"]
        );
        // Anchored: "v" alone matches no tag.
        let r = Rules {
            name_regex_delete: Some("v".into()),
            ..Default::default()
        };
        assert!(select(&compile(&r).unwrap(), &t, now).is_empty());
        // No delete pattern: nothing.
        assert!(select(&compile(&Rules::default()).unwrap(), &t, now).is_empty());
    }

    #[test]
    fn rejects_bad_rules() {
        for r in [
            Rules {
                keep_n: Some(3),
                ..Default::default()
            },
            Rules {
                older_than_days: Some(1),
                ..Default::default()
            },
            Rules {
                name_regex_delete: Some("(".into()),
                ..Default::default()
            },
            Rules {
                name_regex_keep: Some("a".repeat(300)),
                ..Default::default()
            },
            Rules {
                name_regex_delete: Some("(a{1000}){1000}".into()),
                ..Default::default()
            },
        ] {
            assert!(compile(&r).is_err(), "{r:?}");
        }
        assert_eq!(cadence_days("7d"), Some(7));
        assert_eq!(cadence_days("2d"), None);
    }
}
