#![forbid(unsafe_code)]
use lettre::{
    Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    transport::smtp::{
        AsyncSmtpTransportBuilder,
        authentication::Credentials,
        client::{Certificate, CertificateStore, Tls, TlsParameters},
    },
};
use secrecy::{ExposeSecret, SecretString};
use std::{env, time::Duration};

#[derive(thiserror::Error, Debug)]
pub enum MailError {
    #[error("invalid mail configuration")]
    Configuration,
    #[error("message delivery failed")]
    Delivery,
}

pub fn valid_email(email: &str) -> bool {
    email.len() <= 254 && !email.chars().any(char::is_control) && email.parse::<Address>().is_ok()
}

/// Display name rules shared by account creation and profile updates.
pub fn valid_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 128 && !name.chars().any(char::is_control)
}

/// A username: 1-63 characters, letters, digits, `-` and `_`, starting with a letter or
/// digit, and not a reserved route or system account name.
pub fn valid_username(username: &str) -> bool {
    !username.is_empty()
        && username.len() <= 63
        && username.as_bytes()[0].is_ascii_alphanumeric()
        && username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !matches!(
            username.to_ascii_lowercase().as_str(),
            "api"
                | "dashboard"
                | "login"
                | "groups"
                | "projects"
                | "invite"
                | "password"
                | "explore"
                | "search"
                | "bigit-bot"
                | "ghost"
                | "new"
        )
}

pub fn valid_account(username: &str, email: &str, name: &str) -> bool {
    valid_username(username) && valid_email(email) && valid_name(name)
}

pub fn origin() -> String {
    env::var("BIGIT__EXTERNAL_URL")
        .unwrap_or_else(|_| "https://bgit.nshub.net".into())
        .trim_end_matches('/')
        .to_owned()
}

pub fn invite_url(token: &SecretString) -> SecretString {
    format!("{}/invite/{}", origin(), token.expose_secret()).into()
}

/// Subject and text of the security messages that carry no link. Also sent to a connected
/// Telegram account.
pub fn alert(event: &str) -> Option<(&'static str, &'static str)> {
    Some(match event {
        "email_changed" => (
            "BGit email address changed",
            "Your primary email address was changed. Other sessions have been signed out. If you did not request this change, contact your administrator.",
        ),
        "password_changed" => (
            "BGit password changed",
            "Your password was changed and your other sessions have been signed out. Contact your administrator if this was unexpected.",
        ),
        "impersonation" => (
            "BGit administrator access",
            "An administrator started a read-only session for your account. You can review and revoke active sessions in your security settings.",
        ),
        "factors_reset" => (
            "BGit two-factor authentication reset",
            "An administrator reset your two-factor authentication. All sessions and personal access tokens have been revoked. Contact your administrator if this was unexpected.",
        ),
        "admin_granted" => (
            "BGit administrator access granted",
            "An administrator gave your account administrator access to this BGit instance. Contact your administrator if this was unexpected.",
        ),
        "admin_revoked" => (
            "BGit administrator access removed",
            "An administrator removed administrator access from your account. Your account is now a regular account.",
        ),
        "email_set_by_admin" => (
            "BGit email address changed by an administrator",
            "An administrator set this address as the primary email address of your BGit account. All sessions have been signed out. Contact your administrator if this was unexpected.",
        ),
        "passkey_changed" => (
            "BGit passkeys changed",
            "A passkey was added to or removed from your account. Review your security settings and contact your administrator if this was unexpected.",
        ),
        "keys_changed" => (
            "BGit keys changed",
            "An SSH or GPG key was added to or removed from your account. Review your keys and contact your administrator if this was unexpected.",
        ),
        "new_token" => (
            "New BGit personal access token",
            "A personal access token was created for your account. If this was unexpected, revoke it in your profile and contact your administrator.",
        ),
        "new_mcp_token" => (
            "New BGit MCP token",
            "A token that lets an AI client act for your account was created. If this was unexpected, revoke it in your profile and contact your administrator.",
        ),
        "mcp_token_expiry" => (
            "BGit MCP token expiring",
            "An MCP token of your account expires in seven days. Review your tokens in your BGit profile.",
        ),
        "token_expiry" => (
            "BGit personal access token expiring",
            "A personal access token expires in seven days. Review your tokens in your BGit profile.",
        ),
        "lock" => (
            "Your BGit account was locked",
            "Too many failed attempts locked your account for 30 minutes. Contact your administrator if you did not try to sign in.",
        ),
        "login" => (
            "New sign-in to BGit",
            "Your account was used to sign in. If this was unexpected, revoke the session and contact your administrator.",
        ),
        "totp" => (
            "BGit two-factor authentication enabled",
            "Two-factor authentication was enabled for your account. Contact your administrator if this was unexpected.",
        ),
        "totp_disabled" => (
            "BGit two-factor authentication disabled",
            "The authenticator app (TOTP) was removed from your account and its recovery codes no longer work. Your other sessions have been signed out. Contact your administrator if this was unexpected.",
        ),
        "recovery_codes" => (
            "BGit recovery codes regenerated",
            "New two-factor recovery codes were generated for your account; the previous codes no longer work. Contact your administrator if this was unexpected.",
        ),
        "telegram_connected" => (
            "Telegram connected to your BGit account",
            "A Telegram account was connected and now receives your notifications. If this was unexpected, disconnect it in your profile and contact your administrator.",
        ),
        _ => return None,
    })
}

