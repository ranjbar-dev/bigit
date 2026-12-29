//! End-to-end tests of the public API: XSS corpus, references, uploads, limits.

use std::collections::HashMap;

use bigit_markdown::{
    Extracted, MAX_FOOTNOTES, MAX_INPUT_BYTES, MAX_NESTING_DEPTH, MAX_REFERENCE_LINKS,
    MarkdownError, NoReferences, Reference, RenderOptions, RepositoryLinks, ResolvedLink,
    TaskSummary, extract, render_markdown, sanitize_html,
};

const UPLOAD: &str = "0123456789abcdef0123456789abcdef";

fn html(md: &str) -> String {
    render_markdown(md, &RenderOptions::default(), &NoReferences)
        .unwrap()
        .html
}

fn html_with(md: &str, resolver: &HashMap<Reference, ResolvedLink>) -> String {
    let options = RenderOptions {
        upload_base: Some("/g/p/-/uploads"),
        ..RenderOptions::default()
    };
    render_markdown(md, &options, resolver).unwrap().html
}

fn link(href: &str) -> ResolvedLink {
    ResolvedLink {
        href: href.into(),
        title: None,
    }
}

fn issue(project: Option<&str>, iid: i64) -> Reference {
    Reference::Issue {
        project: project.map(str::to_owned),
        iid,
    }
}

fn resolver() -> HashMap<Reference, ResolvedLink> {
    HashMap::from([
        (issue(None, 1), link("/g/p/-/issues/1")),
        (issue(Some("other/proj"), 2), link("/other/proj/-/issues/2")),
        (
            Reference::MergeRequest {
                project: None,
                iid: 3,
            },
            link("/g/p/-/merge_requests/3"),
        ),
        (
            Reference::Commit {
                project: None,
                sha: "deadbeef".into(),
            },
            link("/g/p/-/commit/deadbeef00000000000000000000000000000000"),
        ),
        (
            Reference::Mention {
                username: "alice".into(),
            },
            link("/alice"),
        ),
    ])
}

const ALLOWED_TAGS: &[&str] = &[
    "a",
    "abbr",
    "b",
    "blockquote",
    "br",
    "caption",
    "code",
    "dd",
    "del",
    "details",
    "div",
    "dl",
    "dt",
    "em",
    "figcaption",
    "figure",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "img",
    "input",
    "ins",
    "kbd",
    "li",
    "mark",
    "ol",
    "p",
    "pre",
    "q",
    "s",
    "samp",
    "section",
    "small",
    "span",
    "strong",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "u",
    "ul",
    "var",
];

/// Split the inside of a serialised tag (`a href="x" rel="y"`) into its name and
/// attributes. ammonia always double-quotes values and escapes `"` inside them.
fn parse_tag(tag: &str) -> (String, Vec<(String, String)>) {
    let tag = tag.trim_start_matches('/').trim_end_matches('/');
    let (name, mut rest) = tag.split_once(' ').unwrap_or((tag, ""));
    let mut attrs = Vec::new();
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let end = rest.find(['=', ' ']).unwrap_or(rest.len());
        let attr = rest[..end].to_ascii_lowercase();
        rest = &rest[end..];
        let mut value = String::new();
        if let Some(after) = rest.strip_prefix("=\"") {
            let close = after.find('"').expect("quoted attribute value");
            value = after[..close].to_owned();
            rest = &after[close + 1..];
        }
        attrs.push((attr, value));
    }
    (name.to_ascii_lowercase(), attrs)
}

/// Assert nothing in `out` can execute script or load third-party content. Text is
/// escaped, so every literal `<` in the output starts a real tag.
fn assert_inert(input: &str, out: &str) {
    for tag in out.split('<').skip(1) {
        let tag = tag.split('>').next().unwrap_or_default();
        let (name, attrs) = parse_tag(tag);
        assert!(
            ALLOWED_TAGS.contains(&name.as_str()),
            "tag {name:?} survived\ninput: {input}\noutput: {out}"
        );
        for (attr, value) in &attrs {
            assert!(
                !attr.starts_with("on")
                    && !matches!(
                        attr.as_str(),
                        "style" | "srcdoc" | "formaction" | "action" | "xlink:href"
                    ),
                "attribute {attr:?} survived\ninput: {input}\noutput: {out}"
            );
            if matches!(attr.as_str(), "href" | "src") {
                let lower = value.to_ascii_lowercase();
                if let Some(colon) = lower.find(':')
                    && lower[..colon].starts_with(|c: char| c.is_ascii_alphabetic())
                    && lower[..colon]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
                {
                    assert!(
                        matches!(&lower[..colon], "http" | "https" | "mailto"),
                        "scheme in {attr}={value:?}\ninput: {input}"
                    );
                }
            }
            if attr == "src" {
                assert!(
                    value.starts_with('/') && !value.starts_with("//"),
                    "image source {value:?}\ninput: {input}"
                );
            }
        }
        if name == "input" {
            assert!(
                attrs.contains(&("type".into(), "checkbox".into())),
                "<{tag}>"
            );
        }
    }
    assert_eq!(
        sanitize_html(out),
        out,
        "sanitising is not idempotent for {input:?}"
    );
}

