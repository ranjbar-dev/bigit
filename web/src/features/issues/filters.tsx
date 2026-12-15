"use client";
import { useId, useState, type ReactNode } from "react";
import { Filter, Search, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { LabelChip } from "./components";
import {
  hasFilters,
  SORTS,
  type IssueFilters,
  type Label,
  type Sort,
} from "./model";
import { LabelPicker } from "./pickers";
import {
  UserPicker,
  type PickerUser,
  type UserSource,
} from "@/features/users/user-picker";

/** Where the author and assignee filters find people. */
export type People = { source: UserSource; pinMe?: boolean };

type Choices = {
  labels: Label[];
  milestones: string[];
  people: People;
};

/** "Any"/"None" choices of a person filter, stored as `None`/`Any`. */
export function presenceChoices(noun: string): PickerUser[] {
  return [
    { id: -1, username: "Any", name: "Any " + noun, special: true },
    { id: -2, username: "None", name: "No " + noun, special: true },
  ];
}

/**
 * A filter on one person (author, assignee or reviewer): the shared user
 * picker over the project's or group's members. `value` is the username in
 * the address bar (or `None`/`Any` among `specials`).
 */
export function PersonFilter({
  label,
  value,
  onChange,
  people,
  specials = [],
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  people: People;
  specials?: PickerUser[];
}) {
  const id = useId();
  const special = specials.find((choice) => choice.username === value);
  const chosen: PickerUser[] = special
    ? [special]
    : value
      ? [{ id: 0, username: value, name: value }]
      : [];
  return (
    <div className="grid min-w-0 content-start gap-1.5">
      <label htmlFor={id} className="font-medium">
        {label}
      </label>
      <UserPicker
        id={id}
        label={label}
        source={people.source}
        pinMe={people.pinMe}
        specials={specials}
        value={chosen}
        onChange={(users) => {
          onChange(users.at(0)?.username ?? "");
        }}
      />
    </div>
  );
}

const PRESENCE_TEXT: Record<string, string> = { None: "None", Any: "Any" };

/** A removable filter chip in the "Active filters" list. */
export type FilterToken = {
  key: string;
  label: ReactNode;
  text: string;
  clear: () => void;
};

/**
 * The list filter bar shared by issues and merge requests: a search box, a
 * "Filters" button that opens `panel`, the sort menu and removable tokens.
 */
export function FilterShell<S extends string>({
  noun,
  search: current,
  onSearch,
  sort,
  sorts,
  onSort,
  tokens,
  filtered,
  onClearAll,
  panel,
}: {
  /** Plural noun for labels, e.g. "issues". */
  noun: string;
  search?: string;
  onSearch: (search: string | undefined) => void;
  sort: S;
  /** Without `sorts` the list has no sort menu (issue boards). */
  sorts?: Record<S, { label: string }>;
  onSort: (sort: S) => void;
  tokens: FilterToken[];
  filtered: boolean;
  onClearAll: () => void;
  panel: (close: () => void) => ReactNode;
}) {
  const [search, setSearch] = useState(current ?? "");
  const [open, setOpen] = useState(false);
  const [synced, setSynced] = useState(current);
  if (synced !== current) {
    // The address bar changed (back/forward): show its search text.
    setSynced(current);
    setSearch(current ?? "");
  }
  const id = useId();
  const close = () => {
    setOpen(false);
  };
  return (
    <div className="grid min-w-0 gap-3">
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        <form
          role="search"
          aria-label={noun.charAt(0).toUpperCase() + noun.slice(1)}
          className="relative min-w-48 flex-1"
          onSubmit={(event) => {
            event.preventDefault();
            onSearch(search.trim() || undefined);
          }}
        >
          <Search
            size={16}
            aria-hidden
            className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted"
          />
          <Input
            type="search"
            aria-label={"Search " + noun}
            placeholder="Search or filter results…"
            value={search}
            maxLength={255}
            onChange={(event) => {
              setSearch(event.target.value);
            }}
            className="pl-9"
          />
        </form>
        <Button
          type="button"
          variant="outline"
          aria-expanded={open}
          aria-controls={id}
          onClick={() => {
            setOpen(!open);
          }}
        >
          <Filter />
          Filters
          {tokens.length > 0 && (
            <span className="rounded-full bg-indigo-600 px-1.5 text-xs text-white">
              {tokens.length}
            </span>
          )}
        </Button>
        {sorts && (
          <label className="flex items-center gap-2">
            <span className="sr-only sm:not-sr-only sm:text-muted">
              Sort by
            </span>
            <Select
              aria-label="Sort by"
              value={sort}
              className="w-auto"
              onChange={(event) => {
                const next = Object.keys(sorts).find(
                  (key) => key === event.target.value,
                );
                if (next) onSort(next as S);
              }}
            >
              {(Object.entries(sorts) as [S, { label: string }][]).map(
                ([value, option]) => (
                  <option key={value} value={value}>
                    {option.label}
                  </option>
                ),
              )}
            </Select>
          </label>
        )}
      </div>
      {open && <div id={id}>{panel(close)}</div>}
      {(tokens.length > 0 || current) && (
        <ul
          aria-label="Active filters"
          className="flex flex-wrap items-center gap-2"
        >
          {current && (
            <Token
              name="Search"
              text={"Search: " + current}
              onClear={() => {
                setSearch("");
                onSearch(undefined);
              }}
            >
              “{current}”
            </Token>
          )}
          {tokens.map((token) => (
            <Token
              key={token.key}
              name={token.key.split(":")[0]}
              text={token.text}
              onClear={token.clear}
            >
              {token.label}
            </Token>
          ))}
          {filtered && (
            <li>
              <button
                type="button"
                className="cursor-pointer rounded-md px-2 py-1 text-sm font-medium text-accent hover:underline"
                onClick={() => {
                  setSearch("");
                  onClearAll();
                }}
              >
                Clear all
              </button>
            </li>
          )}
        </ul>
      )}
    </div>
  );
}

/** Tokens for the filters issues and merge requests share. */
export function commonTokens(
  filters: Pick<IssueFilters, "author" | "labels" | "milestone">,
  labels: Label[],
  change: (next: Partial<IssueFilters>) => void,
) {
  const tokens: FilterToken[] = [];
  if (filters.author)
    tokens.push({
      key: "author",
      text: "Author: @" + filters.author,
      label: <>@{filters.author}</>,
      clear: () => {
        change({ author: undefined });
      },
    });
  for (const name of filters.labels) {
    const label = labels.find((l) => l.name === name);
    tokens.push({
      key: "label:" + name,
      text: "Label: " + name,
      label:
        label && !PRESENCE_TEXT[name] ? (
          <LabelChip label={label} />
        ) : (
          (PRESENCE_TEXT[name] ?? name)
        ),
      clear: () => {
        change({ labels: filters.labels.filter((other) => other !== name) });
      },
    });
  }
  if (filters.milestone)
    tokens.push({
      key: "milestone",
      text: "Milestone: " + filters.milestone,
      label: PRESENCE_TEXT[filters.milestone] ?? filters.milestone,
      clear: () => {
        change({ milestone: undefined });
      },
    });
  return tokens;
}

/**
 * The issue list filter bar: search, a filter panel (author, assignee,
 * labels, milestone, confidentiality), removable filter tokens and sorting.
 * Every change resets pagination and is reported through `onChange`.
 */
export function FilterBar({
  filters,
  onChange,
  choices,
  sortable = true,
}: {
  filters: IssueFilters;
  onChange: (filters: IssueFilters) => void;
  choices: Choices;
  sortable?: boolean;
}) {
  const change = (next: Partial<IssueFilters>) => {
    onChange({ ...filters, ...next, cursor: undefined });
  };
  const tokens = commonTokens(filters, choices.labels, change);
  if (filters.assignee)
    tokens.splice(1, 0, {
      key: "assignee",
      text:
        "Assignee: " +
        (PRESENCE_TEXT[filters.assignee] ?? "@" + filters.assignee),
      label: PRESENCE_TEXT[filters.assignee] ?? "@" + filters.assignee,
      clear: () => {
        change({ assignee: undefined });
      },
    });
  if (filters.confidential !== undefined)
    tokens.push({
      key: "confidential",
      text: "Confidential: " + (filters.confidential ? "Yes" : "No"),
      label: filters.confidential ? "Yes" : "No",
      clear: () => {
        change({ confidential: undefined });
      },
    });
  return (
    <FilterShell
      noun="issues"
      search={filters.search}
      onSearch={(search) => {
        change({ search });
      }}
      sort={filters.sort}
      sorts={sortable ? SORTS : undefined}
      onSort={(sort: Sort) => {
        change({ sort });
      }}
      tokens={tokens}
      filtered={hasFilters(filters)}
      onClearAll={() => {
        onChange({ state: filters.state, sort: filters.sort, labels: [] });
      }}
      panel={(close) => (
        <FilterPanel
          filters={filters}
          choices={choices}
          onApply={(next) => {
            close();
            change(next);
          }}
          onCancel={close}
        />
      )}
    />
  );
}

export function Token({
  name,
  text,
  onClear,
  children,
}: {
  name: string;
  text: string;
  onClear: () => void;
  children: ReactNode;
}) {
  return (
    <li className="flex max-w-full min-w-0 items-center overflow-hidden rounded-lg border border-line bg-panel text-sm">
      <span className="border-r border-line bg-zinc-100 px-2 py-1 text-xs font-medium capitalize dark:bg-zinc-800">
        {name}
      </span>
      <span className="flex min-w-0 items-center px-2 py-1 wrap-anywhere">
        {children}
      </span>
      <button
        type="button"
        aria-label={"Remove filter " + text}
        onClick={onClear}
        className="grid size-7 shrink-0 cursor-pointer place-items-center text-muted hover:bg-zinc-100 hover:text-zinc-950 dark:hover:bg-zinc-800 dark:hover:text-zinc-50"
      >
        <X size={14} />
      </button>
    </li>
  );
}

function FilterPanel({
  filters,
  choices,
  onApply,
  onCancel,
}: {
  filters: IssueFilters;
  choices: Choices;
  onApply: (next: Partial<IssueFilters>) => void;
  onCancel: () => void;
}) {
  const [author, setAuthor] = useState(filters.author ?? "");
  const [assignee, setAssignee] = useState(filters.assignee ?? "");
  const presence = filters.labels.find((l) => l === "None" || l === "Any");
  const [labelMode, setLabelMode] = useState(presence ?? "");
  const [labels, setLabels] = useState(presence ? [] : filters.labels);
  const [milestone, setMilestone] = useState(filters.milestone ?? "");
  const [confidential, setConfidential] = useState(
    filters.confidential === undefined
      ? ""
      : filters.confidential
        ? "yes"
        : "no",
  );
  return (
    <form
      aria-label="Filter issues"
      className="grid gap-4 rounded-xl border border-line bg-panel p-4 shadow-xs"
      onSubmit={(event) => {
        event.preventDefault();
        onApply({
          author: author || undefined,
          assignee: assignee || undefined,
          labels: labelMode ? [labelMode] : labels,
          milestone: milestone || undefined,
          confidential:
            confidential === "yes"
              ? true
              : confidential === "no"
                ? false
                : undefined,
        });
      }}
    >
      <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <PersonFilter
          label="Author"
          value={author}
          onChange={setAuthor}
          people={choices.people}
        />
        <PersonFilter
          label="Assignee"
          value={assignee}
          onChange={setAssignee}
          people={choices.people}
          specials={presenceChoices("assignee")}
        />
        <label className="grid gap-1.5">
          <span className="font-medium">Milestone</span>
          <Select
            value={milestone}
            onChange={(event) => {
              setMilestone(event.target.value);
            }}
          >
            <option value="">Any or none</option>
            <option value="Any">Any milestone</option>
            <option value="None">No milestone</option>
            {choices.milestones.map((title) => (
              <option key={title} value={title}>
                {title}
              </option>
            ))}
          </Select>
        </label>
        <label className="grid gap-1.5">
          <span className="font-medium">Confidentiality</span>
          <Select
            value={confidential}
            onChange={(event) => {
              setConfidential(event.target.value);
            }}
          >
            <option value="">All issues</option>
            <option value="yes">Confidential</option>
            <option value="no">Not confidential</option>
          </Select>
        </label>
      </div>
      <div className="grid gap-2">
        <label className="grid gap-1.5 sm:max-w-sm">
          <span className="font-medium">Labels</span>
          <Select
            value={labelMode}
            onChange={(event) => {
              setLabelMode(event.target.value);
            }}
          >
            <option value="">Issues with all the selected labels</option>
            <option value="Any">Issues with any label</option>
            <option value="None">Issues without labels</option>
          </Select>
        </label>
        {!labelMode && (
          <div className="rounded-lg border border-line p-2 sm:max-w-md">
            <LabelPicker
              labels={choices.labels}
              selected={labels}
              onChange={setLabels}
              autoFocus={false}
            />
          </div>
        )}
      </div>
      <div className="flex flex-wrap gap-2">
        <Button type="submit">Apply filters</Button>
        <Button type="button" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </form>
  );
}
