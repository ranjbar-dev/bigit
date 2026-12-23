"use client";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import {
  ArrowDownToLine,
  ArrowUpToLine,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Search,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { styleClass, type Segment } from "./ansi";
import {
  enclosingSections,
  sectionDuration,
  visibleLines,
  type LogLine,
  type LogModel,
} from "./log";
import { formatDuration } from "./model";

export const ROW_HEIGHT = 20;
const OVERSCAN = 30;
/** Longer lines show their start and a button that reveals the rest. */
export const LONG_LINE = 4000;

function highlight(text: string, term: string, key: string): ReactNode {
  if (!term) return text;
  const lower = text.toLowerCase();
  const parts: ReactNode[] = [];
  let at = 0;
  for (;;) {
    const found = lower.indexOf(term, at);
    if (found < 0) break;
    if (found > at) parts.push(text.slice(at, found));
    parts.push(
      <mark
        key={key + ":" + String(found)}
        className="rounded-sm bg-amber-300 text-zinc-950"
      >
        {text.slice(found, found + term.length)}
      </mark>,
    );
    at = found + term.length;
  }
  if (!parts.length) return text;
  if (at < text.length) parts.push(text.slice(at));
  return parts;
}

/** Segments as text nodes in styled spans (never HTML). */
export function LogSegments({
  segments,
  term,
  limit,
}: {
  segments: Segment[];
  term: string;
  limit?: number;
}) {
  let budget = limit ?? Infinity;
  const nodes: ReactNode[] = [];
  segments.forEach((segment, index) => {
    if (budget <= 0) return;
    const text =
      segment.text.length > budget
        ? segment.text.slice(0, budget)
        : segment.text;
    budget -= text.length;
    const className = styleClass(segment.style);
    const content = highlight(text, term, String(index));
    nodes.push(
      className ? (
        <span key={index} className={className}>
          {content}
        </span>
      ) : (
        <span key={index}>{content}</span>
      ),
    );
  });
  return nodes;
}

function Row({
  line,
  index,
  model,
  collapsed,
  toggle,
  term,
  current,
  expanded,
  expand,
}: {
  line: LogLine;
  index: number;
  model: LogModel;
  collapsed: boolean;
  toggle: (section: number) => void;
  term: string;
  current: boolean;
  expanded: boolean;
  expand: (index: number) => void;
}) {
  const section =
    line.header === undefined ? undefined : model.sections[line.header];
  const duration = section ? sectionDuration(section) : undefined;
  const long = line.text.length > LONG_LINE && !expanded;
  let depth = 0;
  for (let s = line.section; s !== undefined; s = model.sections[s].parent)
    depth++;
  return (
    <div
      id={"L" + String(line.number)}
      data-line={line.number}
      aria-current={current ? "location" : undefined}
      className={cn(
        "flex h-5 items-center pr-4",
        current && "bg-amber-400/20",
        section && "hover:bg-white/5",
      )}
    >
      <a
        href={"#L" + String(line.number)}
        className="sticky left-0 w-14 shrink-0 bg-zinc-900 pr-3 text-right text-zinc-500 select-none hover:text-zinc-200 hover:underline"
        aria-label={"Line " + String(line.number)}
      >
        {line.number}
      </a>
      <span aria-hidden style={{ width: depth * 12 }} className="shrink-0" />
      {section && line.header !== undefined ? (
        <button
          type="button"
          aria-expanded={!collapsed}
          aria-label={
            (collapsed ? "Expand" : "Collapse") + " section " + section.name
          }
          onClick={() => {
            if (line.header !== undefined) toggle(line.header);
          }}
          className="mr-1 grid size-4 shrink-0 place-items-center rounded text-zinc-400 hover:text-white"
        >
          {collapsed ? <ChevronRight size={14} /> : <ChevronDown size={14} />}
        </button>
      ) : null}
      <span
        className={cn(
          "whitespace-pre",
          section && "cursor-default font-semibold",
        )}
      >
        <LogSegments
          segments={line.segments}
          term={term}
          limit={long ? LONG_LINE : undefined}
        />
      </span>
      {long && (
        <button
          type="button"
          onClick={() => {
            expand(index);
          }}
          className="ml-2 shrink-0 rounded bg-zinc-700 px-1.5 text-xs text-zinc-100 hover:bg-zinc-600"
        >
          Show {String(line.text.length - LONG_LINE)} more characters
        </button>
      )}
      {duration !== undefined && (
        <span className="sticky right-0 ml-auto shrink-0 rounded bg-zinc-700 px-1.5 pl-3 text-xs text-zinc-100">
          {formatDuration(duration)}
        </span>
      )}
    </div>
  );
}

/**
 * The job log: windowed rendering (only the rows in view are in the DOM),
 * collapsible sections, line anchors (`#L12`), in-log search, and a
 * follow mode that keeps the newest output in view while the job runs.
 */
export function LogView({
  model,
  version,
  running,
  height = "min(70dvh, 44rem)",
}: {
  model: LogModel;
  version: number;
  running: boolean;
  height?: string;
}) {
  const scroller = useRef<HTMLDivElement>(null);
  const [collapsed, setCollapsed] = useState<Map<number, boolean>>(
    () => new Map(),
  );
  const [expanded, setExpanded] = useState<Set<number>>(() => new Set());
  const [scrollTop, setScrollTop] = useState(0);
  const [viewport, setViewport] = useState(600);
  const [follow, setFollow] = useState(running);
  const [query, setQuery] = useState("");
  const [match, setMatch] = useState(0);
  const [target, setTarget] = useState<number>();
  const [wanted, setWanted] = useState<number>();

  // `model` is mutable and `model.all` may be the same array after an append:
  // take a new array per `version` so everything derived from it recomputes.
  const lines = useMemo(
    () => (version >= 0 ? model.all.slice() : []),
    [model, version],
  );
  const rows = useMemo(
    () => visibleLines(lines, model.sections, collapsed),
    [lines, model.sections, collapsed],
  );
  const term = query.trim().toLowerCase();
  const matches = useMemo(() => {
    if (term.length < 2) return [];
    const found: number[] = [];
    for (let i = 0; i < lines.length && found.length < 10000; i++)
      if (lines[i].text.toLowerCase().includes(term)) found.push(i);
    return found;
  }, [lines, term]);

  const toggle = useCallback(
    (section: number) => {
      setCollapsed((current) => {
        const next = new Map(current);
        next.set(
          section,
          !(current.get(section) ?? model.sections[section].collapsed),
        );
        return next;
      });
    },
    [model],
  );

  /** Expands the sections around line `index` and scrolls it into view. */
  const reveal = useCallback(
    (index: number) => {
      const open = enclosingSections(lines, model.sections, index);
      if (open.some((s) => collapsed.get(s) ?? model.sections[s].collapsed)) {
        const next = new Map(collapsed);
        open.forEach((s) => next.set(s, false));
        setCollapsed(next);
      }
      setTarget(index);
      setFollow(false);
    },
    [lines, model.sections, collapsed],
  );

  // Scroll to the target row once it is laid out.
  useLayoutEffect(() => {
    if (target === undefined || !scroller.current) return;
    const row = rows.indexOf(target);
    if (row < 0) return;
    const top = row * ROW_HEIGHT;
    const element = scroller.current;
    if (
      top < element.scrollTop ||
      top > element.scrollTop + element.clientHeight - ROW_HEIGHT * 2
    )
      element.scrollTop = Math.max(0, top - element.clientHeight / 3);
  }, [target, rows]);

  // Deep links: `#L<number>`, now and on hash changes (revealed once loaded).
  useEffect(() => {
    function read() {
      const found = /^#L(\d+)$/.exec(location.hash);
      if (!found) return;
      setWanted(Number(found[1]) - 1);
      setFollow(false);
    }
    read();
    window.addEventListener("hashchange", read);
    return () => {
      window.removeEventListener("hashchange", read);
    };
  }, []);
  useEffect(() => {
    if (wanted !== undefined && wanted < lines.length) {
      setWanted(undefined);
      reveal(wanted);
    }
  }, [wanted, lines, reveal]);

  // Follow the end of the log.
  useLayoutEffect(() => {
    if (follow && scroller.current)
      scroller.current.scrollTop = scroller.current.scrollHeight;
  }, [follow, rows]);
  useEffect(() => {
    if (running) return;
    setFollow(false);
  }, [running]);

  useLayoutEffect(() => {
    const element = scroller.current;
    if (!element) return;
    setViewport(element.clientHeight || 600);
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      setViewport(element.clientHeight || 600);
    });
    observer.observe(element);
    return () => {
      observer.disconnect();
    };
  }, []);

  const first = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
  const last = Math.min(
    rows.length,
    Math.ceil((scrollTop + viewport) / ROW_HEIGHT) + OVERSCAN,
  );
  const goto = (next: number) => {
    if (!matches.length) return;
    const wrapped = (next + matches.length) % matches.length;
    setMatch(wrapped);
    reveal(matches[wrapped]);
  };

  return (
    <div className="grid min-w-0 overflow-hidden rounded-xl border border-zinc-800 bg-zinc-900 text-zinc-100">
      <div className="flex flex-wrap items-center gap-2 border-b border-zinc-800 p-2">
        <form
          role="search"
          aria-label="Search the job log"
          className="flex min-w-0 flex-1 items-center gap-1"
          onSubmit={(event) => {
            event.preventDefault();
            goto(match + 1);
          }}
        >
          <label className="relative flex min-w-36 flex-1 items-center sm:max-w-72">
            <Search
              size={14}
              aria-hidden
              className="absolute left-2 text-zinc-400"
            />
            <span className="sr-only">Search job log</span>
            <input
              type="search"
              value={query}
              placeholder="Search job log"
              onChange={(event) => {
                setQuery(event.target.value);
                setMatch(0);
              }}
              onKeyDown={(event) => {
                if (event.key === "Enter" && event.shiftKey) {
                  event.preventDefault();
                  goto(match - 1);
                }
              }}
              className="h-8 w-full min-w-0 rounded-md border border-zinc-700 bg-zinc-950 pr-2 pl-7 text-sm text-zinc-100 placeholder:text-zinc-500"
            />
          </label>
          <span className="min-w-16 text-xs text-zinc-400" aria-live="polite">
            {term.length >= 2
              ? matches.length
                ? String(match + 1) + " of " + String(matches.length)
                : "No results"
              : ""}
          </span>
          <button
            type="button"
            aria-label="Previous match"
            disabled={!matches.length}
            onClick={() => {
              goto(match - 1);
            }}
            className="grid size-8 place-items-center rounded-md hover:bg-zinc-800 disabled:opacity-40"
          >
            <ChevronUp size={16} />
          </button>
          <button
            type="submit"
            aria-label="Next match"
            disabled={!matches.length}
            className="grid size-8 place-items-center rounded-md hover:bg-zinc-800 disabled:opacity-40"
          >
            <ChevronDown size={16} />
          </button>
        </form>
        <div className="flex items-center gap-1">
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="size-8 text-zinc-200 hover:bg-zinc-800 dark:hover:bg-zinc-800"
            aria-label="Scroll to top"
            title="Scroll to top"
            onClick={() => {
              setFollow(false);
              if (scroller.current) scroller.current.scrollTop = 0;
            }}
          >
            <ArrowUpToLine />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="size-8 text-zinc-200 hover:bg-zinc-800 dark:hover:bg-zinc-800"
            aria-label="Scroll to bottom"
            title="Scroll to bottom"
            onClick={() => {
              if (scroller.current)
                scroller.current.scrollTop = scroller.current.scrollHeight;
            }}
          >
            <ArrowDownToLine />
          </Button>
          {running && (
            <button
              type="button"
              aria-pressed={follow}
              onClick={() => {
                setFollow((value) => !value);
              }}
              className={cn(
                "h-8 rounded-md border px-2.5 text-xs font-medium",
                follow
                  ? "border-indigo-400 bg-indigo-500/20 text-indigo-100"
                  : "border-zinc-700 text-zinc-300 hover:bg-zinc-800",
              )}
            >
              {follow ? "Following log" : "Follow log"}
            </button>
          )}
        </div>
      </div>
      <div
        ref={scroller}
        tabIndex={0}
        role="region"
        aria-label="Job log"
        onScroll={(event) => {
          const element = event.currentTarget;
          setScrollTop(element.scrollTop);
          const atBottom =
            element.scrollHeight - element.scrollTop - element.clientHeight <
            ROW_HEIGHT * 2;
          if (running && atBottom !== follow) setFollow(atBottom);
        }}
        style={{ height }}
        className="overflow-auto font-mono text-[13px] leading-5"
      >
        {rows.length === 0 ? (
          <p className="p-4 text-zinc-400">
            {running ? "Waiting for the job log…" : "The job log is empty."}
          </p>
        ) : (
          <div
            className="min-w-max py-1"
            style={{
              paddingTop: first * ROW_HEIGHT,
              paddingBottom: (rows.length - last) * ROW_HEIGHT,
            }}
          >
            {rows.slice(first, last).map((index) => {
              const line = lines[index];
              return (
                <Row
                  key={index}
                  line={line}
                  index={index}
                  model={model}
                  collapsed={
                    line.header !== undefined &&
                    (collapsed.get(line.header) ??
                      model.sections[line.header].collapsed)
                  }
                  toggle={toggle}
                  term={term.length >= 2 ? term : ""}
                  current={target === index}
                  expanded={expanded.has(index)}
                  expand={(i) => {
                    setExpanded((current) => new Set(current).add(i));
                  }}
                />
              );
            })}
          </div>
        )}
      </div>
    </div>
  );
}
