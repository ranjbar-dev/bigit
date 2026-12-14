//! Smart HTTP and SSH share repository authorization and subprocess policy.
use anyhow::Context;
use axum::{
    Router,
    body::Body,
    extract::FromRequestParts,
    http::{HeaderMap, Method, StatusCode as Status, header, request::Parts},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use bigit_db::{PgPool, git as db};
use futures_util::TryStreamExt;
use secrecy::SecretString;
use std::{io, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    process::{Child, Command},
};
use tokio_util::io::{ReaderStream, StreamReader};
/// Which repository of an owner a Git connection opens.
type Repo = bigit_git::repo::Kind;
mod content;
#[cfg(any(unix, test))]
mod hooks;
pub(crate) mod lfs;
mod ssh;
#[cfg(test)]
mod tests;

const HIDDEN: Status = Status::NOT_FOUND;
const FAIL: Status = Status::INTERNAL_SERVER_ERROR;
const MAX_PUSH: u64 = 2 * 1024 * 1024 * 1024;
const MAX_FETCH_REQUEST: u64 = 16 * 1024 * 1024;
static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(32);

pub fn register(router: Router) -> Router {
    register_at(router, Storage(bigit_git::repo::root()))
}

#[derive(Clone)]
struct Storage(std::path::PathBuf);
fn register_at(router: Router, storage: Storage) -> Router {
    router.fallback(axum::handler::Handler::layer(
        dispatch,
        axum::Extension(storage),
    ))
}

/// Git LFS under `<project>.git/info/lfs/`, Git smart HTTP otherwise. Both stream their
/// bodies, so they sit outside the API body limit and timeout.
async fn dispatch(request: axum::extract::Request) -> Response {
    if lfs::matches(request.uri().path()) {
        return lfs::serve(request).await;
    }
    let (mut parts, body) = request.into_parts();
    match Authorized::<Http>::from_request_parts(&mut parts, &()).await {
        Ok(authorized) => http(authorized, body).await.into_response(),
        Err(response) => response,
    }
}

pub async fn start(pool: PgPool) -> anyhow::Result<crate::routes::HostKey> {
    #[cfg(unix)]
    tokio::task::spawn_blocking(hooks::initialize).await??;
    ssh::start(pool).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Service {
    Fetch,
    Push,
}
impl Service {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "git-upload-pack" => Some(Self::Fetch),
            "git-receive-pack" => Some(Self::Push),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Fetch => "git-upload-pack",
            Self::Push => "git-receive-pack",
        }
    }
}

fn path_ok(path: &str) -> bool {
    path.len() <= 703
        && (2..=11).contains(&path.split('/').count())
        && path.split('/').all(|s| {
            (1..=63).contains(&s.len())
                && s.as_bytes()[0].is_ascii_alphanumeric()
                && s.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')
                })
        })
}

struct Authorized<T>(T);
struct Access {
    storage: Storage,
    pool: PgPool,
    /// The repository kind, and its owner's ID: the project for project and wiki
    /// repositories, the snippet for snippet repositories.
    repo: Repo,
    project: i64,
    user: i64,
    /// For a push with an AI job token: that agent job (the pre-receive hook then allows
    /// only the job's own `ai/` branch; the hook runs on Unix only).
    #[cfg_attr(not(unix), allow(dead_code))]
    ai_job: Option<i64>,
    service: Service,
    v2: bool,
}

struct Http {
    access: Access,
    advertise: bool,
    gzip: bool,
}
fn route(parts: &Parts) -> Option<(&str, Service, bool)> {
    let (path, suffix) = parts.uri.path().strip_prefix('/')?.split_once(".git/")?;
    content::target(path)?;
    match (&parts.method, suffix, parts.uri.query()) {
        (&Method::GET, "info/refs", Some(query)) => {
            Some((path, Service::parse(query.strip_prefix("service=")?)?, true))
        }
        (&Method::POST, name, None) => Some((path, Service::parse(name)?, false)),
        _ => None,
    }
}

fn challenge() -> Response {
    (
        Status::UNAUTHORIZED,
        [(header::WWW_AUTHENTICATE, "Basic realm=\"BiGit\"")],
    )
        .into_response()
}
fn basic(headers: &HeaderMap) -> Option<(String, SecretString)> {
    if headers.get_all(header::AUTHORIZATION).iter().count() != 1 {
        return None;
    }
    let (scheme, encoded) = headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Basic") || encoded.len() > 1024 {
        return None;
    }
    let decoded = String::from_utf8(STANDARD.decode(encoded).ok()?).ok()?;
    let (login, password) = decoded.split_once(':')?;
    Some((login.to_owned(), password.into()))
}

