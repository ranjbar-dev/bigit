"use client";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import {
  CircleAlert,
  CircleCheck,
  CircleDashed,
  LoaderCircle,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Breadcrumbs, NotFound, TimeAgo } from "@/features/issues/components";
import { isNotFound, type Project } from "@/features/issues/model";
import { Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { api, read } from "@/lib/api/client";
import { useLiveFallback } from "@/features/shared/events";
import { cn } from "@/lib/utils";
import { STAGES, STATUS_TEXT, statRows, type ImportStatus } from "./model";

/** `GET /projects/:id/import`, refetched on every change of the import. */
export function useImportStatus(projectId: number) {
  const poll = useLiveFallback(
    ["project:" + String(projectId) + ":import"],
    true,
  );
  return useQuery({
    queryKey: ["import", projectId],
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/import", {
          params: { path: { id: String(projectId) } },
        }),
      ),
    // Progress arrives as `project:<id>:import` events (features/live); while
    // those are not delivered, a running import is checked every few seconds.
    refetchInterval: (query) => {
      const status = query.state.data?.import_status;
      return status && status !== "finished" && status !== "failed"
        ? poll
        : false;
    },
    retry: (count, error) => !isNotFound(error) && count < 2,
  });
}

/** `/<project>/-/import`: the status of the project's import. */
export function ImportStatusPage({ project }: { project: Project }) {
  const status = useImportStatus(project.id);
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs path={project.full_path} trail={[{ label: "Import" }]} />
      <h1 className="text-2xl font-semibold tracking-tight">Import status</h1>
      {status.isPending ? (
        <Loading />
      ) : status.isError ? (
        isNotFound(status.error) ? (
          <NotFound what="import" />
        ) : (
          <Retry error={status.error} refetch={status.refetch} />
        )
      ) : (
        <ImportPanel project={project} status={status.data} />
      )}
    </div>
  );
}

export function ImportPanel({
  project,
  status,
}: {
  project: Pick<Project, "full_path">;
  status: ImportStatus;
}) {
  const state = status.import_status;
  const Icon =
    state === "finished"
      ? CircleCheck
      : state === "failed"
        ? CircleAlert
        : state === "started"
          ? LoaderCircle
          : CircleDashed;
  const rows = statRows(status.stats);
  const stages = Object.keys(STAGES);
  const at = stages.indexOf(status.import_stage);
  return (
    <Panel className="grid gap-4" aria-live="polite">
      <div className="flex flex-wrap items-center gap-3">
        <span
          role="status"
          className={cn(
            "inline-flex items-center gap-1.5 rounded-full px-3 py-1 text-sm font-semibold",
            state === "finished" &&
              "bg-emerald-100 text-emerald-800 dark:bg-emerald-400/15 dark:text-emerald-300",
            state === "failed" &&
              "bg-red-100 text-red-800 dark:bg-red-400/15 dark:text-red-300",
            (state === "started" || state === "scheduled") &&
              "bg-blue-100 text-blue-800 dark:bg-blue-400/15 dark:text-blue-300",
          )}
        >
          <Icon
            size={16}
            aria-hidden
            className={cn(state === "started" && "motion-safe:animate-spin")}
          />
          {"Import " + (STATUS_TEXT[state] ?? state).toLowerCase()}
        </span>
        <code className="min-w-0 font-mono text-sm wrap-anywhere text-muted">
          {status.source_project
            ? status.import_url + " → " + status.source_project
            : status.import_url}
        </code>
      </div>
      {state === "failed" && status.import_error && (
        <p className="rounded-lg border border-red-500/30 bg-red-500/5 p-3 text-sm text-red-800 dark:text-red-200">
          <span className="font-medium">Error: </span>
          {status.import_error}
        </p>
      )}
      {status.import_source === "gitlab" && (
        <ol aria-label="Import stages" className="flex flex-wrap gap-2 text-sm">
          {stages.map((stage, index) => {
            const done = state === "finished" || index < at;
            const current = index === at && state !== "finished";
            return (
              <li
                key={stage}
                aria-current={current ? "step" : undefined}
                className={cn(
                  "rounded-full border px-2.5 py-0.5",
                  done && "border-emerald-500/40",
                  current && "border-accent font-semibold",
                  !done && !current && "border-line text-muted",
                )}
              >
                {done ? "✓ " : current ? "● " : ""}
                {STAGES[stage]}
              </li>
            );
          })}
        </ol>
      )}
      {rows.length > 0 && (
        <dl className="grid grid-cols-2 gap-3 text-sm sm:grid-cols-4">
          {rows.map((row) => (
            <div key={row.key} className="rounded-lg border border-line p-3">
              <dt className="text-xs text-muted capitalize">{row.label}</dt>
              <dd className="text-lg font-semibold">
                {row.count}
                {row.skipped > 0 && (
                  <span className="ml-1 text-xs font-normal text-muted">
                    ({row.skipped} skipped)
                  </span>
                )}
              </dd>
            </div>
          ))}
        </dl>
      )}
      <p className="text-sm text-muted">
        Started <TimeAgo value={status.started_at ?? status.created_at} />
        {status.finished_at && (
          <>
            {" · "}
            {state === "failed" ? "Failed " : "Finished "}
            <TimeAgo value={status.finished_at} />
          </>
        )}
      </p>
      {state === "finished" && (
        <Button asChild className="justify-self-start">
          <Link href={"/" + project.full_path}>Go to the project</Link>
        </Button>
      )}
    </Panel>
  );
}
