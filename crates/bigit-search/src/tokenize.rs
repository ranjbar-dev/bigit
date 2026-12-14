//! The identifier-splitting tokenizer used for every text field.
//!
//! A word is a maximal run of letters, digits and `_`. It is indexed lowercased as a
//! whole, and its camelCase / snake_case parts are indexed at the same position, so
//! `parseHTTPConfig` is found by `parsehttpconfig`, `parse`, `http` and `config`, and
//! `foo.bar` is the phrase `foo bar`. Queries use whole words only (see [`words`]).
//! Nothing is stemmed: code identifiers must match exactly.
use tantivy::tokenizer::{Token, TokenStream, Tokenizer};

/// Name the tokenizer is registered under.
pub const NAME: &str = "bigit_code";
/// Longer words (hashes, base64, minified code) are not indexed.
pub const MAX_WORD: usize = 64;

/// Byte ranges of the words of `text`.
fn runs(text: &str) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut chars = text.char_indices().peekable();
    std::iter::from_fn(move || {
        loop {
            let (start, c) = chars.next()?;
            if !is_word(c) {
                continue;
            }
            let mut end = start + c.len_utf8();
            while let Some(&(i, c)) = chars.peek() {
                if !is_word(c) {
                    break;
                }
                end = i + c.len_utf8();
                chars.next();
            }
            return Some((start, end));
        }
    })
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The parts of a word: split at `_`, at lower→upper (`fooBar`), at the last capital of an
/// upper run followed by lower (`HTTPServer` → `HTTP`, `Server`) and at letter↔digit
/// boundaries are not split (`utf8`, `v2` stay whole). Byte ranges within the word.
fn parts(word: &str) -> Vec<(usize, usize)> {
    let chars: Vec<(usize, char)> = word.char_indices().collect();
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    for (k, &(i, c)) in chars.iter().enumerate() {
        if c == '_' {
            if let Some(s) = start.take() {
                out.push((s, i));
            }
            continue;
        }
        let Some(s) = start else {
            start = Some(i);
            continue;
        };
        let prev = chars[k - 1].1;
        let next = chars.get(k + 1).map(|&(_, c)| c);
        let boundary = (prev.is_lowercase() && c.is_uppercase())
            || (prev.is_uppercase() && c.is_uppercase() && next.is_some_and(char::is_lowercase));
        if boundary {
            out.push((s, i));
            start = Some(i);
        }
    }
    if let Some(s) = start {
        out.push((s, word.len()));
    }
    out
}

/// The whole words of `text`, lowercased, in order (what a query matches on).
pub fn words(text: &str) -> Vec<String> {
    runs(text)
        .map(|(s, e)| &text[s..e])
        .filter(|w| w.len() <= MAX_WORD)
        .map(str::to_lowercase)
        .collect()
}

/// Every indexed token of `text` with its byte range and position: whole words and
/// their parts. The parts of a word take consecutive positions (so the phrase
/// `"parse config"` finds `parseConfig`), and the whole word sits at the first and the
/// last of them (so phrases with the neighbouring words match on either side).
pub fn tokens(text: &str) -> Vec<(String, usize, usize, usize)> {
    let mut out = Vec::new();
    let mut position = 0;
    for (s, e) in runs(text).filter(|(s, e)| e - s <= MAX_WORD) {
        let word = &text[s..e];
        let whole = word.to_lowercase();
        let ps = parts(word);
        out.push((whole.clone(), s, e, position));
        let split = ps.len() > 1 || ps.first().is_some_and(|&(a, b)| b - a != word.len());
        if !split {
            position += 1;
            continue;
        }
        for (k, &(a, b)) in ps.iter().enumerate() {
            let part = word[a..b].to_lowercase();
            if part != whole {
                out.push((part, s + a, s + b, position + k));
            }
        }
        let last = position + ps.len().max(1) - 1;
        if last != position {
            out.push((whole, s, e, last));
        }
        position = last + 1;
    }
    out
}

#[derive(Clone, Default)]
pub struct CodeTokenizer {
    buffer: Vec<Token>,
}

pub struct CodeStream<'a> {
    tokens: &'a mut [Token],
    next: usize,
}

impl Tokenizer for CodeTokenizer {
    type TokenStream<'a> = CodeStream<'a>;

    fn token_stream<'a>(&'a mut self, text: &'a str) -> CodeStream<'a> {
        self.buffer.clear();
        for (t, s, e, position) in tokens(text) {
            self.buffer.push(Token {
                offset_from: s,
                offset_to: e,
                position,
                text: t,
                position_length: 1,
            });
        }
        CodeStream {
            tokens: &mut self.buffer,
            next: 0,
        }
    }
}

impl TokenStream for CodeStream<'_> {
    fn advance(&mut self) -> bool {
        self.next += 1;
        self.next <= self.tokens.len()
    }

    fn token(&self) -> &Token {
        &self.tokens[self.next - 1]
    }

    fn token_mut(&mut self) -> &mut Token {
        &mut self.tokens[self.next - 1]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(s: &str) -> Vec<(String, usize)> {
        tokens(s).into_iter().map(|(t, _, _, p)| (t, p)).collect()
    }

    #[test]
    fn identifiers_are_split() {
        let t = |w: &str, p: usize| (w.to_owned(), p);
        assert_eq!(
            texts("parseHTTPConfig foo_bar.baz"),
            vec![
                t("parsehttpconfig", 0),
                t("parse", 0),
                t("http", 1),
                t("config", 2),
                t("parsehttpconfig", 2),
                t("foo_bar", 3),
                t("foo", 3),
                t("bar", 4),
                t("foo_bar", 4),
                t("baz", 5),
            ]
        );
        assert_eq!(
            texts("HTTPServer"),
            vec![
                t("httpserver", 0),
                t("http", 0),
                t("server", 1),
                t("httpserver", 1)
            ]
        );
        assert_eq!(
            texts("utf8 v2 __init__"),
            vec![t("utf8", 0), t("v2", 1), t("__init__", 2), t("init", 2)]
        );
        assert_eq!(texts("Größe café"), vec![t("größe", 0), t("café", 1)]);
        assert!(texts("").is_empty());
        assert!(texts(&"a".repeat(65)).is_empty());
        assert_eq!(words("Foo.barBaz(x)"), vec!["foo", "barbaz", "x"]);
    }

    #[test]
    fn offsets_point_into_the_text() {
        let s = "let fooBar = 1;";
        for (t, a, b, _) in tokens(s) {
            assert_eq!(s[a..b].to_lowercase(), t);
        }
        let mut tk = CodeTokenizer::default();
        let mut stream = tk.token_stream("aB c");
        let mut seen = Vec::new();
        while stream.advance() {
            seen.push(stream.token().text.clone());
        }
        assert_eq!(seen, vec!["ab", "a", "b", "ab", "c"]);
    }
}