impl FromRequestParts<()> for Authorized<Http> {
    type Rejection = Response;
    async fn from_request_parts(parts: &mut Parts, _: &()) -> Result<Self, Response> {
        let (path, service, advertise) = route(parts).ok_or_else(|| HIDDEN.into_response())?;
        let (login, password) = basic(&parts.headers).ok_or_else(challenge)?;
        let storage = parts
            .extensions
            .get::<Storage>()
            .ok_or_else(|| FAIL.into_response())?
            .clone();
        let pool = parts
            .extensions
            .get::<PgPool>()
            .ok_or_else(|| FAIL.into_response())?;
        let write = service == Service::Push;
        let target = content::target(path).ok_or_else(|| HIDDEN.into_response())?;
        if !matches!(target, content::Target::Project(_)) {
            use secrecy::ExposeSecret;
            if !content::credential_allowed(password.expose_secret()) {
                return Err(challenge());
            }
            let ip = crate::identity::client_ip(parts).to_string();
            let user = crate::refs::basic(pool, &login, password, &ip, write, 0)
                .await
                .map_err(|s| {
                    if s == Status::UNAUTHORIZED {
                        challenge()
                    } else {
                        s.into_response()
                    }
                })?;
            let (id, repo) = content::resolve(pool, user, &target, write)
                .await
                .map_err(IntoResponse::into_response)?;
            let (advertise, gzip, v2) = request_shape(parts, service, advertise)?;
            return Ok(Authorized(Http {
                access: Access {
                    storage,
                    pool: pool.clone(),
                    repo,
                    user,
                    project: id,
                    ai_job: None,
                    service,
                    v2,
                },
                advertise,
                gzip,
            }));
        }
        let project = db::project_id(pool, path)
            .await
            .map_err(|_| FAIL.into_response())?
            .unwrap_or_default();
        let ip = crate::identity::client_ip(parts).to_string();
        let ai_job = if write {
            use secrecy::ExposeSecret;
            crate::refs::ai_job(pool, password.expose_secret(), project)
                .await
                .map_err(IntoResponse::into_response)?
        } else {
            None
        };
        let user = crate::refs::basic(pool, &login, password, &ip, write, project)
            .await
            .map_err(|s| {
                if s == Status::UNAUTHORIZED {
                    challenge()
                } else {
                    s.into_response()
                }
            })?;
        let found = db::access(pool, user, project, write)
            .await
            .map_err(|_| FAIL.into_response())?
            .ok_or_else(|| HIDDEN.into_response())?;
        if found.full_path != path {
            if !path_ok(&found.full_path) {
                return Err(HIDDEN.into_response());
            }
            let suffix = parts
                .uri
                .path_and_query()
                .ok_or_else(|| HIDDEN.into_response())?
                .as_str()
                .get(path.len() + 1..)
                .ok_or_else(|| HIDDEN.into_response())?;
            let location = format!("/{}{suffix}", found.full_path);
            return Err(
                (Status::PERMANENT_REDIRECT, [(header::LOCATION, location)]).into_response()
            );
        }
        let (advertise, gzip, v2) = request_shape(parts, service, advertise)?;
        Ok(Authorized(Http {
            access: Access {
                storage,
                pool: pool.clone(),
                repo: Repo::Project,
                user,
                project,
                ai_job,
                service,
                v2,
            },
            advertise,
            gzip,
        }))
    }
}

/// Check the request's content type, length and encoding: `(advertise, gzip, v2)`.
fn request_shape(
    parts: &Parts,
    service: Service,
    advertise: bool,
) -> Result<(bool, bool, bool), Response> {
    let write = service == Service::Push;
    if !advertise
        && !parts
            .headers
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| v == format!("application/x-{}-request", service.name()).as_str())
    {
        return Err(Status::UNSUPPORTED_MEDIA_TYPE.into_response());
    }
    if parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .is_some_and(|n| n > if write { MAX_PUSH } else { MAX_FETCH_REQUEST })
    {
        return Err(Status::PAYLOAD_TOO_LARGE.into_response());
    }
    let gzip = match parts
        .headers
        .get(header::CONTENT_ENCODING)
        .map(|h| h.as_bytes())
    {
        None | Some(b"identity") => false,
        Some(b"gzip") if !advertise && !write => true,
        _ => return Err(Status::UNSUPPORTED_MEDIA_TYPE.into_response()),
    };
    let v2 = !write
        && parts
            .headers
            .get("git-protocol")
            .is_some_and(|v| v == "version=2");
    Ok((advertise, gzip, v2))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Advertise,
    Rpc,
    Ssh,
}

struct Pack {
    child: Child,
    _slot: tokio::sync::SemaphorePermit<'static>,
    #[cfg(unix)]
    _hooks: Option<hooks::Guard>,
}

