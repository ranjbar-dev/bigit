"use client";
import { Suspense } from "react";
import { Loading } from "@/components/ui/spinner";
import { NotFound } from "@/features/issues/components";
import type { Project } from "@/features/issues/model";
import { ProjectAiSettingsPage } from "./settings";
import { AiTaskDetail, AiTaskList } from "./tasks";
import { canReadAi } from "./model";

/** The project's AI pages (route already checked by `aiRoute`). */
export function AiPages({
  project,
  route,
}: {
  project: Project;
  route: string[];
}) {
  const [view, , id] = route;
  // AI tasks and settings are hidden below Reporter (the API answers 404).
  if (!canReadAi(project)) return <NotFound what="page" />;
  const page =
    view === "settings" ? (
      <ProjectAiSettingsPage project={project} />
    ) : id ? (
      <AiTaskDetail key={id} project={project} id={Number(id)} />
    ) : (
      <AiTaskList project={project} />
    );
  return <Suspense fallback={<Loading variant="page" />}>{page}</Suspense>;
}
