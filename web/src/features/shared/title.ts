"use client";
import { useEffect } from "react";

const SITE = "BiGit";

/**
 * The browser tab's title, most specific part first, as in GitLab:
 * `Pipelines · group / project · BiGit`. Empty parts are left out, so a page
 * can pass data that is still loading.
 */
export function pageTitle(
  parts: readonly (string | null | undefined | false)[],
) {
  return [...parts.map((part) => (part || "").trim()), SITE]
    .filter(Boolean)
    .join(" · ");
}

/** `group / sub / project`, the way a namespace path is shown in a title. */
export const titlePath = (path: string) => path.split("/").join(" / ");

/**
 * Sets the tab's title while the component is shown. A page calls it once,
 * at the top; pages that render `Breadcrumbs` get their title from the trail
 * and do not need it.
 */
export function usePageTitle(...parts: (string | null | undefined | false)[]) {
  const title = pageTitle(parts);
  useEffect(() => {
    document.title = title;
  }, [title]);
}
