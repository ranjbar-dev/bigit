"use client";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import { api, read } from "@/lib/api/client";
import { HoverCard } from "@/components/ui/hover-card";
import { ciKeys } from "./api";
import { pipelineLink, STATUSES, statusKind } from "./model";
import { PipelinePreview } from "./previews";
import { StatusIcon } from "./status";

/**
 * A pipeline as its status icon (a spinner while it runs), linked to the
 * pipeline. Pointing at it lists the pipeline's jobs.
 */
export function PipelineStatus({
  project,
  pipeline,
}: {
  project: { id: number; full_path: string };
  pipeline: { id: number; status: string; warnings: boolean };
}) {
  const kind = statusKind(pipeline.status, { warnings: pipeline.warnings });
  return (
    <HoverCard
      label={"Jobs of pipeline #" + String(pipeline.id)}
      content={() => <PipelinePreview project={project} id={pipeline.id} />}
      className="inline-flex"
    >
      <Link
        href={pipelineLink(project, pipeline.id)}
        aria-label={"Pipeline: " + STATUSES[kind].label.toLowerCase()}
        className="inline-flex rounded-full hover:opacity-80"
      >
        <StatusIcon kind={kind} size={20} />
      </Link>
    </HoverCard>
  );
}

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
  return <PipelineStatus project={project} pipeline={pipeline} />;
}
