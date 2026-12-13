//! Upload helpers: display names, content sniffing and how a file may be served.
//!
//! The client's file name is metadata only: it is shown, used in `Content-Disposition` and
//! in the Markdown link text and URL, but never in a storage path.

use crate::key::UploadSecret;

/// Bytes [`sniff`] needs from the start of a file.
pub const SNIFF_LEN: usize = 512;
/// Longest sanitised display name in bytes.
pub const MAX_FILE_NAME_BYTES: usize = 255;
/// Name used when nothing usable is left after sanitising.
pub const FALLBACK_FILE_NAME: &str = "file";

/// `Content-Security-Policy` for every served upload.
pub const UPLOAD_CSP: &str = "default-src 'none'; sandbox";

/// What an upload's bytes are, judged by magic bytes and never by the client's name or
/// declared `Content-Type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentKind {
    /// PNG image.
    Png,
    /// JPEG image.
    Jpeg,
    /// GIF image.
    Gif,
    /// WebP image.
    Webp,
    /// PDF document.
    Pdf,
    /// ZIP archive (also docx, xlsx, jar, ...).
    Zip,
    /// gzip stream.
    Gzip,
    /// HTML, SVG or other XML: active content that must never render on our origin.
    Markup,
    /// Anything else.
    Other,
}

impl ContentKind {
    /// Stable lowercase name for storing in the database.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::Gif => "gif",
            Self::Webp => "webp",
            Self::Pdf => "pdf",
            Self::Zip => "zip",
            Self::Gzip => "gzip",
            Self::Markup => "markup",
            Self::Other => "other",
        }
    }

    /// Inverse of [`ContentKind::as_str`].
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "png" => Self::Png,
            "jpeg" => Self::Jpeg,
            "gif" => Self::Gif,
            "webp" => Self::Webp,
            "pdf" => Self::Pdf,
            "zip" => Self::Zip,
            "gzip" => Self::Gzip,
            "markup" => Self::Markup,
            "other" => Self::Other,
            _ => return None,
        })
    }

    /// Only these raster image types may be displayed inline (and in Markdown `<img>`).
    /// SVG and HTML never are.
    pub fn is_inline_image(self) -> bool {
        matches!(self, Self::Png | Self::Jpeg | Self::Gif | Self::Webp)
    }

    /// The `Content-Type` to serve. Markup and unknown content is served as opaque bytes.
    pub fn content_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
            Self::Pdf => "application/pdf",
            Self::Zip => "application/zip",
            Self::Gzip => "application/gzip",
            Self::Markup | Self::Other => "application/octet-stream",
        }
    }
}

/// Classify a file by its first bytes (pass at least [`SNIFF_LEN`] bytes when available).
pub fn sniff(head: &[u8]) -> ContentKind {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return ContentKind::Png;
    }
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return ContentKind::Jpeg;
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return ContentKind::Gif;
    }
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return ContentKind::Webp;
    }
    if head.starts_with(b"%PDF-") {
        return ContentKind::Pdf;
    }
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        return ContentKind::Zip;
    }
    if head.starts_with(&[0x1F, 0x8B]) {
        return ContentKind::Gzip;
    }
    if looks_like_markup(head) {
        return ContentKind::Markup;
    }
    ContentKind::Other
}

