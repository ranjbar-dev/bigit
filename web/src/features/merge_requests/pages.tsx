"use client";
import { Suspense } from "react";
import { ProjectMarkdown } from "@/features/markdown/tools";
import { Loading } from "@/components/ui/spinner";
import type { Project } from "@/features/issues/model";
import { MergeRequestDetail } from "./detail";
import { MergeRequestList } from "./list";
import { NewMergeRequest } from "./new";

/** The project's merge request pages (route already checked by `mergeRequestRoute`). */
export function MergeRequests({
  project,
  route,
}: {
  project: Project;
  route: string[];
}) {
  const [, argument, tab] = route;
  const page = !argument ? (
    <MergeRequestList project={project} />
  ) : argument === "new" ? (
    <NewMergeRequest project={project} />
  ) : (
    <MergeRequestDetail
      key={argument}
      project={project}
      iid={Number(argument)}
      tab={
        tab === "commits" || tab === "pipelines" || tab === "diffs"
          ? tab
          : "overview"
      }
    />
  );
  return (
    <ProjectMarkdown project={project.id} access={project}>
      <Suspense fallback={<Loading variant="page" />}>{page}</Suspense>
    </ProjectMarkdown>
  );
}
