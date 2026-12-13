//! A bounded YAML loader and a small emitter.
//!
//! `saphyr-parser` produces events; this module turns them into a [`Node`] tree while
//! enforcing [`MAX_YAML_DEPTH`] and [`MAX_YAML_NODES`] (aliases count the full size of the
//! subtree they copy, which defeats "billion laughs" documents). It also implements YAML
//! merge keys (`<<: *anchor`), which GitLab users rely on even though YAML 1.2 dropped
//! them, and rejects custom tags such as `!reference` with a clear message.
//!
//! Plain scalars resolve with the YAML 1.2 core schema (`true`, `false`, `null`, `~`,
//! integers and floats). YAML 1.1 words such as `yes`, `no`, `on` and `off` stay strings.

use std::collections::HashMap;

use saphyr_parser::{Event, Parser, ScalarStyle, Span, Tag};

use crate::limits::{MAX_YAML_DEPTH, MAX_YAML_NODES};

/// A position in a source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Hash)]
pub struct Location {
    /// Index of the file (0 is the main config file; includes follow in load order).
    pub file: u16,
    /// 1-based line.
    pub line: u32,
    /// 1-based column.
    pub column: u32,
}

/// A YAML value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `null`, `~` or an empty value.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A float, kept as written so `1.10` stays `1.10` when used as a string.
    Float(String),
    /// A string.
    Str(String),
    /// A sequence.
    Seq(Vec<Node>),
    /// A mapping with string keys, in document order.
    Map(Map),
}

/// A YAML node with the position it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// The value.
    pub value: Value,
    /// Where the value starts.
    pub loc: Location,
}

/// A mapping key with its position.
#[derive(Clone, Debug, PartialEq)]
pub struct Key {
    /// The key text.
    pub name: String,
    /// Where the key starts.
    pub loc: Location,
}

/// An insertion-ordered mapping with string keys.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Map {
    entries: Vec<(Key, Node)>,
}

impl Map {
    /// An empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Looks a key up.
    pub fn get(&self, key: &str) -> Option<&Node> {
        self.entries
            .iter()
            .find(|(k, _)| k.name == key)
            .map(|(_, v)| v)
    }

    /// Looks a key up, returning the key's position too.
    pub fn get_entry(&self, key: &str) -> Option<(&Key, &Node)> {
        self.entries
            .iter()
            .find(|(k, _)| k.name == key)
            .map(|(k, v)| (k, v))
    }

    /// Whether the key is present.
    pub fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Inserts or replaces (keeping the original position in the order) a key.
    /// Returns `true` when the key already existed.
    pub fn insert(&mut self, key: Key, value: Node) -> bool {
        if let Some(slot) = self.entries.iter_mut().find(|(k, _)| k.name == key.name) {
            slot.1 = value;
            true
        } else {
            self.entries.push((key, value));
            false
        }
    }

    /// Removes a key.
    pub fn remove(&mut self, key: &str) -> Option<Node> {
        let idx = self.entries.iter().position(|(k, _)| k.name == key)?;
        Some(self.entries.remove(idx).1)
    }

