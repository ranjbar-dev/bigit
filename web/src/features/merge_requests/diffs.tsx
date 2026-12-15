"use client";
import {
  Fragment,
  memo,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import Link from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTheme } from "next-themes";
import {
  ChevronDown,
  ChevronRight,
  FileText,
  ListTree,
  MessageSquarePlus,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { Thread } from "@/features/discussions/thread";
import { MarkdownEditor } from "@/features/markdown/editor";
import { markdownTooLong } from "@/features/markdown/format";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { useAccount } from "@/features/auth/account";
import { describeFailure, Retry } from "@/features/shared/form";
import { Loading, Spinner } from "@/components/ui/spinner";
import { useFormat } from "@/features/shared/format";
import { link } from "@/features/repository/model";
import { api, read, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { loadDiffFile, mrKeys, useChanges, useVersions } from "./api";
import { mrFailure } from "./failures";
import {
  atLine,
  linePosition,
  mrPermissions,
  type DiffFile,
  type DiffLine,
  type DiffRefs,
  type Discussion,
} from "./model";
import { BatchBar, useReview, useReviewExtras } from "./review";

type Token = { content: string; color?: string };

/** Files rendered per step while a large diff is shown progressively. */
const STEP = 8;
/** Files with more lines than this start collapsed ("Expand file"). */
const LARGE = 800;

/**
 * The Changes tab: version selector, file tree with "viewed" checkboxes and
 * the inline (unified) diff of every file with its threads, a comment button
 * on every line and suggestions. Side-by-side view is not offered.
 */
export function Changes() {
  const { project, mr, me, notes } = useReview();
  const params = useSearchParams();
  const router = useRouter();
  const pathname = usePathname();
  const versions = useVersions(project, mr.iid);
  const versionParam = Number(params.get("diff_id")) || undefined;
  const startParam = params.get("start_sha") ?? undefined;
  const start = versions.data?.find((v) => v.head_commit_sha === startParam);
  const changes = useChanges(project, mr.iid, versionParam, start?.id);
  const discussions = useQuery({ queryKey: notes.key, queryFn: notes.list });
  const latest = versions.data?.[0];
  const isLatest =
    !!changes.data &&
    !start &&
    (!versionParam || versionParam === latest?.id) &&
    changes.data.diff_refs.head_sha === mr.diff_refs.head_sha;
  const can = mrPermissions(project, me, mr);
  const [rendered, setRendered] = useState(STEP);
  const [treeOpen, setTreeOpen] = useState(false);
  const files = changes.data?.files;
  const total = files?.length ?? 0;
  // Progressive rendering: a few files per frame until all are mounted, or
  // straight up to the file a deep link (#<file_hash>…) points at.
  useEffect(() => {
    if (!files) return;
    const hash = location.hash.slice(1);
    const target = files.findIndex((f) => hash.startsWith(f.file_hash));
    if (target >= 0) setRendered((count) => Math.max(count, target + 1));
  }, [files]);
  useEffect(() => {
    if (rendered >= total) return;
    const frame = requestAnimationFrame(() => {
      setRendered((count) => count + STEP);
    });
    return () => {
      cancelAnimationFrame(frame);
    };
  }, [rendered, total]);
  const [scrolled, setScrolled] = useState(false);
  useEffect(() => {
    if (scrolled || !files || !discussions.isSuccess) return;
    const hash = location.hash.slice(1);
    if (!hash) return;
    const element = document.getElementById(hash);
    if (element) {
      element.scrollIntoView({ block: "center" });
      setScrolled(true);
    }
  }, [files, discussions.isSuccess, rendered, scrolled]);
  const threads = useMemo(
    () =>
      (discussions.data ?? []).filter(
        (d) => !d.individual_note && !d.outdated && d.notes[0]?.position,
      ),
    [discussions.data],
  );
  const select = (diff?: number, startSha?: string) => {
    const next = new URLSearchParams();
    if (diff) next.set("diff_id", String(diff));
    if (startSha) next.set("start_sha", startSha);
    const text = next.toString();
    setRendered(STEP);
    router.push(pathname + (text ? "?" + text : ""), { scroll: false });
  };
  if (changes.isPending || versions.isPending)
    return <Loading variant="page" />;
  if (changes.isError)
    return <Retry error={changes.error} refetch={changes.refetch} />;
  if (versions.isError)
    return <Retry error={versions.error} refetch={versions.refetch} />;
  const data = changes.data;
  const viewed = data.files.filter((f) => f.viewed).length;
  const shownVersion = versionParam ?? latest?.id;
  return (
    <div className="grid min-w-0 gap-4">
      <BatchBar />
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <Button
          type="button"
          variant="outline"
          className="h-9 lg:hidden"
          aria-expanded={treeOpen}
          aria-controls="mr-file-tree"
          onClick={() => {
            setTreeOpen(!treeOpen);
          }}
        >
          <ListTree />
          {treeOpen ? "Hide file browser" : "Show file browser"}
        </Button>
        <VersionSelect
          versions={versions.data}
          target={mr.target_branch}
          version={shownVersion}
          start={start?.id}
          onChange={select}
        />
        <p className="text-sm text-muted">
          <strong className="text-zinc-950 dark:text-zinc-50">
            {data.total_files} {data.total_files === 1 ? "file" : "files"}
          </strong>{" "}
          <span className="text-emerald-700 dark:text-emerald-300">
            +{data.additions}
          </span>{" "}
          <span className="text-red-700 dark:text-red-300">
            −{data.deletions}
          </span>
          <span className="ml-3">
            {viewed}/{data.files.length} viewed
          </span>
        </p>
      </div>
      {!isLatest && (
        <Info>
          You are viewing an older version or a comparison of versions. Comments
          can only be added to the latest version.{" "}
          <button
            type="button"
            className="cursor-pointer font-medium underline"
            onClick={() => {
              select();
            }}
          >
            Show latest version
          </button>
        </Info>
      )}
      {data.overflow && (
        <Info>
          Too many changes to show: only the first {data.files.length} of{" "}
          {data.total_files} files are listed.
        </Info>
      )}
      {data.files.length === 0 ? (
        <p className="text-muted">No changes.</p>
      ) : (
        <div className="grid min-w-0 gap-4 lg:grid-cols-[16rem_minmax(0,1fr)] lg:items-start">
          <FileTree
            files={data.files}
            open={treeOpen}
            onOpen={(index) => {
              setRendered((count) => Math.max(count, index + 1));
            }}
          />
          <ol aria-label="Changed files" className="grid min-w-0 gap-4">
            {data.files.slice(0, rendered).map((file) => (
              <FileDiffView
                key={file.old_path + "\0" + file.new_path}
                file={file}
                refs={data.diff_refs}
                version={data.version_id}
                start={data.start_version_id ?? undefined}
                commentable={isLatest && can.comment}
                threads={isLatest ? threads : []}
              />
            ))}
            {rendered < data.files.length && (
              <li
                aria-live="polite"
                className="flex items-center gap-2 text-sm text-muted"
              >
                <Spinner size="sm" />
                Loading {data.files.length - rendered} more files…
              </li>
            )}
          </ol>
        </div>
      )}
    </div>
  );
}

function VersionSelect({
  versions,
  target,
  version,
  start,
  onChange,
}: {
  versions: Models["MergeRequestVersion"][];
  target: string;
  version?: number;
  start?: number;
  onChange: (version?: number, start?: string) => void;
}) {
  const format = useFormat();
  const count = versions.length;
  const name = (v: Models["MergeRequestVersion"], i: number) =>
    (i === 0 ? "latest version" : "version " + String(count - i)) +
    " · " +
    v.head_commit_sha.slice(0, 8) +
    " · " +
    format.relative(v.created_at);
  const index = Math.max(
    0,
    versions.findIndex((v) => v.id === version),
  );
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-2 text-sm">
      <span>Compare</span>
      <Select
        aria-label="Compare with"
        className="h-9 w-auto max-w-full min-w-0"
        value={start ? String(start) : ""}
        onChange={(event) => {
          const chosen = versions.find(
            (v) => v.id === Number(event.target.value),
          );
          onChange(version, chosen?.head_commit_sha);
        }}
      >
        <option value="">{target} (base)</option>
        {versions.slice(index + 1).map((v) => (
          <option key={v.id} value={v.id}>
            {name(v, versions.indexOf(v))}
          </option>
        ))}
      </Select>
      <span>and</span>
      <Select
        aria-label="Version"
        className="h-9 w-auto max-w-full min-w-0"
        value={String(version ?? "")}
        onChange={(event) => {
          const id = Number(event.target.value);
          onChange(id === versions[0]?.id ? undefined : id);
        }}
      >
        {versions.map((v, i) => (
          <option key={v.id} value={v.id}>
            {name(v, i)}
          </option>
        ))}
      </Select>
    </div>
  );
}

function fileLabel(file: DiffFile) {
  return file.renamed_file
    ? file.old_path + " → " + file.new_path
    : file.deleted_file
      ? file.old_path
      : file.new_path;
}

/** Sends a viewed change; the server answers 204 and keeps one row per file. */
function useViewed() {
  const { project, mr } = useReview();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (file: { path: string; viewed: boolean }) =>
      read(
        api.PUT("/api/v1/projects/{id}/merge_requests/{iid}/files_viewed", {
          params: { path: { id: String(project.id), iid: mr.iid } },
          body: { files: [file] },
        }),
      ),
    onMutate: (file) => {
      client.setQueriesData<Models["MergeRequestChanges"]>(
        { queryKey: mrKeys.part(project.id, mr.iid, "changes") },
        (data) =>
          data && {
            ...data,
            files: data.files.map((f) =>
              f.new_path === file.path ? { ...f, viewed: file.viewed } : f,
            ),
          },
      );
    },
    onError: (error) => {
      toast.error("The file couldn’t be marked. " + describeFailure(error));
    },
    onSettled: () =>
      client.invalidateQueries({
        queryKey: mrKeys.part(project.id, mr.iid, "changes"),
      }),
  });
}

