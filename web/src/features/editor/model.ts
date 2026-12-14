/** The largest file the API writes in one action (docs/API.md, Repository content). */
export const EDIT_LIMIT = 10 * 1024 * 1024;

const POINTER = "version https://git-lfs.github.com/spec/v1";

export const isLfsPointer = (text: string) =>
  text.startsWith(POINTER) && text.length < 1024;

/** The object a Git LFS pointer file names (`oid sha256:…`, `size …`), if it is one. */
export function lfsPointer(text: string) {
  if (!isLfsPointer(text)) return undefined;
  const oid = /^oid sha256:([0-9a-f]{64})$/m.exec(text)?.[1];
  const size = /^size (\d+)$/m.exec(text)?.[1];
  if (!oid || size === undefined) return undefined;
  return { oid, size: Number(size) };
}

export const joinPath = (directory: string, name: string) =>
  [directory, name]
    .filter(Boolean)
    .join("/")
    .replace(/\/{2,}/g, "/");

/** A repository path problem, or undefined (the server checks again). */
export function pathProblem(path: string) {
  if (!path || path.endsWith("/")) return "Enter a file name.";
  if (path.length > 4096) return "The path is too long.";
  const parts = path.split("/");
  if (
    parts.some(
      (part) =>
        !part ||
        part === "." ||
        part === ".." ||
        part === ".git" ||
        /[\p{Cc}\\]/u.test(part),
    )
  )
    return "The path " + path + " is not valid.";
  return undefined;
}
