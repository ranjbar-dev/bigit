"use client";
import { useId, useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { CircleCheck, CircleX, Sparkles, Wrench, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import {
  AiActionButton,
  AiChip,
  AiGenerateButton,
  useCanStart,
} from "./components";
import type { AiResult } from "./model";

type Project = {
  id: number;
  full_path: string;
  access_level: number;
  archived: boolean;
};

/** "Fix with AI" on a failed job: the bot opens a draft merge request on the job's ref. */
export function FixWithAi({
  project,
  job,
}: {
  project: Project;
  job: { id: number; status: string };
}) {
  if (job.status !== "failed") return null;
  return (
    <AiActionButton
      project={project}
      kind="fix_pipeline"
      target={{ type: "ci_job", id: job.id }}
      label="Fix with AI"
      icon={<Wrench />}
    />
  );
}

/** The most the server accepts for a configuration to convert. */
export const CONVERT_LIMIT = 128 * 1024;

type Conversion = AiResult<"ci_convert">;

/**
 * Pipeline editor: "Convert CI config" proposes a `.bigit-ci.yml` from a
 * GitLab CI or GitHub Actions configuration (`ci_convert`). The proposal, its
 * notes and its lint result are shown; it reaches the editor only when the
 * user accepts it (and still has to be committed).
 */
export function CiConvertDialog({
  project,
  dirty,
  onAccept,
  className = "mb-2 h-9",
}: {
  project: Project;
  dirty: boolean;
  onAccept: (yaml: string) => void;
  className?: string;
}) {
  const { allowed } = useCanStart(project, "ci_convert");
  const [open, setOpen] = useState(false);
  const [from, setFrom] = useState<"gitlab" | "github">("gitlab");
  const [content, setContent] = useState("");
  const [result, setResult] = useState<Conversion>();
  const id = useId();
  if (!allowed) return null;
  const bytes = new TextEncoder().encode(content).length;
  const tooLong = bytes > CONVERT_LIMIT;
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
      }}
    >
      <Dialog.Trigger asChild>
        <Button type="button" variant="outline" className={className}>
          <Sparkles />
          Convert CI config
        </Button>
      </Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid max-h-[90dvh] w-[min(96vw,48rem)] -translate-x-1/2 -translate-y-1/2 content-start gap-4 overflow-y-auto rounded-xl border border-line bg-panel p-5 shadow-xl sm:p-6">
          <div className="flex items-start justify-between gap-3">
            <Dialog.Title className="flex items-center gap-2 text-lg font-semibold">
              Convert a CI configuration <AiChip />
            </Dialog.Title>
            <Dialog.Close aria-label="Close" className="cursor-pointer">
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description className="text-muted">
            Paste a GitLab CI or GitHub Actions configuration. The AI assistant
            proposes a <code className="font-mono">.bigit-ci.yml</code>; review
            it before you use it. Nothing is committed.
          </Dialog.Description>
          <label className="grid gap-1.5">
            <span className="font-medium">Convert from</span>
            <Select
              value={from}
              onChange={(event) => {
                setFrom(event.target.value === "github" ? "github" : "gitlab");
              }}
              className="sm:w-64"
            >
              <option value="gitlab">GitLab CI (.gitlab-ci.yml)</option>
              <option value="github">GitHub Actions workflow</option>
            </Select>
          </label>
          <div className="grid gap-1.5">
            <label htmlFor={id} className="font-medium">
              Configuration to convert
            </label>
            <textarea
              id={id}
              value={content}
              spellCheck={false}
              aria-invalid={tooLong || undefined}
              aria-describedby={id + "-hint"}
              onChange={(event) => {
                setContent(event.target.value);
              }}
              className="min-h-48 w-full resize-y rounded-lg border border-zinc-300 bg-panel p-3 font-mono text-xs leading-5 dark:border-zinc-600"
            />
            <p
              id={id + "-hint"}
              className={
                tooLong
                  ? "text-xs font-medium text-red-700 dark:text-red-300"
                  : "text-xs text-muted"
              }
            >
              {tooLong
                ? "Too long: at most 128 KiB can be converted."
                : "Secrets in the configuration are not needed; use CI/CD variables instead."}
            </p>
          </div>
          <AiGenerateButton
            project={project}
            kind="ci_convert"
            request={{ target_type: "project", content, from }}
            label="Convert"
            variant="default"
            disabled={!content.trim() || tooLong}
            onResult={setResult}
          />
          {result && (
            <section aria-label="Proposed configuration" className="grid gap-3">
              <h3 className="font-semibold">Proposed .bigit-ci.yml</h3>
              {result.lint &&
                (result.lint.valid ? (
                  <p className="flex items-center gap-2 text-sm text-emerald-700 dark:text-emerald-400">
                    <CircleCheck size={16} aria-hidden />
                    The proposal is a valid configuration.
                  </p>
                ) : (
                  <div className="grid gap-1 text-sm text-red-700 dark:text-red-300">
                    <p className="flex items-center gap-2 font-medium">
                      <CircleX size={16} aria-hidden />
                      The proposal has errors. Fix them in the editor.
                    </p>
                    <ul className="list-disc pl-6">
                      {result.lint.errors.slice(0, 20).map((error, index) => (
                        <li key={index} className="wrap-anywhere">
                          {error}
                        </li>
                      ))}
                    </ul>
                  </div>
                ))}
              <pre
                tabIndex={0}
                aria-label="Proposed configuration"
                className="max-h-80 overflow-auto rounded-lg border border-line bg-zinc-50 p-3 font-mono text-xs leading-5 dark:bg-zinc-900"
              >
                {result.yaml}
              </pre>
              {result.notes && (
                <div className="grid gap-1">
                  <h4 className="text-sm font-semibold">Notes</h4>
                  <p className="text-sm whitespace-pre-wrap text-muted wrap-anywhere">
                    {result.notes}
                  </p>
                </div>
              )}
              {dirty && (
                <p className="text-sm text-amber-800 dark:text-amber-200">
                  The editor has unsaved changes. Using the proposal replaces
                  them.
                </p>
              )}
              <div className="flex flex-wrap gap-2">
                <Button
                  type="button"
                  onClick={() => {
                    onAccept(result.yaml);
                    setOpen(false);
                    setResult(undefined);
                  }}
                >
                  {dirty
                    ? "Replace the editor content"
                    : "Use this configuration"}
                </Button>
                <Dialog.Close asChild>
                  <Button type="button" variant="outline">
                    Cancel
                  </Button>
                </Dialog.Close>
              </div>
            </section>
          )}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
