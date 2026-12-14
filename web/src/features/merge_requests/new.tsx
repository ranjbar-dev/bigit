"use client";
import { useState } from "react";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowRight, GitCommitHorizontal } from "lucide-react";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { MarkdownEditor } from "@/features/markdown/editor";
import { TemplatePicker } from "@/features/templates/picker";
import { markdownTooLong } from "@/features/markdown/format";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { Alert, Panel, Retry, Skeleton } from "@/features/shared/form";
import { useFormat } from "@/features/shared/format";
import { api, read, type Models } from "@/lib/api/client";
import {
  Breadcrumbs,
  LabelChip,
  NotFound,
  TimeAgo,
} from "@/features/issues/components";
import { projectLink, type Project } from "@/features/issues/model";
import {
  AssigneePicker,
  Editable,
  LabelPicker,
  MilestonePicker,
} from "@/features/issues/pickers";
import {
  useActiveMilestones,
  useAssignable,
  useLabels,
} from "@/features/issues/queries";
import { link } from "@/features/repository/model";
import { mrKeys, useBranches } from "./api";
import { mrFailure } from "./failures";
import { DEVELOPER, diffStats, mrLink, titleFromBranch } from "./model";

import { DescriptionGenerator } from "@/features/ai/mr";
import { keepDraft } from "@/features/ai/model";
const schema = z.object({
  title: z
    .string()
    .trim()
    .min(1, "A title is required.")
    .max(255, "Titles can have at most 255 characters."),
  description: z
    .string()
    .refine((text) => !markdownTooLong(text), "The description is too long."),
});

/**
 * `/-/merge_requests/new`: pick source and target branches (GitLab's
 * `merge_request[source_branch]`/`[target_branch]` query), review the commits
 * and changed files, then describe and create the merge request.
 */
