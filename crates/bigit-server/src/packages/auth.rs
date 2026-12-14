//! Credentials of the package endpoints and the permission decision.
//!
//! Package clients authenticate with tokens only (passwords are never accepted: every
//! account with a second factor must use a token anyway, SECURITY.md §2):
//!
//! * `Authorization: Bearer <token>` (npm `_authToken`), `Authorization: <token>` (cargo),
//!   `Authorization: Basic base64(<any user>:<token>)` (curl `--user`, npm `_auth`);
//! * `JOB-TOKEN: <CI_JOB_TOKEN>`, and GitLab's `PRIVATE-TOKEN` / `DEPLOY-TOKEN` headers.
//!
//! The token is a PAT (`read_package`/`write_package`, or `read_api`/`api`), a project or
//! deploy token with package scopes, or `CI_JOB_TOKEN`. An unknown token counts against
//! the strict per-address bucket. The decision itself is
//! [`bigit_registry::packages::policy::decide`].
use axum::http::{HeaderMap, StatusCode as Status, header};
use base64::{Engine, engine::general_purpose::STANDARD};
use bigit_crypto::digest;
use bigit_db::{
    PgPool, identity,
    packages::{self as db, Target},
    registry as regdb,
};
use bigit_registry::packages::policy::{self, Credential, Decision, Need, Subject};
use secrecy::{ExposeSecret, SecretString};

/// An authenticated package client.
#[derive(Debug, Clone)]
pub(crate) struct Principal {
    pub user: i64,
    pub username: String,
    pub credential: Credential,
    /// The project of a project, deploy or job token.
    pub project: Option<i64>,
    /// The job of `CI_JOB_TOKEN`.
    pub job: Option<i64>,
}

/// Why authentication failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthError {
    /// No credential was presented.
    Missing,
    /// Unknown, expired, revoked or malformed.
    Invalid,
    Throttled,
    Internal,
}

const PREFIXES: [&str; 4] = ["bgt_", "bgp_", "bgd_", "bgj_"];

