//! Planning: workflow rules, job rules, only/except, needs, variables, the CI_SPEC §8
//! example end to end (parse → plan → schedule → payload).

use bigit_ci::config::{CacheKey, When};
use bigit_ci::payload::{DispatchInfo, GitInfo, PipelineRef, ProjectRef, build_payload};
use bigit_ci::predefined::{
    CommitInfo, GitStrategy, JobRuntimeInfo, MergeRequestInfo, PipelineInfo, PipelineSource,
    ProjectInfo, RefKind, SubmoduleStrategy, runtime_variables,
};
use bigit_ci::process::{JobState, process};
use bigit_ci::vars::{JobVariableLayers, assemble_job_variables};
use bigit_ci::{
    Config, NoIncludes, ParseOptions, PipelineContext, Plan, PlanOutcome, SkipReason, StaticRepo,
    Status, Variable, plan,
};

fn info(source: PipelineSource, ref_name: &str, kind: RefKind) -> PipelineInfo {
    PipelineInfo {
        server_url: "https://bigit.nshub.net".into(),
        registry_host: "bigit-docker.nshub.net".into(),
        project: ProjectInfo {
            id: 7,
            name: "api".into(),
            path: "team/api".into(),
            default_branch: Some("main".into()),
        },
        project_dir: "/builds/team/api".into(),
        pipeline_id: Some(55),
        pipeline_iid: Some(12),
        source,
        ref_name: ref_name.into(),
        ref_kind: kind,
        ref_protected: ref_name == "main",
        commit: CommitInfo {
            sha: "abcdef0123456789abcdef0123456789abcdef01".into(),
            before_sha: Some("1111111111111111111111111111111111111111".into()),
            message: "feat: x\n\n[deploy]".into(),
            author: "A <a@example.com>".into(),
            timestamp: "2026-12-13T00:00:00+00:00".into(),
        },
        merge_request: None,
        git_depth: 20,
        git_strategy: GitStrategy::Fetch,
        git_submodule_strategy: SubmoduleStrategy::None,
    }
}

fn push(branch: &str) -> PipelineInfo {
    info(PipelineSource::Push, branch, RefKind::Branch)
}

fn mr() -> PipelineInfo {
    let mut i = info(
        PipelineSource::MergeRequestEvent,
        "feature",
        RefKind::Branch,
    );
    i.merge_request = Some(MergeRequestInfo {
        iid: 3,
        source_branch: "feature".into(),
        target_branch: "main".into(),
        diff_base_sha: None,
        title: "Feature".into(),
        labels: vec![],
    });
    i
}

fn cfg(src: &str) -> Config {
    Config::load(src, &NoIncludes, &ParseOptions::default()).unwrap_or_else(|e| panic!("{e}"))
}

struct Ctx {
    info: PipelineInfo,
    project: Vec<Variable>,
    pipeline: Vec<Variable>,
    repo: StaticRepo,
}

impl Ctx {
    fn new(info: PipelineInfo) -> Self {
        Ctx {
            info,
            project: Vec::new(),
            pipeline: Vec::new(),
            repo: StaticRepo::default(),
        }
    }

    fn run(&self, c: &Config) -> PlanOutcome {
        plan(
            c,
            &PipelineContext {
                info: &self.info,
                instance_variables: &[],
                group_variables: &[],
                project_variables: &self.project,
                pipeline_variables: &self.pipeline,
                repo: &self.repo,
            },
        )
    }
}

fn created(o: PlanOutcome) -> Plan {
    match o {
        PlanOutcome::Created(p) => p,
        other => panic!("expected a pipeline, got {other:?}"),
    }
}

fn names(p: &Plan) -> Vec<&str> {
    p.jobs.iter().map(|j| j.name.as_str()).collect()
}

const SPEC_EXAMPLE: &str = r#"
stages: [build, test, publish]
default:
  image: rust:1.83
  cache: {key: {files: [Cargo.lock]}, paths: [target/, .cargo/]}
build:
  stage: build
  script: [cargo build --release]
  artifacts: {paths: [target/release/app], expire_in: 1 week}
