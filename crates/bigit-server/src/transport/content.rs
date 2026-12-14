//! Git over HTTP and SSH for wiki and snippet repositories.
//!
//! Paths: `/<project>.wiki.git` (the project's wiki), `/snippets/<id>.git` (a personal
//! snippet) and `/<project>/snippets/<id>.git` (a project snippet). Project paths never
//! contain a dot or end in an all-digit segment, so these cannot name a project.
//!
//! Credentials: passwords and personal access tokens only; project, deploy and CI job
//! tokens are scoped to the project repository and are refused here.
//!
//! Access: a wiki is read by readers of the project (Guest+, or any signed-in user on an
//! internal project) while it is enabled, and pushed by Developers+ on an active project.
//! A snippet is read by whoever `snippet_visible` allows and pushed by its author or a
//! Maintainer+ of its project. Pushes may only move `main` forward or create it, and the
//! pushed tree is checked: wiki pages (`*.md` with valid slugs) and attachments
//! (`uploads/<secret>/<name>`) of regular files up to 10 MiB; one to ten flat regular
//! snippet files up to 1 MiB. Snippet pushes refresh the snippet's file list.
use super::{HIDDEN, Repo};
use axum::http::StatusCode as Status;
#[cfg(any(unix, test))]
use bigit_core::wiki as names;
use bigit_db::{PgPool, git as db, snippets, wikis};
#[cfg(any(unix, test))]
use {
    bigit_git::write,
    bigit_server::repository::{HookInput, HookResult},
    std::path::{Path, PathBuf},
};

const DENIED: Status = Status::FORBIDDEN;
const FAIL: Status = Status::INTERNAL_SERVER_ERROR;
/// Most entries in a pushed wiki tree.
#[cfg(any(unix, test))]
const MAX_WIKI_FILES: usize = 10_000;

/// What a Git path names.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Target<'a> {
    Project(&'a str),
    Wiki(&'a str),
    Snippet { project: Option<&'a str>, id: i64 },
}

fn snippet_id(segment: &str) -> Option<i64> {
    if segment.is_empty()
        || segment.len() > 18
        || segment.starts_with('0')
        || !segment.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    segment.parse().ok()
}

/// Classify the path before `.git`, validating any project path in it.
pub(super) fn target(path: &str) -> Option<Target<'_>> {
    if let Some(project) = path.strip_suffix(".wiki") {
        return super::path_ok(project).then_some(Target::Wiki(project));
    }
    if let Some((owner, last)) = path.rsplit_once('/')
        && let Some(id) = snippet_id(last)
    {
        if owner == "snippets" {
            return Some(Target::Snippet { project: None, id });
        }
        let project = owner.strip_suffix("/snippets")?;
        return super::path_ok(project).then_some(Target::Snippet {
            project: Some(project),
            id,
        });
    }
    super::path_ok(path).then_some(Target::Project(path))
}

/// Project, deploy and CI job tokens only open project repositories.
pub(super) fn credential_allowed(secret: &str) -> bool {
    !["bgp_", "bgd_", "bgj_"]
        .iter()
        .any(|prefix| secret.starts_with(prefix))
}

/// Authorize `user` for a wiki or snippet repository: `(id, kind)` where `id` is the
/// project (wiki) or the snippet. Hidden is 404; readable but not writable is 403.
pub(super) async fn resolve(
    pool: &PgPool,
    user: i64,
    target: &Target<'_>,
    write: bool,
) -> Result<(i64, Repo), Status> {
    match *target {
        Target::Project(_) => Err(HIDDEN),
        Target::Wiki(path) => {
            let project = db::project_id(pool, path)
                .await
                .map_err(|_| FAIL)?
                .ok_or(HIDDEN)?;
            let access = wikis::git_access(pool, user, project)
                .await
                .map_err(|_| FAIL)?
                .ok_or(HIDDEN)?;
            if access.level < 10 && !access.internal {
                return Err(HIDDEN);
            }
            if write && (access.level < 30 || access.archived) {
                return Err(DENIED);
            }
            Ok((project, Repo::Wiki))
        }
        Target::Snippet { project, id } => {
            let access = snippets::git_access(pool, user, id)
                .await
                .map_err(|_| FAIL)?
                .ok_or(HIDDEN)?;
            match (project, access.project_id) {
                (None, None) => {}
                (Some(path), Some(owner)) => {
                    let found = db::project_id(pool, path).await.map_err(|_| FAIL)?;
                    if found != Some(owner) {
                        return Err(HIDDEN);
                    }
                }
                _ => return Err(HIDDEN),
            }
            if write && (access.archived || (access.author_id != user && access.level < 40)) {
                return Err(DENIED);
            }
            Ok((id, Repo::Snippet))
        }
    }
}

#[cfg(any(unix, test))]
/// Why a pushed tree is refused, or `None` when it is acceptable.
pub(super) fn tree_problem(repo: Repo, files: &[write::TreeFile]) -> Option<&'static str> {
    let regular =
        |f: &write::TreeFile| f.kind == "blob" && matches!(f.mode.as_str(), "100644" | "100755");
    match repo {
        Repo::Project => None,
        Repo::Wiki => {
            if files
                .iter()
                .any(|f| !regular(f) || !names::pushable_path(&f.path))
            {
                return Some(
                    "Wikis hold Markdown pages (*.md) and uploads/<secret>/<name> attachments only",
                );
            }
            if files.iter().any(|f| f.size > write::MAX_FILE as u64) {
                return Some("Wiki files are limited to 10 MiB");
            }
            None
        }
        Repo::Snippet => {
            if files.is_empty() || files.len() > crate::snippets::MAX_FILES {
                return Some("Snippets hold one to ten files");
            }
            if files
                .iter()
                .any(|f| !regular(f) || !crate::snippets::file_name_ok(&f.path))
            {
                return Some("Snippet files must be regular files without directories");
            }
            if files
                .iter()
                .any(|f| f.size > crate::snippets::MAX_FILE as u64)
            {
                return Some("Snippet files are limited to 1 MiB");
            }
            None
        }
    }
}

