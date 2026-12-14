//! JUnit test reports (`artifacts:reports:junit`, CI-12).
//!
//! The runner uploads the matched XML files as concatenated gzip members (one member per
//! file). Each member is inflated under a shared cap (gzip bombs) and read with a
//! streaming XML reader that never resolves a DTD: only the five predefined entities and
//! character references are expanded, so external entities (XXE) and entity expansion
//! ("billion laughs") have no effect. The report keeps totals plus the failed and errored
//! cases, with every stored string capped. A report that cannot be read is kept as
//! `valid: false` with a short reason; the job's result is never changed by its report.
//!
//! Parsing is CPU-bound and runs in `spawn_blocking`.
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use std::io::Read;

/// Inflated bytes over all members.
pub(crate) const INFLATED_CAP: u64 = 64 << 20;
/// Gzip members (report files) per upload.
pub(crate) const MAX_FILES: usize = 100;
/// Failed and errored cases kept per job.
pub(crate) const MAX_CASES: usize = 1000;
/// Element nesting depth.
const MAX_DEPTH: usize = 64;
const NAME_BYTES: usize = 1024;
const MESSAGE_BYTES: usize = 4096;
const OUTPUT_BYTES: usize = 16384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaseStatus {
    Success,
    Failed,
    Error,
    Skipped,
}

