"use client";
import {
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { toast } from "sonner";
import { api, ApiFailure, failure, read } from "@/lib/api/client";
import { describeFailure } from "@/features/shared/form";
import { useLiveUpdates } from "@/features/shared/events";
import type { Job, Pipeline, PipelineFilters } from "./model";

type ProjectRef = { id: number };

export const ciKeys = {
  all: (project: number) => ["ci", project] as const,
  pipelines: (project: number, filters?: PipelineFilters) =>
    filters
      ? (["ci", project, "pipelines", filters] as const)
      : (["ci", project, "pipelines"] as const),
  pipeline: (project: number, id: number) =>
    ["ci", project, "pipeline", id] as const,
  jobs: (project: number, pipeline: number, retried = false) =>
    ["ci", project, "pipeline", pipeline, "jobs", retried] as const,
  job: (project: number, id: number) => ["ci", project, "job", id] as const,
  artifacts: (project: number, job: number, path: string) =>
    ["ci", project, "job", job, "artifacts", path] as const,
  mr: (project: number, iid: number) =>
    ["ci", project, "merge_request", iid] as const,
  sha: (project: number, sha: string) => ["ci", project, "sha", sha] as const,
};

const path = (project: ProjectRef) => ({ id: String(project.id) });
export const PIPELINES_PER_PAGE = 20;

export const DEFAULT_CI_CONFIG = ".bigit-ci.yml";
/** Read when the configured file does not exist (CI_SPEC §1). */
export const FALLBACK_CI_CONFIG = ".gitlab-ci.yml";

/**
 * The CI configuration file at `ref`, as the server finds it: the project's
 * configured path (Maintainers can read it; `.bigit-ci.yml` otherwise), then
 * `.gitlab-ci.yml`. Without either, `path` is the configured one and `file`
 * is undefined.
 */
export async function findCiConfig(
  project: ProjectRef & { access_level: number },
  ref: string,
) {
  const settings =
    project.access_level >= 40
      ? await api.GET("/api/v1/projects/{id}/ci/settings", {
          params: { path: path(project) },
        })
      : undefined;
  const configured = settings?.data?.ci_config_path || DEFAULT_CI_CONFIG;
  for (const candidate of new Set([configured, FALLBACK_CI_CONFIG])) {
    const { response, data, error } = await api.GET(
      "/api/v1/projects/{id}/repository/files/{path}",
      {
        params: {
          path: { ...path(project), path: candidate },
          query: { ref },
        },
      },
    );
    if (response.status === 404) continue;
    if (!response.ok || !data) throw failure(response, error);
    return { path: candidate, file: data };
  }
  return { path: configured, file: undefined };
}

/** The pipeline list, newest first, with `before=<id>` keyset pages. */
export function usePipelines(project: ProjectRef, filters: PipelineFilters) {
  const query = useInfiniteQuery({
    queryKey: ciKeys.pipelines(project.id, filters),
    initialPageParam: 0,
    queryFn: async ({ pageParam }) => {
      const { response, data, error } = await api.GET(
        "/api/v1/projects/{id}/pipelines",
        {
          params: {
            path: path(project),
            query: {
              status: filters.status,
              ref: filters.ref,
              source: filters.source,
              username: filters.username,
              before: pageParam || undefined,
              per_page: PIPELINES_PER_PAGE,
            },
          },
        },
      );
      if (!response.ok || !data) throw failure(response, error);
      return data;
    },
    getNextPageParam: (page) =>
      page.length === PIPELINES_PER_PAGE ? page.at(-1)?.id : undefined,
  });
  return {
    ...query,
    items: query.data?.pages.flat() ?? [],
  };
}

export function usePipeline(project: ProjectRef, id: number, enabled = true) {
  return useQuery({
    queryKey: ciKeys.pipeline(project.id, id),
    enabled,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/pipelines/{pipeline_id}", {
          params: { path: { ...path(project), pipeline_id: id } },
        }),
      ),
  });
}

export function usePipelineJobs(
  project: ProjectRef,
  pipeline: number,
  options: { retried?: boolean; enabled?: boolean } = {},
) {
  const retried = options.retried ?? false;
  return useQuery({
    queryKey: ciKeys.jobs(project.id, pipeline, retried),
    enabled: options.enabled ?? true,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/pipelines/{pipeline_id}/jobs", {
          params: {
            path: { ...path(project), pipeline_id: pipeline },
            query: retried ? { include_retried: true } : undefined,
          },
        }),
      ),
  });
}

