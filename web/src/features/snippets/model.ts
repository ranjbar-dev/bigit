import type { Models } from "@/lib/api/client";

export type Snippet = Models["Snippet"];
export type FileAction = Models["SnippetFileAction"];

/** One file in the snippet form. `original` is its path when the form opened (absent for new files). */
export type EditorFile = {
  key: string;
  original?: string;
  path: string;
  content: string;
  /** The content when the form opened (undefined until loaded for existing files). */
  saved?: string;
};

export const MAX_FILES = 10;
export const MAX_FILE_BYTES = 1024 * 1024;
const encoder = new TextEncoder();

/** The first problem with the files, or undefined when they can be saved. */
export function fileProblem(files: EditorFile[]) {
  if (!files.length) return "A snippet needs at least one file.";
  if (files.length > MAX_FILES)
    return "A snippet can have at most " + String(MAX_FILES) + " files.";
  const seen = new Set<string>();
  for (const file of files) {
    const name = file.path.trim();
    if (!name) return "Every file needs a name.";
    if (name.includes("/") || name.includes("\\"))
      return "File names can’t contain slashes: " + name;
    if (name === "." || name === ".." || /[\p{Cc}]/u.test(name))
      return "“" + name + "” is not a valid file name.";
    if (seen.has(name)) return "Two files are named " + name + ".";
    seen.add(name);
    if (encoder.encode(file.content).length > MAX_FILE_BYTES)
      return name + " is larger than 1 MiB.";
  }
  return undefined;
}

/**
 * The file actions that turn the saved files into the edited ones (one
 * commit): removed files are deleted, new ones created, renamed ones moved
 * (with their new content) and changed ones updated. Unchanged files, and
 * files whose content was never loaded, send no content.
 */
export function fileActions(
  files: EditorFile[],
  saved: string[],
): FileAction[] {
  const kept = new Set(files.map((file) => file.original).filter(Boolean));
  const deletes: FileAction[] = saved
    .filter((path) => !kept.has(path))
    .map((path) => ({ action: "delete", file_path: path }));
  const moves: FileAction[] = [];
  const updates: FileAction[] = [];
  const creates: FileAction[] = [];
  for (const file of files) {
    const path = file.path.trim();
    if (!file.original)
      creates.push({
        action: "create",
        file_path: path,
        content: file.content,
      });
    else if (file.original !== path)
      moves.push({
        action: "move",
        file_path: path,
        previous_path: file.original,
        ...(file.saved === undefined ? {} : { content: file.content }),
      });
    else if (file.saved !== undefined && file.content !== file.saved)
      updates.push({
        action: "update",
        file_path: path,
        content: file.content,
      });
  }
  // Deletes and moves first, so a new file may take a freed name.
  return [...deletes, ...moves, ...updates, ...creates];
}

export function snippetLink(
  snippet: Pick<Snippet, "id" | "project_id">,
  projectPath?: string,
) {
  return projectPath
    ? "/" + projectPath + "/-/snippets/" + String(snippet.id)
    : "/-/snippets/" + String(snippet.id);
}

/** Who may edit or delete: the author, or a project Maintainer+ for project snippets. */
export function canManage(
  snippet: Pick<Snippet, "author" | "project_id">,
  me: number | undefined,
  project?: Pick<Models["Project"], "access_level" | "archived">,
) {
  if (project?.archived) return false;
  if (snippet.author.id === me) return true;
  return !!project && project.access_level >= 40;
}
