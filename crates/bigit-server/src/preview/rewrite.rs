//! What the preview changes in the site's responses and in the page's requests. Pure
//! functions on bytes: pages may use any encoding that contains ASCII.
//!
//! The site's origin is replaced by the preview's origin wherever a page, a style sheet, a
//! script or an API answer names it, so links and requests stay in the preview. What the
//! page sends is changed back, so the site never stores a preview address.

/// The spellings of `origin` (`https://host`) a text may contain, and the same spelling of
/// its replacement: plain, escaped in JSON (`https:\/\/host`), and in a form or query.
fn spellings(origin: &str) -> [String; 3] {
    [
        origin.to_owned(),
        origin.replace('/', "\\/"),
        origin.replace(':', "%3A").replace('/', "%2F"),
    ]
}

/// Whether an origin that ends before `rest` really ends there: `https://a.com` must not
/// match the start of `https://a.com.evil.net` or `https://a.community`.
fn ends(rest: &[u8]) -> bool {
    match rest {
        [] => true,
        [b'.', next, ..] => !next.is_ascii_alphanumeric(),
        [c, ..] => !(c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b':' | b'@')),
    }
}

/// Replaces every origin in `from` with `to`.
pub fn origins(input: &[u8], from: &[String], to: &str) -> Vec<u8> {
    let to = spellings(to);
    let pairs: Vec<(String, &String)> = from
        .iter()
        .flat_map(|f| spellings(f).into_iter().zip(to.iter()))
        .collect();
    let mut out = Vec::with_capacity(input.len() + 256);
    let mut i = 0;
    while i < input.len() {
        // Every spelling starts with the scheme's `h`.
        let Some(next) = input[i..]
            .iter()
            .position(|b| b.eq_ignore_ascii_case(&b'h'))
        else {
            break;
        };
        out.extend_from_slice(&input[i..i + next]);
        i += next;
        let rest = &input[i..];
        let found = pairs.iter().find(|(f, _)| {
            rest.len() >= f.len()
                && rest[..f.len()].eq_ignore_ascii_case(f.as_bytes())
                && ends(&rest[f.len()..])
        });
        match found {
            Some((f, t)) => {
                out.extend_from_slice(t.as_bytes());
                i += f.len();
            }
            None => {
                out.push(rest[0]);
                i += 1;
            }
        }
    }
    out.extend_from_slice(&input[i.min(input.len())..]);
    out
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    (from..=haystack.len() - needle.len())
        .find(|&i| haystack[i..i + needle.len()].eq_ignore_ascii_case(needle))
}

/// The offset after the tag that opens at `at`, quotes respected.
fn tag_end(html: &[u8], at: usize) -> Option<usize> {
    let mut quote = None;
    for (i, &b) in html.iter().enumerate().skip(at) {
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i + 1),
            None => {}
        }
    }
    None
}

/// Where a script runs before every script of the page: at the start of `<head>`, else
/// after `<html>` or the doctype, else at the start. Comments are skipped.
fn first_place(html: &[u8]) -> usize {
    let mut place = 0;
    let mut i = 0;
    // The head opens near the start; a page without one is not searched to its end.
    let limit = html.len().min(64 * 1024);
    while i < limit {
        if html[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &html[i..];
        if rest.starts_with(b"<!--") {
            match find(html, b"-->", i + 4) {
                Some(end) => i = end + 3,
                None => return place,
            }
            continue;
        }
        let name: Vec<u8> = rest[1..]
            .iter()
            .take(9)
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'!')
            .map(u8::to_ascii_lowercase)
            .collect();
        let Some(end) = tag_end(html, i) else {
            return place;
        };
        match name.as_slice() {
            b"!doctype" | b"html" => place = end,
            b"head" => return end,
            _ => return place,
        }
        i = end;
    }
    place
}

/// Turns off what would keep a changed document from working: policies in `<meta>` tags
/// and the integrity of files whose addresses were replaced.
fn relax(html: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(html.len());
    let mut i = 0;
    while let Some(open) = html[i..].iter().position(|&b| b == b'<').map(|p| p + i) {
        out.extend_from_slice(&html[i..open]);
        let rest = &html[open..];
        let is = |name: &[u8]| {
            rest.len() > name.len() + 1
                && rest[1..=name.len()].eq_ignore_ascii_case(name)
                && rest[name.len() + 1].is_ascii_whitespace()
        };
        let (word, instead): (&[u8], &[u8]) = if is(b"meta") {
            (b"content-security-policy", b"x-bgit-preview-policy")
        } else if is(b"script") || is(b"link") {
            (b"integrity=", b"data-integrity=")
        } else {
            out.push(b'<');
            i = open + 1;
            continue;
        };
        let end = tag_end(html, open).unwrap_or(html.len());
        let tag = &html[open..end];
        let mut at = 0;
        while let Some(found) = find(tag, word, at) {
            out.extend_from_slice(&tag[at..found]);
            out.extend_from_slice(instead);
            at = found + word.len();
        }
        out.extend_from_slice(&tag[at..]);
        i = end;
    }
    out.extend_from_slice(&html[i..]);
    out
}

