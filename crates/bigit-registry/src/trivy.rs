//! Vulnerability scanning with Trivy (REGISTRY.md "Vulnerability scanning").
//!
//! The scan runs the Trivy CLI in client mode against the Trivy server sidecar:
//! `trivy image --server <url> --format json <registry>/<name>@<digest>`. The client pulls
//! the image from the BiGit registry with a short-lived, pull-only token for that one
//! repository (passed in the environment, never on the command line) and sends the
//! extracted package list to the server, which holds the vulnerability database. Image
//! content is never executed. This module builds the invocation and parses the JSON report
//! with caps; the server runs the process.

use serde::Deserialize;

/// Largest report read from Trivy's standard output.
pub const MAX_REPORT_BYTES: usize = 64 * 1024 * 1024;
/// Most findings stored per scan (the rest are counted but not listed).
pub const MAX_FINDINGS: usize = 10_000;
const MAX_FIELD: usize = 1024;
const MAX_TITLE: usize = 512;

/// A finding's severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
    Unknown,
}

impl Severity {
    pub fn parse(text: &str) -> Self {
        match text.to_ascii_uppercase().as_str() {
            "CRITICAL" => Self::Critical,
            "HIGH" => Self::High,
            "MEDIUM" => Self::Medium,
            "LOW" => Self::Low,
            _ => Self::Unknown,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Critical => "CRITICAL",
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
            Self::Unknown => "UNKNOWN",
        }
    }

    /// Sort rank, most severe first (0 = critical).
    pub fn rank(self) -> i16 {
        match self {
            Self::Critical => 0,
            Self::High => 1,
            Self::Medium => 2,
            Self::Low => 3,
            Self::Unknown => 4,
        }
    }
}

/// One vulnerability in one package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub vulnerability_id: String,
    pub package_name: String,
    pub installed_version: Option<String>,
    pub fixed_version: Option<String>,
    pub severity: Severity,
    pub title: Option<String>,
    /// An `https` reference URL (other schemes are dropped).
    pub primary_url: Option<String>,
    /// The scanned target (OS packages or a language lock file).
    pub target: Option<String>,
}

/// Counts per severity.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub critical: i32,
    pub high: i32,
    pub medium: i32,
    pub low: i32,
    pub unknown: i32,
}

impl Counts {
    fn add(&mut self, s: Severity) {
        let slot = match s {
            Severity::Critical => &mut self.critical,
            Severity::High => &mut self.high,
            Severity::Medium => &mut self.medium,
            Severity::Low => &mut self.low,
            Severity::Unknown => &mut self.unknown,
        };
        *slot = slot.saturating_add(1);
    }
}

/// A parsed report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Findings sorted by severity, at most [`MAX_FINDINGS`].
    pub findings: Vec<Finding>,
    /// Counts over all distinct findings (including any beyond the cap).
    pub counts: Counts,
    /// Trivy's version, when the report names it.
    pub scanner_version: Option<String>,
}

/// The report is not Trivy JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid Trivy report")]
pub struct InvalidReport;

#[derive(Deserialize)]
struct RawReport {
    #[serde(rename = "SchemaVersion")]
    schema_version: Option<i64>,
    #[serde(rename = "Results", default)]
    results: Option<Vec<RawResult>>,
    #[serde(rename = "Trivy")]
    trivy: Option<RawTrivy>,
}
#[derive(Deserialize)]
struct RawTrivy {
    #[serde(rename = "Version")]
    version: Option<String>,
}
#[derive(Deserialize)]
struct RawResult {
    #[serde(rename = "Target")]
    target: Option<String>,
    #[serde(rename = "Vulnerabilities", default)]
    vulnerabilities: Option<Vec<RawVulnerability>>,
}
#[derive(Deserialize)]
struct RawVulnerability {
    #[serde(rename = "VulnerabilityID")]
    id: String,
    #[serde(rename = "PkgName")]
    package: String,
    #[serde(rename = "InstalledVersion")]
    installed: Option<String>,
    #[serde(rename = "FixedVersion")]
    fixed: Option<String>,
    #[serde(rename = "Severity")]
    severity: Option<String>,
    #[serde(rename = "Title")]
    title: Option<String>,
    #[serde(rename = "PrimaryURL")]
    url: Option<String>,
}