/// Where a security message's button leads: the page that shows what changed.
fn review(event: &str) -> Option<(&'static str, &'static str)> {
    Some(match event {
        "login" | "impersonation" => ("Review active sessions", "/-/profile/sessions"),
        "keys_changed" => ("Review SSH keys", "/-/profile/ssh-keys"),
        "new_mcp_token" | "mcp_token_expiry" => ("Review MCP tokens", "/-/profile/mcp"),
        "new_token" | "token_expiry" => ("Review access tokens", "/-/profile/tokens"),
        "factors_reset" | "passkey_changed" | "totp" | "totp_disabled" | "recovery_codes" => {
            ("Review security settings", "/-/profile/security")
        }
        "telegram_connected" => ("Review Telegram settings", "/-/profile/telegram"),
        _ => return None,
    })
}

/// Subject and content of an account email.
fn account_page(
    name: Option<&str>,
    event: &str,
    token: Option<&SecretString>,
) -> Result<(&'static str, Page), MailError> {
    let greeting = name.map(str::to_owned);
    if let Some(token) = token {
        let token = token.expose_secret();
        let (subject, heading, intro, button, url, outro) = match event {
            "confirm_email" => (
                "Confirm your BGit email address",
                "Confirm your email address",
                "You asked to use this address for your BGit account. Sign in to that account and open the link below within 30 minutes to confirm it.",
                "Confirm email address",
                format!("{}/-/profile/account#confirm_email={token}", origin()),
                "If you did not ask for this, you can ignore this email. Nothing changes until the address is confirmed.",
            ),
            "reset" => (
                "Reset password instructions",
                "Reset your password",
                "Someone, hopefully you, asked to reset the password of your BGit account. To choose a new password, open the link below within 30 minutes.",
                "Choose a new password",
                format!("{}/password/reset#{token}", origin()),
                "If you did not ask for this, you can ignore this email. Your password stays the same until you open the link and choose a new one.",
            ),
            "invitation" => (
                "Your BGit invitation",
                "Welcome to BGit",
                "An administrator created a BGit account for you. Open the link below within 24 hours to choose a password and finish setting it up.",
                "Set up your account",
                format!("{}/invite/{token}", origin()),
                "If you did not expect an invitation, you can ignore this email.",
            ),
            _ => return Err(MailError::Configuration),
        };
        return Ok((
            subject,
            Page {
                heading: heading.into(),
                greeting,
                intro: vec![intro.into()],
                button: Some((button.into(), url)),
                show_address: true,
                outro: vec![outro.into()],
                footer: "You are receiving this email because this address was entered for a BGit account."
                    .into(),
                ..Page::default()
            },
        ));
    }
    if event == "pipeline_failed" {
        return Ok((
            "BGit pipeline failed",
            Page {
                tone: Tone::Bad,
                heading: "Your pipeline has failed".into(),
                greeting,
                intro: vec![
                    "A pipeline you started has failed. Open BGit to see the failed jobs.".into(),
                ],
                button: Some(("Open BGit".into(), format!("{}/dashboard", origin()))),
                footer: "You are receiving this email because you started this pipeline.".into(),
                settings: true,
                ..Page::default()
            },
        ));
    }
    let (subject, text) = alert(event).ok_or(MailError::Configuration)?;
    Ok((
        subject,
        Page {
            heading: subject.into(),
            greeting,
            intro: vec![text.into()],
            button: review(event)
                .map(|(label, path)| (label.into(), format!("{}{path}", origin()))),
            footer:
                "This is a security notification about your BGit account. It can’t be turned off."
                    .into(),
            ..Page::default()
        },
    ))
}

enum Transport {
    Smtp(AsyncSmtpTransport<Tokio1Executor>),
    #[cfg(feature = "capture")]
    Capture(lettre::transport::stub::AsyncStubTransport),
}

pub struct Mailer {
    transport: Transport,
    from: lettre::message::Mailbox,
}

