#![forbid(unsafe_code)]
//! The sanitiser invariant checked by the fuzz targets: an independent reading of the HTML
//! BGit emits for user Markdown (docs/SECURITY.md §4). It does not reuse the policy in
//! `bigit_markdown::sanitize`, so a mistake there is caught here.
//!
//! The output is html5ever's serialisation, so its shape is fixed: `<` only ever starts a
//! tag in text (text escapes `<` and `>`), attribute values are double-quoted with `"`
//! escaped as `&quot;`, and comments are stripped.

use bigit_markdown::ID_PREFIX;

/// Elements the policy allows.
const TAGS: &[&str] = &[
    "a",
    "abbr",
    "b",
    "blockquote",
    "br",
    "caption",
    "code",
    "dd",
    "del",
    "details",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "img",
    "input",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "samp",
    "section",
    "small",
    "span",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "u",
    "ul",
    "var",
];

/// Attributes allowed per element (`rel` on links and `type` on inputs are set by the
/// sanitiser itself).
fn attribute_allowed(tag: &str, name: &str) -> bool {
    let allowed: &[&str] = match tag {
        "a" => &[
            "href",
            "title",
            "id",
            "class",
            "rel",
            "aria-hidden",
            "aria-label",
            "data-reference-type",
            "data-original",
            "data-footnote-ref",
            "data-footnote-backref",
            "data-footnote-backref-idx",
        ],
        "img" => &["src", "alt", "title", "width", "height", "align"],
        "details" => &["open"],
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" => &["id", "align"],
        "span" => &["id"],
        "table" => &["align"],
        "code" => &["class"],
        "div" => &[
            "id",
            "align",
            "class",
            "data-lines-above",
            "data-lines-below",
        ],
        "input" => &["class", "checked", "disabled", "data-task-index", "type"],
        "li" => &["id", "class"],
        "ol" => &["start"],
        "ul" => &["class"],
        "section" => &["class", "data-footnotes"],
        "sup" => &["class"],
        "th" | "td" => &["align", "colspan", "rowspan"],
        "abbr" => &["title"],
        _ => &[],
    };
    allowed.contains(&name)
}

fn class_allowed(tag: &str, class: &str) -> bool {
    match tag {
        "a" => matches!(
            class,
            "anchor"
                | "footnote-backref"
                | "gfm"
                | "gfm-issue"
                | "gfm-merge_request"
                | "gfm-commit"
                | "gfm-project_member"
        ),
        "code" => class.strip_prefix("language-").is_some_and(|lang| {
            !lang.is_empty()
                && lang.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'#' | b'.')
                })
        }),
        "div" => class == "md-suggestion",
        "input" => class == "task-list-item-checkbox",
        "li" => class == "task-list-item",
        "ul" => class == "contains-task-list",
        "section" => class == "footnotes",
        "sup" => class == "footnote-ref",
        _ => false,
    }
}

