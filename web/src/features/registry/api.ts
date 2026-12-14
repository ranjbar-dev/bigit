"use client";
import { useQuery } from "@tanstack/react-query";
import type { Project } from "@/features/issues/model";
import { api, read } from "@/lib/api/client";
import { scanInProgress, type RegistryTag, type TagDetail } from "./model";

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

/** Poll every 5 s while a scan is queued or running (there is no registry event topic). */
export const SCAN_POLL_MS = 5000;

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
    refetchInterval: (query) => {
      const data: TagDetail | undefined = query.state.data;
      return data &&
        (scanInProgress(data.tag.scan) ||
          data.manifests.some((entry) => scanInProgress(entry.scan)) ||
          data.tag.signature.status === "pending")
        ? SCAN_POLL_MS
        : false;
    },
  });
}

export const tagsInProgress = (tags: RegistryTag[]) =>
  tags.some(
    (tag) => scanInProgress(tag.scan) || tag.signature.status === "pending",
  );
