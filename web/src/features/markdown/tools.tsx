"use client";
import { createContext, useContext, useMemo, type ReactNode } from "react";
import { api, read, type Models } from "@/lib/api/client";

/** The upload size the server accepts (`POST /projects/:id/uploads`). */
export const UPLOAD_LIMIT = 10 * 1024 * 1024;

/** Project-scoped editor services: server-rendered preview and uploads. */
export type MarkdownTools = {
  preview: (text: string) => Promise<string>;
  upload: (file: File) => Promise<Models["Upload"]>;
};

const Tools = createContext<MarkdownTools | null>(null);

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
  children,
}: {
  project: number;
  children: ReactNode;
}) {
  const tools = useMemo(() => projectMarkdownTools(project), [project]);
  return <Tools.Provider value={tools}>{children}</Tools.Provider>;
}
