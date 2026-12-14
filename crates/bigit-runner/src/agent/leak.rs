//! Credential leak detection for agent jobs (docs/AI_AGENTS.md §4.2). Before the runner
//! pushes an agent's changes or sends its result, it scans the agent's work tree and
//! output for the exact bytes of every provider credential it holds for the task, in
//! plain, base64 (standard and URL-safe, at every byte alignment), hex and URL-encoded
//! form. A match fails the task: nothing is pushed or sent (redaction would leave the
//! rest of a deliberate exfiltration in place).

use crate::secret::Secret;
use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};
use base64::Engine;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Shortest encoded fragment searched for (shorter ones would match by chance).
const MIN_FRAGMENT: usize = 16;

/// The byte patterns that reveal `value`.
pub fn patterns(value: &str) -> Vec<Vec<u8>> {
    let raw = value.as_bytes();
    if raw.len() < 8 {
        return Vec::new();
    }
    let mut out: BTreeSet<Vec<u8>> = crate::mask::variants(value).into_iter().collect();
    let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    // Every byte percent-escaped (canonical URL encoding leaves most of a key as is).
    let escaped: String = raw.iter().map(|b| format!("%{b:02X}")).collect();
    out.insert(escaped.to_ascii_lowercase().into_bytes());
    out.insert(escaped.into_bytes());
    out.insert(hex.to_ascii_uppercase().into_bytes());
    out.insert(hex.into_bytes());
    // Base64 of a larger text that contains the value at any of the three alignments:
    // the characters that depend on the value's bytes only.
    for engine in [
        &base64::engine::general_purpose::STANDARD,
        &base64::engine::general_purpose::URL_SAFE,
    ] {
        for shift in 0..3usize {
            let mut data = vec![0u8; shift];
            data.extend_from_slice(raw);
            let enc = engine.encode(&data);
            let enc = enc.trim_end_matches('=');
            // Skip the first group when it mixes in prefix bytes, and the last group,
            // which mixes in whatever follows the value.
            let start = if shift == 0 { 0 } else { 4 };
            let end = enc.len().saturating_sub(4);
            if end > start && end - start >= MIN_FRAGMENT {
                out.insert(enc.as_bytes()[start..end].to_vec());
            }
        }
    }
    out.into_iter().filter(|p| p.len() >= 8).collect()
}

/// The patterns of every credential of one task.
#[derive(Clone)]
pub struct LeakScanner {
    automaton: Option<Arc<AhoCorasick>>,
    longest: usize,
}

impl LeakScanner {
    pub fn new(secrets: &[Secret]) -> LeakScanner {
        let all: BTreeSet<Vec<u8>> = secrets.iter().flat_map(|s| patterns(s.expose())).collect();
        let longest = all.iter().map(Vec::len).max().unwrap_or(0);
        let automaton = if all.is_empty() {
            None
        } else {
            AhoCorasickBuilder::new()
                .match_kind(MatchKind::LeftmostFirst)
                .build(&all)
                .ok()
                .map(Arc::new)
        };
        LeakScanner { automaton, longest }
    }

    pub fn is_empty(&self) -> bool {
        self.automaton.is_none()
    }

    /// Whether `data` reveals a credential.
    pub fn found_in(&self, data: &[u8]) -> bool {
        self.automaton.as_ref().is_some_and(|ac| ac.is_match(data))
    }

    /// A scan over a stream of chunks (values split across chunks are found).
    pub fn stream(&self) -> LeakStream {
        LeakStream {
            scanner: self.clone(),
            tail: Vec::new(),
            found: false,
        }
    }
}

pub struct LeakStream {
    scanner: LeakScanner,
    tail: Vec<u8>,
    found: bool,
}

impl LeakStream {
    /// Feeds a chunk; returns whether a credential was found so far.
    pub fn push(&mut self, chunk: &[u8]) -> bool {
        if self.found {
            return true;
        }
        let Some(ac) = self.scanner.automaton.clone() else {
            return false;
        };
        let mut buf = std::mem::take(&mut self.tail);
        buf.extend_from_slice(chunk);
        if ac.is_match(&buf) {
            self.found = true;
            return true;
        }
        let keep = self.scanner.longest.saturating_sub(1).min(buf.len());
        self.tail = buf[buf.len() - keep..].to_vec();
        false
    }

    pub fn found(&self) -> bool {
        self.found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "sk-ant-api03-Zx9_Q-abcdefghijklmnopqrstuvwxyz0123";

    fn scanner() -> LeakScanner {
        LeakScanner::new(&[Secret::new(KEY), Secret::new("short")])
    }

    #[test]
    fn finds_plain_and_encoded_forms_anywhere() {
        let s = scanner();
        let b64 = |d: &[u8]| base64::engine::general_purpose::STANDARD.encode(d);
        let url = |d: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(d);
        let mut leaks = vec![
            format!("export KEY={KEY}\n"),
            KEY.bytes().map(|b| format!("{b:02x}")).collect(),
            KEY.bytes().map(|b| format!("{b:02X}")).collect(),
            format!(
                "q={}",
                KEY.bytes().map(|b| format!("%{b:02x}")).collect::<String>()
            ),
        ];
        // Inside a larger base64 blob, at every alignment and both alphabets.
        for prefix in ["", "a", "ab", "abc", "{\"key\":\""] {
            let doc = format!("{prefix}{KEY}\"}} trailing");
            leaks.push(b64(doc.as_bytes()));
            leaks.push(url(doc.as_bytes()));
        }
        for leak in leaks {
            assert!(s.found_in(leak.as_bytes()), "{leak}");
        }
        for clean in [
            "nothing to see",
            "sk-ant-api03-other-key-entirely-0000000000",
            "short short short",
        ] {
            assert!(!s.found_in(clean.as_bytes()), "{clean}");
        }
        assert!(LeakScanner::new(&[]).is_empty());
    }

    #[test]
    fn streams_find_values_split_across_chunks() {
        let s = scanner();
        let text = format!("{}{KEY}{}", "x".repeat(5000), "y".repeat(100));
        let bytes = text.as_bytes();
        for size in [1, 7, 64, 4096] {
            let mut st = s.stream();
            let mut hit = false;
            for c in bytes.chunks(size) {
                hit |= st.push(c);
            }
            assert!(hit && st.found(), "chunk size {size}");
        }
        let mut st = s.stream();
        for c in "a".repeat(10_000).as_bytes().chunks(333) {
            assert!(!st.push(c));
        }
    }
}