function FileTree({
  files,
  open,
  onOpen,
}: {
  files: DiffFile[];
  open: boolean;
  onOpen: (index: number) => void;
}) {
  const viewed = useViewed();
  return (
    <nav
      id="mr-file-tree"
      aria-label="File browser"
      className={cn(
        "min-w-0 rounded-xl border border-line bg-panel p-2 shadow-xs lg:sticky lg:top-[calc(var(--shell-top)+1rem)] lg:block lg:max-h-[calc(100dvh-var(--shell-top)-2rem)] lg:overflow-y-auto",
        !open && "hidden",
      )}
    >
      <ul className="grid gap-0.5 text-sm">
        {files.map((file, index) => (
          <li key={file.file_hash} className="flex min-w-0 items-center gap-2">
            <input
              type="checkbox"
              checked={file.viewed}
              aria-label={"Viewed " + fileLabel(file)}
              onChange={(event) => {
                viewed.mutate({
                  path: file.new_path,
                  viewed: event.target.checked,
                });
              }}
              className="size-4 shrink-0 accent-indigo-600"
            />
            <a
              href={"#" + file.file_hash}
              onClick={() => {
                onOpen(index);
              }}
              className={cn(
                "min-w-0 flex-1 truncate rounded px-1 py-0.5 font-mono text-xs hover:bg-zinc-100 dark:hover:bg-zinc-800",
                file.viewed && "text-muted",
              )}
              title={fileLabel(file)}
            >
              {file.new_path.split("/").at(-1)}
            </a>
            <span className="shrink-0 font-mono text-[11px]">
              <span className="text-emerald-700 dark:text-emerald-300">
                +{file.additions}
              </span>{" "}
              <span className="text-red-700 dark:text-red-300">
                −{file.deletions}
              </span>
            </span>
          </li>
        ))}
      </ul>
    </nav>
  );
}

