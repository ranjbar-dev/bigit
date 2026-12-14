"use client";
import { useShortcuts } from "./provider";
import { link } from "@/features/repository/model";
import type { Shortcut, ShortcutGroup } from "./registry";

/**
 * Page shortcuts act through the page's own controls (found by their
 * accessible names), so a shortcut can never do what the viewer's buttons
 * don't offer: no button, no action.
 */
function click(selector: string) {
  const element = document.querySelector<HTMLElement>(selector);
  if (!element || (element as HTMLButtonElement).disabled) return false;
  element.click();
  return true;
}

function focusEnd(selector: string) {
  const element = document.querySelector<HTMLTextAreaElement>(selector);
  if (!element || element.disabled) return;
  element.scrollIntoView({ block: "center" });
  element.focus();
  element.setSelectionRange(element.value.length, element.value.length);
}

/** The element after (or before) the one at the top of the viewport. */
function step(selector: string, direction: 1 | -1) {
  const items = [...document.querySelectorAll<HTMLElement>(selector)];
  if (!items.length) return;
  const offset = 96;
  let current = -1;
  items.forEach((item, index) => {
    if (item.getBoundingClientRect().top <= offset + 1) current = index;
  });
  const target =
    items[Math.min(items.length - 1, Math.max(0, current + direction))];
  target.scrollIntoView({ block: "start" });
  if (!target.hasAttribute("tabindex")) target.setAttribute("tabindex", "-1");
  target.focus({ preventScroll: true });
}

const SIDEBAR =
  'aside[aria-label="Issue details"],aside[aria-label="Merge request details"]';
const sidebarButton = (name: string) =>
  SIDEBAR.split(",")
    .map((aside) => aside + ' button[aria-label="Edit ' + name + '"]')
    .join(",");
const THREADS =
  'ol[aria-label="Thread"] > li:first-child > article[id^="note_"]';

/** `e`, `r`, `a`, `l`, `m`, `n`, `p` on an issue or a merge request. */
export function useIssuableShortcuts() {
  const group = "Issues and merge requests";
  useShortcuts([
    {
      keys: "e",
      description: "Edit the description",
      group,
      run: () => click('[data-shortcut="edit"]'),
    },
    {
      keys: "r",
      description: "Comment",
      group,
      run: () => {
        focusEnd('form[aria-label="Add a comment"] textarea');
      },
    },
    {
      keys: "a",
      description: "Change the assignees",
      group,
      run: () => click(sidebarButton("assignees")),
    },
    {
      keys: "l",
      description: "Change the labels",
      group,
      run: () => click(sidebarButton("labels")),
    },
    {
      keys: "m",
      description: "Change the milestone",
      group,
      run: () => click(sidebarButton("milestone")),
    },
    {
      keys: "n",
      description: "Go to the next thread",
      group,
      run: () => {
        step(THREADS, 1);
      },
    },
    {
      keys: "p",
      description: "Go to the previous thread",
      group,
      run: () => {
        step(THREADS, -1);
      },
    },
  ]);
}

const FILES = 'ol[aria-label="Changed files"] > li[id]';

/** `]` and `[` between the files of a merge request's changes. */
export function useDiffShortcuts() {
  const group = "Merge request changes";
  useShortcuts([
    {
      keys: "]",
      description: "Go to the next file",
      group,
      run: () => {
        step(FILES, 1);
      },
    },
    {
      keys: "[",
      description: "Go to the previous file",
      group,
      run: () => {
        step(FILES, -1);
      },
    },
    {
      keys: "j",
      description: "Go to the next file",
      group,
      run: () => {
        step(FILES, 1);
      },
    },
    {
      keys: "k",
      description: "Go to the previous file",
      group,
      run: () => {
        step(FILES, -1);
      },
    },
  ]);
}

/**
 * Global `g …` navigation, plus project or group pages when one is open.
 * `links` names the pages the viewer can open; missing ones have no shortcut.
 */
