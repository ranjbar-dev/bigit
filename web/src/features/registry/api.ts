"use client";
import { useQuery } from "@tanstack/react-query";
import type { Project } from "@/features/issues/model";
import { api, read } from "@/lib/api/client";
import { useLiveFallback } from "@/features/shared/events";
import { scanInProgress, type RegistryTag } from "./model";

export const registryKeys = {
  all: (project: number) => ["registry", project] as const,
  settings: (project: number) => ["registry", project, "settings"] as const,
  repositories: (project: number) =>
    ["registry", project, "repositories"] as const,
  repository: (project: number, id: number) =>
    ["registry", project, id] as const,
  tags: (project: number, id: number) =>
    ["registry", project, id, "tags"] as const,
  tag: (project: number, id: number, tag: string) =>
    ["registry", project, id, "tag", tag] as const,
  cleanup: (project: number) => ["registry", project, "cleanup"] as const,
};

export function useRegistrySettings(project: Project) {
  return useQuery({
    queryKey: registryKeys.settings(project.id),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/registry/settings", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
}

export function useRepository(project: Project, id: number) {
  return useQuery({
    queryKey: registryKeys.repository(project.id, id),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/registry/repositories/{repository_id}", {
          params: { path: { id: String(project.id), repository_id: id } },
        }),
      ),
  });
}

export function useTagDetail(
  project: Project,
  repository: number,
  tag: string,
) {
  const poll = useLiveFallback(
    ["project:" + String(project.id) + ":registry"],
    true,
  );
  return useQuery({
    queryKey: registryKeys.tag(project.id, repository, tag),
    queryFn: () =>
      read(
        api.GET(
          "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}",
          {
            params: {
              path: { id: String(project.id), repository_id: repository, tag },
            },
          },
        ),
      ),
    // Scan and signature results arrive as `project:<id>:registry` events;
    // while those are not delivered, a running scan is checked every 5 s.
    refetchInterval: (query) => {
      const data = query.state.data;
      return data &&
        (scanInProgress(data.tag.scan) ||
          data.manifests.some((entry) => scanInProgress(entry.scan)) ||
          data.tag.signature.status === "pending")
        ? poll
        : false;
    },
  });
}

export const tagsInProgress = (tags: RegistryTag[]) =>
  tags.some(
    (tag) => scanInProgress(tag.scan) || tag.signature.status === "pending",
  );
