//! Every CI_SPEC §2 keyword: accepted forms, rejected forms and their messages.

use bigit_ci::config::{CacheKey, Executor, PullPolicy, RetryWhen, UploadWhen};
use bigit_ci::{Config, ConfigErrors, NoIncludes, ParseOptions, When};

fn load(src: &str) -> Result<Config, ConfigErrors> {
    Config::load(src, &NoIncludes, &ParseOptions::default())
}

fn ok(src: &str) -> Config {
    match load(src) {
        Ok(c) => c,
        Err(e) => panic!("expected valid config, got: {e}\n---\n{src}"),
    }
}

fn errors(src: &str) -> Vec<String> {
    match load(src) {
        Ok(_) => panic!("expected errors\n---\n{src}"),
        Err(e) => e.errors.into_iter().map(|d| d.message).collect(),
    }
}

fn assert_error(src: &str, needle: &str) {
    let errs = errors(src);
    assert!(
        errs.iter().any(|e| e.contains(needle)),
        "no error containing {needle:?} in {errs:#?}\n---\n{src}"
    );
}

fn job(src: &str) -> bigit_ci::Job {
    ok(src).jobs.into_iter().next().unwrap()
}

#[test]
fn empty_and_non_hash_documents() {
    assert_error("", "Please provide content of .bigit-ci.yml");
    assert_error("# nothing\n", "Please provide content");
    assert_error("- a\n- b\n", "root must be a hash");
    assert_error("stages: [build]\n", "at least one visible job");
    assert_error(".hidden: {script: x}\n", "at least one visible job");
}

#[test]
fn stages() {
    let c = ok("j: {script: x}\n");
    assert_eq!(c.stages, [".pre", "build", "test", "deploy", ".post"]);
    let c = ok("stages: [a, b]\nj: {stage: b, script: x}\n");
    assert_eq!(c.stages, [".pre", "a", "b", ".post"]);
    assert_eq!(c.jobs[0].stage_index, 2);
    let c = ok("stages: [.post, a, .pre]\nj: {stage: a, script: x}\n");
    assert_eq!(c.stages, [".pre", "a", ".post"]);
    assert_error(
        "stages: [a, a]\nj: {stage: a, script: x}\n",
        "more than once",
    );
    assert_error(
        "stages: a\nj: {script: x}\n",
        "stages config should be an array of strings",
    );
    assert_error(
        "stages: [a]\nj: {script: x}\n",
        "chosen stage `test` does not exist; available stages are .pre, a, .post",
    );
}

#[test]
fn scripts() {
    let j =
        job("j:\n  before_script: setup\n  script: [a, [b, [c]], \"d\"]\n  after_script: [z]\n");
    assert_eq!(j.before_script, ["setup"]);
    assert_eq!(j.script, ["a", "b", "c", "d"]);
    assert_eq!(j.after_script, ["z"]);
    assert_error(
        "j: {stage: test}\n",
        "config should implement the `script:` keyword",
    );
    assert_error("j: {script: []}\n", "jobs:j:script config can't be blank");
    assert_error("j: {script: [1]}\n", "nested array of strings");
    assert_error("j: {script: {a: b}}\n", "nested array of strings");
    let deep = format!("j: {{script: {}x{}}}\n", "[".repeat(12), "]".repeat(12));
    assert_error(&deep, "up to 10 levels deep");
    let many: Vec<String> = (0..1001).map(|i| format!("  - echo {i}")).collect();
    assert_error(
        &format!("j:\n  script:\n{}\n", many.join("\n")),
        "too many lines",
    );
}

