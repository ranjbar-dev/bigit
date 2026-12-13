//! The `rules:if` / `workflow:rules:if` expression language.
//!
//! Grammar (GitLab-compatible; `&&` binds tighter than `||`):
//!
//! ```text
//! expr    := and ( "||" and )*
//! and     := cmp ( "&&" cmp )*
//! cmp     := primary ( ( "==" | "!=" | "=~" | "!~" ) primary )?
//! primary := $VAR | ${VAR} | "string" | 'string' | null | /regex/flags | "(" expr ")"
//! ```
//!
//! Semantics follow GitLab's Ruby implementation:
//! - an undefined variable is `null`; string literals are taken literally (no expansion);
//! - `==`/`!=` compare values exactly (`null == null`, `"" != null`);
//! - `=~`/`!~` search (unanchored) the left side, as text (`null` is `""`), with the regex on
//!   the right; the right side may be a variable whose value is a `/regex/flags` literal;
//! - `&&`/`||` return one of their operands (Ruby truthiness: only `null`/`false` are falsy);
//! - the final result is true when the value is "present": not `null`, not `false`, and not
//!   a blank string.
//!
//! Regular expressions use the linear-time `regex` crate (RE2 syntax) with size limits.
//! Backreferences and look-around are rejected at parse time with a clear error. Supported
//! flags are `i`, `m`, `s` and `U`.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

use regex::{Regex, RegexBuilder};
use thiserror::Error;

use crate::limits::{
    MAX_EXPRESSION_BYTES, MAX_EXPRESSION_DEPTH, MAX_EXPRESSION_TOKENS, MAX_REGEX_BYTES,
    REGEX_DFA_SIZE_LIMIT, REGEX_SIZE_LIMIT,
};

/// An expression that failed to parse.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ExprError {
    /// Longer than [`MAX_EXPRESSION_BYTES`].
    #[error("the expression is too long (maximum is {MAX_EXPRESSION_BYTES} bytes)")]
    TooLong,
    /// More than [`MAX_EXPRESSION_TOKENS`] tokens.
    #[error("the expression has too many tokens (maximum is {MAX_EXPRESSION_TOKENS})")]
    TooManyTokens,
    /// Parentheses nested deeper than [`MAX_EXPRESSION_DEPTH`].
    #[error("the expression is nested too deeply (maximum is {MAX_EXPRESSION_DEPTH})")]
    TooDeep,
    /// A character sequence that is not a token.
    #[error("unknown token at position {0}")]
    UnknownToken(usize),
    /// A string literal without its closing quote.
    #[error("unterminated string starting at position {0}")]
    UnterminatedString(usize),
    /// A regex literal without its closing `/`.
    #[error("unterminated regular expression starting at position {0}")]
    UnterminatedRegex(usize),
    /// The token stream does not form a valid expression.
    #[error("invalid expression syntax: {0}")]
    Syntax(String),
    /// A regex that is invalid or uses unsupported features.
    #[error("invalid regular expression /{pattern}/: {reason}")]
    Regex {
        /// The pattern.
        pattern: String,
        /// Why it was rejected.
        reason: String,
    },
}

/// Supplies variable values to expression evaluation.
pub trait VariableLookup {
    /// The value of `name`, or `None` when the variable is not defined.
    fn lookup(&self, name: &str) -> Option<Cow<'_, str>>;
}

impl<S: std::hash::BuildHasher> VariableLookup for HashMap<String, String, S> {
    fn lookup(&self, name: &str) -> Option<Cow<'_, str>> {
        self.get(name).map(|v| Cow::Borrowed(v.as_str()))
    }
}

impl VariableLookup for BTreeMap<String, String> {
    fn lookup(&self, name: &str) -> Option<Cow<'_, str>> {
        self.get(name).map(|v| Cow::Borrowed(v.as_str()))
    }
}

impl VariableLookup for [(&str, &str)] {
    fn lookup(&self, name: &str) -> Option<Cow<'_, str>> {
        self.iter()
            .rev()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| Cow::Borrowed(*v))
    }
}

/// A compiled regular expression with the source it came from.
#[derive(Clone, Debug)]
pub struct Pattern {
    source: String,
    regex: Regex,
}

