"use client";
import {
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { Check, Search, X } from "lucide-react";
import { Input } from "@/components/ui/input";
import { useAccount } from "@/features/auth/account";
import { UserAvatar } from "@/features/profile/avatar";
import { describeFailure } from "@/features/shared/form";
import { cn } from "@/lib/utils";
import { useUserCandidates, type PickerUser, type UserSource } from "./queries";

export type { PickerUser, UserSource } from "./queries";

const ROLES: Record<number, string> = {
  10: "Guest",
  20: "Reporter",
  30: "Developer",
  40: "Maintainer",
  50: "Owner",
};

const same = (a: PickerUser, b: PickerUser) =>
  !a.special === !b.special &&
  a.username.toLowerCase() === b.username.toLowerCase();

/** Debounce typing before asking the server (250 ms, like the old pickers). */
function useDebounced(value: string, delay = 250) {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => {
      setDebounced(value);
    }, delay);
    return () => {
      clearTimeout(timer);
    };
  }, [value, delay]);
  return debounced;
}

/**
 * The searchable user picker used wherever a person is chosen: members,
 * assignees, reviewers and the author/assignee/reviewer filters
 * (docs/FRONTEND.md, "User picker").
 *
 * An ARIA 1.2 combobox: the search field is the trigger and owns a listbox
 * through `aria-activedescendant`. The list of candidates shows as soon as
 * the field is focused, before anything is typed; typing narrows it on the
 * server. Selected people (and `specials` such as "Any assignee") come first,
 * then the signed-in user when `pinMe`, then everyone else by username, 20 at
 * a time ("Load more" or scrolling to the end). The popup is not portalled, so
 * it stays inside the trigger's landmark.
 *
 * `inline` keeps the list open in the page flow (for sidebar editors, which
 * are popups already). In single mode choosing someone closes the list and
 * shows them as a chip with a clear button; in `multiple` mode the list stays
 * open and selected rows are checked.
 */
