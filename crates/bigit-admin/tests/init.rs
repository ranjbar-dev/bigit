#![forbid(unsafe_code)]

use p256::pkcs8::DecodePrivateKey;
use std::{fs, path::Path, process::Command};

fn run(root: &Path, args: &[&str], success: bool) {
    let output = Command::new(env!("CARGO_BIN_EXE_bigit-admin"))
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert_eq!(output.status.success(), success);
    if success {
        assert!(output.stderr.is_empty());
        assert!(
            String::from_utf8(output.stdout).unwrap().trim()
                == "Created secrets/. Store backup_age_identity offline and configure SMTP before startup."
        );
    } else {
        assert!(output.stdout.is_empty());
    }
}

#[test]
fn creates_valid_independent_credentials_once() {
    let root = tempfile::tempdir().unwrap();
    run(root.path(), &["admin", "init"], true);
    let dir = root.path().join("secrets");
    let read = |name: &str| fs::read_to_string(dir.join(name)).unwrap();
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 10);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
        for entry in fs::read_dir(&dir).unwrap() {
            assert_eq!(
                entry.unwrap().metadata().unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
    let master = fs::read(dir.join("secret_key")).unwrap();
    assert_eq!(master.len(), 32);
    assert!(p256::SecretKey::from_pkcs8_pem(&read("jwt_signing_key.pem")).is_ok());
    let host = ssh_key::PrivateKey::from_openssh(read("ssh_host_ed25519_key")).unwrap();
    assert_eq!(host.algorithm(), ssh_key::Algorithm::Ed25519);
    let backup: age::pq::Identity = read("backup_age_identity").parse().unwrap();
    assert!(backup.to_public().to_string() == read("backup_age_pubkey"));
    let smtp = read("smtp_password");
    assert!(smtp.len() >= 43);
    for (role, name) in [("owner", "db_password"), ("app", "app_password")] {
        let password = read(name);
        assert!(password.len() >= 43 && password != smtp);
        assert!(
            read(&format!("{role}_url"))
                == format!("postgres://bigit_{role}:{password}@postgres/bigit")
        );
    }
    assert!(read("db_password") != read("app_password"));
    run(root.path(), &["init"], false);
    assert!(master == fs::read(dir.join("secret_key")).unwrap());
}

#[test]
fn rejects_non_directory_and_unexpected_arguments() {
    let root = tempfile::tempdir().unwrap();
    run(root.path(), &["init", "--force"], false);
    fs::File::create(root.path().join("secrets")).unwrap();
    run(root.path(), &["init"], false);
}

#[cfg(unix)]
#[test]
fn refuses_shared_or_redirected_directories() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("secrets");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    run(root.path(), &["init"], false);
    fs::remove_dir(&dir).unwrap();
    let target = tempfile::tempdir().unwrap();
    fs::set_permissions(target.path(), fs::Permissions::from_mode(0o700)).unwrap();
    symlink(target.path(), &dir).unwrap();
    run(root.path(), &["init"], false);
    assert!(fs::read_dir(target.path()).unwrap().next().is_none());
}
