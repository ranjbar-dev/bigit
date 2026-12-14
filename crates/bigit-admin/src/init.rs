use anyhow::{Context, Result, ensure};
use p256::{
    elliptic_curve::Generate,
    pkcs8::{EncodePrivateKey, LineEnding},
};
use secrecy::{ExposeSecret, SecretBox, SecretString};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    path::Path,
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

fn provision(dir: &Path, name: &str, data: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options
        .open(dir.join(name))
        .context("cannot create secret")?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

fn database(dir: &Path, role: &str, password_name: &str, url_name: &str) -> Result<()> {
    let password = bigit_crypto::token()?;
    let url: SecretString = format!(
        "postgres://bigit_{role}:{}@postgres/bigit",
        password.expose_secret()
    )
    .into();
    provision(dir, password_name, password.expose_secret().as_bytes())?;
    provision(dir, url_name, url.expose_secret().as_bytes())
}

pub fn initialize() -> Result<()> {
    let dir = Path::new("secrets");
    let builder = &mut DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    if let Err(error) = builder.create(dir)
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    let metadata = fs::symlink_metadata(dir)?;
    ensure!(metadata.is_dir(), "secrets must be a real directory");
    #[cfg(unix)]
    ensure!(
        metadata.permissions().mode() & 0o7777 == 0o700,
        "secrets requires mode 0700"
    );
    ensure!(
        fs::read_dir(dir)?.next().is_none(),
        "refusing to overwrite existing secrets"
    );

    let master: SecretBox<[u8; 32]> = SecretBox::new(Box::new(rand::random()));
    let jwt = p256::SecretKey::generate().to_pkcs8_pem(LineEnding::LF)?;
    let host = ssh_key::PrivateKey::random(&mut rand::rng(), ssh_key::Algorithm::Ed25519)?
        .to_openssh(ssh_key::LineEnding::LF)?;
    let backup = age::pq::Identity::generate();
    let smtp = bigit_crypto::token()?;

    provision(dir, "secret_key", master.expose_secret())?;
    provision(dir, "jwt_signing_key.pem", jwt.as_bytes())?;
    provision(dir, "ssh_host_ed25519_key", host.as_bytes())?;
    provision(
        dir,
        "backup_age_pubkey",
        backup.to_public().to_string().as_bytes(),
    )?;
    provision(
        dir,
        "backup_age_identity",
        backup.to_string().expose_secret().as_bytes(),
    )?;
    provision(dir, "smtp_password", smtp.expose_secret().as_bytes())?;
    database(dir, "owner", "db_password", "owner_url")?;
    database(dir, "app", "app_password", "app_url")?;
    println!(
        "Created secrets/. Store backup_age_identity offline and configure SMTP before startup."
    );
    Ok(())
}

/// `init-monitoring [--dir DIR]`: creates the Grafana administrator password
/// (`grafana_admin_password`, mode 0600) in `DIR` (default `secrets`) unless it exists.
/// Idempotent; never prints the password.
pub fn monitoring(args: &[String]) -> Result<()> {
    let dir = match args {
        [] => Path::new("secrets"),
        [flag, dir] if flag == "--dir" && !dir.is_empty() => Path::new(dir.as_str()),
        _ => anyhow::bail!("usage: bigit-admin init-monitoring [--dir DIR]"),
    };
    let metadata = fs::symlink_metadata(dir).context("the secrets directory is missing")?;
    ensure!(
        metadata.is_dir(),
        "the secrets directory must be a real directory"
    );
    let name = "grafana_admin_password";
    match fs::symlink_metadata(dir.join(name)) {
        Ok(existing) => {
            ensure!(
                existing.is_file() && existing.len() > 0,
                "{name} exists but is not a regular non-empty file"
            );
            println!("{name} already present");
        }
        Err(_) => {
            let password = bigit_crypto::token()?;
            provision(dir, name, password.expose_secret().as_bytes())?;
            println!("Created {name}.");
        }
    }
    Ok(())
}
