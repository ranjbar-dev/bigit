use super::*;
use russh::{
    Channel, ChannelId, MethodKind, MethodSet, Pty,
    keys::{Algorithm, PrivateKey},
    server::{self, Auth, ChannelOpenHandle, Msg, Server, Session, VerifiedPublicKey},
};

pub(super) async fn start(pool: PgPool) -> anyhow::Result<crate::routes::HostKey> {
    let path =
        std::env::var_os("BIGIT__SSH__HOST_KEY_FILE").context("missing SSH host key location")?;
    let key = tokio::task::spawn_blocking(move || {
        PrivateKey::read_openssh_file(std::path::Path::new(&path))
    })
    .await??;
    anyhow::ensure!(
        key.algorithm() == Algorithm::Ed25519 && !key.is_encrypted(),
        "Ed25519 SSH host key required"
    );
    let port = std::env::var("BIGIT__SSH__PORT")
        .ok()
        .map(|v| v.parse::<u16>())
        .transpose()?
        .unwrap_or(2222);
    let addr = std::env::var("BIGIT__SSH__LISTEN").unwrap_or_else(|_| format!("0.0.0.0:{port}"));
    let listener = tokio::net::TcpListener::bind(addr.parse::<std::net::SocketAddr>()?).await?;
    let fingerprint = key
        .public_key()
        .fingerprint(russh::keys::HashAlg::Sha256)
        .to_string();
    serve(pool, key, listener, Storage(bigit_git::repo::root()));
    Ok(crate::routes::HostKey { fingerprint })
}

pub(super) fn serve(
    pool: PgPool,
    key: PrivateKey,
    listener: tokio::net::TcpListener,
    storage: Storage,
) {
    let mut methods = MethodSet::empty();
    methods.push(MethodKind::PublicKey);
    let config = server::Config {
        methods,
        keys: vec![key],
        max_auth_attempts: 6,
        inactivity_timeout: Some(Duration::from_secs(180)),
        ..Default::default()
    };
    tokio::spawn(async move {
        if GitServer(pool, storage)
            .run_on_socket(config.into(), &listener)
            .await
            .is_err()
        {
            tracing::error!("SSH listener terminated");
        }
    });
}

struct GitServer(PgPool, Storage);
impl Server for GitServer {
    type Handler = Connection;
    fn new_client(&mut self, _: Option<std::net::SocketAddr>) -> Connection {
        Connection {
            storage: self.1.clone(),
            pool: self.0.clone(),
            fingerprint: None,
            channel: None,
            v2: false,
            opened: false,
        }
    }
}

struct Connection {
    storage: Storage,
    pool: PgPool,
    fingerprint: Option<String>,
    channel: Option<Channel<Msg>>,
    v2: bool,
    opened: bool,
}

fn parse(command: &[u8]) -> Option<(Service, &str)> {
    let (name, path) = std::str::from_utf8(command).ok()?.split_once(" '")?;
    let path = path.strip_suffix(".git'")?;
    let path = path.strip_prefix('/').unwrap_or(path);
    super::content::target(path)?;
    Some((Service::parse(name)?, path))
}
impl Connection {
    /// Rechecks key validity on every request, even on an idle connection.
    async fn principal(&self) -> Option<db::SshPrincipal> {
        db::ssh_user(&self.pool, self.fingerprint.as_ref()?)
            .await
            .ok()?
    }

    /// The greeting for `ssh -T`. Deploy keys are anonymous, as in GitLab.
    async fn welcome(&self) -> Option<String> {
        let principal = self.principal().await?;
        if principal.deploy_project.is_some() {
            return Some("Welcome to BiGit, Anonymous!\n".into());
        }
        let name = bigit_db::registry::active_user(&self.pool, principal.user)
            .await
            .ok()??;
        Some(format!("Welcome to BiGit, @{name}!\n"))
    }

