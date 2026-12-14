import { readdirSync, readFileSync } from "node:fs";
import { resolve } from "node:path";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ADMIN_GUIDE, USER_DOCS } from "./content.generated";
import { helpPages, loadHelpPage, resolveLink } from "./loader";
import {
  parseInline,
  parseMarkdown,
  slugify,
  splitRow,
  type Block,
  type Inline,
} from "./markdown";
import { HelpContent } from "./render";

// Tests run from web/ (vitest's root).
const DOCS = resolve(process.cwd(), "../docs/user") + "/";
const ADMIN = resolve(process.cwd(), "../docs/admin") + "/";

describe("loader", () => {
  it("only serves compiled pages, whatever the name", () => {
    expect(loadHelpPage("ci-cd")?.title).toBe("CI/CD");
    for (const slug of [
      "../admin/BACKUP",
      "..",
      "ci-cd.md",
      "CI-CD",
      "ci-cd/",
      "/etc/passwd",
      "..%2Fadmin",
      "constructor",
      "__proto__",
      "toString",
      "hasOwnProperty",
      "",
      "a b",
    ])
      expect(loadHelpPage(slug)).toBeUndefined();
  });

  it("rewrites guide links and keeps unsafe ones as text", () => {
    expect(resolveLink("ci-cd.md")).toEqual({
      kind: "page",
      href: "/-/help/ci-cd",
    });
    expect(resolveLink("./issues.md#find-issues")).toEqual({
      kind: "page",
      href: "/-/help/issues#find-issues",
    });
    expect(resolveLink("index.md")).toEqual({ kind: "page", href: "/-/help" });
    expect(resolveLink("#variables")).toEqual({
      kind: "anchor",
      href: "#variables",
    });
    expect(resolveLink("../admin/RUNNER.md#1-user")).toEqual({
      kind: "external",
      href: "https://github.com/ranjbar-dev/bigit/blob/master/docs/admin/RUNNER.md#1-user",
    });
    expect(resolveLink("https://docs.example.org/x")).toEqual({
      kind: "external",
      href: "https://docs.example.org/x",
    });
    for (const href of [
      "javascript:alert(1)",
      "JAVASCRIPT:alert(1)",
      "data:text/html,<script>",
      "missing-page.md",
      "../../../etc/passwd.md",
      "guide/setup",
      "//evil.example.org/x.md",
      "vbscript:x",
    ])
      expect(resolveLink(href)).toBeUndefined();
  });
});

describe("markdown", () => {
  it("parses inline code, emphasis, links and escapes", () => {
    expect(parseInline("a **b** *c* _d_ `e*f` [g](h.md) \\*i")).toEqual([
      { t: "text", v: "a " },
      { t: "strong", c: [{ t: "text", v: "b" }] },
      { t: "text", v: " " },
      { t: "em", c: [{ t: "text", v: "c" }] },
      { t: "text", v: " " },
      { t: "em", c: [{ t: "text", v: "d" }] },
      { t: "text", v: " " },
      { t: "code", v: "e*f" },
      { t: "text", v: " " },
      { t: "link", href: "h.md", c: [{ t: "text", v: "g" }] },
      { t: "text", v: " *i" },
    ]);
    expect(parseInline("snake_case_name")).toEqual([
      { t: "text", v: "snake_case_name" },
    ]);
  });

  it("parses nested lists, tables with escaped pipes, quotes and code", () => {
    const blocks = parseMarkdown(
      [
        "## Steps",
        "",
        "1. Open the page:",
        "   - Project",
        "   - Group",
        "2. Save.",
        "",
        "| Key | Example |",
        "|---|:---:|",
        "| `a\\|b` | `x|y` |",
        "",
        "> Note **this**.",
        "",
        "```bash",
        "echo <script>",
        "```",
      ].join("\n"),
    );
    expect(blocks.map((b) => b.t)).toEqual([
      "heading",
      "list",
      "table",
      "quote",
      "code",
    ]);
    const list = blocks[1] as Extract<Block, { t: "list" }>;
    expect(list.ordered).toBe(true);
    expect(list.items).toHaveLength(2);
    expect(list.items[0].map((b) => b.t)).toEqual(["paragraph", "list"]);
    const table = blocks[2] as Extract<Block, { t: "table" }>;
    expect(table.align).toEqual([null, "center"]);
    expect(table.rows[0][0]).toEqual([{ t: "code", v: "a|b" }]);
    expect(table.rows[0][1]).toEqual([{ t: "code", v: "x|y" }]);
    expect(splitRow("| a | b |")).toEqual(["a", "b"]);
  });

  it("makes GitHub-style heading anchors", () => {
    expect(slugify("Use the registry in CI/CD")).toBe(
      "use-the-registry-in-cicd",
    );
    expect(slugify("What’s different")).toBe("whats-different");
    const ids = parseMarkdown("## A\n\n## A").map((b) =>
      b.t === "heading" ? b.id : "",
    );
    expect(ids).toEqual(["a", "a-1"]);
  });

  it("renders HTML in a page as text, never as markup", () => {
    const html = renderToStaticMarkup(
      <HelpContent
        blocks={parseMarkdown(
          '<script>alert(1)</script>\n\n[x](javascript:alert) <img src=x onerror="y">',
        )}
      />,
    );
    expect(html).not.toContain("<script");
    expect(html).not.toContain("<img");
    expect(html).not.toContain('href="javascript');
    expect(html).not.toMatch(/<a /);
    expect(html).toContain("&lt;script&gt;");
  });
});

