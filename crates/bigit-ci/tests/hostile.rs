//! Hostile inputs and seeded-random stress tests (the stable-toolchain stand-in for the
//! cargo-fuzz targets in `crates/bigit-ci/fuzz`). Every case must finish quickly, never
//! panic and respect the limits.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use bigit_ci::expr::Expression;
use bigit_ci::glob::Glob;
use bigit_ci::limits::{MAX_CONFIG_BYTES, MAX_EXPANDED_BYTES, MAX_JOBS};
use bigit_ci::vars::{VariableSet, expand};
use bigit_ci::{Config, NoIncludes, ParseOptions, Variable, lint};

/// xorshift64*: deterministic, dependency-free.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

#[track_caller]
fn quick<T>(limit_ms: u64, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    let took = start.elapsed();
    // Debug builds are slow; the bound only catches super-linear blow-ups.
    assert!(took < Duration::from_millis(limit_ms), "took {took:?}");
    out
}

fn load(src: &str) -> Result<Config, bigit_ci::ConfigErrors> {
    Config::load(src, &NoIncludes, &ParseOptions::default())
}

#[test]
fn billion_laughs_is_rejected() {
    let mut src = String::from("a0: &a0 [x, x, x, x, x, x, x, x, x, x]\n");
    for i in 1..12 {
        let refs = vec![format!("*a{}", i - 1); 10].join(", ");
        src.push_str(&format!("a{i}: &a{i} [{refs}]\n"));
    }
    src.push_str("j: {script: x}\n");
    let e = quick(5_000, || load(&src)).unwrap_err();
    assert!(
        e.errors[0]
            .message
            .contains("too large after expanding aliases"),
        "{e}"
    );
}

