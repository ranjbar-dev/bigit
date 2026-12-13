//! CI/CD variables: representation, precedence, expansion and masking rules.
//!
//! Precedence (CI_SPEC §3), lowest to highest: predefined, instance, group (root group down
//! to the closest), project, YAML global, YAML job, then schedule/trigger/manual-run
//! variables. [`assemble_job_variables`] applies it; [`VariableSet`] implements "later
//! insert wins".
//!
//! Expansion (CI_SPEC §2): `$VAR` and `${VAR}` are replaced, `$$` is a literal `$`, and
//! expansion goes **one level** deep: a variable's effective value is its raw value with
//! references replaced by the *raw* values of the referenced variables (`A=a`, `B=$A`,
//! `C=$B` gives `B=a` and `C=$A`). Raw (`expand: false`) and file variables are never
//! expanded. [`Scope`] (and the [`VariableLookup`] impls here) return effective values;
//! [`expand`] substitutes effective values into a string.

use std::borrow::Cow;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::expr::VariableLookup;
use crate::limits::{MAX_EXPANDED_BYTES, MAX_VARIABLE_KEY_BYTES, MIN_MASKED_LENGTH};

/// One CI/CD variable.
///
/// `Debug` never prints the value of masked or protected variables.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variable {
    /// The name (`[A-Za-z0-9_]+`).
    pub key: String,
    /// The value. For file variables this is the file *content*.
    pub value: String,
    /// Redact the value from job logs.
    #[serde(default)]
    pub masked: bool,
    /// Only expose on protected refs.
    #[serde(default)]
    pub protected: bool,
    /// A file-type variable: the runner writes the value to a temporary file and sets the
    /// variable to that file's path.
    #[serde(default)]
    pub file: bool,
    /// Do not expand `$` references in the value (`expand: false` in YAML).
    #[serde(default)]
    pub raw: bool,
    /// Environment scope (`*` or `None` means every environment; `*` wildcards allowed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_scope: Option<String>,
}

impl std::fmt::Debug for Variable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value: &dyn std::fmt::Debug = if self.masked || self.protected {
            &"[REDACTED]"
        } else {
            &self.value
        };
        f.debug_struct("Variable")
            .field("key", &self.key)
            .field("value", value)
            .field("masked", &self.masked)
            .field("protected", &self.protected)
            .field("file", &self.file)
            .field("raw", &self.raw)
            .field("environment_scope", &self.environment_scope)
            .finish()
    }
}

impl Variable {
    /// A plain, public variable.
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Variable {
            key: key.into(),
            value: value.into(),
            masked: false,
            protected: false,
            file: false,
            raw: false,
            environment_scope: None,
        }
    }

    /// Builder: mark as masked.
    #[must_use]
    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    /// Builder: mark as protected.
    #[must_use]
    pub fn protected(mut self) -> Self {
        self.protected = true;
        self
    }

    /// Builder: mark as a file variable.
    #[must_use]
    pub fn file(mut self) -> Self {
        self.file = true;
        self
    }

    /// Builder: mark as raw (not expanded).
    #[must_use]
    pub fn raw(mut self) -> Self {
        self.raw = true;
        self
    }

    /// Whether this variable applies to a job deploying to `environment`.
    pub fn applies_to_environment(&self, environment: Option<&str>) -> bool {
        match self.environment_scope.as_deref() {
            None | Some("*") => true,
            Some(scope) => environment.is_some_and(|env| wildcard_match(scope, env)),
        }
    }
}

/// `*`-only wildcard match (environment scopes), linear in the worst case per star.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == b'*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

/// An ordered set of variables where a later insert of the same key wins.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VariableSet {
    vars: Vec<Variable>,
    index: HashMap<String, usize>,
}

