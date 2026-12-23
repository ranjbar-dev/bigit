"use client";
import { useCallback, useLayoutEffect, useMemo, useRef, useState } from "react";
import Link from "next/link";
import { TriangleAlert } from "lucide-react";
import type { Project } from "@/features/issues/model";
import { cn } from "@/lib/utils";
import { HoverCard } from "@/components/ui/hover-card";
import { JobActionButton } from "./components";
import {
  linkPath,
  needsLinks,
  neighbour,
  related,
  stageColumns,
  type Box,
} from "./graph";
import {
  jobLink,
  STATUSES,
  statusKind,
  type Job,
  type Pipeline,
} from "./model";
import { JobPreview } from "./previews";
import { StatusIcon } from "./status";

/**
 * GitLab's pipeline graph: one column per stage with a card per job, and an
 * optional SVG overlay of `needs` links ("Job dependencies"). Hovering or
 * focusing a job highlights its links and shows the end of its log, live. Arrow
 * keys move between cards.
 */
export function PipelineGraph({
  project,
  pipeline,
  jobs,
}: {
  project: Project;
  pipeline: Pipeline;
  jobs: Job[];
}) {
  const columns = useMemo(
    () =>
      stageColumns(
        jobs.filter((job) => !job.retried),
        pipeline.stages,
      ),
    [jobs, pipeline.stages],
  );
  const links = useMemo(
    () => needsLinks(columns.flatMap((c) => c.jobs)),
    [columns],
  );
  const hasNeeds = links.length > 0;
  const [showNeeds, setShowNeeds] = useState(false);
  const [focus, setFocus] = useState({ column: 0, row: 0 });
  const [active, setActive] = useState<number>();
  const container = useRef<HTMLDivElement>(null);
  const cards = useRef(new Map<number, HTMLElement>());
  const anchors = useRef(new Map<string, HTMLAnchorElement>());
  const [boxes, setBoxes] = useState<Map<number, Box>>(new Map());
  const [size, setSize] = useState({ width: 0, height: 0 });

  const measure = useCallback(() => {
    const root = container.current;
    if (!root) return;
    const origin = root.getBoundingClientRect();
    const next = new Map<number, Box>();
    for (const [id, element] of cards.current) {
      const rect = element.getBoundingClientRect();
      next.set(id, {
        left: rect.left - origin.left,
        right: rect.right - origin.left,
        top: rect.top - origin.top,
        bottom: rect.bottom - origin.top,
      });
    }
    setBoxes(next);
    setSize({ width: root.scrollWidth, height: root.scrollHeight });
  }, []);

  useLayoutEffect(() => {
    if (!showNeeds) return;
    measure();
    const observer =
      typeof ResizeObserver === "undefined"
        ? undefined
        : new ResizeObserver(measure);
    if (container.current) observer?.observe(container.current);
    return () => {
      observer?.disconnect();
    };
  }, [showNeeds, measure, columns]);

  const highlighted = active === undefined ? undefined : related(links, active);
  const moveFocus = (next: { column: number; row: number }) => {
    setFocus(next);
    const job = columns.at(next.column)?.jobs.at(next.row);
    if (job) anchors.current.get(String(job.id))?.focus();
  };

  return (
    <div className="grid gap-3">
      {hasNeeds && (
        <label className="flex items-center gap-2 justify-self-start text-sm font-medium">
          <button
            type="button"
            role="switch"
            aria-checked={showNeeds}
            onClick={() => {
              setShowNeeds((value) => !value);
            }}
            className={cn(
              "relative h-5 w-9 rounded-full transition-colors",
              showNeeds ? "bg-indigo-600" : "bg-zinc-300 dark:bg-zinc-600",
            )}
          >
            <span
              aria-hidden
              className={cn(
                "absolute top-0.5 size-4 rounded-full bg-white transition-transform",
                showNeeds ? "translate-x-4.5" : "translate-x-0.5",
              )}
            />
          </button>
          Show dependencies
        </label>
      )}
      <div className="overflow-x-auto rounded-xl border border-line bg-zinc-50 dark:bg-zinc-950/40">
        <div
          ref={container}
          role="group"
          aria-label={"Pipeline graph, " + String(columns.length) + " stages"}
          className="relative flex w-max min-w-full gap-10 p-5"
        >
          {showNeeds && (
            <svg
              aria-hidden
              className="pointer-events-none absolute top-0 left-0"
              width={size.width}
              height={size.height}
            >
              {links.map((link, index) => {
                const from = boxes.get(link.from);
                const to = boxes.get(link.to);
                if (!from || !to) return null;
                const on =
                  highlighted !== undefined &&
                  (link.from === active || link.to === active);
                return (
                  <path
                    key={index}
                    d={linkPath(from, to)}
                    fill="none"
                    strokeWidth={on ? 2.5 : 1.5}
                    className={cn(
                      on
                        ? "stroke-indigo-600 dark:stroke-indigo-400"
                        : "stroke-zinc-400 dark:stroke-zinc-500",
                      highlighted !== undefined && !on && "opacity-25",
                    )}
                  />
                );
              })}
            </svg>
          )}
          {columns.map((column, columnIndex) => (
            <section
              key={column.name}
              aria-label={"Stage " + column.name}
              className="relative grid w-56 shrink-0 content-start gap-2.5"
            >
              <h2 className="flex items-center gap-1.5 px-1 text-sm font-semibold capitalize">
                {column.status && (
                  <StatusIcon
                    kind={statusKind(column.status, {
                      warnings: column.warnings,
                    })}
                    label={
                      STATUSES[
                        statusKind(column.status, {
                          warnings: column.warnings,
                        })
                      ].label
                    }
                    size={14}
                  />
                )}
                <span className="truncate">{column.name}</span>
              </h2>
              <ul className="grid gap-2.5">
                {column.jobs.map((job, rowIndex) => {
                  const kind = statusKind(job.status, {
                    allowFailure: job.allow_failure,
                  });
                  const dimmed =
                    highlighted !== undefined && !highlighted.has(job.id);
                  const focusable =
                    focus.column === columnIndex && focus.row === rowIndex;
                  return (
                    <li
                      key={job.id}
                      ref={(element) => {
                        if (element) cards.current.set(job.id, element);
                        else cards.current.delete(job.id);
                      }}
                      onMouseEnter={() => {
                        setActive(job.id);
                      }}
                      onMouseLeave={() => {
                        setActive(undefined);
                      }}
                      className={cn(
                        "flex min-h-11 items-center gap-2 rounded-full border border-line bg-panel py-1 pr-1 pl-3 shadow-xs transition-opacity",
                        showNeeds && dimmed && "opacity-40",
                        showNeeds && active === job.id && "border-indigo-500",
                      )}
                    >
                      <HoverCard
                        label={"Preview of " + job.name}
                        content={() => (
                          <JobPreview project={project} job={job} />
                        )}
                        width={640}
                        height={360}
                        className="flex min-w-0 flex-1"
                      >
                        <Link
                          href={jobLink(project, job.id)}
                          ref={(element) => {
                            if (element)
                              anchors.current.set(String(job.id), element);
                            else anchors.current.delete(String(job.id));
                          }}
                          tabIndex={focusable ? 0 : -1}
                          onFocus={() => {
                            setFocus({ column: columnIndex, row: rowIndex });
                            setActive(job.id);
                          }}
                          onBlur={() => {
                            setActive(undefined);
                          }}
                          onKeyDown={(event) => {
                            const next = neighbour(columns, focus, event.key);
                            if (next !== focus) {
                              event.preventDefault();
                              moveFocus(next);
                            }
                          }}
                          className="flex min-w-0 flex-1 items-center gap-2 rounded-full"
                          aria-label={
                            job.name +
                            " (" +
                            STATUSES[kind].label +
                            (job.allow_failure && job.status === "failed"
                              ? ", allowed to fail"
                              : "") +
                            ")"
                          }
                        >
                          <StatusIcon
                            kind={kind}
                            label={STATUSES[kind].label}
                          />
                          <span className="truncate text-sm font-medium">
                            {job.name}
                          </span>
                          {job.allow_failure && job.status === "failed" && (
                            <TriangleAlert
                              size={14}
                              className="shrink-0 text-amber-700 dark:text-amber-400"
                              aria-label="Allowed to fail"
                              role="img"
                            />
                          )}
                        </Link>
                      </HoverCard>
                      <JobActionButton project={project} job={job} />
                    </li>
                  );
                })}
              </ul>
            </section>
          ))}
        </div>
      </div>
    </div>
  );
}