#[test]
fn xss_corpus() {
    let corpus = [
        "<script>alert(1)</script>",
        "<SCRIPT SRC=//evil/x.js></SCRIPT>",
        "<img src=x onerror=alert(1)>",
        "<svg/onload=alert(1)>",
        "<svg><script>alert(1)</script></svg>",
        "<math><mi xlink:href=\"javascript:alert(1)\">x</mi></math>",
        "<style>body{display:none}</style>",
        "<p style=\"background:url(javascript:alert(1))\">x</p>",
        "<iframe src=\"https://evil\"></iframe>",
        "<form action=/x><input name=a><button formaction=javascript:alert(1)>",
        "<a href=\"javascript:alert(1)\">x</a>",
        "<details open ontoggle=alert(1)>",
        "<<script>script>alert(1)<</script>/script>",
        "<scr<script>ipt>alert(1)</script>",
        "<img src=\"x\" alt=\"\"\" onerror=\"alert(1)\">",
        "<!--<img src=x onerror=alert(1)>-->",
        "<base href=\"https://evil/\">",
        "<meta http-equiv=refresh content=\"0;url=https://evil\">",
        "[x](javascript:alert(1))",
        "[x](JaVaScRiPt:alert(1))",
        "[x](javascript&#58;alert(1))",
        "[x](&#106;avascript:alert(1))",
        "[x](java\tscript:alert(1))",
        "[x](  javascript:alert(1))",
        "[x](<javascript:alert(1)>)",
        "[x](vbscript:msgbox(1))",
        "[x](data:text/html;base64,PHNjcmlwdD5hbGVydCgxKTwvc2NyaXB0Pg==)",
        "![x](javascript:alert(1))",
        "![x](data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=)",
        "![x](//evil.org/track.png)",
        "![x](https://evil.org/track.png)",
        "![x](/\\evil.org/track.png)",
        "[x]: javascript:alert(1)\n\n[y][x]",
        "<javascript:alert(1)>",
        "[a](https://ok.org \"title\\\" onmouseover=\\\"alert(1)\")",
        "*<img src=x onerror=alert(1)>*",
        "> <script>alert(1)</script>",
        "- <svg onload=alert(1)>",
        "| a |\n|---|\n| <script>alert(1)</script> |",
        "```html\n<script>alert(1)</script>\n```",
        "```\" onmouseover=\"alert(1)\n```",
        "```suggestion:-0+0\n<script>alert(1)</script>\n```",
        "# <img src=x onerror=alert(1)>",
        "[^1]\n\n[^1]: <script>alert(1)</script>",
        "<a href=\"#\" id=\"__proto__\">x</a>",
        "<div class=\"md-suggestion\" style=\"x\" data-lines-above=\"1 onmouseover=x\">",
        "<input type=\"text\" autofocus onfocus=alert(1)>",
        "<a href=\"java&#115;cript:alert(1)\">x</a>",
        "<a href=\"javascript&colon;alert(1)\">x</a>",
        "<a href=\"//ok\" name=\"x\" onclick=alert(1)>x</a><img src=\"/\\evil/x\">",
        "<img src=\"/x\" width=\"1;color:red\" style=x srcset=\"//evil/x\">",
        "<svg>\n<title><a href=\"javascript:alert(1)\"></title>\n</svg>",
        "<div title='\"><script>alert(1)</script>'>x</div>",
        "<p align=\"center\" onclick=\"x\"><b/onmouseover=alert(1)>x",
        "\u{0}<script>\u{0}alert(1)</script>",
        "<a href=\"https://ok\" target=\"_blank\" rel=\"opener\">x</a>",
        "@alice<script>alert(1)</script> #1\"><script>",
    ];
    for input in corpus {
        let out = html_with(input, &resolver());
        assert_inert(input, &out);
        let plain = html(input);
        assert_inert(input, &plain);
    }
}

