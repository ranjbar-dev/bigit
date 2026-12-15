"use client";
import { useEffect, useState, type ReactNode } from "react";
import { Button } from "@/components/ui/button";
import { Breadcrumbs } from "@/features/issues/components";

/** A GitLab settings block: a title, a one-line description and an Expand toggle. */
export function SettingsBlock({
  id,
  title,
  description,
  children,
  open: initial = false,
  danger = false,
}: {
  id: string;
  title: string;
  description: string;
  children: ReactNode;
  open?: boolean;
  /** A red-bordered block for destructive actions (GitLab's danger zone). */
  danger?: boolean;
}) {
  const [open, setOpen] = useState(initial);
  useEffect(() => {
    if (location.hash === "#" + id) setOpen(true);
  }, [id]);
  return (
    <section
      id={id}
      aria-labelledby={id + "-title"}
      className={
        "grid grid-cols-[minmax(0,1fr)] gap-4 " +
        (danger
          ? "rounded-xl border border-red-500/40 p-4 sm:p-5"
          : "border-b border-line pb-6")
      }
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="grid min-w-0 gap-1">
          <h2
            id={id + "-title"}
            className={
              "text-lg font-semibold" +
              (danger ? " text-red-700 dark:text-red-300" : "")
            }
          >
            {title}
          </h2>
          <p className="text-sm text-muted">{description}</p>
        </div>
        <Button
          variant="outline"
          aria-expanded={open}
          aria-controls={id + "-content"}
          onClick={() => {
            setOpen(!open);
          }}
        >
          {open ? "Collapse" : "Expand"}{" "}
          <span className="sr-only">{title}</span>
        </Button>
      </div>
      <div id={id + "-content"} hidden={!open}>
        {open && children}
      </div>
    </section>
  );
}

/**
 * The frame of a project or group settings page: breadcrumbs ending in
 * "Settings › <page>", the `h1` "<page> settings" and a one-line description.
 */
export function SettingsPage({
  path,
  page,
  title,
  description,
  children,
}: {
  /** Full path of the project or group. */
  path: string;
  /** The sidebar label of the page ("General", "Repository"). */
  page: string;
  /** The `h1`; defaults to "<page> settings". */
  title?: string;
  description?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-6">
      <Breadcrumbs
        path={path}
        trail={[{ label: "Settings" }, { label: page }]}
      />
      <div className="grid gap-1.5">
        <h1 className="text-2xl font-semibold tracking-tight">
          {title ?? page + " settings"}
        </h1>
        {description && <p className="max-w-3xl text-muted">{description}</p>}
      </div>
      {children}
    </div>
  );
}
