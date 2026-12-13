//! Hardened, bounded Git subprocesses and input validation for the merge
//! request operations.
//!
//! Every process starts from [`crate::repo::command`] (clean environment, no
//! system or global config, no prompts, literal pathspecs), receives a fixed
//! argument vector without a shell, gets `--` before pathspecs, has stderr
//! discarded, a deadline after which it is killed, and an output cap. A child
//! is always killed and reaped when the handle is dropped, including on early
//! returns and panics. All inputs are validated before a process is spawned.
use crate::error::{Error, Result};
use gix::ObjectId;
use std::{
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Child, ChildStdout, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};

/// Deadline for a single Git process.
pub(crate) const TIMEOUT: Duration = Duration::from_secs(60);

/// A hardened Git command for the bare repository at `root`. Hooks stay off
/// (the repository config points `core.hooksPath` at a directory that does
/// not exist), and commit signing, auto GC and external helpers are disabled.
pub(crate) fn git(root: &Path) -> Command {
    let mut cmd = crate::repo::command(root);
    cmd.args([
        "-c",
        "commit.gpgSign=false",
        "-c",
        "gc.auto=0",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "diff.external=",
        "-c",
        "merge.renames=true",
    ]);
    cmd
}

/// A lowercase 40-digit SHA-1 object id.
pub(crate) fn oid(id: &str) -> Result<ObjectId> {
    if !bigit_core::refs::oid(id) {
        return Err(Error::Invalid);
    }
    ObjectId::from_hex(id.as_bytes()).map_err(|_| Error::Invalid)
}

/// The full ref for a branch name checked with the same validator the REST
/// API and the pre-receive hook use.
pub(crate) fn branch(name: &str) -> Result<String> {
    if !bigit_core::refs::valid(name, false) {
        return Err(Error::Invalid);
    }
    Ok(format!("refs/heads/{name}"))
}

/// Paths inside a tree (diff file selection, suggestions). They are never
/// joined to a filesystem path; this rejects traversal-shaped, control and
/// over-long input before it reaches Git or the tree editor.
pub fn path_valid(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 4096
        && path.split('/').count() <= 128
        && path.split('/').all(|part| {
            !part.is_empty()
                && part.len() <= 255
                && !matches!(part, "." | "..")
                && !part.eq_ignore_ascii_case(".git")
                && !part.chars().any(char::is_control)
        })
}

/// A running child with a watchdog that kills it at the deadline. Dropping
/// the handle kills and reaps a child that is still running.
struct Proc {
    child: Arc<Mutex<Child>>,
    fired: Arc<AtomicBool>,
    stop: Option<mpsc::Sender<()>>,
    watchdog: Option<thread::JoinHandle<()>>,
}

