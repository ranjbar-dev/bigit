//! The hook RPC is bound to one receive-pack, never to the public HTTP router.
use super::*;
use axum::{Extension, Json, routing::post};
use bigit_server::repository::{HookInput, HookResult, RefUpdate};
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

enum Phase {
    New,
    Checking,
    Approved(Vec<RefUpdate>),
    Finished,
}

struct Push {
    pool: PgPool,
    /// Wiki and snippet pushes have their own checks; `project` is then the wiki's
    /// project or the snippet.
    kind: Repo,
    project: i64,
    user: i64,
    /// The agent job whose AI job token authenticated this push (AI-2: the hook allows
    /// only that job's own branch).
    ai_job: Option<i64>,
    repo: PathBuf,
    hash: [u8; 32],
    active: AtomicBool,
    phase: Mutex<Phase>,
}

impl FromRequestParts<()> for Authorized<Arc<Push>> {
    type Rejection = Status;
    async fn from_request_parts(parts: &mut Parts, _: &()) -> Result<Self, Status> {
        let push = parts.extensions.get::<Arc<Push>>().ok_or(HIDDEN)?;
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .ok_or(HIDDEN)?;
        if !push.active.load(Ordering::Acquire) || !bigit_crypto::matches_hash(token, &push.hash) {
            return Err(HIDDEN);
        }
        Ok(Authorized(push.clone()))
    }
}

fn router(push: Arc<Push>) -> Router {
    Router::new()
        .route("/internal/hooks/pre-receive", post(pre))
        .route("/internal/hooks/post-receive", post(after))
        .layer(Extension(push))
}

impl Push {
    fn verify(&self, input: &HookInput) -> Result<(), Status> {
        if input.user_id != self.user
            || input.project_id != self.project
            || !(1..=1024).contains(&input.updates.len())
            || input.push_options.len() > 32
            || input.push_options.iter().any(|o| o.len() > 4096)
        {
            return Err(HIDDEN);
        }
        Ok(())
    }
    fn transition(&self, input: &HookInput, pre: bool) -> Result<(), Status> {
        self.verify(input)?;
        let mut phase = self.phase.lock().map_err(|_| FAIL)?;
        match (&*phase, pre) {
            (Phase::New, true) => *phase = Phase::Checking,
            (Phase::Approved(approved), false) => {
                // Partial success is possible without --atomic. Every successful
                // update must have been explicitly approved in pre-receive.
                let mut remaining = approved
                    .iter()
                    .map(|u| (&u.ref_name, &u.old_sha, &u.new_sha))
                    .collect::<std::collections::HashSet<_>>();
                if input
                    .updates
                    .iter()
                    .any(|u| !remaining.remove(&(&u.ref_name, &u.old_sha, &u.new_sha)))
                {
                    return Err(HIDDEN);
                }
                *phase = Phase::Finished;
            }
            _ => return Err(HIDDEN),
        }
        Ok(())
    }

    async fn quarantine(&self, headers: &HeaderMap) -> Result<Option<PathBuf>, Status> {
        let Some(header) = headers.get("x-bigit-quarantine") else {
            return Ok(None);
        };
        let name = header.to_str().map_err(|_| HIDDEN)?;
        if !(name.starts_with("incoming-") || name.starts_with("tmp_objdir-incoming-"))
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(HIDDEN);
        }
        let objects = tokio::fs::canonicalize(self.repo.join("objects"))
            .await
            .map_err(|_| FAIL)?;
        let path = objects.join(name);
        if tokio::fs::canonicalize(&path).await.map_err(|_| HIDDEN)? != path
            || !tokio::fs::metadata(&path)
                .await
                .map_err(|_| HIDDEN)?
                .is_dir()
        {
            return Err(HIDDEN);
        }
        Ok(Some(path))
    }
}

