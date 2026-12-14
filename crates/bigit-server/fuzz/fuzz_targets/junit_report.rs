//! JUnit reports uploaded by jobs (`artifacts:reports:junit`): concatenated gzip members
//! of untrusted XML. The report must stay bounded and consistent whatever the input.
//!
//! Input: flag byte; with bit 0 the rest is the raw upload, otherwise it is one XML file
//! that is gzipped first (so the fuzzer reaches the XML reader).
#![no_main]

#[allow(dead_code)]
#[path = "../../src/ci/junit.rs"]
mod junit;

use flate2::{Compression, write::GzEncoder};
use libfuzzer_sys::fuzz_target;
use std::io::Write;

// Caps of src/ci/junit.rs (private there).
const NAME_BYTES: usize = 1024;
const MESSAGE_BYTES: usize = 4096;
const OUTPUT_BYTES: usize = 16384;

fn clean(s: &str, max: usize) {
    assert!(s.len() <= max, "{} bytes over {max}", s.len());
    assert!(!s.chars().any(|c| c.is_control() && c != '\n' && c != '\t'));
}

fuzz_target!(|data: &[u8]| {
    let Some((&flags, rest)) = data.split_first() else {
        return;
    };
    let upload = if flags & 1 != 0 {
        rest.to_vec()
    } else {
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        gz.write_all(rest).expect("in memory");
        gz.finish().expect("in memory")
    };
    let Ok(report) = junit::parse(&upload) else {
        return;
    };
    assert_eq!(
        report.total,
        report.success + report.failed + report.skipped + report.error
    );
    assert!(report.time.is_finite() && report.time >= 0.0);
    assert!(report.cases.len() <= junit::MAX_CASES);
    assert_eq!(
        report.cases.len() as i64,
        (report.failed + report.error).min(junit::MAX_CASES as i64)
    );
    assert_eq!(
        report.truncated,
        report.failed + report.error > junit::MAX_CASES as i64
    );
    for case in &report.cases {
        assert!(matches!(
            case.status,
            junit::CaseStatus::Failed | junit::CaseStatus::Error
        ));
        for s in [&case.suite, &case.name, &case.classname] {
            clean(s, NAME_BYTES);
        }
        if let Some(f) = &case.file {
            clean(f, NAME_BYTES);
        }
        if let Some(m) = &case.message {
            clean(m, MESSAGE_BYTES);
        }
        if let Some(o) = &case.system_output {
            clean(o, OUTPUT_BYTES);
        }
        assert!(case.execution_time.is_finite() && case.execution_time >= 0.0);
    }
    let _ = report.summary().to_string();
});
