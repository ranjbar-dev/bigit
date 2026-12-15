//! Commit authors and committers as accounts (GitLab CE's `Commit#author`, which looks up
//! a user by any confirmed email). One batched statement per page of commits.
//!
//! Privacy: only verified addresses of active accounts match, the response carries the
//! public `UserRef` (never an email the commit did not already show), and anonymous
//! viewers get no matches, since they cannot see user accounts or avatars either.
use bigit_db::PgPool;
use bigit_db::issues as db;
use bigit_server::planning::UserRef;
use std::collections::{BTreeSet, HashMap};

/// The most addresses one lookup takes (100 commits with distinct author and committer).
const MAX_EMAILS: usize = 200;

pub(crate) struct Matches(HashMap<String, UserRef>);

impl Matches {
    pub(crate) fn get(&self, email: &str) -> Option<UserRef> {
        self.0.get(&email.to_lowercase()).cloned()
    }
}

/// Resolves `emails` for `viewer` (`0` is anonymous).
pub(crate) async fn resolve<'a>(
    pool: &PgPool,
    viewer: i64,
    emails: impl IntoIterator<Item = &'a str>,
) -> Result<Matches, bigit_db::Error> {
    if viewer <= 0 {
        return Ok(Matches(HashMap::new()));
    }
    let wanted: Vec<String> = emails
        .into_iter()
        .filter(|e| e.contains('@') && e.len() <= 320)
        .map(str::to_lowercase)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .take(MAX_EMAILS)
        .collect();
    let rows = db::by_verified_emails(pool, &wanted).await?;
    Ok(Matches(
        rows.into_iter()
            .map(|r| {
                (
                    r.email,
                    UserRef {
                        id: r.user.id,
                        username: r.user.username,
                        name: r.user.name,
                        avatar_path: r.user.avatar_path,
                        is_bot: r.user.is_bot,
                    },
                )
            })
            .collect(),
    ))
}

/// Fills `author_user` and `committer_user` of `commits`.
pub(crate) async fn attach(
    pool: &PgPool,
    viewer: i64,
    commits: &mut [&mut bigit_server::repository::Commit],
) -> Result<(), bigit_db::Error> {
    let found = resolve(
        pool,
        viewer,
        commits
            .iter()
            .flat_map(|c| [c.author_email.as_str(), c.committer_email.as_str()]),
    )
    .await?;
    for c in commits.iter_mut() {
        c.author_user = found.get(&c.author_email);
        c.committer_user = found.get(&c.committer_email);
    }
    Ok(())
}