#[test]
fn images_and_services() {
    let j = job("j: {image: rust:1.83, script: x}\n");
    assert_eq!(j.image.unwrap().name, "rust:1.83");
    let j = job(
        "j:\n  image: {name: alpine, entrypoint: [\"\"], pull_policy: [always, if-not-present]}\n  script: x\n",
    );
    let img = j.image.unwrap();
    assert_eq!(img.entrypoint, Some(vec![String::new()]));
    assert_eq!(
        img.pull_policy,
        [PullPolicy::Always, PullPolicy::IfNotPresent]
    );
    assert_error(
        "j: {image: {entrypoint: [x]}, script: x}\n",
        "requires `name`",
    );
    assert_error(
        "j: {image: {name: a, pull_policy: sometimes}, script: x}\n",
        "unknown policy",
    );
    assert_error(
        "j: {image: {name: a, docker: {platform: x}}, script: x}\n",
        "docker",
    );
    assert_error(
        "j: {image: [a], script: x}\n",
        "should be a string or a hash",
    );

    let j = job(
        "j:\n  script: x\n  services:\n    - redis:7\n    - {name: postgres:16, alias: db, command: [postgres], entrypoint: [sh], variables: {POSTGRES_PASSWORD: pw}}\n",
    );
    assert_eq!(j.services.len(), 2);
    assert_eq!(j.services[1].alias.as_deref(), Some("db"));
    assert_eq!(j.services[1].variables[0].key, "POSTGRES_PASSWORD");
    assert_error(
        "j: {script: x, services: redis}\n",
        "array of strings or hashes",
    );
    assert_error(
        "j: {script: x, services: [{alias: db}]}\n",
        "requires `name`",
    );
    assert_error(
        "j: {script: x, services: [{name: a, alias: \"d b\"}]}\n",
        "only letters",
    );
    assert_error(
        "j: {script: x, services: [{name: a, pull_policy: always}]}\n",
        "unknown key `pull_policy`",
    );
}

#[test]
fn variables() {
    let c = ok(
        "variables:\n  A: a\n  N: 1\n  F: 1.10\n  B: true\n  D: {value: d, description: Deploy target}\n  R: {value: $X, expand: false}\nj:\n  script: x\n  variables: {J: j, K: {value: k, expand: false}}\n",
    );
    let g: Vec<(&str, &str)> = c
        .variables
        .iter()
        .map(|v| (v.key.as_str(), v.value.as_str()))
        .collect();
    assert_eq!(
        g,
        [
            ("A", "a"),
            ("N", "1"),
            ("F", "1.10"),
            ("B", "true"),
            ("D", "d"),
            ("R", "$X")
        ]
    );
    assert_eq!(c.variables[4].description.as_deref(), Some("Deploy target"));
    assert!(!c.variables[5].expand);
    assert!(!c.jobs[0].variables[1].expand);
    assert_error(
        "variables: {A-B: x}\nj: {script: x}\n",
        "only letters, digits",
    );
    assert_error(
        "variables: {A: [x]}\nj: {script: x}\n",
        "should be a string or a hash",
    );
    assert_error(
        "variables: {A: null}\nj: {script: x}\n",
        "should be a string or a hash",
    );
    assert_error(
        "j: {script: x, variables: {A: {value: a, description: no}}}\n",
        "only allowed in global `variables`",
    );
    assert_error(
        "variables: {A: {value: a, options: [a, b]}}\nj: {script: x}\n",
        "options",
    );
    assert_error("variables: [A]\nj: {script: x}\n", "should be a hash");
}

#[test]
fn needs_and_dependencies() {
    let c = ok(
        "stages: [build, test]\nbuild: {stage: build, script: x}\nlint: {stage: build, script: x}\ntest:\n  stage: test\n  script: x\n  needs: [build, {job: lint, artifacts: false, optional: true}]\n  dependencies: [build]\n",
    );
    let t = c.job("test").unwrap();
    let needs = t.needs.as_ref().unwrap();
    assert_eq!(needs.len(), 2);
    assert!(needs[0].artifacts && !needs[0].optional);
    assert!(!needs[1].artifacts && needs[1].optional);
    assert_eq!(t.dependencies.as_deref(), Some(&["build".to_owned()][..]));

    let c = ok("a: {script: x, needs: []}\n");
    assert_eq!(c.jobs[0].needs.as_deref(), Some(&[][..]));
    let c = ok("a: {script: x, needs: [{job: ghost, optional: true}]}\n");
    assert!(c.jobs[0].needs.as_ref().unwrap().is_empty());

    assert_error(
        "a: {script: x, needs: [ghost]}\n",
        "a job: undefined need: ghost",
    );
    assert_error(
        "stages: [a, b]\nx: {stage: a, script: x, needs: [y]}\ny: {stage: b, script: x}\n",
        "x job: need y is not defined in current or prior stages",
    );
    assert_error(
        "a: {script: x, needs: [{job: b, project: g/p}]}\nb: {script: x}\n",
        "needs:project",
    );
    assert_error(
        "a: {script: x, needs: [{job: b, pipeline: \"1\"}]}\nb: {script: x}\n",
        "needs:pipeline",
    );
    assert_error(
        "a: {script: x, needs: [{artifacts: true}]}\n",
        "requires `job`",
    );
    assert_error(
        "a: {script: x, needs: build}\n",
        "array of strings or hashes",
    );
    assert_error(
        "a: {script: x, dependencies: [ghost]}\n",
        "undefined dependency: ghost",
    );
    assert_error(
        "stages: [a, b]\nx: {stage: a, script: x, dependencies: [y]}\ny: {stage: b, script: x}\n",
        "dependency y is not defined in current or prior stages",
    );
    assert_error(
        "a: {script: x}\nb: {script: x}\nc: {script: x, needs: [a], dependencies: [b]}\n",
        "dependency b should be part of needs",
    );
    assert_error(
        "a: {script: x, needs: [b]}\nb: {script: x, needs: [c]}\nc: {script: x, needs: [a]}\n",
        "The pipeline has circular dependencies",
    );
    let many: Vec<String> = (0..51).map(|i| format!("j{i}: {{script: x}}")).collect();
    let needs: Vec<String> = (0..51).map(|i| format!("j{i}")).collect();
    assert_error(
        &format!(
            "{}\nz: {{script: x, needs: [{}]}}\n",
            many.join("\n"),
            needs.join(", ")
        ),
        "can only need 50 others",
    );
}