    /// Iterates over entries in order.
    pub fn iter(&self) -> impl Iterator<Item = (&Key, &Node)> {
        self.entries.iter().map(|(k, v)| (k, v))
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the map is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

impl Node {
    /// Number of nodes in this tree (this one included), counting up to `cap + 1`.
    pub fn size(&self, cap: usize) -> usize {
        let mut n = 0;
        let mut stack = vec![self];
        while let Some(node) = stack.pop() {
            n += 1;
            if n > cap {
                break;
            }
            match &node.value {
                Value::Seq(items) => stack.extend(items.iter()),
                Value::Map(m) => stack.extend(m.iter().map(|(_, v)| v)),
                _ => {}
            }
        }
        n
    }

    /// Builds a node.
    pub fn new(value: Value, loc: Location) -> Self {
        Node { value, loc }
    }

    /// The mapping inside, if any.
    pub fn as_map(&self) -> Option<&Map> {
        match &self.value {
            Value::Map(m) => Some(m),
            _ => None,
        }
    }

    /// The sequence inside, if any.
    pub fn as_seq(&self) -> Option<&[Node]> {
        match &self.value {
            Value::Seq(s) => Some(s),
            _ => None,
        }
    }

    /// The string inside, if the node is a string.
    pub fn as_str(&self) -> Option<&str> {
        match &self.value {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }

    /// A scalar rendered as text (strings, numbers and booleans; not null).
    pub fn scalar_text(&self) -> Option<String> {
        match &self.value {
            Value::Str(s) => Some(s.clone()),
            Value::Int(i) => Some(i.to_string()),
            Value::Float(f) => Some(f.clone()),
            Value::Bool(b) => Some(b.to_string()),
            _ => None,
        }
    }

    /// A short name of the value's type for error messages.
    pub fn type_name(&self) -> &'static str {
        match &self.value {
            Value::Null => "null",
            Value::Bool(_) => "boolean",
            Value::Int(_) => "integer",
            Value::Float(_) => "float",
            Value::Str(_) => "string",
            Value::Seq(_) => "array",
            Value::Map(_) => "hash",
        }
    }
}

/// A fatal YAML error.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct YamlError {
    /// What went wrong.
    pub message: String,
    /// Where, when known.
    pub loc: Option<Location>,
}

fn yerr(message: impl Into<String>, loc: Option<Location>) -> YamlError {
    YamlError {
        message: message.into(),
        loc,
    }
}

enum Frame {
    Seq {
        items: Vec<Node>,
        loc: Location,
        anchor: usize,
        count: usize,
    },
    Map {
        map: Map,
        key: Option<Key>,
        merges: Vec<Node>,
        loc: Location,
        anchor: usize,
        count: usize,
        duplicates: Vec<Key>,
    },
}

/// The result of loading one document.
#[derive(Debug)]
pub struct Loaded {
    /// The document root; `None` for an empty document.
    pub root: Option<Node>,
    /// Keys defined twice in one mapping (the last value wins, as in GitLab).
    pub duplicate_keys: Vec<Key>,
}

struct Builder {
    file: u16,
    stack: Vec<Frame>,
    anchors: HashMap<usize, (Node, usize)>,
    nodes: usize,
    root: Option<Node>,
    duplicates: Vec<Key>,
}

fn loc_of(file: u16, span: &Span) -> Location {
    Location {
        file,
        line: u32::try_from(span.start.line()).unwrap_or(u32::MAX),
        column: u32::try_from(span.start.col() + 1).unwrap_or(u32::MAX),
    }
}

fn is_core_tag(tag: &Tag) -> bool {
    tag.handle == "tag:yaml.org,2002:" || tag.handle == "!!"
}

fn check_tag(tag: Option<&Tag>, loc: Location, allowed: &[&str]) -> Result<bool, YamlError> {
    let Some(tag) = tag else { return Ok(false) };
    if is_core_tag(tag) && allowed.contains(&tag.suffix.as_str()) {
        return Ok(tag.suffix == "str");
    }
    if tag.handle == "!" && tag.suffix == "reference" {
        return Err(yerr(
            "the `!reference` tag is not supported in BiGit; use `extends` or YAML anchors instead",
            Some(loc),
        ));
    }
    Err(yerr(
        format!("the YAML tag `{tag}` is not supported"),
        Some(loc),
    ))
}

/// Resolves a plain scalar with the YAML 1.2 core schema.
pub fn resolve_plain(s: &str) -> Value {
    match s {
        "" | "~" | "null" | "Null" | "NULL" => return Value::Null,
        "true" | "True" | "TRUE" => return Value::Bool(true),
        "false" | "False" | "FALSE" => return Value::Bool(false),
        ".inf" | ".Inf" | ".INF" | "+.inf" | "+.Inf" | "+.INF" | "-.inf" | "-.Inf" | "-.INF"
        | ".nan" | ".NaN" | ".NAN" => return Value::Float(s.to_owned()),
        _ => {}
    }
    if let Some(i) = parse_int(s) {
        return Value::Int(i);
    }
    if is_float(s) {
        return Value::Float(s.to_owned());
    }
    Value::Str(s.to_owned())
}

fn parse_int(s: &str) -> Option<i64> {
    if let Some(hex) = s.strip_prefix("0x") {
        if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return i64::from_str_radix(hex, 16).ok();
        }
        return None;
    }
    if let Some(oct) = s.strip_prefix("0o") {
        if !oct.is_empty() && oct.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            return i64::from_str_radix(oct, 8).ok();
        }
        return None;
    }
    let digits = s.strip_prefix(['-', '+']).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<i64>().ok()
}