#[test]
fn extends_amplification_is_rejected() {
    let lines: Vec<String> = (0..3000).map(|i| format!("    - echo {i}")).collect();
    let mut src = format!(
        ".base:\n  variables:\n{}\n",
        (0..3000)
            .map(|i| format!("    V{i}: x"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    src.push_str(&format!("  after_script:\n{}\n", lines.join("\n")));
    for i in 0..400 {
        src.push_str(&format!("j{i}: {{extends: .base, script: x}}\n"));
    }
    let e = quick(20_000, || load(&src)).unwrap_err();
    assert!(
        e.errors
            .iter()
            .any(|d| d.message.contains("too large after `extends`")),
        "{e}"
    );
}

#[test]
fn oversized_and_deep_documents() {
    let big = format!("j: {{script: [\"{}\"]}}\n", "a".repeat(MAX_CONFIG_BYTES));
    let e = quick(2_000, || load(&big)).unwrap_err();
    assert!(e.errors[0].message.contains("too large"), "{e}");

    let deep = format!(
        "j: {{script: x, variables: {}a: b{}}}\n",
        "{x: ".repeat(150),
        "}".repeat(150)
    );
    assert!(quick(2_000, || load(&deep)).is_err());
    let deep_block: String = (0..300)
        .map(|i| format!("{}k{i}:\n", "  ".repeat(i)))
        .collect();
    assert!(quick(5_000, || load(&deep_block)).is_err());
}

#[test]
fn too_many_jobs() {
    let src: String = (0..=MAX_JOBS)
        .map(|i| format!("j{i}: {{script: x}}\n"))
        .collect();
    let e = quick(10_000, || load(&src)).unwrap_err();
    assert!(
        e.errors.iter().any(|d| d.message.contains("too many jobs")),
        "{e}"
    );
    let src: String = (0..20)
        .map(|i| format!("j{i}: {{script: x, parallel: 50}}\n"))
        .collect();
    let e = quick(10_000, || load(&src)).unwrap_err();
    assert!(
        e.errors.iter().any(|d| d.message.contains("too many jobs")),
        "{e}"
    );
}

#[test]
fn pathological_regexes_and_globs() {
    let vars: HashMap<String, String> = [("A".to_owned(), "a".repeat(100_000))].into();
    // classic catastrophic-backtracking patterns are linear with the regex crate
    for re in ["/(a+)+$/", "/(a|a)*b/", "/(a*)*b/", "/^(a|aa)+$/"] {
        let e = Expression::parse(&format!("$A =~ {re}")).unwrap();
        quick(5_000, || e.evaluate(&vars));
    }
    let paths: Vec<String> = (0..2000)
        .map(|i| format!("{}/f{i}.rs", "a/".repeat(20)))
        .collect();
    let g = Glob::new("**/**/**/**/**/**/*a*a*a*a*a*a*.rs").unwrap();
    quick(10_000, || paths.iter().filter(|p| g.is_match(p)).count());
    assert!(Glob::new(&format!("{}a{}", "{a,".repeat(20), "}".repeat(20))).is_err());
    assert!(Glob::new(&"*".repeat(5000)).is_err());
}

#[test]
fn expansion_is_bounded() {
    let mut set = VariableSet::new();
    set.insert(Variable::new("A", "$A$A$A$A$A$A$A$A"));
    set.insert(Variable::new("BIG", "x".repeat(MAX_EXPANDED_BYTES / 2 + 1)));
    let out = quick(2_000, || expand("$A $A", &set));
    // A's effective value is its raw value expanded once (8 x 8 references), no deeper
    let once = "$A".repeat(64);
    assert_eq!(out, format!("{once} {once}"), "one level only");
    let out = quick(2_000, || expand("$BIG$BIG$BIG", &set));
    assert!(
        out.len() <= MAX_EXPANDED_BYTES,
        "expansion exceeded the cap"
    );
}

const KEYWORDS: &[&str] = &[
    "script",
    "stage",
    "image",
    "services",
    "variables",
    "rules",
    "needs",
    "when",
    "extends",
    "parallel",
    "matrix",
    "cache",
    "artifacts",
    "retry",
    "timeout",
    "tags",
    "only",
    "except",
    "include",
    "default",
    "workflow",
    "stages",
    "if",
    "changes",
    "exists",
    "allow_failure",
    "start_in",
    "dependencies",
    "environment",
    "resource_group",
    "interruptible",
    "coverage",
    "before_script",
    "after_script",
    "key",
    "paths",
    "files",
    "job",
    "optional",
    "name",
];
const SCALARS: &[&str] = &[
    "x",
    "\"\"",
    "null",
    "true",
    "1",
    "-1",
    "1.5",
    "manual",
    "delayed",
    "always",
    "never",
    "$CI_COMMIT_BRANCH == \"main\"",
    "/re/i",
    ".base",
    "build",
    "1h",
    "\"$A =~ /a(/\"",
    "\"**/*.rs\"",
    "../x.yml",
    "~",
    "&a x",
    "*a",
    "!reference [a]",
    "<<",
];
const PUNCT: &[&str] = &[
    "\n", "\n  ", "\n    ", ": ", "- ", "[", "]", "{", "}", ", ", " ", "#c", "'", "\"",
];

fn random_yaml(rng: &mut Rng) -> String {
    let mut s = String::new();
    let n = 5 + rng.below(80);
    for _ in 0..n {
        match rng.below(3) {
            0 => s.push_str(rng.pick(KEYWORDS)),
            1 => s.push_str(rng.pick(SCALARS)),
            _ => s.push_str(rng.pick(PUNCT)),
        }
    }
    s
}

/// A structured but random config: valid shape, random choices.
fn random_config(rng: &mut Rng) -> String {
    let mut s = String::from("stages: [a, b, c]\n");
    if rng.below(2) == 0 {
        s.push_str("workflow:\n  rules:\n    - if: $CI_COMMIT_BRANCH\n    - when: never\n");
    }
    let jobs = 1 + rng.below(8);
    for j in 0..jobs {
        s.push_str(&format!(
            "j{j}:\n  stage: {}\n  script: [x]\n",
            rng.pick(&["a", "b", "c"])
        ));
        if rng.below(3) == 0 && j > 0 {
            s.push_str(&format!("  needs: [j{}]\n", rng.below(j)));
        }
        if rng.below(3) == 0 {
            s.push_str(&format!(
                "  rules:\n    - if: {}\n      when: {}\n",
                rng.pick(&[
                    "$A",
                    "$CI_COMMIT_BRANCH == \"main\"",
                    "$X =~ /x/",
                    "$A && $B || $C"
                ]),
                rng.pick(&["on_success", "manual", "always", "never", "on_failure"])
            ));
        }
        if rng.below(4) == 0 {
            s.push_str(&format!("  parallel: {}\n", 2 + rng.below(4)));
        }
        if rng.below(4) == 0 {
            s.push_str(&format!(
                "  when: {}\n",
                rng.pick(&["manual", "always", "on_failure"])
            ));
        }
    }
    s
}

#[test]
fn random_yaml_never_panics() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..3000 {
        let src = random_yaml(&mut rng);
        let r = lint(&src, &NoIncludes, &ParseOptions::default());
        assert_eq!(r.valid, r.errors.is_empty());
    }
}

#[test]
fn random_configs_plan_and_process() {
    use bigit_ci::predefined::{
        CommitInfo, GitStrategy, PipelineInfo, PipelineSource, ProjectInfo, RefKind,
        SubmoduleStrategy,
    };
    use bigit_ci::process::{JobState, play_job, process};
    use bigit_ci::{PipelineContext, PlanOutcome, StaticRepo, Status, plan};

    let info = PipelineInfo {
        server_url: "https://h".into(),
        registry_host: "r".into(),
        project: ProjectInfo {
            id: 1,
            name: "p".into(),
            path: "g/p".into(),
            default_branch: Some("main".into()),
        },
        project_dir: "/builds/g/p".into(),
        pipeline_id: Some(1),
        pipeline_iid: Some(1),
        source: PipelineSource::Push,
        ref_name: "main".into(),
        ref_kind: RefKind::Branch,
        ref_protected: true,
        commit: CommitInfo {
            sha: "0".repeat(40),
            before_sha: None,
            message: "m".into(),
            author: "a".into(),
            timestamp: "t".into(),
        },
        merge_request: None,
        git_depth: 20,
        git_strategy: GitStrategy::Fetch,
        git_submodule_strategy: SubmoduleStrategy::None,
    };
    let repo = StaticRepo::default();
    let mut rng = Rng(42);
    let mut created = 0;
    for _ in 0..500 {
        let src = random_config(&mut rng);
        let Ok(cfg) = load(&src) else { continue };
        let vars = [Variable::new("A", "1"), Variable::new("X", "xyz")];
        let ctx = PipelineContext {
            info: &info,
            instance_variables: &[],
            group_variables: &[],
            project_variables: &vars,
            pipeline_variables: &[],
            repo: &repo,
        };
        let PlanOutcome::Created(p) = plan(&cfg, &ctx) else {
            continue;
        };
        created += 1;
        // drive the pipeline to completion with random job results
        let mut jobs: Vec<JobState> = p
            .jobs
            .iter()
            .enumerate()
            .map(|(i, j)| JobState::from_planned(i as i64, j, Status::Created))
            .collect();
        for _round in 0..200 {
            let r = process(&jobs);
            for t in &r.transitions {
                jobs.iter_mut().find(|j| j.id == t.id).unwrap().status = t.to;
            }
            let runnable: Vec<usize> = (0..jobs.len())
                .filter(|&i| matches!(jobs[i].status, Status::Pending | Status::Scheduled))
                .collect();
            if runnable.is_empty() {
                // nothing to run: play blocking manual jobs (a person clicks "play")
                let manual: Vec<i64> = jobs
                    .iter()
                    .filter(|j| j.status == Status::Manual)
                    .map(|j| j.id)
                    .collect();
                if r.pipeline.is_completed() || manual.is_empty() {
                    assert!(
                        r.pipeline.is_completed(),
                        "pipeline stuck at {:?}: {jobs:?}\n{src}",
                        r.pipeline
                    );
                    break;
                }
                for id in manual {
                    let e = play_job(&jobs, id).unwrap();
                    jobs.iter_mut().find(|j| j.id == id).unwrap().status = e.transition.to;
                }
                continue;
            }
            for i in runnable {
                jobs[i].status = if rng.below(4) == 0 {
                    Status::Failed
                } else {
                    Status::Success
                };
            }
        }
        let r = process(&jobs);
        assert!(r.pipeline.is_completed(), "{:?}\n{src}", r.pipeline);
        assert!(
            !jobs.iter().any(|j| j.status == Status::Created),
            "created jobs left\n{src}"
        );
    }
    assert!(
        created > 50,
        "the generator produced too few pipelines ({created})"
    );
}

#[test]
fn random_expressions_never_panic() {
    const TOKENS: &[&str] = &[
        "$A", "$B", "$UNDEF", "\"a\"", "'b'", "null", "==", "!=", "=~", "!~", "&&", "||", "(", ")",
        "/a.*/", "/[/", "/x/i", " ", "\"", "$", "/", "!", "=",
    ];
    let vars: HashMap<String, String> = [
        ("A".to_owned(), "abc".to_owned()),
        ("B".to_owned(), "/a/".to_owned()),
    ]
    .into();
    let mut rng = Rng(7);
    for _ in 0..20_000 {
        let n = 1 + rng.below(12);
        let src: String = (0..n)
            .map(|_| rng.pick(TOKENS))
            .collect::<Vec<_>>()
            .join(" ");
        if let Ok(e) = Expression::parse(&src) {
            e.evaluate(&vars);
        }
    }
    // unbalanced and deeply nested parentheses
    assert!(Expression::parse(&"(".repeat(10_000)).is_err());
    assert!(Expression::parse(&format!("{}$A{}", "(".repeat(40), ")".repeat(40))).is_err());
}

#[test]
fn random_globs_never_panic() {
    const PARTS: &[&str] = &[
        "*",
        "**",
        "/",
        "a",
        "?",
        "[",
        "]",
        "[!a]",
        "{",
        "}",
        ",",
        ".",
        "\\",
        "-",
        "[a-",
        "{a,{b,c}}",
    ];
    let paths = ["a", "a/b", ".a/b.c", "a/b/c/d.rs", "{", "[", "x/.y/z"];
    let mut rng = Rng(99);
    for _ in 0..20_000 {
        let n = 1 + rng.below(10);
        let p: String = (0..n).map(|_| rng.pick(PARTS)).collect();
        if let Ok(g) = Glob::new(&p) {
            for path in paths {
                g.is_match(path);
            }
        }
    }
}

#[test]
fn random_expansion_never_panics() {
    const PARTS: &[&str] = &[
        "$", "$$", "${", "}", "A", "B", "${A}", "$A", "x", "$9", "${}", "${A", "é", "$BIG",
    ];
    let mut set = VariableSet::new();
    set.insert(Variable::new("A", "$B"));
    set.insert(Variable::new("B", "b"));
    set.insert(Variable::new("BIG", "y".repeat(1 << 16)));
    let mut rng = Rng(3);
    for _ in 0..20_000 {
        let n = 1 + rng.below(16);
        let s: String = (0..n).map(|_| rng.pick(PARTS)).collect();
        let out = expand(&s, &set);
        assert!(out.len() <= MAX_EXPANDED_BYTES);
    }
}
