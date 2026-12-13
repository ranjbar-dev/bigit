#![forbid(unsafe_code)]

/// Render only passive, sanitized markup. External images are not allowed to
/// initiate requests from a repository viewer.
pub fn render(markdown: &str) -> String {
    let mut options = comrak::Options::default();
    options.extension.table = true;
    options.extension.strikethrough = true;
    options.extension.autolink = true;
    options.render.r#unsafe = false;
    options.render.escape = true;
    let html = comrak::markdown_to_html(markdown, &options);
    ammonia::Builder::default()
        .rm_tags(&[
            "img", "iframe", "video", "audio", "source", "object", "embed", "form", "input", "svg",
        ])
        .url_schemes(["https", "http", "mailto"].into_iter().collect())
        .link_rel(Some("nofollow noopener noreferrer"))
        .clean(&html)
        .to_string()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repository_content_cannot_execute_or_track() {
        let html = render(
            "# Readme\n\n[link](https://example.org)\n\n![image](https://example.org/track)\n\n<script>alert(1)</script>\n\n[unsafe](javascript:alert(1))",
        );
        assert!(html.contains("<h1>Readme</h1>"));
        assert!(html.contains("nofollow noopener noreferrer"));
        for tag in ["<script", "<img", "href=\"javascript:"] {
            assert!(!html.contains(tag));
        }
    }
}
