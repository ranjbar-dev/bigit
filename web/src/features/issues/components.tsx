"use client";
import { titlePath, usePageTitle } from "@/features/shared/title";
import Link from "next/link";
import {
  ChevronRight,
  CircleCheck,
  CircleDot,
  EyeOff,
  SearchX,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Panel } from "@/features/shared/form";
import { useFormat } from "@/features/shared/format";
import { UserLink, type AvatarSize } from "@/features/shared/avatar";
import { cn } from "@/lib/utils";
import { labelScope, type Label, type UserRef } from "./model";

/** A label pill; scoped labels show `scope` and `value` halves like GitLab. */
export function LabelChip({
  label,
  className,
}: {
  label: Pick<Label, "name" | "color" | "text_color" | "description">;
  className?: string;
}) {
  const scoped = labelScope(label.name);
  const base =
    "inline-flex max-w-full min-w-0 items-center overflow-hidden rounded-full text-xs leading-5 font-medium";
  return (
    <span
      title={label.description || undefined}
      className={cn(base, scoped && "border-2", className)}
      style={{
        backgroundColor: scoped ? undefined : label.color,
        color: scoped ? undefined : label.text_color,
        borderColor: scoped ? label.color : undefined,
      }}
    >
      {scoped ? (
        <>
          <span
            aria-hidden
            className="truncate py-px pr-1.5 pl-2"
            style={{ backgroundColor: label.color, color: label.text_color }}
          >
            {scoped.scope}
          </span>
          <span
            aria-hidden
            className="truncate bg-panel py-px pr-2 pl-1.5 text-zinc-950 dark:text-zinc-50"
          >
            {scoped.value}
          </span>
          <span className="sr-only">{label.name}</span>
        </>
      ) : (
        <span className="truncate px-2 py-0.5">{label.name}</span>
      )}
    </span>
  );
}

/** Open or Closed, with an icon and text so state never relies on colour. */
export function StateBadge({
  state,
  className,
}: {
  state: string;
  className?: string;
}) {
  const open = state === "opened";
  const Icon = open ? CircleDot : CircleCheck;
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center gap-1 rounded-full px-2.5 py-0.5 text-xs font-semibold",
        open
          ? "bg-emerald-100 text-emerald-800 dark:bg-emerald-400/15 dark:text-emerald-300"
          : "bg-blue-100 text-blue-800 dark:bg-blue-400/15 dark:text-blue-300",
        className,
      )}
    >
      <Icon size={14} aria-hidden />
      {open ? "Open" : "Closed"}
    </span>
  );
}

export function ConfidentialBadge({ compact = false }: { compact?: boolean }) {
  return (
    <span
      title="Confidential: only project members with at least the Reporter role, the author and assignees can see it"
      className="inline-flex shrink-0 items-center gap-1 rounded-full bg-amber-100 px-2.5 py-0.5 text-xs font-semibold text-amber-900 dark:bg-amber-400/15 dark:text-amber-200"
    >
      <EyeOff size={14} aria-hidden />
      <span className={cn(compact && "sr-only")}>Confidential</span>
    </span>
  );
}

export function TimeAgo({ value, prefix }: { value: string; prefix?: string }) {
  const format = useFormat();
  return (
    <time dateTime={value} title={format.dateTime(value)}>
      {prefix}
      {format.relative(value)}
    </time>
  );
}

/** A user with avatar and name (see `UserLink`). */
export function Person({
  user,
  size = 20,
}: {
  user: UserRef;
  size?: AvatarSize;
}) {
  return <UserLink user={user} size={size} />;
}

/**
 * Breadcrumb trail: namespace segments, then page crumbs (last is current).
 * It also names the browser tab: the trail from the current page outwards,
 * then the namespace (`#4 · Pipelines · group / project · BiGit`). `title`
 * replaces the trail in that name (an issue's title instead of its number).
 */
export function Breadcrumbs({
  path,
  trail,
  title,
}: {
  path: string;
  trail: { label: string; href?: string }[];
  title?: string | string[];
}) {
  usePageTitle(
    ...(title === undefined
      ? trail.map((crumb) => crumb.label).reverse()
      : [title].flat()),
    titlePath(path),
  );
  const segments = path.split("/");
  const crumbs = [
    ...segments.map((name, i) => ({
      label: name,
      href: "/" + segments.slice(0, i + 1).join("/"),
    })),
    ...trail,
  ];
  return (
    <nav aria-label="Breadcrumb">
      <ol className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted">
        {crumbs.map((crumb, i) => {
          const current = i === crumbs.length - 1;
          return (
            <li key={i} className="flex min-w-0 items-center gap-2">
              {i > 0 && <ChevronRight aria-hidden size={12} />}
              {crumb.href && !current ? (
                <Link
                  className="wrap-anywhere hover:underline"
                  href={crumb.href}
                >
                  {crumb.label}
                </Link>
              ) : (
                <span aria-current={current ? "page" : undefined}>
                  {crumb.label}
                </span>
              )}
            </li>
          );
        })}
      </ol>
    </nav>
  );
}

/** The page body for a missing or hidden resource (the API answers 404). */
export function NotFound({
  what,
  back,
}: {
  what: string;
  back?: { href: string; label: string };
}) {
  return (
    <Panel className="grid justify-items-center gap-3 py-14 text-center">
      <SearchX className="text-muted" size={36} aria-hidden />
      <h1 className="text-lg font-semibold">Page not found</h1>
      <p className="max-w-md text-muted">
        This {what} doesn’t exist, or you don’t have permission to see it.
      </p>
      {back && (
        <Button asChild variant="outline">
          <Link href={back.href}>{back.label}</Link>
        </Button>
      )}
    </Panel>
  );
}

/** GitLab-style count tabs (Open / Closed / All). */
export function CountTabs<T extends string>({
  label,
  tabs,
  current,
  href,
}: {
  label: string;
  tabs: { value: T; label: string; count?: number }[];
  current: T;
  href: (value: T) => string;
}) {
  const format = useFormat();
  return (
    <nav aria-label={label} className="flex min-w-0 gap-1 overflow-x-auto">
      {tabs.map((tab) => {
        const active = tab.value === current;
        return (
          <Link
            key={tab.value}
            href={href(tab.value)}
            aria-current={active ? "page" : undefined}
            className={cn(
              "flex shrink-0 items-center gap-2 border-b-2 px-2 py-2.5 font-medium",
              active
                ? "border-accent text-zinc-950 dark:text-zinc-50"
                : "border-transparent text-muted hover:text-zinc-950 dark:hover:text-zinc-50",
            )}
          >
            {tab.label}
            {tab.count !== undefined && (
              <span className="rounded-full bg-zinc-100 px-2 text-xs dark:bg-zinc-800">
                {format.number(tab.count)}
              </span>
            )}
          </Link>
        );
      })}
    </nav>
  );
}
