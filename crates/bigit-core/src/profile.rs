//! Pure validation for personal profile preferences.

/// Longest accepted locale tag. Covers language, script, region, variants and
/// a short Unicode extension such as `en-GB-u-hc-h23`.
pub const MAX_LOCALE: usize = 64;

pub const THEMES: [&str; 3] = ["system", "light", "dark"];

pub fn valid_theme(theme: &str) -> bool {
    THEMES.contains(&theme)
}

/// Validate a BCP 47 language tag (RFC 5646 `langtag` production, without
/// extlang or grandfathered tags) and return it in canonical case.
pub fn locale(tag: &str) -> Option<String> {
    if tag.is_empty() || tag.len() > MAX_LOCALE || !tag.is_ascii() {
        return None;
    }
    let alpha = |s: &str, n: std::ops::RangeInclusive<usize>| {
        n.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphabetic())
    };
    let alnum = |s: &str, n: std::ops::RangeInclusive<usize>| {
        n.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric())
    };
    let mut parts = tag.split('-').peekable();
    let language = parts.next()?;
    if !(alpha(language, 2..=3) || alpha(language, 5..=8)) {
        return None;
    }
    let mut out = vec![language.to_ascii_lowercase()];
    if let Some(script) = parts.next_if(|s| alpha(s, 4..=4)) {
        let mut s = script.to_ascii_lowercase();
        s[..1].make_ascii_uppercase();
        out.push(s);
    }
    if let Some(region) = parts
        .next_if(|s| alpha(s, 2..=2) || (s.len() == 3 && s.bytes().all(|b| b.is_ascii_digit())))
    {
        out.push(region.to_ascii_uppercase());
    }
    let mut variants = Vec::new();
    while let Some(variant) = parts.next_if(|s| {
        alnum(s, 5..=8) || (s.len() == 4 && s.as_bytes()[0].is_ascii_digit() && alnum(s, 4..=4))
    }) {
        let variant = variant.to_ascii_lowercase();
        if variants.contains(&variant) {
            return None;
        }
        variants.push(variant.clone());
        out.push(variant);
    }
    let mut singletons = Vec::new();
    while let Some(singleton) = parts.next() {
        let singleton = singleton.to_ascii_lowercase();
        if !alnum(&singleton, 1..=1) || singletons.contains(&singleton) {
            return None;
        }
        let private = singleton == "x";
        let range = if private { 1..=8 } else { 2..=8 };
        singletons.push(singleton.clone());
        out.push(singleton);
        let mut count = 0;
        while let Some(sub) = parts.next_if(|s| alnum(s, range.clone()) && (private || s.len() > 1))
        {
            out.push(sub.to_ascii_lowercase());
            count += 1;
        }
        if count == 0 {
            return None;
        }
        if private {
            break;
        }
    }
    if parts.next().is_some() {
        return None;
    }
    Some(out.join("-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_are_validated_and_canonicalized() {
        for (input, expected) in [
            ("en", "en"),
            ("EN-us", "en-US"),
            ("zh-hant-TW", "zh-Hant-TW"),
            ("es-419", "es-419"),
            ("sl-rozaj-biske", "sl-rozaj-biske"),
            ("de-CH-1996", "de-CH-1996"),
            ("en-GB-u-hc-h23", "en-GB-u-hc-h23"),
            ("fa-IR-x-private", "fa-IR-x-private"),
        ] {
            assert_eq!(locale(input).as_deref(), Some(expected), "{input}");
        }
        for input in [
            "",
            "e",
            "englishlanguage",
            "en_US",
            "en--US",
            "en-",
            "en-US-u",
            "en-u-hc-u-ca",
            "sl-rozaj-rozaj",
            "en-US-<script>",
            "ﬀ",
            "en-US\n",
            &format!("en-{}", "x".repeat(70)),
        ] {
            assert_eq!(locale(input), None, "{input:?}");
        }
    }

    #[test]
    fn themes() {
        assert!(valid_theme("dark") && valid_theme("system") && valid_theme("light"));
        assert!(!valid_theme("Dark") && !valid_theme(""));
    }
}
