//! Hard limits enforced against untrusted CI configuration.
//!
//! Every limit is checked while parsing or planning and produces a precise error (never a
//! panic and never unbounded work). Values come from `docs/CI_SPEC.md` and
//! `docs/SECURITY.md`; where those documents are silent, GitLab's defaults are used.

/// Largest configuration in bytes, counting the main file and every included file
/// (CI_SPEC §1: 1 MB after includes).
pub const MAX_CONFIG_BYTES: usize = 1024 * 1024;

/// Most `include` entries resolved for one pipeline, nested ones included (CI_SPEC §1).
pub const MAX_INCLUDES: usize = 50;

/// Deepest chain of nested includes (GitLab: 100). `MAX_INCLUDES` usually binds first.
pub const MAX_INCLUDE_DEPTH: usize = 100;

/// Longest accepted include path or project path, in bytes.
pub const MAX_INCLUDE_PATH_BYTES: usize = 1024;

/// Deepest YAML nesting of sequences and mappings (GitLab's YAML loader uses 100).
pub const MAX_YAML_DEPTH: usize = 100;

/// Most YAML nodes after alias expansion. This is the "billion laughs" guard: every alias
/// counts the full size of the subtree it copies.
pub const MAX_YAML_NODES: usize = 250_000;

/// Most jobs, after `parallel` and `matrix` expansion (CI_SPEC §1).
pub const MAX_JOBS: usize = 500;

/// Most `extends` hops from an entry to its furthest ancestor (CI_SPEC §1: 10 levels;
/// GitLab allows 11).
pub const MAX_EXTENDS_DEPTH: usize = 10;

/// Smallest `parallel: N` (CI_SPEC §2).
pub const MIN_PARALLEL: u32 = 2;

/// Largest `parallel: N` (CI_SPEC §2).
pub const MAX_PARALLEL: u32 = 50;

/// Most jobs one `parallel: matrix` may generate (same cap as `parallel: N`).
pub const MAX_MATRIX_JOBS: usize = 50;

/// Most entries in one job's `needs` (GitLab's default `ci_max_needs`).
pub const MAX_NEEDS: usize = 50;

/// Most lines in one of `before_script`, `script` or `after_script`.
pub const MAX_SCRIPT_LINES: usize = 1000;

/// Most bytes in one of `before_script`, `script` or `after_script`.
pub const MAX_SCRIPT_BYTES: usize = 256 * 1024;

/// Deepest nesting of script arrays (GitLab: 10 levels).
pub const MAX_SCRIPT_NESTING: usize = 10;

/// Most rules in one `rules` list.
pub const MAX_RULES: usize = 100;

/// Most paths in one `rules:changes` or `rules:exists` (GitLab: 50).
pub const MAX_RULE_PATHS: usize = 50;

/// Longest `rules:if` expression in bytes.
pub const MAX_EXPRESSION_BYTES: usize = 4096;

/// Most tokens in one `rules:if` expression (GitLab's lexer allows 100).
pub const MAX_EXPRESSION_TOKENS: usize = 100;

/// Deepest parenthesis nesting in one expression.
pub const MAX_EXPRESSION_DEPTH: usize = 32;

/// Longest regular expression source in bytes (`rules:if`, `coverage`, `only`/`except`).
pub const MAX_REGEX_BYTES: usize = 4096;

/// Compiled-program size limit handed to the `regex` crate.
pub const REGEX_SIZE_LIMIT: usize = 1024 * 1024;

/// Lazy-DFA cache size limit handed to the `regex` crate.
pub const REGEX_DFA_SIZE_LIMIT: usize = 2 * 1024 * 1024;

/// Longest glob pattern in bytes (`rules:changes`, `rules:exists`).
pub const MAX_GLOB_BYTES: usize = 1024;

/// Deepest `{a,b}` brace nesting in one glob.
pub const MAX_GLOB_BRACE_DEPTH: usize = 10;

/// Most path-times-pattern comparisons for one `rules:changes` / `rules:exists` clause.
/// Like GitLab, a clause that would exceed this is treated as satisfied.
pub const MAX_GLOB_COMPARISONS: usize = 50_000;

/// Most entries in a job's `cache` list (CI_SPEC §2).
pub const MAX_CACHES: usize = 4;

/// Most files in `cache:key:files` (GitLab: 2).
pub const MAX_CACHE_KEY_FILES: usize = 2;

/// Most `tags` on one job.
pub const MAX_TAGS: usize = 50;

/// Longest job, stage, resource group or environment name in bytes (GitLab: 255).
pub const MAX_NAME_BYTES: usize = 255;

/// Longest variable key in bytes.
pub const MAX_VARIABLE_KEY_BYTES: usize = 255;

/// Largest value produced by one variable expansion. Larger results keep the original
/// value, like GitLab's expansion size guard.
pub const MAX_EXPANDED_BYTES: usize = 1024 * 1024;

/// Largest job `timeout` (GitLab: one month).
pub const MAX_TIMEOUT_SECS: u64 = 30 * 24 * 3600;

/// Largest `start_in` for delayed jobs (GitLab: one week).
pub const MAX_START_IN_SECS: u64 = 7 * 24 * 3600;

/// Largest `retry` / `retry:max` (CI_SPEC §2: 0–2).
pub const MAX_RETRY: u8 = 2;

/// Timeout of the `after_script` step in seconds (GitLab: 5 minutes).
pub const AFTER_SCRIPT_TIMEOUT_SECS: u64 = 300;

/// Shortest masked variable value (SECURITY §7).
pub const MIN_MASKED_LENGTH: usize = 8;

/// Default job timeout when neither the job nor the project sets one (GitLab: 1 hour).
pub const DEFAULT_TIMEOUT_SECS: u64 = 3600;
