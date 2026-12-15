"use client";
import {
  createContext,
  useContext,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import Link from "next/link";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CircleCheck, FileDiff, ListPlus, X } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import type { ThreadExtras } from "@/features/discussions/thread";
import type { Project } from "@/features/issues/model";
import type { Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import {
  loadDiffFile,
  mrKeys,
  mrNotes,
  useVersions,
  type MrNotesApi,
} from "./api";
import { mrFailure } from "./failures";
import {
  mrLink,
  mrPermissions,
  parseSuggestions,
  type DiffFile,
  type DiffLine,
  type DiffPosition,
  type Discussion,
  type MergeRequest,
  type Suggestion,
} from "./model";

type Note = Models["Note"];

type Review = {
  project: Project;
  mr: MergeRequest;
  me: number;
  notes: MrNotesApi;
  /** Notes whose suggestions are queued for one batch commit. */
  batch: number[];
  setBatch: (notes: number[]) => void;
  /** Refetches the merge request, its versions, diffs and discussions. */
  refresh: () => Promise<unknown>;
};
const ReviewContext = createContext<Review | null>(null);

export function useReview() {
  const review = useContext(ReviewContext);
  if (!review) throw new Error("useReview needs a ReviewProvider");
  return review;
}

/** Shared state of one merge request page: notes API, permissions and the suggestion batch. */
export function ReviewProvider({
  project,
  mr,
  me,
  children,
}: {
  project: Project;
  mr: MergeRequest;
  me: number;
  children: ReactNode;
}) {
  const client = useQueryClient();
  const [batch, setBatch] = useState<number[]>([]);
  const notes = useMemo(
    () => mrNotes(project.id, mr.iid),
    [project.id, mr.iid],
  );
  const value: Review = {
    project,
    mr,
    me,
    notes,
    batch,
    setBatch,
    refresh: () =>
      client
        .invalidateQueries({ queryKey: ["merge_request", project.id, mr.iid] })
        .then(() =>
          Promise.all([
            client.invalidateQueries({
              queryKey: mrKeys.discussions(project.id, mr.iid),
            }),
            client.invalidateQueries({ queryKey: mrKeys.list(project.id) }),
          ]),
        ),
  };
  return (
    <ReviewContext.Provider value={value}>{children}</ReviewContext.Provider>
  );
}

/** The lines of `file` in the version whose head is `head`, loading collapsed files. */
function usePositionLines(position: DiffPosition | null | undefined) {
  const { project, mr } = useReview();
  const versions = useVersions(project, mr.iid);
  const version = versions.data?.find(
    (v) =>
      v.head_commit_sha === position?.head_sha &&
      v.start_commit_sha === position.start_sha,
  );
  return useQuery({
    queryKey: mrKeys.part(
      project.id,
      mr.iid,
      "position-file",
      version?.id,
      position?.old_path,
      position?.new_path,
    ),
    enabled: !!position && !!version,
    staleTime: Infinity,
    queryFn: async () => {
      if (!position || !version) return null;
      const file = await loadDiffFile(
        project.id,
        mr.iid,
        { old_path: position.old_path, new_path: position.new_path },
        version.id,
      );
      return file.hunks.flatMap((hunk) => hunk.lines);
    },
  });
}

/** The index of a position's line in a file's diff lines. */
export function positionIndex(lines: DiffLine[], position: DiffPosition) {
  return lines.findIndex((line) =>
    position.new_line != null
      ? line.type !== "old" && line.new_line === position.new_line
      : line.type === "old" && line.old_line === position.old_line,
  );
}

/** A diff line, as GitLab shows it in thread context and suggestions. */
export function LineRow({ line }: { line: DiffLine }) {
  return (
    <tr
      className={cn(
        line.type === "new" && "bg-emerald-500/10",
        line.type === "old" && "bg-red-500/10",
      )}
    >
      <td className="w-10 px-2 text-right text-muted select-none">
        {line.old_line ?? ""}
      </td>
      <td className="w-10 px-2 text-right text-muted select-none">
        {line.new_line ?? ""}
      </td>
      <td className="px-2 whitespace-pre">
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
        {line.text}
      </td>
    </tr>
  );
}

/** The commented lines above a diff thread in the overview, with its file and an "outdated" label. */
export function ThreadContext({ discussion }: { discussion: Discussion }) {
  const { project, mr } = useReview();
  const position = discussion.notes[0]?.position;
  const lines = usePositionLines(position);
  if (!position) return null;
  const index = lines.data ? positionIndex(lines.data, position) : -1;
  const shown =
    index >= 0
      ? lines.data?.slice(Math.max(0, index - 3), index + 1)
      : undefined;
  const line = position.new_line ?? position.old_line;
  return (
    <div className="border-b border-line">
      <div className="flex min-w-0 flex-wrap items-center gap-2 bg-zinc-50 px-4 py-2 text-xs dark:bg-zinc-900/60">
        <FileDiff size={14} aria-hidden className="shrink-0 text-muted" />
        <Link
          href={
            mrLink(project, mr.iid, "diffs") +
            (discussion.outdated ? "" : "#" + (position.line_code ?? ""))
          }
          className="min-w-0 truncate font-mono hover:underline"
        >
          {position.new_path}
          {line != null && ":" + String(line)}
        </Link>
        {discussion.outdated && (
          <span className="rounded-full bg-amber-100 px-2 font-semibold text-amber-900 dark:bg-amber-400/15 dark:text-amber-200">
            Outdated
          </span>
        )}
      </div>
      {shown && shown.length > 0 && (
        <div className="overflow-x-auto">
          <table className="w-full font-mono text-xs leading-5">
            <caption className="sr-only">Commented lines</caption>
            <tbody>
              {shown.map((row) => (
                <LineRow key={row.line_code + row.type} line={row} />
              ))}
            </tbody>
          </table>
        </div>
      )}
    </div>
  );
}

/** The current lines a suggestion replaces (from the diff of its version). */
function replacedLines(
  lines: DiffLine[],
  position: DiffPosition,
  suggestion: Suggestion,
) {
  const index = positionIndex(lines, position);
  if (index < 0 || position.new_line == null) return [];
  const newSide = lines.filter((line) => line.type !== "old");
  const at = newSide.findIndex((line) => line.new_line === position.new_line);
  return newSide
    .slice(Math.max(0, at - suggestion.above), at + suggestion.below + 1)
    .map((line) => line.text);
}

/**
 * A suggestion in a diff note: the lines it replaces and its new lines, with
 * "Apply suggestion" and "Add suggestion to batch" for members who can push.
 */
export function SuggestionCard({
  note,
  discussion,
  suggestion,
  lines,
}: {
  note: Note;
  discussion: Discussion;
  suggestion: Suggestion;
  lines?: DiffLine[];
}) {
  const review = useReview();
  const { project, mr, me, notes, batch, setBatch } = review;
  const can = mrPermissions(project, me, mr);
  const position = note.position ?? discussion.notes[0]?.position;
  const loaded = usePositionLines(lines ? undefined : position);
  const source = lines ?? loaded.data ?? undefined;
  const old =
    position && source ? replacedLines(source, position, suggestion) : [];
  const applied = !!note.suggestion_applied_at;
  const queued = batch.includes(note.id);
  const apply = useMutation({
    mutationFn: () => notes.applySuggestion(note.id),
    onSuccess: () => {
      toast.success("Suggestion applied");
      setBatch(batch.filter((id) => id !== note.id));
    },
    onError: (error) => {
      toast.error(mrFailure(error, "suggestion"));
    },
    onSettled: review.refresh,
  });
  const blocked = applied
    ? "This suggestion has been applied."
    : discussion.outdated
      ? "This suggestion is outdated: the line changed since."
      : mr.state !== "opened"
        ? "Suggestions can only be applied to open merge requests."
        : undefined;
  return (
    <figure
      aria-label="Suggested change"
      className="mt-2 overflow-hidden rounded-lg border border-line"
    >
      <figcaption className="flex flex-wrap items-center gap-2 border-b border-line bg-zinc-50 px-3 py-1.5 text-xs font-medium dark:bg-zinc-900/60">
        <span className="min-w-0 flex-1">Suggested change</span>
        {applied && (
          <span className="inline-flex items-center gap-1 text-emerald-700 dark:text-emerald-300">
            <CircleCheck size={14} aria-hidden />
            Applied
          </span>
        )}
      </figcaption>
      <div className="overflow-x-auto">
        <table className="w-full font-mono text-xs leading-5">
          <tbody>
            {old.map((text, i) => (
              <tr key={"o" + String(i)} className="bg-red-500/10">
                <td className="w-6 px-2 text-red-700 select-none dark:text-red-300">
                  <span aria-hidden>-</span>
                  <span className="sr-only">Removed:</span>
                </td>
                <td className="px-2 whitespace-pre">{text}</td>
              </tr>
            ))}
            {suggestion.lines.map((text, i) => (
              <tr key={"n" + String(i)} className="bg-emerald-500/10">
                <td className="w-6 px-2 text-emerald-700 select-none dark:text-emerald-300">
                  <span aria-hidden>+</span>
                  <span className="sr-only">Added:</span>
                </td>
                <td className="px-2 whitespace-pre">{text}</td>
              </tr>
            ))}
            {suggestion.lines.length === 0 && (
              <tr>
                <td colSpan={2} className="px-2 text-muted">
                  The suggestion removes these lines.
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      {can.push && (
        <div className="flex flex-wrap items-center gap-2 border-t border-line px-3 py-2">
          {blocked ? (
            <span className="text-xs text-muted">{blocked}</span>
          ) : (
            <>
              <Button
                type="button"
                className="h-8 px-3 text-xs"
                disabled={apply.isPending || batch.length > 0}
                title={batch.length ? "Apply the batch instead" : undefined}
                onClick={() => {
                  apply.mutate();
                }}
              >
                {apply.isPending ? "Applying…" : "Apply suggestion"}
              </Button>
              <Button
                type="button"
                variant="outline"
                className="h-8 px-3 text-xs"
                aria-pressed={queued}
                onClick={() => {
                  setBatch(
                    queued
                      ? batch.filter((id) => id !== note.id)
                      : [...batch, note.id],
                  );
                }}
              >
                {queued ? <X /> : <ListPlus />}
                {queued ? "Remove from batch" : "Add suggestion to batch"}
              </Button>
            </>
          )}
        </div>
      )}
    </figure>
  );
}

/** The "Apply N suggestions" bar shown while a batch is queued. */
export function BatchBar() {
  const review = useReview();
  const { batch, setBatch, notes } = review;
  const apply = useMutation({
    mutationFn: () => notes.applySuggestions(batch),
    onSuccess: () => {
      toast.success(
        String(batch.length) +
          (batch.length === 1 ? " suggestion applied" : " suggestions applied"),
      );
      setBatch([]);
    },
    onError: (error) => {
      toast.error(mrFailure(error, "suggestion"));
    },
    onSettled: review.refresh,
  });
  if (!batch.length) return null;
  return (
    <div
      role="region"
      aria-label="Suggestion batch"
      className="sticky top-[calc(var(--shell-top)+0.5rem)] z-10 flex flex-wrap items-center gap-2 rounded-xl border border-indigo-500/30 bg-indigo-50 p-3 shadow-sm dark:bg-indigo-950"
    >
      <p className="min-w-0 flex-1 font-medium">
        {batch.length} {batch.length === 1 ? "suggestion" : "suggestions"} in
        the batch
      </p>
      <Button
        type="button"
        disabled={apply.isPending}
        onClick={() => {
          apply.mutate();
        }}
      >
        {apply.isPending
          ? "Applying…"
          : "Apply " +
            String(batch.length) +
            (batch.length === 1 ? " suggestion" : " suggestions")}
      </Button>
      <Button
        type="button"
        variant="ghost"
        onClick={() => {
          setBatch([]);
        }}
      >
        Discard batch
      </Button>
    </div>
  );
}

/** Thread extras for merge requests: diff context, suggestion cards and the suggestion line. */
export function useReviewExtras(
  options: {
    context?: boolean;
    /** The diff lines of the file, when the thread is shown inside the diff. */
    lines?: DiffLine[];
    file?: Pick<DiffFile, "new_path">;
  } = {},
): ThreadExtras {
  const { context = false, lines } = options;
  return {
    context: context
      ? (discussion) =>
          discussion.notes[0]?.position ? (
            <ThreadContext discussion={discussion} />
          ) : null
      : undefined,
    noteExtra: (note, discussion) => {
      if (!(note.position ?? discussion.notes[0]?.position)) return null;
      const suggestions = parseSuggestions(note.body);
      if (!suggestions.length) return null;
      return suggestions.map((suggestion, i) => (
        <SuggestionCard
          key={i}
          note={note}
          discussion={discussion}
          suggestion={suggestion}
          lines={lines}
        />
      ));
    },
    suggestion: (discussion) => {
      const position = discussion.notes[0]?.position;
      if (!position || position.new_line == null || discussion.outdated)
        return undefined;
      const line = lines?.find(
        (row) => row.type !== "old" && row.new_line === position.new_line,
      );
      return line?.text ?? (lines ? undefined : "");
    },
  };
}
