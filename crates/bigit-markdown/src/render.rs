//! Parsing, limits, the syntax-tree pass and HTML output.

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use comrak::arena_tree::NodeEdge;
use comrak::nodes::{AstNode, NodeLink, NodeValue};
use comrak::{Arena, Options, create_formatter, parse_document};

use crate::html;
use crate::refs::{self, Reference};
use crate::sanitize::{ID_PREFIX, sanitize_html};
use crate::suggestion;
use crate::tasks::TaskSummary;
use crate::{
    MAX_FOOTNOTES, MAX_INPUT_BYTES, MAX_NESTING_DEPTH, MAX_REFERENCE_LINKS, MAX_REFERENCES,
    MarkdownError, ReferenceResolver, escape_html,
};

/// Options for [`render_markdown`].
#[derive(Debug, Clone)]
pub struct RenderOptions<'a> {
    /// Root-relative URL prefix that Markdown upload links (`/uploads/<32 hex>/<name>`)
    /// are rewritten to, for example `/group/project/-/uploads`. With `None`, upload links
    /// are left as written and upload images are not shown inline.
    pub upload_base: Option<&'a str>,
    /// Emit GitHub/GitLab-style heading anchors (`id="user-content-<slug>"`).
    pub heading_anchors: bool,
    /// Render a wiki page: `[[Title|page]]` links and relative links resolve to wiki
    /// pages, relative images under `uploads/` load from the wiki's attachments.
    pub wiki: Option<WikiLinks<'a>>,
    /// Render a file of a repository: relative links and images point at its other files.
    pub repository: Option<RepositoryLinks<'a>>,
    /// Root-relative URL that serves a remote image, ending where the percent-encoded
    /// address goes (`/api/v1/markdown/image?url=`). With `None` remote images become
    /// links, so viewing a page never contacts a third party either way.
    pub image_proxy: Option<&'a str>,
}

impl Default for RenderOptions<'_> {
    fn default() -> Self {
        Self {
            upload_base: None,
            heading_anchors: true,
            wiki: None,
            repository: None,
            image_proxy: None,
        }
    }
}

/// Where the relative links and images of a repository file point.
#[derive(Clone, Copy)]
pub struct RepositoryLinks<'a> {
    /// Root-relative URL below which the project's pages are, `/group/project/-`.
    pub pages: &'a str,
    /// Root-relative URL of the project's files, `/api/v1/projects/7/repository/files`.
    pub files: &'a str,
    /// The branch, tag or commit being shown.
    pub reference: &'a str,
    /// Directory of the file being rendered (`""` at the root).
    pub directory: &'a str,
    /// Whether a path of the revision is a directory, which has a page of its own.
    pub is_directory: &'a dyn Fn(&str) -> bool,
}

impl std::fmt::Debug for RepositoryLinks<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RepositoryLinks")
            .field("pages", &self.pages)
            .field("reference", &self.reference)
            .field("directory", &self.directory)
            .finish_non_exhaustive()
    }
}

fn percent_encode(out: &mut String, text: &str) {
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
}

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = (bytes[i] == b'%')
            .then(|| text.get(i + 1..i + 3))
            .flatten()
            .filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(hex.unwrap_or(bytes[i]));
        i += if hex.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out)
        .ok()
        .filter(|s| !s.chars().any(char::is_control))
}

/// Most links of one document whose target is looked up in the repository.
const MAX_LOOKUPS: usize = 200;

