import Link from "next/link";
import { ChevronRight } from "lucide-react";
import { AdminGuide } from "./admin-guide";
import { ADMIN_GUIDE } from "./content.generated";
import type { HelpPage } from "./loader";
import { HelpContent } from "./render";

/** A guide page: breadcrumbs, the content and an "On this page" list. */
export function HelpArticle({ page }: { page: HelpPage }) {
  const index = page.slug === "index";
  const contents = page.blocks.filter(
    (block) =>
      block.t === "heading" && (block.level === 2 || block.level === 3),
  );
  return (
    <div className="grid min-w-0 gap-5">
      <nav aria-label="Breadcrumb">
        <ol className="flex flex-wrap items-center gap-1 text-sm text-muted">
          <li>
            {index ? (
              <span aria-current="page">Help</span>
            ) : (
              <Link href="/-/help" className="hover:underline">
                Help
              </Link>
            )}
          </li>
          {!index && (
            <>
              <ChevronRight size={14} aria-hidden />
              <li
                aria-current="page"
                className="text-zinc-950 dark:text-zinc-50"
              >
                {page.title}
              </li>
            </>
          )}
        </ol>
      </nav>
      <div className="grid min-w-0 gap-8 xl:grid-cols-[minmax(0,1fr)_15rem] xl:items-start">
        <article className="grid min-w-0 max-w-3xl gap-4">
          {contents.length > 2 && (
            <details className="rounded-lg border border-line bg-panel p-3 text-sm xl:hidden">
              <summary className="cursor-pointer font-semibold">
                On this page
              </summary>
              <TableOfContents blocks={contents} />
            </details>
          )}
          <HelpContent blocks={page.blocks} />
          {index && <AdminGuide pages={ADMIN_GUIDE} />}
        </article>
        {contents.length > 2 && (
          <aside
            aria-label="On this page"
            className="sticky top-[calc(var(--shell-top)+1.5rem)] hidden max-h-[calc(100dvh-var(--shell-top)-3rem)] overflow-y-auto text-sm xl:block"
          >
            <h2 className="mb-2 font-semibold">On this page</h2>
            <TableOfContents blocks={contents} />
          </aside>
        )}
      </div>
    </div>
  );
}

function TableOfContents({ blocks }: { blocks: HelpPage["blocks"] }) {
  return (
    <ul className="mt-2 grid gap-1">
      {blocks.map((block) =>
        block.t === "heading" ? (
          <li key={block.id} className={block.level === 3 ? "pl-3" : undefined}>
            <a
              href={"#" + block.id}
              className="text-muted hover:text-zinc-950 hover:underline dark:hover:text-zinc-50"
            >
              {block.text}
            </a>
          </li>
        ) : null,
      )}
    </ul>
  );
}