function statusBadges(file: DiffFile) {
  const badges: string[] = [];
  if (file.new_file) badges.push("Added");
  if (file.deleted_file) badges.push("Deleted");
  if (file.renamed_file)
    badges.push(
      file.similarity != null
        ? "Renamed (" + String(file.similarity) + "%)"
        : "Renamed",
    );
  if (
    !file.new_file &&
    !file.deleted_file &&
    file.old_mode &&
    file.new_mode &&
    file.old_mode !== file.new_mode
  )
    badges.push("Mode " + file.old_mode + " → " + file.new_mode);
  if (file.submodule) badges.push("Submodule");
  return badges;
}

/** Shiki tokens for each line of a file's hunks, from the repository highlighter. */
function useSyntax(
  path: string,
  lines: DiffLine[],
  key: unknown[],
  enabled: boolean,
) {
  const dark = useTheme().resolvedTheme === "dark";
  const text = lines.map((line) => line.text).join("\n");
  return useQuery({
    queryKey: ["diff-syntax", ...key, dark],
    enabled:
      enabled &&
      lines.length > 0 &&
      text.length < 150000 &&
      lines.length < 3000 &&
      lines.every((line) => line.text.length < 3000),
    staleTime: Infinity,
    retry: false,
    queryFn: async () =>
      ((await (
        await import("@/features/repository/highlight")
      ).highlight(path, text, dark)) ?? null) as Token[][] | null,
  });
}