export function NewMergeRequest({ project }: { project: Project }) {
  const params = useSearchParams();
  const router = useRouter();
  const client = useQueryClient();
  const format = useFormat();
  const branches = useBranches(project);
  const [source, setSource] = useState(
    params.get("merge_request[source_branch]") ?? "",
  );
  const [target, setTarget] = useState(
    params.get("merge_request[target_branch]") ?? project.default_branch,
  );
  const [title, setTitle] = useState("");
  const [titleEdited, setTitleEdited] = useState(false);
  const [description, setDescription] = useState("");
  const [draft, setDraft] = useState(false);
  // The project's merge request settings preselect the merge options (GitLab).
  const [removeSource, setRemoveSource] = useState(
    project.remove_source_branch_after_merge,
  );
  const forcedSquash =
    project.merge_method === "squash" || project.squash_option === "always";
  const [squash, setSquash] = useState(
    forcedSquash || project.squash_option === "default_on",
  );
  const [labels, setLabels] = useState<string[]>([]);
  const [assignees, setAssignees] = useState<number[]>([]);
  const [reviewers, setReviewers] = useState<number[]>([]);
  const [milestone, setMilestone] = useState<number>();
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const owner = { kind: "project", item: project } as const;
  const labelList = useLabels(owner);
  const milestones = useActiveMilestones(project);
  const candidates = useAssignable(project);
  const ready = !!source && !!target && source !== target;
  const compare = useQuery({
    queryKey: ["compare", project.id, target, source],
    enabled: ready,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/repository/compare", {
          params: {
            path: { id: String(project.id) },
            // Three-dot comparison: only what the source adds since it left the
            // target, however far the target has moved since.
            query: { from: target, to: source, straight: false },
          },
        }),
      ),
  });
  // GitLab names the merge request after its only commit, else the branch.
  const commits = compare.data?.commits;
  const suggested =
    commits?.length === 1
      ? commits[0].title
      : source && titleFromBranch(source);
  const shownTitle = titleEdited ? title : suggested;
  useUnsavedChanges(!saving && Boolean(titleEdited || description));
  const trail = [
    { label: "Merge requests", href: projectLink(project, "merge_requests") },
    { label: "New" },
  ];
  if (project.archived || project.access_level < DEVELOPER)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} />
        <NotFound
          what="page"
          back={{
            href: projectLink(project, "merge_requests"),
            label: "Back to merge requests",
          }}
        />
      </div>
    );
  async function create() {
    const parsed = schema.safeParse({ title: shownTitle, description });
    if (!parsed.success) {
      setError(parsed.error.issues[0]?.message ?? "Check your entries.");
      return;
    }
    setError("");
    setSaving(true);
    const body: Models["CreateMergeRequest"] = {
      source_branch: source,
      target_branch: target,
      title: parsed.data.title,
      description: description || undefined,
      draft: draft || undefined,
      remove_source_branch: removeSource,
      squash:
        forcedSquash || project.squash_option === "never" ? undefined : squash,
    };
    if (labels.length) body.labels = labels;
    if (assignees.length) body.assignee_ids = assignees;
    if (reviewers.length) body.reviewer_ids = reviewers;
    if (milestone) body.milestone_id = milestone;
    try {
      const mr = await read(
        api.POST("/api/v1/projects/{id}/merge_requests", {
          params: { path: { id: String(project.id) } },
          body,
        }),
      );
      client.setQueryData(mrKeys.mr(project.id, mr.iid), mr);
      await client.invalidateQueries({ queryKey: mrKeys.list(project.id) });
      router.push(mrLink(project, mr.iid));
    } catch (failure) {
      setSaving(false);
      setError(mrFailure(failure, "create"));
    }
  }
  const names = (branches.data ?? []).map((b) => b.name);
  const chosenLabels = (labelList.data ?? []).filter((l) =>
    labels.includes(l.name),
  );
  const chosenMilestone = milestones.data?.find((m) => m.id === milestone);
  const person = (id: number) =>
    candidates.data?.find((p) => p.id === id)?.username ?? String(id);
  const totals = (compare.data?.diffs ?? []).reduce(
    (sum, file) => {
      const stats = diffStats(file.diff);
      return {
        additions: sum.additions + stats.additions,
        deletions: sum.deletions + stats.deletions,
      };
    },
    { additions: 0, deletions: 0 },
  );
  const branchSelect = (
    label: string,
    value: string,
    set: (value: string) => void,
  ) => (
    <label className="grid min-w-0 flex-1 gap-1.5">
      <span className="font-medium">{label}</span>
      <Select
        value={value}
        onChange={(event) => {
          set(event.target.value);
        }}
      >
        <option value="">Select a branch</option>
        {[...new Set([...names, ...(value ? [value] : [])])].map((name) => (
          <option key={name} value={name}>
            {name}
          </option>
        ))}
      </Select>
    </label>
  );
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs path={project.full_path} trail={trail} />
      <h1 className="text-2xl font-semibold tracking-tight">
        New merge request
      </h1>
      <Panel className="grid gap-4">
        <div className="flex flex-col gap-3 sm:flex-row sm:items-end">
          {branchSelect("Source branch", source, setSource)}
          <ArrowRight
            aria-hidden
            className="hidden shrink-0 text-muted sm:mb-3 sm:block"
            size={18}
          />
          {branchSelect("Target branch", target, setTarget)}
        </div>
        {branches.isError && (
          <Retry error={branches.error} refetch={branches.refetch} />
        )}
        {source && source === target && (
          <Alert>Choose different source and target branches.</Alert>
        )}
        {ready &&
          (compare.isPending ? (
            <Skeleton />
          ) : compare.isError ? (
            <Retry error={compare.error} refetch={compare.refetch} />
          ) : (
            <section aria-label="Changes to merge" className="grid gap-3">
              <p className="flex flex-wrap items-center gap-x-3 gap-y-1">
                <strong>
                  {format.number(compare.data.commits.length)}{" "}
                  {compare.data.commits.length === 1 ? "commit" : "commits"}
                </strong>
                <span>
                  {format.number(compare.data.diffs.length)}{" "}
                  {compare.data.diffs.length === 1
                    ? "changed file"
                    : "changed files"}
                </span>
                <span className="text-emerald-700 dark:text-emerald-300">
                  +{format.number(totals.additions)}
                </span>
                <span className="text-red-700 dark:text-red-300">
                  −{format.number(totals.deletions)}
                </span>
                {compare.data.truncated && (
                  <span className="text-muted">(comparison truncated)</span>
                )}
              </p>
              {compare.data.commits.length === 0 ? (
                <Alert>
                  {source} has nothing to merge into {target}. Push commits to
                  the source branch first.
                </Alert>
              ) : (
                <div className="grid gap-3 md:grid-cols-2">
                  <ul
                    aria-label="Commits"
                    className="grid max-h-60 content-start gap-1 overflow-y-auto rounded-lg border border-line p-2"
                  >
                    {compare.data.commits.map((commit) => (
                      <li key={commit.id} className="flex min-w-0 gap-2">
                        <GitCommitHorizontal
                          size={16}
                          aria-hidden
                          className="mt-0.5 shrink-0 text-muted"
                        />
                        <span className="grid min-w-0">
                          <Link
                            href={link(project, "commit", commit.id)}
                            className="truncate font-medium hover:underline"
                          >
                            {commit.title}
                          </Link>
                          <span className="text-xs text-muted">
                            {commit.author_name} ·{" "}
                            <TimeAgo value={commit.authored_at} />
                          </span>
                        </span>
                      </li>
                    ))}
                  </ul>
                  <ul
                    aria-label="Changed files"
                    className="grid max-h-60 content-start gap-1 overflow-y-auto rounded-lg border border-line p-2 font-mono text-xs"
                  >
                    {compare.data.diffs.map((file) => {
                      const stats = diffStats(file.diff);
                      return (
                        <li
                          key={file.old_path + "\0" + file.new_path}
                          className="flex min-w-0 items-center gap-2"
                        >
                          <span className="min-w-0 flex-1 truncate">
                            {file.renamed_file
                              ? file.old_path + " → " + file.new_path
                              : file.new_path}
                          </span>
                          <span className="text-emerald-700 dark:text-emerald-300">
                            +{stats.additions}
                          </span>
                          <span className="text-red-700 dark:text-red-300">
                            −{stats.deletions}
                          </span>
                        </li>
                      );
                    })}
                  </ul>
                </div>
              )}
            </section>
          ))}
      </Panel>
      {ready && compare.isSuccess && compare.data.commits.length > 0 && (
        <form
          aria-label="New merge request"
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
                value={shownTitle}
                required
                maxLength={255}
                onChange={(event) => {
                  setTitleEdited(true);
                  setTitle(event.target.value);
                }}
              />
            </label>
            <label className="flex items-start gap-2.5">
              <input
                type="checkbox"
                checked={draft}
                onChange={(event) => {
                  setDraft(event.target.checked);
                }}
                className="mt-1 size-4 accent-indigo-600"
              />
              <span>
                Mark as draft
                <span className="block text-xs text-muted">
                  Drafts can’t be merged until marked ready.
                </span>
              </span>
            </label>
            <TemplatePicker
              project={project.id}
              kind="merge_requests"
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
              placeholder="Describe the goal of the changes and what reviewers should be aware of. Closes #123"
              minHeight={200}
            />
            <DescriptionGenerator
              project={project}
              request={{
                target_type: "project",
                source_branch: source,
                target_branch: target,
              }}
              current={{
                title: titleEdited ? title : undefined,
                description,
              }}
              pristine={{ description: "" }}
              onApply={(generated) => {
                setTitle(keepDraft(generated.title, false));
                setTitleEdited(true);
                setDescription(generated.description);
              }}
            />
            <fieldset className="grid gap-2">
              <legend className="mb-1 font-medium">Merge options</legend>
              <label className="flex items-center gap-2.5">
                <input
                  type="checkbox"
                  checked={removeSource}
                  onChange={(event) => {
                    setRemoveSource(event.target.checked);
                  }}
                  className="size-4 accent-indigo-600"
                />
                Delete source branch when merge request is accepted
              </label>
              {project.squash_option !== "never" && (
                <label className="flex items-center gap-2.5">
                  <input
                    type="checkbox"
                    checked={forcedSquash || squash}
                    disabled={forcedSquash}
                    aria-describedby={
                      forcedSquash ? "squash-required" : undefined
                    }
                    onChange={(event) => {
                      setSquash(event.target.checked);
                    }}
                    className="size-4 accent-indigo-600"
                  />
                  Squash commits when merge request is accepted
                </label>
              )}
              {forcedSquash && (
                <p id="squash-required" className="text-sm text-muted">
                  Required in this project.
                </p>
              )}
            </fieldset>
            {error && <Alert>{error}</Alert>}
            <div className="flex flex-wrap gap-2 border-t border-line pt-5">
              <Button type="submit" disabled={saving}>
                {saving ? "Creating…" : "Create merge request"}
              </Button>
              <Button asChild variant="ghost">
                <Link href={projectLink(project, "merge_requests")}>
                  Cancel
                </Link>
              </Button>
            </div>
          </fieldset>
          <Panel className="grid content-start gap-5 p-4 sm:p-4">
            {(
              [
                ["Assignees", assignees, setAssignees],
                ["Reviewers", reviewers, setReviewers],
              ] as const
            ).map(([name, value, set]) => (
              <Editable
                key={name}
                title={name}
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
                      label={name}
                      candidates={candidates.data ?? []}
                      selected={value}
                      onChange={set}
                    />
                  )
                }
              >
                {value.length ? (
                  <ul className="grid gap-1">
                    {value.map((id) => (
                      <li key={id}>@{person(id)}</li>
                    ))}
                  </ul>
                ) : (
                  <p className="text-muted">
                    {name === "Assignees" ? "Unassigned" : "None"}
                  </p>
                )}
              </Editable>
            ))}
            <Editable
              title="Labels"
              canEdit
              editor={() => (
                <LabelPicker
                  labels={labelList.data ?? []}
                  selected={labels}
                  onChange={setLabels}
                />
              )}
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
              editor={(close) => (
                <MilestonePicker
                  milestones={milestones.data ?? []}
                  selected={milestone}
                  onChange={(id) => {
                    setMilestone(id);
                    close();
                  }}
                />
              )}
            >
              <p className={chosenMilestone ? "wrap-anywhere" : "text-muted"}>
                {chosenMilestone?.title ?? "None"}
              </p>
            </Editable>
          </Panel>
        </form>
      )}
    </div>
  );
}
