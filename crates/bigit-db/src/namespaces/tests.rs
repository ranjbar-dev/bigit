use super::*;

async fn user(pool: &PgPool, name: &str) -> Result<i64> {
    Ok(sqlx::query!("INSERT INTO users(username,email,name,state) VALUES ($1::text,$1::text || '@example.test',$1::text,'active') RETURNING id",name).fetch_one(pool).await?.id)
}

#[sqlx::test]
async fn inherited_access_and_audit(pool: PgPool) -> Result<()> {
    let owner = user(&pool, "owner").await?;
    let dev = user(&pool, "dev").await?;
    let root = create_group(&pool, owner, None, "Root".into(), "root").await?;
    let root_id = root.id;
    let child = create_group(&pool, owner, Some(root), "Child".into(), "child").await?;
    let child_id = child.id;
    let p = create_project(&pool, owner, child, "App".into(), "app", "private".into()).await?;
    assert!(groups(&pool, dev, 0, 10, None).await?.is_empty());
    assert!(
        projects(&pool, dev, 0, 10, &ProjectFilter::default())
            .await?
            .is_empty()
    );
    add_member(&pool, owner, "group", root_id, dev, 30).await?;
    add_member(&pool, owner, "group", child_id, dev, 10).await?;
    add_member(&pool, owner, "project", p.id, dev, 20).await?;
    let page = groups(&pool, dev, root_id, 1, None).await?;
    assert_eq!((page[0].id, page[0].level), (child_id, 30));
    assert_eq!(
        project(&pool, dev, Lookup::Path("root/child/app"))
            .await?
            .unwrap()
            .level,
        30
    );
    assert_eq!(
        projects(&pool, dev, 0, 1, &ProjectFilter::default()).await?[0].level,
        30
    );
    assert!(members(&pool, "project", p.id, dev, 10).await?.is_empty());
    sqlx::query!("UPDATE members SET expires_at=now() WHERE user_id=$1 AND source_type='group' AND source_id=$2",dev,root_id).execute(&pool).await?;
    assert_eq!(
        project(&pool, dev, Lookup::Id(p.id)).await?.unwrap().level,
        20
    );
    let collision = create_group(
        &pool,
        owner,
        group(&pool, owner, Lookup::Id(child_id)).await?,
        "Duplicate".into(),
        "app",
    )
    .await;
    assert!(collision.is_err_and(|e| is_conflict(&e)));
    let records = sqlx::query!("SELECT prev_hash,row_hash FROM audit_events ORDER BY id LIMIT 10")
        .fetch_all(&pool)
        .await?;
    assert_eq!(records.len(), 6);
    assert_eq!(records[0].prev_hash, vec![0u8; 32]);
    assert!(records.windows(2).all(|w| w[0].row_hash == w[1].prev_hash));
    assert!(
        sqlx::query!("DELETE FROM audit_events")
            .execute(&pool)
            .await
            .is_err()
    );
    Ok(())
}

/// A pool whose connections run as the application role, as the server and worker do in
/// production (the test database owner may do anything).
async fn app_pool(pool: &PgPool) -> Result<PgPool> {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .after_connect(|conn, _| {
            Box::pin(async move {
                sqlx::Executor::execute(conn, "SET ROLE bigit_app").await?;
                Ok(())
            })
        })
        .connect_with((*pool.connect_options()).clone())
        .await
}

/// Every group and project lifecycle operation works with the application role's grants:
/// renames and transfers (which drop and record redirect routes), archive, delete and
/// restore. A missing grant fails here as "permission denied", not in production.
#[sqlx::test]
async fn lifecycle_runs_as_the_application_role(pool: PgPool) -> Result<()> {
    use groups::{GroupChange, GroupOutcome};
    use lifecycle::{Change, Outcome};
    let owner = user(&pool, "owner").await?;
    let app = app_pool(&pool).await?;
    let root = create_group(&app, owner, None, "Root".into(), "root").await?;
    let root_id = root.id;
    let other = create_group(&app, owner, None, "Other".into(), "other").await?;
    let other_ns = other.namespace_id;
    let child = create_group(&app, owner, Some(root), "Child".into(), "child").await?;
    let child_id = child.id;
    let p = create_project(&app, owner, child, "App".into(), "app", "private".into()).await?;
    let rename = |path: &str| GroupChange::Update {
        name: None,
        path: Some(path.into()),
        description: None,
        visibility: None,
    };
    let applied = |o: GroupOutcome| matches!(o, GroupOutcome::Applied(_));
    // Rename, then take the old path back: the alias it left is dropped (DELETE).
    assert!(applied(
        groups::apply(&app, owner, root_id, rename("moved")).await?
    ));
    assert_eq!(groups::redirect(&app, "root").await?, Some(root_id));
    assert!(applied(
        groups::apply(&app, owner, root_id, rename("root")).await?
    ));
    assert_eq!(groups::redirect(&app, "root").await?, None);
    assert_eq!(groups::redirect(&app, "moved").await?, Some(root_id));
    // Transfer under another group and back to the top level.
    let to = Some(other_ns);
    assert!(applied(
        groups::apply(&app, owner, child_id, GroupChange::Transfer(to)).await?
    ));
    assert!(applied(
        groups::apply(&app, owner, child_id, GroupChange::Transfer(None)).await?
    ));
    assert!(applied(
        groups::apply(&app, owner, child_id, GroupChange::Delete).await?
    ));
    assert!(applied(
        groups::apply(&app, owner, child_id, GroupChange::Restore).await?
    ));
    // The project: rename, transfer, archive, delete and restore.
    let project_ok = |o: Outcome| matches!(o, Outcome::Applied(_));
    let update = Change::Update {
        name: None,
        path: Some("renamed".into()),
        visibility: None,
        merge: MergeSettings::default(),
    };
    assert!(project_ok(
        lifecycle::apply(&app, owner, p.id, update).await?
    ));
    assert_eq!(lifecycle::redirect(&app, "child/app").await?, Some(p.id));
    assert!(project_ok(
        lifecycle::apply(&app, owner, p.id, Change::Transfer(other_ns)).await?
    ));
    assert!(project_ok(
        lifecycle::apply(&app, owner, p.id, Change::Archive(true)).await?
    ));
    assert!(project_ok(
        lifecycle::apply(&app, owner, p.id, Change::Archive(false)).await?
    ));
    assert!(project_ok(
        lifecycle::apply(&app, owner, p.id, Change::Delete).await?
    ));
    assert!(project_ok(
        lifecycle::apply(&app, owner, p.id, Change::Restore).await?
    ));
    app.close().await;
    Ok(())
}
