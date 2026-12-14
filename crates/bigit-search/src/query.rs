//! The search box syntax: words, `"quoted phrases"`, and for code the filters
//! `filename:`, `path:`, `extension:` and `lang:`/`language:` (a leading `-` excludes).
//! There are no wildcards, regular expressions or field syntax beyond these; every
//! word is matched exactly (after lowercasing).
use crate::tokenize;

/// Longest accepted query, in characters.
pub const MAX_QUERY_CHARS: usize = 256;
/// Most words (and filters) in one query.
pub const MAX_TERMS: usize = 32;
/// Longest filter value.
const MAX_FILTER: usize = 255;

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum QueryError {
    #[error("the search must contain at least one word")]
    Empty,
    #[error("the search is longer than 256 characters")]
    TooLong,
    #[error("the search has more than 32 terms")]
    TooManyTerms,
    #[error("wildcards are not supported")]
    Wildcard,
    #[error("the filter value is not valid")]
    Filter,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FilterKind {
    FileName,
    Path,
    Extension,
    Language,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    pub kind: FilterKind,
    pub negated: bool,
    /// Lowercased.
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Query {
    /// Every term must match; a term of several words is a phrase.
    pub terms: Vec<Vec<String>>,
    pub filters: Vec<Filter>,
}

impl Query {
    /// All the words, for highlighting.
    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.terms.iter().flatten().map(String::as_str)
    }
}

/// Splits on whitespace, keeping `"…"` together.
fn pieces(input: &str) -> Vec<(bool, &str)> {
    let mut out = Vec::new();
    let mut rest = input;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            return out;
        }
        if let Some(r) = rest.strip_prefix('"') {
            let end = r.find('"').unwrap_or(r.len());
            out.push((true, &r[..end]));
            rest = r.get(end + 1..).unwrap_or_default();
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            out.push((false, &rest[..end]));
            rest = &rest[end..];
        }
    }
}

fn filter(piece: &str) -> Option<(FilterKind, bool, &str)> {
    let (negated, p) = match piece.strip_prefix('-') {
        Some(p) => (true, p),
        None => (false, piece),
    };
    let (name, value) = p.split_once(':')?;
    let kind = match name.to_ascii_lowercase().as_str() {
        "filename" => FilterKind::FileName,
        "path" => FilterKind::Path,
        "extension" => FilterKind::Extension,
        "lang" | "language" => FilterKind::Language,
        _ => return None,
    };
    Some((kind, negated, value))
}

/// Parses a search; `code` enables the file filters.
pub fn parse(input: &str, code: bool) -> Result<Query, QueryError> {
    if input.chars().count() > MAX_QUERY_CHARS {
        return Err(QueryError::TooLong);
    }
    let mut q = Query::default();
    for (quoted, piece) in pieces(input) {
        if !quoted && piece.contains(['*', '?']) {
            return Err(QueryError::Wildcard);
        }
        if code
            && !quoted
            && let Some((kind, negated, value)) = filter(piece)
        {
            let mut value = value.trim_matches('/').to_lowercase();
            if kind == FilterKind::Extension {
                value = value.trim_start_matches('.').to_owned();
            }
            if value.is_empty()
                || value.len() > MAX_FILTER
                || value.chars().any(char::is_control)
                || value
                    .split('/')
                    .any(|s| s.is_empty() || s == "." || s == "..")
            {
                return Err(QueryError::Filter);
            }
            q.filters.push(Filter {
                kind,
                negated,
                value,
            });
            continue;
        }
        let words = tokenize::words(piece);
        if words.is_empty() {
            continue;
        }
        if quoted || words.len() > 1 {
            q.terms.push(words);
        } else {
            q.terms.extend(words.into_iter().map(|w| vec![w]));
        }
    }
    if q.terms.iter().map(Vec::len).sum::<usize>() + q.filters.len() > MAX_TERMS {
        return Err(QueryError::TooManyTerms);
    }
    if q.terms.is_empty() {
        return Err(QueryError::Empty);
    }
    Ok(q)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn words_phrases_and_filters() {
        let q = parse(
            r#"Foo "hello world" foo.bar -lang:Rust path:/src/net/ extension:.RS"#,
            true,
        )
        .unwrap();
        assert_eq!(
            q.terms,
            vec![w(&["foo"]), w(&["hello", "world"]), w(&["foo", "bar"])]
        );
        assert_eq!(
            q.filters,
            vec![
                Filter {
                    kind: FilterKind::Language,
                    negated: true,
                    value: "rust".into()
                },
                Filter {
                    kind: FilterKind::Path,
                    negated: false,
                    value: "src/net".into()
                },
                Filter {
                    kind: FilterKind::Extension,
                    negated: false,
                    value: "rs".into()
                },
            ]
        );
        // Outside code search a filter is just words.
        let q = parse("filename:main", false).unwrap();
        assert_eq!(q.terms, vec![w(&["filename", "main"])]);
        // An unclosed quote runs to the end.
        assert_eq!(parse("\"a b", false).unwrap().terms, vec![w(&["a", "b"])]);
    }

    #[test]
    fn abuse_is_refused() {
        assert_eq!(parse("", false), Err(QueryError::Empty));
        assert_eq!(parse("  !!! ...  ", false), Err(QueryError::Empty));
        assert_eq!(parse("lang:rust", true), Err(QueryError::Empty));
        assert_eq!(parse("foo*", false), Err(QueryError::Wildcard));
        assert_eq!(parse("fo?o", true), Err(QueryError::Wildcard));
        assert_eq!(parse(&"a ".repeat(200), false), Err(QueryError::TooLong));
        assert_eq!(
            parse(&"a ".repeat(33), false),
            Err(QueryError::TooManyTerms)
        );
        assert_eq!(parse("x path:../etc", true), Err(QueryError::Filter));
        assert_eq!(parse("x path:a//b", true), Err(QueryError::Filter));
        assert_eq!(parse("x filename:", true), Err(QueryError::Filter));
        // Quoted wildcards are punctuation, not operators.
        assert_eq!(parse("\"a*b\"", false).unwrap().terms, vec![w(&["a", "b"])]);
        // Words too long to be indexed cannot match anything.
        assert_eq!(parse(&"é".repeat(100), false), Err(QueryError::Empty));
        assert!(parse(&format!("{} x", "y".repeat(60)), false).is_ok());
    }
}
