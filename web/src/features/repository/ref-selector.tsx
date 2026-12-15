"use client";
import { Spinner } from "@/components/ui/spinner";
import {
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
} from "react";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import {
  Check,
  ChevronDown,
  GitBranch,
  GitCommitHorizontal,
  Search,
} from "lucide-react";
import { api, read, type Models } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { describeFailure } from "@/features/shared/form";
import { cn } from "@/lib/utils";
import { link, type Project } from "./model";
import { useRefs } from "./pages";

export type RefKind = "branch" | "tag" | "commit";
type Ref = Models["RepositoryRef"];
type Item = {
  key: string;
  name: string;
  kind: RefKind;
  ref?: Ref;
  title?: string;
};
type Section = { key: string; title: string; items: Item[]; more: boolean };

/** What a search box value must look like to be resolved as a commit. */
const SHA = /^[\da-f]{7,40}$/i;
/** Searching pages through the lists until this many refs match. */
const ENOUGH = 20;
const WIDTH = 320;
const MARGIN = 8;

/** `value`, once it has stopped changing for `delay` ms (empty at once). */
export function useDebounced(value: string, delay = 250) {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(
      () => {
        setSettled(value);
      },
      value ? delay : 0,
    );
    return () => {
      clearTimeout(timer);
    };
  }, [value, delay]);
  return settled;
}

/** The refs whose name contains `term` (any case), the default branch first. */
export function matchRefs(refs: Ref[], term: string) {
  const lower = term.toLowerCase();
  const shown = refs.filter((ref) => ref.name.toLowerCase().includes(lower));
  const first = shown.findIndex((ref) => ref.default);
  if (first > 0) shown.unshift(...shown.splice(first, 1));
  return shown;
}

export type RefSelectorProps = {
  project: Pick<Project, "id" | "full_path" | "default_branch">;
  /** The current ref; empty shows `placeholder`. */
  value: string;
  onSelect: (ref: string, kind: RefKind) => void;
  /**
   * What the button chooses ("Source branch"). It follows the visible ref in
   * the accessible name, so the name starts with the visible text.
   */
  label: string;
  /** Offer tags as well as branches (default). */
  tags?: boolean;
  /** Resolve a typed commit SHA into a "Commits" section. */
  commits?: boolean;
  /** Submit the value with a form under this name. */
  name?: string;
  placeholder?: string;
  /** "View all branches" / "View all tags" links (default). */
  footer?: boolean;
  /** Fill the width of the parent (form fields). */
  block?: boolean;
  id?: string;
  "aria-describedby"?: string;
};

/**
 * GitLab's ref selector: a button showing the current branch, tag or commit
 * that opens a searchable dropdown of branches and tags right below it. The
 * dropdown is not portalled, so it stays inside the trigger's landmark.
 */
