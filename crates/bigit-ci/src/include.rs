//! `include` resolution and `extends` merging on the raw YAML tree.
//!
//! The crate never reads files: the server implements [`IncludeResolver`] and returns file
//! contents from the repository at the pipeline's commit (or, for `include:project`, from
//! the other project after a permission check). Paths are validated *before* the resolver
//! is called.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::diag::{Diags, Path};
use crate::limits::{
    MAX_CONFIG_BYTES, MAX_EXTENDS_DEPTH, MAX_INCLUDE_DEPTH, MAX_INCLUDE_PATH_BYTES, MAX_INCLUDES,
    MAX_YAML_NODES,
};
use crate::yaml::{self, Key, Location, Map, Node, Value, deep_merge};

/// A validated include request handed to [`IncludeResolver::load`].
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct IncludeRequest {
    /// `None`: the pipeline's own project at the pipeline's commit. `Some(path)`: another
    /// project on this instance (`include:project`); the resolver must check that the
    /// pipeline's user may read it and answer [`IncludeError::NotFound`] otherwise.
    pub project: Option<String>,
    /// For `include:project`: the ref to read (`None` means the project's default branch).
    pub git_ref: Option<String>,
    /// Repository-relative path without a leading `/`, already validated: no `..`, no
    /// empty or `.` segments, no backslashes or control characters, `.yml`/`.yaml` suffix.
    pub path: String,
}

impl IncludeRequest {
    /// A human-readable location (`path` or `group/project@ref:path`).
    pub fn display(&self) -> String {
        match (&self.project, &self.git_ref) {
            (None, _) => self.path.clone(),
            (Some(p), Some(r)) => format!("{p}@{r}:{}", self.path),
            (Some(p), None) => format!("{p}:{}", self.path),
        }
    }
}

/// Why an include could not be loaded.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum IncludeError {
    /// The file (or project, or ref) does not exist **or the user may not read it**. Both
    /// cases must look the same so hidden projects are not disclosed.
    #[error("not found or access denied")]
    NotFound,
    /// Any other resolver failure (message is shown to the user; keep it free of secrets).
    #[error("{0}")]
    Other(String),
}

/// Supplies included files. Implemented by the server.
pub trait IncludeResolver {
    /// Returns the content of an included file.
    fn load(&self, request: &IncludeRequest) -> Result<String, IncludeError>;
}

/// A resolver that has no files (every include fails with [`IncludeError::NotFound`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct NoIncludes;

impl IncludeResolver for NoIncludes {
    fn load(&self, _request: &IncludeRequest) -> Result<String, IncludeError> {
        Err(IncludeError::NotFound)
    }
}

/// Local files by path, and project files by `project:path` (any ref). Handy for tests and
/// simple callers.
impl<S: std::hash::BuildHasher> IncludeResolver for HashMap<String, String, S> {
    fn load(&self, request: &IncludeRequest) -> Result<String, IncludeError> {
        let key = match &request.project {
            None => request.path.clone(),
            Some(p) => format!("{p}:{}", request.path),
        };
        self.get(&key).cloned().ok_or(IncludeError::NotFound)
    }
}

/// One file that was included (for the lint response).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncludeSummary {
    /// `local` or `project`.
    pub kind: String,
    /// The include location as displayed.
    pub location: String,
    /// The request that was resolved.
    pub request: IncludeRequest,
    /// The file that included it (`None` for the main config file).
    pub included_from: Option<String>,
}

/// Validates and normalizes a repository-relative include path.
pub fn validate_include_path(raw: &str) -> Result<String, String> {
    if raw.contains(['*', '?', '[', '{']) {
        return Err("wildcard include paths are not supported".into());
    }
    let out = validate_repo_path(raw)?;
    if !(out.ends_with(".yml") || out.ends_with(".yaml")) {
        return Err("included files must have a .yml or .yaml extension".into());
    }
    Ok(out)
}

