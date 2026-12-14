"use client";
import { useState } from "react";
import Link from "next/link";
import { Bot, ScanEye } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useAiSettings } from "./api";
import { AiActionButton, AiChip, AiGenerateButton } from "./components";
import {
  applyDecision,
  canReadAi,
  isBot,
  tasksLink,
  type AiResult,
  type CreateAiTask,
} from "./model";

type Project = {
  id: number;
  full_path: string;
  access_level: number;
  archived: boolean;
};
type MergeRequestRef = {
  iid: number;
  state: string;
  draft: boolean;
  author: { username: string };
};

/**
 * A draft merge request opened by `@bigit-bot` (from an `ai/` branch): says
 * that a person has to review it and mark it ready; the bot never can.
 */
export function BotDraftNotice({ mr }: { mr: MergeRequestRef }) {
  if (!isBot(mr.author)) return null;
  return (
    <div
      role="note"
      className="flex flex-wrap items-start gap-3 rounded-lg border border-violet-600/30 bg-violet-50 p-3 text-sm text-violet-950 dark:border-violet-400/30 dark:bg-violet-400/10 dark:text-violet-100"
    >
      <Bot size={18} aria-hidden className="mt-0.5 shrink-0" />
      <p className="min-w-0 flex-1">
        <AiChip className="mr-2 align-middle" />
        Opened by the AI assistant.{" "}
        {mr.draft && mr.state === "opened"
          ? "It stays a draft until a project member reviews the changes and marks it as ready. The bot can’t approve, mark ready or merge."
          : "Review its changes like any other contribution."}
      </p>
    </div>
  );
}

/**
 * The MR page's AI actions: "AI review" (with a backend choice when several
 * are offered), the automatic review indicator and the newest review task.
 */
export function MrAiBar({
  project,
  mr,
}: {
  project: Project;
  mr: MergeRequestRef;
}) {
  const settings = useAiSettings(project);
  if (!canReadAi(project) || !settings.data?.available) return null;
  const open = mr.state === "opened";
  return (
    <section
      aria-label="AI assist"
      className="flex min-w-0 flex-wrap items-start gap-x-4 gap-y-2"
    >
      {open && (
        <AiActionButton
          project={project}
          kind="mr_review"
          target={{ type: "merge_request", id: mr.iid }}
          label="AI review"
          icon={<ScanEye />}
        />
      )}
      {settings.data.auto_review &&
        settings.data.kinds.includes("mr_review") && (
          <p className="flex h-10 items-center gap-2 text-sm text-muted">
            <AiChip />
            Automatic review when a merge request is opened or marked ready
          </p>
        )}
      <Link
        href={tasksLink(project)}
        className="flex h-10 items-center text-sm font-medium text-accent hover:underline"
      >
        AI tasks
      </Link>
    </section>
  );
}

type Generated = AiResult<"mr_description">;

/**
 * "Generate description" for a merge request form: the result goes into the
 * form (title and description) for the user to review and save. If the user
 * already changed the text, they are asked before it is replaced.
 */
export function DescriptionGenerator({
  project,
  request,
  current,
  pristine,
  onApply,
  disabled,
  disabledReason,
}: {
  project: Project;
  request: Omit<CreateAiTask, "kind">;
  current: { title?: string; description: string };
  pristine: { title?: string; description: string };
  onApply: (generated: Generated) => void;
  disabled?: boolean;
  disabledReason?: string;
}) {
  const [pending, setPending] = useState<Generated>();
  return (
    <div className="grid min-w-0 gap-2">
      <AiGenerateButton
        project={project}
        kind="mr_description"
        request={request}
        label="Generate description"
        disabled={disabled}
        disabledReason={disabledReason}
        onResult={(result) => {
          if (applyDecision({ ...current, pristine }) === "apply")
            onApply(result);
          else setPending(result);
        }}
      />
      {pending && (
        <div
          role="alertdialog"
          aria-labelledby="ai-replace-title"
          aria-describedby="ai-replace-body"
          className="grid gap-3 rounded-lg border border-amber-600/30 bg-amber-50 p-3 text-sm dark:border-amber-400/30 dark:bg-amber-400/10"
        >
          <p id="ai-replace-title" className="font-semibold">
            Replace your text with the generated description?
          </p>
          <p id="ai-replace-body" className="text-muted">
            You changed the title or description. The generated text replaces
            both in this form; nothing is saved until you save the form.
          </p>
          <div className="flex flex-wrap gap-2">
            <Button
              type="button"
              autoFocus
              onClick={() => {
                onApply(pending);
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
