//! GitLab-style suggestion blocks in diff notes:
//!
//! ````text
//! ```suggestion:-1+2
//! replacement line(s)
//! ```
//! ````
//!
//! `-A+B` widens the replaced range to `A` lines above and `B` lines below the commented
//! line (or line range); a bare `suggestion` means `-0+0`.

use std::sync::LazyLock;

use comrak::Arena;
use comrak::nodes::NodeValue;
use regex::Regex;

use crate::render::{comrak_options, parse};
use crate::{MarkdownError, escape_html};

/// Largest accepted `A`/`B` in `suggestion:-A+B`. Larger offsets make the block an ordinary
/// code block.
pub const MAX_SUGGESTION_CONTEXT: u32 = 1000;

static INFO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^suggestion(?::-([0-9]{1,4})\+([0-9]{1,4}))?$").expect("static regex")
});

/// One suggestion block parsed from a note.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// Extra lines above the commented line(s) that the suggestion replaces.
    pub lines_above: u32,
    /// Extra lines below the commented line(s) that the suggestion replaces.
    pub lines_below: u32,
    /// Replacement text exactly as written (each line ends with `\n`; empty removes the
    /// lines).
    pub text: String,
}

/// `suggestion[:-A+B]` info string → `(A, B)`.
pub(crate) fn info(info: &str) -> Option<(u32, u32)> {
    let caps = INFO.captures(info.trim())?;
    let number = |i| {
        caps.get(i)
            .map_or(Ok(0), |m: regex::Match<'_>| m.as_str().parse::<u32>())
    };
    let (above, below) = (number(1).ok()?, number(2).ok()?);
    (above <= MAX_SUGGESTION_CONTEXT && below <= MAX_SUGGESTION_CONTEXT).then_some((above, below))
}

/// The rendered form: a recognisable `div.md-suggestion` around an escaped code block.
pub(crate) fn html(above: u32, below: u32, text: &str) -> String {
    let mut html = format!(
        "<div class=\"md-suggestion\" data-lines-above=\"{above}\" data-lines-below=\"{below}\"><pre><code>"
    );
    escape_html(&mut html, text);
    html.push_str("</code></pre></div>\n");
    html
}

/// Parse every suggestion block (fenced code blocks whose info string is `suggestion` or
/// `suggestion:-A+B`) in document order. Blocks nested in other blocks (quotes, lists)
/// count too, as in GitLab. Call inside `spawn_blocking`.
pub fn parse_suggestions(input: &str) -> Result<Vec<Suggestion>, MarkdownError> {
    let options = comrak_options(false);
    let arena = Arena::new();
    let root = parse(&arena, input, &options)?;
    Ok(root
        .descendants()
        .filter_map(|node| match &node.data().value {
            NodeValue::CodeBlock(block) if block.fenced => {
                info(&block.info).map(|(lines_above, lines_below)| Suggestion {
                    lines_above,
                    lines_below,
                    text: block.literal.clone(),
                })
            }
            _ => None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_blocks() {
        let note = "Try this:\n\n```suggestion:-1+2\nlet a = 1;\nlet b = 2;\n```\n\n~~~suggestion\n~~~\n\n```rust\nnot one\n```\n";
        let parsed = parse_suggestions(note).unwrap();
        assert_eq!(
            parsed,
            [
                Suggestion {
                    lines_above: 1,
                    lines_below: 2,
                    text: "let a = 1;\nlet b = 2;\n".into()
                },
                Suggestion {
                    lines_above: 0,
                    lines_below: 0,
                    text: String::new()
                },
            ]
        );
    }

    #[test]
    fn info_strings() {
        assert_eq!(info("suggestion"), Some((0, 0)));
        assert_eq!(info("suggestion:-0+3"), Some((0, 3)));
        for bad in [
            "suggestion:+1-1",
            "suggestion:-1",
            "suggestions",
            "suggestion:-99999+0",
            "suggestion:-1001+0",
            "rust",
        ] {
            assert_eq!(info(bad), None, "{bad}");
        }
    }

    #[test]
    fn indented_code_is_not_a_suggestion() {
        assert!(parse_suggestions("    suggestion\n").unwrap().is_empty());
        assert!(parse_suggestions("`suggestion`").unwrap().is_empty());
    }
}