/// Validates and normalizes a repository-relative file path (a single leading `/` means the
/// repository root): no `..`, no empty segments, no backslashes, control characters, drive
/// letters or URLs, and bounded length.
pub fn validate_repo_path(raw: &str) -> Result<String, String> {
    let p = raw.strip_prefix('/').unwrap_or(raw);
    if p.is_empty() {
        return Err("the include path is empty".into());
    }
    if p.len() > MAX_INCLUDE_PATH_BYTES {
        return Err(format!(
            "the include path is too long (maximum is {MAX_INCLUDE_PATH_BYTES} bytes)"
        ));
    }
    if p.contains('\\') || p.chars().any(char::is_control) {
        return Err("the include path contains invalid characters".into());
    }
    if p.contains("://") {
        return Err("remote includes are not supported in BiGit".into());
    }
    let mut segs = Vec::new();
    for seg in p.split('/') {
        match seg {
            "" => {
                return Err(
                    "the include path must not contain empty segments or start with //".into(),
                );
            }
            "." => {}
            ".." => return Err("the include path must not contain `..`".into()),
            s if s.len() > 255 => return Err("an include path segment is too long".into()),
            s => segs.push(s),
        }
    }
    if segs.is_empty() {
        return Err("the include path is empty".into());
    }
    if segs[0].len() == 2 && segs[0].ends_with(':') {
        return Err("absolute include paths are not supported".into());
    }
    Ok(segs.join("/"))
}

/// Validates a project path (`group/sub/project`).
pub fn validate_project_path(raw: &str) -> Result<String, String> {
    let p = raw.trim_matches('/');
    if p.is_empty() || p.len() > MAX_INCLUDE_PATH_BYTES {
        return Err("the project path is invalid".into());
    }
    for seg in p.split('/') {
        if seg.is_empty()
            || seg == "."
            || seg == ".."
            || !seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        {
            return Err(format!("`{raw}` is not a valid project path"));
        }
    }
    Ok(p.to_owned())
}

/// Validates a git ref name for `include:project:ref` (git check-ref-format rules).
pub fn validate_ref_name(raw: &str) -> Result<String, String> {
    let bad = raw.is_empty()
        || raw.len() > 255
        || raw.starts_with(['/', '-', '.'])
        || raw.ends_with(['/', '.'])
        || raw.ends_with(".lock")
        || raw.contains("..")
        || raw.contains("//")
        || raw.contains("@{")
        || raw == "@"
        || raw
            .chars()
            .any(|c| c.is_control() || matches!(c, ' ' | '~' | '^' | ':' | '?' | '*' | '[' | '\\'));
    if bad {
        Err(format!("`{raw}` is not a valid ref"))
    } else {
        Ok(raw.to_owned())
    }
}

const UNSUPPORTED_INCLUDE_KINDS: &[&str] = &["remote", "template", "component", "artifact"];

/// What an `include` entry asks for (before deduplication).
struct Requested {
    req: IncludeRequest,
    loc: Location,
    path: Path,
}

