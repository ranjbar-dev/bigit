//! User profiles (GitLab: `/<username>` and `/users/<username>/…`): any signed-in user sees
//! who somebody is, and of their projects, groups and activity only what they could open
//! themselves. Unknown, pending and ghost accounts are 404.
use super::*;
use bigit_db::people as list;
use bigit_server::people_api as api;
use time::{Date, Duration, OffsetDateTime};

pub(super) fn register(mut app: Router) -> Router {
    app = api::user_profile(app, profile);
    app = api::user_calendar(app, calendar);
    app = api::user_events(app, events);
    app = api::user_projects(app, projects);
    api::user_groups(app, groups)
}

async fn person(a: &Authorized, username: &str) -> Result<list::Person> {
    if username.is_empty() || username.len() > 63 {
        return Err(HIDDEN);
    }
    list::person(&a.pool, username)
        .await
        .map_err(|_| DB)?
        .ok_or(HIDDEN)
}

async fn profile(a: Authorized, Path(username): Path<String>) -> Result<Json<api::UserProfile>> {
    let p = person(&a, &username).await?;
    Ok(Json(api::UserProfile {
        id: p.id,
        username: p.username,
        name: p.name,
        avatar_path: p.avatar_path,
        is_bot: p.is_bot,
        state: p.state,
        created_at: p.created_at,
    }))
}

async fn calendar(
    a: Authorized,
    Path(username): Path<String>,
) -> Result<Json<api::ContributionCalendar>> {
    let p = person(&a, &username).await?;
    let days = list::calendar(&a.pool, a.viewer, p.id)
        .await
        .map_err(|_| DB)?;
    let to = OffsetDateTime::now_utc().date();
    let from = to
        .replace_year(to.year() - 1)
        .unwrap_or(to - Duration::days(365));
    let text = |d: Date| format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day());
    Ok(Json(api::ContributionCalendar {
        from: text(from),
        to: text(to),
        total: days.iter().map(|d| d.count).sum(),
        days: days
            .into_iter()
            .map(|d| api::ContributionDay {
                date: d.day,
                count: d.count,
            })
            .collect(),
    }))
}

async fn events(
    a: Authorized,
    Path(username): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = person(&a, &username).await?;
    let (before, limit) = page.bounds()?;
    let rows = list::events(&a.pool, a.viewer, p.id, before, limit)
        .await
        .map_err(|_| DB)?;
    // Commit titles come from the repositories: small object reads, off the runtime.
    let items =
        crate::refs::storage::run(move || Ok(rows.into_iter().map(event).collect::<Vec<_>>()))
            .await?;
    page.response(items, |e| e.id, uri)
}

fn event(e: list::Event) -> api::ActivityEvent {
    let push = e.target_type == "project";
    let note = e.target_type == "note";
    let refs = if push {
        refs(e.project_id, &e.updates)
    } else {
        Vec::new()
    };
    api::ActivityEvent {
        id: e.id,
        action: match e.action.as_str() {
            "push" => "pushed".into(),
            "created" => "opened".into(),
            _ => e.action,
        },
        target_type: if push {
            "push".into()
        } else if note {
            e.noteable_type.unwrap_or_else(|| "issue".into())
        } else {
            e.target_type
        },
        created_at: e.created_at,
        project: api::ActivityProject {
            id: e.project_id,
            name: e.project_name,
            full_path: e.project_path,
        },
        iid: e.iid,
        title: e.title,
        note_id: e.target_id.filter(|_| note),
        refs,
    }
}

fn refs(project: i64, updates: &serde_json::Value) -> Vec<api::ActivityRef> {
    let root = crate::refs::storage::root(project).ok();
    let reader = root
        .as_ref()
        .and_then(|root| bigit_git::read::Reader::open(root).ok());
    // An all-zero ID stands for "no commit": the ref was created or removed.
    let commit_id = |update: &serde_json::Value, key: &str| {
        let sha = update[key].as_str()?;
        sha.bytes().any(|b| b != b'0').then(|| sha.to_owned())
    };
    updates
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|update| {
            let full = update["ref_name"].as_str()?;
            let (kind, name) = match full.strip_prefix("refs/heads/") {
                Some(name) => ("branch", name.to_owned()),
                None => ("tag", full.strip_prefix("refs/tags/")?.to_owned()),
            };
            let before = commit_id(update, "old_sha");
            let after = commit_id(update, "new_sha");
            let commit = after.as_ref().filter(|_| kind == "branch").and_then(|sha| {
                let reader = reader.as_ref()?;
                reader.commit(reader.resolve(sha).ok()?).ok()
            });
            Some(api::ActivityRef {
                name,
                kind: kind.into(),
                change: match (&before, &after) {
                    (_, None) => "removed",
                    (None, _) => "created",
                    _ => "pushed",
                }
                .into(),
                more: match (&before, &commit) {
                    (Some(before), Some(commit)) => !commit.parent_ids.contains(before),
                    _ => false,
                },
                title: commit.map(|c| c.message.lines().next().unwrap_or_default().to_owned()),
                before,
                after,
            })
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Projects {
    #[serde(default)]
    contributed: bool,
    cursor: Option<i64>,
    per_page: Option<i64>,
}

async fn projects(
    a: Authorized,
    Path(username): Path<String>,
    Query(q): Query<Projects>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = person(&a, &username).await?;
    let page = Page {
        cursor: q.cursor,
        per_page: q.per_page,
    };
    let (after, limit) = page.bounds()?;
    let ids = if q.contributed {
        list::contributed(&a.pool, a.viewer, p.id).await
    } else {
        db::personal_projects(&a.pool, p.id).await
    }
    .map_err(|_| DB)?;
    let filter = db::ProjectFilter {
        ids: Some(&ids),
        ..Default::default()
    };
    let rows = db::projects(&a.pool, a.viewer, after, limit, &filter)
        .await
        .map_err(|_| DB)?;
    let mut items: Vec<Project> = rows.into_iter().map(project_json).collect();
    attach_members(&a.pool, "project", &mut items, |p| p.id, |p| &mut p.members).await?;
    page.response(items, |p| p.id, uri)
}

async fn groups(
    a: Authorized,
    Path(username): Path<String>,
    Query(page): Query<Page>,
    uri: OriginalUri,
) -> Result<Response> {
    let p = person(&a, &username).await?;
    let (after, limit) = page.bounds()?;
    let ids = list::groups(&a.pool, p.id).await.map_err(|_| DB)?;
    let rows = db::groups(&a.pool, a.viewer, after, limit, Some(&ids))
        .await
        .map_err(|_| DB)?;
    let mut items: Vec<Group> = rows.into_iter().map(group_json).collect();
    attach_members(&a.pool, "group", &mut items, |g| g.id, |g| &mut g.members).await?;
    page.response(items, |g| g.id, uri)
}