#[test]
fn rules_keyword() {
    let j = job(
        "j:\n  script: x\n  rules:\n    - if: $CI_COMMIT_BRANCH == \"main\"\n      when: manual\n      allow_failure: true\n      variables: {X: y}\n    - changes: [src/**/*]\n      exists: [Cargo.toml]\n    - changes: {paths: [docs/*], compare_to: refs/heads/main}\n    - if: $X\n      when: delayed\n      start_in: 30 minutes\n    - when: never\n",
    );
    let rules = j.rules.unwrap();
    assert_eq!(rules.len(), 5);
    assert_eq!(rules[0].when, Some(When::Manual));
    assert_eq!(rules[0].allow_failure, Some(true));
    assert_eq!(rules[0].variables[0].key, "X");
    assert_eq!(
        rules[2].changes.as_ref().unwrap().compare_to.as_deref(),
        Some("refs/heads/main")
    );
    assert_eq!(rules[3].start_in, Some(1800));
    assert_eq!(rules[4].when, Some(When::Never));

    assert_error(
        "j: {script: x, rules: [{if: \"$A ==\"}]}\n",
        "invalid expression syntax",
    );
    assert_error(
        "j: {script: x, rules: [{when: sometimes}]}\n",
        "config should be one of",
    );
    assert_error(
        "j: {script: x, rules: [{when: delayed}]}\n",
        "requires `start_in`",
    );
    assert_error(
        "j: {script: x, rules: [{start_in: 1h}]}\n",
        "only be used with `when: delayed`",
    );
    assert_error(
        "j: {script: x, rules: [{if: $A, needs: [b]}]}\n",
        "rules:needs",
    );
    assert_error(
        "j: {script: x, rules: [{if: $A, interruptible: true}]}\n",
        "rules:interruptible",
    );
    assert_error(
        "j: {script: x, rules: [{bogus: 1}]}\n",
        "unknown key `bogus`",
    );
    assert_error("j: {script: x, rules: [{}]}\n", "can't be blank");
    assert_error("j: {script: x, rules: {if: $A}}\n", "array of hashes");
    assert_error(
        "j: {script: x, rules: [{exists: {paths: [a], project: g/p}}]}\n",
        "exists:project",
    );
    assert_error(
        "j: {script: x, rules: [{changes: {compare_to: main}}]}\n",
        "requires `paths`",
    );
    assert_error(
        "j: {script: x, rules: [{changes: [\"{{{{{{{{{{{{a}}}}}}}}}}}}\"]}]}\n",
        "nests braces",
    );
    let paths: Vec<String> = (0..51).map(|i| format!("p{i}")).collect();
    assert_error(
        &format!(
            "j: {{script: x, rules: [{{changes: [{}]}}]}}\n",
            paths.join(", ")
        ),
        "too many entries",
    );
    assert_error(
        "j: {script: x, rules: [{if: $A}], only: [main]}\n",
        "may not be used with `rules`: only",
    );
    assert_error(
        "j: {script: x, rules: [{if: $A}], when: delayed, start_in: 1h}\n",
        "may not be used with `rules`: start_in",
    );
    // nested rule arrays (as produced by anchors) are flattened
    let j = job(".r: &r [{if: $A}]\nj:\n  script: x\n  rules: [*r, {when: never}]\n");
    assert_eq!(j.rules.unwrap().len(), 2);
}

