"use client";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import { api, read } from "@/lib/api/client";
import { ciKeys } from "./api";
import { pipelineLink, STATUSES, statusKind } from "./model";
import { StatusIcon } from "./status";

/**
 * GitLab's commit pipeline status: the newest pipeline of a commit as a status
 * icon that links to the pipeline. Shows nothing while it loads, when the
 * commit has no pipeline and when pipelines can't be read (CI disabled, no
 * access). Live on repository pages: `project:<id>:pipelines` refetches it.
 */
export function CommitPipeline({
  project,
  sha,
}: {
  project: { id: number; full_path: string };
  sha: string;
}) {
  const pipelines = useQuery({
    queryKey: ciKeys.sha(project.id, sha),
    retry: false,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/pipelines", {
          params: {
            path: { id: String(project.id) },
            query: { sha, per_page: 1 },
          },
        }),
      ),
  });
  const pipeline = pipelines.data?.[0];
  if (!pipeline) return null;
  const kind = statusKind(pipeline.status, { warnings: pipeline.warnings });
  const label = "Pipeline: " + STATUSES[kind].label.toLowerCase();
  return (
    <Link
      href={pipelineLink(project, pipeline.id)}
      title={label}
      aria-label={label}
      className="inline-flex rounded-full hover:opacity-80"
    >
      <StatusIcon kind={kind} size={20} />
    </Link>
  );
}