impl RepositoryLinks<'_> {
    /// The path a relative address names (from the root for `/x`, `..` never above it)
    /// and its fragment; `None` for addresses that are not a file of this repository.
    fn path(&self, target: &str) -> Option<(String, String)> {
        let directory = if target.starts_with('/') {
            // A page of BGit, not a file.
            if target.contains("/-/") || target.starts_with("/uploads/") {
                return None;
            }
            ""
        } else {
            self.directory
        };
        // The directory is a plain path, the target may be percent-encoded.
        let (_, fragment) = wiki_parts("", target).or_else(|| {
            // `.`, `./` and `/` name the root or the directory itself.
            let plain = target.split(['?', '#']).next()?;
            (!plain.is_empty() && plain.split('/').all(|p| matches!(p, "" | "." | "..")))
                .then(|| (Vec::new(), String::new()))
        })?;
        let written = target.split(['?', '#']).next()?;
        let mut parts: Vec<String> = directory
            .split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        for part in written.split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                p => {
                    let name = percent_decode(p)?;
                    if name.contains(['/', '\\']) || matches!(name.as_str(), "" | "." | "..") {
                        return None;
                    }
                    parts.push(name);
                }
            }
        }
        (parts.len() <= 64).then(|| (parts.join("/"), fragment))
    }

    fn link(&self, target: &str, lookups: &Cell<usize>) -> Option<String> {
        let (path, fragment) = self.path(target)?;
        let folder = path.is_empty()
            || target.split(['?', '#']).next()?.ends_with('/')
            || (lookups.get() < MAX_LOOKUPS && {
                lookups.set(lookups.get() + 1);
                (self.is_directory)(&path)
            });
        let mut url = format!(
            "{}/{}/",
            self.pages.trim_end_matches('/'),
            if folder { "tree" } else { "blob" }
        );
        percent_encode(&mut url, self.reference);
        for part in path.split('/').filter(|p| !p.is_empty()) {
            url.push('/');
            percent_encode(&mut url, part);
        }
        if !fragment.is_empty() {
            url.push('#');
            url.push_str(&fragment);
        }
        Some(url)
    }

    fn image(&self, target: &str) -> Option<String> {
        let (path, _) = self.path(target)?;
        if path.is_empty() {
            return None;
        }
        let mut url = format!("{}/", self.files.trim_end_matches('/'));
        percent_encode(&mut url, &path);
        url.push_str("/raw?ref=");
        percent_encode(&mut url, self.reference);
        Some(url)
    }
}

/// The addresses of one document, for its Markdown and its raw HTML alike.
struct Targets<'o> {
    options: &'o RenderOptions<'o>,
    upload_base: Option<&'o str>,
    lookups: Cell<usize>,
}

impl Targets<'_> {
    /// A Markdown upload link as `(url, may show inline)`.
    fn upload(&self, url: &str) -> Option<(String, bool)> {
        let (secret, name) = upload_link(url)?;
        let base = self.upload_base?;
        Some((format!("{base}/{secret}/{name}"), inline_image_name(name)))
    }

    /// The target of a link, unless it stays as written.
    fn link_target(&self, url: &str) -> Option<String> {
        if let Some((url, _)) = self.upload(url) {
            return Some(url);
        }
        self.options.repository.as_ref()?.link(url, &self.lookups)
    }

    fn image_source(&self, url: &str) -> Option<String> {
        if let Some((url, inline)) = self.upload(url) {
            return inline.then_some(url);
        }
        let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
        if lower.starts_with("https://") || lower.starts_with("http://") {
            let mut proxied = self.options.image_proxy?.to_owned();
            percent_encode(&mut proxied, url);
            return Some(proxied);
        }
        self.options.repository.as_ref()?.image(url)
    }
}

impl html::Addresses for Targets<'_> {
    fn link(&self, url: &str) -> String {
        let page = self.options.wiki.as_ref().and_then(|wiki| {
            attachment(wiki.directory, url)
                .or_else(|| wiki_page_url(wiki.pages.trim_end_matches('/'), wiki.directory, url))
        });
        let url = page.as_deref().unwrap_or(url);
        self.link_target(url).unwrap_or_else(|| url.to_owned())
    }

    fn image(&self, url: &str) -> Option<String> {
        let attached = self
            .options
            .wiki
            .as_ref()
            .and_then(|wiki| attachment(wiki.directory, url));
        self.image_source(attached.as_deref().unwrap_or(url))
    }
}