/// GitLab's deprecated globals set the same key of `default`.
#[test]
fn top_level_defaults() {
    let c = ok(
        "image: rust:1\nservices: [postgres:16]\nbefore_script: [a]\nafter_script: [z]\ncache: {paths: [target/]}\nj: {script: x}\nown: {script: x, image: alpine, before_script: [b]}\n",
    );
    let j = c.job("j").unwrap();
    assert_eq!(j.image.as_ref().unwrap().name, "rust:1");
    assert_eq!(j.services.len(), 1);
    assert_eq!(j.before_script, ["a"]);
    assert_eq!(j.after_script, ["z"]);
    assert_eq!(j.cache.len(), 1);
    let own = c.job("own").unwrap();
    assert_eq!(own.image.as_ref().unwrap().name, "alpine");
    assert_eq!(own.before_script, ["b"]);
    assert_eq!(c.jobs.len(), 2);
    // A hash with a `script` is still a job of that name.
    let c = ok("image: {script: x}\n");
    assert_eq!(c.jobs[0].name, "image");
    assert_error(
        "image: rust\ndefault: {image: alpine}\nj: {script: x}\n",
        "`image` is defined in top-level and `default:` entry",
    );
    assert_error("image: [a]\nj: {script: x}\n", "image");
}

#[test]
fn inherit() {
    let src = |inherit: &str| {
        format!(
            "default: {{image: rust:1, tags: [docker], before_script: [a]}}\nj:\n  script: x\n  inherit: {inherit}\n"
        )
    };
    let j = job(&src("{default: false}"));
    assert!(j.image.is_none() && j.tags.is_empty() && j.before_script.is_empty());
    let j = job(&src("{default: [image]}"));
    assert!(j.image.is_some() && j.tags.is_empty() && j.before_script.is_empty());
    let j = job(&src("{default: true, variables: [A]}"));
    assert!(j.image.is_some() && j.tags == ["docker"]);
    assert_eq!(
        j.inherit_variables,
        bigit_ci::config::Inherit::Only(vec!["A".into()])
    );
    assert_eq!(
        job(&src("{variables: false}")).inherit_variables,
        bigit_ci::config::Inherit::None
    );
    assert_error(&src("{default: [script]}"), "unknown key `script`");
    assert_error(&src("{default: yes please}"), "boolean or an array");
    assert_error(&src("{bogus: true}"), "unknown key `bogus`");
}

#[test]
fn only_except() {
    let j = job("j: {script: x, only: [main, /^release-/, tags], except: {refs: [schedules]}}\n");
    assert_eq!(j.only.unwrap().refs, ["main", "/^release-/", "tags"]);
    assert_eq!(j.except.unwrap().refs, ["schedules"]);
    let j = job(
        "j: {script: x, only: {refs: [main], variables: [$A == \"1\", $B], changes: [\"src/**/*\"]}, except: {variables: [$SKIP]}}\n",
    );
    let only = j.only.unwrap();
    assert_eq!(only.refs, ["main"]);
    assert_eq!(only.variables.len(), 2);
    assert_eq!(only.changes, ["src/**/*"]);
    assert_eq!(j.except.unwrap().variables.len(), 1);
    assert_error(
        "j: {script: x, only: {variables: [\"$A ==\"]}}\n",
        "invalid expression syntax",
    );
    assert_error(
        "j: {script: x, only: {kubernetes: active}}\n",
        "uses `kubernetes:`, which is not supported in BiGit",
    );
    assert_error("j: {script: x, only: {bogus: 1}}\n", "unknown key `bogus`");
    assert_error("j: {script: x, only: [\"/(?=a)/\"]}\n", "not supported");
}