fn parse_include_entries(
    node: &Node,
    scope_project: Option<&(String, Option<String>)>,
    path: &Path,
    d: &mut Diags,
) -> Vec<Requested> {
    let items: Vec<(Path, &Node)> = match &node.value {
        Value::Seq(s) => s
            .iter()
            .enumerate()
            .map(|(i, n)| (path.index(i), n))
            .collect(),
        _ => vec![(path.clone(), node)],
    };
    let mut out = Vec::new();
    for (p, item) in items {
        let local =
            |raw: &str, d: &mut Diags, out: &mut Vec<Requested>| match validate_include_path(raw) {
                Ok(path_ok) => out.push(Requested {
                    req: IncludeRequest {
                        project: scope_project.map(|s| s.0.clone()),
                        git_ref: scope_project.and_then(|s| s.1.clone()),
                        path: path_ok,
                    },
                    loc: item.loc,
                    path: p.clone(),
                }),
                Err(e) => d.error(&p, Some(item.loc), format!("`{raw}`: {e}")),
            };
        match &item.value {
            Value::Str(s) => local(s, d, &mut out),
            Value::Map(m) => {
                let mut unsupported = false;
                for (k, _) in m.iter() {
                    if UNSUPPORTED_INCLUDE_KINDS.contains(&k.name.as_str()) {
                        d.error(
                            &p.child(&k.name),
                            Some(k.loc),
                            format!("`include:{}` is not supported in BiGit", k.name),
                        );
                        unsupported = true;
                    } else if !["local", "project", "ref", "file"].contains(&k.name.as_str()) {
                        let msg = if ["rules", "inputs", "cache", "integrity"]
                            .contains(&k.name.as_str())
                        {
                            format!("`include:{}` is not supported in BiGit", k.name)
                        } else {
                            format!("contains unknown key `{}`", k.name)
                        };
                        d.error(&p.child(&k.name), Some(k.loc), msg);
                        unsupported = true;
                    }
                }
                if unsupported {
                    continue;
                }
                if let Some(l) = m.get("local") {
                    if m.contains("project") || m.contains("file") || m.contains("ref") {
                        d.error(
                            &p,
                            Some(item.loc),
                            "`local` cannot be combined with `project`, `ref` or `file`",
                        );
                        continue;
                    }
                    match l.as_str() {
                        Some(s) => local(s, d, &mut out),
                        None => d.error(&p.child("local"), Some(l.loc), "should be a string"),
                    }
                } else if let Some(proj) = m.get("project") {
                    let Some(proj_s) = proj.as_str() else {
                        d.error(&p.child("project"), Some(proj.loc), "should be a string");
                        continue;
                    };
                    let project = match validate_project_path(proj_s) {
                        Ok(x) => x,
                        Err(e) => {
                            d.error(&p.child("project"), Some(proj.loc), e);
                            continue;
                        }
                    };
                    let git_ref = match m.get("ref") {
                        None => None,
                        Some(r) => match r.scalar_text().map(|s| validate_ref_name(&s)) {
                            Some(Ok(r)) => Some(r),
                            Some(Err(e)) => {
                                d.error(&p.child("ref"), Some(r.loc), e);
                                continue;
                            }
                            None => {
                                d.error(&p.child("ref"), Some(r.loc), "should be a string");
                                continue;
                            }
                        },
                    };
                    let files: Vec<(Path, &Node)> = match m.get("file") {
                        None => {
                            d.error(&p, Some(item.loc), "`include:project` requires `file`");
                            continue;
                        }
                        Some(f) => match &f.value {
                            Value::Seq(s) => s
                                .iter()
                                .enumerate()
                                .map(|(i, n)| (p.child("file").index(i), n))
                                .collect(),
                            _ => vec![(p.child("file"), f)],
                        },
                    };
                    for (fp, f) in files {
                        match f.as_str().map(validate_include_path) {
                            Some(Ok(path_ok)) => out.push(Requested {
                                req: IncludeRequest {
                                    project: Some(project.clone()),
                                    git_ref: git_ref.clone(),
                                    path: path_ok,
                                },
                                loc: f.loc,
                                path: fp,
                            }),
                            Some(Err(e)) => d.error(&fp, Some(f.loc), e),
                            None => d.error(&fp, Some(f.loc), "should be a string"),
                        }
                    }
                } else {
                    d.error(
                        &p,
                        Some(item.loc),
                        "should specify `local` or `project` and `file`",
                    );
                }
            }
            _ => d.error(
                &p,
                Some(item.loc),
                "config should be a string, a hash or an array of strings and hashes",
            ),
        }
    }
    out
}

pub(crate) struct IncludeState<'r> {
    resolver: &'r dyn IncludeResolver,
    total_bytes: usize,
    count: usize,
    stack: Vec<IncludeRequest>,
    seen: HashSet<IncludeRequest>,
    pub(crate) summaries: Vec<IncludeSummary>,
}

impl<'r> IncludeState<'r> {
    pub(crate) fn new(resolver: &'r dyn IncludeResolver, main_bytes: usize) -> Self {
        IncludeState {
            resolver,
            total_bytes: main_bytes,
            count: 0,
            stack: Vec::new(),
            seen: HashSet::new(),
            summaries: Vec::new(),
        }
    }
}

