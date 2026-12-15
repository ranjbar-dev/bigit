"use client";
import Link from "next/link";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Panel, Retry, describeFailure } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useLiveUpdates } from "@/features/shared/events";
import { projectLink, type Project } from "@/features/issues/model";
import { link } from "@/features/repository/model";
import { api, ApiFailure, complete, read, type Models } from "@/lib/api/client";
import { mrKeys, mrNotes } from "@/features/merge_requests/api";
import { ciKeys } from "./api";
import { MiniGraph } from "./components";
import {
  formatDuration,
  isActive,
  pipelineLink,
  STATUSES,
  statusKind,
  type Pipeline,
} from "./model";
import { PipelineRow } from "./pipelines";
import { StatusIcon } from "./status";

type MergeRequest = Models["MergeRequest"];
type Mergeability = Models["Mergeability"];
type Discussion = Models["Discussion"];

const mrPath = (project: Project, mr: Pick<MergeRequest, "iid">) => ({
  id: String(project.id),
  iid: mr.iid,
});

/** The merge request's pipelines, newest first (branch and merge request pipelines). */
export function useMrPipelines(
  project: Project,
  mr: Pick<MergeRequest, "iid">,
  enabled = true,
) {
  return useQuery({
    queryKey: ciKeys.mr(project.id, mr.iid),
    enabled,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/merge_requests/{iid}/pipelines", {
          params: { path: mrPath(project, mr) },
        }),
      ),
  });
}

/** The head pipeline: the newest pipeline for the source head, else the newest one. */
export function headPipeline(pipelines: Pipeline[] | undefined, sha: string) {
  if (!pipelines?.length) return undefined;
  return pipelines.find((pipeline) => pipeline.sha === sha) ?? pipelines[0];
}

/**
 * Whether "merge when pipeline succeeds" is set, from the newest
 * `merge_when_pipeline_succeeds` system note ("enabled …" or "canceled …").
 */
export function autoMergeState(discussions: Discussion[] | undefined) {
  let latest: Models["Note"] | undefined;
  for (const discussion of discussions ?? [])
    for (const note of discussion.notes)
      if (
        note.system &&
        note.system_action === "merge_when_pipeline_succeeds" &&
        (!latest ||
          note.created_at > latest.created_at ||
          (note.created_at === latest.created_at && note.id > latest.id))
      )
        latest = note;
  return latest && latest.body.startsWith("enabled")
    ? { by: latest.author, at: latest.created_at }
    : undefined;
}

/**
 * GitLab's merge-widget pipeline row: status, pipeline link, commit and the
 * stage mini-graph. Live: pipeline events refresh it and the merge checks.
 */
export function MrPipeline({
  project,
  mr,
}: {
  project: Project;
  mr: MergeRequest;
}) {
  const client = useQueryClient();
  const pipelines = useMrPipelines(project, mr);
  const head = headPipeline(pipelines.data, mr.sha);
  // `mr:<id>` reports new head pipelines; `pipeline:<id>` the head's progress.
  useLiveUpdates(
    ["mr:" + String(mr.id), ...(head ? ["pipeline:" + String(head.id)] : [])],
    ({ topic, change }) => {
      if (topic.startsWith("mr:") && change !== "pipelines") return;
      void client.invalidateQueries({
        queryKey: ciKeys.mr(project.id, mr.iid),
      });
      if (head)
        void client.invalidateQueries({
          queryKey: ciKeys.pipeline(project.id, head.id),
        });
      void client.invalidateQueries({
        queryKey: mrKeys.part(project.id, mr.iid, "mergeability"),
      });
    },
  );
  if (pipelines.isPending)
    return (
      <div className="border-t border-line p-4">
        <Loading />
      </div>
    );
  if (pipelines.isError) {
    // Merge requests of projects with CI disabled have no pipelines to show.
    if (pipelines.error instanceof ApiFailure && pipelines.error.status === 404)
      return null;
    return (
      <div className="border-t border-line p-4">
        <Retry error={pipelines.error} refetch={pipelines.refetch} />
      </div>
    );
  }
  if (!head) return null;
  const kind = statusKind(head.status, { warnings: head.warnings });
  const outdated = head.sha !== mr.sha;
  return (
    <div
      role="group"
      aria-label="Pipeline"
      className="flex flex-wrap items-center gap-3 border-t border-line p-4"
      aria-live="polite"
    >
      <StatusIcon kind={kind} size={22} label={STATUSES[kind].label} />
      <p className="min-w-0 flex-1">
        <span className="font-medium">
          {head.merge_request_iid ? "Merge request pipeline " : "Pipeline "}
          <Link
            href={pipelineLink(project, head.id)}
            className="text-accent hover:underline"
          >
            #{head.id}
          </Link>{" "}
          {STATUSES[kind].label.toLowerCase()}
        </span>{" "}
        <span className="text-muted">
          for{" "}
          <Link
            href={link(project, "commit", head.sha)}
            className="font-mono text-xs text-accent hover:underline"
          >
            {head.sha.slice(0, 8)}
          </Link>
          {outdated && " (an older commit)"}
          {head.duration ? " in " + formatDuration(head.duration) : ""}
        </span>
      </p>
      <MiniGraph project={project} pipeline={head} />
    </div>
  );
}

