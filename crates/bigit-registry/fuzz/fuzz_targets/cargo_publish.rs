//! `cargo publish` bodies as the server reads them: `u32 LE` metadata length, metadata
//! JSON, `u32 LE` crate length, the `.crate` (gzip tar), then the packaged `Cargo.toml`.
//! Accepted metadata must give a one-line index entry and a safe archive root.
#![no_main]

use bigit_registry::packages::{
    archive::{self, Layout, Limits},
    cargo::{MAX_METADATA, check_manifest, parse_metadata},
    names::crate_name,
};
use libfuzzer_sys::fuzz_target;

fn take<'a>(body: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    if body.len() < n {
        return None;
    }
    let (head, tail) = body.split_at(n);
    *body = tail;
    Some(head)
}

fn length(body: &mut &[u8]) -> Option<u32> {
    take(body, 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fuzz_target!(|data: &[u8]| {
    let mut body = data;
    let Some(meta_len) = length(&mut body) else {
        return;
    };
    if meta_len > MAX_METADATA {
        return;
    }
    let Some(meta) = take(&mut body, meta_len as usize) else {
        // Short bodies: the metadata parser still sees the bytes that arrived.
        let _ = parse_metadata(body);
        return;
    };
    let Ok(valid) = parse_metadata(meta) else {
        return;
    };
    assert!(crate_name(&valid.name));
    assert_eq!(valid.version.to_string(), valid.vers);
    let line = serde_json::to_string(&valid.line).expect("index line serializes");
    assert!(!line.contains('\n'), "an index line spans lines");
    let root = format!("{}-{}", valid.name, valid.vers);
    assert!(!root.contains('/') && !root.contains('\\') && !root.contains(".."));

    let Some(crate_len) = length(&mut body) else {
        return;
    };
    let Some(krate) = take(&mut body, crate_len as usize) else {
        return;
    };
    let limits = Limits {
        max_inflated: 1 << 20,
        max_entries: 1000,
        max_capture: 64 * 1024,
    };
    let Ok(found) = archive::inspect(krate, &Layout::Cargo { root }, limits) else {
        return;
    };
    assert!(found.inflated <= limits.max_inflated);
    assert!(found.entries <= limits.max_entries);
    if let Some(manifest) = found.manifest {
        assert!(manifest.len() as u64 <= limits.max_capture);
        let _ = check_manifest(&manifest, &valid.name, &valid.vers);
    }
});
