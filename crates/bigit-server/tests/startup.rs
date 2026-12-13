#![forbid(unsafe_code)]

use std::process::Command;

#[test]
fn runtime_refuses_migration_credentials_before_connecting() {
    let output = Command::new(env!("CARGO_BIN_EXE_bigit-server"))
        .arg("serve")
        .env_remove("BIGIT_CONFIG")
        .env_remove("BIGIT__DATABASE_URL_FILE")
        .env_remove("BIGIT__OWNER_URL_FILE")
        .env("BIGIT__OWNER_URL", "owner-value-must-stay-private")
        .env("BIGIT__DATABASE_URL", "runtime-value-must-stay-private")
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("serve must not receive migration credentials"));
    assert!(!error.contains("must-stay-private"));
    assert!(output.stdout.is_empty());
}
