//! Streaming redaction of masked values (CI_SPEC.md §6 "Masking").
//!
//! The masker searches for every masked value and its base64 and URL-encoded
//! forms with one Aho-Corasick automaton. It holds back the last
//! `longest pattern - 1` bytes of each chunk, so a value split across chunk
//! boundaries is still found.

use aho_corasick::{AhoCorasick, AhoCorasickBuilder, MatchKind};
use base64::Engine;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Text that replaces a masked value in the trace (same as GitLab).
pub const MASK: &[u8] = b"[MASKED]";

/// Set of patterns to redact, shared by every stream of one job.
#[derive(Clone)]
pub struct MaskSet {
    automaton: Option<Arc<AhoCorasick>>,
    longest: usize,
}

impl MaskSet {
    /// Builds a mask set for the given secret values. Every non-empty value is
    /// masked together with its encoded variants.
    pub fn new<'a>(values: impl IntoIterator<Item = &'a str>) -> MaskSet {
        let mut patterns = BTreeSet::new();
        for value in values {
            for variant in variants(value) {
                patterns.insert(variant);
            }
        }
        let longest = patterns.iter().map(Vec::len).max().unwrap_or(0);
        let automaton = if patterns.is_empty() {
            None
        } else {
            // Building only fails when limits are exceeded; patterns are small.
            AhoCorasickBuilder::new()
                .match_kind(MatchKind::LeftmostLongest)
                .build(&patterns)
                .ok()
                .map(Arc::new)
        };
        MaskSet { automaton, longest }
    }

    pub fn is_empty(&self) -> bool {
        self.automaton.is_none()
    }

    /// Starts a new stream that redacts with this set.
    pub fn stream(&self) -> MaskStream {
        MaskStream {
            set: self.clone(),
            pending: Vec::new(),
        }
    }

    /// Redacts a complete buffer in one go.
    pub fn redact(&self, data: &[u8]) -> Vec<u8> {
        let mut s = self.stream();
        let mut out = s.push(data);
        out.extend(s.finish());
        out
    }
}

/// The encoded forms of a secret that are masked too: standard and URL-safe
/// base64 (padded and unpadded) and percent-encoding (RFC 3986 and form style).
pub fn variants(value: &str) -> Vec<Vec<u8>> {
    if value.is_empty() {
        return Vec::new();
    }
    let raw = value.as_bytes();
    let mut out = vec![raw.to_vec()];
    let b64 = base64::engine::general_purpose::STANDARD.encode(raw);
    out.push(b64.trim_end_matches('=').as_bytes().to_vec());
    out.push(b64.into_bytes());
    let b64url = base64::engine::general_purpose::URL_SAFE.encode(raw);
    out.push(b64url.trim_end_matches('=').as_bytes().to_vec());
    out.push(b64url.into_bytes());
    const UNRESERVED: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');
    let pct = percent_encoding::percent_encode(raw, UNRESERVED).to_string();
    out.push(pct.as_bytes().to_vec());
    // Lower-case hex escapes are equally common.
    out.push(lower_hex_escapes(&pct).into_bytes());
    // application/x-www-form-urlencoded writes spaces as '+'.
    out.push(pct.replace("%20", "+").into_bytes());
    out.retain(|v| !v.is_empty());
    out.sort();
    out.dedup();
    out
}

fn lower_hex_escapes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '%' {
            for _ in 0..2 {
                if let Some(h) = chars.next() {
                    out.push(h.to_ascii_lowercase());
                }
            }
        }
    }
    out
}

/// One redaction stream. Feed chunks with [`MaskStream::push`] and call
/// [`MaskStream::finish`] at the end to release the held-back tail.
pub struct MaskStream {
    set: MaskSet,
    pending: Vec<u8>,
}

impl MaskStream {
    /// Bytes held back because they could be the start of a masked value.
    pub fn pending_len(&self) -> usize {
        self.pending.len()
    }

    pub fn push(&mut self, chunk: &[u8]) -> Vec<u8> {
        let Some(ac) = self.set.automaton.clone() else {
            return chunk.to_vec();
        };
        let mut buf = std::mem::take(&mut self.pending);
        buf.extend_from_slice(chunk);
        let hold = self.set.longest.saturating_sub(1);
        // Every match starting before `safe` fits entirely in `buf`, so it is
        // decided; bytes from `safe` on may still begin a longer match.
        let safe = buf.len().saturating_sub(hold);
        let mut out = Vec::with_capacity(buf.len());
        let mut cursor = 0;
        for m in ac.find_iter(&buf) {
            if m.start() >= safe {
                break;
            }
            out.extend_from_slice(&buf[cursor..m.start()]);
            out.extend_from_slice(MASK);
            cursor = m.end();
        }
        let keep_from = cursor.max(safe);
        out.extend_from_slice(&buf[cursor..keep_from]);
        self.pending = buf[keep_from..].to_vec();
        out
    }

