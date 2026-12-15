//! Commits written through the API (REPO-9): `POST /repository/commits` with GitLab's
//! `actions[]`, and the single-file create/update/delete endpoints the web editor uses.
//!
//! The commit is built without a working tree (`bigit_git::write`), authored and
//! committed by the caller, and the branch moves through `refs::apply` with the
//! server-commit policy: the protected-branch rules of a push (push access level, signed
//! commits, no force), a compare-and-swap ref update, then the post-receive bookkeeping
//! of a push (events, pipelines, merge request refresh, webhooks).
use crate::{
    namespaces::{Authorized, Bucket},
    refs::{Policy, storage},
};
use axum::{Json, extract::Path, http::StatusCode as Status};
use base64::{Engine, engine::general_purpose::STANDARD};
use bigit_git::{
    merge::Identity,
    read::Reader,
    write::{self, Action, Base},
};
use bigit_server::{content_api as api, repository::Commit};

#[cfg(test)]
pub(crate) mod tests;

type Result<T> = std::result::Result<T, Status>;
const BAD: Status = Status::BAD_REQUEST;
const ERROR: Status = Status::INTERNAL_SERVER_ERROR;

pub fn register(mut app: axum::Router) -> axum::Router {
    app = api::create_commit(app, create_commit);
    app = api::create_file(app, create_file);
    app = api::update_file(app, update_file);
    api::delete_file(app, delete_file)
}

/// Map write errors: conflicts (a moved branch or a newer file commit) are 409, refused
/// content 400, oversized content 413.
pub(crate) fn git_error(e: bigit_git::Error) -> Status {
    use bigit_git::Error as E;
    match e {
        E::Stale => Status::CONFLICT,
        E::Limit => Status::PAYLOAD_TOO_LARGE,
        E::Invalid | E::Exists | E::Unchanged | E::NotFound => BAD,
        _ => ERROR,
    }
}

pub(crate) fn decode(content: &str, encoding: Option<&str>) -> Result<Vec<u8>> {
    match encoding {
        None | Some("text") => Ok(content.as_bytes().to_vec()),
        Some("base64") => STANDARD.decode(content).map_err(|_| BAD),
        Some(_) => Err(BAD),
    }
}

fn action(a: api::CommitAction) -> Result<Action> {
    let content = a
        .content
        .as_deref()
        .map(|c| decode(c, a.encoding.as_deref()))
        .transpose()?;
    if a.encoding.is_some() && content.is_none() {
        return Err(BAD);
    }
    Ok(match a.action.as_str() {
        "create" => Action::Create {
            path: a.file_path,
            content: content.ok_or(BAD)?,
            executable: a.execute_filemode.unwrap_or(false),
        },
        "update" => Action::Update {
            path: a.file_path,
            content: content.ok_or(BAD)?,
            last_commit_id: a.last_commit_id,
        },
        "delete" => {
            if content.is_some() {
                return Err(BAD);
            }
            Action::Delete {
                path: a.file_path,
                last_commit_id: a.last_commit_id,
            }
        }
        "move" => Action::Move {
            from: a.previous_path.ok_or(BAD)?,
            to: a.file_path,
            content,
            last_commit_id: a.last_commit_id,
        },
        "chmod" => {
            if content.is_some() {
                return Err(BAD);
            }
            Action::Chmod {
                path: a.file_path,
                executable: a.execute_filemode.ok_or(BAD)?,
            }
        }
        _ => return Err(BAD),
    })
}

/// The caller's commit identity.
pub(crate) async fn identity(a: &Authorized) -> Result<Identity> {
    bigit_db::merge_requests::identities(&a.pool, &[a.viewer])
        .await
        .map_err(|_| ERROR)?
        .into_iter()
        .next()
        .map(|u| Identity::now(u.name, u.email))
        .ok_or(ERROR)
}