/// Undo html5ever's attribute escaping and any character references, the way a browser
/// reads the attribute.
fn decode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.find(';').filter(|&e| e <= 12);
        let decoded = end.and_then(|e| {
            let entity = &rest[1..e];
            match entity {
                "amp" => Some('&'),
                "quot" => Some('"'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "nbsp" => Some('\u{a0}'),
                "apos" => Some('\''),
                _ => {
                    let number = entity.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)
                }
            }
        });
        match (decoded, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The URL scheme a browser would see, lowercased, or `None` for a relative URL.
fn scheme(url: &str) -> Option<String> {
    // URL parsing strips leading and trailing C0 controls and spaces and removes every
    // tab and newline (WHATWG URL standard).
    let url: String = url
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let colon = url.find(':')?;
    let candidate = &url[..colon];
    let mut chars = candidate.chars();
    let first = chars.next()?;
    (first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
    .then(|| candidate.to_ascii_lowercase())
}

fn check_attribute(tag: &str, name: &str, raw: &str, html: &str) {
    assert!(
        attribute_allowed(tag, name),
        "attribute {name:?} on <{tag}> is not allowed: {html:?}"
    );
    let value = decode(raw);
    match name {
        "href" => {
            if let Some(s) = scheme(&value) {
                assert!(
                    matches!(s.as_str(), "http" | "https" | "mailto"),
                    "href scheme {s:?} is not allowed: {html:?}"
                );
            }
            if let Some(fragment) = value.strip_prefix('#') {
                assert!(
                    fragment.starts_with(ID_PREFIX),
                    "fragment link without the id prefix: {html:?}"
                );
            }
        }
        "src" => {
            let b = value.as_bytes();
            assert!(
                b.first() == Some(&b'/')
                    && !matches!(b.get(1), Some(b'/' | b'\\'))
                    && !value.contains('\\')
                    && !value.bytes().any(|c| c.is_ascii_control() || c == b' ')
                    && scheme(&value).is_none(),
                "image source {value:?} is not a same-origin path: {html:?}"
            );
        }
        "id" => assert!(
            value.starts_with(ID_PREFIX),
            "id {value:?} without the prefix: {html:?}"
        ),
        "class" => {
            let classes: Vec<&str> = value.split_ascii_whitespace().collect();
            assert!(!classes.is_empty(), "empty class: {html:?}");
            for class in classes {
                assert!(
                    class_allowed(tag, class),
                    "class {class:?} on <{tag}> is not allowed: {html:?}"
                );
            }
        }
        "rel" => assert_eq!(value, "nofollow noopener noreferrer", "{html:?}"),
        "type" => assert_eq!(value, "checkbox", "{html:?}"),
        "align" => assert!(matches!(value.as_str(), "left" | "center" | "right")),
        "aria-hidden" => assert_eq!(value, "true", "{html:?}"),
        "data-reference-type" => assert!(
            matches!(
                value.as_str(),
                "issue" | "merge_request" | "commit" | "user"
            ),
            "{html:?}"
        ),
        "open" => assert_eq!(value, "", "{html:?}"),
        "width" | "height" => {
            let number = value.strip_suffix('%').unwrap_or(&value);
            assert!(
                (1..=4).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit()),
                "{name}={value:?}: {html:?}"
            );
        }
        "start" | "colspan" | "rowspan" | "data-task-index" | "data-lines-above" | "data-lines-below" => assert!(
            !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()),
            "{name}={value:?}: {html:?}"
        ),
        _ => {}
    }
}

/// Panics unless `html` only contains allowed elements and attributes, safe URLs and
/// prefixed ids.
pub fn assert_safe(html: &str) {
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'>' => panic!("unescaped `>` in text at {i}: {html:?}"),
            b'<' => i = tag(html, i + 1),
            _ => i += 1,
        }
    }
}