impl VariableSet {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts a variable, replacing an existing one with the same key (its position moves
    /// to the end so the order reflects precedence).
    pub fn insert(&mut self, var: Variable) {
        if let Some(&i) = self.index.get(&var.key) {
            self.vars[i] = var;
        } else {
            self.index.insert(var.key.clone(), self.vars.len());
            self.vars.push(var);
        }
    }

    /// Inserts every variable in order.
    pub fn extend<I: IntoIterator<Item = Variable>>(&mut self, vars: I) {
        for v in vars {
            self.insert(v);
        }
    }

    /// Looks a key up.
    pub fn get(&self, key: &str) -> Option<&Variable> {
        self.index.get(key).map(|&i| &self.vars[i])
    }

    /// The variables in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = &Variable> {
        self.vars.iter()
    }

    /// Number of variables.
    pub fn len(&self) -> usize {
        self.vars.len()
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.vars.is_empty()
    }

    /// Consumes the set into a list.
    pub fn into_vec(self) -> Vec<Variable> {
        self.vars
    }
}

impl FromIterator<Variable> for VariableSet {
    fn from_iter<T: IntoIterator<Item = Variable>>(iter: T) -> Self {
        let mut s = VariableSet::new();
        s.extend(iter);
        s
    }
}

/// A stack of variable sets searched from the top (last) down: a cheap way to layer a job's
/// variables over the pipeline's without copying.
#[derive(Clone, Debug, Default)]
pub struct Scope<'a> {
    layers: Vec<&'a VariableSet>,
}

impl<'a> Scope<'a> {
    /// A scope from layers, lowest precedence first.
    pub fn new(layers: Vec<&'a VariableSet>) -> Self {
        Scope { layers }
    }

    /// Adds a layer on top.
    pub fn push(&mut self, layer: &'a VariableSet) {
        self.layers.push(layer);
    }

    /// Finds the winning variable for `key`.
    pub fn get(&self, key: &str) -> Option<&'a Variable> {
        self.layers.iter().rev().find_map(|l| l.get(key))
    }

    /// The value of `key` with one level of expansion applied (unless the variable is raw
    /// or a file variable).
    pub fn expanded(&self, key: &str) -> Option<Cow<'a, str>> {
        let v = self.get(key)?;
        if v.raw || v.file || !v.value.contains('$') {
            return Some(Cow::Borrowed(v.value.as_str()));
        }
        Some(expand_with(
            &v.value,
            |k| self.get(k).map(|x| Cow::Borrowed(x.value.as_str())),
            false,
        ))
    }
}

impl VariableLookup for Scope<'_> {
    fn lookup(&self, name: &str) -> Option<Cow<'_, str>> {
        self.expanded(name)
    }
}

impl VariableLookup for VariableSet {
    fn lookup(&self, name: &str) -> Option<Cow<'_, str>> {
        Scope::new(vec![self])
            .expanded(name)
            .map(|c| Cow::Owned(c.into_owned()))
    }
}

/// Expands `$VAR`, `${VAR}` and `$$` in `input` using `lookup`. Unknown variables become
/// empty. Not recursive.
pub fn expand(input: &str, lookup: &dyn VariableLookup) -> String {
    expand_with(input, |k| lookup.lookup(k), false).into_owned()
}

/// Like [`expand`], but unknown variables are kept as written (GitLab's
/// `expand_existing`, used for `rules:changes` and `rules:exists` paths).
pub fn expand_existing(input: &str, lookup: &dyn VariableLookup) -> String {
    expand_with(input, |k| lookup.lookup(k), true).into_owned()
}

