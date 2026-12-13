"use client";
import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { Search } from "lucide-react";
import { Input } from "@/components/ui/input";
import { cn } from "@/lib/utils";
import { LabelChip } from "./components";
import {
  labelScope,
  toggleLabel,
  type Label,
  type Milestone,
  type Project,
} from "./model";
import { useAssignable, type Candidate } from "./queries";

/**
 * A titled block whose "Edit" button opens an inline editor, like the GitLab
 * issue sidebar. Escape closes the editor and returns focus to the button.
 */
export function Editable({
  title,
  canEdit,
  children,
  editor,
  className,
}: {
  title: string;
  canEdit: boolean;
  children: ReactNode;
  editor: (close: () => void) => ReactNode;
  className?: string;
}) {
  const [open, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const panel = useId();
  function close() {
    setOpen(false);
    button.current?.focus();
  }
  return (
    <section
      aria-label={title}
      className={cn("grid min-w-0 gap-2", className)}
      onKeyDown={(event) => {
        if (open && event.key === "Escape") {
          event.stopPropagation();
          close();
        }
      }}
    >
      <div className="flex items-center justify-between gap-2">
        <h2 className="font-semibold">{title}</h2>
        {canEdit && (
          <button
            ref={button}
            type="button"
            aria-expanded={open}
            aria-controls={panel}
            aria-label={(open ? "Close " : "Edit ") + title.toLowerCase()}
            onClick={() => {
              setOpen(!open);
            }}
            className="cursor-pointer rounded-md px-2 py-1 text-xs font-medium text-accent hover:bg-zinc-100 dark:hover:bg-zinc-800"
          >
            {open ? "Done" : "Edit"}
          </button>
        )}
      </div>
      {open && (
        <div
          id={panel}
          className="rounded-lg border border-line bg-panel p-2 shadow-sm"
        >
          {editor(close)}
        </div>
      )}
      <div className="min-w-0 text-sm">{children}</div>
    </section>
  );
}

type Option = { key: string; text: string; node: ReactNode; checked: boolean };

/** A searchable list of checkboxes (or radios when `single`). */
export function OptionList({
  label,
  options,
  onToggle,
  single = false,
  empty = "No matches",
  footer,
  autoFocus = true,
  onSearch,
}: {
  label: string;
  options: Option[];
  onToggle: (key: string) => void;
  single?: boolean;
  empty?: string;
  footer?: ReactNode;
  autoFocus?: boolean;
  /** Called with each new search term, e.g. to search the server. */
  onSearch?: (term: string) => void;
}) {
  const [search, setSearch] = useState("");
  const name = useId();
  const term = search.trim().toLowerCase();
  const shown = options.filter((o) => o.text.toLowerCase().includes(term));
  return (
    <fieldset className="grid min-w-0 gap-2">
      <legend className="sr-only">{label}</legend>
      <div className="relative">
        <Search
          size={14}
          aria-hidden
          className="pointer-events-none absolute top-1/2 left-2.5 -translate-y-1/2 text-muted"
        />
        <Input
          type="search"
          autoFocus={autoFocus}
          aria-label={"Search " + label.toLowerCase()}
          placeholder="Search"
          value={search}
          onChange={(event) => {
            setSearch(event.target.value);
            onSearch?.(event.target.value.trim());
          }}
          onKeyDown={(event) => {
            // Pickers can sit inside a form; Enter only filters.
            if (event.key === "Enter") event.preventDefault();
          }}
          className="h-9 pl-8"
        />
      </div>
      <ul className="grid max-h-64 gap-0.5 overflow-y-auto">
        {shown.map((option) => (
          <li key={option.key}>
            <label className="flex min-h-9 cursor-pointer items-center gap-2.5 rounded-md px-2 py-1 hover:bg-zinc-100 dark:hover:bg-zinc-800">
              <input
                type={single ? "radio" : "checkbox"}
                name={single ? name : undefined}
                checked={option.checked}
                onChange={() => {
                  onToggle(option.key);
                }}
                className="size-4 shrink-0 accent-indigo-600"
              />
              <span className="min-w-0 flex-1">{option.node}</span>
            </label>
          </li>
        ))}
        {!shown.length && <li className="px-2 py-2 text-muted">{empty}</li>}
      </ul>
      {footer}
    </fieldset>
  );
}

/**
 * Echoes a selection locally so a toggle shows at once, and follows `value`
 * whenever it changes from outside (a saved or rolled-back server state).
 */
function useEcho<T extends string | number>(value: T[]) {
  const [seen, setSeen] = useState(value);
  const [local, setLocal] = useState(value);
  if (seen.join("\n") !== value.join("\n")) {
    setSeen(value);
    setLocal(value);
  }
  return [local, setLocal] as const;
}

export function LabelPicker({
  labels,
  selected,
  onChange,
  autoFocus,
}: {
  labels: Label[];
  selected: string[];
  onChange: (names: string[]) => void;
  autoFocus?: boolean;
}) {
  const scoped = labels.some((label) => labelScope(label.name));
  const [current, setCurrent] = useEcho(selected);
  return (
    <OptionList
      label="Labels"
      autoFocus={autoFocus}
      empty={labels.length ? "No matching labels" : "No labels yet"}
      options={labels.map((label) => ({
        key: label.name,
        text: label.name + " " + label.description,
        checked: current.includes(label.name),
        node: (
          <span className="grid min-w-0 justify-items-start gap-0.5">
            <LabelChip label={label} />
            {label.description && (
              <span className="text-xs text-muted wrap-anywhere">
                {label.description}
              </span>
            )}
          </span>
        ),
      }))}
      onToggle={(name) => {
        const next = toggleLabel(current, name);
        setCurrent(next);
        onChange(next);
      }}
      footer={
        scoped && (
          <p className="px-2 text-xs text-muted">
            Scoped labels (<code>scope::value</code>) are exclusive: choosing
            one replaces any other label with the same scope.
          </p>
        )
      }
    />
  );
}

/** Assignees or reviewers: up to 20 people, searched on the server too. */
export function AssigneePicker({
  project,
  candidates,
  selected,
  onChange,
  label = "Assignees",
}: {
  project: Project;
  candidates: Candidate[];
  selected: number[];
  onChange: (ids: number[]) => void;
  label?: string;
}) {
  const [current, setCurrent] = useEcho(selected);
  const [term, setTerm] = useState("");
  const [search, setSearch] = useState("");
  useEffect(() => {
    const timer = setTimeout(() => {
      setSearch(term);
    }, 250);
    return () => {
      clearTimeout(timer);
    };
  }, [term]);
  const found = useAssignable(project, !!search, search);
  const people = new Map<number, Candidate>();
  for (const person of [...candidates, ...(search ? (found.data ?? []) : [])])
    people.set(person.id, person);
  return (
    <OptionList
      label={label}
      onSearch={setTerm}
      empty={
        found.isFetching
          ? "Searching…"
          : people.size
            ? "No matching members"
            : "No members found"
      }
      options={[...people.values()].map((person) => ({
        key: String(person.id),
        text: person.username + " " + person.name,
        checked: current.includes(person.id),
        node: (
          <span className="grid min-w-0">
            <span className="wrap-anywhere">{person.name}</span>
            <span className="text-xs text-muted wrap-anywhere">
              @{person.username}
            </span>
          </span>
        ),
      }))}
      onToggle={(key) => {
        const id = Number(key);
        const next = current.includes(id)
          ? current.filter((other) => other !== id)
          : [...current, id].slice(0, 20);
        setCurrent(next);
        onChange(next);
      }}
    />
  );
}

export function MilestonePicker({
  milestones,
  selected,
  onChange,
}: {
  milestones: Pick<Milestone, "id" | "title" | "group_id">[];
  selected: number | undefined;
  onChange: (id: number | undefined) => void;
}) {
  return (
    <OptionList
      label="Milestone"
      single
      empty="No open milestones"
      options={[
        {
          key: "0",
          text: "No milestone",
          checked: selected === undefined,
          node: <span className="text-muted">No milestone</span>,
        },
        ...milestones.map((milestone) => ({
          key: String(milestone.id),
          text: milestone.title,
          checked: selected === milestone.id,
          node: (
            <span className="wrap-anywhere">
              {milestone.title}
              {milestone.group_id != null && (
                <span className="ml-2 text-xs text-muted">Group</span>
              )}
            </span>
          ),
        })),
      ]}
      onToggle={(key) => {
        onChange(key === "0" ? undefined : Number(key));
      }}
    />
  );
}