/// Whether the body looks like a whole document (and not a fragment a script loads).
pub fn is_document(html: &[u8]) -> bool {
    let start = html
        .iter()
        .position(|b| !b.is_ascii_whitespace() && !matches!(b, 0xEF | 0xBB | 0xBF))
        .unwrap_or(0);
    let head = &html[start..html.len().min(start + 9)];
    head.get(..9)
        .is_some_and(|h| h.eq_ignore_ascii_case(b"<!doctype"))
        || head
            .get(..5)
            .is_some_and(|h| h.eq_ignore_ascii_case(b"<html"))
        || head.starts_with(b"<!--")
}

/// A document with `script` as its first script.
pub fn document(html: &[u8], script: &str) -> Vec<u8> {
    let html = relax(html);
    let at = first_place(&html);
    let mut out = Vec::with_capacity(html.len() + script.len());
    out.extend_from_slice(&html[..at]);
    out.extend_from_slice(script.as_bytes());
    out.extend_from_slice(&html[at..]);
    out
}

/// A `Set-Cookie` of the site for the preview's host: no `Domain`, always `Secure`.
/// `sibling`: the cookie of another host, whose paths mean nothing here. `cross_site`: the
/// frame's host is another site than BGit's (development), which needs `SameSite=None`.
/// `None` for a cookie with the name of the preview's own.
pub fn set_cookie(value: &str, own: &str, sibling: bool, cross_site: bool) -> Option<String> {
    let mut parts = value.split(';');
    let pair = parts.next()?.trim();
    let name = pair.split('=').next()?.trim();
    if name.eq_ignore_ascii_case(own) {
        return None;
    }
    let mut out = pair.to_owned();
    for attribute in parts {
        let attribute = attribute.trim();
        let key = attribute
            .split('=')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        match key.as_str() {
            "" | "domain" | "secure" => continue,
            "path" if sibling => continue,
            "samesite" if cross_site => continue,
            _ => {}
        }
        out.push_str("; ");
        out.push_str(attribute);
    }
    out.push_str("; Secure");
    if sibling {
        out.push_str("; Path=/");
    }
    if cross_site {
        out.push_str("; SameSite=None");
    }
    Some(out)
}

/// The page's `Cookie` header without the preview's own cookie.
pub fn cookies(value: &str, own: &str) -> Option<String> {
    let kept: Vec<&str> = value
        .split(';')
        .map(str::trim)
        .filter(|c| !c.is_empty() && c.split('=').next().is_none_or(|n| n != own))
        .collect();
    (!kept.is_empty()).then(|| kept.join("; "))
}

/// The domain whose hosts count as parts of the same site: the host without its first
/// label when that leaves a domain of its own (`www.example.com` and `example.com` give
/// `example.com`), else the host (`example.co.uk` stays).
pub fn family(host: &str) -> &str {
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 3 || host.parse::<std::net::IpAddr>().is_ok() {
        return host;
    }
    let parent = host.split_once('.').map_or(host, |(_, p)| p);
    // `co.uk`, `com.au`: a public suffix, not a site.
    if labels.len() == 3 && labels[2].len() == 2 && labels[1].len() <= 3 {
        return host;
    }
    parent
}