fn expand_with<'v, F>(input: &str, lookup: F, keep_unknown: bool) -> Cow<'v, str>
where
    F: Fn(&str) -> Option<Cow<'v, str>>,
{
    if !input.contains('$') {
        return Cow::Owned(input.to_owned());
    }
    let b = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        if b[i] != b'$' {
            i += 1;
            continue;
        }
        out.push_str(&input[last..i]);
        if b.get(i + 1) == Some(&b'$') {
            out.push('$');
            i += 2;
            last = i;
            continue;
        }
        let braced = b.get(i + 1) == Some(&b'{');
        let ns = if braced { i + 2 } else { i + 1 };
        let mut j = ns;
        if j < b.len() && (b[j].is_ascii_alphabetic() || b[j] == b'_') {
            j += 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_') {
                j += 1;
            }
        }
        let name_ok = j > ns && (!braced || b.get(j) == Some(&b'}'));
        if !name_ok {
            out.push('$');
            i += 1;
            last = i;
            continue;
        }
        let end = if braced { j + 1 } else { j };
        match lookup(&input[ns..j]) {
            Some(v) => out.push_str(&v),
            None if keep_unknown => out.push_str(&input[i..end]),
            None => {}
        }
        if out.len() > MAX_EXPANDED_BYTES {
            return Cow::Owned(input.to_owned());
        }
        i = end;
        last = i;
    }
    out.push_str(&input[last..]);
    Cow::Owned(out)
}

/// Why a variable key is invalid.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum KeyError {
    /// Empty key.
    #[error("variable keys must not be empty")]
    Empty,
    /// Longer than [`MAX_VARIABLE_KEY_BYTES`].
    #[error("variable keys can be at most {MAX_VARIABLE_KEY_BYTES} characters")]
    TooLong,
    /// Characters outside `[A-Za-z0-9_]`.
    #[error("variable keys can contain only letters, digits and '_'")]
    InvalidCharacters,
}

/// Validates a variable key (`[A-Za-z0-9_]{1,255}`).
pub fn validate_key(key: &str) -> Result<(), KeyError> {
    if key.is_empty() {
        return Err(KeyError::Empty);
    }
    if key.len() > MAX_VARIABLE_KEY_BYTES {
        return Err(KeyError::TooLong);
    }
    if !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(KeyError::InvalidCharacters);
    }
    Ok(())
}

/// Why a value cannot be masked.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum MaskError {
    /// Shorter than [`MIN_MASKED_LENGTH`].
    #[error("masked values must be at least {MIN_MASKED_LENGTH} characters long")]
    TooShort,
    /// Contains whitespace or a line break.
    #[error("masked values must be a single line without spaces")]
    Whitespace,
    /// Contains characters outside the allowed set for expandable values.
    #[error(
        "masked values can contain only letters, digits and @ : . ~ - _ + = / (or mark the variable as not expanded)"
    )]
    InvalidCharacters,
}

/// Validates that `value` can be masked (GitLab's rules, SECURITY §7).
///
/// Every masked value needs at least [`MIN_MASKED_LENGTH`] characters and no whitespace.
/// Values that are expanded (`raw == false`) are further limited to
/// `[A-Za-z0-9_+=/@:.~-]`, so a `$` reference can never smuggle another value past the
/// masker.
pub fn validate_masked_value(value: &str, raw: bool) -> Result<(), MaskError> {
    if value.chars().count() < MIN_MASKED_LENGTH {
        return Err(MaskError::TooShort);
    }
    if value.chars().any(char::is_whitespace) {
        return Err(MaskError::Whitespace);
    }
    if !raw
        && !value.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'_' | b'+' | b'=' | b'/' | b'@' | b':' | b'.' | b'~' | b'-'
                )
        })
    {
        return Err(MaskError::InvalidCharacters);
    }
    Ok(())
}

/// The variable layers of one job, assembled at dispatch time.
#[derive(Clone, Debug, Default)]
pub struct JobVariableLayers<'a> {
    /// Predefined variables (pipeline, job and runtime; see [`crate::predefined`]).
    pub predefined: &'a [Variable],
    /// Instance-level variables.
    pub instance: &'a [Variable],
    /// Group-level variables, root group first, closest group last.
    pub groups: &'a [Variable],
    /// Project-level variables.
    pub project: &'a [Variable],
    /// YAML variables of the job as planned (global, workflow, job, matrix and rule
    /// variables, already merged in that order: [`crate::plan::PlannedJob::variables`]).
    pub yaml: &'a [Variable],
    /// Schedule, trigger or manual-run variables.
    pub pipeline: &'a [Variable],
    /// Whether the pipeline's ref is protected (protected variables are dropped otherwise).
    pub ref_protected: bool,
    /// The job's environment name, for `environment_scope` filtering.
    pub environment: Option<&'a str>,
}