fn is_float(s: &str) -> bool {
    // [-+]? ( \. [0-9]+ | [0-9]+ ( \. [0-9]* )? ) ( [eE] [-+]? [0-9]+ )?
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
        i += 1;
    }
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let int_digits = i - int_start;
    let mut frac_digits = 0;
    let mut has_dot = false;
    if i < b.len() && b[i] == b'.' {
        has_dot = true;
        i += 1;
        let f = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        frac_digits = i - f;
    }
    if int_digits == 0 && frac_digits == 0 {
        return false;
    }
    let mut has_exp = false;
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        has_exp = true;
        i += 1;
        if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
            i += 1;
        }
        let e = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == e {
            return false;
        }
    }
    i == b.len() && (has_dot || has_exp)
}

impl Builder {
    fn bump(&mut self, n: usize, loc: Location) -> Result<(), YamlError> {
        self.nodes = self.nodes.saturating_add(n);
        if self.nodes > MAX_YAML_NODES {
            return Err(yerr(
                format!(
                    "the document is too large after expanding aliases (more than {MAX_YAML_NODES} nodes)"
                ),
                Some(loc),
            ));
        }
        Ok(())
    }

    fn push_frame(&mut self, frame: Frame, loc: Location) -> Result<(), YamlError> {
        if self.stack.len() >= MAX_YAML_DEPTH {
            return Err(yerr(
                format!("the document is nested too deeply (maximum depth is {MAX_YAML_DEPTH})"),
                Some(loc),
            ));
        }
        self.stack.push(frame);
        Ok(())
    }

