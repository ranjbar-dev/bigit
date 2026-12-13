"use client";
import Link from "next/link";
import {
  GitBranch,
  GitMerge,
  GitPullRequest,
  GitPullRequestClosed,
} from "lucide-react";
import { link } from "@/features/repository/model";
import type { Project } from "@/features/issues/model";
import { cn } from "@/lib/utils";

const STATES: Record<
  string,
  { label: string; icon: typeof GitMerge; className: string }
> = {
  opened: {
    label: "Open",
    icon: GitPullRequest,
    className:
      "bg-emerald-100 text-emerald-800 dark:bg-emerald-400/15 dark:text-emerald-300",
  },
  locked: {
    label: "Merging",
    icon: GitPullRequest,
    className:
      "bg-amber-100 text-amber-900 dark:bg-amber-400/15 dark:text-amber-200",
  },
  merged: {
    label: "Merged",
    icon: GitMerge,
    className:
      "bg-indigo-100 text-indigo-800 dark:bg-indigo-400/15 dark:text-indigo-300",
  },
  closed: {
    label: "Closed",
    icon: GitPullRequestClosed,
    className: "bg-red-100 text-red-800 dark:bg-red-400/15 dark:text-red-300",
  },
};

/** Open, Merged, Closed or Merging, with an icon and text (not colour alone). */
export function MrStateBadge({
  state,
  className,
}: {
  state: string;
  className?: string;
}) {
  const look = STATES[state] ?? STATES.opened;
  const Icon = look.icon;
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center gap-1 rounded-full px-2.5 py-0.5 text-xs font-semibold",
        look.className,
        className,
      )}
    >
      <Icon size={14} aria-hidden />
      {look.label}
    </span>
  );
}

export function DraftBadge() {
  return (
    <span className="inline-flex shrink-0 items-center rounded-full bg-zinc-200 px-2.5 py-0.5 text-xs font-semibold text-zinc-800 dark:bg-zinc-700 dark:text-zinc-100">
      Draft
    </span>
  );
}

/** A branch name in GitLab's monospace pill, linking to its tree. */
export function BranchName({
  project,
  name,
  linked = true,
}: {
  project: Pick<Project, "full_path">;
  name: string;
  linked?: boolean;
}) {
  const className =
    "inline-flex max-w-full min-w-0 items-center gap-1 rounded-md bg-indigo-50 px-1.5 py-0.5 font-mono text-xs text-indigo-900 dark:bg-indigo-400/10 dark:text-indigo-200";
  const body = (
    <>
      <GitBranch size={12} aria-hidden className="shrink-0" />
      <span className="truncate" title={name}>
        {name}
      </span>
    </>
  );
  return linked ? (
    <Link
      href={link(project, "tree", name)}
      className={cn(className, "hover:underline")}
    >
      {body}
    </Link>
  ) : (
    <span className={className}>{body}</span>
  );
}