fn token_like(text: &str) -> bool {
    PREFIXES.iter().any(|p| text.starts_with(p))
        && text.len() <= 512
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The one token presented, `Ok(None)` without any, `Err` when malformed or when more
/// than one credential header is present.
pub(crate) fn presented(headers: &HeaderMap) -> Result<Option<SecretString>, ()> {
    let mut found: Vec<String> = Vec::new();
    for name in ["job-token", "private-token", "deploy-token"] {
        let mut all = headers.get_all(name).iter();
        if let Some(v) = all.next() {
            if all.next().is_some() {
                return Err(());
            }
            found.push(v.to_str().map_err(|_| ())?.trim().to_owned());
        }
    }
    let mut auth = headers.get_all(header::AUTHORIZATION).iter();
    if let Some(v) = auth.next() {
        if auth.next().is_some() {
            return Err(());
        }
        let v = v.to_str().map_err(|_| ())?.trim();
        let token = match v.split_once(' ') {
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("bearer") => rest.trim().to_owned(),
            Some((scheme, rest)) if scheme.eq_ignore_ascii_case("basic") => {
                if rest.len() > 1024 {
                    return Err(());
                }
                let decoded = STANDARD.decode(rest.trim()).map_err(|_| ())?;
                let text = String::from_utf8(decoded).map_err(|_| ())?;
                text.split_once(':').ok_or(())?.1.to_owned()
            }
            Some(_) => return Err(()),
            // cargo sends the token as configured, without a scheme.
            None => v.to_owned(),
        };
        found.push(token);
    }
    match found.len() {
        0 => Ok(None),
        1 => {
            let token = found.pop().ok_or(())?;
            if token_like(&token) {
                Ok(Some(token.into()))
            } else {
                Err(())
            }
        }
        _ => Err(()),
    }
}

fn throttle_key(ip: &str) -> String {
    format!("{:x?}", digest(&format!("packages|{ip}|invalid-token")))
}

/// Authenticate the request's token.
pub(crate) async fn authenticate(
    pool: &PgPool,
    headers: &HeaderMap,
    ip: &str,
) -> Result<Principal, AuthError> {
    let token = match presented(headers) {
        Ok(Some(t)) => t,
        Ok(None) => return Err(AuthError::Missing),
        Err(()) => return refuse(pool, ip).await,
    };
    match resolve(pool, &token).await {
        Ok(Some(p)) => Ok(p),
        Ok(None) => refuse(pool, ip).await,
        Err(e) => {
            tracing::error!(error = %e, "package credential lookup failed");
            Err(AuthError::Internal)
        }
    }
}

async fn refuse(pool: &PgPool, ip: &str) -> Result<Principal, AuthError> {
    match identity::throttle(pool, &throttle_key(ip), identity::Limit::STRICT).await {
        Ok(w) if !w.allowed => Err(AuthError::Throttled),
        Ok(_) => Err(AuthError::Invalid),
        Err(_) => Err(AuthError::Internal),
    }
}

async fn resolve(
    pool: &PgPool,
    token: &SecretString,
) -> Result<Option<Principal>, bigit_db::Error> {
    let secret = token.expose_secret();
    let hash = digest(secret);
    if secret.starts_with("bgt_") {
        let Some(p) = bigit_db::tokens::resolve(pool, &hash).await? else {
            return Ok(None);
        };
        let has = |s: &str| p.scopes.iter().any(|x| x == s);
        let Some(username) = regdb::active_user(pool, p.user_id).await? else {
            return Ok(None);
        };
        return Ok(Some(Principal {
            user: p.user_id,
            username,
            credential: Credential::Personal {
                read: has("read_package") || has("read_api"),
                write: has("write_package") || has("api"),
            },
            project: None,
            job: None,
        }));
    }
    let Some(c) = regdb::project_credential(pool, &hash).await? else {
        return Ok(None);
    };
    let Some(username) = regdb::active_user(pool, c.user_id).await? else {
        return Ok(None);
    };
    let has = |s: &str| c.scopes.iter().any(|x| x == s);
    let (read, write) = (has("read_package"), has("write_package"));
    let credential = match c.kind.as_str() {
        "deploy" => Credential::Deploy { read, write },
        "project" => Credential::Project { read, write },
        "job" => Credential::Job { read },
        _ => return Ok(None),
    };
    Ok(Some(Principal {
        user: c.user_id,
        username,
        credential,
        project: Some(c.project_id),
        job: c.job_id,
    }))
}

impl Principal {
    /// Whether the scopes allow `need` at all (checked before any lookup).
    pub(crate) fn scoped(&self, need: Need) -> bool {
        policy::scoped(self.credential, need)
    }

    /// A project with this principal's level.
    pub(crate) async fn target(
        &self,
        pool: &PgPool,
        project: i64,
    ) -> Result<Option<Target>, Status> {
        db::target(pool, project, self.user)
            .await
            .map_err(|_| Status::INTERNAL_SERVER_ERROR)
    }

    /// A project by full path with this principal's level.
    pub(crate) async fn target_by_path(
        &self,
        pool: &PgPool,
        path: &str,
    ) -> Result<Option<Target>, Status> {
        db::target_by_path(pool, path, self.user)
            .await
            .map_err(|_| Status::INTERNAL_SERVER_ERROR)
    }

    /// The decision for `need` on `target`.
    pub(crate) fn decide(&self, target: &Target, need: Need) -> Decision {
        policy::decide(
            self.credential,
            Subject {
                packages_enabled: target.packages_enabled,
                archived: target.archived,
                internal: target.visibility == "internal",
                level: target.level,
                own_project: self.project == Some(target.id),
            },
            need,
        )
    }

    /// Whether the principal may see a namespace (a cargo index, an npm scope): group
    /// members (Guest+), any signed-in user on an internal group, the owner of a user
    /// namespace; a project-bound token only the namespaces above its project.
    pub(crate) async fn sees(&self, pool: &PgPool, ns: &db::Namespace) -> Result<bool, Status> {
        match self.project {
            Some(project) => db::project_in(pool, project, ns.id)
                .await
                .map_err(|_| Status::INTERNAL_SERVER_ERROR),
            None => Ok(ns.level >= 10 || (ns.group_id.is_some() && ns.visibility == "internal")),
        }
    }

    /// The pipeline of the job token's job.
    pub(crate) async fn pipeline(&self, pool: &PgPool) -> Option<i64> {
        match self.job {
            Some(job) => db::job_pipeline(pool, job).await.ok().flatten(),
            None => None,
        }
    }

    /// Count a publish against the principal's hourly bucket (600 per hour).
    pub(crate) async fn limit_publish(&self, pool: &PgPool) -> Result<bool, Status> {
        let key = format!(
            "{:x?}",
            digest(&format!("package-publish|user|{}", self.user))
        );
        identity::throttle(
            pool,
            &key,
            identity::Limit {
                max: 600,
                window_seconds: 3600,
            },
        )
        .await
        .map(|w| w.allowed)
        .map_err(|_| Status::INTERNAL_SERVER_ERROR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, HeaderValue::from_str(v).unwrap());
        }
        h
    }

    #[test]
    fn credential_forms() {
        let t = "bgt_abc123";
        let basic = format!("Basic {}", STANDARD.encode(format!("anyone:{t}")));
        let bearer = format!("Bearer {t}");
        for h in [
            headers(&[("authorization", &bearer)]),
            headers(&[("authorization", t)]),
            headers(&[("authorization", &basic)]),
            headers(&[("job-token", "bgt_abc123")]),
            headers(&[("private-token", t)]),
        ] {
            assert_eq!(
                presented(&h)
                    .unwrap()
                    .map(|s| s.expose_secret().to_owned())
                    .as_deref(),
                Some(t)
            );
        }
        assert!(presented(&HeaderMap::new()).unwrap().is_none());
        for bad in [
            headers(&[("authorization", "Bearer nope")]),
            headers(&[("authorization", "Digest x")]),
            headers(&[("authorization", "Basic !!!")]),
            headers(&[("authorization", &bearer), ("authorization", &bearer)]),
            headers(&[("authorization", &bearer), ("job-token", t)]),
            headers(&[("authorization", "bgt_a b")]),
        ] {
            assert!(presented(&bad).is_err());
        }
    }
}
