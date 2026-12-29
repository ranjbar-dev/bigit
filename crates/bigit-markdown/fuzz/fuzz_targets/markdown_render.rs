//! The whole Markdown pipeline (comrak, reference linking, uploads, wiki links, suggestions,
//! task lists, sanitiser). Every rendered document must satisfy the allowlist invariant,
//! also when a resolver hands back hostile link targets and titles; task toggles may only
//! change the one checkbox character.
//!
//! Input: one flag byte, then `markdown \0 href \0 title` (lossy UTF-8).
#![no_main]

use bigit_markdown::{
    NoReferences, Reference, ReferenceResolver, RenderOptions, RepositoryLinks, ResolvedLink, WikiLinks, extract,
    parse_suggestions, render, render_markdown, toggle_task,
};
use bigit_markdown_fuzz::assert_safe;
use libfuzzer_sys::fuzz_target;

/// Resolves every reference to the fuzzer's link (the server normally builds these).
struct Everything {
    href: String,
    title: Option<String>,
}

impl ReferenceResolver for Everything {
    fn resolve(&self, _: &Reference) -> Option<ResolvedLink> {
        Some(ResolvedLink {
            href: self.href.clone(),
            title: self.title.clone(),
        })
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&flags, rest)) = data.split_first() else {
        return;
    };
    let text = String::from_utf8_lossy(rest);
    let mut parts = text.splitn(3, '\0');
    let markdown = parts.next().unwrap_or_default();
    let href = parts.next().unwrap_or("/g/p/-/issues/1").to_owned();
    let title = parts.next().map(str::to_owned);

    let options = RenderOptions {
        upload_base: (flags & 1 != 0).then_some("/g/p/-/uploads"),
        heading_anchors: flags & 2 != 0,
        wiki: (flags & 4 != 0).then_some(WikiLinks {
            pages: "/g/p/-/wikis",
            directory: if flags & 8 != 0 { "a/b" } else { "" },
        }),
        repository: (flags & 4 == 0 && flags & 8 != 0).then_some(RepositoryLinks {
            pages: "/g/p/-",
            files: "/api/v1/projects/7/repository/files",
            reference: "feat/x",
            directory: "docs",
            is_directory: &|path| path.len() % 2 == 0,
        }),
        image_proxy: (flags & 1 != 0).then_some("/api/v1/markdown/image?url="),
    };
    let resolver = Everything { href, title };
    let rendered = if flags & 16 != 0 {
        render_markdown(markdown, &options, &resolver)
    } else {
        render_markdown(markdown, &options, &NoReferences)
    };
    if let Ok(rendered) = &rendered {
        assert_safe(&rendered.html);
        assert!(rendered.tasks.completed <= rendered.tasks.total);
    }
    assert_safe(&render(markdown, &options));

    let _ = extract(markdown);
    let _ = parse_suggestions(markdown);

    let index = usize::from(flags >> 5);
    if let Ok(toggled) = toggle_task(markdown, index, flags & 1 != 0) {
        assert_eq!(toggled.len(), markdown.len(), "a toggle changed the length");
        let changed: Vec<(u8, u8)> = markdown
            .bytes()
            .zip(toggled.bytes())
            .filter(|(a, b)| a != b)
            .collect();
        assert!(changed.len() <= 1, "a toggle changed {changed:?}");
        for (a, b) in changed {
            assert!(
                matches!(a, b' ' | b'x' | b'X') && matches!(b, b' ' | b'x' | b'X'),
                "a toggle wrote {b:?} over {a:?}"
            );
        }
    }
});
