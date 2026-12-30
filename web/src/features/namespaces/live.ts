"use client";
import { useEffect } from "react";
import { isActive } from "@/features/ci/model";
import { useLive } from "@/features/live/live";
import { useLiveFallback } from "@/features/shared/events";
import type { Resource } from "./list";

/**
 * Keeps the pipeline icons of listed projects current: every project's
 * `pipelines` area refetches the list. While a listed pipeline runs and the
 * stream does not carry all of them (more projects than it takes, or it is
 * down), the list is read again every few seconds instead.
 */
export function useLiveProjects({
  items,
  refetch,
}: {
  items: Resource[];
  refetch: (options: { cancelRefetch: boolean }) => Promise<unknown>;
}) {
  const projects = items.filter((item) => "visibility" in item);
  const topics = projects.map(
    (project) => "project:" + String(project.id) + ":pipelines",
  );
  useLive(topics);
  const poll = useLiveFallback(
    topics,
    projects.some(
      (project) =>
        project.last_pipeline && isActive(project.last_pipeline.status),
    ),
  );
  useEffect(() => {
    if (!poll) return;
    const timer = setInterval(() => {
      if (document.visibilityState === "visible")
        void refetch({ cancelRefetch: false });
    }, poll);
    return () => {
      clearInterval(timer);
    };
  }, [poll, refetch]);
}