const FileDiffView = memo(function FileDiffView({
  file: initial,
  refs,
  version,
  start,
  commentable,
  threads,
}: {
  file: DiffFile;
  refs: DiffRefs;
  version: number;
  start?: number;
  commentable: boolean;
  threads: Discussion[];
}) {
  const { project, mr } = useReview();
  const viewedMutation = useViewed();
  const [file, setFile] = useState(initial);
  useEffect(() => {
    setFile(initial);
  }, [initial]);
  const lines = useMemo(
    () => file.hunks.flatMap((hunk) => hunk.lines),
    [file.hunks],
  );
  const [expanded, setExpanded] = useState(
    !initial.viewed && lines.length <= LARGE,
  );
  const load = useMutation({
    mutationFn: () => loadDiffFile(project.id, mr.iid, file, version, start),
    onSuccess: (loaded) => {
      setFile(loaded);
      setExpanded(true);
    },
  });
  const fileThreads = threads.filter((d) => {
    const position = d.notes[0]?.position;
    return (
      !!position &&
      (position.new_path === file.new_path ||
        position.old_path === file.old_path)
    );
  });
  const syntax = useSyntax(
    file.new_path,
    lines,
    [version, start, file.file_hash, lines.length],
    expanded,
  );
  const label = fileLabel(file);
  const badges = statusBadges(file);
  const headId = file.file_hash;
  let body: ReactNode;
  if (file.binary) body = <Notice>Binary file not shown.</Notice>;
  else if (file.too_large)
    body = (
      <Notice>
        This file’s diff is too large to display.{" "}
        <Link
          className="text-accent hover:underline"
          href={link(project, "blob", refs.head_sha, file.new_path)}
        >
          View file @ {refs.head_sha.slice(0, 8)}
        </Link>
      </Notice>
    );
  else if (file.collapsed && !file.hunks.length)
    body = (
      <Notice>
        This diff is collapsed because it is large.{" "}
        <Button
          type="button"
          variant="outline"
          className="ml-2 h-8 px-3 text-xs"
          pending={load.isPending}
          onClick={() => {
            load.mutate();
          }}
        >
          Load diff
        </Button>
        {load.isError && (
          <span className="ml-2 text-red-700 dark:text-red-300">
            {describeFailure(load.error)}
          </span>
        )}
      </Notice>
    );
  else if (!file.hunks.length)
    body = (
      <Notice>
        {file.renamed_file
          ? "File moved without changes."
          : badges.length
            ? "Only the file mode changed."
            : "No changes to show."}
      </Notice>
    );
  else
    body = (
      <DiffTable
        file={file}
        refs={refs}
        tokens={syntax.data ?? undefined}
        commentable={commentable}
        threads={fileThreads}
        lines={lines}
      />
    );
  return (
    <li
      id={headId}
      aria-label={label}
      className="min-w-0 scroll-mt-4 overflow-hidden rounded-xl border border-line bg-panel shadow-xs"
    >
      <div className="flex min-w-0 flex-wrap items-center gap-2 border-b border-line bg-zinc-50 px-3 py-2 dark:bg-zinc-900/60">
        <button
          type="button"
          aria-expanded={expanded}
          aria-label={(expanded ? "Collapse " : "Expand ") + label}
          onClick={() => {
            setExpanded(!expanded);
          }}
          className="grid size-7 shrink-0 cursor-pointer place-items-center rounded hover:bg-zinc-200 dark:hover:bg-zinc-800"
        >
          {expanded ? <ChevronDown size={16} /> : <ChevronRight size={16} />}
        </button>
        <FileText size={15} aria-hidden className="shrink-0 text-muted" />
        <h2
          className="min-w-0 flex-[1_1_12rem] truncate font-mono text-sm"
          title={label}
        >
          {label}
        </h2>
        {badges.map((badge) => (
          <span
            key={badge}
            className="rounded-full bg-zinc-200 px-2 text-xs font-medium dark:bg-zinc-700"
          >
            {badge}
          </span>
        ))}
        <span className="font-mono text-xs">
          <span className="text-emerald-700 dark:text-emerald-300">
            +{file.additions}
          </span>{" "}
          <span className="text-red-700 dark:text-red-300">
            −{file.deletions}
          </span>
        </span>
        {fileThreads.length > 0 && (
          <span className="text-xs text-muted">
            {fileThreads.length}{" "}
            {fileThreads.length === 1 ? "thread" : "threads"}
          </span>
        )}
        <label className="flex items-center gap-1.5 text-xs">
          <input
            type="checkbox"
            checked={file.viewed}
            onChange={(event) => {
              const viewed = event.target.checked;
              setFile({ ...file, viewed });
              if (viewed) setExpanded(false);
              viewedMutation.mutate({ path: file.new_path, viewed });
            }}
            className="size-4 accent-indigo-600"
          />
          Viewed
        </label>
        {!file.deleted_file && (
          <Link
            href={link(project, "blob", refs.head_sha, file.new_path)}
            className="text-xs text-accent hover:underline"
          >
            View file
          </Link>
        )}
      </div>
      {expanded ? (
        body
      ) : (
        <button
          type="button"
          onClick={() => {
            setExpanded(true);
          }}
          className="w-full cursor-pointer px-4 py-2 text-left text-sm text-muted hover:bg-zinc-50 dark:hover:bg-zinc-900/40"
        >
          {lines.length > LARGE && !file.viewed
            ? "This file has " +
              String(lines.length) +
              " changed lines. Expand file"
            : "Expand file"}
        </button>
      )}
    </li>
  );
});