#[test]
fn when_allow_failure_retry_timeout() {
    for (w, want) in [
        ("on_success", When::OnSuccess),
        ("on_failure", When::OnFailure),
        ("always", When::Always),
        ("manual", When::Manual),
        ("never", When::Never),
    ] {
        assert_eq!(job(&format!("j: {{script: x, when: {w}}}\n")).when, want);
    }
    let j = job("j: {script: x, when: delayed, start_in: 1 hour}\n");
    assert_eq!((j.when, j.start_in), (When::Delayed, Some(3600)));
    assert_error("j: {script: x, when: delayed}\n", "requires `start_in`");
    assert_error(
        "j: {script: x, start_in: 1h}\n",
        "only be used with `when: delayed`",
    );
    assert_error(
        "j: {script: x, when: delayed, start_in: 8 days}\n",
        "should not exceed 7 days",
    );
    assert_error("j: {script: x, when: later}\n", "config should be one of");

    assert!(
        job("j: {script: x, when: manual}\n").allow_failure,
        "manual jobs allow failure by default"
    );
    assert!(!job("j: {script: x, when: manual, allow_failure: false}\n").allow_failure);
    assert!(!job("j: {script: x}\n").allow_failure);
    let j = job("j: {script: x, allow_failure: {exit_codes: [137, 255]}}\n");
    assert_eq!(
        (j.allow_failure, j.allow_failure_exit_codes),
        (false, vec![137, 255])
    );
    let j = job("j: {script: x, allow_failure: {exit_codes: 1}}\n");
    assert_eq!(j.allow_failure_exit_codes, vec![1]);
    assert_error("j: {script: x, allow_failure: yes}\n", "boolean value");
    assert_error(
        "j: {script: x, allow_failure: {exit_codes: [a]}}\n",
        "array of integers",
    );

    let j = job("j: {script: x, retry: 2}\n");
    assert_eq!(j.retry.max, 2);
    assert_eq!(j.retry.when, [RetryWhen::Always]);
    let j = job(
        "j: {script: x, retry: {max: 1, when: [runner_system_failure, stuck_or_timeout_failure]}}\n",
    );
    assert_eq!(j.retry.when.len(), 2);
    let j = job("j: {script: x, retry: {max: 2, when: script_failure}}\n");
    assert_eq!(j.retry.when.len(), 1);
    assert_error("j: {script: x, retry: 3}\n", "integer from 0 to 2");
    assert_error(
        "j: {script: x, retry: {max: 1, when: [cosmic_rays]}}\n",
        "unknown value `cosmic_rays`",
    );
    assert_error(
        "j: {script: x, retry: {max: 1, exit_codes: [1]}}\n",
        "retry:exit_codes",
    );

    assert_eq!(job("j: {script: x, timeout: 1h 30m}\n").timeout, Some(5400));
    assert_eq!(job("j: {script: x, timeout: 3600}\n").timeout, Some(3600));
    assert_error("j: {script: x, timeout: forever}\n", "should be a duration");
    assert_error(
        "j: {script: x, timeout: 2 months}\n",
        "should not exceed 30 days",
    );
}

#[test]
fn tags_interruptible_resource_group_coverage_environment() {
    let j = job(
        "j:\n  script: x\n  tags: [docker, linux]\n  interruptible: true\n  resource_group: production\n  coverage: '/Coverage: (\\d+)%/'\n  environment: production\n",
    );
    assert_eq!(j.tags, ["docker", "linux"]);
    assert!(j.interruptible);
    assert_eq!(j.resource_group.as_deref(), Some("production"));
    assert_eq!(j.coverage.as_deref(), Some("/Coverage: (\\d+)%/"));
    assert_eq!(j.environment.as_deref(), Some("production"));
    let c = ok("j: {script: x, environment: {name: review/$CI_COMMIT_REF_SLUG, url: https://x}}\n");
    assert_eq!(
        c.jobs[0].environment.as_deref(),
        Some("review/$CI_COMMIT_REF_SLUG")
    );
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("environment:url"))
    );
    assert_error("j: {script: x, tags: docker}\n", "array of strings");
    assert_error("j: {script: x, interruptible: maybe}\n", "boolean value");
    assert_error("j: {script: x, resource_group: \"\"}\n", "can't be blank");
    assert_error(
        "j: {script: x, coverage: \"Coverage: (\\\\d+)%\"}\n",
        "regular expression in slashes",
    );
    assert_error("j: {script: x, environment: {url: x}}\n", "requires `name`");
    let tags: Vec<String> = (0..51).map(|i| format!("t{i}")).collect();
    assert_error(
        &format!("j: {{script: x, tags: [{}]}}\n", tags.join(", ")),
        "at most 50 tags",
    );
}

