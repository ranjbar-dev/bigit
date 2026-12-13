//! Task lists: counting and toggling checkboxes in the source.

use comrak::Arena;
use comrak::nodes::NodeValue;

use crate::MarkdownError;
use crate::render::{comrak_options, parse};

/// Task-list counts of a document (`- [ ]` / `- [x]` items, including nested ones).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaskSummary {
    /// Number of task items.
    pub total: usize,
    /// Number of checked task items.
    pub completed: usize,
}

/// Why a task could not be toggled.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TaskError {
    /// The document could not be parsed within the limits.
    #[error(transparent)]
    Markdown(#[from] MarkdownError),
    /// There is no task with that index (the text changed since it was rendered).
    #[error("task {0} does not exist")]
    NotFound(usize),
    /// The checkbox could not be located in the source text.
    #[error("task {0} cannot be located in the source")]
    Unlocatable(usize),
}

/// Byte offset of each line start. Lines end at `\n`, `\r\n` or a lone `\r`, as in
/// CommonMark.
fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut starts = vec![0];
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\n' => starts.push(i + 1),
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                starts.push(i + 2);
                i += 1;
            }
            b'\r' => starts.push(i + 1),
            _ => {}
        }
        i += 1;
    }
    starts
}

/// Set task number `index` (0-based, in source order — the `data-task-index` attribute of
/// the rendered checkbox) to `checked` and return the new source.
///
/// Only the single character between `[` and `]` changes, so code blocks, other tasks and
/// line endings are untouched. Text inside code blocks never counts as a task. Toggling to
/// the current state returns the text unchanged. Call inside `spawn_blocking`.
pub fn toggle_task(input: &str, index: usize, checked: bool) -> Result<String, TaskError> {
    let options = comrak_options(false);
    let arena = Arena::new();
    let root = parse(&arena, input, &options)?;
    let mut tasks: Vec<(usize, usize)> = root
        .descendants()
        .filter_map(|node| match &node.data().value {
            NodeValue::TaskItem(item) => {
                let start = item.symbol_sourcepos.start;
                Some((start.line, start.column))
            }
            _ => None,
        })
        .collect();
    tasks.sort_unstable();
    let &(line, column) = tasks.get(index).ok_or(TaskError::NotFound(index))?;

    let starts = line_starts(input);
    let offset = line
        .checked_sub(1)
        .and_then(|l| starts.get(l))
        .and_then(|start| start.checked_add(column.checked_sub(1)?))
        .ok_or(TaskError::Unlocatable(index))?;
    let bytes = input.as_bytes();
    let located = offset >= 1
        && bytes.get(offset - 1) == Some(&b'[')
        && bytes.get(offset + 1) == Some(&b']')
        && matches!(bytes.get(offset), Some(b' ' | b'x' | b'X'));
    if !located {
        return Err(TaskError::Unlocatable(index));
    }
    let current = bytes[offset] != b' ';
    if current == checked {
        return Ok(input.to_owned());
    }
    let mut out = String::with_capacity(input.len());
    out.push_str(&input[..offset]);
    out.push(if checked { 'x' } else { ' ' });
    out.push_str(&input[offset + 1..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_the_right_item() {
        let md =
            "- [ ] one\n- [x] two\n\n```\n- [ ] in code\n```\n\n1. [ ] three\n   - [X] nested\n";
        assert_eq!(
            toggle_task(md, 0, true).unwrap(),
            md.replacen("[ ] one", "[x] one", 1)
        );
        assert_eq!(
            toggle_task(md, 1, false).unwrap(),
            md.replacen("[x] two", "[ ] two", 1)
        );
        assert_eq!(
            toggle_task(md, 2, true).unwrap(),
            md.replacen("[ ] three", "[x] three", 1)
        );
        assert_eq!(
            toggle_task(md, 3, false).unwrap(),
            md.replacen("[X] nested", "[ ] nested", 1)
        );
        assert_eq!(toggle_task(md, 4, true), Err(TaskError::NotFound(4)));
        assert_eq!(toggle_task(md, 1, true).unwrap(), md);
    }

    #[test]
    fn handles_crlf_quotes_and_multibyte() {
        let md = "é ü\r\n\r\n> * [ ] ä\r\n> * [ ] b\r\n";
        assert_eq!(
            toggle_task(md, 1, true).unwrap(),
            "é ü\r\n\r\n> * [ ] ä\r\n> * [x] b\r\n"
        );
        let md = "-\t[ ] tab\n  - [ ] nested\n";
        let toggled = toggle_task(md, 0, true).unwrap();
        assert_eq!(toggled, "-\t[x] tab\n  - [ ] nested\n");
    }

    #[test]
    fn line_start_offsets() {
        assert_eq!(line_starts("a\nb\r\nc\rd"), [0, 2, 5, 7]);
    }
}
