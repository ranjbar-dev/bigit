"use client";
import {
  CircleAlert,
  CircleArrowRight,
  CircleCheck,
  CircleDot,
  CirclePause,
  CircleSlash,
  CircleX,
  Clock,
  Cog,
  LoaderCircle,
} from "lucide-react";
import { cn } from "@/lib/utils";
import { STATUSES, type StatusKind } from "./model";

const ICONS: Record<StatusKind, typeof CircleCheck> = {
  success: CircleCheck,
  warning: CircleAlert,
  failed: CircleX,
  running: LoaderCircle,
  pending: CirclePause,
  created: CircleDot,
  canceled: CircleSlash,
  skipped: CircleArrowRight,
  manual: Cog,
  scheduled: Clock,
};

/** Text colours per tone (FRONTEND.md status colours), AA in both themes. */
export const TONE_TEXT: Record<string, string> = {
  success: "text-emerald-700 dark:text-emerald-400",
  warning: "text-amber-700 dark:text-amber-400",
  failed: "text-red-700 dark:text-red-400",
  running: "text-blue-700 dark:text-blue-400",
  pending: "text-amber-700 dark:text-amber-400",
  neutral: "text-zinc-600 dark:text-zinc-400",
};
const TONE_BADGE: Record<string, string> = {
  success:
    "border-emerald-600/30 bg-emerald-50 dark:border-emerald-400/30 dark:bg-emerald-400/10",
  warning:
    "border-amber-600/30 bg-amber-50 dark:border-amber-400/30 dark:bg-amber-400/10",
  failed:
    "border-red-600/30 bg-red-50 dark:border-red-400/30 dark:bg-red-400/10",
  running:
    "border-blue-600/30 bg-blue-50 dark:border-blue-400/30 dark:bg-blue-400/10",
  pending:
    "border-amber-600/30 bg-amber-50 dark:border-amber-400/30 dark:bg-amber-400/10",
  neutral: "border-zinc-400/40 bg-zinc-100 dark:bg-zinc-800",
};

/** A status icon; `label` gives it an accessible name (otherwise decorative). */
export function StatusIcon({
  kind,
  size = 16,
  label,
  className,
}: {
  kind: StatusKind;
  size?: number;
  label?: string;
  className?: string;
}) {
  const Icon = ICONS[kind];
  return (
    <Icon
      size={size}
      role={label ? "img" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      data-status={kind}
      className={cn(
        "shrink-0",
        TONE_TEXT[STATUSES[kind].tone],
        kind === "running" && "motion-safe:animate-spin",
        className,
      )}
    />
  );
}

/** GitLab's status badge: icon and text, never colour alone. */
export function StatusBadge({
  kind,
  className,
}: {
  kind: StatusKind;
  className?: string;
}) {
  const meta = STATUSES[kind];
  return (
    <span
      data-status={kind}
      className={cn(
        "inline-flex h-6 shrink-0 items-center gap-1 rounded-full border px-2 text-xs font-semibold",
        TONE_BADGE[meta.tone],
        TONE_TEXT[meta.tone],
        className,
      )}
    >
      <StatusIcon kind={kind} size={14} className="text-current" />
      {meta.label}
    </span>
  );
}