function Info({ children }: { children: ReactNode }) {
  return (
    <p className="rounded-lg border border-indigo-500/30 bg-indigo-500/5 p-3 text-sm">
      {children}
    </p>
  );
}

function Notice({ children }: { children: ReactNode }) {
  return <p className="px-4 py-3 text-sm text-muted">{children}</p>;
}

function DiffTable({
  file,
  refs,
  tokens,
  commentable,
  threads,
  lines,
}: {
  file: DiffFile;
  refs: DiffRefs;
  tokens?: Token[][];
  commentable: boolean;
  threads: Discussion[];
  lines: DiffLine[];
}) {
  const [drafting, setDrafting] = useState<string>();
  let index = 0;
  return (
    <div className="@container overflow-x-auto">
      <table className="w-full border-collapse font-mono text-xs leading-5">
        <caption className="sr-only">Changes to {fileLabel(file)}</caption>
        <thead className="sr-only">
          <tr>
            <th scope="col">Old line</th>
            <th scope="col">New line</th>
            <th scope="col">Code</th>
          </tr>
        </thead>
        <tbody>
          {file.hunks.map((hunk, h) => (
            <Fragment key={h}>
              <tr className="bg-indigo-50/70 text-muted dark:bg-indigo-400/5">
                <td className="w-12 px-2 text-right select-none">…</td>
                <td className="w-12 px-2 text-right select-none">…</td>
                <td className="px-3 py-0.5 whitespace-pre">{hunk.header}</td>
              </tr>
              {hunk.lines.map((line) => {
                const lineTokens = tokens?.[index++];
                const lineThreads = threads.filter((d) => {
                  const position = d.notes[0]?.position;
                  return !!position && atLine(position, file, line);
                });
                const key = line.line_code + line.type;
                return (
                  <Fragment key={key}>
                    <LineView
                      file={file}
                      line={line}
                      tokens={lineTokens}
                      commentable={commentable}
                      onComment={() => {
                        setDrafting(key);
                      }}
                    />
                    {lineThreads.length > 0 && (
                      <tr>
                        <td
                          colSpan={3}
                          className="border-y border-line bg-zinc-50/60 p-0 font-sans text-sm leading-normal whitespace-normal dark:bg-zinc-900/30"
                        >
                          {/* Threads stay in view while the code scrolls sideways. */}
                          <div className="sticky left-0 w-[100cqw] p-2 sm:p-3">
                            <div className="grid max-w-3xl gap-2">
                              {lineThreads.map((discussion) => (
                                <InlineThread
                                  key={discussion.id}
                                  discussion={discussion}
                                  lines={lines}
                                />
                              ))}
                            </div>
                          </div>
                        </td>
                      </tr>
                    )}
                    {drafting === key && (
                      <tr>
                        <td
                          colSpan={3}
                          className="border-y border-line bg-zinc-50/60 p-0 font-sans text-sm leading-normal whitespace-normal dark:bg-zinc-900/30"
                        >
                          {/* Threads stay in view while the code scrolls sideways. */}
                          <div className="sticky left-0 w-[100cqw] p-2 sm:p-3">
                            <NewDiffThread
                              refs={refs}
                              file={file}
                              line={line}
                              onDone={() => {
                                setDrafting(undefined);
                              }}
                            />
                          </div>
                        </td>
                      </tr>
                    )}
                  </Fragment>
                );
              })}
            </Fragment>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function lineNumber(line: DiffLine) {
  return line.type === "old" ? line.old_line : line.new_line;
}

function LineView({
  file,
  line,
  tokens,
  commentable,
  onComment,
}: {
  file: DiffFile;
  line: DiffLine;
  tokens?: Token[];
  commentable: boolean;
  onComment: () => void;
}) {
  const number = lineNumber(line);
  const anchor = line.line_code;
  return (
    <tr
      id={anchor}
      className={cn(
        "group scroll-mt-24 target:outline-2 target:outline-indigo-500",
        line.type === "new" && "bg-emerald-500/10",
        line.type === "old" && "bg-red-500/10",
      )}
    >
      <td className="relative w-12 text-right align-top text-muted select-none">
        {commentable && (
          <button
            type="button"
            aria-label={
              "Add a comment to " +
              (line.type === "old" ? "old" : "new") +
              " line " +
              String(number ?? "") +
              " of " +
              file.new_path
            }
            onClick={onComment}
            className="absolute top-0 left-0.5 z-10 grid size-6 cursor-pointer place-items-center rounded bg-indigo-600 text-white opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
          >
            <MessageSquarePlus size={12} aria-hidden />
          </button>
        )}
        {line.old_line != null && line.type !== "new" ? (
          // The whole cell is the target (WCAG 2.5.8, 24 px).
          <a href={"#" + anchor} className="block min-h-6 px-2 hover:underline">
            {line.old_line}
          </a>
        ) : null}
      </td>
      <td className="w-12 text-right align-top text-muted select-none">
        {line.new_line != null && line.type !== "old" ? (
          <a href={"#" + anchor} className="block min-h-6 px-2 hover:underline">
            {line.new_line}
          </a>
        ) : null}
      </td>
      <td className="px-3 whitespace-pre">
        <span aria-hidden className="select-none">
          {line.type === "new" ? "+" : line.type === "old" ? "-" : " "}
        </span>
        <span className="sr-only">
          {line.type === "new"
            ? "Added: "
            : line.type === "old"
              ? "Removed: "
              : ""}
        </span>
        {tokens
          ? tokens.map((token, i) => (
              <span key={i} style={{ color: token.color }}>
                {token.content}
              </span>
            ))
          : line.text}
        {line.no_newline && (
          <span className="ml-2 text-muted" title="No newline at end of file">
            ⏎̸<span className="sr-only">No newline at end of file</span>
          </span>
        )}
      </td>
    </tr>
  );
}

function InlineThread({
  discussion,
  lines,
}: {
  discussion: Discussion;
  lines: DiffLine[];
}) {
  const { project, mr, me, notes } = useReview();
  const can = mrPermissions(project, me, mr);
  const extras = useReviewExtras({ lines });
  const account = useAccount().data;
  if (!account) return null;
  return (
    <Thread
      as="div"
      discussion={discussion}
      api={notes}
      me={account}
      can={{
        comment: can.comment,
        resolve: can.resolve,
        moderate: can.moderate,
      }}
      extras={extras}
    />
  );
}

function NewDiffThread({
  refs,
  file,
  line,
  onDone,
}: {
  refs: DiffRefs;
  file: DiffFile;
  line: DiffLine;
  onDone: () => void;
}) {
  const { notes } = useReview();
  const client = useQueryClient();
  const [body, setBody] = useState("");
  useUnsavedChanges(body.trim().length > 0);
  const create = useMutation({
    mutationFn: () => notes.createDiff(body, linePosition(refs, file, line)),
    onSuccess: async () => {
      setBody("");
      onDone();
      await client.invalidateQueries({ queryKey: notes.key });
    },
    onError: (error) => {
      toast.error(
        "Your comment couldn’t be posted. " + mrFailure(error, "comment"),
      );
    },
  });
  const ready = body.trim().length > 0 && !markdownTooLong(body);
  const number = lineNumber(line);
  return (
    <form
      aria-label={"Comment on line " + String(number ?? "")}
      className="grid max-w-3xl gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        if (ready && !create.isPending) create.mutate();
      }}
    >
      <MarkdownEditor
        label={"Comment on line " + String(number ?? "")}
        hideLabel
        value={body}
        onChange={setBody}
        onSubmit={() => {
          if (ready && !create.isPending) create.mutate();
        }}
        placeholder="Write a comment or drag your files here…"
        autoFocus
        disabled={create.isPending}
        suggestion={line.type === "old" ? undefined : line.text}
      />
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={!ready || create.isPending}>
          {create.isPending ? "Starting thread…" : "Start a thread"}
        </Button>
        <Button
          type="button"
          variant="ghost"
          onClick={() => {
            setBody("");
            onDone();
          }}
        >
          Cancel
        </Button>
      </div>
    </form>
  );
}
