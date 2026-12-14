//! The receive-pack command list as the pre-/post-receive hook reads it from Git
//! (`<old> <new> <ref>` lines), push options, the quarantine directory name, and the
//! server's reply on the hook socket.
//!
//! BiGit never parses pkt-lines itself: `git receive-pack`/`upload-pack` read the
//! smart-protocol stream (with `receive.fsckObjects`), and this hook is where BiGit first
//! parses push input. Invariants: the request written to the socket has exactly the
//! expected header lines (no header injection), its JSON carries only well-formed updates
//! (one per input line) and bounded push options, and only a `200` reply is accepted.
//!
//! Input: flag byte, then `lines \0 reply \0 quarantine \0 option \0 option ...`.
#![no_main]

#[allow(dead_code)]
#[path = "../../src/main.rs"]
mod hooks;

use hooks::hook::{Push, push_options};
use libfuzzer_sys::fuzz_target;
use secrecy::SecretString;
use std::io::{Cursor, Read, Write};

struct Socket {
    reply: Cursor<Vec<u8>>,
    written: Vec<u8>,
}
impl Read for Socket {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.reply.read(b)
    }
}
impl Write for Socket {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.written.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn check_request(written: &[u8], hook: &str, lines: &str, quarantine: Option<&str>) {
    let text = std::str::from_utf8(written).expect("the request is UTF-8");
    let (head, body) = text.split_once("\r\n\r\n").expect("headers end");
    let mut headers = head.split("\r\n");
    assert_eq!(
        headers.next(),
        Some(format!("POST /internal/hooks/{hook} HTTP/1.0").as_str())
    );
    let mut names = Vec::new();
    for line in headers {
        let (name, value) = line.split_once(": ").expect("a header line");
        assert!(!value.contains(['\r', '\n']));
        match name {
            "Host" => assert_eq!(value, "localhost"),
            "Connection" => assert_eq!(value, "close"),
            "Authorization" => assert_eq!(value, "Bearer token"),
            "Content-Type" => assert_eq!(value, "application/json"),
            "Content-Length" => assert_eq!(value, body.len().to_string()),
            "X-BiGit-Quarantine" => {
                assert_eq!(Some(value), quarantine);
                assert!(
                    value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                );
            }
            other => panic!("unexpected header {other:?}"),
        }
        names.push(name);
    }
    assert_eq!(
        names.len(),
        5 + usize::from(names.contains(&"X-BiGit-Quarantine"))
    );

    let json: serde_json::Value = serde_json::from_str(body).expect("the body is JSON");
    let updates = json["updates"].as_array().expect("updates");
    assert_eq!(updates.len(), lines.lines().count());
    assert!((1..=1024).contains(&updates.len()));
    for (update, line) in updates.iter().zip(lines.lines()) {
        let old = update["old_sha"].as_str().expect("old_sha");
        let new = update["new_sha"].as_str().expect("new_sha");
        let name = update["ref_name"].as_str().expect("ref_name");
        for sha in [old, new] {
            assert!(sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert!(name.starts_with("refs/") && !name.chars().any(char::is_control));
        assert_eq!(format!("{old} {new} {name}"), line);
    }
    let options = json
        .get("push_options")
        .and_then(|o| o.as_array())
        .map_or(0, Vec::len);
    assert!(options <= 32);
    if hook == "pre-receive" {
        assert_eq!(options, 0, "push options only go to post-receive");
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&flags, rest)) = data.split_first() else {
        return;
    };
    let text = String::from_utf8_lossy(rest);
    let mut parts = text.split('\0');
    let lines = parts.next().unwrap_or_default();
    let reply = parts.next().unwrap_or_default().as_bytes().to_vec();
    let quarantine = parts.next().filter(|_| flags & 2 != 0);
    let options: Vec<&str> = parts.collect();

    // Push options as Git hands them over in the environment.
    let count = if flags & 4 != 0 {
        "999".to_owned()
    } else {
        options.len().to_string()
    };
    let parsed = push_options(|key| {
        if key == "GIT_PUSH_OPTION_COUNT" {
            return Some(count.clone());
        }
        let i: usize = key.strip_prefix("GIT_PUSH_OPTION_")?.parse().ok()?;
        options.get(i).map(|s| (*s).to_owned())
    });
    assert!(parsed.len() <= 32);
    assert!(
        parsed
            .iter()
            .all(|o| o.len() <= 4096 && !o.chars().any(char::is_control))
    );

    let hook = if flags & 1 != 0 {
        "post-receive"
    } else {
        "pre-receive"
    };
    let push = Push {
        hook: hook.into(),
        token: SecretString::from("token"),
        quarantine: quarantine.map(str::to_owned),
        user: 1,
        project: 2,
        push_options: parsed,
    };
    let mut socket = Socket {
        reply: Cursor::new(reply.clone()),
        written: Vec::new(),
    };
    let result = push.send(&mut socket, lines);
    if socket.written.windows(4).any(|w| w == b"\r\n\r\n") {
        check_request(&socket.written, hook, lines, quarantine);
    } else if !socket.written.is_empty() {
        // An invalid quarantine name aborts the request before its header is written.
        assert!(result.is_err());
        assert!(!String::from_utf8_lossy(&socket.written).contains("Quarantine"));
    }
    if result.is_ok() {
        assert!(!socket.written.is_empty());
        assert!(reply.starts_with(b"HTTP/1.0 200 ") || reply.starts_with(b"HTTP/1.1 200 "));
    }
});
