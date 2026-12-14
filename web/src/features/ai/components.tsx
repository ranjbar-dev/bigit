"use client";
import { useEffect, useRef, useState, type ReactNode } from "react";
import Link from "next/link";
import { ChevronDown, Sparkles } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { StatusIcon } from "@/features/ci/status";
import { TONE_TEXT } from "@/features/ci/status";
import { STATUSES } from "@/features/ci/model";
import { cn } from "@/lib/utils";
import { useStartTask, useTask, useTargetTasks, useAiSettings } from "./api";
import {
  aiStatus,
  backendLabel,
  canStart,
  isActiveTask,
  isBot,
  kindLabel,
  parseResult,
  taskLink,
  type AiKind,
  type AiResult,
  type AiTask,
  type CreateAiTask,
  type GenerateKind,
} from "./model";

type Project = {
  id: number;
  full_path: string;
  access_level: number;
  archived: boolean;
};

/**
 * Marks content written by `@bigit-bot`. The chip has text ("AI") and an
 * accessible description, so it never relies on its colour.
 */
export function AiChip({ className }: { className?: string }) {
  return (
    <span
      title="Written by the AI assistant (@bigit-bot). Review it like any other contribution."
      className={cn(
        "inline-flex h-5 shrink-0 items-center gap-1 rounded-full border border-violet-600/30 bg-violet-50 px-1.5 text-[11px] font-semibold text-violet-800 dark:border-violet-400/30 dark:bg-violet-400/10 dark:text-violet-200",
        className,
      )}
    >
      <Sparkles size={11} aria-hidden />
      AI
      <span className="sr-only"> (written by the AI assistant)</span>
    </span>
  );
}

/** The AI chip when `user` is the bot, nothing otherwise. */
export function BotChip({
  user,
  className,
}: {
  user: { username: string } | null | undefined;
  className?: string;
}) {
  return isBot(user) ? <AiChip className={className} /> : null;
}

/** Task status: icon and text, in the CI status colours. */
export function AiStatusBadge({
  status,
  className,
}: {
  status: string;
  className?: string;
}) {
  const info = aiStatus(status);
  return (
    <span
      data-status={status}
      className={cn(
        "inline-flex h-6 shrink-0 items-center gap-1 rounded-full border border-current/25 px-2 text-xs font-semibold",
        TONE_TEXT[STATUSES[info.kind].tone],
        className,
      )}
    >
      <StatusIcon kind={info.kind} size={14} className="text-current" />
      {info.label}
    </span>
  );
}

const PROGRESS: Record<string, string> = {
  queued: "waiting for an agent runner",
  running: "in progress",
  succeeded: "finished",
  failed: "failed",
  canceled: "canceled",
};

/**
 * The progress affordance of a started task: its status and a link to the
 * task page (live log, results). Announced politely as it changes.
 */
export function AiTaskProgress({
  project,
  task,
  className,
}: {
  project: { full_path: string };
  task: AiTask;
  className?: string;
}) {
  return (
    <p
      aria-live="polite"
      className={cn(
        "flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-sm",
        className,
      )}
    >
      <AiStatusBadge status={task.status} />
      <span className="text-muted">
        {kindLabel(task.kind)} {PROGRESS[task.status] ?? task.status}
      </span>
      {task.status === "failed" && task.error && (
        <span className="text-red-700 dark:text-red-300">{task.error}</span>
      )}
      <Link
        href={taskLink(project, task.id)}
        className="font-medium text-accent hover:underline"
      >
        {isActiveTask(task) ? "Follow the log" : "View task"}
        <span className="sr-only"> #{task.id}</span>
      </Link>
    </p>
  );
}

/** Whether the viewer may start `kind` here (settings loaded, role, kind allowed). */
export function useCanStart(project: Project, kind: AiKind) {
  const settings = useAiSettings(project);
  return {
    settings: settings.data,
    allowed: canStart(settings.data, project, kind),
  };
}

/**
 * A button that starts a task posted back by the bot (a review, a draft merge
 * request) and then shows the newest task on the same target, live. Hidden
 * when AI is unavailable here or the viewer may not start it. With several
 * backends a menu lets the viewer pick one.
 */
