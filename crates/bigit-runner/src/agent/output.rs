//! What the sandbox leaves in `/output`, read back as a tar stream: the agent's
//! `result.json` (what the prompt asks for), the CLI's final message (Claude Code
//! `cli.json`, Codex `last-message.txt` and `events.jsonl`, also the fallback for the
//! result) and its stderr. The runner extracts the JSON result, validates it against the kind's schema
//! (strict: unknown fields, oversize, control characters and unsafe paths are rejected)
//! and only then sends it to the server, which validates it again. Nothing in the output
//! is ever executed.

use bigit_core::ai::{self as rules, Kind, Usage};
use serde_json::Value;
use std::io::Read;

/// Largest `/output` archive read back.
pub const MAX_ARCHIVE: u64 = 8 * 1024 * 1024;
/// Per-file caps.
const MAX_CLI_JSON: u64 = 2 * 1024 * 1024;
const MAX_EVENTS: u64 = 4 * 1024 * 1024;
const MAX_STDERR_TAIL: usize = 2048;

/// Files read from `/output`.
#[derive(Debug, Default)]
pub struct Files {
    pub result_json: Option<Vec<u8>>,
    pub cli_json: Option<Vec<u8>>,
    pub last_message: Option<Vec<u8>>,
    pub events: Option<Vec<u8>>,
    pub stderr: Option<Vec<u8>>,
}

/// Reads the known files from a tar archive of the output directory (as returned by
/// the Docker archive API: entries under `output/`). Links, unknown names and oversize
/// files are ignored.
pub fn read_archive(tar_bytes: &[u8]) -> Result<Files, String> {
    let mut files = Files::default();
    let mut archive = tar::Archive::new(tar_bytes);
    let entries = archive
        .entries()
        .map_err(|_| "the agent's output could not be read".to_owned())?;
    for entry in entries {
        let entry = entry.map_err(|_| "the agent's output could not be read".to_owned())?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let name = entry
            .path()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let (slot, cap) = match name.as_str() {
            "result.json" => (&mut files.result_json, MAX_CLI_JSON),
            "cli.json" => (&mut files.cli_json, MAX_CLI_JSON),
            "last-message.txt" => (&mut files.last_message, MAX_CLI_JSON),
            "events.jsonl" => (&mut files.events, MAX_EVENTS),
            "cli.err" => (&mut files.stderr, MAX_EVENTS),
            _ => continue,
        };
        let mut data = Vec::new();
        entry
            .take(cap + 1)
            .read_to_end(&mut data)
            .map_err(|_| "the agent's output could not be read".to_owned())?;
        if data.len() as u64 > cap {
            if name == "cli.err" {
                let start = data.len() - MAX_STDERR_TAIL.min(data.len());
                data = data[start..].to_vec();
            } else {
                return Err(format!("the agent's {name} is too large"));
            }
        }
        *slot = Some(data);
    }
    Ok(files)
}

/// The model and context figures `bigit-agent-stream` leaves in `/output/usage.json`
/// (`limits` never come from the sandbox). Anything unexpected counts as nothing.
pub fn run_report(tar_bytes: &[u8]) -> rules::RunReport {
    let read = || -> Option<rules::RunReport> {
        for entry in tar::Archive::new(tar_bytes).entries().ok()? {
            let entry = entry.ok()?;
            let named = entry
                .path()
                .ok()
                .is_some_and(|p| p.file_name().is_some_and(|n| n == "usage.json"));
            if entry.header().entry_type().is_file() && named {
                let mut data = Vec::new();
                entry.take(4096).read_to_end(&mut data).ok()?;
                return serde_json::from_slice(&data).ok();
            }
        }
        None
    };
    rules::RunReport {
        limits: None,
        ..read().unwrap_or_default()
    }
}

/// The agent's final message and its usage figures.
#[derive(Debug, PartialEq)]
pub struct Final {
    pub text: String,
    pub usage: Usage,
}

/// Claude Code `--output-format json`: `{type: "result", is_error, result, total_cost_usd,
/// duration_ms, usage: {input_tokens, output_tokens}}`.
fn claude(cli_json: &[u8]) -> Result<Final, String> {
    let v: Value = serde_json::from_slice(cli_json)
        .map_err(|_| "the agent's final message is not valid JSON".to_owned())?;
    if v.get("is_error").and_then(Value::as_bool) == Some(true)
        || v.get("type").and_then(Value::as_str) != Some("result")
    {
        return Err("the agent reported an error".into());
    }
    let text = v
        .get("result")
        .and_then(Value::as_str)
        .ok_or("the agent produced no final message")?
        .to_owned();
    let usage = v.get("usage");
    let n = |k: &str| usage.and_then(|u| u.get(k)).and_then(Value::as_i64);
    Ok(Final {
        text,
        usage: Usage {
            cost_usd: v.get("total_cost_usd").and_then(Value::as_f64),
            tokens_in: n("input_tokens"),
            tokens_out: n("output_tokens"),
            duration_ms: v.get("duration_ms").and_then(Value::as_i64),
        }
        .sanitized(),
    })
}

