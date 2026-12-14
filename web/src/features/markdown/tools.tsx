"use client";
import { createContext, useContext, useMemo, type ReactNode } from "react";
import { api, read, type Models } from "@/lib/api/client";

/** The upload size the server accepts (`POST /projects/:id/uploads`). */
export const UPLOAD_LIMIT = 10 * 1024 * 1024;

/** Project-scoped editor services: server-rendered preview and uploads. */
export type MarkdownTools = {
  preview: (text: string) => Promise<string>;
  upload: (file: File) => Promise<Models["Upload"]>;
  /** The viewer's access, for `@` mention suggestions. */
  project?: { id: number; access_level: number; archived: boolean };
};

const Tools = createContext<MarkdownTools | null>(null);

/** Custom editor services (the wiki uploads attachments into its own repository). */
export const MarkdownToolsProvider = Tools.Provider;

export function useMarkdownTools() {
  return useContext(Tools);
}

export function projectMarkdownTools(project: number): MarkdownTools {
  const path = { id: String(project) };
  return {
    preview: async (text) =>
      (
        await read(
          api.POST("/api/v1/projects/{id}/preview_markdown", {
            params: { path },
            body: { text },
          }),
        )
      ).html,
    upload: (file) =>
      read(
        api.POST("/api/v1/projects/{id}/uploads", {
          params: { path, query: { filename: file.name || "file" } },
          // The endpoint takes the raw bytes as the body, not JSON.
          body: [],
          bodySerializer: () => file,
          headers: { "Content-Type": "application/octet-stream" },
        }),
      ),
  };
}

/** Gives every Markdown editor below it preview and uploads for one project. */
export function ProjectMarkdown({
  project,
  access,
  children,
}: {
  project: number;
  /** The viewer's access to the project; enables `@` mention suggestions. */
  access?: { access_level: number; archived: boolean };
  children: ReactNode;
}) {
  const level = access?.access_level;
  const archived = access?.archived;
  const tools = useMemo(
    () => ({
      ...projectMarkdownTools(project),
      ...(level === undefined
        ? {}
        : {
            project: {
              id: project,
              access_level: level,
              archived: archived ?? false,
            },
          }),
    }),
    [project, level, archived],
  );
  return <Tools.Provider value={tools}>{children}</Tools.Provider>;
}