impl Pattern {
    /// Parses a `/pattern/flags` literal (as written in YAML: `coverage`, `only`, …).
    pub fn parse_literal(literal: &str) -> Result<Self, ExprError> {
        let rest = literal.strip_prefix('/').ok_or_else(|| ExprError::Regex {
            pattern: literal.to_owned(),
            reason: "a regular expression must be written as /pattern/flags".into(),
        })?;
        let (body, end) = scan_regex_body(rest).ok_or(ExprError::UnterminatedRegex(0))?;
        let flags = &rest[end..];
        Self::compile(&body, flags)
    }

    /// Whether `literal` looks like a `/pattern/flags` regex literal.
    pub fn is_literal(literal: &str) -> bool {
        literal.len() >= 2
            && literal.starts_with('/')
            && literal
                .strip_prefix('/')
                .and_then(scan_regex_body)
                .is_some_and(|(_, end)| {
                    literal[1 + end..]
                        .bytes()
                        .all(|b| matches!(b, b'i' | b'm' | b's' | b'U'))
                })
    }

    /// Compiles a pattern body with Ruby-style flags.
    pub fn compile(body: &str, flags: &str) -> Result<Self, ExprError> {
        if body.len() > MAX_REGEX_BYTES {
            return Err(ExprError::Regex {
                pattern: truncate(body),
                reason: format!("the pattern is too long (maximum is {MAX_REGEX_BYTES} bytes)"),
            });
        }
        let mut b = RegexBuilder::new(body);
        b.size_limit(REGEX_SIZE_LIMIT)
            .dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
            .nest_limit(64);
        for f in flags.chars() {
            match f {
                'i' => b.case_insensitive(true),
                'm' => b.multi_line(true),
                's' => b.dot_matches_new_line(true),
                'U' => b.swap_greed(true),
                other => {
                    return Err(ExprError::Regex {
                        pattern: truncate(body),
                        reason: format!("unsupported flag `{other}` (supported: i, m, s, U)"),
                    });
                }
            };
        }
        let regex = b.build().map_err(|e| ExprError::Regex {
            pattern: truncate(body),
            reason: simplify_regex_error(&e),
        })?;
        Ok(Pattern {
            source: if flags.is_empty() {
                format!("/{body}/")
            } else {
                format!("/{body}/{flags}")
            },
            regex,
        })
    }

    /// The literal as written (`/pattern/flags`).
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Unanchored search.
    pub fn is_match(&self, text: &str) -> bool {
        self.regex.is_match(text)
    }

    /// The compiled regex.
    pub fn regex(&self) -> &Regex {
        &self.regex
    }
}

fn truncate(s: &str) -> String {
    let mut end = s.len().min(80);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

fn simplify_regex_error(e: &regex::Error) -> String {
    match e {
        regex::Error::CompiledTooBig(_) => "the regular expression is too large".to_owned(),
        regex::Error::Syntax(s) => {
            let last = s.lines().rfind(|l| !l.trim().is_empty()).unwrap_or(s);
            let last = last.trim_start_matches("error: ").trim();
            if last.contains("look-around") || last.contains("backreferences") {
                format!("{last} (look-around and backreferences are not supported)")
            } else {
                last.to_owned()
            }
        }
        other => other.to_string(),
    }
}

/// Scans a regex body after the opening `/`. Returns the body (with `\/` unescaped) and the
/// byte offset just after the closing `/`.
fn scan_regex_body(s: &str) -> Option<(String, usize)> {
    let mut body = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                let (_, n) = chars.next()?;
                if n == '/' {
                    body.push('/');
                } else {
                    body.push('\\');
                    body.push(n);
                }
            }
            '/' => return Some((body, i + 1)),
            c => body.push(c),
        }
    }
    None
}

#[derive(Clone, Debug)]
enum Token {
    Var(String),
    Str(String),
    Null,
    Regex(Box<Pattern>),
    Eq,
    Ne,
    Match,
    NotMatch,
    And,
    Or,
    LParen,
    RParen,
}