/// Where the links of a wiki page point. Wiki attachments
/// (`uploads/<32 hex>/<name>` in the wiki repository) load through
/// [`RenderOptions::upload_base`], which the caller points at the wiki's files.
#[derive(Debug, Clone, Copy)]
pub struct WikiLinks<'a> {
    /// Root-relative URL of the wiki's pages, for example `/group/project/-/wikis`.
    pub pages: &'a str,
    /// Directory of the page being rendered (`""` at the wiki root, `a/b` for `a/b/page`).
    pub directory: &'a str,
}

/// Split a link into its wiki path segments (resolved against `directory`; `/x` is
/// relative to the wiki root; `.` and `..` applied, never above the root) and its
/// fragment. `None` for URLs with a scheme or host, and fragment- or query-only links,
/// which stay as written.
fn wiki_parts(directory: &str, target: &str) -> Option<(Vec<String>, String)> {
    let target = target.trim();
    if target.is_empty()
        || target.starts_with(['#', '?'])
        || target.starts_with("//")
        || target.contains('\\')
        || target
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|first| first.contains(':'))
    {
        return None;
    }
    let (path, fragment) = target.split_once('#').unwrap_or((target, ""));
    let path = path.split('?').next().unwrap_or_default();
    let mut parts: Vec<String> = Vec::new();
    if !path.starts_with('/') {
        parts.extend(
            directory
                .split('/')
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
        );
    }
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p.to_owned()),
        }
    }
    if parts.is_empty() || parts.len() > 64 {
        return None;
    }
    let fragment: String = fragment
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        .map(char::from)
        .collect();
    Some((parts, fragment))
}

/// The page URL of a wiki link: spaces become hyphens, a trailing `.md` is dropped and
/// every segment is percent-encoded.
pub(crate) fn wiki_page_url(pages: &str, directory: &str, target: &str) -> Option<String> {
    let (mut parts, fragment) = wiki_parts(directory, target)?;
    for part in &mut parts {
        *part = part.replace(' ', "-");
    }
    if let Some(last) = parts.last_mut()
        && let Some(stem) = last.strip_suffix(".md")
        && !stem.is_empty()
    {
        *last = stem.to_owned();
    }
    let mut url = String::with_capacity(pages.len() + target.len() + 8);
    url.push_str(pages);
    for part in &parts {
        url.push('/');
        for b in part.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                url.push(b as char);
            } else {
                let _ = write!(url, "%{b:02X}");
            }
        }
    }
    if !fragment.is_empty() {
        url.push('#');
        url.push_str(&fragment);
    }
    Some(url)
}

/// Result of [`render_markdown`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    /// Sanitised HTML, safe to inject (the API's `*_html` fields).
    pub html: String,
    /// Task-list counts of the document.
    pub tasks: TaskSummary,
}

/// Result of [`extract`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extracted {
    /// Distinct reference candidates (including mentions) in order of first appearance,
    /// at most [`MAX_REFERENCES`](crate::MAX_REFERENCES). References in code, in links and
    /// in link text are not included.
    pub references: Vec<Reference>,
    /// Distinct lowercase usernames mentioned with `@username`, in order of appearance.
    pub mentions: Vec<String>,
    /// Distinct issues named after a closing keyword ("Closes #1"); always
    /// [`Reference::Issue`].
    pub closes: Vec<Reference>,
    /// Task-list counts.
    pub tasks: TaskSummary,
}

pub(crate) fn comrak_options(heading_anchors: bool) -> Options<'static> {
    comrak_options_for(heading_anchors, false)
}

fn comrak_options_for(heading_anchors: bool, wiki: bool) -> Options<'static> {
    let mut options = Options::default();
    // GitLab wiki syntax: `[[Title|page]]`.
    options.extension.wikilinks_title_before_pipe = wiki;
    options.extension.strikethrough = true;
    options.extension.table = true;
    options.extension.autolink = true;
    options.extension.tasklist = true;
    options.extension.footnotes = true;
    if heading_anchors {
        options.extension.header_id_prefix = Some(ID_PREFIX.to_owned());
        options.extension.header_id_prefix_in_href = true;
    }
    options.parse.relaxed_tasklist_matching = false;
    // Raw HTML is never passed through: `html::rewrite` replaces the nodes, and whatever
    // it does not replace is escaped.
    options.render.r#unsafe = false;
    options.render.escape = true;
    options.render.tasklist_classes = true;
    options
}

