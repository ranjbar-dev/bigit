"use client";
import { useId, useState } from "react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { AiGenerateButton, useCanStart } from "./components";
import { applyDecision, type AiResult } from "./model";

type Project = {
  id: number;
  full_path: string;
  access_level: number;
  archived: boolean;
};
type Notes = AiResult<"release_notes">;

/**
 * "Generate release notes" in the release form: summarizes the changes between
 * an earlier tag (`from_ref`) and the release's tag or branch (`to_ref`), and
 * puts the result into the form for the user to review and save. If the user
 * already wrote notes, they are asked before the text is replaced. Hidden when
 * AI assist is off here or the viewer's role may not start it.
 */
export function ReleaseNotesGenerator({
  project,
  to,
  tags,
  current,
  pristine,
  onApply,
}: {
  project: Project;
  /** The release's tag when it exists, else the branch the tag is created from. */
  to: string;
  /** Existing tags, newest first as the API lists them. */
  tags: string[];
  current: string;
  pristine: string;
  onApply: (notes: string) => void;
}) {
  const id = useId();
  const { allowed } = useCanStart(project, "release_notes");
  const earlier = tags.filter((tag) => tag !== to);
  const [from, setFrom] = useState("");
  const [pending, setPending] = useState<Notes>();
  if (!allowed) return null;
  const since = earlier.includes(from) ? from : (earlier[0] ?? "");
  return (
    <div className="grid min-w-0 gap-2">
      <div className="flex flex-wrap items-end gap-2">
        {earlier.length > 0 && (
          <label className="grid gap-1.5">
            <span className="text-sm font-medium">Changes since</span>
            <Select
              value={since}
              className="w-auto max-w-60 font-mono"
              onChange={(event) => {
                setFrom(event.target.value);
              }}
              aria-describedby={id + "-since"}
            >
              {earlier.map((tag) => (
                <option key={tag} value={tag}>
                  {tag}
                </option>
              ))}
            </Select>
          </label>
        )}
        <AiGenerateButton
          project={project}
          kind="release_notes"
          label="Generate release notes"
          request={{ target_type: "project", from_ref: since, to_ref: to }}
          disabled={!since || !to}
          disabledReason={
            !to
              ? "Choose a tag first."
              : "Release notes are generated from the changes since an earlier tag. This project has no other tag yet."
          }
          onResult={(result) => {
            if (
              applyDecision({
                description: current,
                pristine: { description: pristine },
              }) === "apply"
            )
              onApply(result.notes);
            else setPending(result);
          }}
        />
      </div>
      {earlier.length > 0 && (
        <p id={id + "-since"} className="text-xs text-muted">
          AI summarizes the commits from this tag to {to || "the release"}.
          Review the notes before you save.
        </p>
      )}
      {pending && (
        <div
          role="alertdialog"
          aria-labelledby={id + "-replace-title"}
          aria-describedby={id + "-replace-body"}
          className="grid gap-3 rounded-lg border border-amber-600/30 bg-amber-50 p-3 text-sm dark:border-amber-400/30 dark:bg-amber-400/10"
        >
          <p id={id + "-replace-title"} className="font-semibold">
            Replace your release notes with the generated notes?
          </p>
          <p id={id + "-replace-body"} className="text-muted">
            You already wrote release notes. Nothing is saved until you save the
            release.
          </p>
          <div className="flex flex-wrap gap-2">
            <Button
              type="button"
              autoFocus
              onClick={() => {
                onApply(pending.notes);
                setPending(undefined);
              }}
            >
              Replace
            </Button>
            <Button
              type="button"
              variant="outline"
              onClick={() => {
                setPending(undefined);
              }}
            >
              Keep my text
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}