#[cfg(any(unix, test))]
fn refused(message: &str) -> HookResult {
    HookResult {
        allowed: false,
        message: message.into(),
    }
}

#[cfg(any(unix, test))]
/// pre-receive for wiki and snippet pushes: recheck access, allow only `main` (created
/// or fast-forwarded, never deleted) and check the pushed tree.
pub(super) async fn pre_receive(
    pool: &PgPool,
    repo: Repo,
    root: PathBuf,
    input: &HookInput,
    quarantine: Option<PathBuf>,
) -> HookResult {
    // Access may have changed since the connection was authorized.
    let (user, id) = (input.user_id, input.project_id);
    let allowed = match repo {
        Repo::Wiki => matches!(
            wikis::git_access(pool, user, id).await,
            Ok(Some(a)) if a.level >= 30 && !a.archived
        ),
        Repo::Snippet => matches!(
            snippets::git_access(pool, user, id).await,
            Ok(Some(a)) if !a.archived && (a.author_id == user || a.level >= 40)
        ),
        Repo::Project => false,
    };
    if !allowed {
        return refused("You are not allowed to push to this repository");
    }
    if input.updates.len() != 1 {
        return refused("Push one branch: main");
    }
    let update = &input.updates[0];
    if update.ref_name != "refs/heads/main" || update.new_sha == bigit_core::refs::ZERO {
        return refused("Only the main branch can be pushed, and it cannot be deleted");
    }
    let (old, new) = (update.old_sha.clone(), update.new_sha.clone());
    let checked = tokio::task::spawn_blocking(move || {
        let dir = quarantine.as_deref();
        if old != bigit_core::refs::ZERO && !fast_forward(&root, dir, &old, &new) {
            return Err("Force pushes are not allowed");
        }
        let max = match repo {
            Repo::Snippet => crate::snippets::MAX_FILES + 1,
            _ => MAX_WIKI_FILES,
        };
        let files = write::tree_files(&root, dir, &new, max)
            .map_err(|_| "The pushed tree has too many or invalid entries")?;
        match tree_problem(repo, &files) {
            Some(problem) => Err(problem),
            None => Ok(()),
        }
    })
    .await;
    match checked {
        Ok(Ok(())) => HookResult {
            allowed: true,
            message: "Push allowed".into(),
        },
        Ok(Err(problem)) => refused(problem),
        Err(_) => refused("Cannot check this push"),
    }
}

