use crate::KeyError::{self, Invalid, Unavailable};
use std::{
    io::{Read, Seek, Write},
    path::Path,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;

pub struct GpgKey {
    pub key_id: String,
    pub fingerprint: String,
    pub emails: Vec<String>,
    pub public_key: String,
}

const MAX_BYTES: usize = 128 * 1024;
const BEGIN: &str = "-----BEGIN PGP PUBLIC KEY BLOCK-----";
const END: &str = "-----END PGP PUBLIC KEY BLOCK-----";

// File-backed stdio avoids pipe deadlocks on malformed input. GnuPG never
// reads an operator's keyring, launches an agent, or retrieves remote keys.
fn gpg(home: &Path, args: &[&str], input: &str) -> Result<String, KeyError> {
    let mut source = tempfile::tempfile_in(home).map_err(|_| Unavailable)?;
    source
        .write_all(input.as_bytes())
        .and_then(|_| source.rewind())
        .map_err(|_| Unavailable)?;
    let mut output = tempfile::tempfile_in(home).map_err(|_| Unavailable)?;
    let mut command = Command::new("gpg");
    command.env_clear();
    for name in ["PATH", "SystemRoot", "WINDIR", "TEMP", "TMP"] {
        if let Some(v) = std::env::var_os(name) {
            command.env(name, v);
        }
    }
    let mut child = command
        .args([
            "--no-options",
            "--batch",
            "--no-tty",
            "--no-autostart",
            "--disable-dirmngr",
            "--no-auto-key-retrieve",
            "--homedir",
        ])
        .current_dir(home)
        .arg(".")
        .args(args)
        .stdin(source)
        .stdout(output.try_clone().map_err(|_| Unavailable)?)
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| Unavailable)?;
    let Ok(Some(status)) = child.wait_timeout(Duration::from_secs(5)) else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(Unavailable);
    };
    if !status.success() {
        return Err(Invalid);
    }
    output.rewind().map_err(|_| Unavailable)?;
    let mut result = String::new();
    output
        .take((MAX_BYTES + 1) as u64)
        .read_to_string(&mut result)
        .map_err(|_| Invalid)?;
    if result.len() > MAX_BYTES {
        return Err(Invalid);
    }
    Ok(result)
}

fn metadata(list: &str) -> Result<(String, String, Vec<String>), KeyError> {
    let mut key_id = None;
    let mut fingerprint = None;
    let mut emails = Vec::new();
    let mut can_sign = false;
    for line in list.lines() {
        let fields: Vec<_> = line.split(':').collect();
        let get = |n: usize| fields.get(n).copied().ok_or(Invalid);
        match get(0)? {
            "sec" | "ssb" => return Err(Invalid),
            "pub" | "sub" => {
                let primary = get(0)? == "pub";
                if primary {
                    if key_id.is_some() {
                        return Err(Invalid);
                    }
                    key_id = Some(get(4)?.to_owned());
                }
                let caps = get(11)?;
                if matches!(get(1)?, "i" | "d" | "r" | "e") || caps.contains('D') {
                    if primary {
                        return Err(Invalid);
                    }
                    continue;
                }
                let bits = get(2)?.parse::<u32>().map_err(|_| Invalid)?;
                if primary || caps.contains('s') {
                    match get(3)? {
                        "1" | "3" if (3072..=8192).contains(&bits) => (),
                        "19" if bits >= 256 => (),
                        "22" | "27" | "28" if bits >= 255 => (),
                        _ => return Err(Invalid),
                    }
                }
                can_sign |= caps.contains('s');
            }
            "fpr" if fingerprint.is_none() => fingerprint = Some(get(9)?.to_owned()),
            "uid" if !matches!(get(1)?, "i" | "d" | "r" | "e") => {
                let raw = get(9)?.trim();
                let address = raw
                    .strip_suffix('>')
                    .and_then(|s| s.rsplit_once('<'))
                    .map_or(raw, |(_, v)| v);
                if address.len() <= 254
                    && address.matches('@').count() == 1
                    && !address.contains(['\\', '<', '>'])
                    && !address.chars().any(char::is_whitespace)
                {
                    emails.push(address.to_ascii_lowercase());
                }
            }
            _ => (),
        }
    }
    let fingerprint = fingerprint.ok_or(Invalid)?;
    let key_id = key_id.ok_or(Invalid)?;
    if !can_sign
        || emails.is_empty()
        || emails.len() > 64
        || key_id.len() != 16
        || !matches!(fingerprint.len(), 40 | 64)
        || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(Invalid);
    }
    emails.sort_unstable();
    emails.dedup();
    Ok((key_id, fingerprint, emails))
}

pub fn parse_gpg(text: &str) -> Result<GpgKey, KeyError> {
    if text.len() > MAX_BYTES {
        return Err(Invalid);
    }
    let text = text.trim();
    let payload = text
        .strip_prefix(BEGIN)
        .and_then(|s| s.strip_suffix(END))
        .ok_or(Invalid)?;
    if payload.contains("-----") || payload.contains('\0') {
        return Err(Invalid);
    }
    let dir = tempfile::tempdir().map_err(|_| Unavailable)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .map_err(|_| Unavailable)?;
    }
    let home = dir.path();
    let inspection = gpg(home, &["--with-colons", "--show-keys"], text)?;
    let (_, expected, _) = metadata(&inspection)?;
    gpg(
        home,
        &["--import-options", "import-minimal", "--import"],
        text,
    )?;
    let listing = gpg(home, &["--with-colons", "--list-keys"], "")?;
    let (key_id, fingerprint, emails) = metadata(&listing)?;
    if expected != fingerprint {
        return Err(Invalid);
    }
    let public_key = gpg(
        home,
        &[
            "--armor",
            "--export-options",
            "export-minimal",
            "--export",
            &fingerprint,
        ],
        "",
    )?;
    if !public_key.starts_with(BEGIN) || !public_key.trim_end().ends_with(END) {
        return Err(Invalid);
    }
    Ok(GpgKey {
        key_id,
        fingerprint,
        emails,
        public_key,
    })
}