export function UserPicker({
  id,
  "aria-describedby": describedBy,
  label,
  source,
  value,
  onChange,
  multiple = false,
  max,
  specials = [],
  pinMe = false,
  disabledReason,
  inline = false,
  autoFocus = false,
  name,
  placeholder = "Search by name or username",
  className,
}: {
  /** Set by `Field`: its `<label>` names the search field. */
  id?: string;
  "aria-describedby"?: string;
  /** What is being picked, e.g. "Assignees"; names the field without `id`. */
  label: string;
  source: UserSource;
  value: PickerUser[];
  onChange: (value: PickerUser[]) => void;
  multiple?: boolean;
  /** At most this many people in `multiple` mode. */
  max?: number;
  /** Choices that are not people, listed first (e.g. "No assignee"). */
  specials?: PickerUser[];
  /** List the signed-in user right after the selection. */
  pinMe?: boolean;
  /** Why someone cannot be chosen here; such rows show disabled. */
  disabledReason?: (user: PickerUser) => string | undefined;
  inline?: boolean;
  autoFocus?: boolean;
  /** A hidden form field with the selected user IDs (comma-separated). */
  name?: string;
  placeholder?: string;
  className?: string;
}) {
  const generated = useId();
  const inputId = id ?? generated + "-input";
  const listId = generated + "-list";
  const statusId = generated + "-status";
  const [term, setTerm] = useState("");
  const [open, setOpen] = useState(inline);
  const [active, setActive] = useState(0);
  const wrapper = useRef<HTMLDivElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const cleaned = term.trim().replace(/^@/, "");
  const search = useDebounced(
    source.kind === "instance" ? cleaned.slice(0, 64) : cleaned.slice(0, 255),
  );
  const shown = open || inline;
  const query = useUserCandidates(source, search, shown);
  const account = useAccount(pinMe);
  const me: PickerUser | undefined =
    pinMe && account.data
      ? {
          id: account.data.id,
          username: account.data.username,
          name: account.data.name,
          avatar_path: account.data.avatar_path,
        }
      : undefined;

  const lower = cleaned.toLowerCase();
  const matches = (user: PickerUser) =>
    !lower ||
    user.username.toLowerCase().includes(lower) ||
    user.name.toLowerCase().includes(lower);
  const items: PickerUser[] = [];
  const add = (user: PickerUser) => {
    if (!items.some((other) => same(other, user))) items.push(user);
  };
  for (const user of specials) if (matches(user)) add(user);
  for (const user of value) if (!user.special && matches(user)) add(user);
  if (me && matches(me)) add(me);
  const server = query.data?.pages.flatMap((page) => page.items) ?? [];
  for (const user of server) {
    // Fill in what the server knows about a pinned person (role, avatar).
    const at = items.findIndex((other) => same(other, user));
    if (at >= 0) items[at] = { ...items[at], ...user };
    else add(user);
  }

  const isSelected = (user: PickerUser) =>
    value.some((other) => same(other, user));
  const full = multiple && max !== undefined && value.length >= max;
  const reason = (user: PickerUser) => {
    if (user.special) return undefined;
    const own = disabledReason?.(user);
    if (own) return own;
    if (full && !isSelected(user))
      return "Limit of " + String(max) + " reached";
    return undefined;
  };
  const current = Math.min(active, Math.max(items.length - 1, 0));
  const expanded = shown && items.length > 0;

  useEffect(() => {
    if (!expanded) return;
    const row = list.current?.querySelector<HTMLElement>(
      '[data-index="' + String(current) + '"]',
    );
    // Not every environment lays out (and scrolls) elements.
    if (row && "scrollIntoView" in row)
      row.scrollIntoView({ block: "nearest" });
  }, [current, expanded]);

  function choose(user: PickerUser) {
    // A disabled row can still be removed from the selection.
    if (reason(user) && !(multiple && isSelected(user))) return;
    if (multiple && !user.special) {
      const next = isSelected(user)
        ? value.filter((other) => !same(other, user))
        : [...value.filter((other) => !other.special), user];
      onChange(next);
      return;
    }
    onChange([user]);
    setTerm("");
    setActive(0);
    if (!inline) setOpen(false);
  }

  function more() {
    if (query.hasNextPage && !query.isFetchingNextPage)
      void query.fetchNextPage();
  }

  function keyDown(event: KeyboardEvent<HTMLInputElement>) {
    switch (event.key) {
      case "ArrowDown":
        event.preventDefault();
        if (!shown) {
          setOpen(true);
          return;
        }
        if (current >= items.length - 1) more();
        setActive(Math.min(current + 1, Math.max(items.length - 1, 0)));
        return;
      case "ArrowUp":
        event.preventDefault();
        if (!shown) {
          setOpen(true);
          return;
        }
        setActive(Math.max(current - 1, 0));
        return;
      case "PageDown":
        if (!expanded) return;
        event.preventDefault();
        if (current + 10 >= items.length - 1) more();
        setActive(Math.min(current + 10, items.length - 1));
        return;
      case "PageUp":
        if (!expanded) return;
        event.preventDefault();
        setActive(Math.max(current - 10, 0));
        return;
      case "Enter": {
        // The picker can sit inside a form: Enter chooses, never submits.
        event.preventDefault();
        const user = expanded ? items[current] : undefined;
        if (user) choose(user);
        else if (!shown) setOpen(true);
        return;
      }
      case "Escape":
        if (!inline && open) {
          event.preventDefault();
          event.stopPropagation();
          setOpen(false);
          return;
        }
        if (term) {
          event.preventDefault();
          event.stopPropagation();
          setTerm("");
        }
        return;
      case "Tab":
        if (!inline) setOpen(false);
        return;
    }
  }

  const single = !multiple ? value.at(0) : undefined;
  const chips = !inline && (multiple ? value : single ? [single] : []);
  const description =
    [describedBy, shown ? statusId : undefined].filter(Boolean).join(" ") ||
    undefined;
  let status: ReactNode = null;
  if (shown) {
    if (query.isError)
      status = (
        <span className="flex flex-wrap items-center gap-2">
          <span>Could not load users: {describeFailure(query.error)}</span>
          <button
            type="button"
            onClick={() => {
              void query.refetch();
            }}
            className="cursor-pointer font-medium text-accent hover:underline"
          >
            Retry
          </button>
        </span>
      );
    else if (query.isPending && !items.length) status = "Loading users…";
    else if (!items.length)
      status = lower ? "No matching users" : "No users to choose from";
    else if (query.isFetching && !query.isFetchingNextPage)
      status = <span className="sr-only">Searching…</span>;
  }

  const popup = (
    <div
      className={cn(
        "grid min-w-0 gap-1",
        inline
          ? "mt-1"
          : "absolute top-full right-0 left-0 z-30 mt-1 rounded-lg border border-line bg-panel p-1 text-zinc-950 shadow-lg dark:text-zinc-50",
      )}
    >
      {expanded && (
        <ul
          ref={list}
          id={listId}
          role="listbox"
          aria-label={label}
          aria-multiselectable={multiple || undefined}
          onScroll={(event) => {
            const element = event.currentTarget;
            if (
              element.scrollTop + element.clientHeight >=
              element.scrollHeight - 48
            )
              more();
          }}
          className="grid max-h-72 min-w-0 gap-0.5 overflow-y-auto"
        >
          {items.map((user, index) => {
            const disabled = reason(user);
            const selected = isSelected(user);
            const isMe = !!me && same(me, user);
            return (
              <li
                key={user.special ? "special:" + user.username : user.username}
                id={listId + "-" + String(index)}
                data-index={index}
                role="option"
                aria-selected={selected}
                aria-disabled={disabled ? true : undefined}
                onMouseDown={(event) => {
                  // Keep focus in the search field.
                  event.preventDefault();
                }}
                onMouseMove={() => {
                  if (index !== current) setActive(index);
                }}
                onClick={() => {
                  setActive(index);
                  choose(user);
                }}
                className={cn(
                  "flex min-h-10 min-w-0 cursor-pointer items-center gap-2.5 rounded-md px-2 py-1",
                  index === current && "bg-zinc-100 dark:bg-zinc-800",
                  disabled && "cursor-not-allowed opacity-60",
                )}
              >
                {multiple && (
                  <Check
                    size={16}
                    aria-hidden
                    className={cn(
                      "shrink-0 text-accent",
                      !selected && "invisible",
                    )}
                  />
                )}
                {user.special ? (
                  <span className="min-w-0 flex-1 wrap-anywhere">
                    {user.name}
                  </span>
                ) : (
                  <>
                    <UserAvatar user={user} size={24} />
                    <span className="grid min-w-0 flex-1">
                      <span className="flex min-w-0 flex-wrap items-center gap-x-1.5">
                        <span className="wrap-anywhere">{user.name}</span>
                        {isMe && (
                          <span className="rounded-full bg-indigo-100 px-1.5 text-xs font-medium text-indigo-900 dark:bg-indigo-400/20 dark:text-indigo-200">
                            You
                          </span>
                        )}
                      </span>
                      <span className="text-xs text-muted wrap-anywhere">
                        @{user.username}
                        {disabled && <span>, {disabled}</span>}
                      </span>
                    </span>
                    {user.access_level !== undefined &&
                      ROLES[user.access_level] && (
                        <span className="shrink-0 rounded-full border border-line px-2 text-xs text-muted">
                          {ROLES[user.access_level]}
                        </span>
                      )}
                  </>
                )}
                {!multiple && selected && (
                  <Check
                    size={16}
                    aria-hidden
                    className="shrink-0 text-accent"
                  />
                )}
              </li>
            );
          })}
        </ul>
      )}
      <p
        id={statusId}
        role="status"
        className={cn("px-2 text-sm text-muted", !status && "sr-only")}
      >
        {status}
      </p>
      {shown && query.hasNextPage && (
        <button
          type="button"
          disabled={query.isFetchingNextPage}
          onClick={more}
          className="cursor-pointer rounded-md px-2 py-1.5 text-left text-sm font-medium text-accent hover:bg-zinc-100 disabled:cursor-wait disabled:opacity-60 dark:hover:bg-zinc-800"
        >
          {query.isFetchingNextPage ? "Loading more users…" : "Load more users"}
        </button>
      )}
    </div>
  );

  return (
    <div
      ref={wrapper}
      className={cn("relative grid min-w-0 gap-2", className)}
      onBlur={(event) => {
        if (inline) return;
        const next = event.relatedTarget;
        if (!(next instanceof Node) || !wrapper.current?.contains(next))
          setOpen(false);
      }}
    >
      {chips && chips.length > 0 && (
        <ul
          aria-label={"Selected: " + label}
          className="flex min-w-0 flex-wrap gap-1.5"
        >
          {chips.map((user) => (
            <li
              key={user.username}
              className="flex max-w-full min-w-0 items-center gap-1.5 rounded-full border border-line bg-zinc-50 py-0.5 pr-0.5 pl-1 text-sm dark:bg-zinc-900"
            >
              {!user.special && <UserAvatar user={user} size={20} />}
              <span className="min-w-0 wrap-anywhere">
                {user.special ? user.name : "@" + user.username}
              </span>
              <button
                type="button"
                onClick={() => {
                  onChange(value.filter((other) => !same(other, user)));
                  input.current?.focus();
                }}
                className="grid size-6 shrink-0 cursor-pointer place-items-center rounded-full text-muted hover:bg-zinc-200 hover:text-zinc-950 dark:hover:bg-zinc-700 dark:hover:text-zinc-50"
              >
                <X size={14} aria-hidden />
                <span className="sr-only">
                  Remove {user.special ? user.name : "@" + user.username}
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
      <div className="relative min-w-0">
        <Search
          size={14}
          aria-hidden
          className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-muted"
        />
        <Input
          ref={input}
          id={inputId}
          type="text"
          role="combobox"
          autoComplete="off"
          spellCheck={false}
          autoFocus={autoFocus}
          aria-label={id ? undefined : "Search " + label.toLowerCase()}
          aria-describedby={description}
          aria-autocomplete="list"
          aria-expanded={expanded}
          aria-controls={expanded ? listId : undefined}
          aria-activedescendant={
            expanded ? listId + "-" + String(current) : undefined
          }
          placeholder={placeholder}
          value={term}
          maxLength={255}
          onFocus={() => {
            setOpen(true);
          }}
          onClick={() => {
            setOpen(true);
          }}
          onChange={(event) => {
            setTerm(event.target.value);
            setActive(0);
            setOpen(true);
          }}
          onKeyDown={keyDown}
          className="pl-8"
        />
      </div>
      {name && (
        <input
          type="hidden"
          name={name}
          value={value
            .filter((user) => !user.special)
            .map((user) => String(user.id))
            .join(",")}
        />
      )}
      {shown && popup}
    </div>
  );
}
