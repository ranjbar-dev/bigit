//! `GET /users?search=`: user lookup for pickers (assignees, reviewers, members). Signed-in
//! callers only, rate-limited; returns public profile fields of active humans (never
//! e-mail addresses, state or admin flags, never blocked users or bots).
use super::*;
use crate::namespaces::Bucket;
use axum::extract::Query;
use serde::Deserialize;

pub(super) fn register(app: axum::Router) -> axum::Router {
    api::users_lookup(app, lookup)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    search: String,
    per_page: Option<i64>,
}

async fn lookup(a: Authorized, Query(p): Query<Params>) -> Result<Json<Vec<UserRef>>> {
    let search = p.search.trim().to_lowercase();
    let size = p.per_page.unwrap_or(20);
    if search.is_empty()
        || search.chars().count() > 64
        || search.chars().any(char::is_control)
        || !(1..=20).contains(&size)
    {
        return Err(BAD);
    }
    a.limit(Bucket::UserLookup).await?;
    let rows = bigit_db::issues::lookup(&a.pool, &search, size)
        .await
        .map_err(internal)?;
    Ok(Json(
        rows.into_iter()
            .map(|u| UserRef {
                id: u.id,
                username: u.username,
                name: u.name,
                avatar_path: u.avatar_path,
                is_bot: u.is_bot,
            })
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use crate::authorization_tests::request;
    use crate::identity::tests::signed_in;
    use axum::body::to_bytes;
    use bigit_db::PgPool;
    use serde_json::{Value, json};

    #[sqlx::test(migrations = "../bigit-db/migrations")]
    async fn lookup_is_private_and_prefix_only(pool: PgPool) {
        let me = signed_in(&pool, false, false).await;
        for (name, state, bot) in [
            ("Alice Example", "active", false),
            ("Alicia Blocked", "blocked", false),
            ("Ali Bot", "active", true),
            ("Bob Alison", "active", false),
        ] {
            let username = name.split(' ').next().unwrap().to_lowercase();
            sqlx::query!(
                "INSERT INTO users(username,email,name,state,is_bot) VALUES($1::text,$1::text||'@example.test',$2,$3,$4)",
                format!("{username}_{}", if bot { "bot" } else { state }),
                name,
                state,
                bot
            )
            .execute(&pool)
            .await
            .unwrap();
        }
        assert_eq!(
            request(&pool, "GET", "/users?search=ali", None, None, Value::Null)
                .await
                .status(),
            404
        );
        for bad in [
            "/users",
            "/users?search=",
            "/users?search=a&per_page=21",
            "/users?search=a&email=x",
        ] {
            assert_eq!(
                request(&pool, "GET", bad, Some(&me), None, Value::Null)
                    .await
                    .status(),
                400,
                "{bad}"
            );
        }
        let response = request(
            &pool,
            "GET",
            "/users?search=ALI",
            Some(&me),
            None,
            json!(null),
        )
        .await;
        assert_eq!(response.status(), 200);
        let found: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), 1 << 20).await.unwrap())
                .unwrap();
        let names: Vec<&str> = found
            .as_array()
            .unwrap()
            .iter()
            .map(|u| u["name"].as_str().unwrap())
            .collect();
        // Prefix of the username or the name only; blocked users and bots never appear.
        assert_eq!(names, ["Alice Example"]);
        let user = &found[0];
        let mut keys: Vec<&str> = user
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["avatar_path", "id", "is_bot", "name", "username"]);
        let by_name: Value = serde_json::from_slice(
            &to_bytes(
                request(
                    &pool,
                    "GET",
                    "/users?search=bob%20al",
                    Some(&me),
                    None,
                    Value::Null,
                )
                .await
                .into_body(),
                1 << 20,
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(by_name[0]["name"], "Bob Alison");
    }
}