    pub fn finish(&mut self) -> Vec<u8> {
        let rest = std::mem::take(&mut self.pending);
        let Some(ac) = self.set.automaton.clone() else {
            return rest;
        };
        let mut out = Vec::with_capacity(rest.len());
        let mut cursor = 0;
        for m in ac.find_iter(&rest) {
            out.extend_from_slice(&rest[cursor..m.start()]);
            out.extend_from_slice(MASK);
            cursor = m.end();
        }
        out.extend_from_slice(&rest[cursor..]);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream_all(set: &MaskSet, chunks: &[&[u8]]) -> Vec<u8> {
        let mut s = set.stream();
        let mut out = Vec::new();
        for c in chunks {
            out.extend(s.push(c));
        }
        out.extend(s.finish());
        out
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    #[test]
    fn masks_whole_values() {
        let set = MaskSet::new(["s3cr3t-value"]);
        let out = set.redact(b"token=s3cr3t-value; again s3cr3t-value.");
        assert_eq!(out, b"token=[MASKED]; again [MASKED].");
    }

    #[test]
    fn masks_encoded_variants() {
        let secret = "p@ss word/+=?&9";
        let set = MaskSet::new([secret]);
        let b64 = base64::engine::general_purpose::STANDARD.encode(secret);
        let b64url = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(secret);
        let pct = "p%40ss%20word%2F%2B%3D%3F%269";
        let form = "p%40ss+word%2F%2B%3D%3F%269";
        let lower = "p%40ss%20word%2f%2b%3d%3f%269";
        for text in [b64.as_str(), b64url.as_str(), pct, form, lower] {
            let out = set.redact(format!("x {text} y").as_bytes());
            assert_eq!(out, b"x [MASKED] y", "variant {text}");
        }
    }

    #[test]
    fn split_at_every_boundary() {
        let secret = "ABCDEFGH12345678";
        let set = MaskSet::new([secret]);
        let text = format!("start {secret} middle {secret}end");
        let bytes = text.as_bytes();
        for i in 0..=bytes.len() {
            for j in i..=bytes.len() {
                let out = stream_all(&set, &[&bytes[..i], &bytes[i..j], &bytes[j..]]);
                assert_eq!(
                    out, b"start [MASKED] middle [MASKED]end",
                    "split at {i}/{j}"
                );
            }
        }
    }

    #[test]
    fn byte_by_byte_and_adversarial_overlaps() {
        // Overlapping and prefix-related secrets.
        let set = MaskSet::new(["aaaaaaaab", "aaaaaaaa", "zzzzzzzzzz"]);
        let text = b"aaaaaaaaaaaaaaaab zzzzzzzzzzzzz aaaaaaaa!";
        let chunks: Vec<&[u8]> = text.chunks(1).collect();
        let streamed = stream_all(&set, &chunks);
        assert_eq!(streamed, set.redact(text));
        assert!(!contains(&streamed, b"aaaaaaaab"));
        assert!(!contains(&streamed, b"zzzzzzzzzz"));
    }

    #[test]
    fn random_chunking_never_leaks() {
        let secrets = ["correct horse battery", "Zm9vYmFyYmF6cXV4", &"x".repeat(40)];
        let set = MaskSet::new(secrets.iter().copied());
        let mut text = Vec::new();
        for i in 0..200 {
            text.extend_from_slice(format!("line {i} ").as_bytes());
            text.extend_from_slice(secrets[i % 3].as_bytes());
            text.extend_from_slice(b"\n");
        }
        let expected = set.redact(&text);
        let mut seed = 0x9e37_79b9_u32;
        for _ in 0..200 {
            let mut chunks = Vec::new();
            let mut pos = 0;
            while pos < text.len() {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let n = 1 + (seed as usize % 37);
                let end = (pos + n).min(text.len());
                chunks.push(&text[pos..end]);
                pos = end;
            }
            let out = stream_all(&set, &chunks);
            assert_eq!(out, expected);
            for s in &secrets {
                assert!(!contains(&out, s.as_bytes()));
            }
        }
    }

    #[test]
    fn empty_set_passes_through() {
        let set = MaskSet::new([""]);
        assert!(set.is_empty());
        let mut s = set.stream();
        assert_eq!(s.push(b"hello"), b"hello");
        assert!(s.finish().is_empty());
    }

    #[test]
    fn holds_back_only_a_short_tail() {
        let set = MaskSet::new(["12345678"]);
        let mut s = set.stream();
        let out = s.push(b"hello world 1234");
        assert!(s.pending_len() <= variants("12345678").iter().map(Vec::len).max().unwrap());
        let mut all = out;
        all.extend(s.push(b"5678 done"));
        all.extend(s.finish());
        assert_eq!(all, b"hello world [MASKED] done");
    }
}