/// Applies CI_SPEC §3 precedence and filtering and returns the job's final variables
/// (lowest precedence first, one entry per key).
///
/// Protected variables are dropped on unprotected refs; scoped variables are dropped when
/// their environment scope does not match the job's environment.
pub fn assemble_job_variables(layers: &JobVariableLayers<'_>) -> Vec<Variable> {
    let mut set = VariableSet::new();
    let keep = |v: &&Variable| {
        (!v.protected || layers.ref_protected) && v.applies_to_environment(layers.environment)
    };
    for group in [
        layers.predefined,
        layers.instance,
        layers.groups,
        layers.project,
        layers.yaml,
        layers.pipeline,
    ] {
        set.extend(group.iter().filter(keep).cloned());
    }
    set.into_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(pairs: &[(&str, &str)]) -> VariableSet {
        pairs.iter().map(|(k, v)| Variable::new(*k, *v)).collect()
    }

    #[test]
    fn expansion_table() {
        let s = set(&[("A", "a"), ("B", "$A-b"), ("EMPTY", "")]);
        let cases: &[(&str, &str, &str)] = &[
            ("plain", "plain", "plain"),
            ("$A", "a", "a"),
            ("${A}", "a", "a"),
            ("x$A/y", "xa/y", "xa/y"),
            ("$Ax", "", "$Ax"),
            ("${A}x", "ax", "ax"),
            ("$$A", "$A", "$A"),
            ("$$$A", "$a", "$a"),
            ("$", "$", "$"),
            ("$1", "$1", "$1"),
            ("${", "${", "${"),
            ("${A", "${A", "${A"),
            ("$UNKNOWN", "", "$UNKNOWN"),
            ("${UNKNOWN}", "", "${UNKNOWN}"),
            ("$EMPTY|", "|", "|"),
            // One level: B's value is expanded once; references inside it are not.
            ("$B", "a-b", "a-b"),
            ("ünï$A", "ünïa", "ünïa"),
        ];
        for (input, want, want_existing) in cases {
            assert_eq!(expand(input, &s), *want, "expand {input}");
            assert_eq!(
                expand_existing(input, &s),
                *want_existing,
                "existing {input}"
            );
        }
    }

    #[test]
    fn scope_expands_one_level() {
        let base = set(&[("A", "a"), ("B", "$A-b"), ("C", "$B-c")]);
        let mut raw = VariableSet::new();
        raw.insert(Variable::new("R", "$A").raw());
        let scope = Scope::new(vec![&base, &raw]);
        assert_eq!(scope.expanded("B").as_deref(), Some("a-b"));
        assert_eq!(scope.expanded("C").as_deref(), Some("$A-b-c"));
        assert_eq!(scope.expanded("R").as_deref(), Some("$A"));
        assert_eq!(scope.expanded("X"), None);
    }

    #[test]
    fn scope_top_layer_wins() {
        let low = set(&[("A", "low"), ("L", "1")]);
        let high = set(&[("A", "high")]);
        let scope = Scope::new(vec![&low, &high]);
        assert_eq!(scope.get("A").unwrap().value, "high");
        assert_eq!(scope.get("L").unwrap().value, "1");
    }

    #[test]
    fn expansion_size_is_capped() {
        let big = "x".repeat(MAX_EXPANDED_BYTES / 2 + 1);
        let s = set(&[("A", &big)]);
        let input = "$A$A$A";
        assert_eq!(expand(input, &s), input);
    }

    #[test]
    fn precedence_follows_spec() {
        let predefined = [
            Variable::new("V", "predefined"),
            Variable::new("CI", "true"),
        ];
        let instance = [Variable::new("V", "instance"), Variable::new("I", "i")];
        let groups = [
            Variable::new("V", "root-group"),
            Variable::new("V", "sub-group"),
        ];
        let project = [Variable::new("V", "project")];
        let yaml = [Variable::new("V", "yaml")];
        let pipeline = [Variable::new("V", "manual")];
        let mut l = JobVariableLayers {
            predefined: &predefined,
            instance: &instance,
            groups: &groups,
            project: &project,
            yaml: &yaml,
            pipeline: &pipeline,
            ref_protected: false,
            environment: None,
        };
        let get = |vars: &[Variable]| vars.iter().find(|v| v.key == "V").unwrap().value.clone();
        assert_eq!(get(&assemble_job_variables(&l)), "manual");
        l.pipeline = &[];
        assert_eq!(get(&assemble_job_variables(&l)), "yaml");
        l.yaml = &[];
        assert_eq!(get(&assemble_job_variables(&l)), "project");
        l.project = &[];
        assert_eq!(get(&assemble_job_variables(&l)), "sub-group");
        l.groups = &[];
        assert_eq!(get(&assemble_job_variables(&l)), "instance");
        l.instance = &[];
        assert_eq!(get(&assemble_job_variables(&l)), "predefined");
    }

    #[test]
    fn protected_and_environment_filtering() {
        let project = [
            Variable::new("SECRET", "s3cr3t-value").protected(),
            Variable::new("PROD", "1").env("production"),
            Variable::new("REVIEW", "1").env("review/*"),
        ];
        let mut l = JobVariableLayers {
            project: &project,
            ..Default::default()
        };
        let keys = |l: &JobVariableLayers<'_>| {
            assemble_job_variables(l)
                .into_iter()
                .map(|v| v.key)
                .collect::<Vec<_>>()
        };
        assert!(keys(&l).is_empty());
        l.ref_protected = true;
        l.environment = Some("review/feature-1");
        assert_eq!(keys(&l), vec!["SECRET", "REVIEW"]);
        l.environment = Some("production");
        assert_eq!(keys(&l), vec!["SECRET", "PROD"]);
    }

    impl Variable {
        fn env(mut self, scope: &str) -> Self {
            self.environment_scope = Some(scope.to_owned());
            self
        }
    }

    #[test]
    fn masked_values() {
        assert_eq!(
            validate_masked_value("short", false),
            Err(MaskError::TooShort)
        );
        assert_eq!(
            validate_masked_value("has space in", false),
            Err(MaskError::Whitespace)
        );
        assert_eq!(
            validate_masked_value("line1\nline2", true),
            Err(MaskError::Whitespace)
        );
        assert_eq!(
            validate_masked_value("dollar$sign", false),
            Err(MaskError::InvalidCharacters)
        );
        assert_eq!(validate_masked_value("dollar$sign", true), Ok(()));
        assert_eq!(validate_masked_value("abc:DEF/123+=@.~-_", false), Ok(()));
    }

    #[test]
    fn keys() {
        assert_eq!(validate_key("A_1"), Ok(()));
        assert_eq!(validate_key(""), Err(KeyError::Empty));
        assert_eq!(validate_key("A-B"), Err(KeyError::InvalidCharacters));
        assert_eq!(validate_key(&"A".repeat(256)), Err(KeyError::TooLong));
    }

    #[test]
    fn debug_redacts_secrets() {
        let v = Variable::new("TOKEN", "super-secret-value").masked();
        assert!(!format!("{v:?}").contains("super-secret-value"));
        let p = Variable::new("TOKEN", "super-secret-value").protected();
        assert!(!format!("{p:?}").contains("super-secret-value"));
    }

    #[test]
    fn wildcards() {
        assert!(wildcard_match("review/*", "review/a"));
        assert!(wildcard_match("*", ""));
        assert!(wildcard_match("a*b*c", "aXbYc"));
        assert!(!wildcard_match("a*b", "aXc"));
        assert!(wildcard_match("prod", "prod"));
        assert!(!wildcard_match("prod", "production"));
    }
}
