//! The ammonia allowlist applied to every rendered document.
//!
//! Everything comrak and the reference linker emit passes through here, so this policy is
//! the single security boundary for user-generated HTML (docs/SECURITY.md §4).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use ammonia::Builder;

/// Prefix for every `id` and in-document fragment link, so user content cannot clobber
/// element ids of the application (DOM clobbering).
pub const ID_PREFIX: &str = "user-content-";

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

const TAG_ATTRIBUTES: &[(&str, &[&str])] = &[
    (
        "a",
        &[
            "href",
            "title",
            "id",
            "class",
            "aria-hidden",
            "aria-label",
            "data-reference-type",
            "data-original",
            "data-footnote-ref",
            "data-footnote-backref",
            "data-footnote-backref-idx",
        ],
    ),
    ("img", &["src", "alt", "title", "width", "height", "align"]),
    ("code", &["class"]),
    ("details", &["open"]),
    (
        "div",
        &[
            "id",
            "align",
            "class",
            "data-lines-above",
            "data-lines-below",
        ],
    ),
    ("h1", &["id", "align"]),
    ("h2", &["id", "align"]),
    ("h3", &["id", "align"]),
    ("h4", &["id", "align"]),
    ("h5", &["id", "align"]),
    ("h6", &["id", "align"]),
    (
        "input",
        &["class", "checked", "disabled", "data-task-index"],
    ),
    ("li", &["id", "class"]),
    ("ol", &["start"]),
    ("p", &["id", "align"]),
    ("span", &["id"]),
    ("table", &["align"]),
    ("ul", &["class"]),
    ("section", &["class", "data-footnotes"]),
    ("sup", &["class"]),
    ("th", &["align", "colspan", "rowspan"]),
    ("td", &["align", "colspan", "rowspan"]),
    ("abbr", &["title"]),
];

/// Classes the frontend styles, per element. `code` additionally accepts `language-*`.
fn class_allowed(element: &str, class: &str) -> bool {
    match element {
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
            (1..=40).contains(&lang.len())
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

fn digits(value: &str, max_len: usize) -> bool {
    (1..=max_len).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}

/// Only same-origin, root-relative image sources (uploads) may load. Protocol-relative
/// (`//host`) and backslash tricks (`/\host`) are rejected.
fn safe_image_src(src: &str) -> bool {
    let bytes = src.as_bytes();
    bytes.first() == Some(&b'/')
        && !matches!(bytes.get(1), Some(b'/' | b'\\'))
        && !src.contains(['\\', '\0'])
        && !src.bytes().any(|b| b.is_ascii_control() || b == b' ')
}

fn filter<'v>(element: &str, attribute: &str, value: &'v str) -> Option<Cow<'v, str>> {
    match attribute {
        "class" => {
            let kept: Vec<&str> = value
                .split_ascii_whitespace()
                .filter(|c| class_allowed(element, c))
                .collect();
            if kept.is_empty() {
                None
            } else {
                Some(Cow::Owned(kept.join(" ")))
            }
        }
        "href" => match value.strip_prefix('#') {
            Some(fragment) if !fragment.starts_with(ID_PREFIX) => {
                Some(Cow::Owned(format!("#{ID_PREFIX}{fragment}")))
            }
            _ => Some(Cow::Borrowed(value)),
        },
        "src" => safe_image_src(value).then_some(Cow::Borrowed(value)),
        "data-lines-above"
        | "data-lines-below"
        | "data-task-index"
        | "start"
        | "data-footnote-backref-idx" => {
            // Footnote backref indexes look like `1` or `1-2`.
            let ok = if attribute == "data-footnote-backref-idx" {
                value.split('-').all(|p| digits(p, 9))
            } else {
                digits(value, 9)
            };
            ok.then_some(Cow::Borrowed(value))
        }
        "data-reference-type" => matches!(value, "issue" | "merge_request" | "commit" | "user")
            .then_some(Cow::Borrowed(value)),
        "align" => matches!(value, "left" | "center" | "right").then_some(Cow::Borrowed(value)),
        "colspan" | "rowspan" => digits(value, 3).then_some(Cow::Borrowed(value)),
        // Pixels or a percentage; the style sheet keeps images inside the page.
        "width" | "height" => {
            digits(value.strip_suffix('%').unwrap_or(value), 4).then_some(Cow::Borrowed(value))
        }
        "open" => Some(Cow::Borrowed("")),
        "aria-hidden" => (value == "true").then_some(Cow::Borrowed(value)),
        _ => Some(Cow::Borrowed(value)),
    }
}

static POLICY: LazyLock<Builder<'static>> = LazyLock::new(|| {
    let mut builder = Builder::empty();
    let tag_attributes: HashMap<&str, HashSet<&str>> = TAG_ATTRIBUTES
        .iter()
        .map(|(tag, attrs)| (*tag, attrs.iter().copied().collect()))
        .collect();
    builder
        .tags(TAGS.iter().copied().collect())
        .clean_content_tags(
            [
                "script",
                "style",
                "template",
                "textarea",
                "title",
                "noscript",
                "xmp",
                "iframe",
                "noembed",
                "noframes",
                "plaintext",
                "math",
                "svg",
                "object",
            ]
            .into_iter()
            .collect(),
        )
        .tag_attributes(tag_attributes)
        // Every input is forced to be a checkbox (task lists); a single forced attribute
        // keeps the output deterministic.
        .set_tag_attribute_values(
            [("input", [("type", "checkbox")].into_iter().collect())]
                .into_iter()
                .collect(),
        )
        .url_schemes(["http", "https", "mailto"].into_iter().collect())
        .url_relative(ammonia::UrlRelative::PassThrough)
        .link_rel(Some("nofollow noopener noreferrer"))
        .id_prefix(Some(ID_PREFIX))
        .strip_comments(true)
        .attribute_filter(filter);
    builder
});

/// Sanitise an HTML fragment with BGit's Markdown allowlist.
///
/// The result is safe to inject into a page. Rendering already calls this; it is public so
/// other producers of user-visible HTML can reuse the exact policy.
pub fn sanitize_html(html: &str) -> String {
    POLICY.clean(html).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_sources() {
        assert!(safe_image_src("/g/p/-/uploads/abc/x.png"));
        for bad in [
            "//evil/x.png",
            "/\\evil/x.png",
            "https://x/y.png",
            "x.png",
            "/a b",
            "data:x",
        ] {
            assert!(!safe_image_src(bad), "{bad}");
        }
    }

    #[test]
    fn classes_are_filtered() {
        let html = sanitize_html(r#"<code class="language-rust evil">x</code><a class="x">y</a>"#);
        assert_eq!(
            html,
            r#"<code class="language-rust">x</code><a rel="nofollow noopener noreferrer">y</a>"#
        );
    }

    #[test]
    fn ids_and_fragments_are_prefixed() {
        let html = sanitize_html(r##"<li id="fn-1"><a href="#fn-1" id="x">a</a></li>"##);
        assert!(html.contains(r#"id="user-content-fn-1""#), "{html}");
        assert!(html.contains(r##"href="#user-content-fn-1""##), "{html}");
        assert!(html.contains(r#"id="user-content-x""#), "{html}");
    }

    #[test]
    fn only_checkbox_inputs() {
        let html = sanitize_html(r#"<input type="text" value="x" checked=""><input>"#);
        assert_eq!(
            html,
            r#"<input checked="" type="checkbox"><input type="checkbox">"#
        );
    }
}
