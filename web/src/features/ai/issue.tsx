"use client";
import { useState } from "react";
import Link from "next/link";
import { Plus, Wand2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { issueLink, type Issue, type Project } from "@/features/issues/model";
import { useUpdateIssue } from "@/features/issues/mutations";
import {
  AiActionButton,
  AiChip,
  AiGenerateButton,
  useCanStart,
} from "./components";
import type { AiResult } from "./model";

/** "Implement with AI" on an open issue: the bot opens a draft merge request. */
export function IssueAiActions({
  project,
  issue,
}: {
  project: Project;
  issue: Pick<Issue, "iid" | "state" | "confidential">;
}) {
  if (issue.state !== "opened") return null;
  return (
    <AiActionButton
      project={project}
      kind="implement_issue"
      target={{ type: "issue", id: issue.iid }}
      label="Implement with AI"
      icon={<Wand2 />}
      disabled={issue.confidential}
      disabledReason={
        issue.confidential
          ? "AI can’t implement confidential issues."
          : undefined
      }
    />
  );
}

type Triage = AiResult<"triage">;

/**
 * Issue sidebar: "Suggest labels" asks the bot for labels and possible
 * duplicates. Nothing changes on the issue until someone applies a label.
 */
export function AiTriage({
  project,
  issue,
  canApply,
}: {
  project: Project;
  issue: Pick<Issue, "iid" | "state" | "labels">;
  canApply: boolean;
}) {
  const { allowed } = useCanStart(project, "triage");
  const [result, setResult] = useState<Triage>();
  const update = useUpdateIssue(project, issue.iid);
  if (!allowed || issue.state !== "opened") return null;
  const applied = new Set(issue.labels.map((label) => label.name));
  const missing = result?.labels.filter((name) => !applied.has(name)) ?? [];
  return (
    <section aria-label="AI suggestions" className="grid gap-2">
      <h2 className="flex items-center gap-2 font-semibold">
        AI suggestions <AiChip />
      </h2>
      <AiGenerateButton
        project={project}
        kind="triage"
        request={{ target_type: "issue", target_id: issue.iid }}
        label="Suggest labels"
        variant="ghost"
        onResult={setResult}
      />
      {result && (
        <div className="grid gap-3 text-sm">
          {result.summary && (
            <p className="whitespace-pre-wrap text-muted wrap-anywhere">
              {result.summary}
            </p>
          )}
          <div className="grid gap-1.5">
            <h3 className="text-xs font-semibold text-muted uppercase">
              Suggested labels
            </h3>
            {result.labels.length === 0 ? (
              <p className="text-muted">No labels suggested.</p>
            ) : (
              <ul className="grid gap-1">
                {result.labels.map((name) => (
                  <li key={name} className="flex items-center gap-2">
                    <span className="min-w-0 flex-1 truncate rounded-full border border-line px-2 py-0.5 text-xs">
                      {name}
                    </span>
                    {applied.has(name) ? (
                      <span className="text-xs text-muted">Applied</span>
                    ) : (
                      canApply && (
                        <Button
                          type="button"
                          variant="ghost"
                          className="h-7 px-2 text-xs"
                          disabled={update.isPending}
                          aria-label={"Apply label " + name}
                          onClick={() => {
                            update.mutate({ body: { add_labels: [name] } });
                          }}
                        >
                          <Plus />
                          Apply
                        </Button>
                      )
                    )}
                  </li>
                ))}
              </ul>
            )}
            {canApply && missing.length > 1 && (
              <Button
                type="button"
                variant="outline"
                className="h-8 w-fit text-xs"
                disabled={update.isPending}
                onClick={() => {
                  update.mutate({ body: { add_labels: missing } });
                }}
              >
                Apply all suggested labels
              </Button>
            )}
          </div>
          <div className="grid gap-1.5">
            <h3 className="text-xs font-semibold text-muted uppercase">
              Possible duplicates
            </h3>
            {result.duplicates.length === 0 ? (
              <p className="text-muted">None found.</p>
            ) : (
              <ul className="grid gap-1.5">
                {result.duplicates.map((duplicate) => (
                  <li key={duplicate.iid} className="grid gap-0.5">
                    <Link
                      href={issueLink(project, duplicate.iid)}
                      className="font-medium text-accent hover:underline"
                    >
                      #{duplicate.iid}
                    </Link>
                    <span className="text-xs whitespace-pre-wrap text-muted wrap-anywhere">
                      {duplicate.reason}
                    </span>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </div>
      )}
    </section>
  );
}