/// Browser-style markup detection: after an optional BOM and whitespace, the content
/// starts with a tag browsers would treat as HTML, SVG or XML. Decoded as UTF-8 and as
/// UTF-16 (BOM-marked) so `<\0s\0v\0g\0` is caught too.
fn looks_like_markup(head: &[u8]) -> bool {
    const PREFIXES: &[&str] = &[
        "<?xml",
        "<!doctype",
        "<html",
        "<head",
        "<body",
        "<svg",
        "<script",
        "<iframe",
        "<!--",
        "<style",
        "<title",
        "<div",
        "<a ",
        "<a>",
        "<img",
        "<table",
        "<p ",
        "<p>",
        "<br",
        "<h1",
        "<font",
        "<b ",
        "<b>",
        "<xsl",
        "<rdf",
        "<math",
        "<object",
        "<embed",
    ];
    let text: String = if let Some(rest) = head.strip_prefix(&[0xFF, 0xFE]) {
        decode_utf16(rest, u16::from_le_bytes)
    } else if let Some(rest) = head.strip_prefix(&[0xFE, 0xFF]) {
        decode_utf16(rest, u16::from_be_bytes)
    } else {
        let rest = head.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(head);
        String::from_utf8_lossy(rest).into_owned()
    };
    let start = text
        .trim_start_matches(|c: char| c.is_whitespace() || c == '\0')
        .to_ascii_lowercase();
    PREFIXES.iter().any(|p| start.starts_with(p))
}

fn decode_utf16(bytes: &[u8], read: fn([u8; 2]) -> u16) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|pair| read(*pair));
    char::decode_utf16(units)
        .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn invisible(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}'
        )
}

/// Turn a client-supplied file name into a safe display name.
///
/// Drops any directory part (`/` or `\`), control, bidi-override and zero-width
/// characters; replaces `<>:"|?*` with `_`; trims spaces and dots at both ends; and caps
/// the length at [`MAX_FILE_NAME_BYTES`] keeping a short extension. Returns
/// [`FALLBACK_FILE_NAME`] if nothing is left.
pub fn sanitize_file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = base
        .chars()
        .filter(|&c| !invisible(c))
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' => '_',
            c => c,
        })
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c.is_whitespace() || c == '.');
    if trimmed.is_empty() {
        return FALLBACK_FILE_NAME.to_owned();
    }
    if trimmed.len() <= MAX_FILE_NAME_BYTES {
        return trimmed.to_owned();
    }
    let (stem, ext) = match trimmed.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 16 => (stem, Some(ext)),
        _ => (trimmed, None),
    };
    let budget = MAX_FILE_NAME_BYTES - ext.map_or(0, |e| e.len() + 1);
    let mut cut = budget.min(stem.len());
    while !stem.is_char_boundary(cut) {
        cut -= 1;
    }
    let stem = stem[..cut].trim_end_matches(|c: char| c.is_whitespace() || c == '.');
    match ext {
        Some(ext) => format!("{stem}.{ext}"),
        None => stem.to_owned(),
    }
}

/// How the browser should treat a served upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    /// Display in the page (safe raster images only).
    Inline,
    /// Download.
    Attachment,
}

/// The disposition for a sniffed kind: inline only for [`ContentKind::is_inline_image`].
pub fn disposition(kind: ContentKind) -> Disposition {
    if kind.is_inline_image() {
        Disposition::Inline
    } else {
        Disposition::Attachment
    }
}

/// RFC 3986 unreserved characters plus the RFC 8187 `attr-char` extras.
fn attr_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
        )
}

fn percent_encode(text: &str, keep: fn(u8) -> bool) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(text.len());
    for &b in text.as_bytes() {
        if keep(b) {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[usize::from(b >> 4)] as char);
            out.push(HEX[usize::from(b & 0x0f)] as char);
        }
    }
    out
}

/// `Content-Disposition` value with an ASCII `filename` fallback and an RFC 8187
/// `filename*` carrying the exact UTF-8 name.
pub fn content_disposition(disposition: Disposition, file_name: &str) -> String {
    let name = sanitize_file_name(file_name);
    let ascii: String = name
        .chars()
        .map(|c| match c {
            ' '..='~' if c != '"' && c != '\\' && c != '%' => c,
            _ => '_',
        })
        .collect();
    let kind = match disposition {
        Disposition::Inline => "inline",
        Disposition::Attachment => "attachment",
    };
    format!(
        "{kind}; filename=\"{ascii}\"; filename*=UTF-8''{}",
        percent_encode(&name, attr_char)
    )
}