test:
  stage: test
  needs: [build]
  services: [{name: postgres:16, alias: db}]
  variables: {DATABASE_URL: postgres://postgres@db/test}
  script: [cargo test]
image:
  stage: publish
  image: {name: gcr.io/kaniko-project/executor:debug, entrypoint: [""]}
  rules: [{if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH}]
  script:
    - /kaniko/executor --context . --destination $CI_REGISTRY_IMAGE:$CI_COMMIT_SHORT_SHA
"#;

#[test]
fn ci_spec_example_end_to_end() {
    let c = cfg(SPEC_EXAMPLE);
    assert!(c.warnings.is_empty(), "{:?}", c.warnings);

    // feature branch: the publish job is filtered out by its rule
    let p = created(Ctx::new(push("feature")).run(&c));
    assert_eq!(names(&p), ["build", "test"]);

    // default branch: all three jobs, stages renumbered without .pre/.post
    let p = created(Ctx::new(push("main")).run(&c));
    assert_eq!(names(&p), ["build", "test", "image"]);
    let stages: Vec<(&str, u32)> = p
        .stages
        .iter()
        .map(|s| (s.name.as_str(), s.position))
        .collect();
    assert_eq!(stages, [("build", 0), ("test", 1), ("publish", 2)]);
    let build = &p.jobs[0];
    assert_eq!(build.image.as_ref().unwrap().name, "rust:1.83");
    assert_eq!(
        build.cache[0].key,
        CacheKey::Files {
            files: vec!["Cargo.lock".into()],
            prefix: None
        }
    );
    let test = &p.jobs[1];
    assert_eq!(test.needs.as_ref().unwrap()[0].job, "build");
    assert_eq!(test.dependencies, ["build"]);
    assert_eq!(test.services[0].alias.as_deref(), Some("db"));
    assert!(test.variables.iter().any(|v| v.key == "DATABASE_URL"));
    let image = &p.jobs[2];
    assert_eq!(
        image.image.as_ref().unwrap().entrypoint,
        Some(vec![String::new()])
    );
    assert_eq!(
        image.dependencies,
        ["build", "test"],
        "stage jobs download all earlier artifacts"
    );

    // spec JSON round trip (what the server stores in ci_jobs.spec)
    let json = serde_json::to_string(&p.jobs[1]).unwrap();
    let back: bigit_ci::PlannedJob = serde_json::from_str(&json).unwrap();
    assert_eq!(back, p.jobs[1]);

    // scheduling: build → test (DAG) → image (stage)
    let mut jobs: Vec<JobState> = p
        .jobs
        .iter()
        .enumerate()
        .map(|(i, j)| JobState::from_planned(i as i64 + 1, j, Status::Created))
        .collect();
    let step = |jobs: &mut Vec<JobState>| {
        let r = process(jobs);
        for t in &r.transitions {
            jobs.iter_mut().find(|j| j.id == t.id).unwrap().status = t.to;
        }
        r
    };
    let r = step(&mut jobs);
    assert_eq!(r.pipeline, Status::Pending);
    let statuses = |jobs: &Vec<JobState>| jobs.iter().map(|j| j.status).collect::<Vec<_>>();
    assert_eq!(
        statuses(&jobs),
        [Status::Pending, Status::Created, Status::Created]
    );
    jobs[0].status = Status::Success;
    step(&mut jobs);
    assert_eq!(
        statuses(&jobs),
        [Status::Success, Status::Pending, Status::Created]
    );
    jobs[1].status = Status::Success;
    step(&mut jobs);
    jobs[2].status = Status::Success;
    let r = step(&mut jobs);
    assert_eq!(r.pipeline, Status::Success);

    // dispatch: variables + payload in the CI_SPEC §5 shape
    let pinfo = push("main");
    let predefined = {
        let mut v = bigit_ci::predefined::pipeline_variables(&pinfo);
        v.extend(bigit_ci::predefined::job_variables(
            &test.name,
            &test.stage,
            test.node,
            None,
        ));
        v.extend(runtime_variables(
            &pinfo,
            &JobRuntimeInfo {
                job_id: 9876,
                job_token: "bgj_secrettoken123".into(),
                started_at: "2026-12-13T00:00:01Z".into(),
                runner_id: 12,
                runner_tags: vec!["docker".into()],
            },
        ));
        v
    };
    let project = [
        Variable::new("DATABASE_URL", "from-project"),
        Variable::new("SECRET", "s3cr3t-value!")
            .masked()
            .protected(),
    ];
    let vars = assemble_job_variables(&JobVariableLayers {
        predefined: &predefined,
        project: &project,
        yaml: &test.variables,
        ref_protected: true,
        ..Default::default()
    });
    let db = vars.iter().find(|v| v.key == "DATABASE_URL").unwrap();
    assert_eq!(
        db.value, "postgres://postgres@db/test",
        "YAML job variables beat project variables (CI_SPEC §3)"
    );
    let payload = build_payload(
        test,
        DispatchInfo {
            job_id: 9876,
            token: "bgj_secrettoken123".into(),
            pipeline: PipelineRef { id: 55, iid: 12 },
            project: ProjectRef {
                id: 7,
                full_path: "team/api".into(),
            },
            git: GitInfo {
                repo_url: "https://gitlab-ci-token:bgj_secrettoken123@bigit.nshub.net/team/api.git"
                    .into(),
                git_ref: "main".into(),
                sha: pinfo.commit.sha.clone(),
                before_sha: "1111111111111111111111111111111111111111".into(),
                refspecs: vec!["+refs/heads/main:refs/remotes/origin/main".into()],
                depth: 20,
                strategy: GitStrategy::Fetch,
                submodule_strategy: SubmoduleStrategy::None,
            },
            executor: "docker".into(),
            timeout: test.effective_timeout(Some(3600), None),
            variables: vars,
            dependencies: vec![],
            cache_keys: vec![Some("cargo-abc123".into())],
        },
    )
    .unwrap();
    let json: serde_json::Value = serde_json::to_value(&payload).unwrap();
    assert_eq!(json["git"]["ref"], "main");
    assert_eq!(json["image"]["name"], "rust:1.83");
    assert_eq!(json["services"][0]["alias"], "db");
    assert_eq!(json["steps"][0]["name"], "script");
    assert_eq!(json["steps"][0]["script"][0], "cargo test");
    assert_eq!(json["steps"][0]["timeout"], 3600);
    assert_eq!(json["cache"][0]["key"], "cargo-abc123");
    assert_eq!(json["cache"][0]["policy"], "pull-push");
    assert_eq!(json["features"]["masking"], true);
    let token_var = json["variables"]
        .as_array()
        .unwrap()
        .iter()
        .find(|v| v["key"] == "CI_JOB_TOKEN")
        .unwrap();
    assert_eq!(token_var["masked"], true);
    let debug = format!("{payload:?}");
    assert!(
        !debug.contains("bgj_secrettoken123"),
        "Debug leaks the job token"
    );
    assert!(
        !debug.contains("s3cr3t-value!"),
        "Debug leaks a masked variable"
    );
}

#[test]
fn payload_requires_resolved_file_cache_keys() {
    let c = cfg(SPEC_EXAMPLE);
    let p = created(Ctx::new(push("main")).run(&c));
    let info = DispatchInfo {
        job_id: 1,
        token: "bgj_x".into(),
        pipeline: PipelineRef { id: 1, iid: 1 },
        project: ProjectRef {
            id: 1,
            full_path: "a/b".into(),
        },
        git: GitInfo {
            repo_url: "https://h/a/b.git".into(),
            git_ref: "main".into(),
            sha: "x".into(),
            before_sha: "y".into(),
            refspecs: vec![],
            depth: 20,
            strategy: GitStrategy::Fetch,
            submodule_strategy: SubmoduleStrategy::None,
        },
        executor: "docker".into(),
        timeout: 60,
        variables: vec![],
        dependencies: vec![],
        cache_keys: vec![None],
    };
    assert!(build_payload(&p.jobs[0], info).is_err());
}

#[test]
fn workflow_rules() {
    let c = cfg(
        "workflow:\n  rules:\n    - if: $CI_COMMIT_TAG\n      when: never\n    - if: $CI_COMMIT_BRANCH == \"main\"\n      variables: {DEPLOY: prod}\n    - if: $CI_PIPELINE_SOURCE == \"web\"\nj: {script: x, rules: [{if: $DEPLOY == \"prod\"}]}\nk: {script: x}\n",
    );
    assert_eq!(
        Ctx::new(info(PipelineSource::Push, "v1", RefKind::Tag)).run(&c),
        PlanOutcome::Skipped(SkipReason::WorkflowRuleNever)
    );
    assert_eq!(
        Ctx::new(push("dev")).run(&c),
        PlanOutcome::Skipped(SkipReason::NoWorkflowRuleMatched)
    );
    let p = created(Ctx::new(push("main")).run(&c));
    assert_eq!(names(&p), ["j", "k"]);
    assert!(
        p.jobs[0]
            .variables
            .iter()
            .any(|v| v.key == "DEPLOY" && v.value == "prod")
    );
    let p = created(Ctx::new(info(PipelineSource::Web, "dev", RefKind::Branch)).run(&c));
    assert_eq!(names(&p), ["k"]);
    // workflow:name expansion
    let c = cfg(
        "workflow: {name: \"Build $CI_COMMIT_REF_NAME ($CI_PIPELINE_SOURCE)\"}\nj: {script: x}\n",
    );
    assert_eq!(
        created(Ctx::new(push("main")).run(&c)).name.as_deref(),
        Some("Build main (push)")
    );
}

#[test]
fn rules_to_when_outcomes() {
    let c = cfg(
        "a: {script: x, rules: [{if: $CI_COMMIT_BRANCH == \"main\", when: manual}]}\nb: {script: x, when: manual}\nc: {script: x, rules: [{when: delayed, start_in: 10 min}]}\nd: {script: x, rules: [{if: $NOPE}, {when: on_failure, allow_failure: true}]}\ne: {script: x, rules: [{if: $CI_COMMIT_BRANCH, when: never}, {when: always}]}\nf: {script: x, rules: [{if: $NOPE}]}\ng: {script: x, when: manual, rules: [{if: $CI_COMMIT_BRANCH}]}\n",
    );
    let p = created(Ctx::new(push("main")).run(&c));
    let by = |n: &str| p.jobs.iter().find(|j| j.name == n).unwrap();
    assert_eq!(names(&p), ["a", "b", "c", "d", "g"]);
    assert_eq!(
        (by("a").when, by("a").allow_failure),
        (When::Manual, false),
        "rules:when manual defaults allow_failure to false"
    );
    assert_eq!(
        (by("b").when, by("b").allow_failure),
        (When::Manual, true),
        "job-level manual allows failure"
    );
    assert_eq!((by("c").when, by("c").start_in), (When::Delayed, Some(600)));
    assert_eq!(
        (by("d").when, by("d").allow_failure),
        (When::OnFailure, true)
    );
    assert_eq!(
        (by("g").when, by("g").allow_failure),
        (When::Manual, true),
        "rule without when keeps the job's when"
    );
}

#[test]
fn only_except_and_default_refs() {
    let c = cfg(
        "plain: {script: x}\nmain_only: {script: x, only: [main]}\nno_tags: {script: x, except: [tags]}\nmrs: {script: x, only: [merge_requests]}\nrel: {script: x, only: [\"/^release\\\\/.*$/\"]}\n",
    );
    let p = created(Ctx::new(push("main")).run(&c));
    assert_eq!(names(&p), ["plain", "main_only", "no_tags"]);
    let p = created(Ctx::new(info(PipelineSource::Push, "v1", RefKind::Tag)).run(&c));
    assert_eq!(names(&p), ["plain"]);
    let p = created(Ctx::new(push("release/1.0")).run(&c));
    assert_eq!(names(&p), ["plain", "no_tags", "rel"]);
    // MR pipelines: jobs without rules default to only: [branches, tags] and are excluded
    let p = created(Ctx::new(mr()).run(&c));
    assert_eq!(names(&p), ["no_tags", "mrs"]);
    // with workflow:rules there is no default only
    let c = cfg("workflow: {rules: [{when: always}]}\nplain: {script: x}\n");
    assert_eq!(names(&created(Ctx::new(mr()).run(&c))), ["plain"]);
}

/// `only` needs every given kind to match; `except` excludes when any does (GitLab).
#[test]
fn only_except_variables_and_changes() {
    let c = cfg(
        "variables: {MODE: release}\nvars: {script: x, only: {variables: [$MODE == \"debug\", $MODE == \"release\"]}}\nother: {script: x, only: {variables: [$MODE == \"debug\"]}}\ndocs: {script: x, only: {refs: [branches], changes: [\"docs/**/*\"]}}\nsrc: {script: x, only: {changes: [\"src/**/*\"]}}\nnot_src: {script: x, except: {changes: [\"src/**/*\"]}}\nnot_release: {script: x, except: {variables: [$MODE == \"release\"]}}\nboth: {script: x, only: {refs: [main], variables: [$MODE]}}\n",
    );
    let mut ctx = Ctx::new(push("feature"));
    ctx.repo = StaticRepo::new(Some(vec!["src/main.rs".into()]), Vec::new());
    assert_eq!(names(&created(ctx.run(&c))), ["vars", "src"]);
    ctx.info = push("main");
    assert_eq!(names(&created(ctx.run(&c))), ["vars", "src", "both"]);
    // Without change information `changes` is satisfied, for `only` and for `except`.
    ctx.repo.changed = None;
    assert_eq!(
        names(&created(ctx.run(&c))),
        ["vars", "docs", "src", "both"]
    );
    // `only` without refs has no default refs: it also runs for merge requests.
    ctx.info = mr();
    assert_eq!(names(&created(ctx.run(&c))), ["vars", "src"]);
}

#[test]
fn inherit_variables() {
    let c = cfg(
        "variables: {A: \"1\", B: \"2\"}\nall: {script: x, rules: [{if: $A && $B}]}\nnone: {script: x, inherit: {variables: false}, rules: [{if: $A || $B}]}\nonly_a: {script: x, inherit: {variables: [A]}, rules: [{if: $A && $B == null}]}\nplain: {script: x, inherit: {variables: false}}\n",
    );
    let p = created(Ctx::new(push("main")).run(&c));
    assert_eq!(names(&p), ["all", "only_a", "plain"]);
}

#[test]
fn changes_and_exists() {
    let c = cfg(
        "docs: {script: x, rules: [{changes: [\"docs/**/*\"]}]}\nrust: {script: x, rules: [{changes: [\"**/*.rs\", Cargo.toml]}]}\ndocker: {script: x, rules: [{exists: [Dockerfile]}]}\nnode: {script: x, rules: [{exists: [\"**/package.json\"]}]}\nvs_main: {script: x, rules: [{changes: {paths: [api/*], compare_to: $CI_DEFAULT_BRANCH}}]}\n",
    );
    let mut ctx = Ctx::new(push("feature"));
    ctx.repo = StaticRepo::new(
        Some(vec!["src/main.rs".into()]),
        vec!["Dockerfile".into(), "src/main.rs".into()],
    );
    ctx.repo
        .compare_to
        .insert("main".into(), vec!["api/x.go".into()]);
    let p = created(ctx.run(&c));
    assert_eq!(names(&p), ["rust", "docker", "vs_main"]);
    // no change information (e.g. a new branch): `changes` is true
    ctx.repo.changed = None;
    let p = created(ctx.run(&c));
    assert_eq!(names(&p), ["docs", "rust", "docker", "vs_main"]);
    // an invalid compare_to ref fails the pipeline
    ctx.repo.compare_to.clear();
    assert!(matches!(ctx.run(&c), PlanOutcome::Failed(e) if e[0].contains("compare_to")));
}

#[test]
fn variable_precedence_in_rules() {
    let c = cfg(
        "variables: {X: yaml}\nj: {script: x, rules: [{if: $X == \"yaml\"}]}\nk: {script: x, variables: {X: job}, rules: [{if: $X == \"job\"}]}\nm: {script: x, rules: [{if: $X == \"manual\"}]}\np: {script: x, rules: [{if: $P}]}\nq: {script: x, rules: [{if: $SECRET}]}\n",
    );
    let mut ctx = Ctx::new(push("feature"));
    ctx.project = vec![
        Variable::new("X", "project"),
        Variable::new("P", "set"),
        Variable::new("SECRET", "s3cr3t-value").protected(),
    ];
    assert_eq!(
        names(&created(ctx.run(&c))),
        ["j", "k", "p"],
        "protected variables are hidden on unprotected refs"
    );
    ctx.info.ref_protected = true;
    assert_eq!(names(&created(ctx.run(&c))), ["j", "k", "p", "q"]);
    ctx.pipeline = vec![Variable::new("X", "manual")];
    assert_eq!(
        names(&created(ctx.run(&c))),
        ["m", "p", "q"],
        "pipeline variables win over everything"
    );
}

#[test]
fn needs_against_rules() {
    let c = cfg(
        "build: {script: x, rules: [{if: $CI_COMMIT_TAG}]}\ntest: {script: x, needs: [build]}\n",
    );
    match Ctx::new(push("main")).run(&c) {
        PlanOutcome::Failed(e) => assert!(
            e[0].contains(
                "'test' job needs 'build' job, but 'build' does not exist in the pipeline"
            ),
            "{e:?}"
        ),
        other => panic!("{other:?}"),
    }
    let c = cfg(
        "build: {script: x, rules: [{if: $CI_COMMIT_TAG}]}\ntest: {script: x, needs: [{job: build, optional: true}]}\n",
    );
    let p = created(Ctx::new(push("main")).run(&c));
    assert_eq!(p.jobs[0].needs.as_deref(), Some(&[][..]));
}

#[test]
fn empty_pipelines_are_not_created() {
    let c = cfg("j: {script: x, rules: [{if: $NOPE}]}\n");
    assert_eq!(
        Ctx::new(push("main")).run(&c),
        PlanOutcome::Skipped(SkipReason::NoJobs)
    );
    let c = cfg("pre: {stage: .pre, script: x}\nj: {script: x, rules: [{if: $NOPE}]}\n");
    assert_eq!(
        Ctx::new(push("main")).run(&c),
        PlanOutcome::Skipped(SkipReason::OnlyPrePostJobs)
    );
}

#[test]
fn expansion_of_tags_resource_group_environment() {
    let c = cfg(
        "variables: {RUNNER: docker}\nj:\n  script: x\n  tags: [$RUNNER, \"$CI_COMMIT_REF_SLUG\", $EMPTY]\n  resource_group: deploy-$CI_COMMIT_REF_SLUG\n  environment: review/$CI_COMMIT_REF_SLUG\n",
    );
    let p = created(Ctx::new(push("Feature/X")).run(&c));
    let j = &p.jobs[0];
    assert_eq!(j.tags, ["docker", "feature-x"]);
    assert_eq!(j.resource_group.as_deref(), Some("deploy-feature-x"));
    assert_eq!(j.environment.as_deref(), Some("review/feature-x"));
}

#[test]
fn matrix_variables_reach_rules_and_spec() {
    let c = cfg(
        "deploy:\n  script: x\n  parallel: {matrix: [{CLOUD: [aws, gcp]}]}\n  rules: [{if: $CLOUD == \"aws\"}]\n",
    );
    let p = created(Ctx::new(push("main")).run(&c));
    assert_eq!(names(&p), ["deploy: [aws]"]);
    assert_eq!(p.jobs[0].node, Some((1, 2)));
    assert!(
        p.jobs[0]
            .variables
            .iter()
            .any(|v| v.key == "CLOUD" && v.value == "aws")
    );
}

#[test]
fn job_predefined_variables_in_rules() {
    let c = cfg(
        "test: {script: x, parallel: 2, rules: [{if: $CI_NODE_INDEX == \"2\"}]}\nnamed: {stage: build, script: x, rules: [{if: $CI_JOB_STAGE == \"build\" && $CI_JOB_NAME == \"named\"}]}\n",
    );
    let p = created(Ctx::new(push("main")).run(&c));
    assert_eq!(names(&p), ["named", "test 2/2"]);
}

#[test]
fn rule_variables_override_job_variables() {
    let c = cfg(
        "j:\n  script: x\n  variables: {A: job, B: job}\n  rules: [{if: $CI_COMMIT_BRANCH, variables: {B: rule}}]\n",
    );
    let p = created(Ctx::new(push("main")).run(&c));
    let vars: Vec<(&str, &str)> = p.jobs[0]
        .variables
        .iter()
        .map(|v| (v.key.as_str(), v.value.as_str()))
        .collect();
    assert_eq!(vars, [("A", "job"), ("B", "rule")]);
}

#[test]
fn mr_pipeline_detection() {
    let c = cfg(
        "j: {script: x, rules: [{if: $CI_PIPELINE_SOURCE == \"merge_request_event\"}, {if: $CI_COMMIT_BRANCH}]}\n",
    );
    assert!(c.wants_merge_request_pipelines());
    let p = created(Ctx::new(mr()).run(&c));
    assert_eq!(names(&p), ["j"]);
}
