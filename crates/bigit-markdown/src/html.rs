//! Raw HTML in Markdown (`<p align="center">`, `<img width=…>`, `<details>`, …).
//!
//! Raw HTML is never copied to the output. This pass reads the tags of every HTML node and
//! writes new ones: only known elements, only the attributes listed here with escaped
//! values, always balanced. So a document cannot write the markup BGit itself gives a
//! meaning (`class`, `data-*`, `<input>`: suggestions, task boxes, reference links), and
//! cannot leave a tag open past the Markdown block that holds it. Everything still goes
//! through [`crate::sanitize_html`], which stays the security boundary.
//!
//! Balance also bounds the work: an HTML parser repeats open formatting elements (`<b>`,
//! `<i>`, …) in every following block, so a few unclosed tags before many paragraphs would
//! multiply the document. Here formatting never spans a block.

use comrak::Arena;
use comrak::arena_tree::NodeEdge;
use comrak::nodes::{AstNode, NodeValue};

use crate::escape_html;

/// Deepest nesting of raw elements; tags opened below it are dropped.
const MAX_OPEN: usize = 32;

/// Turns the addresses in a document into the ones BGit serves.
pub(crate) trait Addresses {
    /// The target of a link.
    fn link(&self, url: &str) -> String;
    /// The source an image may load from; `None` when it may not load inline.
    fn image(&self, url: &str) -> Option<String>;
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Formatting inside one block.
    Inline,
    Block,
    /// `<a>`: may wrap blocks, never another `<a>`.
    Link,
    Void,
}

/// The element a raw tag is written as, its kind and the attributes it keeps.
fn element(name: &str) -> Option<(&'static str, Kind, &'static [&'static str])> {
    use Kind::{Block, Inline, Link, Void};
    const NONE: &[&str] = &[];
    const PLACED: &[&str] = &["id", "align"];
    Some(match name {
        "a" => ("a", Link, &["href", "title", "id", "name"]),
        "abbr" => ("abbr", Inline, &["title"]),
        "b" => ("b", Inline, NONE),
        "blockquote" => ("blockquote", Block, NONE),
        "br" => ("br", Void, NONE),
        "caption" => ("caption", Block, NONE),
        "center" => ("div", Block, NONE),
        "code" | "tt" => ("code", Inline, NONE),
        "dd" => ("dd", Block, NONE),
        "del" => ("del", Inline, NONE),
        "details" => ("details", Block, &["open"]),
        "div" => ("div", Block, PLACED),
        "dl" => ("dl", Block, NONE),
        "dt" => ("dt", Block, NONE),
        "em" => ("em", Inline, NONE),
        "figcaption" => ("figcaption", Block, NONE),
        "figure" => ("figure", Block, NONE),
        "h1" => ("h1", Block, PLACED),
        "h2" => ("h2", Block, PLACED),
        "h3" => ("h3", Block, PLACED),
        "h4" => ("h4", Block, PLACED),
        "h5" => ("h5", Block, PLACED),
        "h6" => ("h6", Block, PLACED),
        "hr" => ("hr", Void, NONE),
        "i" => ("i", Inline, NONE),
        "img" => ("img", Void, NONE),
        "ins" => ("ins", Inline, NONE),
        "kbd" => ("kbd", Inline, NONE),
        "li" => ("li", Block, NONE),
        "mark" => ("mark", Inline, NONE),
        "ol" => ("ol", Block, &["start"]),
        "p" => ("p", Block, PLACED),
        "pre" => ("pre", Block, NONE),
        "q" => ("q", Inline, NONE),
        "s" | "strike" => ("s", Inline, NONE),
        "samp" => ("samp", Inline, NONE),
        "small" => ("small", Inline, NONE),
        "span" => ("span", Inline, &["id"]),
        "strong" => ("strong", Inline, NONE),
        "sub" => ("sub", Inline, NONE),
        "summary" => ("summary", Block, NONE),
        "sup" => ("sup", Inline, NONE),
        "table" => ("table", Block, &["align"]),
        "tbody" => ("tbody", Block, NONE),
        "td" => ("td", Block, &["align", "colspan", "rowspan"]),
        "tfoot" => ("tfoot", Block, NONE),
        "th" => ("th", Block, &["align", "colspan", "rowspan"]),
        "thead" => ("thead", Block, NONE),
        "tr" => ("tr", Block, NONE),
        "u" => ("u", Inline, NONE),
        "ul" => ("ul", Block, NONE),
        "var" => ("var", Inline, NONE),
        _ => return None,
    })
}

/// Elements whose content is not text to show.
fn drops_content(name: &str) -> bool {
    matches!(
        name,
        "script"
            | "style"
            | "template"
            | "textarea"
            | "title"
            | "noscript"
            | "xmp"
            | "iframe"
            | "noembed"
            | "noframes"
            | "plaintext"
            | "math"
            | "svg"
            | "object"
            | "select"
    )
}

/// Other HTML elements: the tag disappears, its content stays. A name that is no HTML
/// element at all (`Vec<String>`, `git push <remote>`) is shown as it was typed.
fn is_html(name: &str) -> bool {
    drops_content(name)
        || matches!(
            name,
            "acronym"
                | "address"
                | "applet"
                | "area"
                | "article"
                | "aside"
                | "audio"
                | "base"
                | "basefont"
                | "bdi"
                | "bdo"
                | "big"
                | "blink"
                | "body"
                | "button"
                | "canvas"
                | "cite"
                | "col"
                | "colgroup"
                | "data"
                | "datalist"
                | "dfn"
                | "dialog"
                | "embed"
                | "fieldset"
                | "font"
                | "footer"
                | "form"
                | "frame"
                | "frameset"
                | "head"
                | "header"
                | "hgroup"
                | "html"
                | "input"
                | "label"
                | "legend"
                | "link"
                | "main"
                | "map"
                | "marquee"
                | "menu"
                | "meta"
                | "meter"
                | "nav"
                | "nobr"
                | "optgroup"
                | "option"
                | "output"
                | "param"
                | "picture"
                | "progress"
                | "rp"
                | "rt"
                | "ruby"
                | "section"
                | "source"
                | "time"
                | "track"
                | "video"
                | "wbr"
        )
}

/// One raw tag: `name` in lower case, attributes with their values as written.
struct Tag<'t> {
    name: String,
    closing: bool,
    attributes: Vec<(String, &'t str)>,
}

impl Tag<'_> {
    fn get(&self, name: &str) -> Option<&str> {
        // The first of repeated attributes counts, as in browsers.
        self.attributes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| *v)
    }
}