/// Parse and enforce the size, nesting and footnote limits.
pub(crate) fn parse<'a>(
    arena: &'a Arena<'a>,
    input: &str,
    options: &Options,
) -> Result<&'a AstNode<'a>, MarkdownError> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(MarkdownError::TooLarge {
            size: input.len(),
            limit: MAX_INPUT_BYTES,
        });
    }
    let root = parse_document(arena, input, options);
    let mut depth = 0usize;
    let mut footnotes = 0usize;
    for edge in root.traverse() {
        match edge {
            NodeEdge::Start(node) => {
                depth += 1;
                if depth > MAX_NESTING_DEPTH {
                    return Err(MarkdownError::TooDeep {
                        limit: MAX_NESTING_DEPTH,
                    });
                }
                if matches!(node.data().value, NodeValue::FootnoteDefinition(_)) {
                    footnotes += 1;
                    if footnotes > MAX_FOOTNOTES {
                        return Err(MarkdownError::TooManyFootnotes {
                            limit: MAX_FOOTNOTES,
                        });
                    }
                }
            }
            NodeEdge::End(_) => depth -= 1,
        }
    }
    Ok(root)
}

/// Nodes of interest collected in one traversal.
#[derive(Default)]
struct Walk<'a> {
    /// Text nodes outside links and images (reference candidates).
    texts: Vec<&'a AstNode<'a>>,
    /// Images, with whether they sit inside a link.
    images: Vec<(&'a AstNode<'a>, bool)>,
    links: Vec<&'a AstNode<'a>>,
    code_blocks: Vec<&'a AstNode<'a>>,
    /// Plain text of each paragraph, heading and table cell (code and links replaced by
    /// U+FFFC), for closing-pattern detection.
    blocks: Vec<String>,
    /// Task items as `(line, column, checked)`, in source order.
    tasks: Vec<(usize, usize, bool)>,
}

fn walk<'a>(root: &'a AstNode<'a>, want_blocks: bool) -> Walk<'a> {
    let mut walk = Walk::default();
    let mut link_depth = 0usize;
    let mut block: Option<String> = None;
    for edge in root.traverse() {
        match edge {
            NodeEdge::Start(node) => match &node.data().value {
                NodeValue::Link(_) | NodeValue::Image(_) | NodeValue::WikiLink(_) => {
                    match &node.data().value {
                        NodeValue::Link(_) => walk.links.push(node),
                        NodeValue::Image(_) => walk.images.push((node, link_depth > 0)),
                        _ => {}
                    }
                    if link_depth == 0
                        && let Some(b) = block.as_mut()
                    {
                        b.push('\u{FFFC}');
                    }
                    link_depth += 1;
                }
                NodeValue::Text(text) if link_depth == 0 => {
                    walk.texts.push(node);
                    if let Some(b) = block.as_mut() {
                        b.push_str(text);
                    }
                }
                NodeValue::Code(_) | NodeValue::HtmlInline(_) if link_depth == 0 => {
                    if let Some(b) = block.as_mut() {
                        b.push('\u{FFFC}');
                    }
                }
                NodeValue::SoftBreak if link_depth == 0 => {
                    if let Some(b) = block.as_mut() {
                        b.push(' ');
                    }
                }
                NodeValue::LineBreak if link_depth == 0 => {
                    if let Some(b) = block.as_mut() {
                        b.push('\n');
                    }
                }
                NodeValue::Paragraph | NodeValue::Heading(_) | NodeValue::TableCell
                    if want_blocks =>
                {
                    block = Some(String::new());
                }
                NodeValue::CodeBlock(_) => walk.code_blocks.push(node),
                NodeValue::TaskItem(item) => {
                    let start = item.symbol_sourcepos.start;
                    walk.tasks
                        .push((start.line, start.column, item.symbol.is_some()));
                }
                _ => {}
            },
            NodeEdge::End(node) => match node.data().value {
                NodeValue::Link(_) | NodeValue::Image(_) | NodeValue::WikiLink(_) => {
                    link_depth -= 1;
                }
                NodeValue::Paragraph | NodeValue::Heading(_) | NodeValue::TableCell => {
                    if let Some(b) = block.take() {
                        walk.blocks.push(b);
                    }
                }
                _ => {}
            },
        }
    }
    walk.tasks.sort_unstable();
    walk
}

