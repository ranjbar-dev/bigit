//! The single place where stored Markdown becomes HTML for API responses (`*_html`).
//! It delegates to `bigit_markdown::render` (comrak with raw HTML disabled, then ammonia),
//! off the async runtime. Swap the renderer here when reference linking lands.

/// Render a batch of Markdown documents to sanitized HTML, in order.
pub(crate) async fn render(documents: Vec<String>) -> Result<Vec<String>, axum::http::StatusCode> {
    if documents.iter().all(String::is_empty) {
        return Ok(vec![String::new(); documents.len()]);
    }
    tokio::task::spawn_blocking(move || {
        documents
            .iter()
            .map(|d| {
                if d.is_empty() {
                    String::new()
                } else {
                    bigit_markdown::render(d)
                }
            })
            .collect()
    })
    .await
    .map_err(|_| axum::http::StatusCode::INTERNAL_SERVER_ERROR)
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn renders_sanitized_html_in_order() {
        let html = super::render(vec![
            "**bold**".into(),
            String::new(),
            "<script>alert(1)</script>".into(),
            "[x](javascript:alert(1))".into(),
        ])
        .await
        .unwrap();
        assert!(html[0].contains("<strong>bold</strong>"));
        assert!(html[1].is_empty());
        assert!(!html[2].contains("<script"), "{}", html[2]);
        assert!(!html[3].contains("href=\"javascript:"), "{}", html[3]);
    }
}
