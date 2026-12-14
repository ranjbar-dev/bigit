"use client";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import { Rocket } from "lucide-react";
import { Button } from "@/components/ui/button";
import { api, ApiFailure, type Models } from "@/lib/api/client";
import { releaseLink } from "./model";

/**
 * The tags of the project's newest 100 releases (one request shared by every
 * row of the tags page).
 */
function useReleaseTags(project: Models["Project"]) {
  return useQuery({
    queryKey: ["releases", project.id, "tags"],
    enabled: project.access_level >= 20 || project.visibility === "internal",
    queryFn: async () => {
      const { response, data } = await api.GET(
        "/api/v1/projects/{id}/releases",
        {
          params: {
            path: { id: String(project.id) },
            query: { per_page: 100 },
          },
        },
      );
      if (!response.ok || !data) throw new ApiFailure(response.status);
      return new Set(data.map((release) => release.tag_name));
    },
  });
}

/** A tag row's release action: open its release, or create one (Developer+). */
export function TagRelease({
  project,
  tag,
}: {
  project: Models["Project"];
  tag: string;
}) {
  const tags = useReleaseTags(project);
  if (!tags.data) return null;
  if (tags.data.has(tag))
    return (
      <Button asChild variant="outline">
        <Link href={releaseLink(project, tag)} aria-label={"Release " + tag}>
          <Rocket />
          Release
        </Link>
      </Button>
    );
  if (project.access_level < 30 || project.archived) return null;
  return (
    <Button asChild variant="outline">
      <Link
        href={
          releaseLink(project, "new") +
          "?" +
          new URLSearchParams({ tag_name: tag }).toString()
        }
        aria-label={"Create release for " + tag}
      >
        Create release
      </Link>
    </Button>
  );
}