/// A relay with a private certificate: STARTTLS stays mandatory and the certificate
/// must chain to the given CA only, not to the public web PKI.
fn private_relay(host: &str, ca_pem: &[u8]) -> Result<AsyncSmtpTransportBuilder, MailError> {
    let tls = TlsParameters::builder(host.to_owned())
        .certificate_store(CertificateStore::None)
        .add_root_certificate(Certificate::from_pem(ca_pem).map_err(|_| MailError::Configuration)?)
        .build_rustls()
        .map_err(|_| MailError::Configuration)?;
    Ok(AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host).tls(Tls::Required(tls)))
}

impl Mailer {
    pub fn load() -> Result<Self, MailError> {
        let host = env::var("BIGIT__SMTP__HOST").map_err(|_| MailError::Configuration)?;
        let port = env::var("BIGIT__SMTP__PORT")
            .unwrap_or_else(|_| "587".into())
            .parse::<u16>()
            .map_err(|_| MailError::Configuration)?;
        let transport =
            if host == "mailpit" && port == 1025 && origin().starts_with("http://localhost:") {
                AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
            } else if let Some(file) = env::var_os("BIGIT__SMTP__CA_FILE") {
                let pem = std::fs::read(file).map_err(|_| MailError::Configuration)?;
                private_relay(&host, &pem)?
            } else {
                AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&host)
                    .map_err(|_| MailError::Configuration)?
            };
        let transport = if let Ok(username) = env::var("BIGIT__SMTP__USERNAME") {
            let password = match (
                env::var("BIGIT__SMTP__PASSWORD").ok(),
                env::var_os("BIGIT__SMTP__PASSWORD_FILE"),
            ) {
                (Some(value), None) => value,
                (None, Some(file)) => std::fs::read_to_string(file)
                    .map_err(|_| MailError::Configuration)?
                    .trim_end()
                    .to_owned(),
                _ => return Err(MailError::Configuration),
            };
            transport.credentials(Credentials::new(username, password))
        } else {
            transport
        };
        Ok(Self {
            transport: Transport::Smtp(
                transport
                    .port(port)
                    .timeout(Some(Duration::from_secs(20)))
                    .build(),
            ),
            from: env::var("BIGIT__SMTP__FROM")
                .unwrap_or_else(|_| "BGit <bigit@nshub.net>".into())
                .parse()
                .map_err(|_| MailError::Configuration)?,
        })
    }

    /// Send an account email. `name` is the recipient's, for the greeting.
    pub async fn send(
        &self,
        email: &str,
        name: Option<&str>,
        event: &str,
        token: Option<&SecretString>,
    ) -> Result<(), MailError> {
        let (subject, page) = account_page(name, event, token)?;
        let mail = Message::builder()
            .from(self.from.clone())
            .to(email.parse().map_err(|_| MailError::Configuration)?)
            .subject(subject)
            .header(notification::AutoSubmitted("auto-generated".into()))
            .header(notification::AutoResponseSuppress("All".into()))
            .multipart(page.body(page.text())?)
            .map_err(|_| MailError::Configuration)?;
        self.deliver(mail).await
    }

    /// Hand a built message to the transport.
    pub async fn deliver(&self, mail: Message) -> Result<(), MailError> {
        let sent = match &self.transport {
            Transport::Smtp(smtp) => smtp.send(mail).await.is_ok(),
            #[cfg(feature = "capture")]
            Transport::Capture(stub) => stub.send(mail).await.is_ok(),
        };
        if sent {
            Ok(())
        } else {
            Err(MailError::Delivery)
        }
    }

    /// A mailer that keeps messages in memory instead of sending them.
    #[cfg(feature = "capture")]
    pub fn capture() -> Self {
        Self {
            transport: Transport::Capture(lettre::transport::stub::AsyncStubTransport::new_ok()),
            from: "BGit <bigit@example.test>".parse().expect("valid sender"),
        }
    }

    /// Messages handed to a capturing mailer: envelope recipients and the raw message.
    #[cfg(feature = "capture")]
    pub async fn captured(&self) -> Vec<(Vec<String>, String)> {
        match &self.transport {
            Transport::Capture(stub) => stub
                .messages()
                .await
                .into_iter()
                .map(|(envelope, raw)| (envelope.to().iter().map(|a| a.to_string()).collect(), raw))
                .collect(),
            Transport::Smtp(_) => Vec::new(),
        }
    }
}

