#![forbid(unsafe_code)]
use lettre::{
    Address, AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
    transport::smtp::authentication::Credentials,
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

pub fn valid_account(username: &str, email: &str, name: &str) -> bool {
    !username.is_empty()
        && username.len() <= 63
        && username.as_bytes()[0].is_ascii_alphanumeric()
        && username
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && !matches!(
            username.to_ascii_lowercase().as_str(),
            "api"
                | "login"
                | "groups"
                | "projects"
                | "invite"
                | "password"
                | "explore"
                | "search"
                | "bigit-bot"
        )
        && valid_email(email)
        && valid_name(name)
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

pub struct Mailer {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    from: lettre::message::Mailbox,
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
            transport: transport
                .port(port)
                .timeout(Some(Duration::from_secs(20)))
                .build(),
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
            ("reset",Some(token))=>("Reset your BiGit password",format!("Use this link within 30 minutes to choose a new password. If you did not request this, ignore this message.\n\n{}/password/reset#{}\n",origin(),token.expose_secret())),
            ("password_changed",None)=>("BiGit password changed","Your password was changed and your other sessions have been signed out. Contact your administrator if this was unexpected.".into()),
            ("impersonation",None)=>("BiGit administrator access","An administrator started a read-only session for your account. You can review and revoke active sessions in your security settings.".into()),
            ("factors_reset",None)=>("BiGit two-factor authentication reset","An administrator reset your two-factor authentication. All sessions and personal access tokens have been revoked. Contact your administrator if this was unexpected.".into()),
            ("passkey_changed",None)=>("BiGit passkeys changed","A passkey was added to or removed from your account. Review your security settings and contact your administrator if this was unexpected.".into()),
            ("keys_changed",None)=>("BiGit keys changed","An SSH or GPG key was added to or removed from your account. Review your keys and contact your administrator if this was unexpected.".into()),
            ("new_token",None)=>("New BiGit personal access token","A personal access token was created for your account. If this was unexpected, revoke it in your profile and contact your administrator.".into()),
            ("token_expiry",None)=>("BiGit personal access token expiring","A personal access token expires in seven days. Review your tokens in your BiGit profile.".into()),
            ("invitation",Some(token))=>("Your BiGit invitation",format!("Use this link within 24 hours to set up your account.\n\n{}\n",invite_url(token).expose_secret())),
            ("lock",None)=>("Your BiGit account was locked","Too many failed attempts locked your account for 30 minutes. Contact your administrator if you did not try to sign in.".into()),
            ("login",None)=>("New sign-in to BiGit","Your account was used to sign in. If this was unexpected, revoke the session and contact your administrator.".into()),
            ("totp",None)=>("BiGit two-factor authentication enabled","Two-factor authentication was enabled for your account. Contact your administrator if this was unexpected.".into()),
            _=>return Err(MailError::Configuration)
        };
        let mail = Message::builder()
            .from(self.from.clone())
            .to(email.parse().map_err(|_| MailError::Configuration)?)
            .subject(subject)
            .body(message)
            .map_err(|_| MailError::Configuration)?;
        self.transport
            .send(mail)
            .await
            .map_err(|_| MailError::Delivery)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_injected_addresses_and_reserved_names() {
        assert!(valid_account("user-one", "user@example.test", "User"));
        assert!(!valid_account(
            "user-one",
            "user@example.test\r\nCc:invalid@example.test",
            "User"
        ));
        assert!(!valid_account("Login", "user@example.test", "User"));
        assert!(valid_email("new@example.test"));
        assert!(!valid_email("new@example.test\r\nBcc:x@example.test"));
        assert!(!valid_email(&format!("{}@example.test", "a".repeat(250))));
        assert!(valid_name("Ada Lovelace") && !valid_name("  ") && !valid_name("a\u{7}b"));
        assert!(!valid_name(&"n".repeat(129)));
    }
}