#[cfg(any(unix, test))]
fn fast_forward(root: &Path, quarantine: Option<&Path>, old: &str, new: &str) -> bool {
    if !bigit_core::refs::oid(old) || !bigit_core::refs::oid(new) {
        return false;
    }
    let mut cmd = bigit_git::repo::command(root);
    if let Some(dir) = quarantine {
        cmd.env("GIT_OBJECT_DIRECTORY", dir)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", root.join("objects"));
    }
    cmd.args(["merge-base", "--is-ancestor", old, new])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

#[cfg(any(unix, test))]
/// post-receive: a snippet push refreshes the snippet's head and file list.
pub(super) async fn post_receive(
    pool: &PgPool,
    repo: Repo,
    root: PathBuf,
    input: &HookInput,
) -> HookResult {
    let ok = HookResult {
        allowed: true,
        message: String::new(),
    };
    if repo == Repo::Wiki {
        // Wiki pages live in Git only: tell open wiki pages directly.
        crate::wiki::changed(pool, input.project_id).await;
        return ok;
    }
    if repo != Repo::Snippet {
        return ok;
    }
    let Some(update) = input.updates.first() else {
        return ok;
    };
    let head = update.new_sha.clone();
    let listed = {
        let head = head.clone();
        tokio::task::spawn_blocking(move || {
            write::tree_files(&root, None, &head, crate::snippets::MAX_FILES + 1)
        })
        .await
    };
    let Ok(Ok(files)) = listed else {
        return refused("Cannot record the snippet's files");
    };
    let paths: Vec<String> = files.into_iter().map(|f| f.path).collect();
    let recorded = async {
        let mut conn = pool.acquire().await?;
        snippets::set_files(&mut conn, input.project_id, &head, &paths).await
    };
    if recorded.await.is_err() {
        return refused("Cannot record the snippet's files");
    }
    ok
}

#[cfg(test)]
mod git_tests;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_name_one_kind_of_repository() {
        assert_eq!(target("team/app"), Some(Target::Project("team/app")));
        assert_eq!(target("team/app.wiki"), Some(Target::Wiki("team/app")));
        assert_eq!(
            target("snippets/42"),
            Some(Target::Snippet {
                project: None,
                id: 42
            })
        );
        assert_eq!(
            target("team/app/snippets/42"),
            Some(Target::Snippet {
                project: Some("team/app"),
                id: 42
            })
        );
        for path in [
            "team/app.wiki.wiki",
            "team/.wiki",
            "app.wiki",
            "snippets/042",
            "snippets/0",
            "team/app/snippets/../1",
            "Team/app.wiki",
            "team/app/notsnippets/4",
            "snippets/99999999999999999999",
        ] {
            assert!(
                !matches!(target(path), Some(Target::Wiki(_) | Target::Snippet { .. })),
                "{path}"
            );
        }
        // An all-digit last segment never names a project.
        assert_eq!(target("team/app/other/4"), None);
    }

    #[test]
    fn only_passwords_and_personal_tokens() {
        assert!(credential_allowed("hunter2") && credential_allowed("bgt_abc"));
        for t in ["bgp_x", "bgd_x", "bgj_x"] {
            assert!(!credential_allowed(t));
        }
    }

    fn file(path: &str, size: u64) -> write::TreeFile {
        write::TreeFile {
            path: path.into(),
            kind: "blob".into(),
            mode: "100644".into(),
            size,
        }
    }

    #[test]
    fn pushed_trees_are_checked() {
        let secret = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            tree_problem(
                Repo::Wiki,
                &[
                    file("home.md", 1),
                    file(&format!("uploads/{secret}/a.png"), 9)
                ]
            ),
            None
        );
        for bad in [
            vec![file("script.sh", 1)],
            vec![file("uploads/x.md", 1)],
            vec![file("home.md", 11 * 1024 * 1024)],
            vec![write::TreeFile {
                mode: "120000".into(),
                ..file("link.md", 1)
            }],
            vec![write::TreeFile {
                kind: "commit".into(),
                mode: "160000".into(),
                ..file("sub.md", 0)
            }],
        ] {
            assert!(tree_problem(Repo::Wiki, &bad).is_some(), "{bad:?}");
        }
        assert_eq!(tree_problem(Repo::Snippet, &[file("a.txt", 3)]), None);
        let eleven: Vec<_> = (0..11).map(|i| file(&format!("f{i}"), 1)).collect();
        for bad in [
            vec![],
            eleven,
            vec![file("dir/a.txt", 1)],
            vec![file("a.txt", 2 * 1024 * 1024)],
        ] {
            assert!(tree_problem(Repo::Snippet, &bad).is_some(), "{bad:?}");
        }
    }
}