/// Resolves the `include` key of `root` (recursively) and returns the merged document.
/// Included files are deep-merged in order; the including file wins.
pub(crate) fn expand_includes(
    mut root: Node,
    scope: Option<&(String, Option<String>)>,
    from: Option<&str>,
    st: &mut IncludeState<'_>,
    d: &mut Diags,
) -> Node {
    let Value::Map(map) = &mut root.value else {
        return root;
    };
    let Some(include) = map.remove("include") else {
        return root;
    };
    let requests = parse_include_entries(&include, scope, &Path::key("include"), d);
    let mut merged = Node::new(Value::Map(Map::new()), root.loc);
    for r in requests {
        if st.stack.contains(&r.req) {
            d.error(
                &r.path,
                Some(r.loc),
                format!(
                    "include `{}` is included recursively (include cycle)",
                    r.req.display()
                ),
            );
            continue;
        }
        if !st.seen.insert(r.req.clone()) {
            continue;
        }
        st.count += 1;
        if st.count > MAX_INCLUDES {
            d.error(
                &r.path,
                Some(r.loc),
                format!("too many includes (maximum is {MAX_INCLUDES})"),
            );
            return root;
        }
        if st.stack.len() + 1 > MAX_INCLUDE_DEPTH {
            d.error(
                &r.path,
                Some(r.loc),
                format!("includes are nested too deeply (maximum is {MAX_INCLUDE_DEPTH})"),
            );
            continue;
        }
        let content = match st.resolver.load(&r.req) {
            Ok(c) => c,
            Err(IncludeError::NotFound) => {
                let msg = match &r.req.project {
                    None => format!("local file `{}` does not exist", r.req.path),
                    Some(p) => format!(
                        "project `{p}` file `{}` not found or access denied",
                        r.req.path
                    ),
                };
                d.error(&r.path, Some(r.loc), msg);
                continue;
            }
            Err(IncludeError::Other(e)) => {
                d.error(&r.path, Some(r.loc), format!("`{}`: {e}", r.req.display()));
                continue;
            }
        };
        st.total_bytes = st.total_bytes.saturating_add(content.len());
        if st.total_bytes > MAX_CONFIG_BYTES {
            d.error(
                &r.path,
                Some(r.loc),
                format!(
                    "the configuration is too large after includes (maximum is {MAX_CONFIG_BYTES} bytes)"
                ),
            );
            return root;
        }
        let display = r.req.display();
        st.summaries.push(IncludeSummary {
            kind: if r.req.project.is_some() {
                "project"
            } else {
                "local"
            }
            .into(),
            location: display.clone(),
            request: r.req.clone(),
            included_from: from.map(str::to_owned),
        });
        let file = d.add_file(display.clone());
        let loaded = match yaml::load(&content, file) {
            Ok(l) => l,
            Err(e) => {
                d.error(
                    &r.path,
                    e.loc.or(Some(r.loc)),
                    format!("`{display}`: {}", e.message),
                );
                continue;
            }
        };
        for k in loaded.duplicate_keys {
            d.warning(
                &Path::root(),
                Some(k.loc),
                format!(
                    "key `{}` is defined more than once; the last value is used",
                    k.name
                ),
            );
        }
        let Some(child) = loaded.root else {
            continue;
        };
        if child.as_map().is_none() {
            d.error(
                &r.path,
                Some(child.loc),
                format!("`{display}` must contain a hash"),
            );
            continue;
        }
        let child_scope = r.req.project.clone().map(|p| (p, r.req.git_ref.clone()));
        st.stack.push(r.req.clone());
        let child = expand_includes(child, child_scope.as_ref(), Some(&display), st, d);
        st.stack.pop();
        deep_merge(&mut merged, child);
    }
    deep_merge(&mut merged, root);
    merged
}

/// Resolves `extends` on every top-level entry (GitLab semantics: parents deep-merged in
/// order, then the entry itself on top; hashes merge, arrays replace).
pub(crate) fn resolve_extends(root: &mut Map, d: &mut Diags) {
    let keys: Vec<String> = root
        .iter()
        .filter(|(_, v)| v.as_map().is_some_and(|m| m.contains("extends")))
        .map(|(k, _)| k.name.clone())
        .collect();
    if keys.is_empty() {
        return;
    }
    let mut resolved: HashMap<String, Option<(Node, usize)>> = HashMap::new();
    // `extends` copies its bases, so a large base extended by many jobs could multiply the
    // document; the extended entries share the YAML node budget.
    let mut total = 0usize;
    for k in &keys {
        let mut chain = Vec::new();
        if let Some((node, _)) = resolve_one(root, k, &mut chain, &mut resolved, d) {
            total += node.size(MAX_YAML_NODES);
            if total > MAX_YAML_NODES {
                d.error(
                    &Path::root(),
                    None,
                    format!(
                        "the configuration is too large after `extends` (more than {MAX_YAML_NODES} nodes)"
                    ),
                );
                return;
            }
        }
    }
    for k in keys {
        if let Some(Some((node, _))) = resolved.remove(&k) {
            let loc = root
                .get_entry(&k)
                .map(|(key, _)| key.loc)
                .unwrap_or_default();
            root.insert(Key { name: k, loc }, node);
        }
    }
}

fn extends_list(node: &Node, path: &Path, d: &mut Diags) -> Option<Vec<String>> {
    let ext = node.as_map()?.get("extends")?;
    match &ext.value {
        Value::Str(s) => Some(vec![s.clone()]),
        Value::Seq(items) => {
            let mut out = Vec::new();
            for (i, it) in items.iter().enumerate() {
                match it.as_str() {
                    Some(s) => out.push(s.to_owned()),
                    None => {
                        d.error(
                            &path.child("extends").index(i),
                            Some(it.loc),
                            "should be a string",
                        );
                        return None;
                    }
                }
            }
            Some(out)
        }
        _ => {
            d.error(
                &path.child("extends"),
                Some(ext.loc),
                "should be a string or an array of strings",
            );
            None
        }
    }
}