/// Reads the tag at the start of `text` (which begins with `<`) and returns it with its
/// length; `None` when this is no complete tag.
fn read_tag(text: &str) -> Option<(Tag<'_>, usize)> {
    let bytes = text.as_bytes();
    let closing = bytes.get(1) == Some(&b'/');
    let mut i = if closing { 2 } else { 1 };
    let start = i;
    if !bytes.get(i)?.is_ascii_alphabetic() {
        return None;
    }
    while bytes
        .get(i)
        .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b':' | b'_' | b'.'))
    {
        i += 1;
    }
    let name = text[start..i].to_ascii_lowercase();
    let mut attributes = Vec::new();
    let space = |b: u8| b.is_ascii_whitespace() || b == b'/';
    loop {
        while space(*bytes.get(i)?) {
            i += 1;
        }
        if bytes[i] == b'>' {
            let tag = Tag {
                name,
                closing,
                attributes,
            };
            return Some((tag, i + 1));
        }
        let at = i;
        // At least one byte, so `<a =x>` moves on.
        i += 1;
        while !matches!(*bytes.get(i)?, b'=' | b'>') && !space(bytes[i]) {
            i += 1;
        }
        let attribute = text.get(at..i)?.to_ascii_lowercase();
        let mut next = i;
        while bytes.get(next)?.is_ascii_whitespace() {
            next += 1;
        }
        let mut value = "";
        if bytes[next] == b'=' {
            i = next + 1;
            while bytes.get(i)?.is_ascii_whitespace() {
                i += 1;
            }
            let quote = bytes[i];
            if matches!(quote, b'"' | b'\'') {
                let end = text[i + 1..].find(char::from(quote))? + i + 1;
                value = &text[i + 1..end];
                i = end + 1;
            } else {
                let from = i;
                while !bytes.get(i)?.is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                value = &text[from..i];
            }
        }
        if attributes.len() < 32 {
            attributes.push((attribute, value));
        }
    }
}

/// Decodes the character references that occur in addresses and labels. Others stay as
/// written (and are escaped on output, so they are only text).
fn decode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let decoded = rest
            .bytes()
            .take(12)
            .position(|b| b == b';')
            .and_then(|end| {
                let c = match &rest[1..end] {
                    "amp" => '&',
                    "quot" => '"',
                    "apos" => '\'',
                    "lt" => '<',
                    "gt" => '>',
                    "nbsp" => '\u{a0}',
                    "copy" => '©',
                    "reg" => '®',
                    "trade" => '™',
                    entity => {
                        let number = entity.strip_prefix('#')?;
                        let code = match number.strip_prefix(['x', 'X']) {
                            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                            None => number.parse().ok()?,
                        };
                        char::from_u32(code).filter(|c| *c != '\0')?
                    }
                };
                Some((c, end))
            });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