#[test]
fn artifacts_and_cache() {
    let j = job(
        "j:\n  script: x\n  artifacts:\n    name: $CI_JOB_NAME\n    paths: [target/app]\n    exclude: [target/*.d]\n    expire_in: 1 week\n    when: always\n    untracked: true\n    reports: {junit: report.xml, coverage_report: {coverage_format: cobertura, path: c.xml}}\n",
    );
    let a = j.artifacts.unwrap();
    assert_eq!(a.paths, ["target/app"]);
    assert_eq!(a.when, UploadWhen::Always);
    assert_eq!(a.reports.junit, ["report.xml"]);
    assert_eq!(a.expire_in_seconds(), Some(Some(604_800)));
    let c =
        ok("j: {script: x, artifacts: {paths: [a], expire_in: never, reports: {dotenv: x.env}}}\n");
    assert_eq!(
        c.jobs[0].artifacts.as_ref().unwrap().expire_in_seconds(),
        Some(None)
    );
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("artifacts:reports:dotenv"))
    );
    assert_error(
        "j: {script: x, artifacts: {paths: [a], expire_in: soon}}\n",
        "should be a duration",
    );
    assert_error(
        "j: {script: x, artifacts: {paths: [a], when: sometimes}}\n",
        "on_success, on_failure, always",
    );
    assert_error(
        "j: {script: x, artifacts: {paths: [a], expose_as: x}}\n",
        "artifacts:expose_as",
    );
    assert_error("j: {script: x, artifacts: [a]}\n", "should be a hash");

    let j = job(
        "j: {script: x, cache: {key: {files: [Cargo.lock], prefix: rust}, paths: [target/], policy: pull, when: on_failure}}\n",
    );
    let c = &j.cache[0];
    assert_eq!(
        c.key,
        CacheKey::Files {
            files: vec!["Cargo.lock".into()],
            prefix: Some("rust".into())
        }
    );
    assert_eq!(c.policy, "pull");
    assert_eq!(c.when, UploadWhen::OnFailure);
    let j = job("j: {script: x, cache: [{key: a, paths: [a]}, {paths: [b], policy: $POLICY}]}\n");
    assert_eq!(j.cache.len(), 2);
    assert_eq!(j.cache[1].key, CacheKey::Literal("default".into()));
    assert_eq!(j.cache[1].policy, "$POLICY");
    assert_error(
        "j: {script: x, cache: {key: a/b, paths: [a]}}\n",
        "cannot contain the \"/\"",
    );
    assert_error(
        "j: {script: x, cache: {key: .., paths: [a]}}\n",
        "cannot contain",
    );
    assert_error(
        "j: {script: x, cache: {key: {files: [a, b, c]}, paths: [a]}}\n",
        "1 to 2 files",
    );
    assert_error(
        "j: {script: x, cache: {key: {files: [../etc/passwd]}, paths: [a]}}\n",
        "..",
    );
    assert_error(
        "j: {script: x, cache: {paths: [a], policy: sometimes}}\n",
        "pull-push, push, pull",
    );
    assert_error(
        "j: {script: x, cache: {paths: [a], fallback_keys: [b]}}\n",
        "cache:fallback_keys",
    );
    assert_error(
        "j: {script: x, cache: [{paths: [a]}, {paths: [a]}, {paths: [a]}, {paths: [a]}, {paths: [a]}]}\n",
        "at most 4 caches",
    );
}