export function RefSelector({
  project,
  value,
  onSelect,
  label,
  tags = true,
  commits = false,
  name,
  placeholder = tags ? "Select branch or tag" : "Select a branch",
  footer = true,
  block = false,
  id,
  "aria-describedby": describedBy,
}: RefSelectorProps) {
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState("");
  const term = useDebounced(query.trim());
  const [active, setActive] = useState(-1);
  const [seen, setSeen] = useState(term);
  const [place, setPlace] = useState({ left: 0, width: WIDTH });
  const root = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const base = useId();
  const popupId = base + "-popup";
  const listId = base + "-list";
  const optionId = (index: number) => base + "-option-" + String(index);

  const branches = useRefs(project, false, open);
  const tagList = useRefs(project, true, open && tags);
  const sha = commits && SHA.test(term) ? term.toLowerCase() : "";
  const commit = useQuery({
    queryKey: ["ref-selector", "commit", project.id, sha],
    enabled: open && !!sha,
    retry: false,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/repository/commits/{sha}", {
          params: { path: { id: String(project.id), sha } },
        }),
      ),
  });

  const branchMatches = useMemo(
    () => matchRefs(branches.items, term),
    [branches.items, term],
  );
  const tagMatches = useMemo(
    () => (tags ? matchRefs(tagList.items, term) : []),
    [tags, tagList.items, term],
  );
  const sections: Section[] = [
    {
      key: "branches",
      title: "Branches",
      more: branches.hasNextPage,
      items: branchMatches.map((ref) => ({
        key: "branch:" + ref.name,
        name: ref.name,
        kind: "branch" as const,
        ref,
      })),
    },
    {
      key: "tags",
      title: "Tags",
      more: tags && tagList.hasNextPage,
      items: tagMatches.map((ref) => ({
        key: "tag:" + ref.name,
        name: ref.name,
        kind: "tag" as const,
        ref,
      })),
    },
    {
      key: "commits",
      title: "Commits",
      more: false,
      items:
        sha && commit.data
          ? [
              {
                key: "commit:" + commit.data.id,
                name: commit.data.id,
                kind: "commit" as const,
                title: commit.data.title,
              },
            ]
          : [],
    },
  ].filter((section) => section.items.length > 0);
  const items = sections.flatMap((section) => section.items);

  // A new search highlights its first result; an empty one nothing.
  if (seen !== term) {
    setSeen(term);
    setActive(term ? 0 : -1);
  }

  const searching = open && !!term;
  const {
    hasNextPage: moreBranches,
    isFetchingNextPage: fetchingBranches,
    fetchNextPage: nextBranches,
  } = branches;
  const {
    hasNextPage: moreTags,
    isFetchingNextPage: fetchingTags,
    fetchNextPage: nextTags,
  } = tagList;
  // The API has no name search: a search pages through the lists (100 refs a
  // page) until enough refs match or the list ends.
  useEffect(() => {
    if (
      searching &&
      branchMatches.length < ENOUGH &&
      moreBranches &&
      !fetchingBranches
    )
      void nextBranches();
  }, [
    searching,
    branchMatches.length,
    moreBranches,
    fetchingBranches,
    nextBranches,
  ]);
  useEffect(() => {
    if (searching && tagMatches.length < ENOUGH && moreTags && !fetchingTags)
      void nextTags();
  }, [searching, tagMatches.length, moreTags, fetchingTags, nextTags]);

  useEffect(() => {
    if (open) input.current?.focus();
  }, [open]);
  useEffect(() => {
    if (!open) return;
    const outside = (event: PointerEvent) => {
      if (!root.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", outside);
    return () => {
      document.removeEventListener("pointerdown", outside);
    };
  }, [open]);

  function show(seed = "") {
    // Left-aligned under the button, moved left only as far as needed to stay
    // on screen (no sideways scrolling on a phone).
    const rect = trigger.current?.getBoundingClientRect();
    const width = Math.min(WIDTH, window.innerWidth - 2 * MARGIN);
    const over = rect ? rect.left + width - (window.innerWidth - MARGIN) : 0;
    setPlace({ left: over > 0 ? -over : 0, width });
    setQuery(seed);
    setActive(-1);
    setOpen(true);
  }
  function close(focus: boolean) {
    setOpen(false);
    if (focus) trigger.current?.focus();
  }
  function choose(item: Item) {
    close(true);
    if (item.name !== value || item.kind === "commit")
      onSelect(item.name, item.kind);
  }
  function loadMore() {
    if (moreBranches) {
      if (!fetchingBranches) void nextBranches();
    } else if (tags && moreTags && !fetchingTags) void nextTags();
  }
  function move(next: number) {
    setActive(next);
    if (next >= items.length - 1) loadMore();
    document
      .getElementById(optionId(next))
      ?.scrollIntoView({ block: "nearest" });
  }
  function onSearchKey(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (!items.length) return;
      move(
        event.key === "ArrowDown"
          ? Math.min(active + 1, items.length - 1)
          : Math.max(active - 1, 0),
      );
    } else if (event.key === "Enter") {
      // The selector can sit in a form: Enter never submits it.
      event.preventDefault();
      const item = items[active] as Item | undefined;
      if (item) choose(item);
    } else if (event.key === "Tab" && event.shiftKey) {
      event.preventDefault();
      close(true);
    }
  }

  const failure = branches.error ?? (tags ? tagList.error : null);
  const loading = branches.isPending || (tags && tagList.isPending);
  const fetchingMore = fetchingBranches || (tags && fetchingTags);
  const resolving = !!sha && commit.isFetching;
  const status = failure
    ? ""
    : loading || resolving
      ? "Loading…"
      : items.length
        ? fetchingMore
          ? "Loading more…"
          : ""
        : fetchingMore
          ? "Searching…"
          : "No matching results";
  const Icon =
    SHA.test(value) && value.length === 40 ? GitCommitHorizontal : GitBranch;
  const expanded = open && items.length > 0;
  let index = -1;
  return (
    <div
      ref={root}
      className={cn("relative", block ? "grid" : "inline-block max-w-full")}
      onKeyDown={(event) => {
        if (open && event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          close(true);
        }
      }}
      onBlur={(event) => {
        // Tab out of the dropdown closes it.
        if (open && !root.current?.contains(event.relatedTarget))
          setOpen(false);
      }}
    >
      {name && <input type="hidden" name={name} value={value} />}
      <Button
        ref={trigger}
        type="button"
        variant="outline"
        id={id}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? popupId : undefined}
        aria-describedby={describedBy}
        className={cn("max-w-full px-3", block && "w-full justify-start")}
        onClick={() => {
          if (open) close(false);
          else show();
        }}
        onKeyDown={(event) => {
          if (open) return;
          if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault();
            show();
          } else if (
            event.key.length === 1 &&
            event.key !== " " &&
            !event.ctrlKey &&
            !event.metaKey &&
            !event.altKey
          ) {
            // Type-to-search: the key starts the search.
            event.preventDefault();
            show(event.key);
          }
        }}
      >
        <Icon aria-hidden className="shrink-0" />
        {/* The name is one text node, "<ref>, <label>": as separate flex
            items Chrome joins the ref and the label with an extra space. */}
        <span
          aria-hidden
          className={cn(
            "min-w-0 truncate",
            block ? "flex-1 text-left" : "max-w-48",
            !value && "text-muted",
          )}
        >
          {value || placeholder}
        </span>
        <span className="sr-only">{(value || placeholder) + ", " + label}</span>
        <ChevronDown
          aria-hidden
          className={cn("shrink-0 text-muted", block && "ml-auto")}
        />
      </Button>
      {open && (
        <div
          id={popupId}
          style={{ left: place.left, width: place.width }}
          className="absolute top-full z-30 mt-1 grid gap-1 rounded-lg border border-line bg-panel p-2 text-sm shadow-lg"
          onMouseDown={(event) => {
            // Clicks on headings or the scroll bar keep focus in the search.
            if (!(event.target as HTMLElement).closest("a,button,input"))
              event.preventDefault();
          }}
        >
          <div className="relative">
            <Search
              aria-hidden
              size={14}
              className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-muted"
            />
            <Input
              ref={input}
              role="combobox"
              aria-label={tags ? "Search branches and tags" : "Search branches"}
              aria-autocomplete="list"
              aria-expanded={expanded}
              aria-controls={expanded ? listId : undefined}
              aria-activedescendant={
                expanded && active >= 0 ? optionId(active) : undefined
              }
              autoComplete="off"
              spellCheck={false}
              placeholder={tags ? "Search by Git revision" : "Search branches"}
              value={query}
              onChange={(event) => {
                setQuery(event.target.value);
              }}
              onKeyDown={onSearchKey}
              className="h-9 pl-8"
            />
          </div>
          {failure ? (
            <div role="alert" className="grid justify-items-start gap-2 p-2">
              <p className="text-red-700 dark:text-red-300">
                {tags
                  ? "Branches and tags couldn’t be loaded."
                  : "Branches couldn’t be loaded."}{" "}
                {describeFailure(failure)}
              </p>
              <Button
                type="button"
                variant="outline"
                className="h-8 px-3"
                onClick={() => {
                  if (branches.error) void branches.refetch();
                  if (tags && tagList.error) void tagList.refetch();
                }}
              >
                Try again
              </Button>
            </div>
          ) : (
            expanded && (
              <div
                role="listbox"
                id={listId}
                aria-label={label}
                className="grid max-h-72 overflow-y-auto overscroll-contain"
                onScroll={(event) => {
                  const list = event.currentTarget;
                  if (
                    list.scrollTop + list.clientHeight >=
                    list.scrollHeight - 48
                  )
                    loadMore();
                }}
              >
                {sections.map((section) => {
                  const count =
                    String(section.items.length) + (section.more ? "+" : "");
                  return (
                    <div
                      key={section.key}
                      role="group"
                      aria-label={section.title + " (" + count + ")"}
                      className="grid"
                    >
                      <div
                        aria-hidden
                        className="flex items-center justify-between px-2 pt-2 pb-1 text-xs font-semibold text-muted"
                      >
                        {section.title}
                        <span className="rounded-full bg-zinc-500/10 px-1.5 font-normal">
                          {count}
                        </span>
                      </div>
                      {section.items.map((item) => {
                        index += 1;
                        const at = index;
                        const current = item.name === value;
                        return (
                          <div
                            key={item.key}
                            id={optionId(at)}
                            role="option"
                            aria-selected={current}
                            className={cn(
                              "flex min-h-9 cursor-pointer items-center gap-2 rounded-md px-2 py-1.5",
                              at === active
                                ? "bg-indigo-500/10 outline-2 -outline-offset-2 outline-indigo-500"
                                : "hover:bg-zinc-100 dark:hover:bg-zinc-800",
                            )}
                            onMouseMove={() => {
                              if (active !== at) setActive(at);
                            }}
                            onClick={() => {
                              choose(item);
                            }}
                          >
                            <Check
                              aria-hidden
                              size={16}
                              className={cn(
                                "shrink-0 text-accent",
                                !current && "invisible",
                              )}
                            />
                            <span className="min-w-0 flex-1 wrap-anywhere">
                              <span className="font-mono">
                                {item.kind === "commit"
                                  ? item.name.slice(0, 8)
                                  : item.name}
                              </span>
                              {item.title && (
                                <span className="block truncate text-xs text-muted">
                                  {" "}
                                  {item.title}
                                </span>
                              )}
                            </span>
                            {/* Spaces keep the option name readable. */}
                            {item.ref?.default && (
                              <>
                                {" "}
                                <Badge>default</Badge>
                              </>
                            )}
                            {item.ref?.protected && (
                              <>
                                {" "}
                                <Badge>protected</Badge>
                              </>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  );
                })}
              </div>
            )
          )}
          <p
            role="status"
            className={cn(
              "text-muted",
              status ? "flex items-center gap-2 px-2 py-1.5" : "sr-only",
            )}
          >
            {status.startsWith("Loading") && <Spinner size="sm" />}
            {status}
          </p>
          {footer && (
            <div className="grid border-t border-line pt-1">
              <Link
                href={link(project, "branches")}
                className="rounded-md px-2 py-1.5 hover:bg-zinc-100 dark:hover:bg-zinc-800"
                onClick={() => {
                  setOpen(false);
                }}
              >
                View all branches
              </Link>
              {tags && (
                <Link
                  href={link(project, "tags")}
                  className="rounded-md px-2 py-1.5 hover:bg-zinc-100 dark:hover:bg-zinc-800"
                  onClick={() => {
                    setOpen(false);
                  }}
                >
                  View all tags
                </Link>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function Badge({ children }: { children: string }) {
  return (
    <span className="shrink-0 rounded-full border border-line px-1.5 text-xs text-muted">
      {children}
    </span>
  );
}

/** A labelled form field holding a {@link RefSelector}. */
export function RefField({
  label,
  hint,
  className,
  ...props
}: Omit<RefSelectorProps, "id" | "aria-describedby" | "block"> & {
  hint?: string;
  className?: string;
}) {
  const id = useId();
  return (
    <div className={cn("grid min-w-0 gap-1.5", className)}>
      <span className="font-medium">{label}</span>
      <RefSelector
        {...props}
        label={label}
        block
        aria-describedby={hint ? id + "-hint" : undefined}
      />
      {hint && (
        <p id={id + "-hint"} className="text-xs leading-relaxed text-muted">
          {hint}
        </p>
      )}
    </div>
  );
}