/// Reads one tag starting after `<`; returns the index after its `>`.
fn tag(html: &str, mut i: usize) -> usize {
    let bytes = html.as_bytes();
    let closing = bytes.get(i) == Some(&b'/');
    if closing {
        i += 1;
    }
    let start = i;
    while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
        i += 1;
    }
    let name = &html[start..i];
    assert!(
        TAGS.contains(&name),
        "element {name:?} (byte {start}) is not allowed: {html:?}"
    );
    // Links always get `rel`, inputs always `type="checkbox"`.
    let required = match (closing, name) {
        (false, "a") => Some("rel"),
        (false, "input") => Some("type"),
        _ => None,
    };
    let mut seen_required = false;
    loop {
        match bytes.get(i) {
            Some(b'>') => {
                assert!(
                    required.is_none() || seen_required,
                    "<{name}> without {required:?}: {html:?}"
                );
                return i + 1;
            }
            Some(b' ') if !closing => i += 1,
            Some(b) if !closing && (b.is_ascii_alphanumeric() || *b == b'-') => {
                let attr = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
                    i += 1;
                }
                let attribute = &html[attr..i];
                assert!(
                    bytes.get(i) == Some(&b'=') && bytes.get(i + 1) == Some(&b'"'),
                    "attribute {attribute:?} without a quoted value: {html:?}"
                );
                let value_start = i + 2;
                let len = html[value_start..]
                    .find('"')
                    .unwrap_or_else(|| panic!("unterminated attribute value: {html:?}"));
                check_attribute(name, attribute, &html[value_start..value_start + len], html);
                seen_required |= required == Some(attribute);
                i = value_start + len + 1;
            }
            other => panic!("malformed tag <{name}> at byte {i} ({other:?}): {html:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The checker accepts what the pipeline really emits for every feature (no false
    /// positives that would hide real findings).
    #[test]
    fn real_output_passes() {
        use bigit_markdown::{Reference, RenderOptions, ResolvedLink, render_markdown};
        use std::collections::HashMap;
        let doc = "# Title & <x>\n\n- [ ] one\n- [x] two\n\n| a | b |\n|:-|-:|\n| 1 | 2 |\n\n\
                   Text[^1] with #1, !2 and @alice, `code`, ~~gone~~, <https://x.test/a?b=1&c=2>.\n\n\
                   [^1]: Note.\n\n```rust\nfn x() {}\n```\n\n```suggestion:-1+1\nnew\n```\n\n\
                   ![img](/uploads/0123456789abcdef0123456789abcdef/a.png) [up](/uploads/0123456789abcdef0123456789abcdef/a.zip)\n\n\
                   > quote\n\n1. a\n2. b\n\n<details open><summary>s</summary>d</details> [[Page|other]]\n\n\
                   <p align=\"center\" id=\"top\"><img src=\"https://x.test/a.svg\" width=\"50%\" alt=\"a\"></p>\n\n\
                   <table><tr><td colspan=2>x</td></tr></table>";
        let mut resolver = HashMap::new();
        resolver.insert(
            Reference::Issue {
                project: None,
                iid: 1,
            },
            ResolvedLink {
                href: "/g/p/-/issues/1".into(),
                title: Some("A \"title\" <b>".into()),
            },
        );
        for wiki in [false, true] {
            let options = RenderOptions {
                upload_base: Some("/g/p/-/uploads"),
                heading_anchors: true,
                wiki: wiki.then_some(bigit_markdown::WikiLinks {
                    pages: "/g/p/-/wikis",
                    directory: "a",
                }),
                repository: (!wiki).then_some(bigit_markdown::RepositoryLinks {
                    pages: "/g/p/-",
                    files: "/api/v1/projects/7/repository/files",
                    reference: "main",
                    directory: "docs",
                    is_directory: &|_| false,
                }),
                image_proxy: Some("/api/v1/markdown/image?url="),
            };
            let html = render_markdown(doc, &options, &resolver).unwrap().html;
            assert!(
                html.contains("<table>") && html.contains("checkbox"),
                "{html}"
            );
            assert_safe(&html);
        }
    }

    #[test]
    fn checker_accepts_safe_and_rejects_unsafe_html() {
        assert_safe(
            r#"<p>a &lt;b&gt; <a href="https://x" rel="nofollow noopener noreferrer">x</a></p>"#,
        );
        for bad in [
            "<script>x</script>",
            r#"<a href="javascript:alert(1)" rel="nofollow noopener noreferrer">x</a>"#,
            r#"<a href="java&#x09;script:x" rel="nofollow noopener noreferrer">x</a>"#,
            r#"<img src="//evil/x">"#,
            r#"<p onclick="x">y</p>"#,
            r#"<a href="x">no rel</a>"#,
            r#"<li id="x">y</li>"#,
            "a > b",
        ] {
            assert!(
                std::panic::catch_unwind(|| assert_safe(bad)).is_err(),
                "{bad}"
            );
        }
    }
}
