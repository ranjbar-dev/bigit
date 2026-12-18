use super::*;
use serde_json::json;

const SEED: &[u8] = b"seed";

/// Every encrypted column in the schema must be rotated by `rotate-key`, and the app role
/// (which the command runs as) must be able to rewrite it. A new `*_enc` column fails
/// here until it is added to `SealedColumn::ALL`.
#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn every_encrypted_column_is_rotated(pool: PgPool) {
    let mut registered: Vec<String> = SealedColumn::ALL
        .iter()
        .map(|c| format!("{}.{}", c.table(), c.column()))
        .collect();
    registered.sort();
    let schema = ops::encrypted_columns(&pool).await.unwrap();
    assert_eq!(
        schema, registered,
        "every bytea *_enc column needs rotation support in bigit_db::ops::SealedColumn"
    );
    let mut writable: Vec<(&str, &str)> = SealedColumn::ALL
        .iter()
        .map(|c| (c.table(), c.column()))
        .collect();
    writable.extend([
        ("jobs", "payload"),
        ("invitations", "token_hash"),
        ("password_resets", "token_hash"),
        ("email_changes", "token_hash"),
    ]);
    for (table, column) in writable {
        let ok = sqlx::query_scalar!(
            r#"SELECT has_column_privilege('bigit_app', $1::text, $2::text, 'SELECT, UPDATE') AS "ok!""#,
            format!("public.{table}"),
            column
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(ok, "bigit_app cannot update {table}.{column}");
    }
}

struct Seeded {
    user: i64,
    ids: Vec<(SealedColumn, i64)>,
    recipient_job: i64,
    links: Vec<(TokenPurpose, i64, String)>,
    sent_invite: (i64, Vec<u8>),
    foreign_hook: i64,
}

