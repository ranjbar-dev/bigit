#![forbid(unsafe_code)]

#[cfg(any(test, unix))]
mod hook {
    use anyhow::{Context, Result, ensure};
    use secrecy::{ExposeSecret, SecretString};
    use serde::{Deserialize, Serialize};
    use std::io::{Read, Write};

    #[derive(Serialize)]
    struct Update<'a> {
        old_sha: &'a str,
        new_sha: &'a str,
        ref_name: &'a str,
    }
    #[derive(Serialize)]
    struct Input<'a> {
        project_id: i64,
        user_id: i64,
        updates: Vec<Update<'a>>,
    }
    #[derive(Deserialize)]
    pub struct Decision {
        pub allowed: bool,
        pub message: String,
    }
    fn payload(project_id: i64, user_id: i64, lines: &str) -> Result<Vec<u8>> {
        ensure!(lines.ends_with('\n') && lines.len() <= 1_048_576);
        let mut updates = Vec::new();
        for line in lines.lines() {
            ensure!(updates.len() < 1024);
            let mut fields = line.split(' ');
            let old_sha = fields.next().context("missing old object")?;
            let new_sha = fields.next().context("missing new object")?;
            let ref_name = fields.next().context("missing ref")?;
            ensure!(
                fields.next().is_none()
                    && ref_name.starts_with("refs/")
                    && !ref_name.chars().any(char::is_control)
            );
            for sha in [old_sha, new_sha] {
                ensure!(sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
            }
            updates.push(Update {
                old_sha,
                new_sha,
                ref_name,
            });
        }
        Ok(serde_json::to_vec(&Input {
            project_id,
            user_id,
            updates,
        })?)
    }

    pub struct Push {
        pub hook: String,
        pub token: SecretString,
        pub quarantine: Option<String>,
        pub user: i64,
        pub project: i64,
    }
    impl Push {
        pub fn send(&self, mut socket: impl Read + Write, lines: &str) -> Result<Decision> {
            ensure!(matches!(self.hook.as_str(), "pre-receive" | "post-receive"));
            let content = payload(self.project, self.user, lines)?;
            // The socket never resolves a hostname or connects to a network address.
            write!(
                socket,
                "POST /internal/hooks/{} HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
                self.hook,
                self.token.expose_secret(),
                content.len()
            )?;
            if let Some(dir) = &self.quarantine {
                ensure!(
                    (dir.starts_with("incoming-") || dir.starts_with("tmp_objdir-incoming-"))
                        && dir
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                );
                write!(socket, "X-BiGit-Quarantine: {dir}\r\n")?;
            }
            socket.write_all(b"\r\n")?;
            socket.write_all(&content)?;
            socket.flush()?;
            let mut response = String::new();
            socket.take(65537).read_to_string(&mut response)?;
            ensure!(response.len() <= 65536);
            let (headers, body) = response
                .split_once("\r\n\r\n")
                .context("missing response body")?;
            ensure!(headers.starts_with("HTTP/1.0 200 ") || headers.starts_with("HTTP/1.1 200 "));
            Ok(serde_json::from_str(body)?)
        }
    }
    #[cfg(unix)]
    pub fn run() -> Result<Decision> {
        use std::{env, os::unix::net::UnixStream, path::Path, time::Duration};
        let bin = env::args_os().next().context("missing invocation")?;
        let name = Path::new(&bin)
            .file_name()
            .and_then(|s| s.to_str())
            .context("invalid invocation")?;
        let quarantine = env::var_os("GIT_OBJECT_DIRECTORY")
            .map(|path| {
                Path::new(&path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(str::to_owned)
                    .context("invalid quarantine")
            })
            .transpose()?;
        let push = Push {
            hook: name.into(),
            token: SecretString::from(env::var("BIGIT_PUSH_TOKEN")?),
            user: env::var("BIGIT_USER_ID")?.parse()?,
            project: env::var("BIGIT_PROJECT_ID")?.parse()?,
            quarantine,
        };
        let mut lines = String::new();
        std::io::stdin()
            .take(1_048_577)
            .read_to_string(&mut lines)?;
        let socket =
            UnixStream::connect(env::var_os("BIGIT_HOOK_SOCKET").context("missing socket")?)?;
        socket.set_read_timeout(Some(Duration::from_secs(180)))?;
        socket.set_write_timeout(Some(Duration::from_secs(10)))?;
        push.send(socket, &lines)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::io::Cursor;
        struct Socket(Cursor<Vec<u8>>, Vec<u8>);
        impl Read for Socket {
            fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
                self.0.read(b)
            }
        }
        impl Write for Socket {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.1.write(b)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        #[test]
        fn only_complete_bounded_updates_and_successful_replies() {
            let line = format!("{} {} refs/heads/topic\n", "0".repeat(40), "a".repeat(40));
            let mut req = Push {
                hook: "pre-receive".into(),
                token: String::new().into(),
                quarantine: Some("incoming-abc123".into()),
                user: 3,
                project: 7,
            };
            let mut s = Socket(
                Cursor::new(
                    b"HTTP/1.0 200 OK\r\n\r\n{\"allowed\":false,\"message\":\"protected\"}"
                        .to_vec(),
                ),
                vec![],
            );
            let decision = req.send(&mut s, &line).unwrap();
            assert!(!decision.allowed);
            assert_eq!(decision.message, "protected");
            let wire = String::from_utf8(s.1).unwrap();
            assert!(wire.contains("X-BiGit-Quarantine: incoming-abc123\r\n"));
            assert!(wire.contains("\"user_id\":3"));
            assert!(payload(7, 3, &line.repeat(1025)).is_err());
            assert!(payload(7, 3, line.trim_end()).is_err());
            assert!(payload(7, 3, "a b refs/heads/t\n").is_err());
            req.hook = "other".into();
            assert!(req.send(Cursor::new(Vec::new()), &line).is_err());
        }
    }
}
fn main() -> std::process::ExitCode {
    #[cfg(unix)]
    if let Ok(result) = hook::run() {
        if !result.message.is_empty() {
            let msg: String = result
                .message
                .chars()
                .filter(|c| !c.is_control())
                .take(512)
                .collect();
            eprintln!("{msg}");
        }
        return if result.allowed {
            std::process::ExitCode::SUCCESS
        } else {
            std::process::ExitCode::FAILURE
        };
    }
    eprintln!("BiGit could not validate this push.");
    std::process::ExitCode::FAILURE
}
