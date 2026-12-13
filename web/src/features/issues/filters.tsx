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

type Choices = {
  labels: Label[];
  milestones: string[];
  people: string[];
};

const PRESENCE_TEXT: Record<string, string> = { None: "None", Any: "Any" };

/**
 * The issue list filter bar: search, a filter panel (author, assignee,
 * labels, milestone, confidentiality), removable filter tokens and sorting.
 * Every change resets pagination and is reported through `onChange`.
 */
export function FilterBar({
  filters,
  onChange,
  choices,
}: {
  filters: IssueFilters;
  onChange: (filters: IssueFilters) => void;
  choices: Choices;
}) {
  const [search, setSearch] = useState(filters.search ?? "");
  const [open, setOpen] = useState(false);
  const [synced, setSynced] = useState(filters.search);
  if (synced !== filters.search) {
    // The address bar changed (back/forward): show its search text.
    setSynced(filters.search);
    setSearch(filters.search ?? "");
  }
  const panel = useId();
  const change = (next: Partial<IssueFilters>) => {
    onChange({ ...filters, ...next, cursor: undefined });
  };
  const tokens: {
    key: string;
    label: ReactNode;
    text: string;
    clear: () => void;
  }[] = [];
  if (filters.author)
    tokens.push({
      key: "author",
      text: "Author: @" + filters.author,
      label: <>@{filters.author}</>,
      clear: () => {
        change({ author: undefined });
      },
    });
  if (filters.assignee)
    tokens.push({
      key: "assignee",
      text:
        "Assignee: " +
        (PRESENCE_TEXT[filters.assignee] ?? "@" + filters.assignee),
      label: PRESENCE_TEXT[filters.assignee] ?? "@" + filters.assignee,
      clear: () => {
        change({ assignee: undefined });
      },
    });
  for (const name of filters.labels) {
    const label = choices.labels.find((l) => l.name === name);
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
    <div className="grid min-w-0 gap-3">
      <div className="flex min-w-0 flex-wrap items-center gap-2">
        <form
          role="search"
          aria-label="Issues"
          className="relative min-w-48 flex-1"
          onSubmit={(event) => {
            event.preventDefault();
            change({ search: search.trim() || undefined });
          }}
        >
          <Search
            size={16}
            aria-hidden
            className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted"
          />
          <Input
            type="search"
            aria-label="Search issues"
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
          aria-controls={panel}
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
        <label className="flex items-center gap-2">
          <span className="sr-only sm:not-sr-only sm:text-muted">Sort by</span>
          <Select
            aria-label="Sort by"
            value={filters.sort}
            className="w-auto"
            onChange={(event) => {
              change({ sort: event.target.value as Sort });
            }}
          >
            {Object.entries(SORTS).map(([value, sort]) => (
              <option key={value} value={value}>
                {sort.label}
              </option>
            ))}
          </Select>
        </label>
      </div>
      {open && (
        <div id={panel}>
          <FilterPanel
            filters={filters}
            choices={choices}
            onApply={(next) => {
              setOpen(false);
              change(next);
            }}
            onCancel={() => {
              setOpen(false);
            }}
          />
        </div>
      )}
      {(tokens.length > 0 || filters.search) && (
        <ul
          aria-label="Active filters"
          className="flex flex-wrap items-center gap-2"
        >
          {filters.search && (
            <Token
              name="Search"
              text={"Search: " + filters.search}
              onClear={() => {
                setSearch("");
                change({ search: undefined });
              }}
            >
              “{filters.search}”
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
          {hasFilters(filters) && (
            <li>
              <button
                type="button"
                className="cursor-pointer rounded-md px-2 py-1 text-sm font-medium text-accent hover:underline"
                onClick={() => {
                  setSearch("");
                  onChange({
                    state: filters.state,
                    sort: filters.sort,
                    labels: [],
                  });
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

function Token({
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
  const people = useId();
  const clean = (value: string) => value.trim().replace(/^@/, "") || undefined;
  return (
    <form
      aria-label="Filter issues"
      className="grid gap-4 rounded-xl border border-line bg-panel p-4 shadow-xs"
      onSubmit={(event) => {
        event.preventDefault();
        onApply({
          author: clean(author),
          assignee: clean(assignee),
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
      <datalist id={people}>
        {choices.people.map((name) => (
          <option key={name} value={name} />
        ))}
      </datalist>
      <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-4">
        <label className="grid gap-1.5">
          <span className="font-medium">Author</span>
          <Input
            value={author}
            list={people}
            placeholder="Username"
            autoComplete="off"
            spellCheck={false}
            maxLength={64}
            onChange={(event) => {
              setAuthor(event.target.value);
            }}
          />
        </label>
        <label className="grid gap-1.5">
          <span className="font-medium">Assignee</span>
          <Select
            value={assignee === "None" || assignee === "Any" ? assignee : ""}
            onChange={(event) => {
              setAssignee(event.target.value);
            }}
          >
            <option value="">Anyone or no one</option>
            <option value="Any">Any assignee</option>
            <option value="None">No assignee</option>
          </Select>
        </label>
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
      {assignee !== "None" && assignee !== "Any" && (
        <label className="grid gap-1.5 sm:max-w-sm">
          <span className="font-medium">Assignee username</span>
          <Input
            value={assignee}
            list={people}
            placeholder="Username"
            autoComplete="off"
            spellCheck={false}
            maxLength={64}
            onChange={(event) => {
              setAssignee(event.target.value);
            }}
          />
        </label>
      )}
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