impl Access {
    async fn spawn(&self, mode: Mode) -> anyhow::Result<Pack> {
        let slot = SLOTS.try_acquire()?;
        let (id, kind) = (self.project, self.repo);
        let storage = self.storage.clone();
        let repo = tokio::task::spawn_blocking(move || {
            bigit_git::repo::ensure_kind_at(&storage.0, kind, id)
        })
        .await??;
        let mut cmd = Command::from(bigit_git::repo::command(&repo));
        cmd.args([
            "-c",
            "receive.fsckObjects=true",
            "-c",
            "receive.maxInputSize=2g",
            "-c",
            "transfer.fsckObjects=true",
            "-c",
            "receive.autogc=false",
            // Hooks see `git push -o` values (CI: `ci.skip`, `ci.variable`).
            "-c",
            "receive.advertisePushOptions=true",
        ]);
        let pushing = self.service == Service::Push && mode != Mode::Advertise;
        #[cfg(unix)]
        let hooks = if pushing {
            Some(hooks::install(&mut cmd, repo, self).await?)
        } else {
            None
        };
        #[cfg(not(unix))]
        {
            let _ = (&self.pool, self.user);
            anyhow::ensure!(!pushing, "receive-pack requires Unix hook IPC");
        }
        if self.v2 {
            cmd.env("GIT_PROTOCOL", "version=2");
        }
        cmd.arg(&self.service.name()[4..]);
        if mode != Mode::Ssh {
            cmd.arg("--stateless-rpc");
        }
        if mode == Mode::Advertise {
            cmd.arg("--advertise-refs");
        }
        let child = cmd
            .arg(".")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        Ok(Pack {
            child,
            _slot: slot,
            #[cfg(unix)]
            _hooks: hooks,
        })
    }
}

impl Pack {
    async fn exchange(
        mut self,
        mut input: impl AsyncRead + Unpin,
        mut output: impl AsyncWrite + Unpin,
    ) -> anyhow::Result<()> {
        let mut stdin = self.child.stdin.take().context("missing git stdin")?;
        let mut stdout = self.child.stdout.take().context("missing git stdout")?;
        // SSH clients may wait for the process exit before closing their input,
        // and may still send bytes (such as a final flush) after Git has read its
        // request and closed stdin. A failed feed is therefore not an error by
        // itself: Git's exit status decides, and a truncated request makes Git fail.
        let feed = async move {
            if let Err(error) = tokio::io::copy(&mut input, &mut stdin).await {
                tracing::debug!(%error, "git input closed early");
            }
            drop(stdin);
            std::future::pending::<io::Result<()>>().await
        };
        let drain = async {
            tokio::io::copy(&mut stdout, &mut output).await?;
            output.flush().await?;
            anyhow::ensure!(
                self.child.wait().await?.success(),
                "Git service exited unsuccessfully"
            );
            Ok(())
        };
        tokio::select! {
            result=feed=>result.map_err(Into::into),
            result=drain=>result,
            _=tokio::time::sleep(Duration::from_secs(1800))=>anyhow::bail!("Git service timeout"),
        }
    }
}

async fn http(
    Authorized(Http {
        access,
        advertise,
        gzip,
    }): Authorized<Http>,
    body: Body,
) -> Result<Response, Status> {
    let mode = if advertise {
        Mode::Advertise
    } else {
        Mode::Rpc
    };
    let limit = if access.service == Service::Push {
        MAX_PUSH
    } else {
        MAX_FETCH_REQUEST
    };
    let reader = StreamReader::new(body.into_data_stream().map_err(io::Error::other));
    let input: Box<dyn AsyncRead + Send + Unpin> = if advertise {
        Box::new(tokio::io::empty())
    } else if gzip {
        Box::new(async_compression::tokio::bufread::GzipDecoder::new(
            reader.take(limit),
        ))
    } else {
        Box::new(reader)
    };
    let pack = access
        .spawn(mode)
        .await
        .map_err(|_| Status::SERVICE_UNAVAILABLE)?;
    let (mut writer, reader) = tokio::io::duplex(64 * 1024);
    let service = access.service.name();
    tokio::spawn(async move {
        if advertise && !access.v2 {
            let line = format!("# service={service}\n");
            let prefix = format!("{:04x}{line}0000", line.len() + 4);
            if writer.write_all(prefix.as_bytes()).await.is_err() {
                return;
            }
        }
        if pack.exchange(input.take(limit), writer).await.is_err() {
            tracing::debug!(service, "Git stream interrupted");
        }
    });
    let ty = format!(
        "application/x-{service}-{}",
        if advertise { "advertisement" } else { "result" }
    );
    Ok((
        [
            (header::CONTENT_TYPE, ty),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        Body::from_stream(ReaderStream::new(reader)),
    )
        .into_response())
}
