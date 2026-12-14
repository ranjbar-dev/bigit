"use client";
import { useState } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useQueryClient } from "@tanstack/react-query";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAccount } from "@/features/auth/account";
import { MarkdownEditor } from "@/features/markdown/editor";
import { TemplatePicker } from "@/features/templates/picker";
import { markdownTooLong } from "@/features/markdown/format";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { Alert, Panel, Retry } from "@/features/shared/form";
import { api, read, type Models } from "@/lib/api/client";
import { Breadcrumbs, LabelChip, NotFound } from "./components";
import { issueLink, permissions, projectLink, type Project } from "./model";
import { updateFailure } from "./mutations";
import {
  AssigneePicker,
  Editable,
  LabelPicker,
  MilestonePicker,
} from "./pickers";
import { keys, useActiveMilestones, useAssignable, useLabels } from "./queries";

const schema = z.object({
  title: z
    .string()
    .trim()
    .min(1, "A title is required.")
    .max(255, "Titles can have at most 255 characters."),
  description: z
    .string()
    .refine((text) => !markdownTooLong(text), "The description is too long."),
  due_date: z.string().regex(/^(\d{4}-\d{2}-\d{2})?$/, "Enter a valid date."),
});

export function NewIssue({ project }: { project: Project }) {
  const account = useAccount();
  const router = useRouter();
  const client = useQueryClient();
  const can = permissions(project, account.data?.id);
  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [confidential, setConfidential] = useState(false);
  const [labels, setLabels] = useState<string[]>([]);
  const [assignees, setAssignees] = useState<number[]>([]);
  const [milestone, setMilestone] = useState<number>();
  const [due, setDue] = useState("");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const owner = { kind: "project", item: project } as const;
  const labelList = useLabels(owner);
  const milestones = useActiveMilestones(project);
  const candidates = useAssignable(project, can.metadata);
  const dirty = !saving && Boolean(title || description);
  useUnsavedChanges(dirty);
  const trail = [
    { label: "Issues", href: projectLink(project, "issues") },
    { label: "New" },
  ];
  if (project.archived)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} />
        <NotFound
          what="page"
          back={{
            href: projectLink(project, "issues"),
            label: "Back to issues",
          }}
        />
      </div>
    );
  async function create() {
    const parsed = schema.safeParse({ title, description, due_date: due });
    if (!parsed.success) {
      setError(parsed.error.issues[0]?.message ?? "Check your entries.");
      return;
    }
    setError("");
    setSaving(true);
    const body: Models["CreateIssue"] = {
      title: parsed.data.title,
      description: description || undefined,
      confidential: confidential || undefined,
    };
    if (can.metadata) {
      if (labels.length) body.labels = labels;
      if (assignees.length) body.assignee_ids = assignees;
      if (milestone) body.milestone_id = milestone;
      if (due) body.due_date = due;
    }
    try {
      const issue = await read(
        api.POST("/api/v1/projects/{id}/issues", {
          params: { path: { id: String(project.id) } },
          body,
        }),
      );
      client.setQueryData(keys.issue(project.id, issue.iid), issue);
      await client.invalidateQueries({ queryKey: keys.issues(project.id) });
      router.push(issueLink(project, issue.iid));
    } catch (failure) {
      setSaving(false);
      setError(updateFailure(failure));
    }
  }
  const chosenLabels = (labelList.data ?? []).filter((l) =>
    labels.includes(l.name),
  );
  const chosenMilestone = milestones.data?.find((m) => m.id === milestone);
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs path={project.full_path} trail={trail} />
      <h1 className="text-2xl font-semibold tracking-tight">New issue</h1>
      <form
        aria-label="New issue"
        className="grid min-w-0 gap-6 lg:grid-cols-[minmax(0,1fr)_18rem] lg:items-start"
        onSubmit={(event) => {
          event.preventDefault();
          if (!saving) void create();
        }}
      >
        <fieldset disabled={saving} className="grid min-w-0 gap-5">
          <label className="grid gap-1.5">
            <span className="font-medium">Title (required)</span>
            <Input
              value={title}
              required
              maxLength={255}
              autoFocus
              placeholder="Title"
              onChange={(event) => {
                setTitle(event.target.value);
              }}
            />
          </label>
          <TemplatePicker
            project={project.id}
            kind="issues"
            description={description}
            onApply={setDescription}
          />
          <MarkdownEditor
            label="Description"
            value={description}
            onChange={setDescription}
            onSubmit={() => {
              if (!saving) void create();
            }}
            placeholder="Write a description…"
            minHeight={200}
          />
          <label className="flex items-start gap-2.5">
            <input
              type="checkbox"
              checked={confidential}
              onChange={(event) => {
                setConfidential(event.target.checked);
              }}
              className="mt-1 size-4 accent-indigo-600"
            />
            <span>
              This issue is confidential and should only be visible to team
              members with at least the Reporter role.
            </span>
          </label>
          {error && <Alert>{error}</Alert>}
          <div className="flex flex-wrap gap-2 border-t border-line pt-5">
            <Button type="submit" disabled={saving}>
              {saving ? "Creating…" : "Create issue"}
            </Button>
            <Button asChild variant="ghost">
              <Link href={projectLink(project, "issues")}>Cancel</Link>
            </Button>
          </div>
        </fieldset>
        {can.metadata ? (
          <Panel className="grid content-start gap-5 p-4 sm:p-4">
            <Editable
              title="Assignees"
              canEdit
              editor={() =>
                candidates.isError ? (
                  <Retry
                    error={candidates.error}
                    refetch={candidates.refetch}
                  />
                ) : (
                  <AssigneePicker
                    project={project}
                    candidates={candidates.data ?? []}
                    selected={assignees}
                    onChange={setAssignees}
                  />
                )
              }
            >
              {assignees.length ? (
                <ul className="grid gap-1">
                  {assignees.map((id) => (
                    <li key={id}>
                      @{candidates.data?.find((p) => p.id === id)?.username}
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-muted">Unassigned</p>
              )}
            </Editable>
            <Editable
              title="Labels"
              canEdit
              editor={() =>
                labelList.isError ? (
                  <Retry error={labelList.error} refetch={labelList.refetch} />
                ) : (
                  <LabelPicker
                    labels={labelList.data ?? []}
                    selected={labels}
                    onChange={setLabels}
                  />
                )
              }
            >
              {chosenLabels.length ? (
                <ul className="flex flex-wrap gap-1.5">
                  {chosenLabels.map((label) => (
                    <li key={label.id} className="min-w-0">
                      <LabelChip label={label} />
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="text-muted">None</p>
              )}
            </Editable>
            <Editable
              title="Milestone"
              canEdit
              editor={(close) =>
                milestones.isError ? (
                  <Retry
                    error={milestones.error}
                    refetch={milestones.refetch}
                  />
                ) : (
                  <MilestonePicker
                    milestones={milestones.data ?? []}
                    selected={milestone}
                    onChange={(id) => {
                      setMilestone(id);
                      close();
                    }}
                  />
                )
              }
            >
              <p className={chosenMilestone ? "wrap-anywhere" : "text-muted"}>
                {chosenMilestone?.title ?? "None"}
              </p>
            </Editable>
            <label className="grid gap-1.5">
              <span className="font-semibold">Due date</span>
              <Input
                type="date"
                value={due}
                onChange={(event) => {
                  setDue(event.target.value);
                }}
              />
            </label>
          </Panel>
        ) : (
          <p className="text-sm text-muted">
            Members with at least the Reporter role can set assignees, labels, a
            milestone and a due date after the issue is created.
          </p>
        )}
      </form>
    </div>
  );
}