impl CaseStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::Error => "error",
            Self::Skipped => "skipped",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Case {
    pub(crate) status: CaseStatus,
    pub(crate) suite: String,
    pub(crate) name: String,
    pub(crate) classname: String,
    pub(crate) file: Option<String>,
    pub(crate) execution_time: f64,
    pub(crate) message: Option<String>,
    pub(crate) system_output: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Report {
    pub(crate) total: i64,
    pub(crate) success: i64,
    pub(crate) failed: i64,
    pub(crate) skipped: i64,
    pub(crate) error: i64,
    pub(crate) time: f64,
    /// Failed and errored cases, at most [`MAX_CASES`].
    pub(crate) cases: Vec<Case>,
    /// More failed or errored cases than were kept.
    pub(crate) truncated: bool,
}

impl Report {
    /// The `report` column of the `junit` artifact row.
    pub(crate) fn summary(&self) -> serde_json::Value {
        serde_json::json!({
            "valid": true,
            "total": self.total,
            "success": self.success,
            "failed": self.failed,
            "skipped": self.skipped,
            "error": self.error,
            "time": self.time,
            "truncated": self.truncated,
        })
    }
}

/// The `report` column of an unreadable report.
pub(crate) fn invalid(reason: &str) -> serde_json::Value {
    serde_json::json!({ "valid": false, "error": reason })
}

/// Cuts `s` to at most `max` bytes on a character boundary, without control characters
/// other than newline and tab.
fn clip(s: &str, max: usize) -> String {
    let mut out = String::with_capacity(s.len().min(max));
    for c in s.chars() {
        if c.is_control() && c != '\n' && c != '\t' {
            continue;
        }
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

/// Appends to a bounded text buffer (stops growing past `max`).
fn append(buf: &mut String, text: &str, max: usize) {
    if buf.len() < max + 4 {
        let room = max + 4 - buf.len();
        let mut cut = text.len().min(room);
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        buf.push_str(&text[..cut]);
    }
}

/// Splits the upload into its gzip members and inflates each under the shared cap.
pub(crate) fn inflate(data: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    let mut rest = data;
    let mut budget = INFLATED_CAP;
    let mut files = Vec::new();
    while !rest.is_empty() {
        if files.len() == MAX_FILES {
            return Err("too many report files");
        }
        if !rest.starts_with(&[0x1f, 0x8b]) {
            return Err("not a gzip stream");
        }
        let mut out = Vec::new();
        let mut decoder = flate2::bufread::GzDecoder::new(rest).take(budget + 1);
        decoder
            .read_to_end(&mut out)
            .map_err(|_| "invalid gzip data")?;
        if out.len() as u64 > budget {
            return Err("report too large when decompressed");
        }
        budget -= out.len() as u64;
        rest = decoder.into_inner().into_inner();
        files.push(out);
    }
    if files.is_empty() {
        return Err("empty report");
    }
    Ok(files)
}

fn attr(e: &BytesStart<'_>, name: &str) -> Option<String> {
    e.attributes().flatten().find_map(|a| {
        (a.key.local_name().as_ref() == name).then(|| {
            a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map(|v| v.into_owned())
                .unwrap_or_default()
        })
    })
}

/// `time="1.5"`; anything else (including negative, NaN) counts as zero.
fn seconds(value: Option<String>) -> f64 {
    value
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|t| t.is_finite() && *t >= 0.0 && *t < 1e9)
        .unwrap_or(0.0)
}

#[derive(Default)]
struct Open {
    status: Option<CaseStatus>,
    suite: String,
    name: String,
    classname: String,
    file: Option<String>,
    time: f64,
    message: Option<String>,
    output: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Text {
    None,
    /// Inside `<failure>`/`<error>`, or `<system-out>`/`<system-err>` of a case.
    Output,
}

/// Parses one XML document into `report`.
fn document(xml: &[u8], report: &mut Report) -> Result<(), &'static str> {
    let mut reader = Reader::from_reader(xml);
    let mut buf = Vec::new();
    let mut suites: Vec<String> = Vec::new();
    let mut case: Option<Open> = None;
    let mut text = Text::None;
    let mut depth = 0usize;
    let mut root_seen = false;
    loop {
        let event = reader
            .read_event_into(&mut buf)
            .map_err(|_| "malformed XML")?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let empty = matches!(event, Event::Empty(_));
                if !empty {
                    depth += 1;
                    if depth > MAX_DEPTH {
                        return Err("XML nested too deeply");
                    }
                }
                let name = e.local_name();
                let name = name.as_ref();
                if !root_seen {
                    root_seen = true;
                    if name != "testsuites" && name != "testsuite" {
                        return Err("not a JUnit report");
                    }
                }
                match name {
                    "testsuite" if !empty => {
                        suites.push(clip(&attr(e, "name").unwrap_or_default(), NAME_BYTES));
                    }
                    "testcase" => {
                        let open = Open {
                            suite: suites.last().cloned().unwrap_or_default(),
                            name: clip(&attr(e, "name").unwrap_or_default(), NAME_BYTES),
                            classname: clip(&attr(e, "classname").unwrap_or_default(), NAME_BYTES),
                            file: attr(e, "file").map(|f| clip(&f, NAME_BYTES)),
                            time: seconds(attr(e, "time")),
                            ..Open::default()
                        };
                        if empty {
                            close(open, report);
                        } else {
                            case = Some(open);
                        }
                    }
                    "failure" | "error" | "skipped" => {
                        if let Some(c) = case.as_mut() {
                            let status = match name {
                                "failure" => CaseStatus::Failed,
                                "error" => CaseStatus::Error,
                                _ => CaseStatus::Skipped,
                            };
                            // A failure or error outranks a skip.
                            if c.status.is_none() || c.status == Some(CaseStatus::Skipped) {
                                c.status = Some(status);
                            }
                            if status != CaseStatus::Skipped {
                                if c.message.is_none() {
                                    c.message = attr(e, "message").map(|m| clip(&m, MESSAGE_BYTES));
                                }
                                if !empty {
                                    text = Text::Output;
                                }
                            }
                        }
                    }
                    "system-out" | "system-err" if !empty && case.is_some() => {
                        text = Text::Output;
                    }
                    _ => {}
                }
            }
            Event::End(e) => {
                depth = depth.saturating_sub(1);
                match e.local_name().as_ref() {
                    "testsuite" => {
                        suites.pop();
                    }
                    "testcase" => {
                        if let Some(c) = case.take() {
                            close(c, report);
                        }
                        text = Text::None;
                    }
                    "failure" | "error" | "system-out" | "system-err" => text = Text::None,
                    _ => {}
                }
            }
            Event::Text(t) if text == Text::Output => {
                if let Some(c) = case.as_mut() {
                    append(&mut c.output, &t.xml10_content(), OUTPUT_BYTES);
                }
            }
            Event::CData(t) if text == Text::Output => {
                if let Some(c) = case.as_mut() {
                    append(&mut c.output, &t.xml10_content(), OUTPUT_BYTES);
                }
            }
            Event::GeneralRef(r) if text == Text::Output => {
                // Character references and the predefined entities only; any other
                // entity (DTD-declared, external) is dropped, never expanded.
                let resolved = match r.resolve_char_ref() {
                    Ok(Some(c)) => Some(c.to_string()),
                    Ok(None) => quick_xml::escape::resolve_predefined_entity(&r.xml10_content())
                        .map(str::to_owned),
                    Err(_) => None,
                };
                if let (Some(c), Some(s)) = (case.as_mut(), resolved) {
                    append(&mut c.output, &s, OUTPUT_BYTES);
                }
            }
            Event::Eof => break,
            // Declarations, DOCTYPE (never processed), comments and other text.
            _ => {}
        }
        buf.clear();
    }
    if !root_seen {
        return Err("not a JUnit report");
    }
    if depth != 0 {
        return Err("malformed XML");
    }
    Ok(())
}

