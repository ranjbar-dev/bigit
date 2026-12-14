//! Test report views (JUnit, CI-12): per pipeline (GitLab's `test_report` and
//! `test_report_summary`), per job, and the merge request comparison with the target
//! branch. Read with Reporter, like pipelines. Only failed and errored cases are stored,
//! so suites list those; passing and skipped cases are counted.
use super::*;
use axum::{Json, extract::Path};
use bigit_db::ci::reports as store;
use std::collections::{BTreeMap, HashSet};

/// Cases returned by one pipeline report.
const MAX_REPORT_CASES: i64 = 5000;
/// New failures listed in a merge request report.
const MAX_NEW_FAILURES: usize = 100;

pub(crate) fn register(mut app: axum::Router) -> axum::Router {
    app = api::pipeline_test_report(app, pipeline_report);
    app = api::pipeline_test_report_summary(app, pipeline_summary);
    app = api::job_test_report(app, job_report);
    api::merge_request_test_report(app, merge_request_report)
}

/// GitLab groups parallel jobs (`rspec 1/3`, `rspec 2/3`) into one suite.
pub(crate) fn suite_name(job: &str) -> &str {
    if let Some((base, last)) = job.rsplit_once(' ')
        && let Some((i, n)) = last.split_once('/')
        && !i.is_empty()
        && !n.is_empty()
        && i.bytes().all(|b| b.is_ascii_digit())
        && n.bytes().all(|b| b.is_ascii_digit())
        && !base.is_empty()
    {
        return base;
    }
    job
}

#[derive(Default)]
struct Totals {
    time: f64,
    count: i64,
    success: i64,
    failed: i64,
    skipped: i64,
    error: i64,
    suite_error: Option<String>,
    truncated: bool,
    build_ids: Vec<i64>,
}

impl Totals {
    fn add(&mut self, job: i64, report: &serde_json::Value) {
        self.build_ids.push(job);
        if report["valid"].as_bool() != Some(true) {
            let reason = report["error"].as_str().unwrap_or("invalid report");
            self.suite_error
                .get_or_insert_with(|| format!("JUnit report of job {job}: {reason}"));
            return;
        }
        let n = |k: &str| report[k].as_i64().unwrap_or(0);
        self.time += report["time"].as_f64().unwrap_or(0.0);
        self.count += n("total");
        self.success += n("success");
        self.failed += n("failed");
        self.skipped += n("skipped");
        self.error += n("error");
        self.truncated |= report["truncated"].as_bool().unwrap_or(false);
    }

    fn merge(&mut self, o: &Totals) {
        self.time += o.time;
        self.count += o.count;
        self.success += o.success;
        self.failed += o.failed;
        self.skipped += o.skipped;
        self.error += o.error;
        if self.suite_error.is_none() {
            self.suite_error.clone_from(&o.suite_error);
        }
    }

    fn view(&self) -> api::TestTotals {
        api::TestTotals {
            time: self.time,
            count: self.count,
            success: self.success,
            failed: self.failed,
            skipped: self.skipped,
            error: self.error,
            suite_error: self.suite_error.clone(),
        }
    }
}

/// Suites of a pipeline, by suite name.
async fn suites(pool: &PgPool, pipeline: i64) -> Result<BTreeMap<String, Totals>> {
    let rows = store::pipeline_reports(pool, pipeline)
        .await
        .map_err(internal)?;
    let mut out: BTreeMap<String, Totals> = BTreeMap::new();
    for r in &rows {
        out.entry(suite_name(&r.job_name).to_owned())
            .or_default()
            .add(r.job_id, &r.report);
    }
    Ok(out)
}

fn case_view(c: store::Case) -> api::TestCase {
    api::TestCase {
        status: c.status,
        name: c.name,
        classname: c.classname,
        file: c.file,
        execution_time: c.execution_time,
        message: c.message,
        system_output: c.system_output,
        suite_name: c.suite,
        job_id: c.job_id,
    }
}

fn suite_view(name: String, t: &Totals, cases: Vec<api::TestCase>) -> api::TestSuite {
    let truncated = t.truncated || (cases.len() as i64) < t.failed + t.error;
    api::TestSuite {
        name,
        total_time: t.time,
        total_count: t.count,
        success_count: t.success,
        failed_count: t.failed,
        skipped_count: t.skipped,
        error_count: t.error,
        suite_error: t.suite_error.clone(),
        truncated,
        build_ids: t.build_ids.clone(),
        test_cases: cases,
    }
}

async fn pipeline_of(a: &Authorized, ctx: &Ctx, pid: i64) -> Result<()> {
    db::pipeline_basics(&a.pool, pid)
        .await
        .map_err(internal)?
        .filter(|p| p.project_id == ctx.project.id)
        .map(|_| ())
        .ok_or(HIDDEN)
}

async fn pipeline_report(
    a: Authorized,
    Path((id, pid)): Path<(String, i64)>,
) -> Result<Json<api::TestReport>> {
    let ctx = project(&a, &id, REPORTER).await?;
    pipeline_of(&a, &ctx, pid).await?;
    let suites = suites(&a.pool, pid).await?;
    let jobs: Vec<i64> = suites.values().flat_map(|t| t.build_ids.clone()).collect();
    // At most `MAX_REPORT_CASES` rows are read, not every stored failure.
    let cases = store::cases(&a.pool, &jobs, MAX_REPORT_CASES)
        .await
        .map_err(internal)?;
    let mut total = Totals::default();
    let mut out = Vec::with_capacity(suites.len());
    for (name, t) in suites {
        total.merge(&t);
        let mine: Vec<api::TestCase> = cases
            .iter()
            .filter(|c| t.build_ids.contains(&c.job_id))
            .cloned()
            .map(case_view)
            .collect();
        out.push(suite_view(name, &t, mine));
    }
    Ok(Json(api::TestReport {
        total_time: total.time,
        total_count: total.count,
        success_count: total.success,
        failed_count: total.failed,
        skipped_count: total.skipped,
        error_count: total.error,
        test_suites: out,
    }))
}

