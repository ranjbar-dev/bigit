//! Lint diagnostics: errors and warnings with a path and a source location.

use serde::{Deserialize, Serialize};

use crate::yaml::Location;

/// Whether a diagnostic blocks the pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// The configuration is invalid; no pipeline can be created from it.
    Error,
    /// The configuration is valid, but something is ignored or suspicious.
    Warning,
}

/// Where in which file a diagnostic points.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceLocation {
    /// File name: the main config file name, or the include location.
    pub file: String,
    /// 1-based line.
    pub line: u32,
    /// 1-based column.
    pub column: u32,
}

/// One lint error or warning.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// Error or warning.
    pub severity: Severity,
    /// Human-readable message in GitLab's style, e.g. `jobs:build:script config should be ...`.
    pub message: String,
    /// JSON-pointer-like path into the merged configuration, e.g. `/build/script/0`.
    /// Empty for whole-file problems.
    pub path: String,
    /// Source position when the YAML parser provided one.
    pub location: Option<SourceLocation>,
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)?;
        if let Some(loc) = &self.location {
            write!(f, " ({}:{}:{})", loc.file, loc.line, loc.column)?;
        }
        Ok(())
    }
}

/// A path being validated: a JSON pointer for machines plus a GitLab-style colon path for
/// messages.
#[derive(Clone, Debug, Default)]
pub(crate) struct Path {
    pub(crate) pointer: String,
    pub(crate) display: String,
}

impl Path {
    /// The root of the document.
    pub(crate) fn root() -> Self {
        Self::default()
    }

    /// A top-level key such as `stages`.
    pub(crate) fn key(name: &str) -> Self {
        Self::root().child(name)
    }

    /// A job; messages read `jobs:<name>`.
    pub(crate) fn job(name: &str) -> Self {
        Path {
            pointer: format!("/{}", escape_pointer(name)),
            display: format!("jobs:{name}"),
        }
    }

    pub(crate) fn child(&self, seg: &str) -> Self {
        let mut pointer = String::with_capacity(self.pointer.len() + seg.len() + 1);
        pointer.push_str(&self.pointer);
        pointer.push('/');
        pointer.push_str(&escape_pointer(seg));
        let display = if self.display.is_empty() {
            seg.to_owned()
        } else {
            format!("{}:{seg}", self.display)
        };
        Path { pointer, display }
    }

    pub(crate) fn index(&self, i: usize) -> Self {
        self.child(&i.to_string())
    }
}

fn escape_pointer(seg: &str) -> String {
    seg.replace('~', "~0").replace('/', "~1")
}

/// Collects diagnostics while files are loaded and validated.
#[derive(Debug, Default)]
pub(crate) struct Diags {
    items: Vec<(Severity, String, String, Option<Location>)>,
    files: Vec<String>,
    errors: usize,
}

/// Most diagnostics kept for one configuration (the rest are counted but dropped).
const MAX_DIAGNOSTICS: usize = 1000;

impl Diags {
    pub(crate) fn new(main_file: &str) -> Self {
        Diags {
            items: Vec::new(),
            files: vec![main_file.to_owned()],
            errors: 0,
        }
    }

    /// Registers a file name and returns its index for [`Location::file`].
    pub(crate) fn add_file(&mut self, name: String) -> u16 {
        self.files.push(name);
        u16::try_from(self.files.len() - 1).unwrap_or(u16::MAX)
    }

    pub(crate) fn error(&mut self, path: &Path, loc: Option<Location>, msg: impl Into<String>) {
        let msg = msg.into();
        let message = if path.display.is_empty() {
            msg
        } else {
            format!("{} {msg}", path.display)
        };
        self.errors += 1;
        if self.items.len() < MAX_DIAGNOSTICS {
            self.items
                .push((Severity::Error, message, path.pointer.clone(), loc));
        }
    }

    pub(crate) fn warning(&mut self, path: &Path, loc: Option<Location>, msg: impl Into<String>) {
        let msg = msg.into();
        let message = if path.display.is_empty() {
            msg
        } else {
            format!("{} {msg}", path.display)
        };
        if self.items.len() < MAX_DIAGNOSTICS {
            self.items
                .push((Severity::Warning, message, path.pointer.clone(), loc));
        }
    }

    pub(crate) fn has_errors(&self) -> bool {
        self.errors > 0
    }

    pub(crate) fn error_count(&self) -> usize {
        self.errors
    }

    pub(crate) fn file_names(&self) -> &[String] {
        &self.files
    }

    /// Converts to public diagnostics, errors first, de-duplicated.
    pub(crate) fn finish(self) -> (Vec<Diagnostic>, Vec<Diagnostic>) {
        let mut errors = Vec::new();
        let mut warnings = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (severity, message, path, loc) in self.items {
            if !seen.insert((severity == Severity::Error, message.clone(), path.clone())) {
                continue;
            }
            let location = loc.map(|l| SourceLocation {
                file: self
                    .files
                    .get(usize::from(l.file))
                    .cloned()
                    .unwrap_or_default(),
                line: l.line,
                column: l.column,
            });
            let d = Diagnostic {
                severity,
                message,
                path,
                location,
            };
            match severity {
                Severity::Error => errors.push(d),
                Severity::Warning => warnings.push(d),
            }
        }
        (errors, warnings)
    }
}
