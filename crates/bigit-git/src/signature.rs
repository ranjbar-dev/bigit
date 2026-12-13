//! Detached signature verification over Git's exact canonical commit bytes.
pub use crate::openpgp::{Reject, verify_pgp, verify_pgp_at};
use crate::repo;
use ssh_key::{HashAlg, PublicKey, SshSig};
use std::{
    io::{self, Read},
    path::Path,
    process::Stdio,
};

pub enum Proof {
    Unsigned,
    Ssh {
        fingerprint: String,
        email: String,
    },
    OpenPgp {
        email: String,
        signature: Vec<u8>,
        message: Vec<u8>,
    },
    Invalid,
}
pub fn inspect_at(root: &Path, sha: &str, quarantine: Option<&Path>) -> io::Result<Proof> {
    if sha.len() != 40 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(Proof::Invalid);
    }
    let mut cmd = repo::command(root);
    if let Some(dir) = quarantine {
        cmd.env("GIT_OBJECT_DIRECTORY", dir)
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", root.join("objects"));
    }
    let mut child = cmd
        .args(["cat-file", "commit", sha])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut raw = Vec::new();
    let result = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("no git output"))?
        .take(4 * 1024 * 1024 + 1)
        .read_to_end(&mut raw);
    if result.is_err() || raw.len() > 4 * 1024 * 1024 {
        let _ = child.kill();
        let _ = child.wait();
        return Ok(Proof::Invalid);
    }
    if !child.wait()?.success() {
        return Ok(Proof::Invalid);
    }
    Ok(parse(&raw))
}

/// Splits a raw commit object into its proof. OpenPGP proofs carry the armored
/// signature and the exact signed payload (the object without its `gpgsig` header).
pub fn parse(raw: &[u8]) -> Proof {
    let hash = gix::hash::Kind::Sha1;
    let Ok(commit) = gix::objs::CommitRef::from_bytes(raw, hash) else {
        return Proof::Invalid;
    };
    let Ok(committer) = commit.committer() else {
        return Proof::Invalid;
    };
    let Ok(email) = std::str::from_utf8(committer.email) else {
        return Proof::Invalid;
    };
    let email = email.to_owned();
    let Ok(signature) = gix::objs::CommitRefIter::signature(raw, hash) else {
        return Proof::Invalid;
    };
    let Some((sig, data)) = signature else {
        return Proof::Unsigned;
    };
    let message = data.to_bstring();
    if sig.starts_with(b"-----BEGIN PGP SIGNATURE-----") {
        return Proof::OpenPgp {
            email,
            signature: sig.to_vec(),
            message: message.to_vec(),
        };
    }
    let Ok(sig) = SshSig::from_pem(&sig[..]) else {
        return Proof::Invalid;
    };
    let key = PublicKey::new(sig.public_key().clone(), "");
    if key.verify("git", &message, &sig).is_err() {
        return Proof::Invalid;
    }
    Proof::Ssh {
        fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
        email,
    }
}
