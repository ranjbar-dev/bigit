import { REPOSITORY_DOCS } from "./constants";
import { USER_DOCS } from "./content.generated";
import { parseMarkdown, plainText, type Block } from "./markdown";

/** A help page name: lower-case words joined by dashes, nothing else. */
export const SLUG = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;

export type HelpPage = {
  slug: string;
  title: string;
  blocks: Block[];
};

const cache = new Map<string, HelpPage>();

/**
 * The help page for `slug`, or `undefined`. Pages come from the compiled
 * guide (content.generated.ts): the slug is only ever a key in that table,
 * never a file path.
 */
export function loadHelpPage(slug: string): HelpPage | undefined {
  if (!SLUG.test(slug) || !Object.hasOwn(USER_DOCS, slug)) return undefined;
  const cached = cache.get(slug);
  if (cached) return cached;
  const blocks = parseMarkdown(USER_DOCS[slug]);
  const title = blocks.find(
    (block): block is Extract<Block, { t: "heading" }> =>
      block.t === "heading" && block.level === 1,
  );
  const page = {
    slug,
    title: title ? plainText(title.c) : slug,
    blocks,
  };
  cache.set(slug, page);
  return page;
}

/** Every page but the index, by title. */
export function helpPages() {
  return Object.keys(USER_DOCS)
    .filter((slug) => slug !== "index")
    .map((slug) => loadHelpPage(slug))
    .filter((page): page is HelpPage => page !== undefined)
    .sort((a, b) => a.title.localeCompare(b.title));
}

export const helpHref = (slug: string) =>
  slug === "index" ? "/-/help" : "/-/help/" + slug;

/** Resolves `a/../b` inside `docs/`; `undefined` when it would leave it. */
function resolveDocsPath(relative: string) {
  const parts: string[] = ["user"];
  for (const part of relative.split("/")) {
    if (part === "" || part === ".") continue;
    if (part === "..") {
      if (!parts.length) return undefined;
      parts.pop();
    } else parts.push(part);
  }
  return parts.join("/");
}

export type ResolvedLink =
  | { kind: "page"; href: string }
  | { kind: "anchor"; href: string }
  | { kind: "external"; href: string };

/**
 * Rewrites a link in a guide page: `ci-cd.md#variables` becomes
 * `/-/help/ci-cd#variables`, other repository documents
 * (`../admin/RUNNER.md`) point at the source repository, web links stay.
 * Anything else (missing pages, `javascript:`) is rendered as plain text.
 */
export function resolveLink(href: string): ResolvedLink | undefined {
  if (/^#[\w-]+$/u.test(href)) return { kind: "anchor", href };
  if (/^(https?:\/\/|mailto:)/i.test(href)) {
    try {
      const url = new URL(href);
      if (["http:", "https:", "mailto:"].includes(url.protocol))
        return { kind: "external", href: url.href };
    } catch {
      return undefined;
    }
    return undefined;
  }
  const match = /^([\w./-]+?\.md)(#[\w-]+)?$/u.exec(href);
  if (!match) return undefined;
  const [, file, hash = ""] = match;
  const local = /^(?:\.\/)?([a-z0-9-]+)\.md$/.exec(file);
  if (local) {
    if (!SLUG.test(local[1]) || !Object.hasOwn(USER_DOCS, local[1]))
      return undefined;
    return { kind: "page", href: helpHref(local[1]) + hash };
  }
  const path = resolveDocsPath(file);
  if (!path || path.startsWith("user/")) return undefined;
  return { kind: "external", href: REPOSITORY_DOCS + path + hash };
}