async fn insert_job(pool: &PgPool, state: &str, payload: serde_json::Value) -> i64 {
    sqlx::query_scalar!(
        "INSERT INTO jobs(kind,payload,state) VALUES('send_email',$1,$2) RETURNING id",
        payload,
        state
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn seed(pool: &PgPool, old: &MasterKey) -> Seeded {
    let user = sqlx::query_scalar!(
        "INSERT INTO users(username,email,name,state,totp_secret_enc)
            VALUES('alice','alice@example.test','Alice','active',$1) RETURNING id",
        SEED
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let ns = sqlx::query_scalar!(
        "INSERT INTO namespaces(kind,path,full_path,owner_user_id,depth)
            VALUES('user','alice','alice',$1,1) RETURNING id",
        user
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let project = sqlx::query_scalar!(
        "INSERT INTO projects(namespace_id,name,path,full_path) VALUES($1,'p','p','alice/p') RETURNING id",
        ns
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let schedule = sqlx::query_scalar!(
        "INSERT INTO ci_pipeline_schedules(project_id,description,ref,cron,owner_id)
            VALUES($1,'nightly','main','0 1 * * *',$2) RETURNING id",
        project,
        user
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let sha = "a".repeat(40);
    let mut ids = vec![(SealedColumn::UserTotp, user)];
    ids.push((
        SealedColumn::CiVariable,
        sqlx::query_scalar!(
            "INSERT INTO ci_variables(scope_type,scope_id,key,value_enc) VALUES('project',$1,'K',$2) RETURNING id",
            project,
            SEED
        )
        .fetch_one(pool)
        .await
        .unwrap(),
    ));
    ids.push((
        SealedColumn::CiScheduleVariable,
        sqlx::query_scalar!(
            "INSERT INTO ci_schedule_variables(schedule_id,key,value_enc) VALUES($1,'K',$2) RETURNING id",
            schedule,
            SEED
        )
        .fetch_one(pool)
        .await
        .unwrap(),
    ));
    ids.push((
        SealedColumn::CiPipelineVariables,
        sqlx::query_scalar!(
            "INSERT INTO ci_pipelines(project_id,iid,ref,sha,source,status,info,variables_enc)
                VALUES($1,1,'main',$2,'web','created','{}',$3) RETURNING id",
            project,
            sha,
            SEED
        )
        .fetch_one(pool)
        .await
        .unwrap(),
    ));
    ids.push((
        SealedColumn::CiPipelineRequestVariables,
        sqlx::query_scalar!(
            "INSERT INTO ci_pipeline_requests(project_id,ref,tag,sha,source,user_id,variables_enc)
                VALUES($1,'main',false,$2,'push',$3,$4) RETURNING id",
            project,
            sha,
            user,
            SEED
        )
        .fetch_one(pool)
        .await
        .unwrap(),
    ));
    ids.push((
        SealedColumn::WebhookSecret,
        sqlx::query_scalar!(
            "INSERT INTO webhooks(scope_type,scope_id,url,secret_enc)
                VALUES('project',$1,'https://example.test/hook',$2) RETURNING id",
            project,
            SEED
        )
        .fetch_one(pool)
        .await
        .unwrap(),
    ));
    ids.push((
        SealedColumn::MirrorCredentials,
        sqlx::query_scalar!(
            "INSERT INTO mirrors(project_id,direction,url,auth_method,credentials_enc,interval_minutes,created_by)
                VALUES($1,'pull','https://example.test/r.git','password',$2,60,$3) RETURNING id",
            project,
            SEED,
            user
        )
        .fetch_one(pool)
        .await
        .unwrap(),
    ));
    ids.push((
        SealedColumn::ImportCredentials,
        sqlx::query_scalar!(
            "INSERT INTO imports(project_id,source,source_url,credentials_enc,created_by)
                VALUES($1,'gitlab','https://example.test',$2,$3) RETURNING id",
            project,
            SEED,
            user
        )
        .fetch_one(pool)
        .await
        .unwrap(),
    ));
    ids.push((
        SealedColumn::TelegramBot,
        sqlx::query_scalar!(
            "INSERT INTO telegram_bot(id,token_enc,bot_id,username) VALUES(1,$1,1,'bigit_bot') RETURNING id",
            SEED
        )
        .fetch_one(pool)
        .await
        .unwrap(),
    ));
    assert_eq!(ids.len(), SealedColumn::ALL.len());
    for &(column, id) in &ids {
        let sealed = old
            .seal_column(column.table(), column.column(), id, b"plain value")
            .unwrap();
        assert!(
            ops::replace_sealed(pool, column, id, SEED, &sealed)
                .await
                .unwrap()
        );
    }
    // A value sealed with an unrelated key: reported, never touched.
    let foreign_hook = sqlx::query_scalar!(
        "INSERT INTO webhooks(scope_type,scope_id,url,secret_enc)
            VALUES('project',$1,'https://example.test/other',$2) RETURNING id",
        project,
        SEED
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let stranger = MasterKey::generate().unwrap();
    let sealed = stranger
        .seal_column("webhooks", "secret_enc", foreign_hook, b"x")
        .unwrap();
    ops::replace_sealed(
        pool,
        SealedColumn::WebhookSecret,
        foreign_hook,
        SEED,
        &sealed,
    )
    .await
    .unwrap();

    let recipient_job = insert_job(
        pool,
        "queued",
        json!({"event":"email_changed","user_id":user,"recipient":"x"}),
    )
    .await;
    let sealed = old
        .seal_previous_address(recipient_job, "old@example.test")
        .unwrap();
    assert!(
        ops::replace_recipient(pool, recipient_job, "x", &sealed)
            .await
            .unwrap()
    );

    let hash = |t: Result<secrecy::SecretString, bigit_crypto::Error>| {
        digest(t.unwrap().expose_secret()).to_vec()
    };
    let mut links = Vec::new();
    let invite = sqlx::query_scalar!(
        "INSERT INTO invitations(email,target_type,target_id,token_hash,expires_at)
            VALUES('bob@example.test','user',$1,$2,now()+interval '1 day') RETURNING id",
        user,
        hash(old.invite_token("n-invite"))
    )
    .fetch_one(pool)
    .await
    .unwrap();
    insert_job(
        pool,
        "queued",
        json!({"event":"invitation","invite_id":invite,"nonce":"n-invite"}),
    )
    .await;
    links.push((TokenPurpose::Invitation, invite, "n-invite".to_owned()));
    let reset = sqlx::query_scalar!(
        "INSERT INTO password_resets(user_id,token_hash,expires_at)
            VALUES($1,$2,now()+interval '30 minutes') RETURNING id",
        user,
        hash(old.reset_token("n-reset"))
    )
    .fetch_one(pool)
    .await
    .unwrap();
    insert_job(
        pool,
        "dead",
        json!({"event":"reset","reset_id":reset,"nonce":"n-reset"}),
    )
    .await;
    links.push((TokenPurpose::PasswordReset, reset, "n-reset".to_owned()));
    sqlx::query!(
        "INSERT INTO email_changes(user_id,email,token_hash,expires_at)
            VALUES($1,'new@example.test',$2,now()+interval '30 minutes')",
        user,
        hash(old.email_token("n-email"))
    )
    .execute(pool)
    .await
    .unwrap();
    insert_job(
        pool,
        "queued",
        json!({"event":"confirm_email","user_id":user,"nonce":"n-email"}),
    )
    .await;
    links.push((TokenPurpose::EmailChange, user, "n-email".to_owned()));
    // A mail already sent: its recipient holds the old-key link, so the hash stays.
    let sent_hash = hash(old.invite_token("n-sent"));
    let sent = sqlx::query_scalar!(
        "INSERT INTO invitations(email,target_type,target_id,token_hash,expires_at)
            VALUES('carol@example.test','user',$1,$2,now()+interval '1 day') RETURNING id",
        user,
        sent_hash
    )
    .fetch_one(pool)
    .await
    .unwrap();
    insert_job(
        pool,
        "completed",
        json!({"event":"invitation","invite_id":sent,"nonce":"n-sent"}),
    )
    .await;
    Seeded {
        user,
        ids,
        recipient_job,
        links,
        sent_invite: (sent, sent_hash),
        foreign_hook,
    }
}

async fn stored_hash(pool: &PgPool, purpose: TokenPurpose, target: i64) -> Vec<u8> {
    match purpose {
        TokenPurpose::Invitation => {
            sqlx::query_scalar!("SELECT token_hash FROM invitations WHERE id=$1", target)
                .fetch_one(pool)
                .await
        }
        TokenPurpose::PasswordReset => {
            sqlx::query_scalar!("SELECT token_hash FROM password_resets WHERE id=$1", target)
                .fetch_one(pool)
                .await
        }
        TokenPurpose::EmailChange => {
            sqlx::query_scalar!(
                "SELECT token_hash FROM email_changes WHERE user_id=$1",
                target
            )
            .fetch_one(pool)
            .await
        }
    }
    .unwrap()
}

async fn value(pool: &PgPool, column: SealedColumn, id: i64) -> Vec<u8> {
    ops::sealed_batch(pool, column, id - 1, 1)
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.id == id)
        .unwrap()
        .value
}

#[sqlx::test(migrations = "../bigit-db/migrations")]
async fn rotates_every_sealed_value_and_resumes(pool: PgPool) {
    let old = MasterKey::generate().unwrap();
    let new = MasterKey::generate().unwrap();
    let s = seed(&pool, &old).await;

    // --check only counts.
    let check = run(&pool, &old, &new, true).await.unwrap();
    assert_eq!(check.sealed_rotated(), 10);
    assert_eq!(check.unreadable(), 1);
    assert_eq!(check.links.rotated, 3);
    assert!(
        old.open_column(
            "users",
            "totp_secret_enc",
            s.user,
            &value(&pool, SealedColumn::UserTotp, s.user).await
        )
        .is_ok()
    );

    // An interrupted rotation: one column already moved by an earlier run.
    let (first, id) = s.ids[2];
    let early = new
        .seal_column(first.table(), first.column(), id, b"plain value")
        .unwrap();
    let before = value(&pool, first, id).await;
    assert!(
        ops::replace_sealed(&pool, first, id, &before, &early)
            .await
            .unwrap()
    );

    let report = run(&pool, &old, &new, false).await.unwrap();
    assert_eq!(report.sealed_rotated(), 9);
    assert_eq!(report.unreadable(), 1);
    assert_eq!(report.links.rotated, 3);
    let tally = |c: SealedColumn| report.columns.iter().find(|(x, _)| *x == c).unwrap().1;
    assert_eq!(tally(first).current, 1);
    assert_eq!(tally(SealedColumn::WebhookSecret).unreadable, 1);

    for &(column, id) in &s.ids {
        let v = value(&pool, column, id).await;
        assert_eq!(
            new.open_column(column.table(), column.column(), id, &v)
                .unwrap(),
            b"plain value",
            "{column:?}"
        );
        assert!(
            old.open_column(column.table(), column.column(), id, &v)
                .is_err()
        );
    }
    let recipient = ops::sealed_recipients(&pool, 0, 10).await.unwrap();
    assert_eq!(recipient.len(), 1);
    assert_eq!(recipient[0].id, s.recipient_job);
    assert_eq!(
        new.previous_address(s.recipient_job, &recipient[0].recipient)
            .unwrap()
            .expose_secret(),
        "old@example.test"
    );
    for (purpose, target, nonce) in &s.links {
        let expected = match purpose {
            TokenPurpose::Invitation => new.invite_token(nonce),
            TokenPurpose::PasswordReset => new.reset_token(nonce),
            TokenPurpose::EmailChange => new.email_token(nonce),
        }
        .unwrap();
        assert_eq!(
            stored_hash(&pool, *purpose, *target).await,
            digest(expected.expose_secret()).to_vec()
        );
    }
    assert_eq!(
        stored_hash(&pool, TokenPurpose::Invitation, s.sent_invite.0).await,
        s.sent_invite.1
    );
    let foreign = value(&pool, SealedColumn::WebhookSecret, s.foreign_hook).await;
    assert!(
        new.open_column("webhooks", "secret_enc", s.foreign_hook, &foreign)
            .is_err()
    );
    let audited = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM audit_events WHERE action='admin.rotate_key' AND actor_id IS NULL"#
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(audited, 1);

    // Running again changes nothing; the check reports nothing left on the old key.
    let again = run(&pool, &old, &new, false).await.unwrap();
    assert_eq!(again.sealed_rotated(), 0);
    assert_eq!(again.links.rotated, 0);
    assert_eq!(again.links.current, 3);
    sqlx::query!("DELETE FROM webhooks WHERE id=$1", s.foreign_hook)
        .execute(&pool)
        .await
        .unwrap();
    let done = run(&pool, &old, &new, true).await.unwrap();
    assert_eq!(done.sealed_rotated() + done.unreadable(), 0);
}

#[test]
fn options() {
    let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        parse(&args(&["--old", "a", "--new", "b", "--check"])).unwrap(),
        Options {
            old: "a".into(),
            new: "b".into(),
            check: true
        }
    );
    assert!(parse(&args(&["--old", "a"])).is_err());
    assert!(parse(&args(&["--old", "a", "--new", "b", "--force"])).is_err());
    assert!(parse(&args(&["--old", "a", "--old", "b", "--new", "c"])).is_err());
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a");
    MasterKey::create_file(&a).unwrap();
    let same = Options {
        old: a.clone(),
        new: a.clone(),
        check: false,
    };
    assert!(load_keys(&same).is_err());
    let b = dir.path().join("b");
    MasterKey::create_file(&b).unwrap();
    assert!(
        load_keys(&Options {
            old: a,
            new: b,
            check: false
        })
        .is_ok()
    );
}