fn clip(text: Option<String>, max: usize) -> Option<String> {
    let text = text?;
    let cleaned: String = text.chars().filter(|c| !c.is_control()).take(max).collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn https(url: Option<String>) -> Option<String> {
    url.filter(|u| {
        u.starts_with("https://")
            && u.len() <= MAX_FIELD
            && !u.chars().any(|c| c.is_control() || c.is_whitespace())
    })
}

/// Parse Trivy's `--format json` output.
pub fn parse_report(bytes: &[u8]) -> Result<Report, InvalidReport> {
    if bytes.len() > MAX_REPORT_BYTES {
        return Err(InvalidReport);
    }
    let raw: RawReport = serde_json::from_slice(bytes).map_err(|_| InvalidReport)?;
    if raw.schema_version != Some(2) {
        return Err(InvalidReport);
    }
    let mut seen = std::collections::HashSet::new();
    let mut findings = Vec::new();
    let mut counts = Counts::default();
    for result in raw.results.unwrap_or_default() {
        let target = clip(result.target, MAX_FIELD);
        for v in result.vulnerabilities.unwrap_or_default() {
            let (Some(id), Some(package)) =
                (clip(Some(v.id), 128), clip(Some(v.package), MAX_FIELD))
            else {
                continue;
            };
            let installed = clip(v.installed, 256);
            let key = (
                id.clone(),
                package.clone(),
                installed.clone(),
                target.clone(),
            );
            if !seen.insert(key) {
                continue;
            }
            let severity = Severity::parse(v.severity.as_deref().unwrap_or_default());
            counts.add(severity);
            if findings.len() < MAX_FINDINGS {
                findings.push(Finding {
                    vulnerability_id: id,
                    package_name: package,
                    installed_version: installed,
                    fixed_version: clip(v.fixed, 256),
                    severity,
                    title: clip(v.title, MAX_TITLE),
                    primary_url: https(v.url),
                    target: target.clone(),
                });
            }
        }
    }
    findings.sort_by(|a, b| {
        a.severity
            .rank()
            .cmp(&b.severity.rank())
            .then_with(|| a.vulnerability_id.cmp(&b.vulnerability_id))
            .then_with(|| a.package_name.cmp(&b.package_name))
    });
    Ok(Report {
        findings,
        counts,
        scanner_version: raw.trivy.and_then(|t| clip(t.version, 64)),
    })
}

/// The configured Trivy server URL is not a plain `http(s)://host[:port]` origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("invalid Trivy server address")]
pub struct InvalidServer;

/// Accept only an origin (`http(s)://host[:port]`, no credentials, path, query or
/// fragment), so the scanner talks to the configured sidecar and nothing else.
pub fn validate_server(url: &str) -> Result<&str, InvalidServer> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
        .ok_or(InvalidServer)?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    if rest.is_empty()
        || rest.len() > 253
        || !rest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'))
    {
        return Err(InvalidServer);
    }
    Ok(url)
}