#[test]
fn parallel_and_matrix() {
    let c = ok("test: {script: x, parallel: 3}\nafter: {script: x, needs: [test]}\n");
    let names: Vec<&str> = c.jobs.iter().map(|j| j.name.as_str()).collect();
    assert_eq!(names, ["test 1/3", "test 2/3", "test 3/3", "after"]);
    assert_eq!(c.jobs[1].node, Some((2, 3)));
    assert_eq!(
        c.jobs[3].needs.as_ref().unwrap().len(),
        3,
        "needs on a parallel job expands"
    );

    let c = ok(
        "deploy:\n  script: x\n  parallel:\n    matrix:\n      - PROVIDER: aws\n        STACK: [monitoring, app]\n      - PROVIDER: [gcp, 1]\n",
    );
    let names: Vec<&str> = c.jobs.iter().map(|j| j.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "deploy: [aws, monitoring]",
            "deploy: [aws, app]",
            "deploy: [gcp]",
            "deploy: [1]"
        ]
    );
    assert_eq!(c.jobs[1].matrix_variables[1].value, "app");
    assert_eq!(c.jobs[3].node, Some((4, 4)));

    assert_error("j: {script: x, parallel: 1}\n", "integer from 2 to 50");
    assert_error("j: {script: x, parallel: 51}\n", "integer from 2 to 50");
    assert_error(
        "j: {script: x, parallel: {matrix: [{A: [{x: 1}]}]}}\n",
        "value aliases",
    );
    assert_error(
        "j: {script: x, parallel: {matrix: [{A: [a, a]}]}}\n",
        "duplicate job names",
    );
    assert_error(
        "j: {script: x, parallel: {matrix: [{}]}}\n",
        "at least 1 items",
    );
    assert_error(
        "j: {script: x, parallel: {matrix: {A: b}}}\n",
        "array of hashes",
    );
    let vals: Vec<String> = (0..8).map(|i| format!("v{i}")).collect();
    let v = vals.join(", ");
    assert_error(
        &format!("j: {{script: x, parallel: {{matrix: [{{A: [{v}], B: [{v}]}}]}}}}\n"),
        "too many jobs",
    );
    assert_error(
        "j: {script: x, parallel: 2}\n\"j 1/2\": {script: x}\n",
        "defined more than once",
    );
}

#[test]
fn default_section() {
    let c = ok(
        "default:\n  image: rust:1.83\n  services: [postgres:16]\n  before_script: [setup]\n  after_script: [teardown]\n  tags: [docker]\n  retry: 1\n  timeout: 30m\n  interruptible: true\n  cache: {paths: [target/]}\n  artifacts: {paths: [out/]}\na: {script: x}\nb: {script: x, image: alpine, before_script: [], tags: [shell], interruptible: false}\n",
    );
    let a = c.job("a").unwrap();
    assert_eq!(a.image.as_ref().unwrap().name, "rust:1.83");
    assert_eq!(a.before_script, ["setup"]);
    assert_eq!(a.after_script, ["teardown"]);
    assert_eq!(a.services.len(), 1);
    assert_eq!(a.tags, ["docker"]);
    assert_eq!(
        (a.retry.max, a.timeout, a.interruptible),
        (1, Some(1800), true)
    );
    assert_eq!(a.cache.len(), 1);
    assert!(a.artifacts.is_some());
    let b = c.job("b").unwrap();
    assert_eq!(b.image.as_ref().unwrap().name, "alpine");
    assert!(
        b.before_script.is_empty(),
        "an explicit empty list replaces the default"
    );
    assert_eq!(b.tags, ["shell"]);
    assert!(!b.interruptible);
    assert_error(
        "default: {stage: build}\nj: {script: x}\n",
        "unknown key `stage`",
    );
    assert_error(
        "default: {hooks: {pre_get_sources_script: x}}\nj: {script: x}\n",
        "hooks",
    );
    assert_error("default: {image: [x]}\nj: {script: x}\n", "default:image");
}

#[test]
fn workflow_section() {
    let c = ok(
        "workflow:\n  name: Pipeline for $CI_COMMIT_BRANCH\n  rules:\n    - if: $CI_PIPELINE_SOURCE == \"merge_request_event\"\n    - if: $CI_COMMIT_BRANCH\n      variables: {DEPLOY: \"true\"}\n    - when: never\nj: {script: x}\n",
    );
    let w = c.workflow.as_ref().unwrap();
    assert_eq!(w.rules.as_ref().unwrap().len(), 3);
    assert!(c.wants_merge_request_pipelines());
    assert_error(
        "workflow: {rules: [{when: manual}]}\nj: {script: x}\n",
        "config should be one of: always, never",
    );
    assert_error(
        "workflow: {rules: [{if: $A, start_in: 1h}]}\nj: {script: x}\n",
        "rules:start_in",
    );
    assert_error(
        "workflow: {auto_cancel: {on_new_commit: none}}\nj: {script: x}\n",
        "workflow:auto_cancel",
    );
    assert_error(
        "workflow: {bogus: 1}\nj: {script: x}\n",
        "unknown key `bogus`",
    );
    assert!(!ok("j: {script: x}\n").wants_merge_request_pipelines());
    assert!(ok("j: {script: x, only: [merge_requests]}\n").wants_merge_request_pipelines());
}