fn job_path(key: &str) -> Path {
    if ["default", "workflow", "variables", "stages"].contains(&key) {
        Path::key(key)
    } else {
        Path::job(key)
    }
}

/// Returns the fully extended node for `key`, or `None` on error.
fn resolve_one(
    root: &Map,
    key: &str,
    chain: &mut Vec<String>,
    resolved: &mut HashMap<String, Option<(Node, usize)>>,
    d: &mut Diags,
) -> Option<(Node, usize)> {
    if let Some(r) = resolved.get(key) {
        return r.clone();
    }
    let path = job_path(key);
    let node = root.get(key)?;
    let loc = root.get_entry(key).map(|(k, _)| k.loc);
    let Some(parents) = extends_list(node, &path, d) else {
        // Not extensible (or invalid `extends`): use as is.
        let ok = !node.as_map().is_some_and(|m| m.contains("extends"));
        let r = ok.then(|| (node.clone(), 0));
        resolved.insert(key.to_owned(), r.clone());
        return r;
    };
    if chain.iter().any(|c| c == key) {
        d.error(&path, loc, "circular dependency detected in `extends`");
        resolved.insert(key.to_owned(), None);
        return None;
    }
    if chain.len() > MAX_EXTENDS_DEPTH {
        d.error(
            &path,
            loc,
            format!("nesting too deep in `extends` (maximum is {MAX_EXTENDS_DEPTH} levels)"),
        );
        resolved.insert(key.to_owned(), None);
        return None;
    }
    let unknown: Vec<&str> = parents
        .iter()
        .filter(|p| !root.contains(p))
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        d.error(
            &path,
            loc,
            format!("unknown keys in `extends` ({})", unknown.join(", ")),
        );
        resolved.insert(key.to_owned(), None);
        return None;
    }
    let invalid: Vec<&str> = parents
        .iter()
        .filter(|p| root.get(p).is_some_and(|n| n.as_map().is_none()))
        .map(String::as_str)
        .collect();
    if !invalid.is_empty() {
        d.error(
            &path,
            loc,
            format!("invalid base hashes in `extends` ({})", invalid.join(", ")),
        );
        resolved.insert(key.to_owned(), None);
        return None;
    }
    chain.push(key.to_owned());
    let mut merged = Node::new(Value::Map(Map::new()), node.loc);
    let mut failed = false;
    let mut height = 0;
    for p in &parents {
        match resolve_one(root, p, chain, resolved, d) {
            Some((base, h)) => {
                height = height.max(h + 1);
                deep_merge(&mut merged, base);
            }
            None => failed = true,
        }
    }
    chain.pop();
    if failed {
        // The parent's own error explains the problem.
        resolved.insert(key.to_owned(), None);
        return None;
    }
    deep_merge(&mut merged, node.clone());
    if height > MAX_EXTENDS_DEPTH {
        d.error(
            &path,
            loc,
            format!("nesting too deep in `extends` (maximum is {MAX_EXTENDS_DEPTH} levels)"),
        );
        resolved.insert(key.to_owned(), None);
        return None;
    }
    resolved.insert(key.to_owned(), Some((merged.clone(), height)));
    Some((merged, height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn include_paths() {
        assert_eq!(validate_include_path("/ci/a.yml").unwrap(), "ci/a.yml");
        assert_eq!(validate_include_path("./ci/./a.yaml").unwrap(), "ci/a.yaml");
        for bad in [
            "",
            "/",
            "../a.yml",
            "ci/../../a.yml",
            "ci//a.yml",
            "//a.yml",
            "ci\\a.yml",
            "a\0.yml",
            "C:/a.yml",
            "ci/*.yml",
            "https://x/a.yml",
            "a.txt",
        ] {
            assert!(validate_include_path(bad).is_err(), "{bad:?}");
        }
        assert!(validate_include_path(&format!("{}.yml", "a/".repeat(600))).is_err());
    }

    #[test]
    fn project_and_ref() {
        assert_eq!(
            validate_project_path("group/sub/proj").unwrap(),
            "group/sub/proj"
        );
        assert!(validate_project_path("group/../x").is_err());
        assert!(validate_project_path("group/a b").is_err());
        assert!(validate_ref_name("main").is_ok());
        assert!(validate_ref_name("release/1.0").is_ok());
        for bad in ["", "a..b", "-x", "a b", "a~1", "a:b", "x.lock", "a//b", "@"] {
            assert!(validate_ref_name(bad).is_err(), "{bad:?}");
        }
    }
}