fn summary(tasks: &[(usize, usize, bool)]) -> TaskSummary {
    TaskSummary {
        total: tasks.len(),
        completed: tasks.iter().filter(|t| t.2).count(),
    }
}

/// Find reference candidates, mentions, closing references and task counts.
///
/// Pure and database-free; call inside `spawn_blocking`.
pub fn extract(input: &str) -> Result<Extracted, MarkdownError> {
    let options = comrak_options(false);
    let arena = Arena::new();
    let root = parse(&arena, input, &options)?;
    let walk = walk(root, true);

    let mut out = Extracted {
        tasks: summary(&walk.tasks),
        ..Extracted::default()
    };
    let mut seen = HashSet::new();
    let mut seen_mentions = HashSet::new();
    for node in &walk.texts {
        let NodeValue::Text(text) = &node.data().value else {
            continue;
        };
        refs::scan(text, |found| {
            if seen.len() >= MAX_REFERENCES || !seen.insert(found.reference.clone()) {
                return;
            }
            if let Reference::Mention { username } = &found.reference
                && seen_mentions.insert(username.clone())
            {
                out.mentions.push(username.clone());
            }
            out.references.push(found.reference);
        });
    }
    let mut seen_closes = HashSet::new();
    for block in &walk.blocks {
        crate::closing::scan(block, |reference| {
            if seen_closes.len() < MAX_REFERENCES && seen_closes.insert(reference.clone()) {
                out.closes.push(reference);
            }
        });
    }
    Ok(out)
}

/// Escaped `<pre>` rendering for documents that exceed the limits.
pub fn plain_fallback(input: &str) -> String {
    let mut html = String::with_capacity(input.len() + 16);
    html.push_str("<pre>");
    escape_html(&mut html, input);
    html.push_str("</pre>\n");
    html
}

fn valid_upload_base(base: &str) -> bool {
    base.starts_with('/')
        && !base.starts_with("//")
        && base.len() <= 1024
        && base
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'.' | b'-'))
        && !base.split('/').any(|segment| segment == "..")
}

/// A relative link to a wiki attachment (`uploads/<secret>/<name>`) as an upload link.
fn attachment(directory: &str, target: &str) -> Option<String> {
    let (parts, _) = wiki_parts(directory, target)?;
    match parts.as_slice() {
        [uploads, secret, name] if uploads == "uploads" => {
            let url = format!("/uploads/{secret}/{name}");
            upload_link(&url).is_some().then_some(url)
        }
        _ => None,
    }
}

/// Point `[[…]]` links and relative links at wiki pages. Relative images under
/// `uploads/` become upload links (`/uploads/<secret>/<name>`), which the upload pass
/// then points at the wiki's files.
fn wiki_links<'a>(arena: &'a Arena<'a>, root: &'a AstNode<'a>, wiki: &WikiLinks<'_>) {
    let pages = wiki.pages.trim_end_matches('/');
    let nodes: Vec<&AstNode<'_>> = root.descendants().collect();
    for node in nodes {
        let replacement = match &node.data().value {
            NodeValue::WikiLink(link) => {
                if node.first_child().is_none() {
                    let text = NodeValue::Text(Cow::Owned(link.url.clone()));
                    node.append(arena.alloc(text.into()));
                }
                match wiki_page_url(pages, wiki.directory, &link.url) {
                    Some(url) => Some(NodeValue::Link(Box::new(NodeLink {
                        url,
                        title: String::new(),
                    }))),
                    // Not a page (a URL with a scheme, say): keep the text only.
                    None => {
                        let text = comrak::html::collect_text(node);
                        for child in node.children().collect::<Vec<_>>() {
                            child.detach();
                        }
                        Some(NodeValue::Text(Cow::Owned(text)))
                    }
                }
            }
            NodeValue::Link(link) => {
                let url = attachment(wiki.directory, &link.url)
                    .or_else(|| wiki_page_url(pages, wiki.directory, &link.url));
                url.map(|url| {
                    NodeValue::Link(Box::new(NodeLink {
                        url,
                        title: link.title.clone(),
                    }))
                })
            }
            NodeValue::Image(image) => attachment(wiki.directory, &image.url).map(|url| {
                NodeValue::Image(Box::new(NodeLink {
                    url,
                    title: image.title.clone(),
                }))
            }),
            _ => None,
        };
        if let Some(value) = replacement {
            node.data_mut().value = value;
        }
    }
}

