//! Where an agent task's provider credential comes from and how the sandbox reaches the
//! provider (docs/AI_AGENTS.md §3, §4.2).
//!
//! In order of preference per backend:
//!
//! * `claude`: `anthropic_api_key_file` (sent as `x-api-key`), then
//!   `claude_oauth_token_file` (a `claude setup-token` token, sent as `Authorization:
//!   Bearer`); `codex`: `openai_api_key_file` (`Authorization: Bearer`). The credential
//!   stays in the job's gateway outside the sandbox; the sandbox gets the gateway's URL
//!   and a random per-task placeholder.
//! * Only with `allow_credential_in_sandbox = true` (unsafe, off by default): the
//!   interactive login directory (`claude_config`, `codex_config`), mounted into the
//!   sandbox because such a login refreshes its own tokens. Without the flag a task that
//!   would need it is refused.
//!
//! Credential files are read for every task (rotation needs no restart) and must not be
//! readable by group or others.

use super::gateway::{GATEWAY_PORT, GatewayConfig, Inject, Provider, header_safe};
use crate::config::{AgentConfig, check_private_file};
use crate::secret::Secret;
use bigit_core::ai::Backend;
use std::path::{Path, PathBuf};

/// How the task's CLI is authenticated.
#[derive(Debug, Clone)]
pub enum Delivery {
    /// The credential stays in the gateway (`bigit-runner egress-proxy --gateway-listen`).
    Gateway(GatewayConfig),
    /// UNSAFE: the operator's interactive login directory is mounted into the sandbox.
    InSandbox(PathBuf),
}

/// The credential plan of one task.
#[derive(Debug, Clone)]
pub struct Plan {
    pub delivery: Delivery,
    /// Extra sandbox environment: the gateway URL, the placeholder and CLI switches. It
    /// never holds a real credential.
    pub env: Vec<String>,
    /// Every real credential value the runner holds for this task: what the agent's
    /// work tree and output are scanned for.
    pub secrets: Vec<Secret>,
    /// For the job log.
    pub describe: &'static str,
}

impl Plan {
    pub fn in_sandbox(&self) -> bool {
        matches!(self.delivery, Delivery::InSandbox(_))
    }
}

/// A fresh random placeholder (256 bits from two v4 UUIDs' random bits, hex).
pub fn placeholder() -> Secret {
    Secret::new(format!(
        "bigit-placeholder-{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    ))
}

/// Reads a credential file: private to its owner, one printable value without spaces.
pub fn read_secret(path: &Path) -> Result<Secret, String> {
    check_private_file(path).map_err(|e| e.to_string())?;
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let value = raw.trim();
    if !header_safe(value) {
        return Err(format!(
            "{} does not contain a usable credential (one line, no spaces)",
            path.display()
        ));
    }
    Ok(Secret::new(value))
}

fn gateway_url(backend: Backend) -> String {
    let host = super::PROXY_ALIAS;
    match backend {
        Backend::Claude => format!("http://{host}:{GATEWAY_PORT}"),
        Backend::Codex => format!("http://{host}:{GATEWAY_PORT}/v1"),
    }
}

/// The sandbox environment for a gateway credential.
fn gateway_env(backend: Backend, inject: Inject, placeholder: &Secret) -> Vec<String> {
    let p = placeholder.expose();
    let host = super::PROXY_ALIAS;
    let mut env = vec![
        "BIGIT_AGENT_CREDENTIAL=gateway".to_owned(),
        // The gateway is reached directly, never through the egress proxy.
        format!("NO_PROXY={host}"),
        format!("no_proxy={host}"),
    ];
    match backend {
        Backend::Claude => {
            env.push(format!("ANTHROPIC_BASE_URL={}", gateway_url(backend)));
            // An API key placeholder goes in `Authorization: Bearer` (the gateway sends
            // the key as `x-api-key`); an OAuth token placeholder is presented as a
            // claude.ai login token so Claude Code sends the OAuth `anthropic-beta`
            // capability the upstream requires.
            env.push(match inject {
                Inject::XApiKey => format!("ANTHROPIC_AUTH_TOKEN={p}"),
                Inject::Bearer => format!("CLAUDE_CODE_OAUTH_TOKEN={p}"),
            });
            // No auto-update, telemetry, error reporting or feature-flag traffic: the
            // sandbox can reach nothing but the gateway anyway.
            env.push("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1".to_owned());
        }
        Backend::Codex => {
            env.push(format!("BIGIT_AGENT_GATEWAY_URL={}", gateway_url(backend)));
            env.push(format!("BIGIT_AGENT_GATEWAY_TOKEN={p}"));
        }
    }
    env
}

/// String values of a CLI login file that look like credentials: under a key naming a
/// token, key or secret, at least 16 characters.
fn login_values(v: &serde_json::Value, key: &str, out: &mut Vec<Secret>) {
    match v {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                login_values(v, k, out);
            }
        }
        serde_json::Value::Array(items) => {
            for v in items {
                login_values(v, key, out);
            }
        }
        serde_json::Value::String(s) => {
            let k = key.to_ascii_lowercase();
            if s.len() >= 16 && (k.contains("token") || k.contains("key") || k.contains("secret")) {
                out.push(Secret::new(s.clone()));
            }
        }
        _ => {}
    }
}