/**
 * "Merge when pipeline succeeds": offered when the head pipeline is still
 * running and every other merge check passes; once set, it shows who set it
 * and lets members who can merge cancel it.
 */
export function AutoMerge({
  project,
  mr,
  mergeability,
  onChange,
}: {
  project: Project;
  mr: MergeRequest;
  mergeability: Mergeability;
  onChange: () => Promise<unknown>;
}) {
  const client = useQueryClient();
  const pipelines = useMrPipelines(project, mr);
  const head = headPipeline(pipelines.data, mr.sha);
  const notes = mrNotes(project.id, mr.iid);
  const notesKey = notes.key;
  const discussions = useQuery({ queryKey: notesKey, queryFn: notes.list });
  const set = autoMergeState(discussions.data);
  const refresh = () =>
    Promise.all([client.invalidateQueries({ queryKey: notesKey }), onChange()]);
  const enable = useMutation({
    mutationFn: () =>
      complete(
        api.POST(
          "/api/v1/projects/{id}/merge_requests/{iid}/merge_when_pipeline_succeeds",
          { params: { path: mrPath(project, mr) } },
        ),
      ),
    onSuccess: () => {
      toast.success("Set to merge when the pipeline succeeds.");
    },
    onError: (error) => {
      toast.error(
        error instanceof ApiFailure && error.status === 409
          ? "The pipeline has already finished. Refresh to see whether the merge request can be merged."
          : error instanceof ApiFailure && error.status === 422
            ? "Resolve the other merge checks first."
            : describeFailure(error),
      );
    },
    onSettled: refresh,
  });
  const cancel = useMutation({
    mutationFn: () =>
      complete(
        api.POST(
          "/api/v1/projects/{id}/merge_requests/{iid}/cancel_merge_when_pipeline_succeeds",
          { params: { path: mrPath(project, mr) } },
        ),
      ),
    onSuccess: () => {
      toast.success("Auto-merge canceled.");
    },
    onError: (error) => toast.error(describeFailure(error)),
    onSettled: refresh,
  });
  if (set)
    return (
      <div
        role="status"
        className="flex flex-wrap items-center gap-3 rounded-lg bg-blue-500/10 p-3"
      >
        <p className="min-w-56 flex-1 wrap-anywhere">
          Set by <strong>{set.by.name}</strong> to be merged automatically when
          the pipeline succeeds.
        </p>
        {mergeability.user_can_merge && (
          <Button
            variant="outline"
            disabled={cancel.isPending}
            onClick={() => {
              cancel.mutate();
            }}
          >
            Cancel auto-merge
          </Button>
        )}
      </div>
    );
  const otherChecksPass = mergeability.checks.every(
    (check) => check.status !== "failed" || check.name === "ci_must_pass",
  );
  if (
    !head ||
    !isActive(head.status) ||
    !mergeability.user_can_merge ||
    !otherChecksPass ||
    discussions.isPending
  )
    return null;
  return (
    <div className="flex flex-wrap items-center gap-3">
      <Button
        className="bg-blue-600 hover:bg-blue-700"
        disabled={enable.isPending}
        onClick={() => {
          enable.mutate();
        }}
      >
        Merge when pipeline succeeds
      </Button>
      <span className="text-sm text-muted">
        Pipeline #{head.id} is still running.
      </span>
    </div>
  );
}

/** `/-/merge_requests/<iid>/pipelines` */
export function MrPipelinesTab({
  project,
  mr,
}: {
  project: Project;
  mr: MergeRequest;
}) {
  const pipelines = useMrPipelines(project, mr);
  if (pipelines.isPending) return <Loading />;
  if (pipelines.isError)
    return <Retry error={pipelines.error} refetch={pipelines.refetch} />;
  if (!pipelines.data.length)
    return (
      <Panel className="grid justify-items-center gap-2 py-10 text-center">
        <h2 className="text-lg font-semibold">
          There are no pipelines for this merge request yet
        </h2>
        <p className="max-w-md text-muted">
          Pipelines run when commits are pushed to{" "}
          <code className="font-mono">{mr.source_branch}</code> and the project
          has a CI/CD configuration.
        </p>
        <Link
          href={projectLink(project, "ci", "editor")}
          className="font-medium text-accent hover:underline"
        >
          Open the pipeline editor
        </Link>
      </Panel>
    );
  return (
    <Panel className="p-0 sm:p-0">
      <ul className="divide-y divide-line" aria-label="Merge request pipelines">
        {pipelines.data.map((pipeline) => (
          <PipelineRow
            key={pipeline.id}
            project={project}
            pipeline={pipeline}
          />
        ))}
      </ul>
    </Panel>
  );
}