function links(blocks: Block[]): string[] {
  const fromInline = (nodes: Inline[]): string[] =>
    nodes.flatMap((node) =>
      node.t === "link"
        ? [node.href, ...fromInline(node.c)]
        : node.t === "strong" || node.t === "em"
          ? fromInline(node.c)
          : [],
    );
  return blocks.flatMap((block) => {
    switch (block.t) {
      case "heading":
      case "paragraph":
        return fromInline(block.c);
      case "list":
        return block.items.flatMap(links);
      case "quote":
        return links(block.c);
      case "table":
        return [...block.head, ...block.rows.flat()].flatMap(fromInline);
      default:
        return [];
    }
  });
}

describe("the user guide", () => {
  it("is compiled from docs/user (run `pnpm gen:help` after editing)", () => {
    const files = readdirSync(DOCS)
      .filter((file) => file.endsWith(".md"))
      .sort();
    expect(Object.keys(USER_DOCS).sort()).toEqual(
      files.map((file) => file.slice(0, -3)),
    );
    for (const file of files)
      expect(USER_DOCS[file.slice(0, -3)], file).toBe(
        readFileSync(DOCS + file, "utf8").replace(/\r\n?/g, "\n"),
      );
    expect(ADMIN_GUIDE.map((page) => page.file)).toEqual(
      readdirSync(ADMIN)
        .filter((file) => file.endsWith(".md"))
        .sort(),
    );
  });

  const slugs = Object.keys(USER_DOCS);

  it.each(slugs)("%s renders with one title and working links", (slug) => {
    const page = loadHelpPage(slug);
    expect(page).toBeDefined();
    if (!page) return;
    expect(
      page.blocks.filter((b) => b.t === "heading" && b.level === 1),
    ).toHaveLength(1);
    const html = renderToStaticMarkup(<HelpContent blocks={page.blocks} />);
    expect(html.length).toBeGreaterThan(200);
    for (const href of links(page.blocks)) {
      const link = resolveLink(href);
      expect(link, slug + ": " + href).toBeDefined();
      if (!link || link.kind === "external") continue;
      const [path, hash] = link.href.split("#");
      const target =
        link.kind === "anchor"
          ? page
          : loadHelpPage(
              path === "/-/help" ? "index" : path.replace("/-/help/", ""),
            );
      expect(target, slug + ": " + href).toBeDefined();
      if (hash)
        expect(
          target?.blocks.some((b) => b.t === "heading" && b.id === hash),
          slug + ": missing anchor " + href,
        ).toBe(true);
    }
  });

  it("links every page from the index", () => {
    const index = loadHelpPage("index");
    const linked = new Set(
      links(index?.blocks ?? []).map((href) => resolveLink(href)?.href),
    );
    for (const page of helpPages())
      expect(linked.has("/-/help/" + page.slug), page.slug).toBe(true);
  });
});