/// The arguments of `trivy` for one image (the token goes into `TRIVY_REGISTRY_TOKEN`).
pub fn arguments(server: &str, image: &str, cache_dir: &str, timeout_seconds: u32) -> Vec<String> {
    [
        "image",
        "--server",
        server,
        "--format",
        "json",
        "--quiet",
        "--scanners",
        "vuln",
        "--skip-version-check",
        "--offline-scan",
        "--cache-dir",
        cache_dir,
        "--timeout",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain([format!("{timeout_seconds}s"), image.to_owned()])
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_and_dedupes() {
        let report = json!({
            "SchemaVersion": 2,
            "Trivy": {"Version": "0.58.0"},
            "ArtifactName": "registry/team/api@sha256:x",
            "Results": [
                {"Target": "alpine 3.20", "Vulnerabilities": [
                    {"VulnerabilityID": "CVE-2024-1", "PkgName": "openssl", "InstalledVersion": "3.0",
                     "FixedVersion": "3.1", "Severity": "HIGH", "Title": "bad", "PrimaryURL": "https://avd.example/CVE-2024-1"},
                    {"VulnerabilityID": "CVE-2024-1", "PkgName": "openssl", "InstalledVersion": "3.0",
                     "FixedVersion": "3.1", "Severity": "HIGH"},
                    {"VulnerabilityID": "CVE-2024-2", "PkgName": "zlib", "InstalledVersion": "1",
                     "Severity": "CRITICAL", "PrimaryURL": "javascript:alert(1)"},
                    {"VulnerabilityID": "CVE-2024-3", "PkgName": "musl", "Severity": "weird"}
                ]},
                {"Target": "app/package-lock.json", "Vulnerabilities": null},
                {"Target": "go.mod"}
            ]
        });
        let r = parse_report(report.to_string().as_bytes()).unwrap();
        assert_eq!(r.scanner_version.as_deref(), Some("0.58.0"));
        assert_eq!(
            r.counts,
            Counts {
                critical: 1,
                high: 1,
                unknown: 1,
                ..Default::default()
            }
        );
        assert_eq!(r.findings.len(), 3);
        assert_eq!(r.findings[0].vulnerability_id, "CVE-2024-2");
        assert_eq!(r.findings[0].primary_url, None);
        assert_eq!(
            r.findings[1].primary_url.as_deref(),
            Some("https://avd.example/CVE-2024-1")
        );
        assert_eq!(r.findings[2].severity, Severity::Unknown);
    }

    #[test]
    fn caps_and_errors() {
        assert!(parse_report(b"not json").is_err());
        assert!(parse_report(json!({"SchemaVersion": 1}).to_string().as_bytes()).is_err());
        assert!(parse_report(json!({"Results": []}).to_string().as_bytes()).is_err());
        let empty = parse_report(json!({"SchemaVersion": 2}).to_string().as_bytes()).unwrap();
        assert!(empty.findings.is_empty());
        let many: Vec<_> = (0..MAX_FINDINGS + 5)
            .map(|i| json!({"VulnerabilityID": format!("CVE-{i}"), "PkgName": "p", "Severity": "LOW", "Title": "t".repeat(5000)}))
            .collect();
        let r = parse_report(
            json!({"SchemaVersion": 2, "Results": [{"Target": "t", "Vulnerabilities": many}]})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(r.findings.len(), MAX_FINDINGS);
        assert_eq!(r.counts.low as usize, MAX_FINDINGS + 5);
        assert_eq!(r.findings[0].title.as_ref().unwrap().len(), MAX_TITLE);
    }

    #[test]
    fn server_and_arguments() {
        assert!(validate_server("http://trivy:4954").is_ok());
        assert!(validate_server("https://scanner.internal/").is_ok());
        for bad in [
            "trivy:4954",
            "ftp://trivy",
            "http://user:pw@trivy",
            "http://trivy/path",
            "http://trivy?x=1",
            "http://",
            "http://trivy:4954#x",
        ] {
            assert!(validate_server(bad).is_err(), "{bad}");
        }
        let args = arguments(
            "http://trivy:4954",
            "localhost:5000/team/api@sha256:aa",
            "/tmp/t",
            600,
        );
        assert_eq!(args[0], "image");
        assert!(
            args.windows(2)
                .any(|w| w[0] == "--server" && w[1] == "http://trivy:4954")
        );
        assert_eq!(args.last().unwrap(), "localhost:5000/team/api@sha256:aa");
        assert!(!args.iter().any(|a| a.contains("token")));
    }
}
