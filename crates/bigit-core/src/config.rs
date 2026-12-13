use secrecy::SecretString;
use serde::Deserialize;
use std::{env, fs, net::SocketAddr, path::Path};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot read configuration or secret file")]
    Read,
    #[error("invalid configuration or missing database credentials")]
    Invalid,
}

#[derive(Debug)]
pub struct Config {
    pub listen: SocketAddr,
    pub database_url: SecretString,
    pub owner_url: Option<SecretString>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    listen: Option<SocketAddr>,
    database_url_file: Option<String>,
    owner_url_file: Option<String>,
}

fn secret(value: Option<String>, file: Option<String>) -> Result<Option<SecretString>, Error> {
    let raw = match (value, file) {
        (None, None) => return Ok(None),
        (Some(_), Some(_)) => return Err(Error::Invalid),
        (Some(v), None) => v,
        (None, Some(path)) => fs::read_to_string(path).map_err(|_| Error::Read)?,
    };
    let raw = raw.trim_end_matches(['\r', '\n']);
    if raw.is_empty() || raw.contains(['\r', '\n']) {
        return Err(Error::Invalid);
    }
    Ok(Some(raw.into()))
}

impl Settings {
    fn load() -> Result<Self, Error> {
        let path = env::var("BIGIT_CONFIG").unwrap_or_else(|_| "/etc/bigit/bigit.toml".into());
        Ok(match fs::read_to_string(Path::new(&path)) {
            Ok(s) => toml::from_str(&s).map_err(|_| Error::Invalid)?,
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && env::var_os("BIGIT_CONFIG").is_none() =>
            {
                Settings::default()
            }
            Err(_) => return Err(Error::Read),
        })
    }

    fn owner_url(&self) -> Result<Option<SecretString>, Error> {
        secret(
            env::var("BIGIT__OWNER_URL").ok(),
            env::var("BIGIT__OWNER_URL_FILE")
                .ok()
                .or_else(|| self.owner_url_file.clone()),
        )
    }
}

impl Config {
    pub fn migration_url() -> Result<SecretString, Error> {
        Settings::load()?.owner_url()?.ok_or(Error::Invalid)
    }

    pub fn load() -> Result<Self, Error> {
        let settings = Settings::load()?;
        let get = |name: &str| env::var(name).ok();
        Ok(Self {
            owner_url: settings.owner_url()?,
            listen: get("BIGIT__LISTEN")
                .map(|s| s.parse().map_err(|_| Error::Invalid))
                .transpose()?
                .or(settings.listen)
                .unwrap_or(([127, 0, 0, 1], 8080).into()),
            database_url: secret(
                get("BIGIT__DATABASE_URL"),
                get("BIGIT__DATABASE_URL_FILE").or(settings.database_url_file),
            )?
            .ok_or(Error::Invalid)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_ambiguous_or_plaintext_settings() {
        assert!(secret(Some(String::new()), Some(String::new())).is_err());
        assert!(secret(Some("\n".into()), None).is_err());
        assert!(toml::from_str::<Settings>("database_url='wrong'").is_err());
    }
}