    async fn authorize(&self, command: &[u8]) -> Option<Authorized<Access>> {
        let (service, path) = parse(command)?;
        let principal = self.principal().await?;
        let user = principal.user;
        let target = super::content::target(path)?;
        let (id, repo) = if matches!(target, super::content::Target::Project(_)) {
            let project = db::project(&self.pool, user, path, service == Service::Push)
                .await
                .ok()??;
            // A deploy key reaches only its own project's repository.
            if principal.deploy_project.is_some_and(|p| p != project.id) {
                return None;
            }
            (project.id, super::Repo::Project)
        } else if principal.deploy_project.is_some() {
            // Wikis and snippets have their own permission model: never via deploy keys.
            return None;
        } else {
            super::content::resolve(&self.pool, user, &target, service == Service::Push)
                .await
                .ok()?
        };
        Some(Authorized(Access {
            storage: self.storage.clone(),
            pool: self.pool.clone(),
            repo,
            project: id,
            user,
            ai_job: None,
            service,
            v2: self.v2 && service == Service::Fetch,
        }))
    }
}

impl server::Handler for Connection {
    type Error = russh::Error;

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, Self::Error> {
        if user != "git" {
            return Ok(Auth::reject());
        }
        let Ok(text) = key.public_key.to_openssh() else {
            return Ok(Auth::reject());
        };
        let Ok(parsed) = bigit_git::parse_ssh("ssh", &text, None) else {
            return Ok(Auth::reject());
        };
        if !matches!(
            db::ssh_user(&self.pool, &parsed.fingerprint).await,
            Ok(Some(_))
        ) {
            return Ok(Auth::reject());
        }
        self.fingerprint = Some(parsed.fingerprint);
        Ok(Auth::Accept)
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        if !self.opened && self.fingerprint.is_some() {
            self.opened = true;
            self.channel = Some(channel);
            reply.accept().await;
        }
        Ok(())
    }

