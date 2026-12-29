"use client";
import { useEffect, useMemo, useRef, type ChangeEvent } from "react";
import { cn } from "@/lib/utils";

const TASK = "input.task-list-item-checkbox";
/** Prefix the server gives every id in user content. */
const ID_PREFIX = "user-content-";

/**
 * Shows Markdown the server rendered and sanitized (`*_html` fields). Never
 * pass anything else: user Markdown is not rendered in the browser.
 *
 * With `onToggleTask` the task-list checkboxes become interactive: a change
 * calls it with the server's `data-task-index` and the new state, and the
 * checkboxes stay disabled until it settles. A rejected toggle restores the box.
 */
export function RenderedMarkdown({
  html,
  className,
  onToggleTask,
}: {
  html: string;
  className?: string;
  onToggleTask?: (index: number, checked: boolean) => Promise<unknown>;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const interactive = !!onToggleTask;
  // A stable object: React replaces the inner HTML whenever this prop changes
  // identity, which would drop the names and states set below on every render.
  const inner = useMemo(() => ({ __html: html }), [html]);
  useEffect(() => {
    // Heading anchors are hidden from assistive technology (the heading
    // itself is announced); keep them out of the tab order as well, so focus
    // never lands on an element screen readers cannot see.
    for (const anchor of ref.current?.querySelectorAll<HTMLAnchorElement>(
      'a[aria-hidden="true"]',
    ) ?? [])
      anchor.tabIndex = -1;
    for (const box of ref.current?.querySelectorAll<HTMLInputElement>(TASK) ??
      []) {
      box.disabled = !interactive;
      // The rendered item has no <label>; name the box after its text.
      box.setAttribute(
        "aria-label",
        box.parentElement?.textContent.trim() || "Task",
      );
    }
  }, [html, interactive]);
  // Element ids in user content carry a prefix, so the browser does not find
  // the heading a link like `guide.md#setup` names; the text also arrives
  // after the page.
  useEffect(() => {
    function reveal() {
      let name = "";
      try {
        name = decodeURIComponent(window.location.hash.slice(1));
      } catch {
        // Not a fragment this page can hold.
      }
      if (!name) return;
      const id = name.startsWith(ID_PREFIX) ? name : ID_PREFIX + name;
      for (const target of ref.current?.querySelectorAll("[id]") ?? [])
        if (target.id === id) {
          target.scrollIntoView();
          return;
        }
    }
    reveal();
    window.addEventListener("hashchange", reveal);
    return () => {
      window.removeEventListener("hashchange", reveal);
    };
  }, [html]);
  function change(event: ChangeEvent<HTMLDivElement>) {
    const box = event.target;
    if (
      !onToggleTask ||
      !(box instanceof HTMLInputElement) ||
      !box.matches(TASK)
    )
      return;
    const index = Number(box.dataset.taskIndex);
    if (!Number.isInteger(index)) return;
    const checked = box.checked;
    const boxes = [
      ...(ref.current?.querySelectorAll<HTMLInputElement>(TASK) ?? []),
    ];
    for (const other of boxes) other.disabled = true;
    void onToggleTask(index, checked)
      .catch(() => {
        box.checked = !checked;
      })
      .finally(() => {
        for (const other of boxes) other.disabled = false;
      });
  }
  return (
    <div
      ref={ref}
      onChange={interactive ? change : undefined}
      className={cn("md min-w-0", className)}
      dangerouslySetInnerHTML={inner}
    />
  );
}