struct Open {
    name: &'static str,
    kind: Kind,
}

struct Writer<'w> {
    addresses: &'w dyn Addresses,
    /// Raw elements that are open, outermost first.
    open: Vec<Open>,
    /// Length of `open` when each surrounding Markdown node began: a raw tag never closes
    /// an element opened outside its node.
    frames: Vec<usize>,
    /// Markdown links around the current node.
    links: usize,
}

impl Writer<'_> {
    fn base(&self) -> usize {
        self.frames.last().copied().unwrap_or(0)
    }

    fn close_to(&mut self, length: usize, out: &mut String) {
        while self.open.len() > length {
            if let Some(open) = self.open.pop() {
                out.push_str("</");
                out.push_str(open.name);
                out.push('>');
            }
        }
    }

    /// Ends the formatting that is open in this node, and whatever is inside it.
    fn end_formatting(&mut self, out: &mut String) {
        let base = self.base();
        if let Some(at) = self.open[base..]
            .iter()
            .position(|o| o.kind == Kind::Inline)
        {
            self.close_to(base + at, out);
        }
    }

    fn attribute(out: &mut String, name: &str, value: &str) {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        escape_html(out, value);
        out.push('"');
    }

    fn image(&self, tag: &Tag<'_>, out: &mut String) {
        let source = decode(tag.get("src").unwrap_or_default());
        let alt = decode(tag.get("alt").unwrap_or_default());
        if let Some(url) = self.addresses.image(source.trim()) {
            out.push_str("<img");
            Self::attribute(out, "src", &url);
            Self::attribute(out, "alt", &alt);
            for name in ["title", "width", "height", "align"] {
                if let Some(value) = tag.get(name) {
                    Self::attribute(out, name, &decode(value));
                }
            }
            out.push('>');
        } else if self.links > 0 || source.is_empty() || self.open.iter().any(|o| o.name == "a") {
            escape_html(out, &alt);
        } else {
            // As for `![alt](source)`: a link, so viewing the page contacts nobody.
            out.push_str("<a");
            Self::attribute(out, "href", &self.addresses.link(source.trim()));
            out.push('>');
            escape_html(out, if alt.is_empty() { &source } else { &alt });
            out.push_str("</a>");
        }
    }

    fn tag(&mut self, tag: &Tag<'_>, written: &str, out: &mut String) {
        let Some((name, kind, attributes)) = element(&tag.name) else {
            if !is_html(&tag.name) {
                escape_html(out, written);
            }
            return;
        };
        if tag.closing {
            let base = self.base();
            if let Some(at) = self.open[base..].iter().rposition(|o| o.name == name) {
                self.close_to(base + at, out);
            }
            return;
        }
        if name == "img" {
            self.image(tag, out);
            return;
        }
        match kind {
            Kind::Block => self.end_formatting(out),
            Kind::Link => {
                let base = self.base();
                if let Some(at) = self.open[base..].iter().position(|o| o.name == "a") {
                    self.close_to(base + at, out);
                }
            }
            Kind::Inline | Kind::Void => {}
        }
        if kind != Kind::Void {
            if self.open.len() >= MAX_OPEN {
                return;
            }
            self.open.push(Open { name, kind });
        }
        out.push('<');
        out.push_str(name);
        if tag.name == "center" {
            Self::attribute(out, "align", "center");
        }
        for &attribute in attributes {
            let Some(value) = tag.get(attribute) else {
                continue;
            };
            let value = decode(value);
            match attribute {
                "href" => Self::attribute(out, "href", &self.addresses.link(value.trim())),
                // `<a name="x">` is the old way to write a link target.
                "name" if tag.get("id").is_some() => {}
                "name" => Self::attribute(out, "id", &value),
                "open" => Self::attribute(out, "open", ""),
                _ => Self::attribute(out, attribute, &value),
            }
        }
        out.push('>');
    }

    /// Rewrites the text of one HTML node.
    fn node(&mut self, literal: &str, block: bool) -> String {
        let mut out = String::with_capacity(literal.len());
        let mut rest = literal;
        while let Some(at) = rest.find('<') {
            text(&mut out, &rest[..at]);
            rest = &rest[at..];
            let skipped = if let Some(comment) = rest.strip_prefix("<!--") {
                Some(comment.find("-->").map_or(rest.len(), |end| end + 7))
            } else if rest.starts_with("<!") || rest.starts_with("<?") {
                Some(rest.find('>').map_or(rest.len(), |end| end + 1))
            } else {
                None
            };
            if let Some(length) = skipped {
                rest = &rest[length..];
                continue;
            }
            let Some((tag, length)) = read_tag(rest) else {
                out.push_str("&lt;");
                rest = &rest[1..];
                continue;
            };
            let written = &rest[..length];
            rest = &rest[length..];
            if block && !tag.closing && drops_content(&tag.name) {
                rest = after_element(rest, &tag.name);
                continue;
            }
            self.tag(&tag, written, &mut out);
        }
        text(&mut out, rest);
        if block {
            self.end_formatting(&mut out);
        }
        out
    }
}