/// Commit `actions` to `branch` (created from `start_branch` when missing, or as the
/// first branch of an empty repository) and move it like a push. Returns the commit.
async fn commit(
    a: &Authorized,
    id: &str,
    branch: String,
    start_branch: Option<String>,
    message: String,
    actions: Vec<Action>,
) -> Result<Commit> {
    let p = a.repository(id, 30).await?;
    if !bigit_core::refs::valid(&branch, false)
        || start_branch
            .as_deref()
            .is_some_and(|b| !bigit_core::refs::valid(b, false))
    {
        return Err(BAD);
    }
    a.limit(Bucket::Commit).await?;
    let me = identity(a).await?;
    let project_id = p.id;
    let update = storage::run(move || {
        let root = storage::root(project_id)?;
        let base = match write::branch_head(&root, &branch).map_err(git_error)? {
            Some(head) => Base::Branch { head },
            None => match start_branch.as_deref() {
                Some(start) => Base::NewBranch {
                    start: Some(
                        write::branch_head(&root, start)
                            .map_err(git_error)?
                            .ok_or(BAD)?,
                    ),
                },
                // Only an empty repository may get a branch without a start.
                None => {
                    if !write::no_branches(&root).map_err(git_error)? {
                        return Err(BAD);
                    }
                    Base::NewBranch { start: None }
                }
            },
        };
        write::commit(&root, &branch, &base, &actions, &message, &me, &me).map_err(git_error)
    })
    .await?;
    let sha = update.new_sha.clone();
    crate::refs::apply(&a.pool, a.viewer, p.id, update, Policy::ServerCommit).await?;
    storage::run(move || {
        let root = storage::root(project_id)?;
        let reader = Reader::open(&root).map_err(|_| ERROR)?;
        let id = bigit_git::read::oid(&sha).map_err(|_| ERROR)?;
        let c = reader.commit(id).map_err(|_| ERROR)?;
        Ok(Commit {
            title: c.message.lines().next().unwrap_or_default().into(),
            id: c.id,
            message: c.message,
            parent_ids: c.parent_ids,
            author_name: c.author_name,
            author_email: c.author_email,
            authored_at: c.authored_at,
            committer_name: c.committer_name,
            committer_email: c.committer_email,
            committed_at: c.committed_at,
            author_user: None,
            committer_user: None,
        })
    })
    .await
}

async fn create_commit(
    a: Authorized,
    Path(id): Path<String>,
    Json(input): Json<api::CreateCommit>,
) -> Result<Json<Commit>> {
    let actions = input
        .actions
        .into_iter()
        .map(action)
        .collect::<Result<Vec<_>>>()?;
    commit(
        &a,
        &id,
        input.branch,
        input.start_branch,
        input.commit_message,
        actions,
    )
    .await
    .map(Json)
}

async fn create_file(
    a: Authorized,
    Path((id, path)): Path<(String, String)>,
    Json(input): Json<api::CreateFile>,
) -> Result<Json<api::FileCommitted>> {
    let action = Action::Create {
        path: path.clone(),
        content: decode(&input.content, input.encoding.as_deref())?,
        executable: input.execute_filemode.unwrap_or(false),
    };
    let branch = input.branch.clone();
    let c = commit(
        &a,
        &id,
        input.branch,
        input.start_branch,
        input.commit_message,
        vec![action],
    )
    .await?;
    Ok(Json(api::FileCommitted {
        file_path: path,
        branch,
        commit_id: c.id,
    }))
}

async fn update_file(
    a: Authorized,
    Path((id, path)): Path<(String, String)>,
    Json(input): Json<api::UpdateFile>,
) -> Result<Json<api::FileCommitted>> {
    let action = Action::Update {
        path: path.clone(),
        content: decode(&input.content, input.encoding.as_deref())?,
        last_commit_id: input.last_commit_id,
    };
    let branch = input.branch.clone();
    let c = commit(
        &a,
        &id,
        input.branch,
        input.start_branch,
        input.commit_message,
        vec![action],
    )
    .await?;
    Ok(Json(api::FileCommitted {
        file_path: path,
        branch,
        commit_id: c.id,
    }))
}

async fn delete_file(
    a: Authorized,
    Path((id, path)): Path<(String, String)>,
    Json(input): Json<api::FileDeletion>,
) -> Result<Status> {
    commit(
        &a,
        &id,
        input.branch,
        input.start_branch,
        input.commit_message,
        vec![Action::Delete {
            path,
            last_commit_id: input.last_commit_id,
        }],
    )
    .await?;
    Ok(Status::NO_CONTENT)
}
