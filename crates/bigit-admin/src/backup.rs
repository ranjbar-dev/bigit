//! age encryption for the backup scripts (`deploy/backup.sh`, `deploy/restore.sh`;
//! docs/admin/BACKUP.md). Both commands stream stdin to stdout, so archives of any size
//! pass through without temporary files.
//!
//! * `backup-encrypt --recipient AGE_RECIPIENT…` encrypts to one or more recipients
//!   (hybrid post-quantum `age1pq1…`, as made by `bigit admin init`; the age crate
//!   treats X25519 keys as legacy, so they are not accepted).
//! * `backup-decrypt` reads the identity file first and the age file after it on stdin
//!   (`cat identity backup.age | bigit-admin backup-decrypt`), so the private key never
//!   appears in a command line, an environment variable or a container mount.
//! * `backup-keygen --identity FILE --recipient FILE` creates a new key pair (mode 0600,
//!   refuses existing files).
use anyhow::{Context, Result, bail, ensure};
use secrecy::ExposeSecret;
use std::{
    fs::OpenOptions,
    io::{BufRead, Read, Write},
    path::Path,
    str::FromStr,
};

#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;

/// Longest identity line accepted on stdin.
const MAX_LINE: u64 = 8 * 1024;

fn recipient(text: &str) -> Result<Box<dyn age::Recipient + Send>> {
    let text = text.trim();
    if let Ok(r) = age::pq::Recipient::from_str(text) {
        return Ok(Box::new(r));
    }
    bail!("invalid age recipient")
}

fn identity(text: &str) -> Result<Box<dyn age::Identity>> {
    if let Ok(i) = age::pq::Identity::from_str(text) {
        return Ok(Box::new(i));
    }
    bail!("invalid age identity")
}

pub fn parse_recipients(args: &[String]) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        ensure!(
            flag == "--recipient",
            "usage: bigit-admin backup-encrypt --recipient AGE_RECIPIENT [--recipient …]"
        );
        let value = it.next().context("--recipient needs a value")?;
        recipient(value)?;
        out.push(value.clone());
    }
    ensure!(!out.is_empty(), "at least one --recipient is required");
    Ok(out)
}

pub fn encrypt(recipients: &[String], mut input: impl Read, output: impl Write) -> Result<()> {
    let parsed = recipients
        .iter()
        .map(|r| recipient(r))
        .collect::<Result<Vec<_>>>()?;
    let encryptor =
        age::Encryptor::with_recipients(parsed.iter().map(|r| r.as_ref() as &dyn age::Recipient))
            .context("cannot encrypt to these recipients")?;
    let mut writer = encryptor.wrap_output(output)?;
    std::io::copy(&mut input, &mut writer).context("encryption failed")?;
    writer.finish()?.flush()?;
    Ok(())
}

/// Reads the identity (first line that is neither blank nor a `#` comment), then
/// decrypts the age file that follows.
pub fn decrypt(mut input: impl BufRead, mut output: impl Write) -> Result<()> {
    let key = loop {
        let mut line = String::new();
        let read = (&mut input)
            .take(MAX_LINE)
            .read_line(&mut line)
            .context("cannot read the identity")?;
        ensure!(read > 0, "no age identity on stdin");
        ensure!(line.ends_with('\n'), "the identity must end with a newline");
        let line = line.trim();
        if !line.is_empty() && !line.starts_with('#') {
            break secrecy::SecretString::from(line.to_owned());
        }
    };
    let identity = identity(key.expose_secret())?;
    drop(key);
    // Blank lines between the identity file and the age header.
    loop {
        let buf = input.fill_buf()?;
        match buf.first() {
            Some(b'\n' | b'\r') => input.consume(1),
            _ => break,
        }
    }
    let decryptor = age::Decryptor::new_buffered(input).context("not an age file")?;
    let mut reader = decryptor
        .decrypt(std::iter::once(identity.as_ref()))
        .ok()
        .context("decryption failed: wrong identity or damaged file")?;
    std::io::copy(&mut reader, &mut output)
        .context("decryption failed: the file is damaged or truncated")?;
    output.flush()?;
    Ok(())
}

fn create(path: &Path, data: &[u8]) -> Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options
        .open(path)
        .with_context(|| format!("cannot create {}", path.display()))?;
    file.write_all(data)?;
    file.sync_all()?;
    Ok(())
}

pub fn keygen(args: &[String]) -> Result<()> {
    let [f1, identity_path, f2, recipient_path] = args else {
        bail!("usage: bigit-admin backup-keygen --identity FILE --recipient FILE");
    };
    ensure!(
        f1 == "--identity" && f2 == "--recipient",
        "usage: bigit-admin backup-keygen --identity FILE --recipient FILE"
    );
    let key = age::pq::Identity::generate();
    create(
        Path::new(identity_path),
        format!("{}\n", key.to_string().expose_secret()).as_bytes(),
    )?;
    create(
        Path::new(recipient_path),
        format!("{}\n", key.to_public()).as_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair() -> (String, String) {
        let key = age::pq::Identity::generate();
        (
            key.to_string().expose_secret().to_owned(),
            key.to_public().to_string(),
        )
    }

    #[test]
    fn round_trip_with_identity_prefix() {
        let (secret, public) = pair();
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut sealed = Vec::new();
        encrypt(&[public], data.as_slice(), &mut sealed).unwrap();
        assert!(sealed.starts_with(b"age-encryption.org/v1\n"));
        // An identity file with a comment and a trailing newline, then the age file.
        let input = [
            format!("# created by test\n{secret}\n\n").as_bytes(),
            &sealed,
        ]
        .concat();
        let mut plain = Vec::new();
        decrypt(input.as_slice(), &mut plain).unwrap();
        assert_eq!(plain, data);
    }

    #[test]
    fn failures() {
        let (secret, public) = pair();
        let mut sealed = Vec::new();
        encrypt(&[public], &b"db"[..], &mut sealed).unwrap();
        // Wrong identity, truncated file, missing newline, garbage recipient.
        let (other, _) = pair();
        let wrong = [format!("{other}\n").as_bytes(), &sealed].concat();
        assert!(decrypt(wrong.as_slice(), &mut Vec::new()).is_err());
        let cut = [
            format!("{secret}\n").as_bytes(),
            &sealed[..sealed.len() - 5],
        ]
        .concat();
        assert!(decrypt(cut.as_slice(), &mut Vec::new()).is_err());
        assert!(decrypt(secret.as_bytes(), &mut Vec::new()).is_err());
        assert!(decrypt(&b"# only a comment\n"[..], &mut Vec::new()).is_err());
        assert!(encrypt(&["age1nope".into()], &b""[..], &mut Vec::new()).is_err());
        assert!(parse_recipients(&[]).is_err());
        assert!(parse_recipients(&["--recipient".into(), "x".into()]).is_err());
    }

    #[test]
    fn keygen_refuses_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let id = dir.path().join("id").display().to_string();
        let rcpt = dir.path().join("id.pub").display().to_string();
        let args = [
            "--identity".into(),
            id.clone(),
            "--recipient".into(),
            rcpt.clone(),
        ];
        keygen(&args).unwrap();
        assert!(keygen(&args).is_err());
        let public = std::fs::read_to_string(&rcpt).unwrap();
        assert!(public.starts_with("age1pq1"));
        let mut sealed = Vec::new();
        encrypt(&[public], &b"x"[..], &mut sealed).unwrap();
        let input = [std::fs::read(&id).unwrap(), sealed].concat();
        let mut plain = Vec::new();
        decrypt(input.as_slice(), &mut plain).unwrap();
        assert_eq!(plain, b"x");
    }
}
