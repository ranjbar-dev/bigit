"use client";
import { Suspense } from "react";
import { Loading } from "@/components/ui/spinner";
import type { Group, Project } from "@/features/issues/model";
import { ArtifactsBrowser } from "./artifacts";
import { CiLint, PipelineEditor } from "./editor";
import { JobPage, RawTrace } from "./job";
import { PipelineDetail } from "./pipeline";
import { NewPipeline, PipelineList } from "./pipelines";
import { ScheduleForm, ScheduleList } from "./schedules";
import { GroupCiSettings, ProjectCiSettings } from "./settings";

/** The project's CI/CD pages (route already checked by `ciRoute`). */
export function CiPages({
  project,
  route,
}: {
  project: Project;
  route: string[];
}) {
  const [view, argument, action, , ...rest] = route;
  let page;
  if (view === "settings") page = <ProjectCiSettings project={project} />;
  else if (view === "pipelines")
    page = !argument ? (
      <PipelineList project={project} />
    ) : argument === "new" ? (
      <NewPipeline project={project} />
    ) : (
      <PipelineDetail
        key={argument}
        project={project}
        id={Number(argument)}
        tab={
          action === "builds" ||
          action === "failures" ||
          action === "test_report"
            ? action
            : "pipeline"
        }
      />
    );
  else if (view === "jobs")
    page =
      action === "raw" ? (
        <RawTrace project={project} id={Number(argument)} />
      ) : action === "artifacts" ? (
        <ArtifactsBrowser
          key={rest.join("/")}
          project={project}
          id={Number(argument)}
          path={rest.join("/")}
        />
      ) : (
        <JobPage key={argument} project={project} id={Number(argument)} />
      );
  else if (view === "pipeline_schedules")
    page = !argument ? (
      <ScheduleList project={project} />
    ) : argument === "new" ? (
      <ScheduleForm project={project} />
    ) : (
      <ScheduleForm key={argument} project={project} id={Number(argument)} />
    );
  else
    page =
      argument === "lint" ? (
        <CiLint project={project} />
      ) : (
        <PipelineEditor project={project} />
      );
  return <Suspense fallback={<Loading variant="page" />}>{page}</Suspense>;
}

export function GroupCiPages({ group }: { group: Group }) {
  return <GroupCiSettings group={group} />;
}