/// The README of every new Laravel project: a centred logo and badges as raw HTML.
#[test]
fn raw_html_renders_with_proxied_images() {
    let md = "<p align=\"center\"><a href=\"https://laravel.com\" target=\"_blank\"><img src=\"https://x.test/a%20b.svg?c=1&amp;d=2\" width=\"400\" alt=\"Laravel Logo\"></a></p>\n\n## About";
    let options = RenderOptions {
        image_proxy: Some("/api/v1/markdown/image?url="),
        ..RenderOptions::default()
    };
    let out = render_markdown(md, &options, &NoReferences).unwrap().html;
    assert!(
        out.starts_with(concat!(
            r#"<p align="center"><a href="https://laravel.com" rel="nofollow noopener noreferrer">"#,
            r#"<img src="/api/v1/markdown/image?url=https%3A%2F%2Fx.test%2Fa%2520b.svg%3Fc%3D1%26d%3D2" "#,
            r#"alt="Laravel Logo" width="400"></a></p>"#
        )),
        "{out}"
    );
    assert!(out.contains("About</h2>"), "{out}");
    // Markdown images go the same way.
    let out = render_markdown("![b](http://x.test/b.png)", &options, &NoReferences)
        .unwrap()
        .html;
    assert!(
        out.contains(
            r#"<img src="/api/v1/markdown/image?url=http%3A%2F%2Fx.test%2Fb.png" alt="b">"#
        ),
        "{out}"
    );
    // Without a proxy nothing remote loads: the alt text stays, inside the link.
    let out = html(md);
    assert!(!out.contains("<img"), "{out}");
    assert!(out.contains(">Laravel Logo</a>"), "{out}");
}

#[test]
fn raw_html_keeps_known_elements_only() {
    assert_eq!(html("<b>bold</b> a<br>b"), "<p><b>bold</b> a<br>b</p>\n");
    assert_eq!(html("<div>\nx &copy;\n</div>"), "<div>\nx ©\n</div>");
    // Markdown between raw tags is still Markdown.
    let out = html("<details><summary>More</summary>\n\n- **x**\n\n</details>\n\nafter");
    assert!(
        out.contains("<details><summary>More</summary>\n<ul>\n<li><strong>x</strong></li>"),
        "{out}"
    );
    assert!(out.ends_with("</details>\n<p>after</p>\n"), "{out}");
    // Other HTML disappears, comments and scripts with their content.
    assert_eq!(
        html("a <font color=red>b</font> <!-- c -->"),
        "<p>a b </p>\n"
    );
    assert_eq!(html("<script>\nalert(1)\n</script>").trim(), "");
    // What is no HTML at all is shown as typed.
    assert_eq!(
        html("Vec<String> and <remote>"),
        "<p>Vec&lt;String&gt; and &lt;remote&gt;</p>\n"
    );
}

/// Markup that BGit gives a meaning cannot be written by hand.
#[test]
fn raw_html_cannot_imitate_own_markup() {
    let out = html(
        "<div class=\"md-suggestion\" data-lines-above=\"1\">x</div>\n\n<input type=checkbox class=\"task-list-item-checkbox\" data-task-index=\"0\"> <a class=\"gfm\" data-reference-type=\"user\" href=\"/x\">y</a>",
    );
    for mark in ["class", "data-", "<input"] {
        assert!(!out.contains(mark), "{out}");
    }
}

#[test]
fn raw_html_is_balanced_per_block() {
    // An open tag ends with its block or container, a stray closing tag does nothing.
    assert_eq!(html("a <b>b\n\nc</b>"), "<p>a <b>b</b></p>\n<p>c</p>\n");
    assert!(html("> <div>x\n\nafter</div>").contains("</blockquote>"));
    // Formatting is not repeated into following blocks: the output stays linear.
    let mut md = "<b x=1><i x=2><s x=3>".repeat(20_000);
    md.push_str("\n\n");
    md.push_str(&"<p>x\n\n".repeat(20_000));
    let started = std::time::Instant::now();
    let out = html(&md);
    assert!(out.len() < 4 * md.len(), "{}", out.len());
    assert!(started.elapsed().as_secs() < 30);
}