/// Codex `exec --json --output-last-message`: the last message as text, token counts
/// summed from `turn.completed` events.
fn codex(last: &[u8], events: Option<&[u8]>) -> Result<Final, String> {
    let text = String::from_utf8(last.to_vec())
        .map_err(|_| "the agent's final message is not UTF-8".to_owned())?;
    let (mut tin, mut tout, mut seen) = (0i64, 0i64, false);
    for line in events.unwrap_or_default().split(|b| *b == b'\n') {
        let Ok(v) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        if v.get("type").and_then(Value::as_str) == Some("turn.completed")
            && let Some(u) = v.get("usage")
        {
            seen = true;
            tin = tin.saturating_add(u.get("input_tokens").and_then(Value::as_i64).unwrap_or(0));
            tout = tout.saturating_add(u.get("output_tokens").and_then(Value::as_i64).unwrap_or(0));
        }
    }
    Ok(Final {
        text,
        usage: Usage {
            cost_usd: None,
            tokens_in: seen.then_some(tin),
            tokens_out: seen.then_some(tout),
            duration_ms: None,
        }
        .sanitized(),
    })
}

/// The agent's result and usage: `result.json` when the agent wrote it, otherwise the
/// final message of the backend that ran (Claude Code format first: the fake agent
/// writes it too). Usage always comes from the CLI's own report.
pub fn final_message(files: &Files) -> Result<Final, String> {
    let reported = if let Some(cli) = &files.cli_json {
        claude(cli)
    } else if let Some(last) = &files.last_message {
        codex(last, files.events.as_deref())
    } else {
        Err("the agent produced no final message".into())
    };
    match &files.result_json {
        Some(result) => {
            let text = String::from_utf8(result.clone())
                .map_err(|_| "the agent's result.json is not UTF-8".to_owned())?;
            // A CLI that reported an error failed, whatever it left behind.
            match reported {
                Err(e) if e == "the agent reported an error" => Err(e),
                Ok(f) => Ok(Final {
                    text,
                    usage: f.usage,
                }),
                Err(_) => Ok(Final {
                    text,
                    usage: Usage::default(),
                }),
            }
        }
        None => reported,
    }
}

/// The JSON object in a final message: the whole text, the inside of a single fenced
/// code block, or the span from the first `{` to the last `}`.
pub fn extract_json(text: &str) -> &str {
    let t = text.trim();
    if t.starts_with('{') {
        return t;
    }
    if let Some(start) = t.find("```") {
        let after = &t[start + 3..];
        let body = after.find('\n').map_or(after, |nl| &after[nl + 1..]);
        if let Some(end) = body.find("```") {
            return body[..end].trim();
        }
    }
    match (t.find('{'), t.rfind('}')) {
        (Some(a), Some(b)) if a < b => &t[a..=b],
        _ => t,
    }
}

/// Validates the agent's result for `kind`: the parsed, schema-checked output.
pub fn validate(kind: Kind, text: &str) -> Result<Value, String> {
    let json = extract_json(text);
    let output = rules::validate(kind, json.as_bytes())
        .map_err(|e| format!("the agent's output was rejected: {e}"))?;
    serde_json::to_value(&output).map_err(|_| "the agent's output was rejected".into())
}

