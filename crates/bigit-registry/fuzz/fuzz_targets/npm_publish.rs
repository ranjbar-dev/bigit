//! `npm publish` bodies: the streaming splitter must give the same result however the
//! body is chunked, decode exactly the attachment's base64 and keep everything else; then
//! the publish document and the tarball are validated.
//!
//! Input: one byte choosing the chunk size, then the body.
#![no_main]

use base64::{
    Engine,
    alphabet::STANDARD,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig},
};
use bigit_registry::packages::{
    archive::{self, Layout, Limits},
    names::NpmName,
    npm::{NpmError, SplitLimits, Splitter, parse_publish},
};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

const LIMITS: SplitLimits = SplitLimits {
    max_metadata: 64 * 1024,
    max_attachment: 256 * 1024,
};

/// Feeds `body` in chunks of `size` bytes: `(metadata, attachment name and size, decoded)`.
#[allow(clippy::type_complexity)]
fn split(body: &[u8], size: usize) -> Result<(Vec<u8>, Option<(String, u64)>, Vec<u8>), NpmError> {
    let mut splitter = Splitter::new(LIMITS);
    let mut out = Vec::new();
    for chunk in body.chunks(size.max(1)) {
        splitter.push(chunk, &mut out)?;
    }
    let split = splitter.finish()?;
    Ok((
        split.metadata,
        split.attachment.map(|a| (a.name, a.size)),
        out,
    ))
}

/// Base64 as the splitter reads it: padding optional at the end, trailing bits ignored.
const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

fuzz_target!(|data: &[u8]| {
    let Some((&chunk, body)) = data.split_first() else {
        return;
    };
    let whole = split(body, body.len());
    let chunked = split(body, usize::from(chunk % 16) + 1);
    assert_eq!(whole, chunked, "the result depends on chunking");
    let Ok((metadata, attachment, decoded)) = whole else {
        return;
    };
    assert!(metadata.len() <= LIMITS.max_metadata);
    assert!(decoded.len() as u64 <= LIMITS.max_attachment);
    assert_eq!(attachment.as_ref().map_or(0, |a| a.1), decoded.len() as u64);

    // Against a plain JSON parse of the whole body.
    if let (Ok(mut original), Ok(meta)) = (
        serde_json::from_slice::<Value>(body),
        serde_json::from_slice::<Value>(&metadata),
    ) {
        if let Some((name, _)) = &attachment
            && let Some(Value::String(text)) = original.pointer_mut(&format!(
                "/_attachments/{}/data",
                name.replace('~', "~0").replace('/', "~1")
            ))
        {
            let expected = LENIENT
                .decode(text.as_bytes())
                .expect("the splitter accepted base64 that does not decode");
            assert_eq!(expected, decoded, "decoded attachment differs");
            *text = String::new();
        }
        assert_eq!(original, meta, "the metadata lost or changed content");
    }

    let name = serde_json::from_slice::<Value>(&metadata)
        .ok()
        .and_then(|v| {
            v.get("name")
                .and_then(Value::as_str)
                .and_then(NpmName::parse)
        });
    let Some(name) = name else { return };
    let info =
        attachment.map(|(name, size)| bigit_registry::packages::npm::AttachmentInfo { name, size });
    if parse_publish(&metadata, &name, info.as_ref()).is_ok() && info.is_some() {
        let limits = Limits {
            max_inflated: 1 << 20,
            max_entries: 1000,
            max_capture: 64 * 1024,
        };
        if let Ok(found) = archive::inspect(decoded.as_slice(), &Layout::Npm, limits) {
            assert!(found.inflated <= limits.max_inflated);
            assert!(found.entries <= limits.max_entries);
            assert!(
                found
                    .manifest
                    .is_some_and(|m| m.len() as u64 <= limits.max_capture)
            );
        }
    }
});