#[test]
fn repository_files_link_to_each_other() {
    let is_directory = |path: &str| path == "docs/guides";
    let options = RenderOptions {
        repository: Some(RepositoryLinks {
            pages: "/g/p/-",
            files: "/api/v1/projects/7/repository/files",
            reference: "feat/x",
            directory: "docs",
            is_directory: &is_directory,
        }),
        ..RenderOptions::default()
    };
    let page = |md: &str| render_markdown(md, &options, &NoReferences).unwrap().html;
    for (target, href) in [
        (
            "setup.md#install",
            "/g/p/-/blob/feat%2Fx/docs/setup.md#install",
        ),
        ("../LICENSE", "/g/p/-/blob/feat%2Fx/LICENSE"),
        ("/src/a%20b.rs", "/g/p/-/blob/feat%2Fx/src/a%20b.rs"),
        ("guides", "/g/p/-/tree/feat%2Fx/docs/guides"),
        ("../src/", "/g/p/-/tree/feat%2Fx/src"),
        ("..", "/g/p/-/tree/feat%2Fx"),
        ("#here", "#user-content-here"),
        ("https://x.test/y", "https://x.test/y"),
        ("/g/p/-/issues/1", "/g/p/-/issues/1"),
        ("//x.test/y", "//x.test/y"),
    ] {
        for md in [
            format!("[a]({target})"),
            format!("<a href=\"{target}\">a</a>"),
        ] {
            let out = page(&md);
            assert!(out.contains(&format!("href=\"{href}\"")), "{md}: {out}");
        }
    }
    let src = r#"src="/api/v1/projects/7/repository/files/docs%2Fimg%2Flogo.png/raw?ref=feat%2Fx""#;
    for md in ["![l](img/logo.png)", "<img src='./img/logo.png' alt=l>"] {
        let out = page(md);
        assert!(out.contains(src), "{md}: {out}");
    }
    for md in ["![l](data:image/png;base64,x)", "<img src=//evil/x alt=l>"] {
        assert!(!page(md).contains("<img"), "{md}");
    }
}