fn lex(src: &str) -> Result<Vec<Token>, ExprError> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if out.len() >= MAX_EXPRESSION_TOKENS {
            return Err(ExprError::TooManyTokens);
        }
        let two = b.get(i..i + 2);
        let tok = match (c, two) {
            (_, Some(&[b'=', b'='])) => {
                i += 2;
                Token::Eq
            }
            (_, Some(&[b'!', b'='])) => {
                i += 2;
                Token::Ne
            }
            (_, Some(&[b'=', b'~'])) => {
                i += 2;
                Token::Match
            }
            (_, Some(&[b'!', b'~'])) => {
                i += 2;
                Token::NotMatch
            }
            (_, Some(&[b'&', b'&'])) => {
                i += 2;
                Token::And
            }
            (_, Some(&[b'|', b'|'])) => {
                i += 2;
                Token::Or
            }
            (b'(', _) => {
                i += 1;
                Token::LParen
            }
            (b')', _) => {
                i += 1;
                Token::RParen
            }
            (b'$', _) => {
                let start = i;
                i += 1;
                let braced = b.get(i) == Some(&b'{');
                if braced {
                    i += 1;
                }
                let ns = i;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    i += 1;
                }
                if i == ns {
                    return Err(ExprError::UnknownToken(start));
                }
                let name = src[ns..i].to_owned();
                if braced {
                    if b.get(i) != Some(&b'}') {
                        return Err(ExprError::UnknownToken(start));
                    }
                    i += 1;
                }
                Token::Var(name)
            }
            (b'"' | b'\'', _) => {
                let start = i;
                let end = src[i + 1..]
                    .find(c as char)
                    .ok_or(ExprError::UnterminatedString(start))?;
                let s = src[i + 1..i + 1 + end].to_owned();
                i += end + 2;
                Token::Str(s)
            }
            (b'/', _) => {
                let start = i;
                let (body, end) =
                    scan_regex_body(&src[i + 1..]).ok_or(ExprError::UnterminatedRegex(start))?;
                i += 1 + end;
                let fs = i;
                while i < b.len() && b[i].is_ascii_alphabetic() {
                    i += 1;
                }
                Token::Regex(Box::new(Pattern::compile(&body, &src[fs..i])?))
            }
            (b'n', _) if src[i..].starts_with("null") => {
                let after = b.get(i + 4);
                if after.is_some_and(|a| a.is_ascii_alphanumeric() || *a == b'_') {
                    return Err(ExprError::UnknownToken(i));
                }
                i += 4;
                Token::Null
            }
            _ => return Err(ExprError::UnknownToken(i)),
        };
        out.push(tok);
    }
    Ok(out)
}

#[derive(Clone, Debug)]
enum Ast {
    Var(String),
    Str(String),
    Null,
    Regex(Box<Pattern>),
    Eq(Box<Ast>, Box<Ast>),
    Ne(Box<Ast>, Box<Ast>),
    Match(Box<Ast>, Box<Ast>),
    NotMatch(Box<Ast>, Box<Ast>),
    And(Box<Ast>, Box<Ast>),
    Or(Box<Ast>, Box<Ast>),
}

struct ParserState {
    tokens: Vec<Token>,
    pos: usize,
    depth: usize,
}

