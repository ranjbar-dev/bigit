# Keyboard shortcuts

Press `?` on any page to see the shortcuts that work there. Shortcuts never fire while you type in a text field, a comment box or the pipeline editor, or when you hold `Ctrl`, `Alt` or `⌘`. Press `Esc` to close the shortcuts dialog.

Two-key shortcuts such as `g` then `i`: press `g`, release it, then press the second key within a second.

## Everywhere

| Keys | Action |
|---|---|
| `?` | Show the keyboard shortcuts for this page |
| `Ctrl+K` (`⌘K` on macOS) | Open the command palette, even while typing (in the comment editor it inserts a link instead) |
| `/` or `s` | Open the command palette |
| `Esc` | Close a dialog or menu |

The command palette lists pages, settings, create actions and themes. See [Search](search.md#command-palette).

## Go to a page

| Keys | Action |
|---|---|
| `g` then `p` | Your projects |
| `g` then `g` | Groups |
| `g` then `t` | Your To-Do List |

Inside a project:

| Keys | Action |
|---|---|
| `g` then `o` | Project overview |
| `g` then `f` | Repository files on the default branch |
| `g` then `c` | Commits on the default branch |
| `g` then `l` | Pipelines |
| `g` then `i` | Issues |
| `g` then `m` | Merge requests |
| `g` then `b` | Issue boards |
| `g` then `w` | Wiki |
| `g` then `s` | Snippets |
| `g` then `r` | Releases |

Inside a group, `g` then `o` opens the group overview, `g` then `i` the group's issues, and `g` then `m` its merge requests.

A shortcut only exists for pages you can open: for example, `g` then `m` does nothing if you cannot see the project's merge requests.

## Issues and merge requests

| Keys | Action |
|---|---|
| `e` | Edit the description |
| `r` | Write a comment |
| `a` | Change the assignees |
| `l` | Change the labels |
| `m` | Change the milestone |
| `n` | Go to the next thread |
| `p` | Go to the previous thread |

These keys use the page's own buttons, so they only work when you are allowed to make the change.

## Merge request changes

On the **Changes** tab of a merge request:

| Keys | Action |
|---|---|
| `]` or `j` | Go to the next file |
| `[` or `k` | Go to the previous file |

## Repository

| Keys | Action |
|---|---|
| `t` | Find a file in the current branch |
| `e` | Edit the file you are viewing (when you may change it) |

See [Repositories](repositories.md).

## Wiki

| Keys | Action |
|---|---|
| `e` | Edit the wiki page you are viewing (when you may change it) |

## In the editor

The comment and description editor has its own shortcuts, which work while you type:

| Keys | Action |
|---|---|
| `Ctrl+B` | Bold |
| `Ctrl+I` | Italic |
| `Ctrl+K` | Link |
| `Ctrl+Enter` | Submit |

On macOS, use `⌘` instead of `Ctrl`. When you type `@` in a project, the editor suggests people to mention: use the arrow keys, then `Enter` or `Tab` to insert one, or `Esc` to close the list.

In the file editor and the pipeline editor, `Tab` indents the code. To move on to the next control with the keyboard, press `Esc` and then `Tab` (`Shift+Tab` goes back).

Keyboard shortcuts are always on; there is no setting to turn them off yet.