/// The credential values in an interactive login directory (scanned for afterwards).
pub fn login_secrets(dir: &Path) -> Vec<Secret> {
    let mut out = Vec::new();
    for name in [".credentials.json", ".claude.json", "auth.json"] {
        if let Ok(text) = std::fs::read_to_string(dir.join(name))
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&text)
        {
            login_values(&v, "", &mut out);
        }
    }
    out
}

/// Why a backend with only an interactive login is refused (fixed text for the job log).
pub fn refusal(backend: Backend) -> String {
    match backend {
        Backend::Claude => "Refusing to run: the claude backend has only an interactive login \
(claude_config), which would put its refresh token inside the agent sandbox. Configure \
anthropic_api_key_file or claude_oauth_token_file (claude setup-token) for this runner; see \
docs/AI_AGENTS.md section 3."
            .to_owned(),
        Backend::Codex => "Refusing to run: the codex backend has only an interactive login \
(codex_config), which would put its refresh token inside the agent sandbox. Configure \
openai_api_key_file for this runner; see docs/AI_AGENTS.md section 3."
            .to_owned(),
    }
}

/// The credential plan for a task on `backend`.
pub fn plan(cfg: &AgentConfig, backend: Backend) -> Result<Plan, String> {
    let (files, login): (Vec<(&Option<PathBuf>, Inject)>, &Option<PathBuf>) = match backend {
        Backend::Claude => (
            vec![
                (&cfg.anthropic_api_key_file, Inject::XApiKey),
                (&cfg.claude_oauth_token_file, Inject::Bearer),
            ],
            &cfg.claude_config,
        ),
        Backend::Codex => (
            vec![(&cfg.openai_api_key_file, Inject::Bearer)],
            &cfg.codex_config,
        ),
    };
    let configured = files
        .iter()
        .find_map(|(path, inject)| path.as_deref().map(|p| (p, *inject)));
    if cfg.fake_agent {
        // The fake agent talks to a gateway that contacts nothing. A configured file is
        // still read, so tests can check its value never reaches the sandbox.
        let (credential, inject) = match configured {
            Some((path, inject)) => (read_secret(path)?, inject),
            None => (placeholder(), Inject::Bearer),
        };
        let placeholder = placeholder();
        return Ok(Plan {
            env: gateway_env(backend, inject, &placeholder),
            secrets: vec![credential.clone()],
            delivery: Delivery::Gateway(GatewayConfig {
                provider: Provider::None,
                inject,
                placeholder,
                credential,
            }),
            describe: "credential gateway (fake agent: no provider is contacted)",
        });
    }
    if let Some((path, inject)) = configured {
        let credential = read_secret(path)?;
        let placeholder = placeholder();
        let provider = match backend {
            Backend::Claude => Provider::Anthropic,
            Backend::Codex => Provider::Openai,
        };
        return Ok(Plan {
            env: gateway_env(backend, inject, &placeholder),
            secrets: vec![credential.clone()],
            delivery: Delivery::Gateway(GatewayConfig {
                provider,
                inject,
                placeholder,
                credential,
            }),
            describe: "credential gateway (the sandbox holds no provider credential)",
        });
    }
    match login {
        Some(dir) if cfg.allow_credential_in_sandbox => Ok(Plan {
            env: vec![
                "BIGIT_AGENT_CREDENTIAL=login".to_owned(),
                "NO_PROXY=".to_owned(),
            ],
            secrets: login_secrets(dir),
            delivery: Delivery::InSandbox(dir.clone()),
            describe: "UNSAFE interactive login inside the sandbox (allow_credential_in_sandbox)",
        }),
        _ => Err(refusal(backend)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(dir: &Path, name: &str, content: &str) -> PathBuf {
        let p = dir.join(name);
        crate::config::write_private_file(&p, content.as_bytes()).unwrap();
        p
    }

    #[test]
    fn plans_prefer_gateway_credentials_and_refuse_logins_by_default() {
        let dir = tempfile::tempdir().unwrap();
        let key = file(dir.path(), "anthropic", "sk-ant-api03-KEYKEYKEYKEYKEY\n");
        let oauth = file(dir.path(), "oauth", "sk-ant-oat01-TOKENTOKENTOKEN");
        let openai = file(dir.path(), "openai", "sk-proj-OPENAIOPENAIOPENAI");
        let login = dir.path().join("login");
        std::fs::create_dir(&login).unwrap();
        std::fs::write(
            login.join(".credentials.json"),
            r#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-ACCESSACCESSACCESS","refreshToken":"sk-ant-ort01-REFRESHREFRESHREFRESH","expiresAt":1,"scopes":["user:inference"]}}"#,
        )
        .unwrap();

        let mut cfg = AgentConfig {
            anthropic_api_key_file: Some(key),
            claude_oauth_token_file: Some(oauth.clone()),
            openai_api_key_file: Some(openai),
            claude_config: Some(login.clone()),
            ..AgentConfig::default()
        };
        let p = plan(&cfg, Backend::Claude).unwrap();
        let Delivery::Gateway(g) = &p.delivery else {
            panic!("gateway expected")
        };
        assert_eq!(
            (g.provider, g.inject),
            (Provider::Anthropic, Inject::XApiKey)
        );
        assert_eq!(g.credential.expose(), "sk-ant-api03-KEYKEYKEYKEYKEY");
        let env = p.env.join("\n");
        assert!(env.contains("ANTHROPIC_BASE_URL=http://egress-proxy:8081"));
        assert!(env.contains(&format!("ANTHROPIC_AUTH_TOKEN={}", g.placeholder.expose())));
        assert!(env.contains("NO_PROXY=egress-proxy"));
        assert!(
            !env.contains("KEYKEY") && !env.contains("TOKENTOKEN"),
            "{env}"
        );
        assert_eq!(p.secrets.len(), 1);
        // Placeholders are fresh per task.
        let again = plan(&cfg, Backend::Claude).unwrap();
        let Delivery::Gateway(g2) = &again.delivery else {
            panic!()
        };
        assert_ne!(g.placeholder, g2.placeholder);

        cfg.anthropic_api_key_file = None;
        let p = plan(&cfg, Backend::Claude).unwrap();
        let Delivery::Gateway(g) = &p.delivery else {
            panic!()
        };
        assert_eq!(g.inject, Inject::Bearer);
        assert!(p.env.contains(&format!(
            "CLAUDE_CODE_OAUTH_TOKEN={}",
            g.placeholder.expose()
        )));

        let p = plan(&cfg, Backend::Codex).unwrap();
        let Delivery::Gateway(g) = &p.delivery else {
            panic!()
        };
        assert_eq!((g.provider, g.inject), (Provider::Openai, Inject::Bearer));
        assert!(
            p.env
                .contains(&"BIGIT_AGENT_GATEWAY_URL=http://egress-proxy:8081/v1".to_owned())
        );

        // Only an interactive login: refused unless explicitly allowed.
        cfg.claude_oauth_token_file = None;
        let err = plan(&cfg, Backend::Claude).unwrap_err();
        assert!(err.contains("claude setup-token"), "{err}");
        cfg.openai_api_key_file = None;
        assert!(plan(&cfg, Backend::Codex).is_err());
        cfg.allow_credential_in_sandbox = true;
        let p = plan(&cfg, Backend::Claude).unwrap();
        assert!(p.in_sandbox());
        let found: Vec<&str> = p.secrets.iter().map(Secret::expose).collect();
        assert!(
            found.contains(&"sk-ant-oat01-ACCESSACCESSACCESS"),
            "{found:?}"
        );
        assert!(
            found.contains(&"sk-ant-ort01-REFRESHREFRESHREFRESH"),
            "{found:?}"
        );
        // Still nothing configured for codex.
        assert!(plan(&cfg, Backend::Codex).is_err());

        // A broken credential file is an error, never an empty credential.
        let bad = file(dir.path(), "bad", "two words");
        cfg.anthropic_api_key_file = Some(bad);
        assert!(plan(&cfg, Backend::Claude).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn credential_files_must_be_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let key = file(dir.path(), "k", "sk-ant-api03-KEYKEYKEYKEYKEY");
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_secret(&key).is_err());
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read_secret(&key).is_ok());
    }

    #[test]
    fn fake_agent_reads_but_never_forwards() {
        let dir = tempfile::tempdir().unwrap();
        let key = file(dir.path(), "k", "sk-ant-api03-FAKEFAKEFAKEFAKE");
        let cfg = AgentConfig {
            fake_agent: true,
            anthropic_api_key_file: Some(key),
            ..AgentConfig::default()
        };
        let p = plan(&cfg, Backend::Claude).unwrap();
        let Delivery::Gateway(g) = &p.delivery else {
            panic!()
        };
        assert_eq!(g.provider, Provider::None);
        assert_eq!(p.secrets[0].expose(), "sk-ant-api03-FAKEFAKEFAKEFAKE");
        let fake = AgentConfig {
            fake_agent: true,
            ..AgentConfig::default()
        };
        assert!(plan(&fake, Backend::Codex).is_ok());
    }
}
