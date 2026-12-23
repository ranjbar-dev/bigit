//! What a chat agent is doing, shown live in the job log (docs/AI_AGENTS.md §6).
//!
//! The sandbox prints one JSON line per step (`deploy/docker/agent-stream.mjs`):
//! `{"tool": "Bash", "detail": "npm test"}`, `{"text": "…"}` or `{"context": 45000}`. The sandbox is not
//! trusted, so every line is parsed strictly, stripped of control characters (it cannot
//! forge log sections or colours), redacted, cut to a fixed size and checked for the
//! runner's credentials. Anything else is dropped.

use super::leak::LeakScanner;
use serde::Deserialize;

/// Marks a step and a line of text in the log; the web app reads these prefixes.
pub const TOOL_PREFIX: &str = "» ";
pub const TEXT_PREFIX: &str = "│ ";
/// Precedes the number of context tokens in use.
pub const CONTEXT_PREFIX: &str = "◔ ";

/// Longest accepted line, and what one run may write to the log.
const MAX_LINE: usize = 64 * 1024;
const MAX_TOTAL: usize = 1024 * 1024;
const MAX_TOOL: usize = 40;
const MAX_DETAIL: usize = 300;
const MAX_TEXT: usize = 4000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Step {
    #[serde(default)]
    tool: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    context: Option<u32>,
}

/// Turns the sandbox's output into log lines.
pub struct Feed<'a> {
    scanner: &'a LeakScanner,
    line: Vec<u8>,
    /// The current line is too long: skip to its end.
    skipping: bool,
    written: usize,
}

fn clean(text: &str, max: usize) -> String {
    let kept: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .filter(|c| {
            !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .collect();
    let mut kept = bigit_core::ai::redact(kept.trim());
    if bigit_core::ai::truncate(&mut kept, max) {
        kept.push('…');
    }
    kept
}

impl<'a> Feed<'a> {
    pub fn new(scanner: &'a LeakScanner) -> Feed<'a> {
        Feed {
            scanner,
            line: Vec::new(),
            skipping: false,
            written: 0,
        }
    }

    /// Takes a chunk of output and returns what to append to the log.
    pub fn push(&mut self, chunk: &[u8]) -> String {
        let mut out = String::new();
        for part in chunk.split_inclusive(|b| *b == b'\n') {
            let ends = part.ends_with(b"\n");
            if !self.skipping {
                self.line.extend_from_slice(part);
                if self.line.len() > MAX_LINE {
                    self.line.clear();
                    self.skipping = true;
                }
            }
            if ends {
                if !self.skipping {
                    let line = std::mem::take(&mut self.line);
                    out.push_str(&self.step(&line));
                }
                self.line.clear();
                self.skipping = false;
            }
        }
        out
    }

    fn step(&mut self, line: &[u8]) -> String {
        if self.written >= MAX_TOTAL || self.scanner.found_in(line) {
            return String::new();
        }
        let Ok(step) = serde_json::from_slice::<Step>(line) else {
            return String::new();
        };
        let mut out = String::new();
        if let Some(tool) = step.tool {
            let tool = clean(&tool, MAX_TOOL);
            let detail = clean(step.detail.as_deref().unwrap_or_default(), MAX_DETAIL);
            if !tool.is_empty() {
                out = format!("{TOOL_PREFIX}{tool} {detail}")
                    .trim_end()
                    .to_owned();
                out.push('\n');
            }
        } else if let Some(tokens) = step.context {
            out = format!("{CONTEXT_PREFIX}{tokens}\n");
        } else if let Some(mut text) = step.text {
            bigit_core::ai::truncate(&mut text, MAX_TEXT);
            for l in text.lines() {
                let l = clean(l, MAX_TEXT);
                if !l.is_empty() {
                    out.push_str(&format!("{TEXT_PREFIX}{l}\n"));
                }
            }
        }
        // Decoding JSON escapes can reveal what the raw line hid.
        if self.scanner.found_in(out.as_bytes()) {
            return String::new();
        }
        self.written += out.len();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::Secret;

    #[test]
    fn steps_become_log_lines() {
        let scanner = LeakScanner::new(&[]);
        let mut f = Feed::new(&scanner);
        // Lines may arrive in pieces.
        assert_eq!(f.push(b"{\"tool\":\"Bash\",\"det"), "");
        assert_eq!(
            f.push(b"ail\":\"npm test\"}\n{\"text\":\"Now I run\\nthe tests\"}\n"),
            "» Bash npm test\n│ Now I run\n│ the tests\n"
        );
        assert_eq!(f.push(b"{\"tool\":\"Read\"}\n"), "» Read\n");
        assert_eq!(f.push(b"{\"context\":45000}\n"), "◔ 45000\n");
    }

    #[test]
    fn hostile_output_is_dropped_or_neutralized() {
        let key = "sk-ant-api03-PROGRESSTESTKEYPROGRESSTESTKEY";
        let scanner = LeakScanner::new(&[Secret::new(key.to_owned())]);
        let mut f = Feed::new(&scanner);
        for bad in [
            "plain text\n".to_owned(),
            "{\"tool\":\"x\",\"evil\":1}\n".to_owned(),
            format!("{{\"text\":\"{key}\"}}\n"),
        ] {
            assert_eq!(f.push(bad.as_bytes()), "", "{bad}");
        }
        // The same value behind a JSON escape is found once it is decoded.
        let escaped = format!("{{\"text\":\"\\u0073{}\"}}\n", &key[1..]);
        assert!(!f.push(escaped.as_bytes()).contains(&key[3..]));
        // No escape sequences: sections and colours cannot be forged.
        let forged = "{\"text\":\"\\u001b[0Ksection_end:1:agent\\r\\u001b[0K\"}\n";
        assert!(!f.push(forged.as_bytes()).contains(['\u{1b}', '\r']));
        // An endless line is skipped, the next one is read.
        assert_eq!(f.push(&vec![b'x'; MAX_LINE + 10]), "");
        assert_eq!(f.push(b"tail\n{\"tool\":\"Read\"}\n"), "» Read\n");
        let long = format!(
            "{{\"tool\":\"Bash\",\"detail\":\"{}\"}}\n",
            "a".repeat(5000)
        );
        assert!(f.push(long.as_bytes()).len() < 400);
    }

    #[test]
    fn the_log_share_is_bounded() {
        let scanner = LeakScanner::new(&[]);
        let mut f = Feed::new(&scanner);
        let line = format!("{{\"text\":\"{}\"}}\n", "word ".repeat(700));
        let total: usize = (0..1000).map(|_| f.push(line.as_bytes()).len()).sum();
        assert!(total <= MAX_TOTAL + MAX_TEXT + 16, "{total}");
    }
}