export function useJob(project: ProjectRef, id: number) {
  return useQuery({
    queryKey: ciKeys.job(project.id, id),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/jobs/{job_id}", {
          params: { path: { ...path(project), job_id: id } },
        }),
      ),
  });
}

/**
 * Refetches a pipeline and its jobs when the server reports a change
 * (`pipeline:<id>`: `updated`, `jobs`), on `resync` and after reconnects.
 */
export function useLivePipelines(project: ProjectRef, ids: number[]) {
  const client = useQueryClient();
  useLiveUpdates(
    ids.map((id) => "pipeline:" + String(id)),
    ({ topic }) => {
      if (topic === "*") {
        void client.invalidateQueries({ queryKey: ciKeys.all(project.id) });
        return;
      }
      const id = Number(topic.slice("pipeline:".length));
      void client.invalidateQueries({
        queryKey: ciKeys.pipeline(project.id, id),
      });
      void client.invalidateQueries({
        queryKey: ciKeys.pipelines(project.id),
      });
    },
  );
}

/** Messages for job and pipeline actions (409: already retried or running). */
export function actionFailure(error: unknown, action: string) {
  if (error instanceof ApiFailure) {
    if (error.status === 409)
      return action === "delete"
        ? "A pipeline that is still running can’t be deleted. Cancel it first."
        : action === "erase"
          ? "A running job can’t be erased."
          : "This " +
            (action.includes("pipeline") ? "pipeline" : "job") +
            " has changed in the meantime. Reload to see its current state.";
    if (error.status === 403)
      return (
        "You don’t have permission to " +
        action.replace(/ (job|pipeline)$/, "") +
        " on this ref."
      );
  }
  return describeFailure(error);
}

export type JobAction = "retry" | "cancel" | "play" | "erase";

/** Retry, cancel, play or erase a job; refreshes its pipeline. */
export function useJobAction(project: ProjectRef) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: async ({
      job,
      action,
    }: {
      job: Pick<Job, "id">;
      action: JobAction;
    }) => {
      const params = { params: { path: { ...path(project), job_id: job.id } } };
      switch (action) {
        case "retry":
          return read(
            api.POST("/api/v1/projects/{id}/jobs/{job_id}/retry", params),
          );
        case "cancel":
          return read(
            api.POST("/api/v1/projects/{id}/jobs/{job_id}/cancel", params),
          );
        case "play":
          return read(
            api.POST("/api/v1/projects/{id}/jobs/{job_id}/play", params),
          );
        case "erase":
          return read(
            api.POST("/api/v1/projects/{id}/jobs/{job_id}/erase", params),
          );
      }
    },
    onSuccess: (job, { action }) => {
      client.setQueryData(ciKeys.job(project.id, job.id), job);
      toast.success(
        action === "retry"
          ? "Job " + job.name + " retried"
          : action === "cancel"
            ? "Cancel requested for " + job.name
            : action === "play"
              ? "Job " + job.name + " started"
              : "Job " + job.name + " erased",
      );
      void client.invalidateQueries({ queryKey: ciKeys.all(project.id) });
    },
    onError: (error, { action }) => {
      toast.error(actionFailure(error, action + " job"));
    },
  });
}

/** Retry the failed jobs of a pipeline, or cancel it. */
export function usePipelineAction(project: ProjectRef) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: async ({
      pipeline,
      action,
    }: {
      pipeline: Pick<Pipeline, "id">;
      action: "retry" | "cancel";
    }) => {
      const params = {
        params: { path: { ...path(project), pipeline_id: pipeline.id } },
      };
      return action === "retry"
        ? read(
            api.POST(
              "/api/v1/projects/{id}/pipelines/{pipeline_id}/retry",
              params,
            ),
          )
        : read(
            api.POST(
              "/api/v1/projects/{id}/pipelines/{pipeline_id}/cancel",
              params,
            ),
          );
    },
    onSuccess: (pipeline, { action }) => {
      client.setQueryData(ciKeys.pipeline(project.id, pipeline.id), pipeline);
      toast.success(
        action === "retry"
          ? "Retrying the failed jobs of pipeline #" + String(pipeline.id)
          : "Canceling pipeline #" + String(pipeline.id),
      );
      void client.invalidateQueries({ queryKey: ciKeys.all(project.id) });
    },
    onError: (error, { action }) => {
      toast.error(actionFailure(error, action + " pipeline"));
    },
  });
}