    async fn env_request(
        &mut self,
        id: ChannelId,
        name: &str,
        value: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.channel.as_ref().is_some_and(|c| c.id() == id)
            && name == "GIT_PROTOCOL"
            && value == "version=2"
        {
            self.v2 = true;
            session.channel_success(id)
        } else {
            session.channel_failure(id)
        }
    }
    /// No terminals. Refuse explicitly: clients match replies to requests in order.
    async fn pty_request(
        &mut self,
        id: ChannelId,
        _: &str,
        _: u32,
        _: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.channel_failure(id)
    }
    /// There is no shell: greet the key's owner and close, like GitLab.
    async fn shell_request(
        &mut self,
        id: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(channel) = self.channel.take().filter(|c| c.id() == id) else {
            return session.channel_failure(id);
        };
        let Some(text) = self.welcome().await else {
            session.channel_failure(id)?;
            return session.close(id);
        };
        session.channel_success(id)?;
        session.data(id, text)?;
        session.exit_status_request(id, 0)?;
        session.eof(id)?;
        drop(channel);
        session.close(id)
    }
    async fn exec_request(
        &mut self,
        id: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let Some(channel) = self.channel.take().filter(|c| c.id() == id) else {
            return session.channel_failure(id);
        };
        if let Some((path, write)) = lfs::parse_authenticate(data) {
            let reply = match self.principal().await {
                // LFS for a deploy key: only its own project (checked against the path).
                Some(p) if p.deploy_project.is_some() => {
                    match db::project_id(&self.pool, path).await.ok().flatten() {
                        Some(id) if Some(id) == p.deploy_project => {
                            lfs::authenticate(&self.pool, p.user, path, write).await
                        }
                        _ => None,
                    }
                }
                Some(p) => lfs::authenticate(&self.pool, p.user, path, write).await,
                None => None,
            };
            let Some(reply) = reply else {
                session.channel_failure(id)?;
                return session.close(id);
            };
            session.channel_success(id)?;
            session.data(id, reply)?;
            session.exit_status_request(id, 0)?;
            session.eof(id)?;
            drop(channel);
            return session.close(id);
        }
        let Some(Authorized(access)) = self.authorize(data).await else {
            session.channel_failure(id)?;
            return session.close(id);
        };
        let Ok(pack) = access.spawn(Mode::Ssh).await else {
            session.channel_failure(id)?;
            return session.close(id);
        };
        session.channel_success(id)?;
        let handle = session.handle();
        tokio::spawn(async move {
            // Dropping the stream makes russh queue a channel close from a detached
            // task, which can overtake the exit status and make the client report a
            // failed command. Keep both halves alive until the status has been sent.
            let (mut input, mut output) = tokio::io::split(channel.into_stream());
            let result = pack.exchange(&mut input, &mut output).await;
            if let Err(error) = &result {
                tracing::warn!(error = %error, "SSH git service failed");
            }
            let status = u32::from(result.is_err());
            let _ = handle.exit_status_request(id, status).await;
            let _ = handle.eof(id).await;
            let _ = handle.close(id).await;
            drop((input, output));
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// OpenSSH 10 warns about sessions without a post-quantum key exchange.
    #[test]
    fn prefers_a_hybrid_post_quantum_key_exchange() {
        let kex = &server::Config::default().preferred.kex;
        assert_eq!(kex.first(), Some(&russh::kex::MLKEM768X25519_SHA256));
        assert!(kex.contains(&russh::kex::CURVE25519));
    }
    #[test]
    fn restrict_exec_to_git_commands_and_unambiguous_paths() {
        assert!(matches!(
            parse(b"git-receive-pack '/org/sub/repo.git'"),
            Some((Service::Push, "org/sub/repo"))
        ));
        assert!(matches!(
            parse(b"git-upload-pack 'org/repo.git'"),
            Some((Service::Fetch, "org/repo"))
        ));
        assert!(matches!(
            parse(b"git-upload-pack '/org/repo.wiki.git'"),
            Some((Service::Fetch, "org/repo.wiki"))
        ));
        assert!(matches!(
            parse(b"git-receive-pack 'snippets/12.git'"),
            Some((Service::Push, "snippets/12"))
        ));
        assert!(matches!(
            parse(b"git-upload-pack 'org/repo/snippets/12.git'"),
            Some((Service::Fetch, "org/repo/snippets/12"))
        ));
        for data in [
            "sh",
            "git-upload-pack 'org/../repo.git'",
            "git-upload-pack '//org/repo.git'",
            "git-upload-pack 'org/repo.git'; id",
            "git-upload-pack 'org%2Frepo.git'",
            "git-upload-pack 'org/repo.wiki.wiki.git'",
            "git-upload-pack --help",
            "git-receive-pack 'org/repo.git'\n",
        ] {
            assert!(parse(data.as_bytes()).is_none());
        }
    }

    #[test]
    fn lfs_authenticate_accepts_only_a_project_path_and_operation() {
        for (command, expected) in [
            (
                "git-lfs-authenticate org/repo.git download",
                Some(("org/repo", false)),
            ),
            (
                "git-lfs-authenticate '/org/sub/repo.git' upload",
                Some(("org/sub/repo", true)),
            ),
            (
                "git-lfs-authenticate org/repo download",
                Some(("org/repo", false)),
            ),
        ] {
            assert_eq!(
                lfs::parse_authenticate(command.as_bytes()),
                expected,
                "{command}"
            );
        }
        for command in [
            "git-lfs-authenticate org/repo.git delete",
            "git-lfs-authenticate org/../repo.git download",
            "git-lfs-authenticate org/repo.git download extra",
            "git-lfs-authenticate org/repo.git download; id",
            "git-lfs-transfer org/repo.git download",
            "git-lfs-authenticate  org/repo.git download",
        ] {
            assert!(
                lfs::parse_authenticate(command.as_bytes()).is_none(),
                "{command}"
            );
        }
    }
}
