#![forbid(unsafe_code)]
use lettre::{
    Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    message::MultiPart,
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
        .unwrap_or_else(|_| "https://bigit.nshub.net".into())
        .trim_end_matches('/')
        .to_owned()
}

pub fn invite_url(token: &SecretString) -> SecretString {
    format!("{}/invite/{}", origin(), token.expose_secret()).into()
}

/// The text as minimal HTML: one paragraph per block, with a line that is only a link
/// turned into an anchor showing its full address.
fn html(text: &str) -> String {
    let blocks: String = text
        .split("\n\n")
        .map(str::trim)
        .filter(|block| !block.is_empty())
        .map(|block| {
            let safe = block
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;");
            if block.starts_with(&origin()) && !block.contains(char::is_whitespace) {
                format!("<p><a href=\"{safe}\">{safe}</a></p>\n")
            } else {
                format!("<p>{safe}</p>\n")
            }
        })
        .collect();
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head><meta charset=\"utf-8\"><title>BiGit</title></head>\n\
         <body style=\"font-family:sans-serif;font-size:14px;line-height:1.5\">\n{blocks}</body>\n</html>\n"
    )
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
                .unwrap_or_else(|_| "BiGit <bigit@nshub.net>".into())
                .parse()
                .map_err(|_| MailError::Configuration)?,
        })
    }

    pub async fn send(
        &self,
        email: &str,
        event: &str,
        token: Option<&SecretString>,
    ) -> Result<(), MailError> {
        let (subject,message)=match (event,token){
            ("confirm_email",Some(token))=>("Confirm your BiGit email address",format!(
                "Sign in to the BiGit account that requested this change and open this link within 30 minutes. If you did not request this change, ignore this email.\n\n{}/-/profile/account#confirm_email={}\n",
                origin(),token.expose_secret())),
            ("email_changed",None)=>("BiGit email address changed","Your primary email address was changed. Other sessions have been signed out. If you did not request this change, contact your administrator immediately.".into()),
            ("reset",Some(token))=>("Reset password instructions",format!(
                "Hello,\n\nSomeone, hopefully you, asked to reset the password of the BiGit account registered with this email address. To choose a new password, open this link within 30 minutes:\n\n{}/password/reset#{}\n\nIf you did not ask for this, you can ignore this email. Your password stays the same until you open the link and choose a new one.\n",
                origin(),token.expose_secret())),
            ("password_changed",None)=>("BiGit password changed","Your password was changed and your other sessions have been signed out. Contact your administrator if this was unexpected.".into()),
            ("impersonation",None)=>("BiGit administrator access","An administrator started a read-only session for your account. You can review and revoke active sessions in your security settings.".into()),
            ("factors_reset",None)=>("BiGit two-factor authentication reset","An administrator reset your two-factor authentication. All sessions and personal access tokens have been revoked. Contact your administrator if this was unexpected.".into()),
            ("admin_granted",None)=>("BiGit administrator access granted","An administrator gave your account administrator access to this BiGit instance. Contact your administrator if this was unexpected.".into()),
            ("admin_revoked",None)=>("BiGit administrator access removed","An administrator removed administrator access from your account. Your account is now a regular account.".into()),
            ("email_set_by_admin",None)=>("BiGit email address changed by an administrator","An administrator set this address as the primary email address of your BiGit account. All sessions have been signed out. Contact your administrator if this was unexpected.".into()),
            ("passkey_changed",None)=>("BiGit passkeys changed","A passkey was added to or removed from your account. Review your security settings and contact your administrator if this was unexpected.".into()),
            ("keys_changed",None)=>("BiGit keys changed","An SSH or GPG key was added to or removed from your account. Review your keys and contact your administrator if this was unexpected.".into()),
            ("new_token",None)=>("New BiGit personal access token","A personal access token was created for your account. If this was unexpected, revoke it in your profile and contact your administrator.".into()),
            ("token_expiry",None)=>("BiGit personal access token expiring","A personal access token expires in seven days. Review your tokens in your BiGit profile.".into()),
            ("invitation",Some(token))=>("Your BiGit invitation",format!("Use this link within 24 hours to set up your account.\n\n{}\n",invite_url(token).expose_secret())),
            ("lock",None)=>("Your BiGit account was locked","Too many failed attempts locked your account for 30 minutes. Contact your administrator if you did not try to sign in.".into()),
            ("login",None)=>("New sign-in to BiGit","Your account was used to sign in. If this was unexpected, revoke the session and contact your administrator.".into()),
            ("totp",None)=>("BiGit two-factor authentication enabled","Two-factor authentication was enabled for your account. Contact your administrator if this was unexpected.".into()),
            ("totp_disabled",None)=>("BiGit two-factor authentication disabled","The authenticator app (TOTP) was removed from your account and its recovery codes no longer work. Your other sessions have been signed out. Contact your administrator if this was unexpected.".into()),
            ("recovery_codes",None)=>("BiGit recovery codes regenerated","New two-factor recovery codes were generated for your account; the previous codes no longer work. Contact your administrator if this was unexpected.".into()),
            ("pipeline_failed",None)=>("BiGit pipeline failed",format!("A pipeline you started has failed. Open BiGit to see the failed jobs.\n\n{}/dashboard\n",origin())),
            _=>return Err(MailError::Configuration)
        };
        let mail = Message::builder()
            .from(self.from.clone())
            .to(email.parse().map_err(|_| MailError::Configuration)?)
            .subject(subject)
            .header(notification::AutoSubmitted("auto-generated".into()))
            .header(notification::AutoResponseSuppress("All".into()))
            .multipart(MultiPart::alternative_plain_html(
                format!(
                    "{}\n\n-- \nBiGit on {}\n",
                    message.trim_end(),
                    notification::host()
                ),
                html(&format!("{message}\n\nBiGit on {}", notification::host())),
            ))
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
            from: "BiGit <bigit@example.test>".parse().expect("valid sender"),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_escapes_text_and_links_only_whole_link_lines() {
        let link = format!("{}/password/reset#a-b_c", origin());
        let page = html(&format!("A <b> & \"c\"\n\n{link}\n\nSee {link}"));
        assert!(page.contains("<p>A &lt;b&gt; &amp; &quot;c&quot;</p>"));
        assert!(page.contains(&format!("<p><a href=\"{link}\">{link}</a></p>")));
        assert_eq!(page.matches("<a ").count(), 1);
    }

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
                .send("user@example.test", event, Some(&token))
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
            let link = format!("{}{path}{}", origin(), token.expose_secret());
            assert_eq!(
                flat.matches(&link).count(),
                3,
                "text, href and label: {flat}"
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