async fn pipeline_summary(
    a: Authorized,
    Path((id, pid)): Path<(String, i64)>,
) -> Result<Json<api::TestReportSummary>> {
    let ctx = project(&a, &id, REPORTER).await?;
    pipeline_of(&a, &ctx, pid).await?;
    let suites = suites(&a.pool, pid).await?;
    let mut total = Totals::default();
    let test_suites = suites
        .into_iter()
        .map(|(name, t)| {
            total.merge(&t);
            api::TestSuiteSummary {
                name,
                total_time: t.time,
                total_count: t.count,
                success_count: t.success,
                failed_count: t.failed,
                skipped_count: t.skipped,
                error_count: t.error,
                build_ids: t.build_ids,
                suite_error: t.suite_error,
            }
        })
        .collect();
    Ok(Json(api::TestReportSummary {
        total: total.view(),
        test_suites,
    }))
}

async fn job_report(
    a: Authorized,
    Path((id, jid)): Path<(String, i64)>,
) -> Result<Json<api::TestSuite>> {
    let ctx = project(&a, &id, REPORTER).await?;
    let job = db::job(&a.pool, ctx.project.id, jid)
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let artifact = bigit_db::ci::files::artifact(&a.pool, jid, "junit")
        .await
        .map_err(internal)?
        .ok_or(HIDDEN)?;
    let mut t = Totals::default();
    t.add(jid, &artifact.report.unwrap_or_default());
    let cases = store::cases(&a.pool, &[jid], i64::MAX)
        .await
        .map_err(internal)?
        .into_iter()
        .map(case_view)
        .collect();
    Ok(Json(suite_view(job.name, &t, cases)))
}

type Key = (String, String, String);

async fn merge_request_report(
    a: Authorized,
    Path((id, iid)): Path<(String, i64)>,
) -> Result<Json<api::MergeRequestTestReport>> {
    let p = crate::merge_requests::project(&a, &id, false).await?;
    let m = crate::merge_requests::readable(&a, &p, iid).await?;
    let ctx = project(&a, &id, REPORTER).await?;
    let head = db::latest_for_sha(&a.pool, ctx.project.id, &m.head_sha, &m.source_branch, m.id)
        .await
        .map_err(internal)?
        .map(|(pid, _)| pid);
    let mut report = api::MergeRequestTestReport {
        status: "not_found".into(),
        head_pipeline_id: head,
        base_pipeline_id: None,
        total: Totals::default().view(),
        new_failures: Vec::new(),
        new_failures_count: 0,
        existing_failures_count: 0,
        resolved_failures_count: 0,
    };
    let Some(head) = head else {
        return Ok(Json(report));
    };
    let suites = suites(&a.pool, head).await?;
    if suites.is_empty() {
        return Ok(Json(report));
    }
    let mut total = Totals::default();
    let mut names = BTreeMap::new();
    for (name, t) in &suites {
        total.merge(t);
        for job in &t.build_ids {
            names.insert(*job, name.clone());
        }
    }
    let jobs: Vec<i64> = names.keys().copied().collect();
    // The comparison counts every failure of the head pipeline.
    let cases = store::cases(&a.pool, &jobs, i64::MAX)
        .await
        .map_err(internal)?;
    let base = store::latest_branch_pipeline(&a.pool, ctx.project.id, &m.target_branch)
        .await
        .map_err(internal)?
        .filter(|b| *b != head);
    let base_keys: HashSet<Key> = match base {
        Some(b) => store::failure_keys(&a.pool, b)
            .await
            .map_err(internal)?
            .into_iter()
            .map(|(job, class, name)| (suite_name(&job).to_owned(), class, name))
            .collect(),
        None => HashSet::new(),
    };
    let mut head_keys: HashSet<Key> = HashSet::new();
    for c in cases {
        let suite = names.get(&c.job_id).cloned().unwrap_or_default();
        let key = (suite, c.classname.clone(), c.name.clone());
        if base_keys.contains(&key) {
            report.existing_failures_count += 1;
        } else {
            report.new_failures_count += 1;
            if report.new_failures.len() < MAX_NEW_FAILURES {
                report.new_failures.push(case_view(c));
            }
        }
        head_keys.insert(key);
    }
    report.resolved_failures_count =
        i64::try_from(base_keys.difference(&head_keys).count()).unwrap_or(i64::MAX);
    report.status = "parsed".into();
    report.base_pipeline_id = base;
    report.total = total.view();
    Ok(Json(report))
}

#[cfg(test)]
mod tests {
    use super::suite_name;

    #[test]
    fn parallel_jobs_share_a_suite() {
        assert_eq!(suite_name("rspec 1/3"), "rspec");
        assert_eq!(suite_name("rspec unit 10/12"), "rspec unit");
        assert_eq!(suite_name("rspec"), "rspec");
        assert_eq!(suite_name("a /3"), "a /3");
        assert_eq!(suite_name("1/3"), "1/3");
    }
}