export function useNavigationShortcuts({
  signedIn,
  openSearch,
  project,
  group,
}: {
  signedIn: boolean;
  openSearch: () => void;
  project?: { full_path: string } & {
    default_branch?: string | null;
    issues: boolean;
    mergeRequests: boolean;
    repository: boolean;
  };
  group?: { full_path: string };
}) {
  // A full navigation, as before the registry existed: the shell is rendered
  // in tests and pages without a Next.js router context.
  const go = (href: string) => () => {
    location.assign(href);
  };
  const list: Shortcut[] = [
    {
      keys: "/",
      description: "Search and commands",
      group: "Global",
      run: openSearch,
    },
    {
      keys: "s",
      description: "Search and commands",
      group: "Global",
      run: openSearch,
    },
  ];
  if (signedIn) {
    list.push(
      {
        keys: "g p",
        description: "Go to your projects",
        group: "Navigation",
        run: go("/"),
      },
      {
        keys: "g g",
        description: "Go to groups",
        group: "Navigation",
        run: go("/explore"),
      },
      {
        keys: "g t",
        description: "Go to your To-Do List",
        group: "Navigation",
        run: go("/dashboard/todos"),
      },
    );
    if (project) {
      const base = "/" + project.full_path;
      list.push(
        {
          keys: "g o",
          description: "Go to the project overview",
          group: "Project",
          run: go(base),
        },
        {
          keys: "g b",
          description: "Go to the issue boards",
          group: "Project",
          run: go(base + "/-/boards"),
        },
        {
          keys: "g w",
          description: "Go to the wiki",
          group: "Project",
          run: go(base + "/-/wikis"),
        },
      );
      if (project.repository) {
        const branch = project.default_branch;
        list.push(
          {
            keys: "g f",
            description: "Go to the repository files",
            group: "Project",
            run: go(branch ? link(project, "tree", branch) : base),
          },
          {
            keys: "g c",
            description: "Go to the commits",
            group: "Project",
            run: go(branch ? link(project, "commits", branch) : base),
          },
          {
            keys: "g l",
            description: "Go to the pipelines",
            group: "Project",
            run: go(base + "/-/pipelines"),
          },
          {
            keys: "g s",
            description: "Go to the snippets",
            group: "Project",
            run: go(base + "/-/snippets"),
          },
          {
            keys: "g r",
            description: "Go to the releases",
            group: "Project",
            run: go(base + "/-/releases"),
          },
        );
      }
      if (project.issues)
        list.push({
          keys: "g i",
          description: "Go to the project’s issues",
          group: "Project",
          run: go(base + "/-/issues"),
        });
      if (project.mergeRequests)
        list.push({
          keys: "g m",
          description: "Go to the project’s merge requests",
          group: "Project",
          run: go(base + "/-/merge_requests"),
        });
    } else if (group) {
      const base = "/" + group.full_path;
      list.push(
        {
          keys: "g o",
          description: "Go to the group overview",
          group: "Group",
          run: go(base),
        },
        {
          keys: "g i",
          description: "Go to the group’s issues",
          group: "Group",
          run: go(base + "/-/issues"),
        },
        {
          keys: "g m",
          description: "Go to the group’s merge requests",
          group: "Group",
          run: go(base + "/-/merge_requests"),
        },
      );
    }
  }
  useShortcuts(list);
}

/**
 * `e` follows the page's own Edit control (`data-shortcut="edit"`): GitLab's
 * "Edit wiki page", and Edit on a file. Nothing is registered when the viewer
 * has no such control.
 */
export function useEditShortcut(
  description: string,
  group: ShortcutGroup,
  enabled: boolean,
) {
  useShortcuts(
    enabled
      ? [
          {
            keys: "e",
            description,
            group,
            run: () => click('[data-shortcut="edit"]'),
          },
        ]
      : [],
  );
}

/** Mount on an issue or merge request page. */
export function IssuableShortcuts() {
  useIssuableShortcuts();
  return null;
}

/** Mount on a merge request's Changes tab. */
export function DiffShortcuts() {
  useDiffShortcuts();
  return null;
}
