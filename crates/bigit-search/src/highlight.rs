//! Code snippets with line numbers and highlighted matches.
use std::collections::HashSet;

use serde::Serialize;

use crate::tokenize;

/// Most matching regions per file.
pub const MAX_CHUNKS: usize = 3;
/// Lines of context around a match.
pub const CONTEXT: usize = 1;
/// Most lines per snippet.
pub const MAX_LINES: usize = 12;
/// Longest line shown, in characters.
pub const MAX_LINE_CHARS: usize = 500;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Line {
    /// 1-based line number in the file.
    pub number: u32,
    pub text: String,
    /// `[start, end)` in UTF-16 code units of `text` (what browsers index strings by).
    pub highlights: Vec<[u32; 2]>,
}

fn utf16(text: &str, byte: usize) -> u32 {
    u32::try_from(text[..byte].encode_utf16().count()).unwrap_or(u32::MAX)
}

fn line(number: usize, raw: &str, words: &HashSet<&str>) -> (Line, bool) {
    let text = match raw.char_indices().nth(MAX_LINE_CHARS) {
        Some((cut, _)) => &raw[..cut],
        None => raw,
    };
    let mut ranges: Vec<(usize, usize)> = tokenize::tokens(text)
        .into_iter()
        .filter(|(t, ..)| words.contains(t.as_str()))
        .map(|(_, a, b, _)| (a, b))
        .collect();
    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (a, b) in ranges {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let hit = !merged.is_empty();
    (
        Line {
            number: u32::try_from(number).unwrap_or(u32::MAX),
            text: text.to_owned(),
            highlights: merged
                .into_iter()
                .map(|(a, b)| [utf16(text, a), utf16(text, b)])
                .collect(),
        },
        hit,
    )
}

/// Up to [`MAX_CHUNKS`] regions of `content` around lines containing `words`; the first
/// lines of the file when no line matches (the path matched).
pub fn snippet<'a>(content: &str, words: impl IntoIterator<Item = &'a str>) -> Vec<Line> {
    let words: HashSet<&str> = words.into_iter().collect();
    let lines: Vec<&str> = content.lines().collect();
    let mut matches = Vec::new();
    for (i, raw) in lines.iter().enumerate() {
        if matches.len() == MAX_CHUNKS {
            break;
        }
        let (_, hit) = line(i + 1, raw, &words);
        if hit && matches.last().is_none_or(|&m: &usize| i > m + 2 * CONTEXT) {
            matches.push(i);
        }
    }
    if matches.is_empty() {
        return lines
            .iter()
            .take(2 * CONTEXT + 1)
            .enumerate()
            .map(|(i, raw)| line(i + 1, raw, &words).0)
            .collect();
    }
    let mut out: Vec<Line> = Vec::new();
    for m in matches {
        let from = m.saturating_sub(CONTEXT);
        let to = (m + CONTEXT).min(lines.len() - 1);
        for (i, raw) in lines.iter().enumerate().take(to + 1).skip(from) {
            if out.len() == MAX_LINES {
                return out;
            }
            if out.last().is_some_and(|l| l.number as usize > i) {
                continue;
            }
            out.push(line(i + 1, raw, &words).0);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_are_highlighted_with_line_numbers() {
        let content = "use std::io;\n\nfn parseConfig() {}\nlet x = 1;\nlet y = 2;\nlet z = 3;\n// config again\n";
        let s = snippet(content, ["config"]);
        let numbers: Vec<u32> = s.iter().map(|l| l.number).collect();
        assert_eq!(numbers, vec![2, 3, 4, 6, 7]);
        assert_eq!(s[1].text, "fn parseConfig() {}");
        assert_eq!(s[1].highlights, vec![[8, 14]]);
        assert_eq!(s[4].highlights, vec![[3, 9]]);
        // The whole identifier and its part overlap: one range.
        let s = snippet("parse_config()", ["parse_config", "config"]);
        assert_eq!(s[0].highlights, vec![[0, 12]]);
    }

    #[test]
    fn ranges_count_utf16_units() {
        let s = snippet("// 😀 naïve foo", ["foo"]);
        // "// " = 3, the emoji = 2 units, " naïve " = 7.
        assert_eq!(s[0].highlights, vec![[12, 15]]);
    }

    #[test]
    fn no_match_shows_the_top_and_long_lines_are_cut() {
        let s = snippet("a\nb\nc\nd", ["zzz"]);
        assert_eq!(
            s.iter().map(|l| l.number).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        let long = format!("{} foo", "x ".repeat(400));
        let s = snippet(&long, ["foo", "x"]);
        assert_eq!(s[0].text.chars().count(), MAX_LINE_CHARS);
        assert!(s[0].highlights.iter().all(|r| r[1] <= 500));
        assert!(snippet("", ["a"]).is_empty());
        let many = "hit\n".repeat(100);
        assert!(snippet(&many, ["hit"]).len() <= MAX_LINES);
    }
}