/// `/uploads/<32 lowercase hex>/<file name>` → `(secret, file name)`.
fn upload_link(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("/uploads/")?;
    let (secret, name) = rest.split_once('/')?;
    let secret_ok = secret.len() == 32
        && secret
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    let name_ok =
        !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', '?', '#']);
    (secret_ok && name_ok).then_some((secret, name))
}

/// Raster image types the browser may display inline from an upload.
fn inline_image_name(name: &str) -> bool {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp")
    )
}

/// Opening tag of a reference link. The link text is emitted as an ordinary text node so
/// heading anchors still include it.
fn reference_open_tag(
    reference: &Reference,
    original: &str,
    href: &str,
    title: Option<&str>,
) -> String {
    let mut html = String::with_capacity(96 + href.len() + original.len());
    html.push_str("<a href=\"");
    escape_html(&mut html, href);
    let _ = write!(
        html,
        "\" class=\"{}\" data-reference-type=\"{}\" data-original=\"",
        reference.css_class(),
        reference.kind()
    );
    escape_html(&mut html, original);
    html.push('"');
    if let Some(title) = title {
        html.push_str(" title=\"");
        escape_html(&mut html, title);
        html.push('"');
    }
    html.push('>');
    html
}

create_formatter!(Formatter<HashMap<(usize, usize), usize>>, {
    NodeValue::TaskItem(ref item) => |context, node, entering| {
        let in_list = node
            .parent()
            .is_some_and(|parent| matches!(parent.data().value, NodeValue::List(_)));
        if entering {
            context.cr()?;
            if in_list {
                context.write_str("<li class=\"task-list-item\">")?;
            }
            let start = item.symbol_sourcepos.start;
            let index = context.user.get(&(start.line, start.column)).copied().unwrap_or(0);
            write!(
                context,
                "<input type=\"checkbox\" class=\"task-list-item-checkbox\" data-task-index=\"{index}\""
            )?;
            if item.symbol.is_some() {
                context.write_str(" checked=\"\"")?;
            }
            context.write_str(" disabled=\"\" /> ")?;
        } else if in_list {
            context.write_str("</li>")?;
            context.lf()?;
        }
    },
});