async fn pre(
    Authorized(push): Authorized<Arc<Push>>,
    headers: HeaderMap,
    Json(input): Json<HookInput>,
) -> Result<Json<HookResult>, Status> {
    push.transition(&input, true)?;
    let quarantine = push.quarantine(&headers).await?;
    if quarantine.is_none()
        && input
            .updates
            .iter()
            .any(|u| u.new_sha != bigit_core::refs::ZERO)
    {
        return Err(HIDDEN);
    }
    let result = match push.kind {
        Repo::Project => {
            crate::refs::pre_receive_as(&push.pool, &input, quarantine, push.ai_job).await
        }
        kind => content::pre_receive(&push.pool, kind, push.repo.clone(), &input, quarantine).await,
    };
    if result.allowed {
        *push.phase.lock().map_err(|_| FAIL)? = Phase::Approved(input.updates);
    }
    Ok(Json(result))
}

async fn after(
    Authorized(push): Authorized<Arc<Push>>,
    Json(input): Json<HookInput>,
) -> Result<Json<HookResult>, Status> {
    push.transition(&input, false)?;
    Ok(Json(match push.kind {
        Repo::Project => crate::refs::post_receive(&push.pool, &input).await,
        kind => content::post_receive(&push.pool, kind, push.repo.clone(), &input).await,
    }))
}