/// Whether `host` belongs to the site at `site` (never the site's own host).
pub fn is_sibling(host: &str, site: &str) -> bool {
    let family = family(site);
    host != site
        && family.contains('.')
        && family.parse::<std::net::IpAddr>().is_err()
        && (host == family
            || host
                .strip_suffix(family)
                .is_some_and(|start| start.ends_with('.')))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREVIEW: &str = "https://p7.preview.test";

    fn swap(text: &str) -> String {
        let from = ["https://shop.com".to_owned(), "http://shop.com".to_owned()];
        String::from_utf8(origins(text.as_bytes(), &from, PREVIEW)).unwrap()
    }

    #[test]
    fn origins_are_replaced_in_every_spelling_and_only_whole() {
        assert_eq!(
            swap(r#"<a href="https://shop.com/a">x</a> HTTP://SHOP.COM"#),
            r#"<a href="https://p7.preview.test/a">x</a> https://p7.preview.test"#
        );
        assert_eq!(
            swap(r#"{"u":"https:\/\/shop.com\/a"}"#),
            r#"{"u":"https:\/\/p7.preview.test\/a"}"#
        );
        assert_eq!(
            swap("next=https%3A%2F%2Fshop.com%2Fa"),
            "next=https%3A%2F%2Fp7.preview.test%2Fa"
        );
        assert_eq!(
            swap("See https://shop.com."),
            "See https://p7.preview.test."
        );
        for same in [
            "https://shop.com.evil.net/",
            "https://shop.community/",
            "https://shop.com:8443/",
            "https://shop.com@evil.net/",
            "https://a.shop.com/",
            "hhhh",
            "",
        ] {
            assert_eq!(swap(same), same);
        }
        // Back again, as the page's requests are.
        let there = swap("url=https://shop.com/a&b=https%3A%2F%2Fshop.com");
        let back = origins(there.as_bytes(), &[PREVIEW.into()], "https://shop.com");
        assert_eq!(back, b"url=https://shop.com/a&b=https%3A%2F%2Fshop.com");
        // Bytes that are not UTF-8 pass unchanged.
        let latin = b"caf\xe9 https://shop.com \xff";
        let from = ["https://shop.com".to_owned()];
        assert_eq!(
            origins(latin, &from, "https://p.q"),
            b"caf\xe9 https://p.q \xff"
        );
    }

    fn inject(html: &str) -> String {
        String::from_utf8(document(html.as_bytes(), "[S]")).unwrap()
    }

    #[test]
    fn the_script_comes_first() {
        for (html, expected) in [
            (
                "<!DOCTYPE html><html lang=\"a>b\"><head data-x='>'><script>1</script>",
                "<!DOCTYPE html><html lang=\"a>b\"><head data-x='>'>[S]<script>1</script>",
            ),
            (
                "<!doctype html>\n<!-- <head> --><HTML><body>x",
                "<!doctype html>\n<!-- <head> --><HTML>[S]<body>x",
            ),
            (
                "<!doctype html><title>x</title>",
                "<!doctype html>[S]<title>x</title>",
            ),
            ("<header>x</header>", "[S]<header>x</header>"),
            ("plain", "[S]plain"),
            ("<!-- open", "[S]<!-- open"),
            ("", "[S]"),
        ] {
            assert_eq!(inject(html), expected);
        }
    }

    #[test]
    fn policies_and_integrity_are_turned_off_in_tags_only() {
        let out = inject(
            "<html><head><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'\">\
<script integrity=\"sha256-x\" src=a.js></script><p>integrity= content-security-policy</p>",
        );
        assert!(out.contains("http-equiv=\"x-bgit-preview-policy\""));
        assert!(out.contains("<script data-integrity=\"sha256-x\""));
        assert!(out.contains("<p>integrity= content-security-policy</p>"));
    }

    #[test]
    fn documents_and_fragments() {
        for yes in ["<!DOCTYPE html>", " \n<html>", "\u{feff}<!doctype html>"] {
            assert!(is_document(yes.as_bytes()), "{yes}");
        }
        for no in ["<div>x</div>", "", "<", "{}"] {
            assert!(!is_document(no.as_bytes()), "{no}");
        }
    }

    #[test]
    fn cookies_stay_on_the_preview_host() {
        let set = |v: &str, sibling, cross| set_cookie(v, "__Host-own", sibling, cross);
        assert_eq!(
            set(
                "a=1; Domain=.shop.com; Path=/x; HttpOnly; SameSite=Lax",
                false,
                false
            )
            .unwrap(),
            "a=1; Path=/x; HttpOnly; SameSite=Lax; Secure"
        );
        assert_eq!(
            set("a=1; path=/api; SameSite=Strict; secure", true, true).unwrap(),
            "a=1; Secure; Path=/; SameSite=None"
        );
        assert!(set("__Host-own=x; Path=/", false, false).is_none());
        assert_eq!(
            cookies("a=1; __Host-own=secret; b=2", "__Host-own").as_deref(),
            Some("a=1; b=2")
        );
        assert!(cookies("__Host-own=secret", "__Host-own").is_none());
    }

    #[test]
    fn siblings_are_hosts_of_the_same_site() {
        assert!(is_sibling("api.shop.com", "www.shop.com"));
        assert!(is_sibling("shop.com", "www.shop.com"));
        assert!(is_sibling("api.shop.com", "shop.com"));
        assert!(is_sibling("api.shop.co.uk", "shop.co.uk"));
        for (host, site) in [
            ("www.shop.com", "www.shop.com"),
            ("evilshop.com", "www.shop.com"),
            ("other.co.uk", "shop.co.uk"),
            ("other.com", "shop.com"),
            ("127.0.0.2", "127.0.0.1"),
            ("api.localhost", "localhost"),
        ] {
            assert!(!is_sibling(host, site), "{host} {site}");
        }
    }
}
