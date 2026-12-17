"use client";
import { Loading, Spinner, SPINNER_DELAY_MS } from "@/components/ui/spinner";
import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { CircleSlash, History, Play, RotateCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import type { Project } from "@/features/issues/model";
import {
  useJobAction,
  usePipeline,
  usePipelineJobs,
  type JobAction,
} from "./api";
import {
  ciPermissions,
  isActive,
  jobLink,
  STATUSES,
  statusKind,
  type Job,
  type Pipeline,
  type Stage,
} from "./model";
import { StatusIcon } from "./status";

/**
 * A small non-modal popover: Escape or a click outside closes it and focus
 * returns to the trigger.
 */
export function Popover({
  trigger,
  label,
  children,
  className,
  align = "start",
}: {
  trigger: (props: {
    "aria-expanded": boolean;
    "aria-controls": string;
    onClick: () => void;
    ref: React.Ref<HTMLButtonElement>;
  }) => ReactNode;
  label: string;
  children: ReactNode;
  className?: string;
  align?: "start" | "end";
}) {
  const [open, setOpen] = useState(false);
  const id = useId();
  const button = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!open) return;
    function down(event: PointerEvent) {
      if (
        event.target instanceof Node &&
        !panel.current?.contains(event.target) &&
        !button.current?.contains(event.target)
      )
        setOpen(false);
    }
    function key(event: KeyboardEvent) {
      if (event.key === "Escape") {
        setOpen(false);
        button.current?.focus();
      }
    }
    document.addEventListener("pointerdown", down);
    document.addEventListener("keydown", key);
    return () => {
      document.removeEventListener("pointerdown", down);
      document.removeEventListener("keydown", key);
    };
  }, [open]);
  return (
    <span className="relative inline-flex">
      {trigger({
        "aria-expanded": open,
        "aria-controls": id,
        onClick: () => {
          setOpen((value) => !value);
        },
        ref: button,
      })}
      {open && (
        <div
          id={id}
          ref={panel}
          role="dialog"
          aria-label={label}
          className={cn(
            "absolute top-full z-40 mt-1.5 w-72 max-w-[calc(100vw-2rem)] rounded-xl border border-line bg-panel p-1.5 text-sm shadow-lg",
            align === "end" ? "right-0" : "left-0",
            className,
          )}
        >
          {children}
        </div>
      )}
    </span>
  );
}

/** The action GitLab offers next to a job: play, cancel or retry. */
export function jobActionFor(
  job: Pick<Job, "status" | "retried">,
): JobAction | undefined {
  if (job.retried) return undefined;
  if (job.status === "manual" || job.status === "scheduled") return "play";
  if (
    [
      "created",
      "pending",
      "running",
      "preparing",
      "waiting_for_resource",
    ].includes(job.status)
  )
    return "cancel";
  if (["failed", "canceled", "success"].includes(job.status)) return "retry";
  return undefined;
}

const ACTION_ICON = {
  play: Play,
  cancel: CircleSlash,
  retry: RotateCw,
  erase: RotateCw,
};
const ACTION_LABEL = {
  play: "Run",
  cancel: "Cancel",
  retry: "Retry",
  erase: "Erase",
};

export function JobActionButton({
  project,
  job,
  size = "icon",
  follow = false,
}: {
  project: Project;
  job: Job;
  size?: "icon" | "default";
  /** Open the new attempt after a retry (the job being viewed), as GitLab does. */
  follow?: boolean;
}) {
  const action = jobActionFor(job);
  const mutation = useJobAction(project);
  const router = useRouter();
  if (!action || !ciPermissions(project).run) return null;
  const Icon = ACTION_ICON[action];
  const label = ACTION_LABEL[action] + " " + job.name;
  return (
    <Button
      type="button"
      variant="outline"
      size={size}
      className={size === "icon" ? "size-8 shrink-0 rounded-full" : undefined}
      aria-label={size === "icon" ? label : undefined}
      title={label}
      disabled={mutation.isPending}
      onClick={(event) => {
        event.stopPropagation();
        mutation.mutate(
          { job, action },
          {
            onSuccess: (next) => {
              if (follow && next.id !== job.id)
                router.push(jobLink(project, next.id));
            },
          },
        );
      }}
    >
      <Icon />
      {size === "default" && ACTION_LABEL[action]}
    </Button>
  );
}

