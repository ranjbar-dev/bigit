//! M4 follow-ups: "Pipelines must succeed" with skipped pipelines, push options, JUnit
//! test reports, single files from artifact archives (including ZIP64), keep/delete
//! artifacts, and the new job and pipeline fields.
use super::*;
use secrecy::ExposeSecret;

fn gz(xml: &str) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(xml.as_bytes()).unwrap();
    e.finish().unwrap()
}

/// A JUnit document with one passing case and a failing case per name in `failures`.
fn junit(suite: &str, failures: &[&str]) -> String {
    let mut xml = format!(
        "<?xml version=\"1.0\"?><testsuites><testsuite name=\"{suite}\">\
         <testcase classname=\"spec\" name=\"passes\" time=\"0.5\"/>"
    );
    for f in failures {
        xml.push_str(&format!(
            "<testcase classname=\"spec\" name=\"{f}\" file=\"spec/{f}.rb\" time=\"1\">\
             <failure message=\"expected true\">boom &amp; trace</failure></testcase>"
        ));
    }
    xml.push_str("</testsuite></testsuites>");
    xml
}

async fn push_with_options(f: &Fixture, pool: &PgPool, branch: &str, new: &str, options: &[&str]) {
    let old = head(&f.root, branch).unwrap_or_else(|| ZERO.to_owned());
    git(
        &f.root,
        &["update-ref", &format!("refs/heads/{branch}"), new],
    );
    let input = bigit_server::repository::HookInput {
        project_id: f.id,
        user_id: f.developer.user_id,
        updates: vec![bigit_server::repository::RefUpdate {
            ref_name: format!("refs/heads/{branch}"),
            old_sha: old,
            new_sha: new.to_owned(),
        }],
        push_options: options.iter().map(|o| (*o).to_owned()).collect(),
    };
    crate::ci::create::pushed(pool, &input).await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn skipped_pipelines_and_the_pipeline_merge_settings(pool: PgPool) {
    let f = fixture(&pool, 97127, "team", PIPE).await;
    let path = format!("/projects/{}", f.id);
    let before = ok(&pool, "GET", &path, &f.reporter, json!(null)).await;
    assert_eq!(before["only_allow_merge_if_pipeline_succeeds"], false);
    assert_eq!(before["allow_merge_on_skipped_pipeline"], false);
    let saved = matrix(
        &pool,
        &f,
        "PATCH",
        &path,
        json!({"only_allow_merge_if_pipeline_succeeds": true}),
        (&f.developer, 403),
        &f.maintainer,
    )
    .await;
    assert_eq!(saved["only_allow_merge_if_pipeline_succeeds"], true);
    let audited = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM audit_events WHERE action='project.merge_settings'
        AND details->'merge_settings' ? 'only_merge_if_pipeline_succeeds'"#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audited, 1);

    // `[skip ci]` on the source branch: a skipped pipeline, which does not satisfy
    // "Pipelines must succeed" until skipped pipelines count as successful.
    let feature = f.change(
        "feature",
        &[(".bigit-ci.yml", PIPE), ("README.md", "f\n")],
        "Docs only [skip ci]",
    );
    f.push(&pool, &f.developer, "feature", &feature).await;
    let p = f.pipeline_for(&pool, &feature).await;
    assert_eq!(p["status"], "skipped");
    assert_eq!(p["source"], "push");
    let mr = ok(
        &pool,
        "POST",
        &format!("{}/merge_requests", f.base),
        &f.developer,
        json!({"source_branch":"feature","target_branch":"main","title":"Docs"}),
    )
    .await;
    let mr_path = format!("{}/merge_requests/{}", f.base, mr["iid"]);
    let check = ok(
        &pool,
        "GET",
        &format!("{mr_path}/mergeability"),
        &f.maintainer,
        json!(null),
    )
    .await;
    assert_eq!(check["detailed_merge_status"], "ci_must_pass");
    ok(
        &pool,
        "PATCH",
        &path,
        &f.maintainer,
        json!({"allow_merge_on_skipped_pipeline": true}),
    )
    .await;
    let check = ok(
        &pool,
        "GET",
        &format!("{mr_path}/mergeability"),
        &f.maintainer,
        json!(null),
    )
    .await;
    assert_eq!(check["detailed_merge_status"], "mergeable", "{check}");
    let merged = ok(
        &pool,
        "PUT",
        &format!("{mr_path}/merge"),
        &f.maintainer,
        json!({}),
    )
    .await;
    assert_eq!(merged["state"], "merged");
    // The skipped pipeline went through the finished path: BGit's commit status.
    wait_for(|| async {
        sqlx::query_scalar!(
            "SELECT status FROM commit_statuses WHERE project_id=$1 AND sha=$2 AND name='bigit-ci'",
            f.id,
            feature
        )
        .fetch_optional(&pool)
        .await
        .unwrap()
        .as_deref()
            == Some("skipped")
    })
    .await;
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn push_options_skip_ci_and_set_variables(pool: PgPool) {
    let f = fixture(&pool, 97128, "team", PIPE).await;
    let token = f.runner(&pool, &[], true).await;
    let one = f.change("main", &[(".bigit-ci.yml", PIPE), ("a", "1")], "one");
    push_with_options(&f, &pool, "main", &one, &["ci.skip"]).await;
    let p1 = f.pipeline_for(&pool, &one).await;
    assert_eq!(p1["status"], "skipped");
    assert!(request_job(&pool, &token).await.is_none());

    let two = f.change("main", &[(".bigit-ci.yml", PIPE), ("a", "2")], "two");
    push_with_options(
        &f,
        &pool,
        "main",
        &two,
        &[
            "ci.variable=DEPLOY_ENV=staging",
            "ci.variable=bad key=1",
            "ci.variable=NOVALUE",
            "unrelated",
            "ci.variable=DEPLOY_ENV=production",
        ],
    )
    .await;
    // Variables are sealed while queued.
    let sealed = sqlx::query_scalar!(
        "SELECT variables_enc FROM ci_pipeline_requests WHERE sha=$1",
        two
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    for v in sealed.into_iter().flatten() {
        assert!(!v.windows(10).any(|w| w == b"production"));
    }
    let p2 = f.pipeline_for(&pool, &two).await;
    assert_eq!(p2["status"], "pending");
    let job = request_job(&pool, &token).await.unwrap();
    assert_eq!(variable(&job, "DEPLOY_ENV").unwrap()["value"], "production");
    assert!(variable(&job, "NOVALUE").is_none());
    assert!(
        job["variables"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["key"] != "bad key")
    );
    // Done requests drop their variables.
    let left = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM ci_pipeline_requests WHERE sha=$1 AND variables_enc IS NOT NULL"#,
        two
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0);
}

const PARALLEL: &str = "\"unit 1/2\":\n  script: [a]\n  artifacts:\n    reports:\n      junit: report.xml\n\"unit 2/2\":\n  script: [b]\n  artifacts:\n    reports:\n      junit: report.xml\n";

/// Runs every pending job: uploads `report(job name)` (if any) and finishes it.
async fn run_with_reports(pool: &PgPool, token: &str, report: impl Fn(&str) -> Option<Vec<u8>>) {
    while let Some(job) = request_job(pool, token).await {
        let name = names(&job);
        if let Some(data) = report(&name) {
            let r = upload(
                pool,
                &job,
                &token_of(&job),
                "artifact_type=junit&artifact_format=gzip&expire_in=1%20week",
                &data,
            )
            .await;
            assert_eq!(r.status, 201);
        }
        finish(pool, &job, "success", json!({})).await;
    }
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn junit_reports_are_parsed_and_compared(pool: PgPool) {
    let f = fixture(&pool, 97129, "team", PARALLEL).await;
    let token = f.runner(&pool, &[], true).await;
    // Target branch: one failure in the first job, a bomb in the second.
    let base = f.web_pipeline(&pool, "main", json!([])).await;
    let bid = base["id"].as_i64().unwrap();
    run_with_reports(&pool, &token, |name| {
        Some(if name == "unit 1/2" {
            gz(&junit("models", &["old_failure", "flaky"]))
        } else {
            let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
            let zeros = vec![b' '; 1 << 20];
            for _ in 0..80 {
                e.write_all(&zeros).unwrap();
            }
            e.finish().unwrap()
        })
    })
    .await;
    let summary = matrix(
        &pool,
        &f,
        "GET",
        &format!("{}/pipelines/{bid}/test_report_summary", f.base),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    assert_eq!(summary["total"]["count"], 3);
    assert_eq!(summary["total"]["failed"], 2);
    assert_eq!(summary["test_suites"][0]["name"], "unit");
    assert_eq!(
        summary["test_suites"][0]["build_ids"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert!(
        summary["total"]["suite_error"]
            .as_str()
            .unwrap()
            .contains("too large")
    );

    // Source branch: one existing and one new failure; the other existing one is fixed.
    let feature = f.change("feature", &[(".bigit-ci.yml", PARALLEL)], "feature");
    f.push(&pool, &f.developer, "feature", &feature).await;
    let head_pipeline = f.pipeline_for(&pool, &feature).await;
    let hid = head_pipeline["id"].as_i64().unwrap();
    run_with_reports(&pool, &token, |name| {
        Some(gz(&if name == "unit 1/2" {
            junit("models", &["old_failure", "new_failure"])
        } else {
            junit("views", &[])
        }))
    })
    .await;
    let report = matrix(
        &pool,
        &f,
        "GET",
        &format!("{}/pipelines/{hid}/test_report", f.base),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    assert_eq!(report["total_count"], 4);
    assert_eq!(report["failed_count"], 2);
    assert_eq!(report["success_count"], 2);
    let suite = &report["test_suites"][0];
    assert_eq!(suite["name"], "unit");
    let cases = suite["test_cases"].as_array().unwrap();
    assert_eq!(cases.len(), 2);
    assert_eq!(cases[0]["status"], "failed");
    assert_eq!(cases[0]["suite_name"], "models");
    assert_eq!(cases[0]["message"], "expected true");
    assert_eq!(cases[0]["system_output"], "boom & trace");
    assert_eq!(cases[0]["file"], "spec/old_failure.rb");
    // The job's own report and its artifact listing.
    let job = f.job(&pool, hid, "unit 1/2").await;
    let jid = job["id"].as_i64().unwrap();
    assert_eq!(job["artifacts"][0]["file_type"], "junit");
    assert!(job["artifacts"][0]["expire_at"].is_string());
    assert_eq!(job["user"]["id"], f.developer.user_id);
    assert_eq!(job["retryable"], true);
    assert_eq!(job["playable"], false);
    assert!(job["queued_duration"].is_number());
    let one = matrix(
        &pool,
        &f,
        "GET",
        &format!("{}/jobs/{jid}/test_report", f.base),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    assert_eq!(one["name"], "unit 1/2");
    assert_eq!(one["failed_count"], 2);

    // The merge request compares with the target branch's latest finished pipeline.
    let mr = ok(
        &pool,
        "POST",
        &format!("{}/merge_requests", f.base),
        &f.developer,
        json!({"source_branch":"feature","target_branch":"main","title":"Feature"}),
    )
    .await;
    let mr_report = matrix(
        &pool,
        &f,
        "GET",
        &format!(
            "{}/merge_requests/{}/test_report_summary",
            f.base, mr["iid"]
        ),
        json!(null),
        (&f.guest, 404),
        &f.reporter,
    )
    .await;
    assert_eq!(mr_report["status"], "parsed");
    assert_eq!(mr_report["head_pipeline_id"], hid);
    assert_eq!(mr_report["base_pipeline_id"], bid);
    assert_eq!(mr_report["new_failures_count"], 1);
    assert_eq!(mr_report["new_failures"][0]["name"], "new_failure");
    assert_eq!(mr_report["existing_failures_count"], 1);
    assert_eq!(mr_report["resolved_failures_count"], 1);
    assert_eq!(mr_report["total"]["count"], 4);
    // Hidden pipelines and jobs of other projects are 404.
    assert_eq!(
        code(
            &pool,
            "GET",
            &format!("{}/pipelines/999999/test_report", f.base),
            Some(&f.reporter),
            json!(null)
        )
        .await,
        404
    );
}

/// A tiny PNG.
fn png() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut e = png::Encoder::new(&mut out, 1, 1);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header()
            .unwrap()
            .write_image_data(&[0, 0, 0, 0])
            .unwrap();
    }
    out
}

/// A zip with one deflated entry followed by `stored` entries; `zip64` writes the ZIP64
/// end-of-central-directory record and locator as the runner's writer does past 65 535
/// entries.
fn archive(deflated: (&str, &[u8]), stored: &[(&str, &[u8])], zip64: bool) -> Vec<u8> {
    let mut out = Vec::new();
    let mut dir = Vec::new();
    let mut entry = |out: &mut Vec<u8>, name: &str, method: u16, data: &[u8], raw: &[u8]| {
        let offset = u32::try_from(out.len()).unwrap();
        let crc = crc32fast::hash(raw);
        let size = u32::try_from(raw.len()).unwrap();
        let csize = u32::try_from(data.len()).unwrap();
        let name_len = u16::try_from(name.len()).unwrap();
        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04, 20, 0, 0, 0]);
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&csize.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&name_len.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        dir.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02, 20, 0, 20, 0, 0, 0]);
        dir.extend_from_slice(&method.to_le_bytes());
        dir.extend_from_slice(&[0, 0, 0, 0]);
        dir.extend_from_slice(&crc.to_le_bytes());
        dir.extend_from_slice(&csize.to_le_bytes());
        dir.extend_from_slice(&size.to_le_bytes());
        dir.extend_from_slice(&name_len.to_le_bytes());
        dir.extend_from_slice(&[0u8; 12]);
        dir.extend_from_slice(&offset.to_le_bytes());
        dir.extend_from_slice(name.as_bytes());
    };
    let mut d = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    d.write_all(deflated.1).unwrap();
    let packed = d.finish().unwrap();
    entry(&mut out, deflated.0, 8, &packed, deflated.1);
    for (name, data) in stored {
        entry(&mut out, name, 0, data, data);
    }
    let n = 1 + stored.len() as u64;
    let dir_offset = out.len() as u64;
    out.extend_from_slice(&dir);
    if zip64 {
        let record_at = out.len() as u64;
        out.extend_from_slice(&[0x50, 0x4b, 0x06, 0x06]);
        out.extend_from_slice(&44u64.to_le_bytes());
        out.extend_from_slice(&[45, 0, 45, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&(dir.len() as u64).to_le_bytes());
        out.extend_from_slice(&dir_offset.to_le_bytes());
        out.extend_from_slice(&[0x50, 0x4b, 0x06, 0x07, 0, 0, 0, 0]);
        out.extend_from_slice(&record_at.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0, 0xff, 0xff, 0xff, 0xff]);
        out.extend_from_slice(&[0xff; 8]);
    } else {
        let n = u16::try_from(n).unwrap();
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06, 0, 0, 0, 0]);
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&u32::try_from(dir.len()).unwrap().to_le_bytes());
        out.extend_from_slice(&u32::try_from(dir_offset).unwrap().to_le_bytes());
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn artifact_files_are_streamed_safely(pool: PgPool) {
    let f = fixture(&pool, 97130, "team", "a:\n  script: [x]\n").await;
    let token = f.runner(&pool, &[], true).await;
    let p = f.web_pipeline(&pool, "main", json!([])).await;
    let pid = p["id"].as_i64().unwrap();
    let job = request_job(&pool, &token).await.unwrap();
    let jid = job["id"].as_i64().unwrap();
    let text = "line\n".repeat(2000);
    let image = png();
    let data = archive(
        ("dir/notes.txt", text.as_bytes()),
        &[
            ("index.html", b"<html><script>alert(1)</script></html>"),
            ("pixel.png", &image),
        ],
        true,
    );
    let r = upload(
        &pool,
        &job,
        &token_of(&job),
        "artifact_type=archive&expire_in=2%20days",
        &data,
    )
    .await;
    assert_eq!(r.status, 201, "{}", String::from_utf8_lossy(&r.body));
    finish(&pool, &job, "success", json!({})).await;
    let tree = ok(
        &pool,
        "GET",
        &format!("{}/jobs/{jid}/artifacts/tree", f.base),
        &f.reporter,
        json!(null),
    )
    .await;
    assert_eq!(tree["entries"].as_array().unwrap().len(), 3, "{tree}");
    let file = |path: &str| format!("{}/jobs/{jid}/artifacts/{path}", f.base);
    // Read with Reporter; hidden otherwise.
    for s in [None, Some(&f.outsider), Some(&f.guest)] {
        assert_eq!(
            code(&pool, "GET", &file("dir/notes.txt"), s, json!(null)).await,
            404
        );
    }
    let got = send(
        &pool,
        "GET",
        &file("dir/notes.txt"),
        Some(&f.reporter),
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(got.status, 200);
    assert_eq!(got.body, text.as_bytes());
    assert_eq!(got.header("content-length"), Some("10000"));
    assert!(
        got.header("content-disposition")
            .unwrap()
            .starts_with("attachment")
    );
    assert_eq!(got.header("x-content-type-options"), Some("nosniff"));
    assert!(
        got.header("content-security-policy")
            .unwrap()
            .contains("sandbox")
    );
    let html = send(
        &pool,
        "GET",
        &file("index.html"),
        Some(&f.reporter),
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(html.status, 200);
    assert!(
        html.header("content-disposition")
            .unwrap()
            .starts_with("attachment")
    );
    assert!(!html.header("content-type").unwrap().contains("html"));
    let img = send(
        &pool,
        "GET",
        &file("pixel.png"),
        Some(&f.reporter),
        &[],
        Body::empty(),
    )
    .await;
    assert_eq!(img.header("content-type"), Some("image/png"));
    assert!(
        img.header("content-disposition")
            .unwrap()
            .starts_with("inline")
    );
    assert_eq!(img.body, image);
    for (path, status) in [
        ("missing.txt", 404),
        ("dir", 404),
        ("dir/", 400),
        ("..%2Fescape", 400),
        ("dir/..%2F..%2Fx", 400),
    ] {
        assert_eq!(
            code(&pool, "GET", &file(path), Some(&f.reporter), json!(null)).await,
            status,
            "{path}"
        );
    }
    // GitLab's "latest artifacts of a ref" by job name.
    assert_eq!(f.pipeline(&pool, pid).await["status"], "success");
    let raw = format!("{}/jobs/artifacts/main/raw/dir/notes.txt?job=a", f.base);
    let by_ref = send(&pool, "GET", &raw, Some(&f.reporter), &[], Body::empty()).await;
    assert_eq!(by_ref.status, 200);
    assert_eq!(by_ref.body, text.as_bytes());
    for path in [
        format!("{}/jobs/artifacts/main/raw/dir/notes.txt?job=other", f.base),
        format!("{}/jobs/artifacts/nope/raw/dir/notes.txt?job=a", f.base),
    ] {
        assert_eq!(
            code(&pool, "GET", &path, Some(&f.reporter), json!(null)).await,
            404
        );
    }
    for s in [None, Some(&f.outsider), Some(&f.guest)] {
        assert_eq!(code(&pool, "GET", &raw, s, json!(null)).await, 404);
    }
    // Keep with Developer: the archive no longer expires.
    let j = f.job(&pool, pid, "a").await;
    assert!(j["artifacts_expire_at"].is_string());
    let kept = matrix(
        &pool,
        &f,
        "POST",
        &format!("{}/jobs/{jid}/artifacts/keep", f.base),
        json!(null),
        (&f.reporter, 403),
        &f.developer,
    )
    .await;
    assert_eq!(kept["artifacts_expire_at"], Value::Null);
    assert_eq!(kept["artifacts"][0]["file_type"], "archive");
    // Delete with Maintainer.
    let del = format!("{}/jobs/{jid}/artifacts", f.base);
    for s in [None, Some(&f.outsider)] {
        assert_eq!(code(&pool, "DELETE", &del, s, json!(null)).await, 404);
    }
    assert_eq!(
        code(&pool, "DELETE", &del, Some(&f.developer), json!(null)).await,
        403
    );
    assert_eq!(
        code(&pool, "DELETE", &del, Some(&f.maintainer), json!(null)).await,
        204
    );
    assert_eq!(
        code(&pool, "DELETE", &del, Some(&f.maintainer), json!(null)).await,
        404
    );
    assert_eq!(
        code(
            &pool,
            "GET",
            &file("dir/notes.txt"),
            Some(&f.reporter),
            json!(null)
        )
        .await,
        404
    );
    let gone = f.job(&pool, pid, "a").await;
    assert_eq!(gone["artifacts"], json!([]));
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn coverage_and_pipeline_fields(pool: PgPool) {
    let ci = "test:\n  script: [x]\n  coverage: '/Total: (\\d+\\.\\d+)%/'\n";
    let f = fixture(&pool, 97131, "team", ci).await;
    let token = f.runner(&pool, &[], true).await;
    let p = f.web_pipeline(&pool, "main", json!([])).await;
    let pid = p["id"].as_i64().unwrap();
    let job = request_job(&pool, &token).await.unwrap();
    let log = "Total: 10.00%\n\u{1b}[32mTotal: 87.25%\u{1b}[0m\n";
    assert_eq!(
        append(&pool, &job, 0, log).await.status,
        StatusCode::ACCEPTED
    );
    let r = update(
        &pool,
        &job,
        "success",
        json!({"checksum": format!("crc32:{:08x}", crc32fast::hash(log.as_bytes()))}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let j = f.job(&pool, pid, "test").await;
    assert_eq!(j["coverage"], 87.25);
    assert_eq!(j["runner"]["tag_list"], json!([]));
    let got = f.pipeline(&pool, pid).await;
    assert_eq!(got["coverage"], 87.25);
    assert_eq!(got["commit_title"], "Initial");
    assert!(got["queued_duration"].is_number());
}

/// The status icon of a project row: the default branch's newest pipeline, only for
/// callers who can read the project's pipelines.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn project_lists_carry_the_default_branch_pipeline(pool: PgPool) {
    let f = fixture(&pool, 97132, "team", "test:\n  script: [x]\n").await;
    let listed = async |s: &TestSession, path: &str| -> Value {
        ok(&pool, "GET", path, s, json!(null))
            .await
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"] == f.id)
            .cloned()
            .unwrap_or_else(|| panic!("{path} does not list the project"))
    };
    // No pipeline yet: nothing to show.
    let none = listed(&f.reporter, "/projects").await;
    assert!(none.get("last_pipeline").is_none());

    let old = f.web_pipeline(&pool, "main", json!([])).await["id"].clone();
    let new = f.web_pipeline(&pool, "main", json!([])).await["id"].clone();
    assert!(new.as_i64() > old.as_i64());
    let group = format!("/groups/{}/projects", f.group_id);
    for path in ["/projects", group.as_str()] {
        let row = listed(&f.reporter, path).await;
        assert_eq!(
            row["last_pipeline"],
            json!({"id": new, "status": "pending", "warnings": false}),
            "{path}"
        );
        // Guests see the project but not its pipelines.
        let row = listed(&f.guest, path).await;
        assert!(row.get("last_pipeline").is_none(), "{path}");
    }
    let r = call(&pool, "GET", "/projects", Some(&f.outsider), json!(null)).await;
    assert!(r.json().as_array().unwrap().iter().all(|p| p["id"] != f.id));
    assert_eq!(
        code(&pool, "GET", "/projects", None, json!(null)).await,
        404
    );
    // The developer's contributed projects, on their profile.
    let issues = format!("{}/issues", f.base);
    let issue = json!({"title": "A contribution"});
    ok(&pool, "POST", &issues, &f.developer, issue).await;
    let user: String = sqlx::query_scalar("SELECT username::text FROM users WHERE id=$1")
        .bind(f.developer.user_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let row = listed(
        &f.reporter,
        &format!("/users/{user}/projects?contributed=true"),
    )
    .await;
    assert_eq!(row["last_pipeline"]["id"], new);

    // Other branches, tags of the same name and AI task pipelines do not count.
    for change in [
        "UPDATE ci_pipelines SET ref='topic' WHERE id=$1",
        "UPDATE ci_pipelines SET ref='main',tag=true WHERE id=$1",
        "UPDATE ci_pipelines SET tag=false,source='ai' WHERE id=$1",
    ] {
        sqlx::query(change)
            .bind(new.as_i64())
            .execute(&pool)
            .await
            .unwrap();
        let row = listed(&f.reporter, "/projects").await;
        assert_eq!(row["last_pipeline"]["id"], old, "{change}");
    }
    sqlx::query("UPDATE ci_pipelines SET status='success',warnings=true WHERE id=$1")
        .bind(old.as_i64())
        .execute(&pool)
        .await
        .unwrap();
    let row = listed(&f.reporter, "/projects").await;
    assert_eq!(
        row["last_pipeline"],
        json!({"id": old, "status": "success", "warnings": true})
    );
    // With CI/CD turned off the pipelines are hidden from everyone.
    sqlx::query("UPDATE projects SET ci_enabled=false WHERE id=$1")
        .bind(f.id)
        .execute(&pool)
        .await
        .unwrap();
    let row = listed(&f.owner, "/projects").await;
    assert!(row.get("last_pipeline").is_none());
    // A single project carries no preview.
    let one = ok(&pool, "GET", &f.base, &f.owner, json!(null)).await;
    assert!(one.get("last_pipeline").is_none());
}

async fn set_password(pool: &PgPool, user: i64, password: &str) {
    let hash = bigit_crypto::hash_password(password.to_owned().into())
        .await
        .unwrap();
    sqlx::query("UPDATE users SET password_hash=$2 WHERE id=$1")
        .bind(user)
        .bind(hash.expose_secret())
        .execute(pool)
        .await
        .unwrap();
}

/// A variable's value is shown to a Maintainer who types their own password, every time;
/// nobody and nothing else gets it.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn values_are_revealed_only_with_the_password(pool: PgPool) {
    let _argon = crate::identity::tests::argon_serial().await;
    let f = fixture(&pool, 97133, "team", PIPE).await;
    let secret = "s3cret-value\nsecond line";
    let right = "correct horse battery 42";
    let project = format!("{}/variables", f.base);
    let group = format!("/groups/{}/variables", f.group_id);
    for (list, key, env, value) in [
        (&project, "TOKEN", "*", secret),
        (&project, "TOKEN", "production", "production-value"),
        (&group, "SHARED", "*", "group-value"),
    ] {
        let new = json!({"key": key, "value": value, "environment_scope": env});
        ok(&pool, "POST", list, &f.owner, new).await;
    }
    for user in [&f.maintainer, &f.developer] {
        set_password(&pool, user.user_id, right).await;
    }
    let token = format!("{project}/TOKEN/reveal");
    let shared = format!("{group}/SHARED/reveal");
    let ask = async |path: &str, s: Option<&TestSession>, password: &str| {
        call(&pool, "POST", path, s, json!({"password": password})).await
    };

    for path in [&token, &shared] {
        for (who, status) in [
            (None, 404),
            (Some(&f.outsider), 404),
            (Some(&f.developer), 403),
        ] {
            let r = ask(path, who, right).await;
            assert_eq!(r.status.as_u16(), status, "{path}");
        }
        let r = ask(path, Some(&f.maintainer), "not the password").await;
        assert_eq!(r.status.as_u16(), 401);
        assert_eq!(r.json()["code"], "wrong_password");
        assert_eq!(ask(path, Some(&f.maintainer), "").await.status, 400);
    }
    let r = ask(&token, Some(&f.maintainer), right).await;
    assert_eq!(r.json(), json!({"value": secret}));
    assert_eq!(r.headers["cache-control"], "no-store");
    let r = ask(&shared, Some(&f.maintainer), right).await;
    assert_eq!(r.json(), json!({"value": "group-value"}));
    let scoped = format!("{token}?environment_scope=production");
    let r = ask(&scoped, Some(&f.maintainer), right).await;
    assert_eq!(r.json(), json!({"value": "production-value"}));
    for missing in [
        format!("{project}/SHARED/reveal"),
        format!("{token}?environment_scope=staging"),
    ] {
        let r = ask(&missing, Some(&f.maintainer), right).await;
        assert_eq!(r.status.as_u16(), 404, "{missing}");
    }

    // Sudo mode does not stand in for the password.
    sqlx::query("UPDATE sessions SET sudo_until=now()+interval '9 minutes' WHERE user_id=$1")
        .bind(f.maintainer.user_id)
        .execute(&pool)
        .await
        .unwrap();
    let r = ask(&token, Some(&f.maintainer), "not the password").await;
    assert_eq!(r.status.as_u16(), 401);
    // Nor does an API token, whatever its scope and with the right password.
    let user = f.maintainer.user_id;
    let api = crate::authorization_tests::tokens::token_of(&pool, user, &["api"], "live").await;
    let r = send(
        &pool,
        "POST",
        &token,
        None,
        &[
            ("content-type", "application/json".into()),
            ("private-token", api),
        ],
        Body::from(json!({"password": right}).to_string()),
    )
    .await;
    assert_eq!(r.status.as_u16(), 401);
    // A locked account: even the right password is refused, with the time left.
    sqlx::query("UPDATE users SET locked_until=now()+interval '5 minutes' WHERE id=$1")
        .bind(user)
        .execute(&pool)
        .await
        .unwrap();
    let r = ask(&token, Some(&f.maintainer), right).await;
    assert_eq!(r.status.as_u16(), 429);
    assert_eq!(r.json()["code"], "account_locked");
    assert!(r.headers.contains_key("retry-after"));

    // Every reveal is audited, never with the value; lists still have no values.
    let audited: Vec<(String, i64, Value)> = sqlx::query_as(
        "SELECT entity_type,actor_id,details FROM audit_events WHERE action='ci_variable.reveal' ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        audited,
        [
            ("project", "TOKEN"),
            ("group", "SHARED"),
            ("project", "TOKEN")
        ]
        .map(|(kind, key)| (kind.to_owned(), user, json!({"key": key})))
    );
    for list in [&project, &group] {
        let rows = ok(&pool, "GET", list, &f.owner, json!(null)).await;
        assert!(rows[0].get("value").is_none());
    }
}
