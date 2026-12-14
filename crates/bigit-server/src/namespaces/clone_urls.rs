//! Clone URLs shown to users (GitLab's `http_url_to_repo` / `ssh_url_to_repo`).
//!
//! HTTPS uses the instance's external URL (`BIGIT__EXTERNAL_URL`, the origin CI clones
//! from). SSH uses `BIGIT__SSH__PUBLIC_HOST` (default: the external URL's host) and
//! `BIGIT__SSH__PUBLIC_PORT` (default 22, the port Compose publishes the SSH listener on).
//! Paths come from the database (validated namespace and project paths), never from the
//! request.

/// `<origin>/<path>.git`.
pub(crate) fn http(path: &str) -> String {
    format!("{}/{path}.git", bigit_mail::origin())
}

/// `git@<host>:<path>.git`, or `ssh://git@<host>:<port>/<path>.git` off port 22.
pub(crate) fn ssh(path: &str) -> String {
    let host = std::env::var("BIGIT__SSH__PUBLIC_HOST")
        .ok()
        .filter(|h| valid_host(h))
        .unwrap_or_else(|| host_of(&bigit_mail::origin()));
    let port = std::env::var("BIGIT__SSH__PUBLIC_PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .filter(|p| *p > 0)
        .unwrap_or(22);
    format_ssh(&host, port, path)
}

fn format_ssh(host: &str, port: u16, path: &str) -> String {
    if port == 22 {
        format!("git@{host}:{path}.git")
    } else {
        format!("ssh://git@{host}:{port}/{path}.git")
    }
}

/// The host of an origin such as `https://bigit.nshub.net` or `http://localhost:3000`.
fn host_of(origin: &str) -> String {
    let rest = origin.split_once("://").map_or(origin, |(_, rest)| rest);
    let authority = rest.split('/').next().unwrap_or(rest);
    let host = if let Some(end) = authority.strip_prefix('[').and_then(|a| a.find(']')) {
        // An IPv6 literal keeps its brackets.
        &authority[..end + 2]
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    if valid_host(host) {
        host.to_owned()
    } else {
        "localhost".to_owned()
    }
}

fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'[' | b']' | b':'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_and_ports() {
        assert_eq!(host_of("https://bigit.nshub.net"), "bigit.nshub.net");
        assert_eq!(host_of("http://localhost:3000"), "localhost");
        assert_eq!(host_of("https://[::1]:8443/"), "[::1]");
        assert_eq!(host_of("https://bad host"), "localhost");
        assert_eq!(
            format_ssh("bigit.nshub.net", 22, "g/sub/p"),
            "git@bigit.nshub.net:g/sub/p.git"
        );
        assert_eq!(
            format_ssh("localhost", 2222, "g/p"),
            "ssh://git@localhost:2222/g/p.git"
        );
    }
}