fn close(c: Open, report: &mut Report) {
    let status = c.status.unwrap_or(CaseStatus::Success);
    report.total += 1;
    report.time += c.time;
    match status {
        CaseStatus::Success => report.success += 1,
        CaseStatus::Skipped => report.skipped += 1,
        CaseStatus::Failed => report.failed += 1,
        CaseStatus::Error => report.error += 1,
    }
    if matches!(status, CaseStatus::Failed | CaseStatus::Error) {
        if report.cases.len() == MAX_CASES {
            report.truncated = true;
            return;
        }
        let output = clip(c.output.trim(), OUTPUT_BYTES);
        report.cases.push(Case {
            status,
            suite: c.suite,
            name: c.name,
            classname: c.classname,
            file: c.file,
            execution_time: c.time,
            message: c.message,
            system_output: (!output.is_empty()).then_some(output),
        });
    }
}

/// Inflates and parses an uploaded report.
pub(crate) fn parse(data: &[u8]) -> Result<Report, &'static str> {
    let files = inflate(data)?;
    let mut report = Report::default();
    for xml in &files {
        document(xml, &mut report)?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn gz(xml: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(xml).unwrap();
        e.finish().unwrap()
    }

    const SAMPLE: &str = r#"<?xml version="1.0"?>
<testsuites>
  <testsuite name="unit">
    <testcase classname="math" name="adds" time="0.5"/>
    <testcase classname="math" name="divides" file="src/math.rs" time="1.25">
      <failure message="expected 2 &amp; got 3">assertion &lt;failed&gt;&#33;</failure>
    </testcase>
    <testcase classname="io" name="reads"><skipped/></testcase>
    <testcase classname="io" name="writes"><error message="boom"/><system-err>disk full</system-err></testcase>
  </testsuite>
</testsuites>"#;

    #[test]
    fn totals_and_failed_cases() {
        let mut data = gz(SAMPLE.as_bytes());
        data.extend(gz(
            br#"<testsuite name="more"><testcase classname="c" name="ok" time="2"/></testsuite>"#,
        ));
        let r = parse(&data).unwrap();
        assert_eq!(
            (r.total, r.success, r.failed, r.skipped, r.error),
            (5, 2, 1, 1, 1)
        );
        assert!((r.time - 3.75).abs() < 1e-9);
        assert_eq!(r.cases.len(), 2);
        let f = &r.cases[0];
        assert_eq!(f.status, CaseStatus::Failed);
        assert_eq!(f.suite, "unit");
        assert_eq!(f.file.as_deref(), Some("src/math.rs"));
        assert_eq!(f.message.as_deref(), Some("expected 2 & got 3"));
        assert_eq!(f.system_output.as_deref(), Some("assertion <failed>!"));
        assert_eq!(r.cases[1].system_output.as_deref(), Some("disk full"));
        assert!(!r.truncated);
    }

    #[test]
    fn external_entities_are_never_resolved() {
        let xxe = br#"<?xml version="1.0"?>
<!DOCTYPE t [<!ENTITY xxe SYSTEM "file:///etc/passwd"><!ENTITY web SYSTEM "http://169.254.169.254/">]>
<testsuite name="s"><testcase name="n" classname="c"><failure message="&xxe;">&xxe;&web;</failure></testcase></testsuite>"#;
        let r = parse(&gz(xxe)).unwrap();
        assert_eq!(r.failed, 1);
        let c = &r.cases[0];
        assert!(c.message.as_deref().unwrap_or_default().is_empty());
        assert_eq!(c.system_output, None);
    }

    #[test]
    fn entity_expansion_is_inert() {
        let mut lol =
            String::from("<?xml version=\"1.0\"?>\n<!DOCTYPE lolz [<!ENTITY lol \"lol\">");
        for i in 1..10 {
            let prev = if i == 1 {
                "lol".to_owned()
            } else {
                format!("lol{}", i - 1)
            };
            lol.push_str(&format!(
                "<!ENTITY lol{i} \"{}\">",
                format!("&{prev};").repeat(10)
            ));
        }
        lol.push_str(
            "]><testsuite><testcase name=\"x\"><failure>&lol9;</failure></testcase></testsuite>",
        );
        let r = parse(&gz(lol.as_bytes())).unwrap();
        assert_eq!(r.failed, 1);
        assert_eq!(r.cases[0].system_output, None);
    }

    #[test]
    fn gzip_bombs_and_garbage_are_refused() {
        // 80 MiB of zeros compress to ~80 KiB.
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        let zeros = vec![0u8; 1 << 20];
        for _ in 0..80 {
            e.write_all(&zeros).unwrap();
        }
        let bomb = e.finish().unwrap();
        assert!(bomb.len() < 1 << 20);
        assert_eq!(parse(&bomb), Err("report too large when decompressed"));
        assert_eq!(parse(b"<testsuite/>"), Err("not a gzip stream"));
        assert_eq!(parse(b""), Err("empty report"));
        let mut truncated = gz(SAMPLE.as_bytes());
        truncated.truncate(truncated.len() - 12);
        assert!(parse(&truncated).is_err());
        let many: Vec<u8> = (0..=MAX_FILES).flat_map(|_| gz(b"<testsuite/>")).collect();
        assert_eq!(parse(&many), Err("too many report files"));
    }

    #[test]
    fn malformed_or_foreign_xml_is_invalid() {
        for bad in [
            &b"<testsuite><testcase></testsuite>"[..],
            b"<html><body/></html>",
            b"not xml at all",
            b"<testsuite><testcase name='a'>",
        ] {
            assert!(parse(&gz(bad)).is_err(), "{}", String::from_utf8_lossy(bad));
        }
        let deep = format!(
            "<testsuite>{}{}</testsuite>",
            "<a>".repeat(100),
            "</a>".repeat(100)
        );
        assert_eq!(parse(&gz(deep.as_bytes())), Err("XML nested too deeply"));
    }

    #[test]
    fn stored_text_is_capped() {
        let many: String = (0..MAX_CASES + 5)
            .map(|i| format!("<testcase name=\"t{i}\"><failure/></testcase>"))
            .collect();
        let long = "x".repeat(10_000);
        let xml = format!(
            "<testsuite name=\"{long}\">{many}<testcase name=\"{long}\"><error message=\"{long}\">{}</error></testcase></testsuite>",
            "y\u{1}".repeat(20_000)
        );
        let r = parse(&gz(xml.as_bytes())).unwrap();
        assert_eq!(r.failed, (MAX_CASES + 5) as i64);
        assert_eq!(r.error, 1);
        assert_eq!(r.cases.len(), MAX_CASES);
        assert!(r.truncated);
        assert!(r.cases.iter().all(|c| c.suite.len() <= NAME_BYTES));
        let small = format!(
            "<testsuite><testcase name=\"{long}\"><error message=\"{long}\">{}</error></testcase></testsuite>",
            "y\u{1}".repeat(20_000)
        );
        let c = &parse(&gz(small.as_bytes())).unwrap().cases[0];
        assert_eq!(c.name.len(), NAME_BYTES);
        assert_eq!(c.message.as_ref().unwrap().len(), MESSAGE_BYTES);
        let out = c.system_output.as_ref().unwrap();
        assert!(out.len() <= OUTPUT_BYTES && !out.contains('\u{1}'));
    }
}