#[test]
fn links_get_rel_and_safe_schemes() {
    let out = html("[a](https://example.org) [b](mailto:x@example.org) [c](ftp://x) [d](/rel)");
    assert!(
        out.contains(r#"<a href="https://example.org" rel="nofollow noopener noreferrer">a</a>"#),
        "{out}"
    );
    assert!(out.contains(r#"href="mailto:x@example.org""#), "{out}");
    assert!(!out.contains("ftp:"), "{out}");
    assert!(out.contains(r#"href="/rel""#), "{out}");
}

#[test]
fn gfm_features() {
    let out = html(
        "# Title\n\n~~gone~~ https://example.org\n\n| a |\n|:-:|\n| b |\n\n```rust\nfn main() {}\n```\n\n- [x] done\n- [ ] todo\n\nnote[^n]\n\n[^n]: text",
    );
    for expected in [
        r##"<h1><a href="#user-content-title" aria-hidden="true" class="anchor" id="user-content-title""##,
        "<del>gone</del>",
        r#"<a href="https://example.org" rel="nofollow noopener noreferrer">https://example.org</a>"#,
        r#"<th align="center">a</th>"#,
        r#"<pre><code class="language-rust">fn main() {}"#,
        r#"<ul class="contains-task-list">"#,
        r#"<input class="task-list-item-checkbox" data-task-index="0" checked="" disabled="" type="checkbox">"#,
        r#"<input class="task-list-item-checkbox" data-task-index="1" disabled="" type="checkbox">"#,
        r##"<a href="#user-content-fn-n" id="user-content-fnref-n" data-footnote-ref="""##,
        r#"<section class="footnotes" data-footnotes="">"#,
    ] {
        assert!(out.contains(expected), "missing {expected}\n{out}");
    }
}

#[test]
fn weird_language_classes_are_dropped() {
    let out = html("```foo\"bar\nx\n```\n\n```c++\ny\n```");
    assert!(out.contains("<pre><code>x"), "{out}");
    assert!(out.contains(r#"<code class="language-c++">y"#), "{out}");
}

#[test]
fn resolved_references_become_links() {
    let out = html_with(
        "#1 other/proj#2 !3 deadbeef @alice and #4 @bob nope/proj#2",
        &resolver(),
    );
    assert!(out.contains(r##"<a href="/g/p/-/issues/1" class="gfm gfm-issue" data-reference-type="issue" data-original="#1" rel="nofollow noopener noreferrer">#1</a>"##), "{out}");
    assert!(out.contains(r##"href="/other/proj/-/issues/2" class="gfm gfm-issue" data-reference-type="issue" data-original="other/proj#2""##), "{out}");
    assert!(out.contains(r##"class="gfm gfm-merge_request" data-reference-type="merge_request" data-original="!3""##), "{out}");
    assert!(
        out.contains(
            r#"class="gfm gfm-commit" data-reference-type="commit" data-original="deadbeef""#
        ),
        "{out}"
    );
    assert!(
        out.contains(
            r#"class="gfm gfm-project_member" data-reference-type="user" data-original="@alice""#
        ),
        "{out}"
    );
    // Unresolved (missing or hidden) references stay text.
    assert!(out.contains(" and #4 @bob nope/proj#2</p>"), "{out}");
    assert_eq!(out.matches("<a ").count(), 5, "{out}");
}

#[test]
fn linked_occurrences_are_capped() {
    let md = "#1 ".repeat(MAX_REFERENCE_LINKS + 10);
    let out = html_with(&md, &resolver());
    assert_eq!(out.matches("<a ").count(), MAX_REFERENCE_LINKS);
}

#[test]
fn reference_titles_are_escaped() {
    let mut map = resolver();
    map.insert(
        issue(None, 1),
        ResolvedLink {
            href: "javascript:alert(1)".into(),
            title: Some("\"><script>alert(1)</script>".into()),
        },
    );
    let out = html_with("#1", &map);
    assert_inert("#1", &out);
    assert!(
        out.contains("title=\"&quot;&gt;&lt;script&gt;alert(1)&lt;/script&gt;\""),
        "{out}"
    );
}

#[test]
fn references_in_code_and_links_are_not_linked() {
    let md = "`#1` [see #1](https://x.org) <https://x.org/#1>\n\n```\n#1 @alice\n```\n\n    #1 indented\n\n[#1][r]\n\n[r]: https://y.org";
    let out = html_with(md, &resolver());
    assert!(!out.contains("gfm"), "{out}");
    assert_eq!(extract(md).unwrap().references, Vec::<Reference>::new());
}

#[test]
fn references_with_punctuation_and_case() {
    let out = html_with(
        "(#1), #1. #1: \"#1\" **#1** Other/Proj#2 @Alice!",
        &resolver(),
    );
    assert_eq!(out.matches("gfm-issue").count(), 6, "{out}");
    assert!(out.contains(">Other/Proj#2</a>"), "{out}");
    assert!(out.contains(">@Alice</a>!"), "{out}");
}

#[test]
fn emails_are_not_mentions() {
    let extracted = extract("mail alice@example.org or x@alice, @alice.example.org, @bob").unwrap();
    assert_eq!(extracted.mentions, ["bob"]);
}

#[test]
fn extraction_is_deduplicated_and_ordered() {
    let extracted = extract(
        "@Bob @alice @bob #2 #1 #2 g/p!7 0123abc\n\nFixes #2 and g/p#9, closes #2. Implements !7",
    )
    .unwrap();
    assert_eq!(
        extracted,
        Extracted {
            references: vec![
                Reference::Mention {
                    username: "bob".into()
                },
                Reference::Mention {
                    username: "alice".into()
                },
                issue(None, 2),
                issue(None, 1),
                Reference::MergeRequest {
                    project: Some("g/p".into()),
                    iid: 7
                },
                Reference::Commit {
                    project: None,
                    sha: "0123abc".into()
                },
                issue(Some("g/p"), 9),
                Reference::MergeRequest {
                    project: None,
                    iid: 7
                },
            ],
            mentions: vec!["bob".into(), "alice".into()],
            closes: vec![issue(None, 2), issue(Some("g/p"), 9)],
            tasks: TaskSummary::default(),
        }
    );
}

#[test]
fn closing_patterns_skip_code_and_links() {
    let extracted =
        extract("`Closes #1`\n\n```\nFixes #2\n```\n\nCloses [#3](https://x.org)\n\n**Resolves** #4\nfixes\n#5").unwrap();
    assert_eq!(extracted.closes, [issue(None, 4), issue(None, 5)]);
}

#[test]
fn upload_links_and_images() {
    let md = format!(
        "![shot](/uploads/{UPLOAD}/shot.PNG) ![vector](/uploads/{UPLOAD}/x.svg) [doc](/uploads/{UPLOAD}/a.pdf) ![bad](/uploads/abc/x.png)"
    );
    let out = html_with(&md, &HashMap::new());
    assert!(
        out.contains(&format!(
            r#"<img src="/g/p/-/uploads/{UPLOAD}/shot.PNG" alt="shot">"#
        )),
        "{out}"
    );
    assert!(out.contains(&format!(r#"<a href="/g/p/-/uploads/{UPLOAD}/x.svg" rel="nofollow noopener noreferrer">vector</a>"#)), "{out}");
    assert!(
        out.contains(&format!(r#"<a href="/g/p/-/uploads/{UPLOAD}/a.pdf""#)),
        "{out}"
    );
    assert!(
        out.contains(r#"<a href="/uploads/abc/x.png" rel="nofollow noopener noreferrer">bad</a>"#),
        "{out}"
    );
    assert_eq!(out.matches("<img").count(), 1);

    // Without an upload base nothing loads inline.
    let out = html(&md);
    assert!(!out.contains("<img"), "{out}");
}

#[test]
fn remote_images_become_links() {
    let out = html("![tracker](https://evil.org/pixel.gif \"t\") ![](https://evil.org/empty.png)");
    assert!(out.contains(r#"<a href="https://evil.org/pixel.gif" title="t" rel="nofollow noopener noreferrer">tracker</a>"#), "{out}");
    assert!(out.contains(r#"<a href="https://evil.org/empty.png" rel="nofollow noopener noreferrer">https://evil.org/empty.png</a>"#), "{out}");
    assert!(!out.contains("<img"));
}

#[test]
fn invalid_upload_base_is_rejected() {
    for base in ["//evil", "https://evil", "/a/../b", "/a b", "relative"] {
        let options = RenderOptions {
            upload_base: Some(base),
            ..RenderOptions::default()
        };
        assert_eq!(
            render_markdown("x", &options, &NoReferences),
            Err(MarkdownError::InvalidUploadBase),
            "{base}"
        );
    }
}

#[test]
fn limits_are_enforced() {
    let big = "a".repeat(MAX_INPUT_BYTES + 1);
    assert!(matches!(extract(&big), Err(MarkdownError::TooLarge { .. })));
    let deep = ">".repeat(MAX_NESTING_DEPTH + 5);
    assert_eq!(
        render_markdown(&deep, &RenderOptions::default(), &NoReferences),
        Err(MarkdownError::TooDeep {
            limit: MAX_NESTING_DEPTH
        })
    );
    let mut notes = String::new();
    for i in 0..=MAX_FOOTNOTES {
        notes.push_str(&format!("[^{i}]\n\n[^{i}]: n\n\n"));
    }
    assert_eq!(
        extract(&notes),
        Err(MarkdownError::TooManyFootnotes {
            limit: MAX_FOOTNOTES
        })
    );
}

#[test]
fn pathological_inputs_finish_quickly() {
    let started = std::time::Instant::now();
    let inputs = [
        "[".repeat(200_000),
        "*a ".repeat(100_000),
        "> ".repeat(200_000),
        "- ".repeat(100_000),
        format!("{}#1", "a/".repeat(200_000)),
        "@".repeat(500_000),
        "#1 ".repeat(300_000),
        "deadbeef ".repeat(100_000),
        "[a]: /x\n".repeat(50_000) + &"[a]".repeat(100_000),
    ];
    for input in &inputs {
        let input = &input[..input.len().min(MAX_INPUT_BYTES)];
        let _ = extract(input);
        let _ = render_markdown(input, &RenderOptions::default(), &resolver());
    }
    assert!(
        started.elapsed().as_secs() < 60,
        "took {:?}",
        started.elapsed()
    );
}

/// Deterministic fuzz: random mixtures of Markdown and HTML fragments must render to inert
/// HTML that the sanitiser leaves unchanged.
#[test]
fn fuzz_rendered_output_is_inert_and_stable() {
    const PIECES: &[&str] = &[
        "<",
        ">",
        "\"",
        "'",
        "`",
        "```",
        "\n",
        "\n\n",
        " ",
        "[",
        "]",
        "(",
        ")",
        "!",
        "#1",
        "@alice",
        "javascript:",
        "data:",
        "onerror=",
        "<script>",
        "</script>",
        "<svg",
        "<img src=x",
        "*",
        "_",
        "~~",
        "|",
        "- [ ] ",
        "> ",
        "[^1]",
        "[^1]: ",
        "&#106;",
        "&lt;",
        "\\",
        "https://x.org",
        "/uploads/0123456789abcdef0123456789abcdef/a.png",
        "suggestion:-1+1",
        "<b>",
        "</b>",
        "<div align=center>",
        "</div>",
        "<table><tr><td>",
        "</p>",
        "<details open>",
        "<summary>",
        "<!--",
        "-->",
        "<a href=",
        "style=",
        "\u{0}",
        "é",
        "    ",
        "\t",
        "-",
        "1.",
        "deadbeef",
        "other/proj#2",
        "Closes ",
    ];
    let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let map = resolver();
    for _ in 0..3000 {
        let len = (next() % 40) as usize;
        let input: String = (0..len)
            .map(|_| PIECES[(next() % PIECES.len() as u64) as usize])
            .collect();
        let out = html_with(&input, &map);
        assert_inert(&input, &out);
        let _ = extract(&input).unwrap();
    }
}

mod wiki {
    use super::*;
    use bigit_markdown::WikiLinks;

    fn page(md: &str, directory: &str) -> String {
        let options = RenderOptions {
            upload_base: Some("/api/v1/projects/7/wikis/uploads"),
            wiki: Some(WikiLinks {
                pages: "/g/p/-/wikis",
                directory,
            }),
            ..RenderOptions::default()
        };
        render_markdown(md, &options, &NoReferences).unwrap().html
    }

    #[test]
    fn wiki_links_resolve_to_pages() {
        let html = page("[[Getting Started]] and [[Read me|docs/How To]]", "");
        assert!(
            html.contains(r#"href="/g/p/-/wikis/Getting-Started""#),
            "{html}"
        );
        assert!(
            html.contains(r#"href="/g/p/-/wikis/docs/How-To""#),
            "{html}"
        );
        assert!(html.contains(">Read me</a>"), "{html}");
        // Relative to the page's directory; `/` is the wiki root; `..` stops at the root.
        let html = page(
            "[a](sibling.md) [b](../../../up) [c](/root#Part-2) [d](sub/x#top)",
            "dir",
        );
        assert!(
            html.contains(r#"href="/g/p/-/wikis/dir/sibling""#),
            "{html}"
        );
        assert!(html.contains(r#"href="/g/p/-/wikis/up""#), "{html}");
        assert!(
            html.contains(r#"href="/g/p/-/wikis/root#Part-2""#),
            "{html}"
        );
        assert!(
            html.contains(r#"href="/g/p/-/wikis/dir/sub/x#top""#),
            "{html}"
        );
        // External and fragment links stay as written.
        let html = page(
            "[e](https://example.test/x) [f](#here) [g](mailto:a@b.c)",
            "dir",
        );
        assert!(html.contains(r#"href="https://example.test/x""#), "{html}");
        assert!(html.contains(r##"href="#user-content-here""##), "{html}");
        assert!(html.contains(r#"href="mailto:a@b.c""#), "{html}");
    }

    #[test]
    fn wiki_links_stay_inert() {
        for md in [
            "[[javascript:alert(1)]]",
            "[[x|javascript:alert(1)]]",
            "[x](javascript:alert(1))",
            "[[<script>alert(1)</script>]]",
            "[[\"onmouseover=alert(1) x]]",
        ] {
            let html = page(md, "");
            assert!(!html.contains("href=\"javascript"), "{md}: {html}");
            assert!(!html.contains("<script"), "{md}: {html}");
            assert!(!html.contains("onmouseover=\""), "{md}: {html}");
        }
    }

    #[test]
    fn attachments_load_from_the_wiki() {
        let secret = "0123456789abcdef0123456789abcdef";
        let html = page(
            &format!("![shot](../uploads/{secret}/shot.png) [doc](../uploads/{secret}/a.pdf)"),
            "dir",
        );
        assert!(
            html.contains(&format!(
                r#"src="/api/v1/projects/7/wikis/uploads/{secret}/shot.png""#
            )),
            "{html}"
        );
        assert!(
            html.contains(&format!(
                r#"href="/api/v1/projects/7/wikis/uploads/{secret}/a.pdf""#
            )),
            "{html}"
        );
        // Other relative images do not load inline.
        let html = page("![x](pictures/cat.png)", "");
        assert!(!html.contains("<img"), "{html}");
    }
}