impl ParserState {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.pos)
    }

    fn or(&mut self) -> Result<Ast, ExprError> {
        let mut left = self.and()?;
        while matches!(self.peek(), Some(Token::Or)) {
            self.pos += 1;
            let right = self.and()?;
            left = Ast::Or(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn and(&mut self) -> Result<Ast, ExprError> {
        let mut left = self.cmp()?;
        while matches!(self.peek(), Some(Token::And)) {
            self.pos += 1;
            let right = self.cmp()?;
            left = Ast::And(Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn cmp(&mut self) -> Result<Ast, ExprError> {
        let left = self.primary()?;
        let op = match self.peek() {
            Some(Token::Eq) => Ast::Eq,
            Some(Token::Ne) => Ast::Ne,
            Some(Token::Match) => Ast::Match,
            Some(Token::NotMatch) => Ast::NotMatch,
            _ => return Ok(left),
        };
        self.pos += 1;
        let right = self.primary()?;
        if matches!(
            self.peek(),
            Some(Token::Eq | Token::Ne | Token::Match | Token::NotMatch)
        ) {
            return Err(ExprError::Syntax(
                "comparisons cannot be chained; use parentheses".into(),
            ));
        }
        Ok(op(Box::new(left), Box::new(right)))
    }

    fn primary(&mut self) -> Result<Ast, ExprError> {
        let Some(tok) = self.tokens.get(self.pos).cloned() else {
            return Err(ExprError::Syntax("unexpected end of expression".into()));
        };
        self.pos += 1;
        Ok(match tok {
            Token::Var(n) => Ast::Var(n),
            Token::Str(s) => Ast::Str(s),
            Token::Null => Ast::Null,
            Token::Regex(p) => Ast::Regex(p),
            Token::LParen => {
                self.depth += 1;
                if self.depth > MAX_EXPRESSION_DEPTH {
                    return Err(ExprError::TooDeep);
                }
                let inner = self.or()?;
                if !matches!(self.peek(), Some(Token::RParen)) {
                    return Err(ExprError::Syntax("missing closing parenthesis".into()));
                }
                self.pos += 1;
                self.depth -= 1;
                inner
            }
            other => {
                return Err(ExprError::Syntax(format!(
                    "unexpected {}",
                    token_name(&other)
                )));
            }
        })
    }
}

fn token_name(t: &Token) -> &'static str {
    match t {
        Token::Var(_) => "variable",
        Token::Str(_) => "string",
        Token::Null => "null",
        Token::Regex(_) => "regular expression",
        Token::Eq => "`==`",
        Token::Ne => "`!=`",
        Token::Match => "`=~`",
        Token::NotMatch => "`!~`",
        Token::And => "`&&`",
        Token::Or => "`||`",
        Token::LParen => "`(`",
        Token::RParen => "`)`",
    }
}

/// A parsed `rules:if` expression.
#[derive(Clone, Debug)]
pub struct Expression {
    source: String,
    root: Ast,
}

/// An intermediate value during evaluation.
#[derive(Clone, Debug)]
enum Val<'a> {
    Null,
    Bool(bool),
    Str(Cow<'a, str>),
    Regex(Cow<'a, Pattern>),
}

impl Val<'_> {
    fn truthy(&self) -> bool {
        !matches!(self, Val::Null | Val::Bool(false))
    }

    fn present(&self) -> bool {
        match self {
            Val::Null | Val::Bool(false) => false,
            Val::Str(s) => !s.trim().is_empty(),
            Val::Bool(true) | Val::Regex(_) => true,
        }
    }

    fn text(&self) -> Cow<'_, str> {
        match self {
            Val::Null => Cow::Borrowed(""),
            Val::Bool(b) => Cow::Borrowed(if *b { "true" } else { "false" }),
            Val::Str(s) => Cow::Borrowed(s),
            Val::Regex(p) => Cow::Borrowed(p.source()),
        }
    }

    fn equals(&self, other: &Val<'_>) -> bool {
        match (self, other) {
            (Val::Null, Val::Null) => true,
            (Val::Bool(a), Val::Bool(b)) => a == b,
            (Val::Str(a), Val::Str(b)) => a == b,
            (Val::Regex(a), Val::Regex(b)) => a.source() == b.source(),
            _ => false,
        }
    }
}

impl Expression {
    /// Parses an expression.
    pub fn parse(source: &str) -> Result<Self, ExprError> {
        if source.len() > MAX_EXPRESSION_BYTES {
            return Err(ExprError::TooLong);
        }
        let tokens = lex(source)?;
        if tokens.is_empty() {
            return Err(ExprError::Syntax("the expression is empty".into()));
        }
        let mut p = ParserState {
            tokens,
            pos: 0,
            depth: 0,
        };
        let root = p.or()?;
        if let Some(t) = p.peek() {
            return Err(ExprError::Syntax(format!("unexpected {}", token_name(t))));
        }
        Ok(Expression {
            source: source.to_owned(),
            root,
        })
    }

    /// The expression as written.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Evaluates the expression to a boolean.
    pub fn evaluate(&self, vars: &dyn VariableLookup) -> bool {
        eval(&self.root, vars).present()
    }

    /// Names of every variable the expression reads.
    pub fn variables(&self) -> Vec<&str> {
        let mut out = Vec::new();
        collect_vars(&self.root, &mut out);
        out
    }

    /// Whether the expression compares `$variable` with the string `literal` (in either
    /// order, with `==` or `!=`). Used to decide whether a merge request pipeline is wanted
    /// (`$CI_PIPELINE_SOURCE == "merge_request_event"`).
    pub fn compares_variable_to(&self, variable: &str, literal: &str) -> bool {
        compares(&self.root, variable, literal)
    }
}

fn compares(a: &Ast, var: &str, lit: &str) -> bool {
    match a {
        Ast::Eq(l, r) | Ast::Ne(l, r) => match (&**l, &**r) {
            (Ast::Var(v), Ast::Str(s)) | (Ast::Str(s), Ast::Var(v)) => v == var && s == lit,
            _ => false,
        },
        Ast::And(l, r) | Ast::Or(l, r) => compares(l, var, lit) || compares(r, var, lit),
        Ast::Match(l, r) | Ast::NotMatch(l, r) => match (&**l, &**r) {
            (Ast::Var(v), Ast::Regex(p)) => v == var && p.is_match(lit),
            _ => false,
        },
        _ => false,
    }
}

fn collect_vars<'a>(a: &'a Ast, out: &mut Vec<&'a str>) {
    match a {
        Ast::Var(v) => {
            if !out.contains(&v.as_str()) {
                out.push(v);
            }
        }
        Ast::Eq(l, r)
        | Ast::Ne(l, r)
        | Ast::Match(l, r)
        | Ast::NotMatch(l, r)
        | Ast::And(l, r)
        | Ast::Or(l, r) => {
            collect_vars(l, out);
            collect_vars(r, out);
        }
        Ast::Str(_) | Ast::Null | Ast::Regex(_) => {}
    }
}

fn eval<'a>(a: &'a Ast, vars: &'a dyn VariableLookup) -> Val<'a> {
    match a {
        Ast::Var(name) => match vars.lookup(name) {
            Some(v) => Val::Str(v),
            None => Val::Null,
        },
        Ast::Str(s) => Val::Str(Cow::Borrowed(s)),
        Ast::Null => Val::Null,
        Ast::Regex(p) => Val::Regex(Cow::Borrowed(p)),
        Ast::Eq(l, r) => Val::Bool(eval(l, vars).equals(&eval(r, vars))),
        Ast::Ne(l, r) => Val::Bool(!eval(l, vars).equals(&eval(r, vars))),
        Ast::Match(l, r) => match matches(&eval(l, vars), &eval(r, vars)) {
            Some(m) => Val::Bool(m),
            None => Val::Bool(false),
        },
        Ast::NotMatch(l, r) => match matches(&eval(l, vars), &eval(r, vars)) {
            Some(m) => Val::Bool(!m),
            None => Val::Bool(true),
        },
        Ast::And(l, r) => {
            let lv = eval(l, vars);
            if lv.truthy() { eval(r, vars) } else { lv }
        }
        Ast::Or(l, r) => {
            let lv = eval(l, vars);
            if lv.truthy() { lv } else { eval(r, vars) }
        }
    }
}

/// `None` when the right side is not a regex (GitLab treats that as "no match").
fn matches(left: &Val<'_>, right: &Val<'_>) -> Option<bool> {
    let text = left.text();
    match right {
        Val::Regex(p) => Some(p.is_match(&text)),
        Val::Str(s) if Pattern::is_literal(s) => {
            Pattern::parse_literal(s).ok().map(|p| p.is_match(&text))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> HashMap<String, String> {
        [
            ("CI_COMMIT_BRANCH", "main"),
            ("CI_DEFAULT_BRANCH", "main"),
            ("CI_PIPELINE_SOURCE", "push"),
            ("EMPTY", ""),
            ("BLANK", "  "),
            ("RE", "/^ma/"),
            ("RE_I", "/^MA/i"),
            ("NOT_RE", "ma"),
            ("TAG", "v1.2.3"),
            ("MSG", "fix: thing\n[skip tests]"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
    }

    fn ev(src: &str) -> bool {
        Expression::parse(src)
            .unwrap_or_else(|e| panic!("{src}: {e}"))
            .evaluate(&vars())
    }

    #[test]
    fn truth_table() {
        let cases: &[(&str, bool)] = &[
            ("$CI_COMMIT_BRANCH", true),
            ("$UNDEFINED", false),
            ("$EMPTY", false),
            ("$BLANK", false),
            ("$CI_COMMIT_BRANCH == \"main\"", true),
            ("$CI_COMMIT_BRANCH == 'main'", true),
            ("\"main\" == $CI_COMMIT_BRANCH", true),
            ("$CI_COMMIT_BRANCH != \"main\"", false),
            ("$CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH", true),
            ("${CI_COMMIT_BRANCH} == $CI_DEFAULT_BRANCH", true),
            ("$UNDEFINED == null", true),
            ("$EMPTY == null", false),
            ("$EMPTY == \"\"", true),
            ("$UNDEFINED != null", false),
            ("null == null", true),
            ("$CI_COMMIT_BRANCH =~ /^ma/", true),
            ("$CI_COMMIT_BRANCH =~ /^MA/", false),
            ("$CI_COMMIT_BRANCH =~ /^MA/i", true),
            ("$CI_COMMIT_BRANCH !~ /^ma/", false),
            ("$CI_COMMIT_BRANCH =~ /ai/", true),
            ("$UNDEFINED =~ /^$/", true),
            ("$UNDEFINED !~ /x/", true),
            ("$CI_COMMIT_BRANCH =~ $RE", true),
            ("$CI_COMMIT_BRANCH =~ $RE_I", true),
            ("$CI_COMMIT_BRANCH =~ $NOT_RE", false),
            ("$CI_COMMIT_BRANCH !~ $NOT_RE", true),
            ("$CI_COMMIT_BRANCH =~ $UNDEFINED", false),
            ("$TAG =~ /^v\\d+\\.\\d+\\.\\d+$/", true),
            ("$MSG =~ /\\[skip tests\\]/", true),
            ("$MSG =~ /^\\[skip/", false),
            ("$MSG =~ /^\\[skip/m", true),
            ("$A_PATH =~ /a\\/b/", false),
            ("$CI_COMMIT_BRANCH && $CI_DEFAULT_BRANCH", true),
            ("$CI_COMMIT_BRANCH && $UNDEFINED", false),
            ("$UNDEFINED || $CI_COMMIT_BRANCH", true),
            ("$UNDEFINED || $EMPTY", false),
            // Ruby truthiness: "" is truthy inside && / ||.
            ("$EMPTY && \"x\"", true),
            ("$EMPTY || \"x\"", false),
            // && binds tighter than ||.
            ("$CI_COMMIT_BRANCH == \"x\" && $UNDEFINED || $TAG", true),
            ("$CI_COMMIT_BRANCH == \"x\" && ($UNDEFINED || $TAG)", false),
            (
                "($CI_PIPELINE_SOURCE == \"push\" || $CI_PIPELINE_SOURCE == \"web\") && $CI_COMMIT_BRANCH == \"main\"",
                true,
            ),
            ("\"x\"", true),
            ("\"\"", false),
            ("null", false),
            ("/x/", true),
        ];
        for (src, want) in cases {
            assert_eq!(ev(src), *want, "{src}");
        }
    }

    #[test]
    fn syntax_errors() {
        let bad = [
            "",
            "$",
            "$A ==",
            "== $A",
            "$A == $B == $C",
            "($A",
            "$A)",
            "\"abc",
            "/abc",
            "$A = \"x\"",
            "$A == nulls",
            "$A && && $B",
            "$A =~ /(a)\\1/",
            "$A =~ /(?=x)/",
            "$A =~ /x/z",
            "$A === \"x\"",
        ];
        for src in bad {
            assert!(Expression::parse(src).is_err(), "{src:?} should fail");
        }
    }

    #[test]
    fn unsupported_regex_features_are_explained() {
        let e = Expression::parse("$A =~ /(?=x)/").unwrap_err();
        assert!(e.to_string().contains("not supported"), "{e}");
    }

    #[test]
    fn limits() {
        let long = format!("$A == \"{}\"", "x".repeat(MAX_EXPRESSION_BYTES));
        assert_eq!(Expression::parse(&long).unwrap_err(), ExprError::TooLong);
        let many = vec!["$A"; 60].join(" && ");
        assert_eq!(
            Expression::parse(&many).unwrap_err(),
            ExprError::TooManyTokens
        );
        let deep = format!("{}$A{}", "(".repeat(40), ")".repeat(40));
        assert_eq!(Expression::parse(&deep).unwrap_err(), ExprError::TooDeep);
        let big = "$A =~ /(a{1000}){1000}/";
        assert!(Expression::parse(big).is_err());
    }

    #[test]
    fn helpers() {
        let e = Expression::parse("$CI_PIPELINE_SOURCE == \"merge_request_event\" && $X").unwrap();
        assert!(e.compares_variable_to("CI_PIPELINE_SOURCE", "merge_request_event"));
        assert!(!e.compares_variable_to("CI_PIPELINE_SOURCE", "push"));
        assert_eq!(e.variables(), vec!["CI_PIPELINE_SOURCE", "X"]);
        let r = Expression::parse("$CI_PIPELINE_SOURCE =~ /merge_request/").unwrap();
        assert!(r.compares_variable_to("CI_PIPELINE_SOURCE", "merge_request_event"));
    }

    #[test]
    fn pattern_literals() {
        assert!(Pattern::is_literal("/a/"));
        assert!(Pattern::is_literal("/a\\/b/i"));
        assert!(!Pattern::is_literal("/a"));
        assert!(!Pattern::is_literal("a/"));
        assert!(!Pattern::is_literal("/a/x"));
        let p = Pattern::parse_literal("/Coverage: (\\d+)%/").unwrap();
        assert!(p.is_match("Total Coverage: 87%"));
    }
}