export function AiActionButton({
  project,
  kind,
  target,
  label,
  extra,
  disabled,
  disabledReason,
  icon = <Sparkles />,
}: {
  project: Project;
  kind: AiKind;
  target: { type: string; id?: number };
  label: string;
  extra?: Omit<CreateAiTask, "kind" | "target_type" | "target_id">;
  disabled?: boolean;
  disabledReason?: string;
  icon?: ReactNode;
}) {
  const { settings, allowed } = useCanStart(project, kind);
  const recent = useTargetTasks(project, target, allowed);
  const start = useStartTask(project);
  const [created, setCreated] = useState<number>();
  const createdTask = useTask(project, created);
  if (!allowed || !settings) return null;
  const latest =
    createdTask.data ?? recent.data?.find((task) => task.kind === kind);
  const busy = start.isPending || (latest ? isActiveTask(latest) : false);
  const run = (backend?: string) => {
    start.mutate(
      {
        kind,
        target_type: target.type,
        target_id: target.id,
        backend,
        ...extra,
      },
      {
        onSuccess: (task) => {
          setCreated(task.id);
        },
      },
    );
  };
  const backends = settings.backends;
  return (
    <div className="grid min-w-0 justify-items-start gap-2">
      <div className="flex">
        <Button
          type="button"
          variant="outline"
          disabled={busy || disabled}
          title={disabled ? disabledReason : undefined}
          className={cn(backends.length > 1 && "rounded-r-none")}
          onClick={() => {
            run();
          }}
        >
          {icon}
          {start.isPending ? "Starting…" : label}
        </Button>
        {backends.length > 1 && (
          <DropdownMenu modal={false}>
            <DropdownMenuTrigger
              disabled={busy || disabled}
              aria-label={label + ": choose the AI backend"}
              className="grid h-10 w-9 cursor-pointer place-items-center rounded-r-lg border border-l-0 border-line bg-panel hover:bg-zinc-100 disabled:cursor-not-allowed disabled:opacity-60 dark:hover:bg-zinc-800"
            >
              <ChevronDown size={16} aria-hidden />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="start" className="min-w-52">
              <DropdownMenuLabel>Run with</DropdownMenuLabel>
              {backends.map((backend) => (
                <DropdownMenuItem
                  key={backend}
                  onSelect={() => {
                    run(backend);
                  }}
                >
                  {backendLabel(backend)}
                  {backend === settings.effective_backend && (
                    <span className="ml-auto text-xs text-muted">default</span>
                  )}
                </DropdownMenuItem>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
        )}
      </div>
      {disabled && disabledReason && (
        <p className="text-xs text-muted">{disabledReason}</p>
      )}
      {latest && <AiTaskProgress project={project} task={latest} />}
    </div>
  );
}

/**
 * "Generate" for kinds whose result returns to a form (`mr_description`,
 * `release_notes`, `ci_convert`, `triage`): starts the task, shows its
 * progress and calls `onResult` once with the validated result when it
 * succeeds. Nothing is saved: the caller puts the result into its form for the
 * user to review. Hidden when AI is unavailable or the viewer may not use it.
 *
 * Release form: `<AiGenerateButton project={project} kind="release_notes"
 * request={{ target_type: "project", from_ref, to_ref }} label="Generate notes"
 * onResult={(r) => setDescription(r.notes)} />`.
 */
export function AiGenerateButton<K extends GenerateKind>({
  project,
  kind,
  request,
  label = "Generate with AI",
  onResult,
  disabled,
  disabledReason,
  variant = "outline",
}: {
  project: Project;
  kind: K;
  request: Omit<CreateAiTask, "kind">;
  label?: string;
  onResult: (result: AiResult<K>, task: AiTask) => void;
  disabled?: boolean;
  disabledReason?: string;
  variant?: "outline" | "ghost" | "default";
}) {
  const { allowed } = useCanStart(project, kind);
  const start = useStartTask(project);
  const [id, setId] = useState<number>();
  const task = useTask(project, id);
  const delivered = useRef<number>(undefined);
  const deliver = useRef(onResult);
  useEffect(() => {
    deliver.current = onResult;
  });
  const current = task.data;
  const result =
    current?.status === "succeeded"
      ? parseResult(kind, current.result)
      : undefined;
  useEffect(() => {
    if (!current || !result || delivered.current === current.id) return;
    delivered.current = current.id;
    deliver.current(result, current);
  }, [current, result]);
  if (!allowed) return null;
  const busy = start.isPending || (current ? isActiveTask(current) : false);
  return (
    <div className="grid min-w-0 justify-items-start gap-2">
      <Button
        type="button"
        variant={variant}
        disabled={busy || disabled}
        title={disabled ? disabledReason : undefined}
        onClick={() => {
          start.mutate(
            { kind, ...request },
            {
              onSuccess: (created) => {
                setId(created.id);
              },
            },
          );
        }}
      >
        <Sparkles />
        {busy ? "Generating…" : label}
      </Button>
      {disabled && disabledReason && (
        <p className="text-xs text-muted">{disabledReason}</p>
      )}
      {current && <AiTaskProgress project={project} task={current} />}
      {current?.status === "succeeded" && !result && (
        <p role="alert" className="text-sm text-red-700 dark:text-red-300">
          The result couldn’t be read. Open the task for details.
        </p>
      )}
    </div>
  );
}
