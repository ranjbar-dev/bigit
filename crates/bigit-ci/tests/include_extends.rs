//! `include` resolution and `extends` merging.

use std::cell::RefCell;
use std::collections::HashMap;

use bigit_ci::include::{IncludeError, IncludeRequest, IncludeResolver};
use bigit_ci::limits::{MAX_CONFIG_BYTES, MAX_INCLUDES};
use bigit_ci::{Config, ConfigErrors, ParseOptions};

fn files(entries: &[(&str, &str)]) -> HashMap<String, String> {
    entries
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

fn load_with(src: &str, files: &HashMap<String, String>) -> Result<Config, ConfigErrors> {
    Config::load(src, files, &ParseOptions::default())
}

#[track_caller]
fn errors(r: Result<Config, ConfigErrors>) -> Vec<String> {
    match r {
        Ok(_) => panic!("expected errors"),
        Err(e) => e.errors.into_iter().map(|d| d.to_string()).collect(),
    }
}

fn has(errs: &[String], needle: &str) -> bool {
    errs.iter().any(|e| e.contains(needle))
}

/// Records every request so tests can check what reached the resolver.
struct Recording {
    files: HashMap<String, String>,
    seen: RefCell<Vec<IncludeRequest>>,
}

impl IncludeResolver for Recording {
    fn load(&self, request: &IncludeRequest) -> Result<String, IncludeError> {
        self.seen.borrow_mut().push(request.clone());
        self.files.load(request)
    }
}

#[test]
fn local_includes_merge_with_main_file_winning() {
    let f = files(&[(
        "ci/base.yml",
        "variables: {A: base, B: base}\n.tpl: {image: alpine, script: [base]}\nbuild: {script: [from-include], tags: [x]}\n",
    )]);
    let c = load_with(
        "include: /ci/base.yml\nvariables: {B: main}\nbuild: {script: [from-main]}\n",
        &f,
    )
    .unwrap();
    let vars: Vec<(&str, &str)> = c
        .variables
        .iter()
        .map(|v| (v.key.as_str(), v.value.as_str()))
        .collect();
    assert_eq!(vars, [("A", "base"), ("B", "main")]);
    let b = c.job("build").unwrap();
    assert_eq!(b.script, ["from-main"], "arrays are replaced");
    assert_eq!(b.tags, ["x"], "hashes merge");
    assert_eq!(c.includes.len(), 1);
    assert_eq!(c.includes[0].location, "ci/base.yml");
}

#[test]
fn include_forms_and_order() {
    let f = files(&[
        ("a.yml", "j: {script: [a]}\n"),
        ("b.yml", "j: {script: [b]}\n"),
        ("c.yml", "k: {script: [c]}\n"),
        ("group/lib:templates/x.yml", "x: {script: [x]}\n"),
    ]);
    let c = load_with(
        "include:\n  - a.yml\n  - local: b.yml\n  - {local: /c.yml}\n  - project: group/lib\n    ref: v1.0\n    file: [/templates/x.yml]\n",
        &f,
    )
    .unwrap();
    assert_eq!(
        c.job("j").unwrap().script,
        ["b"],
        "later includes override earlier ones"
    );
    assert!(c.job("k").is_some() && c.job("x").is_some());
    let proj = &c.includes[3];
    assert_eq!(proj.kind, "project");
    assert_eq!(proj.request.git_ref.as_deref(), Some("v1.0"));
    assert_eq!(proj.location, "group/lib@v1.0:templates/x.yml");
}

#[test]
fn nested_includes_resolve_in_the_including_project() {
    let r = Recording {
        files: files(&[
            ("group/lib:entry.yml", "include: nested.yml\n"),
            ("group/lib:nested.yml", "n: {script: [n]}\n"),
        ]),
        seen: RefCell::new(Vec::new()),
    };
    let c = Config::load(
        "include: {project: group/lib, file: entry.yml}\nj: {script: x}\n",
        &r,
        &ParseOptions::default(),
    )
    .unwrap();
    assert!(c.job("n").is_some());
    let seen = r.seen.borrow();
    assert_eq!(seen[1].project.as_deref(), Some("group/lib"));
    assert_eq!(seen[1].path, "nested.yml");
}

#[test]
fn path_validation_happens_before_the_resolver() {
    let r = Recording {
        files: HashMap::new(),
        seen: RefCell::new(Vec::new()),
    };
    for bad in [
        "../secrets.yml",
        "ci/../../x.yml",
        "C:/x.yml",
        "ci\\\\x.yml",
        "ci/*.yml",
        "https://evil.example/x.yml",
        "x.txt",
        "//x.yml",
    ] {
        let src = format!("include: \"{bad}\"\nj: {{script: x}}\n");
        let res = Config::load(&src, &r, &ParseOptions::default());
        assert!(res.is_err(), "{bad} should be rejected");
    }
    assert!(
        r.seen.borrow().is_empty(),
        "the resolver was called for an invalid path"
    );
    let errs = errors(load_with(
        "include: {project: \"../x\", file: a.yml}\nj: {script: x}\n",
        &HashMap::new(),
    ));
    assert!(has(&errs, "not a valid project path"), "{errs:?}");
    let errs = errors(load_with(
        "include: {project: g/p, ref: \"a..b\", file: a.yml}\nj: {script: x}\n",
        &HashMap::new(),
    ));
    assert!(has(&errs, "not a valid ref"), "{errs:?}");
}

#[test]
fn unsupported_include_kinds() {
    for kind in [
        "remote: https://x/y.yml",
        "template: Auto-DevOps.gitlab-ci.yml",
        "component: x/y@1",
    ] {
        let errs = errors(load_with(
            &format!("include: {{{kind}}}\nj: {{script: x}}\n"),
            &HashMap::new(),
        ));
        let name = kind.split(':').next().unwrap();
        assert!(
            has(
                &errs,
                &format!("`include:{name}` is not supported in BiGit")
            ),
            "{errs:?}"
        );
    }
    let errs = errors(load_with(
        "include: {local: a.yml, rules: [{if: $A}]}\nj: {script: x}\n",
        &HashMap::new(),
    ));
    assert!(has(&errs, "`include:rules` is not supported"), "{errs:?}");
    let errs = errors(load_with(
        "include: {project: g/p}\nj: {script: x}\n",
        &HashMap::new(),
    ));
    assert!(has(&errs, "requires `file`"), "{errs:?}");
}

#[test]
fn missing_files_and_cycles() {
    let errs = errors(load_with(
        "include: missing.yml\nj: {script: x}\n",
        &HashMap::new(),
    ));
    assert!(
        has(&errs, "local file `missing.yml` does not exist"),
        "{errs:?}"
    );
    let errs = errors(load_with(
        "include: {project: g/p, file: a.yml}\nj: {script: x}\n",
        &HashMap::new(),
    ));
    assert!(
        has(
            &errs,
            "project `g/p` file `a.yml` not found or access denied"
        ),
        "{errs:?}"
    );

    let f = files(&[("a.yml", "include: b.yml\n"), ("b.yml", "include: a.yml\n")]);
    let errs = errors(load_with("include: a.yml\nj: {script: x}\n", &f));
    assert!(has(&errs, "include cycle"), "{errs:?}");

    // the same file twice (not a cycle) is loaded once
    let f = files(&[
        ("a.yml", "x: {script: [a]}\n"),
        ("b.yml", "include: a.yml\n"),
    ]);
    let c = load_with("include: [a.yml, b.yml]\nj: {script: x}\n", &f).unwrap();
    assert_eq!(c.includes.len(), 2);
}

#[test]
fn include_errors_point_into_the_included_file() {
    let f = files(&[("ci/jobs.yml", "j:\n  script: x\n  retry: 9\n")]);
    let e = load_with("include: ci/jobs.yml\n", &f).unwrap_err();
    let loc = e.errors[0].location.as_ref().unwrap();
    assert_eq!((loc.file.as_str(), loc.line), ("ci/jobs.yml", 3));
    let f = files(&[("bad.yml", "a: [\n")]);
    let errs = errors(load_with("include: bad.yml\nj: {script: x}\n", &f));
    assert!(has(&errs, "`bad.yml`: invalid YAML"), "{errs:?}");
    let f = files(&[("list.yml", "- a\n")]);
    let errs = errors(load_with("include: list.yml\nj: {script: x}\n", &f));
    assert!(has(&errs, "must contain a hash"), "{errs:?}");
}

#[test]
fn include_count_and_size_limits() {
    let mut f = HashMap::new();
    let mut list = Vec::new();
    for i in 0..=MAX_INCLUDES {
        f.insert(format!("f{i}.yml"), format!("j{i}: {{script: x}}\n"));
        list.push(format!("f{i}.yml"));
    }
    let errs = errors(load_with(&format!("include: [{}]\n", list.join(", ")), &f));
    assert!(has(&errs, "too many includes"), "{errs:?}");

    let big = format!(
        "x: {{script: [\"{}\"]}}\n",
        "a".repeat(MAX_CONFIG_BYTES / 2 + 10)
    );
    let f = files(&[("a.yml", &big), ("b.yml", &big.replace("x:", "y:"))]);
    let errs = errors(load_with("include: [a.yml, b.yml]\nj: {script: x}\n", &f));
    assert!(has(&errs, "too large after includes"), "{errs:?}");

    // a long chain of nested includes stops at the include count limit
    let mut f = HashMap::new();
    for i in 0..200 {
        f.insert(format!("n{i}.yml"), format!("include: n{}.yml\n", i + 1));
    }
    let errs = errors(load_with("include: n0.yml\nj: {script: x}\n", &f));
    assert!(has(&errs, "too many includes"), "{errs:?}");
}

#[test]
fn extends_single_multiple_and_deep_merge() {
    // GitLab's documented example: hashes merge deeply, arrays and scalars are replaced.
    let c = load_with(
        ".tests:\n  script: rake test\n  stage: test\n  only: {refs: [branches]}\n  variables: {A: base, B: base}\nrspec:\n  extends: .tests\n  script: rake rspec\n  only: {refs: [main]}\n  variables: {B: rspec}\n",
        &HashMap::new(),
    )
    .unwrap();
    let r = c.job("rspec").unwrap();
    assert_eq!(r.script, ["rake rspec"]);
    assert_eq!(r.stage, "test");
    assert_eq!(r.only.as_ref().unwrap().refs, ["main"]);
    let vars: Vec<(&str, &str)> = r
        .variables
        .iter()
        .map(|v| (v.key.as_str(), v.value.as_str()))
        .collect();
    assert_eq!(vars, [("A", "base"), ("B", "rspec")]);

    // multiple parents: later parents win, then the job itself
    let c = load_with(
        ".a: {image: a, tags: [a], variables: {X: a, Y: a}}\n.b: {image: b, variables: {Y: b}}\nj:\n  extends: [.a, .b]\n  script: x\n",
        &HashMap::new(),
    )
    .unwrap();
    let j = c.job("j").unwrap();
    assert_eq!(j.image.as_ref().unwrap().name, "b");
    assert_eq!(j.tags, ["a"]);
    let vars: Vec<(&str, &str)> = j
        .variables
        .iter()
        .map(|v| (v.key.as_str(), v.value.as_str()))
        .collect();
    assert_eq!(vars, [("X", "a"), ("Y", "b")]);

    // multi-level and extending a visible job; extends across included files
    let f = files(&[(
        ".ci/t.yml",
        ".base: {before_script: [setup], script: [base]}\n",
    )]);
    let c = load_with(
        "include: .ci/t.yml\n.mid: {extends: .base, tags: [m]}\nbuild: {extends: .mid, script: [build]}\ntest: {extends: build}\n",
        &f,
    )
    .unwrap();
    let t = c.job("test").unwrap();
    assert_eq!(t.before_script, ["setup"]);
    assert_eq!(t.script, ["build"]);
    assert_eq!(t.tags, ["m"]);
}

#[test]
fn extends_errors() {
    let errs = errors(load_with(
        "j: {extends: .missing, script: x}\n",
        &HashMap::new(),
    ));
    assert!(
        has(&errs, "jobs:j unknown keys in `extends` (.missing)"),
        "{errs:?}"
    );
    let errs = errors(load_with(
        ".a: [x]\nj: {extends: .a, script: x}\n",
        &HashMap::new(),
    ));
    assert!(
        has(&errs, "invalid base hashes in `extends` (.a)"),
        "{errs:?}"
    );
    let errs = errors(load_with(
        ".a: {extends: .b}\n.b: {extends: .a}\nj: {extends: .a, script: x}\n",
        &HashMap::new(),
    ));
    assert!(
        has(&errs, "circular dependency detected in `extends`"),
        "{errs:?}"
    );
    let errs = errors(load_with("j: {extends: j, script: x}\n", &HashMap::new()));
    assert!(has(&errs, "circular dependency"), "{errs:?}");
    let errs = errors(load_with("j: {extends: [1], script: x}\n", &HashMap::new()));
    assert!(has(&errs, "should be a string"), "{errs:?}");

    // 10 hops are fine, 11 fail (CI_SPEC §1), also when the shared ancestors were already
    // resolved for another job.
    let mut src = String::from(".l0: {script: [x]}\n");
    for i in 1..=9 {
        src.push_str(&format!(".l{i}: {{extends: .l{}}}\n", i - 1));
    }
    src.push_str("j: {extends: .l9}\n");
    assert!(
        load_with(&src, &HashMap::new()).is_ok(),
        "10 levels must work"
    );
    src.push_str("k: {extends: j}\n");
    let errs = errors(load_with(&src, &HashMap::new()));
    assert!(
        has(&errs, "jobs:k nesting too deep in `extends`"),
        "{errs:?}"
    );
    // a long chain fails without deep recursion
    let mut src = String::from(".m0: {script: [x]}\n");
    for i in 1..=5000 {
        src.push_str(&format!(".m{i}: {{extends: .m{}}}\n", i - 1));
    }
    src.push_str("j: {extends: .m5000}\n");
    let errs = errors(load_with(&src, &HashMap::new()));
    assert!(has(&errs, "nesting too deep in `extends`"), "{errs:?}");
}

#[test]
fn merged_yaml_is_exposed() {
    let c = load_with(
        ".a: {image: a}\nj: {extends: .a, script: [x]}\n",
        &HashMap::new(),
    )
    .unwrap();
    let out = bigit_ci::yaml::to_yaml(&c.merged);
    assert!(
        out.contains("j:\n  image: a\n  extends: .a\n  script:\n    - x\n"),
        "{out}"
    );
}

#[test]
fn yaml_anchors_and_merge_keys() {
    let c = load_with(
        ".defaults: &defaults\n  image: ruby:3\n  tags: [docker]\ntest1:\n  <<: *defaults\n  script: [a]\ntest2:\n  <<: *defaults\n  tags: [shell]\n  script: [b]\n",
        &HashMap::new(),
    )
    .unwrap();
    assert_eq!(c.job("test1").unwrap().tags, ["docker"]);
    assert_eq!(c.job("test2").unwrap().tags, ["shell"]);
    assert_eq!(
        c.job("test2").unwrap().image.as_ref().unwrap().name,
        "ruby:3"
    );
}