/// Text between raw tags keeps its character references.
fn text(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '>' => out.push_str("&gt;"),
            '\0' => out.push('\u{FFFD}'),
            c => out.push(c),
        }
    }
}

/// What follows the closing tag of a dropped element (nothing when it is never closed).
fn after_element<'t>(rest: &'t str, name: &str) -> &'t str {
    let mut from = 0;
    while let Some(at) = rest[from..].find("</") {
        let start = from + at + 2;
        let named = rest
            .as_bytes()
            .get(start..start + name.len())
            .is_some_and(|n| n.eq_ignore_ascii_case(name.as_bytes()));
        if named {
            return rest[start..]
                .find('>')
                .map_or("", |end| &rest[start + end + 1..]);
        }
        from = start;
    }
    ""
}

/// Replaces every raw HTML node below `root` by its rewritten tags.
pub(crate) fn rewrite<'a>(arena: &'a Arena<'a>, root: &'a AstNode<'a>, addresses: &dyn Addresses) {
    let raw = |node: &AstNode<'_>| {
        matches!(
            node.data().value,
            NodeValue::HtmlBlock(_) | NodeValue::HtmlInline(_)
        )
    };
    if !root.descendants().any(raw) {
        return;
    }
    let mut writer = Writer {
        addresses,
        open: Vec::new(),
        frames: Vec::new(),
        links: 0,
    };
    // Collected first: the tree changes along the way.
    let edges: Vec<NodeEdge<&AstNode<'_>>> = root.traverse().collect();
    for edge in edges {
        match edge {
            NodeEdge::Start(node) => {
                let html = match &node.data().value {
                    NodeValue::HtmlBlock(html) => Some(writer.node(&html.literal, true)),
                    NodeValue::HtmlInline(html) => Some(writer.node(html, false)),
                    _ => None,
                };
                if let Some(html) = html {
                    node.data_mut().value = NodeValue::Raw(html);
                } else {
                    if matches!(node.data().value, NodeValue::Link(_)) {
                        writer.links += 1;
                    }
                    writer.frames.push(writer.open.len());
                }
            }
            NodeEdge::End(node) => {
                if matches!(node.data().value, NodeValue::Raw(_)) {
                    continue;
                }
                if matches!(node.data().value, NodeValue::Link(_)) {
                    writer.links -= 1;
                }
                let base = writer.frames.pop().unwrap_or(0);
                if writer.open.len() > base {
                    let mut html = String::new();
                    writer.close_to(base, &mut html);
                    node.append(arena.alloc(NodeValue::Raw(html).into()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_are_read_like_a_browser_reads_them() {
        let (tag, length) = read_tag("<IMG src = 'a b' alt=x/y hidden Width=\"4\"/>rest").unwrap();
        assert_eq!(tag.name, "img");
        assert_eq!(tag.get("src"), Some("a b"));
        assert_eq!(tag.get("alt"), Some("x/y"));
        assert_eq!(tag.get("hidden"), Some(""));
        assert_eq!(tag.get("width"), Some("4"));
        assert_eq!(length, 43);
        for broken in ["<", "<1>", "< a>", "<a", "<a href=\"x>", "<a b"] {
            assert!(read_tag(broken).is_none(), "{broken}");
        }
    }

    #[test]
    fn references_are_decoded_once() {
        assert_eq!(decode("a&amp;b&#38;c&#x26;d&amp;amp;"), "a&b&c&d&amp;");
        assert_eq!(decode("&colon;&;&#0;&é"), "&colon;&;&#0;&é");
    }

    #[test]
    fn dropped_elements_end_at_their_closing_tag() {
        assert_eq!(after_element("a</b></SCRIPT >c", "script"), "c");
        assert_eq!(after_element("a</b>é</", "script"), "");
    }
}
