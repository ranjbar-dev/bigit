"use client";
import { useId, useMemo, useState, useSyncExternalStore } from "react";
import Link from "next/link";
import { ChevronRight } from "lucide-react";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";
import {
  activeSection,
  isActive,
  type NavLink,
  type NavModel,
  type NavSection,
} from "./nav";

const STORAGE_PREFIX = "bigit:sidebar:";
const listeners = new Set<() => void>();

function subscribe(listener: () => void) {
  listeners.add(listener);
  window.addEventListener("storage", listener);
  return () => {
    listeners.delete(listener);
    window.removeEventListener("storage", listener);
  };
}

function readStored(key: string) {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

/** Sections the viewer opened or closed in this context, by section ID. */
function parseStored(raw: string | null): Partial<Record<string, boolean>> {
  if (!raw) return {};
  try {
    const value: unknown = JSON.parse(raw);
    if (!value || typeof value !== "object" || Array.isArray(value)) return {};
    return Object.fromEntries(
      Object.entries(value).filter(
        (entry): entry is [string, boolean] => typeof entry[1] === "boolean",
      ),
    );
  } catch {
    return {};
  }
}

/**
 * Per-context open/closed sections in localStorage. The server snapshot is
 * empty, so the first client render matches the server HTML and the stored
 * state applies right after hydration.
 */
function useStoredSections(context: string) {
  const key = STORAGE_PREFIX + context;
  const raw = useSyncExternalStore(
    subscribe,
    () => readStored(key),
    () => null,
  );
  const stored = useMemo(() => parseStored(raw), [raw]);
  const save = (next: Partial<Record<string, boolean>>) => {
    try {
      localStorage.setItem(key, JSON.stringify(next));
    } catch {
      // Storage is full or blocked: the state still applies to this page.
    }
    for (const listener of listeners) listener();
  };
  return [stored, save] as const;
}

const row =
  "flex h-8 min-w-0 items-center gap-2 rounded-md px-2 text-sm font-medium";
const idle =
  "text-muted hover:bg-zinc-100 hover:text-zinc-950 dark:hover:bg-zinc-800 dark:hover:text-zinc-50";
const current = "bg-indigo-50 text-accent dark:bg-indigo-400/10";

/** Name of an icon-only entry, as its visible text would read. */
function iconName(item: NavLink) {
  const name = item.label + (item.suffix ? " " + item.suffix : "");
  return item.count === undefined ? name : name + " " + item.count + " open";
}

/**
 * The visible label, then screen-reader-only text: the accessible name starts
 * with what is shown (WCAG 2.5.3), "Issues 3 open", "Repository settings".
 */
function Label({ item }: { item: NavLink }) {
  return (
    <>
      <span className="min-w-0 flex-1 truncate">
        {item.label}
        {item.suffix && " "}
        {item.suffix && <span className="sr-only">{item.suffix}</span>}
      </span>
      {item.count !== undefined && " "}
      {item.count !== undefined && (
        <span className="min-w-6 rounded-full bg-zinc-100 px-1.5 text-center text-xs leading-5 text-zinc-700 tabular-nums dark:bg-zinc-800 dark:text-zinc-300">
          {item.count} <span className="sr-only">open</span>
        </span>
      )}
    </>
  );
}

function Item({
  item,
  pathname,
  nested,
  iconOnly,
  onNavigate,
}: {
  item: NavLink;
  pathname: string;
  nested?: boolean;
  iconOnly?: boolean;
  onNavigate?: () => void;
}) {
  const Icon = item.icon;
  const active = isActive(item.href, pathname);
  return (
    <Link
      href={item.href}
      onClick={onNavigate}
      title={iconOnly ? item.label : undefined}
      aria-label={iconOnly ? iconName(item) : undefined}
      aria-current={active ? "page" : undefined}
      className={cn(
        row,
        nested && "pl-8 font-normal",
        iconOnly && "justify-center px-0",
        active ? current : idle,
      )}
    >
      {!nested && <Icon aria-hidden size={16} className="shrink-0" />}
      {!iconOnly && <Label item={item} />}
    </Link>
  );
}

/** Icon-only sidebar: a section opens its pages in a flyout menu. */
function Flyout({
  section,
  pathname,
  holdsPage,
}: {
  section: NavSection;
  pathname: string;
  holdsPage: boolean;
}) {
  const Icon = section.icon;
  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        aria-label={section.label}
        title={section.label}
        className={cn(row, "justify-center px-0", holdsPage ? current : idle)}
      >
        <Icon aria-hidden size={16} />
      </DropdownMenuTrigger>
      <DropdownMenuContent side="right" align="start">
        <DropdownMenuLabel className="font-semibold">
          {section.label}
        </DropdownMenuLabel>
        {section.items.map((item) => {
          const ItemIcon = item.icon;
          const active = isActive(item.href, pathname);
          return (
            <DropdownMenuItem key={item.href} asChild>
              <Link
                href={item.href}
                aria-current={active ? "page" : undefined}
                className={cn(active && "text-accent")}
              >
                <ItemIcon aria-hidden />
                <Label item={item} />
              </Link>
            </DropdownMenuItem>
          );
        })}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/**
 * The context sidebar: pinned entries, then GitLab-style collapsible sections.
 * The section holding the current page opens on its own; the others stay as
 * the viewer last left them in this context (closed by default).
 */
export function Sidebar({
  model,
  pathname,
  iconOnly = false,
  onNavigate,
}: {
  model: NavModel;
  pathname: string;
  iconOnly?: boolean;
  onNavigate?: () => void;
}) {
  const prefix = useId();
  const [stored, save] = useStoredSections(model.context);
  // Closing the current page's section lasts until the next navigation.
  const [dismissed, setDismissed] = useState<{ path: string; id: string }>();
  const activeId = activeSection(model, pathname);
  const isOpen = (id: string) =>
    id === activeId
      ? !(dismissed?.path === pathname && dismissed.id === id)
      : stored[id] === true;
  function toggle(id: string) {
    const open = isOpen(id);
    if (id === activeId)
      setDismissed(open ? { path: pathname, id } : undefined);
    else save({ ...stored, [id]: !open });
  }
  return (
    <nav aria-label="Main" className="grid gap-0.5">
      {model.pinned.map((item) => (
        <Item
          key={item.href}
          item={item}
          pathname={pathname}
          iconOnly={iconOnly}
          onNavigate={onNavigate}
        />
      ))}
      {model.sections.map((section) => {
        const holdsPage = section.id === activeId;
        const divided =
          (section.id === "your_work" || section.id === "admin") &&
          model.context !== "dashboard";
        if (iconOnly)
          return (
            <div
              key={section.id}
              className={cn(
                "grid",
                divided && "mt-1 border-t border-line pt-1",
              )}
            >
              <Flyout
                section={section}
                pathname={pathname}
                holdsPage={holdsPage}
              />
            </div>
          );
        const Icon = section.icon;
        const open = isOpen(section.id);
        const list = prefix + "-" + section.id;
        return (
          <div
            key={section.id}
            className={cn("grid", divided && "mt-1 border-t border-line pt-1")}
          >
            <button
              type="button"
              aria-expanded={open}
              aria-controls={list}
              onClick={() => {
                toggle(section.id);
              }}
              className={cn(
                row,
                "w-full text-left",
                // The current page's section: highlighted while it hides the
                // current entry, in strong text while open.
                holdsPage
                  ? open
                    ? "text-zinc-950 hover:bg-zinc-100 dark:text-zinc-50 dark:hover:bg-zinc-800"
                    : current
                  : idle,
              )}
            >
              <Icon aria-hidden size={16} className="shrink-0" />
              <span className="min-w-0 flex-1 truncate">{section.label}</span>
              <ChevronRight
                aria-hidden
                size={14}
                className={cn(
                  "shrink-0 transition-transform duration-150 motion-reduce:transition-none",
                  open && "rotate-90",
                )}
              />
            </button>
            <ul
              id={list}
              hidden={!open}
              className="grid gap-0.5 pb-1 motion-safe:animate-[nav-open_150ms_ease-out]"
            >
              {section.items.map((item) => (
                <li key={item.href}>
                  <Item
                    item={item}
                    pathname={pathname}
                    nested
                    onNavigate={onNavigate}
                  />
                </li>
              ))}
            </ul>
          </div>
        );
      })}
    </nav>
  );
}