    /// Adds a finished node (with its subtree size) to the current container.
    fn complete(&mut self, node: Node, size: usize, anchor: usize) -> Result<(), YamlError> {
        if anchor != 0 {
            self.anchors.insert(anchor, (node.clone(), size));
        }
        match self.stack.last_mut() {
            None => {
                self.root = Some(node);
            }
            Some(Frame::Seq { items, count, .. }) => {
                items.push(node);
                *count += size;
            }
            Some(Frame::Map {
                map,
                key,
                merges,
                count,
                duplicates,
                ..
            }) => {
                *count += size;
                match key.take() {
                    None => {
                        let name = match &node.value {
                            Value::Str(s) => s.clone(),
                            Value::Int(i) => i.to_string(),
                            Value::Float(f) => f.clone(),
                            Value::Bool(b) => b.to_string(),
                            Value::Null => {
                                return Err(yerr("mapping keys must not be null", Some(node.loc)));
                            }
                            Value::Seq(_) | Value::Map(_) => {
                                return Err(yerr("mapping keys must be scalars", Some(node.loc)));
                            }
                        };
                        *key = Some(Key {
                            name,
                            loc: node.loc,
                        });
                    }
                    Some(k) if k.name == "<<" => merges.push(node),
                    Some(k) => {
                        let dup = k.clone();
                        if map.insert(k, node) {
                            duplicates.push(dup);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn end_map(&mut self) -> Result<(), YamlError> {
        let Some(Frame::Map {
            mut map,
            merges,
            loc,
            anchor,
            count,
            duplicates,
            ..
        }) = self.stack.pop()
        else {
            return Err(yerr("unbalanced mapping", None));
        };
        self.duplicates.extend(duplicates);
        let mut size = count + 1;
        for m in merges {
            let sources: Vec<Node> = match m.value {
                Value::Map(_) => vec![m],
                Value::Seq(items) => items,
                _ => {
                    return Err(yerr(
                        "the merge key `<<` expects a mapping or a list of mappings",
                        Some(m.loc),
                    ));
                }
            };
            for src in sources {
                let Value::Map(src_map) = src.value else {
                    return Err(yerr(
                        "the merge key `<<` expects a mapping or a list of mappings",
                        Some(src.loc),
                    ));
                };
                for (k, v) in src_map.entries {
                    if !map.contains(&k.name) {
                        size += 1;
                        self.bump(1, k.loc)?;
                        map.entries.push((k, v));
                    }
                }
            }
        }
        self.complete(Node::new(Value::Map(map), loc), size, anchor)
    }
}

/// Parses one YAML document into a [`Node`] tree with the limits applied.
///
/// `file` is stored in every node's [`Location`]. More than one document is rejected.
pub fn load(src: &str, file: u16) -> Result<Loaded, YamlError> {
    let mut b = Builder {
        file,
        stack: Vec::new(),
        anchors: HashMap::new(),
        nodes: 0,
        root: None,
        duplicates: Vec::new(),
    };
    let mut documents = 0usize;
    for item in Parser::new_from_str(src) {
        let (event, span) = item.map_err(|e| {
            let m = e.marker();
            yerr(
                format!("invalid YAML: {}", e.info()),
                Some(Location {
                    file,
                    line: u32::try_from(m.line()).unwrap_or(u32::MAX),
                    column: u32::try_from(m.col() + 1).unwrap_or(u32::MAX),
                }),
            )
        })?;
        let loc = loc_of(b.file, &span);
        match event {
            Event::Nothing | Event::StreamStart | Event::StreamEnd | Event::DocumentEnd => {}
            Event::DocumentStart(_) => {
                documents += 1;
                if documents > 1 {
                    return Err(yerr(
                        "only one YAML document is supported per file",
                        Some(loc),
                    ));
                }
            }
            Event::Alias(id) => {
                let Some((node, size)) = b.anchors.get(&id).cloned() else {
                    return Err(yerr(
                        "an alias refers to an anchor that is not defined yet (recursive aliases are not allowed)",
                        Some(loc),
                    ));
                };
                b.bump(size, loc)?;
                b.complete(node, size, 0)?;
            }
            Event::Scalar(text, style, anchor, tag) => {
                b.bump(1, loc)?;
                let force_str = check_tag(
                    tag.as_deref(),
                    loc,
                    &["str", "int", "float", "bool", "null"],
                )?;
                let value = if force_str || style != ScalarStyle::Plain {
                    Value::Str(text.into_owned())
                } else {
                    resolve_plain(&text)
                };
                b.complete(Node::new(value, loc), 1, anchor)?;
            }
            Event::SequenceStart(anchor, tag) => {
                b.bump(1, loc)?;
                check_tag(tag.as_deref(), loc, &["seq"])?;
                b.push_frame(
                    Frame::Seq {
                        items: Vec::new(),
                        loc,
                        anchor,
                        count: 0,
                    },
                    loc,
                )?;
            }
            Event::SequenceEnd => {
                let Some(Frame::Seq {
                    items,
                    loc,
                    anchor,
                    count,
                }) = b.stack.pop()
                else {
                    return Err(yerr("unbalanced sequence", Some(loc)));
                };
                b.complete(Node::new(Value::Seq(items), loc), count + 1, anchor)?;
            }
            Event::MappingStart(anchor, tag) => {
                b.bump(1, loc)?;
                check_tag(tag.as_deref(), loc, &["map"])?;
                b.push_frame(
                    Frame::Map {
                        map: Map::new(),
                        key: None,
                        merges: Vec::new(),
                        loc,
                        anchor,
                        count: 0,
                        duplicates: Vec::new(),
                    },
                    loc,
                )?;
            }
            Event::MappingEnd => b.end_map()?,
        }
    }
    let root = match b.root {
        Some(Node {
            value: Value::Null, ..
        }) => None,
        other => other,
    };
    Ok(Loaded {
        root,
        duplicate_keys: b.duplicates,
    })
}

/// Deep-merges `overlay` into `base` with GitLab semantics: two mappings merge key by key
/// (recursively); anything else is replaced by the overlay value (arrays are replaced, not
/// concatenated).
pub fn deep_merge(base: &mut Node, overlay: Node) {
    match (&mut base.value, overlay.value) {
        (Value::Map(b), Value::Map(o)) => {
            for (k, v) in o.entries {
                if let Some(slot) = b.entries.iter_mut().find(|(bk, _)| bk.name == k.name) {
                    deep_merge(&mut slot.1, v);
                } else {
                    b.entries.push((k, v));
                }
            }
        }
        (_, other) => {
            base.value = other;
            base.loc = overlay.loc;
        }
    }
}

/// Emits a node as block-style YAML (used for the lint's `merged_yaml`).
pub fn to_yaml(node: &Node) -> String {
    let mut out = String::new();
    match &node.value {
        Value::Map(m) if !m.is_empty() => emit_map(m, 0, &mut out),
        Value::Seq(s) if !s.is_empty() => emit_seq(s, 0, &mut out),
        _ => {
            emit_scalar(node, &mut out);
            out.push('\n');
        }
    }
    out
}

fn indent(n: usize, out: &mut String) {
    for _ in 0..n {
        out.push_str("  ");
    }
}

fn emit_map(m: &Map, depth: usize, out: &mut String) {
    for (k, v) in m.iter() {
        indent(depth, out);
        emit_str(&k.name, out);
        out.push(':');
        emit_child(v, depth, out);
    }
}

fn emit_seq(s: &[Node], depth: usize, out: &mut String) {
    for v in s {
        indent(depth, out);
        out.push('-');
        emit_child(v, depth, out);
    }
}

fn emit_child(v: &Node, depth: usize, out: &mut String) {
    match &v.value {
        Value::Map(m) if !m.is_empty() => {
            out.push('\n');
            emit_map(m, depth + 1, out);
        }
        Value::Seq(s) if !s.is_empty() => {
            out.push('\n');
            emit_seq(s, depth + 1, out);
        }
        _ => {
            out.push(' ');
            emit_scalar(v, out);
            out.push('\n');
        }
    }
}

fn emit_scalar(v: &Node, out: &mut String) {
    match &v.value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Int(i) => out.push_str(&i.to_string()),
        Value::Float(f) => out.push_str(f),
        Value::Str(s) => emit_str(s, out),
        Value::Seq(_) => out.push_str("[]"),
        Value::Map(_) => out.push_str("{}"),
    }
}

fn plain_safe(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/' | b'$'))
        && !s.starts_with('-')
        && matches!(resolve_plain(s), Value::Str(_))
}

fn emit_str(s: &str, out: &mut String) {
    if plain_safe(s) {
        out.push_str(s);
        return;
    }
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(src: &str) -> Node {
        load(src, 0).unwrap().root.unwrap()
    }

    #[test]
    fn scalars_resolve_with_core_schema() {
        let n = root("a: 1\nb: 1.10\nc: true\nd: ~\ne: yes\nf: '1'\ng: 0x1f\nh: -3\n");
        let m = n.as_map().unwrap();
        assert_eq!(m.get("a").unwrap().value, Value::Int(1));
        assert_eq!(m.get("b").unwrap().value, Value::Float("1.10".into()));
        assert_eq!(m.get("c").unwrap().value, Value::Bool(true));
        assert_eq!(m.get("d").unwrap().value, Value::Null);
        assert_eq!(m.get("e").unwrap().value, Value::Str("yes".into()));
        assert_eq!(m.get("f").unwrap().value, Value::Str("1".into()));
        assert_eq!(m.get("g").unwrap().value, Value::Int(31));
        assert_eq!(m.get("h").unwrap().value, Value::Int(-3));
    }

    #[test]
    fn locations_are_one_based() {
        let n = root("a:\n  b: x\n");
        let b = n.as_map().unwrap().get("a").unwrap().as_map().unwrap();
        let (k, v) = b.get_entry("b").unwrap();
        assert_eq!((k.loc.line, k.loc.column), (2, 3));
        assert_eq!((v.loc.line, v.loc.column), (2, 6));
    }

    #[test]
    fn merge_keys_merge_with_explicit_keys_winning() {
        let n = root(".base: &base\n  a: 1\n  b: 2\njob:\n  b: 3\n  <<: *base\n  c: 4\n");
        let job = n.as_map().unwrap().get("job").unwrap().as_map().unwrap();
        assert_eq!(job.get("a").unwrap().value, Value::Int(1));
        assert_eq!(job.get("b").unwrap().value, Value::Int(3));
        assert_eq!(job.get("c").unwrap().value, Value::Int(4));
        assert!(!job.contains("<<"));
    }

    #[test]
    fn merge_key_list_earlier_wins() {
        let n = root("x: &x {a: 1}\ny: &y {a: 2, b: 2}\nz:\n  <<: [*x, *y]\n");
        let z = n.as_map().unwrap().get("z").unwrap().as_map().unwrap();
        assert_eq!(z.get("a").unwrap().value, Value::Int(1));
        assert_eq!(z.get("b").unwrap().value, Value::Int(2));
    }

    #[test]
    fn billion_laughs_is_rejected() {
        let mut src = String::from(
            "a: &a [\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\",\"lol\"]\n",
        );
        let names = ["b", "c", "d", "e", "f", "g", "h", "i"];
        let mut prev = "a";
        for n in names {
            src.push_str(&format!(
                "{n}: &{n} [*{prev},*{prev},*{prev},*{prev},*{prev},*{prev},*{prev},*{prev},*{prev}]\n"
            ));
            prev = n;
        }
        let err = load(&src, 0).unwrap_err();
        assert!(err.message.contains("too large"), "{err}");
    }

    #[test]
    fn deep_nesting_is_rejected() {
        let src = "[".repeat(150) + &"]".repeat(150);
        assert!(load(&("[".repeat(500) + &"]".repeat(500)), 0).is_err());
        let err = load(&src, 0).unwrap_err();
        assert!(err.message.contains("nested too deeply"), "{err}");
    }

    #[test]
    fn reference_tag_is_rejected() {
        let err = load("a: !reference [.x, script]\n", 0).unwrap_err();
        assert!(err.message.contains("!reference"), "{err}");
        assert!(load("a: !!str 12\n", 0).is_ok());
        assert!(load("a: !custom x\n", 0).is_err());
    }

    #[test]
    fn multiple_documents_are_rejected() {
        assert!(load("a: 1\n---\nb: 2\n", 0).is_err());
    }

    #[test]
    fn duplicate_keys_are_reported_last_wins() {
        let l = load("a: 1\na: 2\n", 0).unwrap();
        assert_eq!(l.duplicate_keys.len(), 1);
        let m = l.root.unwrap();
        assert_eq!(m.as_map().unwrap().get("a").unwrap().value, Value::Int(2));
    }

    #[test]
    fn invalid_yaml_has_position() {
        let err = load("a: [1, 2\nb: 3\n", 0).unwrap_err();
        assert!(err.loc.is_some());
    }

    #[test]
    fn empty_document_has_no_root() {
        assert!(load("", 0).unwrap().root.is_none());
        assert!(load("# only a comment\n", 0).unwrap().root.is_none());
    }

    #[test]
    fn deep_merge_hashes_merge_arrays_replace() {
        let mut a = root("x: {a: 1, b: [1, 2], c: {d: 1}}\n");
        let b = root("x: {b: [3], c: {e: 2}}\n");
        deep_merge(&mut a, b);
        let x = a.as_map().unwrap().get("x").unwrap().as_map().unwrap();
        assert_eq!(x.get("a").unwrap().value, Value::Int(1));
        assert_eq!(x.get("b").unwrap().as_seq().unwrap().len(), 1);
        let c = x.get("c").unwrap().as_map().unwrap();
        assert!(c.contains("d") && c.contains("e"));
    }

    #[test]
    fn emitter_round_trips() {
        let src =
            "a:\n  b: [1, \"two\", true, null]\n  c: \"x: y\"\nd: []\ne: {}\nf: \"multi\\nline\"\n";
        let n = root(src);
        let out = to_yaml(&n);
        let back = root(&out);
        assert_eq!(strip(&n), strip(&back));
    }

    fn strip(n: &Node) -> String {
        format!("{:?}", n.value)
            .split("loc:")
            .map(|s| s.split_once('}').map_or(s, |(_, r)| r))
            .collect()
    }
}