#[cfg(unix)]
mod unix {
    use super::*;
    use secrecy::ExposeSecret;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };

    static HOOKS: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();

    // Keep the links alive even if cancellation kills receive-pack while it
    // still has children. Git silently skips a missing pre-receive hook.
    pub fn initialize() -> anyhow::Result<()> {
        let bin = binary()?;
        let dir = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in("/tmp")?;
        for hook in ["pre-receive", "post-receive"] {
            symlink(&bin, dir.path().join(hook))?;
        }
        let _ = HOOKS.set(dir);
        Ok(())
    }
    fn binary() -> anyhow::Result<PathBuf> {
        let bin = std::env::current_exe()?.with_file_name("bigit-hooks");
        let meta = fs::symlink_metadata(&bin)?;
        anyhow::ensure!(
            meta.is_file()
                && meta.permissions().mode() & 0o111 == 0o111
                && meta.permissions().mode() & 0o022 == 0,
            "invalid hooks executable"
        );
        Ok(bin)
    }
    pub struct Guard {
        _dir: tempfile::TempDir,
        push: Arc<Push>,
        listener: tokio::task::JoinHandle<()>,
    }
    impl Drop for Guard {
        fn drop(&mut self) {
            self.push.active.store(false, Ordering::Release);
            self.listener.abort();
        }
    }
    pub async fn install(
        cmd: &mut Command,
        repo: PathBuf,
        access: &Access,
    ) -> anyhow::Result<Guard> {
        let hooks = HOOKS.get().context("hook directory unavailable")?.path();
        let dir = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
            let bin = binary()?;
            for name in ["pre-receive", "post-receive"] {
                anyhow::ensure!(fs::read_link(hooks.join(name))? == bin, "invalid Git hook");
            }
            Ok(tempfile::Builder::new()
                .permissions(fs::Permissions::from_mode(0o700))
                .tempdir_in("/tmp")?)
        })
        .await??;
        let socket = dir.path().join("rpc");
        let uds = tokio::net::UnixListener::bind(&socket)?;
        let token = bigit_crypto::token()?;
        let push = Arc::new(Push {
            pool: access.pool.clone(),
            kind: access.repo,
            user: access.user,
            project: access.project,
            ai_job: access.ai_job,
            repo,
            hash: bigit_crypto::digest(token.expose_secret()),
            active: AtomicBool::new(true),
            phase: Mutex::new(Phase::New),
        });
        cmd.arg("-c")
            .arg(format!("core.hooksPath={}", hooks.display()))
            .env("BIGIT_HOOK_SOCKET", socket)
            .env("BIGIT_PUSH_TOKEN", token.expose_secret())
            .env("BIGIT_USER_ID", push.user.to_string())
            .env("BIGIT_PROJECT_ID", push.project.to_string());
        let routes = router(push.clone());
        let listener = tokio::spawn(async move {
            if axum::serve(uds, routes).await.is_err() {
                tracing::error!("Git hook listener terminated");
            }
        });
        Ok(Guard {
            _dir: dir,
            push,
            listener,
        })
    }
}
#[cfg(unix)]
pub(super) use unix::{Guard, initialize, install};

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;
    use secrecy::ExposeSecret;
    use tower::ServiceExt;

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn bound_to_token_project_actor_and_approved_updates(pool: PgPool) {
        let temp = tempfile::tempdir().unwrap();
        let token = bigit_crypto::token().unwrap();
        let push = Arc::new(Push {
            pool,
            kind: Repo::Project,
            user: 7,
            project: 4,
            ai_job: None,
            repo: temp.path().into(),
            hash: bigit_crypto::digest(token.expose_secret()),
            active: AtomicBool::new(true),
            phase: Mutex::new(Phase::New),
        });
        let app = router(push.clone());
        let mut input = HookInput {
            project_id: 4,
            user_id: 7,
            updates: vec![RefUpdate {
                old_sha: "0".repeat(40),
                new_sha: "a".repeat(40),
                ref_name: "refs/heads/main".into(),
            }],
            push_options: Vec::new(),
        };
        let request = |phase: &str, token: Option<&str>, body: &HookInput| {
            let mut req = Request::post(format!("/internal/hooks/{phase}-receive"))
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(secret) = token {
                req = req.header(header::AUTHORIZATION, format!("Bearer {secret}"));
            }
            req.body(Body::from(serde_json::to_vec(body).unwrap()))
                .unwrap()
        };
        for phase in ["pre", "post"] {
            let wrong = bigit_crypto::token().unwrap();
            for secret in [None, Some(wrong.expose_secret())] {
                let resp = app
                    .clone()
                    .oneshot(request(phase, secret, &input))
                    .await
                    .unwrap();
                assert_eq!(resp.status(), HIDDEN);
            }
            for (user_id, project_id) in [(8, 4), (7, 5)] {
                let other = HookInput {
                    user_id,
                    project_id,
                    ..input.clone()
                };
                let resp = app
                    .clone()
                    .oneshot(request(phase, Some(token.expose_secret()), &other))
                    .await
                    .unwrap();
                assert_eq!(resp.status(), HIDDEN);
            }
        }
        let resp = app
            .clone()
            .oneshot(request("post", Some(token.expose_secret()), &input))
            .await
            .unwrap();
        assert_eq!(resp.status(), HIDDEN);
        let resp = app
            .clone()
            .oneshot(request("pre", Some(token.expose_secret()), &input))
            .await
            .unwrap();
        assert_eq!(resp.status(), HIDDEN); // New objects require a quarantine.
        assert_eq!(push.transition(&input, true), Err(HIDDEN)); // No replay.
        // Push options are bounded like the hook binary bounds them.
        let mut options = HookInput {
            push_options: vec!["ci.skip".into(); 32],
            ..input.clone()
        };
        assert!(push.verify(&options).is_ok());
        options.push_options.push("ci.skip".into());
        assert_eq!(push.verify(&options), Err(HIDDEN));
        options.push_options = vec!["x".repeat(4097)];
        assert_eq!(push.verify(&options), Err(HIDDEN));
        *push.phase.lock().unwrap() = Phase::Approved(input.updates.clone());
        input.updates[0].ref_name = "refs/heads/other".into();
        assert_eq!(push.transition(&input, false), Err(HIDDEN));
        input.updates[0].ref_name = "refs/heads/main".into();
        assert!(push.transition(&input, false).is_ok());
        assert_eq!(push.transition(&input, false), Err(HIDDEN));
        let mut headers = HeaderMap::new();
        for name in ["../incoming-other", "tmp_objdir-incoming-../x", "objects"] {
            headers.insert("x-bigit-quarantine", name.parse().unwrap());
            assert_eq!(push.quarantine(&headers).await, Err(HIDDEN));
        }
        for name in ["incoming-1", "tmp_objdir-incoming-2"] {
            let expected = temp.path().join("objects").join(name);
            tokio::fs::create_dir_all(&expected).await.unwrap();
            headers.insert("x-bigit-quarantine", name.parse().unwrap());
            assert_eq!(
                push.quarantine(&headers).await.unwrap().unwrap(),
                expected.canonicalize().unwrap()
            );
        }
    }
}