/** One row of a job list in a popover or sidebar. */
export function JobRow({
  project,
  job,
  current,
}: {
  project: Project;
  job: Job;
  current?: boolean;
}) {
  const kind = statusKind(job.status, { allowFailure: job.allow_failure });
  return (
    <li
      className={cn(
        "flex min-w-0 items-center gap-2 rounded-lg px-2 py-1 hover:bg-zinc-100 dark:hover:bg-zinc-800",
        current && "bg-zinc-100 dark:bg-zinc-800",
      )}
    >
      <Link
        href={jobLink(project, job.id)}
        aria-current={current ? "page" : undefined}
        className={cn(
          "flex min-h-8 min-w-0 flex-1 items-center gap-2",
          current && "font-semibold",
          job.retried && "text-muted",
        )}
      >
        <StatusIcon kind={kind} label={STATUSES[kind].label} />
        <span className="truncate">{job.name}</span>
        {job.retried && (
          <span
            className="ml-auto inline-flex shrink-0 items-center gap-1 text-xs"
            title={"Retried attempt #" + String(job.id)}
          >
            <History size={13} aria-hidden />
            <span className="sr-only">retried attempt</span>#{job.id}
          </span>
        )}
      </Link>
      <JobActionButton project={project} job={job} follow={current} />
    </li>
  );
}

/** The stages of a pipeline (from the list item when present). */
export function useStages(project: Project, pipeline: Pipeline) {
  const detail = usePipeline(project, pipeline.id, !pipeline.stages);
  return pipeline.stages ?? detail.data?.stages ?? undefined;
}

function StageDot({
  project,
  pipeline,
  stage,
}: {
  project: Project;
  pipeline: Pipeline;
  stage: Stage;
}) {
  const kind = statusKind(stage.status, { warnings: stage.warnings });
  const [opened, setOpened] = useState(false);
  const jobs = usePipelineJobs(project, pipeline.id, { enabled: opened });
  const items = jobs.data?.filter((job) => job.stage === stage.name) ?? [];
  return (
    <Popover
      label={"Jobs in stage " + stage.name}
      trigger={({ onClick, ...props }) => (
        <button
          type="button"
          {...props}
          onClick={() => {
            setOpened(true);
            onClick();
          }}
          title={stage.name + ": " + STATUSES[kind].label}
          aria-label={"Stage " + stage.name + ": " + STATUSES[kind].label}
          className="grid size-7 place-items-center rounded-full hover:bg-zinc-100 dark:hover:bg-zinc-800"
        >
          <StatusIcon kind={kind} size={20} />
        </button>
      )}
    >
      <p className="border-b border-line px-2 pt-1 pb-2 font-semibold">
        {stage.name}
      </p>
      {jobs.isPending ? (
        <Loading variant="inline" label="Loading jobs" className="p-2" />
      ) : jobs.isError ? (
        <p className="p-2 text-red-700 dark:text-red-400">
          The jobs couldn’t be loaded.
        </p>
      ) : (
        <ul
          className="mt-1 grid max-h-72 overflow-y-auto"
          aria-label={"Jobs in " + stage.name}
        >
          {items.map((job) => (
            <JobRow key={job.id} project={project} job={job} />
          ))}
        </ul>
      )}
    </Popover>
  );
}

/** GitLab's stage mini-graph: one status dot per stage with a job popover. */
export function MiniGraph({
  project,
  pipeline,
}: {
  project: Project;
  pipeline: Pipeline;
}) {
  const stages = useStages(project, pipeline);
  if (!stages)
    return (
      <span
        className="inline-flex h-7 w-20 items-center justify-center text-muted"
        aria-hidden
      >
        <Spinner size="sm" delay={SPINNER_DELAY_MS} />
      </span>
    );
  return (
    <ul
      className="flex flex-wrap items-center gap-0.5"
      aria-label={"Stages of pipeline #" + String(pipeline.id)}
    >
      {[...stages]
        .sort((a, b) => a.position - b.position)
        .map((stage) => (
          <li key={stage.name} className="flex items-center">
            <StageDot project={project} pipeline={pipeline} stage={stage} />
          </li>
        ))}
    </ul>
  );
}

/** `true` while a pipeline or job may still change. */
export const live = (status: string) => isActive(status) || status === "manual";
