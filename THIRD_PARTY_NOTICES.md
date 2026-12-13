# Third-party notices

BiGit includes small pieces adapted from the third-party projects listed here. Each entry
names the files that contain the material and reproduces the original licence.

## GitLab Community Edition

- Source: <https://gitlab.com/gitlab-org/gitlab-foss> (MIT-licensed parts only; nothing from
  `ee/` or `jh/`).
- Material: the closing-keyword alternation of GitLab's default `issue_closing_pattern`
  (`[Cc]los(?:e[sd]?|ing)`, `[Ff]ix(?:e[sd]|ing)?`, `[Rr]esolv(?:e[sd]?|ing)`,
  `[Ii]mplement(?:s|ed|ing)?`), adapted for the Rust `regex` crate.
- Used in: `crates/bigit-markdown/src/closing.rs`.

```
Copyright (c) 2011-present GitLab Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
