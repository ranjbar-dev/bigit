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
    assert!(groups(&pool, dev, 0, 10).await?.is_empty());
    assert!(projects(&pool, dev, 0, 10).await?.is_empty());
    add_member(&pool, owner, "group", root_id, dev, 30).await?;
    add_member(&pool, owner, "group", child_id, dev, 10).await?;
    add_member(&pool, owner, "project", p.id, dev, 20).await?;
    let page = groups(&pool, dev, root_id, 1).await?;
    assert_eq!((page[0].id, page[0].level), (child_id, 30));
    assert_eq!(
        project(&pool, dev, Lookup::Path("root/child/app"))
            .await?
            .unwrap()
            .level,
        30
    );
    assert_eq!(projects(&pool, dev, 0, 1).await?[0].level, 30);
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