/// Render Markdown to sanitised HTML.
///
/// Only references that `resolver` resolves become links; everything else stays text.
/// At most [`MAX_REFERENCE_LINKS`](crate::MAX_REFERENCE_LINKS) occurrences are linked.
/// Pure and database-free; call inside `spawn_blocking`.
pub fn render_markdown(
    input: &str,
    options: &RenderOptions<'_>,
    resolver: &dyn ReferenceResolver,
) -> Result<Rendered, MarkdownError> {
    let upload_base = match options.upload_base {
        Some(base) => {
            let base = base.trim_end_matches('/');
            if !valid_upload_base(base) {
                return Err(MarkdownError::InvalidUploadBase);
            }
            Some(base)
        }
        None => None,
    };
    let comrak = comrak_options_for(options.heading_anchors, options.wiki.is_some());
    let arena = Arena::new();
    let root = parse(&arena, input, &comrak)?;
    if let Some(wiki) = options.wiki {
        if !valid_upload_base(wiki.pages.trim_end_matches('/')) {
            return Err(MarkdownError::InvalidUploadBase);
        }
        wiki_links(&arena, root, &wiki);
    }
    let walk = walk(root, false);

    let targets = Targets {
        options,
        upload_base,
        lookups: Cell::new(0),
    };
    // Upload links point at the project's upload route, relative links of a repository
    // file at the repository's other files.
    for node in &walk.links {
        if let NodeValue::Link(link) = &mut node.data_mut().value
            && let Some(url) = targets.link_target(&link.url)
        {
            link.url = url;
        }
    }
    // Images load from this origin only: uploads, files of the repository, and remote
    // images through the image proxy. Every other image becomes a link to its source (or
    // just its alt text inside another link), so viewing a page never makes the browser
    // contact a third party.
    for (node, inside_link) in &walk.images {
        let image = match &node.data().value {
            NodeValue::Image(image) => (**image).clone(),
            _ => continue,
        };
        if let Some(url) = targets.image_source(&image.url) {
            node.data_mut().value = NodeValue::Image(Box::new(NodeLink { url, ..image }));
        } else if *inside_link {
            let alt = comrak::html::collect_text(node);
            for child in node.children().collect::<Vec<_>>() {
                child.detach();
            }
            node.data_mut().value = NodeValue::Text(Cow::Owned(alt));
        } else {
            let url = targets.link_target(&image.url).unwrap_or(image.url);
            if node.first_child().is_none() {
                node.append(arena.alloc(NodeValue::Text(Cow::Owned(url.clone())).into()));
            }
            node.data_mut().value = NodeValue::Link(Box::new(NodeLink {
                url,
                title: image.title,
            }));
        }
    }
    html::rewrite(&arena, root, &targets);

    for node in &walk.code_blocks {
        let html = match &node.data().value {
            NodeValue::CodeBlock(block) if block.fenced => suggestion::info(&block.info)
                .map(|(above, below)| suggestion::html(above, below, &block.literal)),
            _ => None,
        };
        if let Some(html) = html {
            node.data_mut().value = NodeValue::Raw(html);
        }
    }

    let mut links_left = MAX_REFERENCE_LINKS;
    for node in &walk.texts {
        if links_left == 0 {
            break;
        }
        let text = match &node.data().value {
            NodeValue::Text(text) => text.to_string(),
            _ => continue,
        };
        let mut pieces = Vec::new();
        refs::scan(&text, |found| {
            if links_left > 0
                && let Some(link) = resolver.resolve(&found.reference)
            {
                links_left -= 1;
                pieces.push((found, link));
            }
        });
        if pieces.is_empty() {
            continue;
        }
        let mut last = 0;
        for (found, link) in pieces {
            if found.start > last {
                let before = text[last..found.start].to_owned();
                node.insert_before(arena.alloc(NodeValue::Text(Cow::Owned(before)).into()));
            }
            let original = &text[found.start..found.end];
            let open = reference_open_tag(
                &found.reference,
                original,
                &link.href,
                link.title.as_deref(),
            );
            node.insert_before(arena.alloc(NodeValue::Raw(open).into()));
            node.insert_before(
                arena.alloc(NodeValue::Text(Cow::Owned(original.to_owned())).into()),
            );
            node.insert_before(arena.alloc(NodeValue::Raw("</a>".to_owned()).into()));
            last = found.end;
        }
        node.data_mut().value = NodeValue::Text(Cow::Owned(text[last..].to_owned()));
    }

    let task_index: HashMap<(usize, usize), usize> = walk
        .tasks
        .iter()
        .enumerate()
        .map(|(index, &(line, column, _))| ((line, column), index))
        .collect();
    let mut output = String::with_capacity(input.len() * 2);
    // Writing into a String cannot fail.
    let _ = Formatter::format_document(root, &comrak, &mut output, task_index);
    Ok(Rendered {
        html: sanitize_html(&output),
        tasks: summary(&walk.tasks),
    })
}
