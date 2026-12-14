import type { ReactNode } from "react";
import Link from "next/link";
import { cn } from "@/lib/utils";
import { CopyCode } from "./copy";
import { resolveLink } from "./loader";
import type { Block, Inline } from "./markdown";

function inlines(nodes: Inline[]): ReactNode[] {
  return nodes.map((node, index) => {
    switch (node.t) {
      case "text":
        return node.v;
      case "code":
        return (
          <code
            key={index}
            className="rounded bg-zinc-100 px-1 py-0.5 font-mono text-[0.85em] wrap-anywhere dark:bg-zinc-800"
          >
            {node.v}
          </code>
        );
      case "strong":
        return (
          <strong key={index} className="font-semibold">
            {inlines(node.c)}
          </strong>
        );
      case "em":
        return <em key={index}>{inlines(node.c)}</em>;
      case "link": {
        const link = resolveLink(node.href);
        const children = inlines(node.c);
        const style = "font-medium text-accent underline underline-offset-2";
        if (!link) return <span key={index}>{children}</span>;
        if (link.kind === "page")
          return (
            <Link key={index} href={link.href} className={style}>
              {children}
            </Link>
          );
        if (link.kind === "anchor")
          return (
            <a key={index} href={link.href} className={style}>
              {children}
            </a>
          );
        return (
          <a
            key={index}
            href={link.href}
            className={style}
            rel="noopener noreferrer"
          >
            {children}
          </a>
        );
      }
    }
  });
}

const HEADINGS = {
  1: "text-3xl font-semibold tracking-tight",
  2: "mt-6 border-b border-line pb-1.5 text-2xl font-semibold tracking-tight",
  3: "mt-4 text-xl font-semibold",
  4: "mt-3 text-lg font-semibold",
  5: "mt-2 font-semibold",
  6: "mt-2 font-semibold text-muted",
} as const;

function block(
  node: Block,
  key: number,
  tight = false,
  label = "Table",
): ReactNode {
  switch (node.t) {
    case "heading": {
      const Tag = ("h" + String(node.level)) as "h1";
      return (
        <Tag
          key={key}
          id={node.id}
          className={cn(
            "group scroll-mt-24",
            HEADINGS[node.level as keyof typeof HEADINGS],
          )}
        >
          {inlines(node.c)}
          {node.level > 1 && (
            <a
              href={"#" + node.id}
              aria-label={"Link to " + node.text}
              className="ml-2 text-muted opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
            >
              #
            </a>
          )}
        </Tag>
      );
    }
    case "paragraph":
      return tight ? (
        <span key={key}>{inlines(node.c)}</span>
      ) : (
        <p key={key} className="leading-7">
          {inlines(node.c)}
        </p>
      );
    case "code":
      return (
        <div key={key} className="relative min-w-0">
          <pre
            tabIndex={0}
            aria-label={node.lang ? node.lang + " code" : "Code"}
            className="overflow-x-auto rounded-lg border border-line bg-zinc-50 p-4 pr-12 font-mono text-[13px] leading-6 dark:bg-zinc-900"
          >
            <code>{node.v}</code>
          </pre>
          <CopyCode code={node.v} />
        </div>
      );
    case "list": {
      const Tag = node.ordered ? "ol" : "ul";
      return (
        <Tag
          key={key}
          start={node.ordered && node.start !== 1 ? node.start : undefined}
          className={cn(
            "grid gap-1.5 pl-6 leading-7",
            node.ordered ? "list-decimal" : "list-disc",
          )}
        >
          {node.items.map((item, index) => (
            <li key={index} className="pl-1">
              <div className="grid gap-2">
                {item.map((child, childIndex) =>
                  block(
                    child,
                    childIndex,
                    item.length === 1 || childIndex === 0,
                  ),
                )}
              </div>
            </li>
          ))}
        </Tag>
      );
    }
    case "quote":
      return (
        <blockquote
          key={key}
          className="grid gap-2 rounded-r-lg border-l-4 border-indigo-400 bg-indigo-50/60 px-4 py-3 dark:bg-indigo-400/10"
        >
          {node.c.map((child, index) => block(child, index))}
        </blockquote>
      );
    case "table":
      return (
        <div
          key={key}
          tabIndex={0}
          role="region"
          aria-label={label}
          className="min-w-0 overflow-x-auto rounded-lg border border-line"
        >
          <table className="w-full text-left text-sm">
            <thead className="bg-zinc-50 dark:bg-zinc-900">
              <tr>
                {node.head.map((cell, index) => (
                  <th
                    key={index}
                    scope="col"
                    style={{ textAlign: node.align[index] ?? undefined }}
                    className="border-b border-line px-3 py-2 font-semibold"
                  >
                    {inlines(cell)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody className="divide-y divide-line">
              {node.rows.map((row, rowIndex) => (
                <tr key={rowIndex}>
                  {row.map((cell, index) => (
                    <td
                      key={index}
                      style={{ textAlign: node.align[index] ?? undefined }}
                      className="px-3 py-2 align-top"
                    >
                      {inlines(cell)}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );
    case "rule":
      return <hr key={key} className="border-line" />;
  }
}

/** A guide page's blocks as React elements (never as HTML strings). */
export function HelpContent({ blocks }: { blocks: Block[] }) {
  const tableLabels = labelTables(blocks);
  return (
    <div className="grid min-w-0 gap-4">
      {blocks.map((node, index) =>
        block(node, index, false, tableLabels.get(index)),
      )}
    </div>
  );
}

/**
 * Names for the scrollable table regions, unique on the page: the section
 * heading above each table, numbered when a section has several.
 */
function labelTables(blocks: Block[]) {
  const labels = new Map<number, string>();
  let section = "";
  let count = 0;
  const seen = new Map<string, number>();
  blocks.forEach((node, index) => {
    if (node.t === "heading") {
      section = node.text;
      count = 0;
    } else if (node.t === "table") {
      count += 1;
      const base =
        (section || "Table") + (count > 1 ? " " + String(count) : "");
      const uses = (seen.get(base) ?? 0) + 1;
      seen.set(base, uses);
      labels.set(
        index,
        "Table: " + base + (uses > 1 ? " (" + String(uses) + ")" : ""),
      );
    }
  });
  return labels;
}
