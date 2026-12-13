//! Parsing, limits, the syntax-tree pass and HTML output.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

use comrak::arena_tree::NodeEdge;
use comrak::nodes::{AstNode, NodeLink, NodeValue};
use comrak::{Arena, Options, create_formatter, parse_document};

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
}

impl Default for RenderOptions<'_> {
    fn default() -> Self {
        Self {
            upload_base: None,
            heading_anchors: true,
        }
    }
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
    let mut options = Options::default();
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
    // Raw HTML is never passed through: it is rendered as escaped text.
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
    let comrak = comrak_options(options.heading_anchors);
    let arena = Arena::new();
    let root = parse(&arena, input, &comrak)?;
    let walk = walk(root, false);

    // Upload links point at the project's upload route.
    let rewrite = |url: &str| -> Option<(String, bool)> {
        let (secret, name) = upload_link(url)?;
        let base = upload_base?;
        Some((format!("{base}/{secret}/{name}"), inline_image_name(name)))
    };
    for node in &walk.links {
        if let NodeValue::Link(link) = &mut node.data_mut().value
            && let Some((url, _)) = rewrite(&link.url)
        {
            link.url = url;
        }
    }
    // Only uploaded raster images load inline. Every other image becomes a link to its
    // source (or just its alt text inside another link), so viewing a page never makes
    // the browser contact a third party.
    for (node, inside_link) in &walk.images {
        let image = match &node.data().value {
            NodeValue::Image(image) => (**image).clone(),
            _ => continue,
        };
        if let Some((url, true)) = rewrite(&image.url) {
            node.data_mut().value = NodeValue::Image(Box::new(NodeLink { url, ..image }));
        } else if *inside_link {
            let alt = comrak::html::collect_text(node);
            for child in node.children().collect::<Vec<_>>() {
                child.detach();
            }
            node.data_mut().value = NodeValue::Text(Cow::Owned(alt));
        } else {
            let url = rewrite(&image.url).map_or(image.url, |(url, _)| url);
            if node.first_child().is_none() {
                node.append(arena.alloc(NodeValue::Text(Cow::Owned(url.clone())).into()));
            }
            node.data_mut().value = NodeValue::Link(Box::new(NodeLink {
                url,
                title: image.title,
            }));
        }
    }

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
    let mut html = String::with_capacity(input.len() * 2);
    // Writing into a String cannot fail.
    let _ = Formatter::format_document(root, &comrak, &mut html, task_index);
    Ok(Rendered {
        html: sanitize_html(&html),
        tasks: summary(&walk.tasks),
    })
}