/// The last lines of the CLI's stderr for the job log, with secrets removed.
pub fn stderr_tail(files: &Files) -> Option<String> {
    let data = files.stderr.as_deref()?;
    let start = data.len() - MAX_STDERR_TAIL.min(data.len());
    let text = String::from_utf8_lossy(&data[start..]);
    let clean: String = text
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .collect();
    let clean = rules::redact(&clean);
    (!clean.trim().is_empty()).then_some(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = tar::Builder::new(Vec::new());
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_cksum();
            b.append_data(&mut h, format!("output/{name}"), *data)
                .unwrap();
        }
        b.into_inner().unwrap()
    }

    #[test]
    fn claude_output() {
        let result = r#"Here you go:
```json
{"answer": "Use the retry helper."}
```"#;
        let cli = serde_json::json!({"type": "result", "is_error": false, "result": result,
            "total_cost_usd": 0.12, "duration_ms": 5000, "usage": {"input_tokens": 10, "output_tokens": 5}});
        let files = read_archive(&tar_of(&[("cli.json", cli.to_string().as_bytes())])).unwrap();
        let f = final_message(&files).unwrap();
        assert_eq!(f.usage.tokens_in, Some(10));
        assert_eq!(f.usage.cost_usd, Some(0.12));
        let v = validate(Kind::MentionAnswer, &f.text).unwrap();
        assert_eq!(v["answer"], "Use the retry helper.");
    }

    #[test]
    fn codex_output() {
        let events = b"{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":7,\"output_tokens\":3}}\nnot json\n{\"type\":\"turn.completed\",\"usage\":{\"input_tokens\":1,\"output_tokens\":1}}\n";
        let files = read_archive(&tar_of(&[
            ("last-message.txt", br#"{"notes": "- Fixed a bug"}"#),
            ("events.jsonl", events),
        ]))
        .unwrap();
        let f = final_message(&files).unwrap();
        assert_eq!((f.usage.tokens_in, f.usage.tokens_out), (Some(8), Some(4)));
        validate(Kind::ReleaseNotes, &f.text).unwrap();
    }

    #[test]
    fn hostile_outputs_are_rejected() {
        // Unknown fields, wrong kind, traversal, not JSON, oversize.
        assert!(validate(Kind::MentionAnswer, r#"{"answer":"x","run":"rm -rf /"}"#).is_err());
        assert!(validate(Kind::MentionAnswer, r#"{"notes":"x"}"#).is_err());
        let traversal = r#"{"summary":"s","comments":[{"path":"../../etc/passwd","line":1,"side":"new","body":"b","severity":"info"}]}"#;
        assert!(validate(Kind::MrReview, traversal).is_err());
        assert!(validate(Kind::MentionAnswer, "I could not do it").is_err());
        let big = format!(r#"{{"answer":"{}"}}"#, "a".repeat(300 * 1024));
        assert!(validate(Kind::MentionAnswer, &big).is_err());
        let error = serde_json::json!({"type": "result", "is_error": true, "result": "{}"});
        let files = read_archive(&tar_of(&[("cli.json", error.to_string().as_bytes())])).unwrap();
        assert!(final_message(&files).is_err());
        assert!(final_message(&Files::default()).is_err());
    }

    #[test]
    fn oversize_files_and_links_are_refused() {
        let big = vec![b'x'; (MAX_CLI_JSON + 1) as usize];
        assert!(read_archive(&tar_of(&[("cli.json", &big)])).is_err());
        let mut b = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_entry_type(tar::EntryType::Symlink);
        h.set_size(0);
        h.set_cksum();
        b.append_link(&mut h, "output/cli.json", "/etc/shadow")
            .unwrap();
        let files = read_archive(&b.into_inner().unwrap()).unwrap();
        assert!(files.cli_json.is_none());
    }

    #[test]
    fn result_json_wins_and_usage_comes_from_the_cli() {
        let cli = serde_json::json!({"type": "result", "is_error": false, "result": "done",
            "total_cost_usd": 0.5, "usage": {"input_tokens": 3, "output_tokens": 4}});
        let files = read_archive(&tar_of(&[
            ("result.json", br#"{"notes": "- From the file"}"#),
            ("cli.json", cli.to_string().as_bytes()),
        ]))
        .unwrap();
        let f = final_message(&files).unwrap();
        assert_eq!(f.text, r#"{"notes": "- From the file"}"#);
        assert_eq!(f.usage.tokens_in, Some(3));
        let only = read_archive(&tar_of(&[("result.json", br#"{"notes": "x"}"#)])).unwrap();
        assert_eq!(final_message(&only).unwrap().usage, Usage::default());
        let failed = serde_json::json!({"type": "result", "is_error": true, "result": "x"});
        let files = read_archive(&tar_of(&[
            ("result.json", br#"{"notes": "x"}"#),
            ("cli.json", failed.to_string().as_bytes()),
        ]))
        .unwrap();
        assert!(final_message(&files).is_err());
    }

    #[test]
    fn run_reports_never_carry_limits() {
        let json = br#"{"model":"claude-opus-5-6","context_tokens":45000,"context_window":200000,
            "limits":{"status":"rejected"}}"#;
        let r = run_report(&tar_of(&[("usage.json", json)]));
        assert_eq!(r.context_tokens, Some(45_000));
        assert_eq!(r.limits, None);
        assert_eq!(
            run_report(&tar_of(&[("usage.json", b"nope")])),
            Default::default()
        );
        assert_eq!(run_report(b"not a tar"), Default::default());
    }

    #[test]
    fn stderr_is_redacted() {
        let err = format!("boom token sk-{} \u{1b}[0m end", "a".repeat(30));
        let files = Files {
            stderr: Some(err.into_bytes()),
            ..Default::default()
        };
        let t = stderr_tail(&files).unwrap();
        assert!(t.contains("[REDACTED]") && !t.contains("aaaaaaaaaa") && !t.contains('\u{1b}'));
    }
}