#[test]
fn unsupported_and_unknown_keywords() {
    for kw in [
        "trigger: x",
        "release: {tag_name: v1}",
        "pages: {publish: public}",
        "secrets: {}",
        "hooks: {}",
        "id_tokens: {}",
        "identity: x",
        "dast_configuration: {}",
    ] {
        let src = format!("j:\n  script: x\n  {kw}\n");
        let key = kw.split(':').next().unwrap();
        assert_error(
            &src,
            &format!("uses `{key}:`, which is not supported in BiGit"),
        );
    }
    assert_error(
        "j: {script: x, scirpt: y}\n",
        "jobs:j config contains unknown key `scirpt`",
    );
    assert_error("types: [a]\nj: {script: x}\n", "`types` is not supported");
    assert_error("j: x\n", "jobs:j config should be a hash");
    assert_error(
        "j: {script: x, executor: agent}\n",
        "reserved for BiGit AI tasks",
    );
    assert_error("j: {script: x, executor: docker}\n", "should be `agent`");
    let opts = ParseOptions {
        allow_agent_executor: true,
        ..ParseOptions::default()
    };
    let c = Config::load("j: {script: x, executor: agent}\n", &NoIncludes, &opts).unwrap();
    assert_eq!(c.jobs[0].executor, Executor::Agent);
    assert_error(
        "j: {script: x, image: !reference [.a, image]}\n",
        "!reference",
    );
}

#[test]
fn errors_have_paths_and_locations() {
    let e = load("a:\n  script: x\n  retry: 7\n").unwrap_err();
    let d = &e.errors[0];
    assert_eq!(d.path, "/a/retry");
    let loc = d.location.as_ref().unwrap();
    assert_eq!(
        (loc.file.as_str(), loc.line, loc.column),
        (".bigit-ci.yml", 3, 10)
    );
    let e = load("\"a/b~c\": {script: x, retry: 7}\n").unwrap_err();
    assert_eq!(e.errors[0].path, "/a~1b~0c/retry");
}

#[test]
fn rules_when_warning_without_workflow() {
    let c = ok("j: {script: x, rules: [{if: $A}, {when: always}]}\n");
    assert!(
        c.warnings
            .iter()
            .any(|w| w.message.contains("multiple pipelines"))
    );
    let c = ok("workflow: {rules: [{when: always}]}\nj: {script: x, rules: [{when: always}]}\n");
    assert!(c.warnings.is_empty());
}

#[test]
fn lint_result_shape() {
    let r = bigit_ci::lint(
        "stages: [build, test]\n.t: {tags: [docker]}\nbuild: {stage: build, extends: .t, script: [make]}\ntest: {stage: test, script: [make test], needs: [build], when: manual, environment: {name: qa, url: x}}\n",
        &NoIncludes,
        &ParseOptions::default(),
    );
    assert!(r.valid);
    assert!(r.errors.is_empty());
    assert_eq!(r.warnings.len(), 1, "environment:url warning");
    assert_eq!(r.jobs.len(), 2);
    assert_eq!(r.jobs[0].tag_list, ["docker"]);
    assert_eq!(r.jobs[1].needs.as_deref(), Some(&["build".to_owned()][..]));
    assert!(r.jobs[1].allow_failure);
    assert_eq!(r.jobs[1].environment.as_deref(), Some("qa"));
    let yaml = r.merged_yaml.unwrap();
    assert!(yaml.contains("build:\n  tags:\n    - docker\n"), "{yaml}");
    let json = serde_json::to_value(bigit_ci::lint(
        "j: {script: x, retry: 9}\n",
        &NoIncludes,
        &ParseOptions::default(),
    ))
    .unwrap();
    assert_eq!(json["valid"], false);
    assert_eq!(json["errors"][0]["path"], "/j/retry");
    assert_eq!(json["errors"][0]["severity"], "error");
    assert_eq!(json["errors"][0]["location"]["line"], 1);
    assert!(json["jobs"].as_array().unwrap().is_empty());
}