impl Proc {
    fn spawn(cmd: &mut Command, timeout: Duration) -> Result<(Self, ChildStdout)> {
        let mut child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::Storage);
        };
        let child = Arc::new(Mutex::new(child));
        let fired = Arc::new(AtomicBool::new(false));
        let (stop, rx) = mpsc::channel::<()>();
        let (victim, flag) = (child.clone(), fired.clone());
        let watchdog = thread::spawn(move || {
            if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(timeout) {
                flag.store(true, Ordering::SeqCst);
                if let Ok(mut child) = victim.lock() {
                    let _ = child.kill();
                }
            }
        });
        Ok((
            Self {
                child,
                fired,
                stop: Some(stop),
                watchdog: Some(watchdog),
            },
            stdout,
        ))
    }

    fn disarm(&mut self) {
        drop(self.stop.take());
        if let Some(handle) = self.watchdog.take() {
            let _ = handle.join();
        }
    }

    /// Waits for exit without holding the lock the watchdog needs.
    fn finish(mut self) -> Result<ExitStatus> {
        let status = loop {
            let done = self.child.lock().map_err(|_| Error::Storage)?.try_wait()?;
            if let Some(status) = done {
                break status;
            }
            thread::sleep(Duration::from_millis(1));
        };
        self.disarm();
        if self.fired.load(Ordering::SeqCst) {
            return Err(Error::Timeout);
        }
        Ok(status)
    }

    fn timed_out(&self) -> bool {
        self.fired.load(Ordering::SeqCst)
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        self.disarm();
        if let Ok(mut child) = self.child.lock()
            && !matches!(child.try_wait(), Ok(Some(_)))
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Runs `cmd` and returns its exit status and at most `max` bytes of stdout.
/// More output kills the child and fails with [`Error::Limit`].
pub(crate) fn output(cmd: &mut Command, max: usize) -> Result<(ExitStatus, Vec<u8>)> {
    output_within(cmd, max, TIMEOUT)
}

fn output_within(
    cmd: &mut Command,
    max: usize,
    timeout: Duration,
) -> Result<(ExitStatus, Vec<u8>)> {
    let (proc, stdout) = Proc::spawn(cmd, timeout)?;
    let mut bytes = Vec::new();
    let read = stdout.take(max as u64 + 1).read_to_end(&mut bytes);
    if proc.timed_out() {
        return Err(Error::Timeout);
    }
    if bytes.len() > max {
        return Err(Error::Limit);
    }
    read?;
    let status = proc.finish()?;
    Ok((status, bytes))
}

/// Like [`output`] but fails with [`Error::Storage`] on a non-zero exit.
pub(crate) fn success(cmd: &mut Command, max: usize) -> Result<Vec<u8>> {
    let (status, bytes) = output(cmd, max)?;
    if !status.success() {
        return Err(Error::Storage);
    }
    Ok(bytes)
}

/// Streams NUL-terminated records to `visit` without buffering the whole
/// output. A record longer than `max_record` fails with [`Error::Limit`].
/// When `visit` returns `false` the child is killed and the call succeeds.
pub(crate) fn records(
    cmd: &mut Command,
    max_record: usize,
    mut visit: impl FnMut(&[u8]) -> Result<bool>,
) -> Result<()> {
    let (proc, stdout) = Proc::spawn(cmd, TIMEOUT)?;
    let mut reader = BufReader::with_capacity(64 * 1024, stdout);
    let mut record = Vec::with_capacity(256);
    loop {
        record.clear();
        let n = reader
            .by_ref()
            .take(max_record as u64 + 1)
            .read_until(0, &mut record)?;
        if proc.timed_out() {
            return Err(Error::Timeout);
        }
        if n == 0 {
            break;
        }
        if record.last() == Some(&0) {
            record.pop();
        } else if record.len() > max_record {
            return Err(Error::Limit);
        }
        if !visit(&record)? {
            return Ok(());
        }
    }
    if !proc.finish()?.success() {
        return Err(Error::Storage);
    }
    Ok(())
}

/// Parses a single object id line printed by Git.
pub(crate) fn parse_oid(bytes: &[u8]) -> Result<ObjectId> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Error::Storage)?
        .trim();
    oid(text).map_err(|_| Error::Storage)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validators_reject_hostile_input() {
        for id in [
            "",
            "-",
            "--upload-pack=x",
            "HEAD",
            "ABCDEF0123456789ABCDEF0123456789ABCDEF01",
            "abcdef0123456789abcdef0123456789abcdef0",
            "abcdef0123456789abcdef0123456789abcdef0g",
            "abcdef0123456789abcdef0123456789abcdef01\n",
        ] {
            assert!(oid(id).is_err(), "{id:?}");
        }
        assert!(oid("abcdef0123456789abcdef0123456789abcdef01").is_ok());
        for name in ["-f", "--force", "a..b", "a\nb", "HEAD", "a b", "x:y", ""] {
            assert!(branch(name).is_err(), "{name:?}");
        }
        assert_eq!(branch("feature/x").unwrap(), "refs/heads/feature/x");
        for path in [
            "", "/a", "../a", "a/../b", "a//b", "a\nb", "a\0b", ".git/x", "a/.",
        ] {
            assert!(!path_valid(path), "{path:?}");
        }
        assert!(path_valid("src/ünï code:1.rs"));
    }

    #[test]
    fn output_is_capped_and_children_are_reaped() {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = git(dir.path());
        cmd.args(["version"]);
        assert!(matches!(output(&mut cmd, 3), Err(Error::Limit)));
        let mut cmd = git(dir.path());
        cmd.args(["version"]);
        let (status, bytes) = output(&mut cmd, 4096).unwrap();
        assert!(status.success() && bytes.starts_with(b"git version"));
    }

    #[test]
    fn slow_children_are_killed_at_the_deadline() {
        let mut cmd = if cfg!(windows) {
            let mut cmd = Command::new("ping");
            cmd.args(["-n", "30", "127.0.0.1"]);
            cmd
        } else {
            let mut cmd = Command::new("sleep");
            cmd.arg("30");
            cmd
        };
        let start = std::time::Instant::now();
        let result = output_within(&mut cmd, 1 << 20, Duration::from_millis(300));
        assert!(matches!(result, Err(Error::Timeout)), "{result:?}");
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
