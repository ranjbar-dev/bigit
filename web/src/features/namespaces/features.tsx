"use client";
import { useContext, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  Alert,
  describeFailure,
  ReadOnlySession,
  Retry,
} from "@/features/shared/form";
import { useHydrated } from "@/features/shared/hydrated";
import { isNotFound } from "@/features/issues/model";
import { registryKeys } from "@/features/registry/api";
import { api, read, type Models } from "@/lib/api/client";

type Project = Models["Project"];
type Feature = "wiki" | "snippets" | "registry" | "packages" | "lfs";

const LABELS: Record<Feature, { label: string; hint: string }> = {
  wiki: {
    label: "Wiki",
    hint: "Pages for project documentation. When off, the wiki and its Git repository are not found.",
  },
  snippets: {
    label: "Snippets",
    hint: "Share code and text with others outside the project's repository.",
  },
  registry: {
    label: "Container registry",
    hint: "Every project can have its own space to store its container images.",
  },
  packages: {
    label: "Package registry",
    hint: "Every project can have its own space to store its packages.",
  },
  lfs: {
    label: "Git Large File Storage (LFS)",
    hint: "Manages large files such as audio, video and graphics files.",
  },
};

export const featureKeys = {
  packages: (project: number) => ["packages", project, "settings"] as const,
  lfs: (project: number) => ["lfs", project] as const,
};

/**
 * The project feature switches of Settings > General (Maintainer+): the wiki
 * and snippets on the project, the registries and LFS on their own endpoints.
 * A feature whose settings answer 404 (off for the instance) is left out.
 */
export function ProjectFeatures({ project }: { project: Project }) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const path = { path: { id: String(project.id) } };
  const registry = useQuery({
    queryKey: registryKeys.settings(project.id),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/registry/settings", { params: path }),
      ),
  });
  const packages = useQuery({
    queryKey: featureKeys.packages(project.id),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/packages/settings", { params: path }),
      ),
  });
  const lfs = useQuery({
    queryKey: featureKeys.lfs(project.id),
    queryFn: () => read(api.GET("/api/v1/projects/{id}/lfs", { params: path })),
  });
  const [draft, setDraft] = useState<Partial<Record<Feature, boolean>>>({});
  const [saving, setSaving] = useState(false);
  const readOnly = useContext(ReadOnlySession);
  const [error, setError] = useState("");
  const saved: Partial<Record<Feature, boolean>> = {
    wiki: project.wiki_enabled ?? true,
    snippets: project.snippets_enabled ?? true,
    registry: registry.data?.registry_enabled,
    packages: packages.data?.packages_enabled,
    lfs: lfs.data?.lfs_enabled,
  };
  const queries = { registry, packages, lfs };
  const value = (feature: Feature) => draft[feature] ?? saved[feature];
  const changes = (Object.keys(draft) as Feature[]).filter(
    (feature) => draft[feature] !== saved[feature],
  );

  async function save() {
    setSaving(true);
    setError("");
    try {
      const body: Models["UpdateProject"] = {};
      if (changes.includes("wiki")) body.wiki_enabled = value("wiki");
      if (changes.includes("snippets"))
        body.snippets_enabled = value("snippets");
      if (Object.keys(body).length) {
        const updated = await read(
          api.PATCH("/api/v1/projects/{id}", {
            params: { path: { id: project.id } },
            body,
          }),
        );
        client.setQueryData(["resource", updated.full_path], updated);
      }
      if (changes.includes("registry"))
        client.setQueryData(
          registryKeys.settings(project.id),
          await read(
            api.PUT("/api/v1/projects/{id}/registry/settings", {
              params: path,
              body: { registry_enabled: value("registry") },
            }),
          ),
        );
      if (changes.includes("packages"))
        client.setQueryData(
          featureKeys.packages(project.id),
          await read(
            api.PUT("/api/v1/projects/{id}/packages/settings", {
              params: path,
              body: { packages_enabled: value("packages") ?? true },
            }),
          ),
        );
      if (changes.includes("lfs"))
        client.setQueryData(
          featureKeys.lfs(project.id),
          await read(
            api.PUT("/api/v1/projects/{id}/lfs", {
              params: path,
              body: { lfs_enabled: value("lfs") ?? true },
            }),
          ),
        );
      setDraft({});
      toast.success("Project features saved.");
    } catch (failure) {
      setError(describeFailure(failure));
    } finally {
      setSaving(false);
    }
  }

  return (
    <form
      method="post"
      aria-label="Project features"
      className="grid max-w-2xl gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        if (changes.length && !saving && !readOnly) void save();
      }}
    >
      <fieldset disabled={saving || readOnly} className="grid min-w-0 gap-4">
        <legend className="mb-2 font-semibold">Project features</legend>
        {(Object.keys(LABELS) as Feature[]).map((feature) => {
          const query =
            feature in queries
              ? queries[feature as keyof typeof queries]
              : null;
          if (query?.isPending)
            return (
              <p key={feature} className="text-sm text-muted">
                Loading {LABELS[feature].label}…
              </p>
            );
          if (query?.isError)
            return isNotFound(query.error) ? null : (
              <div key={feature} className="grid gap-2">
                <p className="font-medium">{LABELS[feature].label}</p>
                <Retry error={query.error} refetch={query.refetch} />
              </div>
            );
          return (
            <label key={feature} className="flex items-start gap-2.5">
              <input
                type="checkbox"
                role="switch"
                className="mt-1 size-4 accent-indigo-600"
                checked={value(feature) ?? false}
                onChange={(event) => {
                  setDraft({ ...draft, [feature]: event.target.checked });
                }}
              />
              <span className="grid">
                <span className="font-medium">{LABELS[feature].label}</span>
                <span className="text-sm text-muted">
                  {LABELS[feature].hint}
                </span>
              </span>
            </label>
          );
        })}
      </fieldset>
      {error && <Alert>{error}</Alert>}
      <div>
        <Button
          type="submit"
          disabled={!hydrated || saving || readOnly || !changes.length}
        >
          {saving ? "Saving…" : "Save changes"}
        </Button>
      </div>
    </form>
  );
}