pub mod notification;
mod template;
use template::{Page, Tone};

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "capture")]
    #[tokio::test]
    async fn link_mails_declare_both_parts_and_carry_the_link() {
        let token = SecretString::from("t".repeat(43));
        let mailer = Mailer::capture();
        for (event, path) in [
            ("reset", "/password/reset#"),
            ("invitation", "/invite/"),
            ("confirm_email", "/-/profile/account#confirm_email="),
        ] {
            mailer
                .send("user@example.test", Some("Ann"), event, Some(&token))
                .await
                .unwrap();
            let (_, raw) = mailer.captured().await.pop().unwrap();
            let flat = raw.replace("=\r\n", "").replace("=3D", "=");
            assert!(
                raw.contains("Content-Type: multipart/alternative;"),
                "{raw}"
            );
            assert!(raw.contains("Content-Type: text/plain; charset=utf-8"));
            assert!(raw.contains("Content-Type: text/html; charset=utf-8"));
            assert!(raw.contains("Auto-Submitted: auto-generated"));
            assert!(raw.contains("Content-ID: <logo@bigit>") && raw.contains("image/png"));
            assert_eq!(flat.matches("Hello Ann,").count(), 2);
            let link = format!("{}{path}{}", origin(), token.expose_secret());
            assert_eq!(
                flat.matches(&link).count(),
                4,
                "text, button, and the written-out address: {flat}"
            );
        }
    }

    #[test]
    fn rejects_injected_addresses_and_reserved_names() {
        assert!(valid_account("user-one", "user@example.test", "User"));
        assert!(!valid_account(
            "user-one",
            "user@example.test\r\nCc:invalid@example.test",
            "User"
        ));
        assert!(!valid_account("Login", "user@example.test", "User"));
        assert!(!valid_account("dashboard", "user@example.test", "User"));
        assert!(!valid_username("Ghost") && valid_username("ghostly"));
        assert!(valid_email("new@example.test"));
        assert!(!valid_email("new@example.test\r\nBcc:x@example.test"));
        assert!(!valid_email(&format!("{}@example.test", "a".repeat(250))));
        assert!(valid_name("Ada Lovelace") && !valid_name("  ") && !valid_name("a\u{7}b"));
        assert!(!valid_name(&"n".repeat(129)));
    }
}

#[cfg(test)]
mod relay_tests {
    use super::*;
    use rcgen::{BasicConstraints, CertificateParams, IsCa, KeyPair};
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio_rustls::rustls::{ServerConfig, pki_types::PrivateKeyDer};

    struct Authority {
        pem: String,
        key: KeyPair,
        params: CertificateParams,
    }

    fn authority() -> Authority {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let pem = params.clone().self_signed(&key).unwrap().pem();
        Authority { pem, key, params }
    }

    /// A STARTTLS-only SMTP endpoint whose certificate for `localhost` is issued by `ca`.
    async fn relay(ca: &Authority) -> u16 {
        let key = KeyPair::generate().unwrap();
        let issuer = rcgen::Issuer::from_params(&ca.params, &ca.key);
        let cert = CertificateParams::new(vec!["localhost".into()])
            .unwrap()
            .signed_by(&key, &issuer)
            .unwrap();
        // The test peer uses the same ring provider as the mail client under test.
        #[expect(
            deprecated,
            reason = "rustls deprecates ring for lacking post-quantum key exchange"
        )]
        let provider = tokio_rustls::rustls::crypto::ring::default_provider();
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivateKeyDer::try_from(key.serialize_der()).unwrap(),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut plain = BufReader::new(socket);
            let mut line = String::new();
            plain.write_all(b"220 relay ESMTP\r\n").await.unwrap();
            plain.read_line(&mut line).await.unwrap();
            plain
                .write_all(b"250-relay\r\n250 STARTTLS\r\n")
                .await
                .unwrap();
            line.clear();
            plain.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("STARTTLS"));
            plain.write_all(b"220 go ahead\r\n").await.unwrap();
            let Ok(tls) = acceptor.accept(plain.into_inner()).await else {
                return;
            };
            let mut tls = BufReader::new(tls);
            loop {
                line.clear();
                if tls.read_line(&mut line).await.unwrap_or(0) == 0 {
                    return;
                }
                let reply: &[u8] = if line.starts_with("QUIT") {
                    b"221 bye\r\n"
                } else {
                    b"250 ok\r\n"
                };
                if tls.write_all(reply).await.is_err() {
                    return;
                }
            }
        });
        port
    }

    #[tokio::test]
    async fn a_private_relay_is_trusted_only_through_its_own_authority() {
        let ca = authority();
        let port = relay(&ca).await;
        let trusted = private_relay("localhost", ca.pem.as_bytes())
            .unwrap()
            .port(port)
            .build::<Tokio1Executor>();
        assert!(trusted.test_connection().await.unwrap());

        // A certificate from any other authority is refused during STARTTLS.
        let port = relay(&authority()).await;
        let other = private_relay("localhost", ca.pem.as_bytes())
            .unwrap()
            .port(port)
            .build::<Tokio1Executor>();
        assert!(other.test_connection().await.is_err());

        assert!(private_relay("localhost", b"not a certificate").is_err());
    }
}
