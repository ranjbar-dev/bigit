#![forbid(unsafe_code)]
//! GitLab-flavoured Markdown for BGit.
//!
//! The pipeline is `comrak` (GFM: tables, strikethrough, task lists, autolinks, footnotes,
//! fenced code with a `language-*` class, heading anchors), a pass over the syntax tree that
//! links references, resolves addresses and rewrites raw HTML to balanced tags of a few known
//! elements, and finally the `ammonia` allowlist in [`sanitize_html`]. The output is safe to
//! inject as HTML.
//!
//! # How the server uses this crate
//!
//! Rendering is CPU work: call every function here inside `tokio::task::spawn_blocking`.
//! The crate never touches the database. Rendering a note is two-phase:
//!
//! 1. [`extract`] the document. It returns every reference candidate (`#1`, `!2`,
//!    `group/project#3`, `group/project@sha`, commit SHAs, `@user`), the mentioned
//!    usernames, the issues it says it closes and the task-list counts.
//! 2. Resolve the candidates with batched queries (`= ANY($1)`) **as the viewer**: keep
//!    only references that exist and that the viewer may read, and build a
//!    [`HashMap<Reference, ResolvedLink>`](ResolvedLink). Pass it to [`render_markdown`].
//!    Unresolved references stay plain text, so hidden resources are never disclosed.
//!
//! Notification and "closes on merge" side effects must also be permission-checked by the
//! server; the extracted lists are only candidates.

mod closing;
mod html;
mod refs;
mod render;
mod sanitize;
mod suggestion;
mod tasks;

use std::collections::{BTreeMap, HashMap};

pub use refs::Reference;
pub use render::{
    Extracted, RenderOptions, Rendered, RepositoryLinks, WikiLinks, extract, plain_fallback,
    render_markdown,
};
pub use sanitize::{ID_PREFIX, sanitize_html};
pub use suggestion::{Suggestion, parse_suggestions};
pub use tasks::{TaskError, TaskSummary, toggle_task};

/// Largest accepted Markdown input in bytes (GitLab's description limit is 1 MiB too).
/// The server should reject longer descriptions and notes on write.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;
/// Deepest accepted syntax-tree nesting (block quotes, lists, emphasis, ...).
pub const MAX_NESTING_DEPTH: usize = 64;
/// Most footnote definitions accepted in one document.
pub const MAX_FOOTNOTES: usize = 256;
/// Most distinct references [`extract`] reports; later candidates are ignored and stay text.
pub const MAX_REFERENCES: usize = 1000;
/// Most reference occurrences [`render_markdown`] turns into links in one document; later
/// occurrences stay text. Bounds output growth from resolver-supplied titles.
pub const MAX_REFERENCE_LINKS: usize = 2000;

/// Why a document could not be processed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MarkdownError {
    /// The input exceeds [`MAX_INPUT_BYTES`].
    #[error("markdown input is {size} bytes; the limit is {limit}")]
    TooLarge {
        /// Input size in bytes.
        size: usize,
        /// The limit in bytes.
        limit: usize,
    },
    /// The syntax tree nests deeper than [`MAX_NESTING_DEPTH`].
    #[error("markdown nests deeper than {limit} levels")]
    TooDeep {
        /// The nesting limit.
        limit: usize,
    },
    /// More than [`MAX_FOOTNOTES`] footnote definitions.
    #[error("markdown has more than {limit} footnotes")]
    TooManyFootnotes {
        /// The footnote limit.
        limit: usize,
    },
    /// [`RenderOptions::upload_base`] is not a safe root-relative path.
    #[error("upload base must be a root-relative path of [A-Za-z0-9/_.-] without `..`")]
    InvalidUploadBase,
}

/// Where a resolved reference links to. Produced by the server for references the viewer
/// is allowed to see.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedLink {
    /// Link target, normally root-relative (`/group/project/-/issues/1`). Absolute
    /// `http(s)` URLs are also allowed; anything else is removed by the sanitiser.
    pub href: String,
    /// Optional tooltip, such as the issue title or the user's display name.
    pub title: Option<String>,
}

/// Looks up references found while rendering.
///
/// Return `None` for anything that does not exist **or** that the viewer may not see.
pub trait ReferenceResolver {
    /// Resolve one reference.
    fn resolve(&self, reference: &Reference) -> Option<ResolvedLink>;
}

impl<S: std::hash::BuildHasher> ReferenceResolver for HashMap<Reference, ResolvedLink, S> {
    fn resolve(&self, reference: &Reference) -> Option<ResolvedLink> {
        self.get(reference).cloned()
    }
}

impl ReferenceResolver for BTreeMap<Reference, ResolvedLink> {
    fn resolve(&self, reference: &Reference) -> Option<ResolvedLink> {
        self.get(reference).cloned()
    }
}

/// A resolver that resolves nothing: every reference stays plain text.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoReferences;

impl ReferenceResolver for NoReferences {
    fn resolve(&self, _: &Reference) -> Option<ResolvedLink> {
        None
    }
}

/// Render Markdown files (a README, other `.md` files, a package's description) without
/// reference linking.
///
/// Documents over the limits are shown as escaped preformatted text instead. Call inside
/// `spawn_blocking`.
pub fn render(markdown: &str, options: &RenderOptions<'_>) -> String {
    match render_markdown(markdown, options, &NoReferences) {
        Ok(rendered) => rendered.html,
        Err(_) => plain_fallback(markdown),
    }
}

/// Escape text for use in HTML element content and double-quoted attribute values.
pub(crate) fn escape_html(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_content_cannot_execute_or_track() {
        let html = render(
            "# Readme\n\n[link](https://example.org)\n\n![image](https://example.org/track)\n\n<script>alert(1)</script>\n\n[unsafe](javascript:alert(1))",
            &RenderOptions::default(),
        );
        assert!(html.contains("</a>Readme</h1>"), "{html}");
        assert!(html.contains("nofollow noopener noreferrer"));
        for tag in ["<script", "<img", "href=\"javascript:"] {
            assert!(!html.contains(tag), "{html}");
        }
    }

    #[test]
    fn repository_render_output_is_stable() {
        let options = RenderOptions {
            heading_anchors: false,
            ..RenderOptions::default()
        };
        assert_eq!(render("# App", &options), "<h1>App</h1>\n");
    }

    #[test]
    fn oversized_input_falls_back_to_text() {
        let big = "<b>".repeat(MAX_INPUT_BYTES / 3 + 1);
        let html = render(&big, &RenderOptions::default());
        assert!(html.starts_with("<pre>&lt;b&gt;"));
        assert!(!html.contains("<b>"));
    }
}