/// Response headers for serving an upload, as data the server applies verbatim:
/// `Content-Type`, `Content-Disposition`, `X-Content-Type-Options: nosniff`,
/// `Content-Security-Policy: default-src 'none'; sandbox` and
/// `Cross-Origin-Resource-Policy: same-origin`. `Content-Length` and caching are left to
/// the server.
pub fn serve_headers(kind: ContentKind, file_name: &str) -> [(&'static str, String); 5] {
    [
        ("content-type", kind.content_type().to_owned()),
        (
            "content-disposition",
            content_disposition(disposition(kind), file_name),
        ),
        ("x-content-type-options", "nosniff".to_owned()),
        ("content-security-policy", UPLOAD_CSP.to_owned()),
        ("cross-origin-resource-policy", "same-origin".to_owned()),
    ]
}

/// The root-relative path used inside Markdown: `/uploads/<secret>/<percent-encoded name>`.
/// `bigit-markdown` rewrites it to the project's upload route when rendering.
pub fn markdown_path(secret: &UploadSecret, file_name: &str) -> String {
    let name = sanitize_file_name(file_name);
    let unreserved = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~');
    format!(
        "/uploads/{}/{}",
        secret.as_str(),
        percent_encode(&name, unreserved)
    )
}

/// The Markdown snippet the editor inserts: `![name](path)` for inline images,
/// `[name](path)` otherwise.
pub fn markdown_link(secret: &UploadSecret, file_name: &str, kind: ContentKind) -> String {
    let name = sanitize_file_name(file_name);
    let mut text = String::with_capacity(name.len());
    for c in name.chars() {
        if matches!(
            c,
            '[' | ']' | '\\' | '*' | '_' | '`' | '<' | '>' | '!' | '#' | '@' | '~' | '&'
        ) {
            text.push('\\');
        }
        text.push(c);
    }
    let bang = if kind.is_inline_image() { "!" } else { "" };
    format!("{bang}[{text}]({})", markdown_path(secret, &name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_magic_bytes() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), ContentKind::Png);
        assert_eq!(sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), ContentKind::Jpeg);
        assert_eq!(sniff(b"GIF89a.."), ContentKind::Gif);
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), ContentKind::Webp);
        assert_eq!(sniff(b"%PDF-1.7"), ContentKind::Pdf);
        assert_eq!(sniff(b"PK\x03\x04"), ContentKind::Zip);
        assert_eq!(sniff(&[0x1F, 0x8B, 8]), ContentKind::Gzip);
        assert_eq!(sniff(b"hello world"), ContentKind::Other);
        assert_eq!(sniff(b""), ContentKind::Other);
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVE"), ContentKind::Other);
    }

    #[test]
    fn markup_is_detected_in_disguise() {
        for markup in [
            &b"<svg xmlns='http://www.w3.org/2000/svg'><script>alert(1)</script></svg>"[..],
            b"  \n<?xml version=\"1.0\"?><svg/>",
            b"\xEF\xBB\xBF<!DOCTYPE html><html>",
            b"<HTML><body onload=alert(1)>",
            b"\xFF\xFE<\0s\0v\0g\0>\0",
            b"\xFE\xFF\0<\0h\0t\0m\0l",
            b"<script>alert(1)</script>",
            b"\0\0<iframe src=x>",
        ] {
            assert_eq!(
                sniff(markup),
                ContentKind::Markup,
                "{:?}",
                String::from_utf8_lossy(markup)
            );
        }
    }

    #[test]
    fn only_raster_images_are_inline() {
        for kind in [
            ContentKind::Png,
            ContentKind::Jpeg,
            ContentKind::Gif,
            ContentKind::Webp,
        ] {
            assert_eq!(disposition(kind), Disposition::Inline);
        }
        for kind in [
            ContentKind::Markup,
            ContentKind::Pdf,
            ContentKind::Zip,
            ContentKind::Gzip,
            ContentKind::Other,
        ] {
            assert_eq!(disposition(kind), Disposition::Attachment);
        }
        assert_eq!(
            ContentKind::Markup.content_type(),
            "application/octet-stream"
        );
    }

    #[test]
    fn kind_names_round_trip() {
        for kind in [
            ContentKind::Png,
            ContentKind::Jpeg,
            ContentKind::Gif,
            ContentKind::Webp,
            ContentKind::Pdf,
            ContentKind::Zip,
            ContentKind::Gzip,
            ContentKind::Markup,
            ContentKind::Other,
        ] {
            assert_eq!(ContentKind::parse(kind.as_str()), Some(kind));
        }
        assert_eq!(ContentKind::parse("svg"), None);
    }

    #[test]
    fn sanitizes_names() {
        assert_eq!(sanitize_file_name("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_file_name("C:\\Users\\x\\report.pdf"), "report.pdf");
        assert_eq!(sanitize_file_name("a\0b\nc\u{202E}gpj.exe"), "abcgpj.exe");
        assert_eq!(sanitize_file_name("..."), FALLBACK_FILE_NAME);
        assert_eq!(sanitize_file_name(""), FALLBACK_FILE_NAME);
        assert_eq!(sanitize_file_name("dir/"), FALLBACK_FILE_NAME);
        assert_eq!(sanitize_file_name(" .hidden. "), "hidden");
        assert_eq!(sanitize_file_name("a<b>:\"c\"|?*.txt"), "a_b___c____.txt");
        assert_eq!(sanitize_file_name("résumé 2024.pdf"), "résumé 2024.pdf");

        let long = format!("{}.png", "é".repeat(300));
        let name = sanitize_file_name(&long);
        assert!(name.len() <= MAX_FILE_NAME_BYTES, "{}", name.len());
        assert!(name.ends_with("é.png"), "{name}");
        let long = "x".repeat(400);
        assert_eq!(sanitize_file_name(&long).len(), MAX_FILE_NAME_BYTES);
    }

    #[test]
    fn disposition_headers() {
        assert_eq!(
            content_disposition(Disposition::Attachment, "a \"b\";\r\nx: y.html"),
            "attachment; filename=\"a _b_;x_ y.html\"; filename*=UTF-8''a%20_b_%3Bx_%20y.html"
        );
        assert_eq!(
            content_disposition(Disposition::Inline, "résumé.png"),
            "inline; filename=\"r_sum_.png\"; filename*=UTF-8''r%C3%A9sum%C3%A9.png"
        );
    }

    #[test]
    fn serve_headers_are_complete() {
        let headers = serve_headers(ContentKind::Markup, "x.svg");
        let get = |name: &str| {
            headers
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("content-type"), Some("application/octet-stream"));
        assert!(
            get("content-disposition")
                .unwrap()
                .starts_with("attachment;")
        );
        assert_eq!(get("x-content-type-options"), Some("nosniff"));
        assert_eq!(
            get("content-security-policy"),
            Some("default-src 'none'; sandbox")
        );
        assert_eq!(get("cross-origin-resource-policy"), Some("same-origin"));
        let headers = serve_headers(ContentKind::Png, "x.png");
        assert!(headers[1].1.starts_with("inline;"));
        assert_eq!(headers[0].1, "image/png");
    }

    #[test]
    fn markdown_snippets() {
        let secret = UploadSecret::parse("0123456789abcdef0123456789abcdef").unwrap();
        assert_eq!(
            markdown_link(&secret, "shot [1].png", ContentKind::Png),
            "![shot \\[1\\].png](/uploads/0123456789abcdef0123456789abcdef/shot%20%5B1%5D.png)"
        );
        assert_eq!(
            markdown_link(&secret, "../x?.svg", ContentKind::Markup),
            "[x\\_.svg](/uploads/0123456789abcdef0123456789abcdef/x_.svg)"
        );
        assert_eq!(
            markdown_path(&secret, "a/b#c.txt"),
            "/uploads/0123456789abcdef0123456789abcdef/b%23c.txt"
        );
    }
}
