"use client";
import { useId, useState, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { api, read, type Models } from "@/lib/api/client";
import { describeFailure, Panel } from "@/features/shared/form";
import { useHydrated } from "@/features/shared/hydrated";
import { MAINTAINER, type Project } from "@/features/issues/model";

type Settings = Pick<
  Models["Project"],
  | "merge_method"
  | "squash_option"
  | "only_allow_merge_if_all_discussions_are_resolved"
  | "only_allow_merge_if_pipeline_succeeds"
  | "allow_merge_on_skipped_pipeline"
  | "reset_approvals_on_push"
  | "remove_source_branch_after_merge"
>;

const schema = z.object({
  merge_method: z.enum(["merge", "squash", "ff"]),
  squash_option: z.enum(["never", "default_off", "default_on", "always"]),
  only_allow_merge_if_all_discussions_are_resolved: z.boolean(),
  only_allow_merge_if_pipeline_succeeds: z.boolean(),
  allow_merge_on_skipped_pipeline: z.boolean(),
  reset_approvals_on_push: z.boolean(),
  remove_source_branch_after_merge: z.boolean(),
}) satisfies z.ZodType<Settings>;

const METHODS = [
  {
    value: "merge",
    label: "Merge commit",
    hint: "Every merge creates a merge commit.",
  },
  {
    value: "squash",
    label: "Squash and merge",
    hint: "Every merge squashes the source branch into a single commit on the target branch. No merge commit is created.",
  },
  {
    value: "ff",
    label: "Fast-forward merge",
    hint: "No merge commits are created. If a fast-forward merge is not possible, the source branch must be rebased first.",
  },
] as const;

const SQUASH = [
  {
    value: "never",
    label: "Do not allow",
    hint: "Squashing is never performed and the checkbox is hidden.",
  },
  {
    value: "default_off",
    label: "Allow",
    hint: "Checkbox is visible and unselected by default.",
  },
  {
    value: "default_on",
    label: "Encourage",
    hint: "Checkbox is visible and selected by default.",
  },
  {
    value: "always",
    label: "Require",
    hint: "Squashing is always performed. Checkbox is visible and selected, and users cannot change it.",
  },
] as const;

function pick(project: Project): Settings {
  return {
    merge_method: project.merge_method,
    squash_option: project.squash_option,
    only_allow_merge_if_all_discussions_are_resolved:
      project.only_allow_merge_if_all_discussions_are_resolved,
    only_allow_merge_if_pipeline_succeeds:
      project.only_allow_merge_if_pipeline_succeeds ?? false,
    allow_merge_on_skipped_pipeline:
      project.allow_merge_on_skipped_pipeline ?? false,
    reset_approvals_on_push: project.reset_approvals_on_push,
    remove_source_branch_after_merge: project.remove_source_branch_after_merge,
  };
}

/** `/<project>/-/settings/merge_requests` (GitLab: Settings > Merge requests). */
export function MergeRequestSettings({ project }: { project: Project }) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const [saved, setSaved] = useState(() => pick(project));
  const [value, setValue] = useState(saved);
  const [saving, setSaving] = useState(false);
  const allowed = project.access_level >= MAINTAINER && !project.archived;
  const changes = Object.fromEntries(
    Object.entries(value).filter(
      ([key, v]) => saved[key as keyof Settings] !== v,
    ),
  ) as Partial<Settings>;
  const dirty = Object.keys(changes).length > 0;
  const explanation = project.archived
    ? "This project is archived and read-only."
    : project.access_level < MAINTAINER
      ? "Only project Maintainers and Owners can change merge request settings."
      : undefined;
  function set<K extends keyof Settings>(key: K, next: Settings[K]) {
    setValue((current) => ({ ...current, [key]: next }));
  }
  async function save() {
    setSaving(true);
    try {
      const body = schema.partial().parse(changes);
      const updated = await read(
        api.PATCH("/api/v1/projects/{id}", {
          params: { path: { id: project.id } },
          body,
        }),
      );
      const next = pick(updated);
      setSaved(next);
      setValue(next);
      client.setQueryData(["resource", project.full_path], updated);
      toast.success("Merge request settings saved.");
    } catch (error) {
      toast.error(describeFailure(error));
    } finally {
      setSaving(false);
    }
  }
  return (
    <form
      method="post"
      aria-label="Merge request settings"
      className="grid max-w-3xl gap-5"
      onSubmit={(event) => {
        event.preventDefault();
        if (allowed && dirty && !saving) void save();
      }}
    >
      <div className="grid gap-1.5">
        <h2 className="text-lg font-semibold">Merge requests</h2>
        <p className="text-muted">
          Choose the merge method, merge options, merge checks and approval
          settings.
        </p>
        {explanation && (
          <p role="note" className="rounded-lg border border-line p-3 text-sm">
            {explanation}
          </p>
        )}
      </div>
      <fieldset disabled={!allowed || saving} className="grid gap-5">
        <Panel className="grid gap-4">
          <Choices
            legend="Merge method"
            hint="Determine what happens to the commit history when you merge a merge request."
            name="merge_method"
            options={METHODS}
            value={value.merge_method}
            onChange={(next) => {
              set("merge_method", next);
            }}
          />
        </Panel>
        <Panel className="grid gap-4">
          <fieldset className="grid gap-3">
            <legend className="mb-2 font-semibold">Merge options</legend>
            <Check
              label="Enable “Delete source branch” option by default"
              hint="Existing merge requests and protected branches are not affected."
              checked={value.remove_source_branch_after_merge}
              onChange={(next) => {
                set("remove_source_branch_after_merge", next);
              }}
            />
          </fieldset>
        </Panel>
        <Panel className="grid gap-4">
          <Choices
            legend="Squash commits when merging"
            hint="Set the default behavior of this option in merge requests. Changes to this are also applied to existing merge requests."
            name="squash_option"
            options={SQUASH}
            value={value.squash_option}
            onChange={(next) => {
              set("squash_option", next);
            }}
          />
          {value.merge_method === "squash" && (
            <p className="text-sm text-muted">
              With “Squash and merge” every merge is squashed, whatever this
              option says.
            </p>
          )}
        </Panel>
        <Panel className="grid gap-4">
          <fieldset className="grid gap-3">
            <legend className="mb-2 font-semibold">Merge checks</legend>
            <Check
              label="Pipelines must succeed"
              hint="Merge requests can’t be merged if the latest pipeline of the source branch did not succeed or is still running."
              checked={value.only_allow_merge_if_pipeline_succeeds ?? false}
              onChange={(next) => {
                set("only_allow_merge_if_pipeline_succeeds", next);
              }}
            />
            {value.only_allow_merge_if_pipeline_succeeds && (
              <div className="pl-7">
                <Check
                  label="Skipped pipelines are considered successful"
                  hint="Introduces the risk of merging changes that do not pass the pipeline."
                  checked={value.allow_merge_on_skipped_pipeline ?? false}
                  onChange={(next) => {
                    set("allow_merge_on_skipped_pipeline", next);
                  }}
                />
              </div>
            )}
            <Check
              label="All threads must be resolved"
              checked={value.only_allow_merge_if_all_discussions_are_resolved}
              onChange={(next) => {
                set("only_allow_merge_if_all_discussions_are_resolved", next);
              }}
            />
          </fieldset>
        </Panel>
        <Panel className="grid gap-4">
          <fieldset className="grid gap-3">
            <legend className="mb-2 font-semibold">Approval settings</legend>
            <Check
              label="Remove all approvals when commits are added to the source branch"
              checked={value.reset_approvals_on_push}
              onChange={(next) => {
                set("reset_approvals_on_push", next);
              }}
            />
          </fieldset>
        </Panel>
        <div>
          <Button type="submit" disabled={!hydrated || !dirty || saving}>
            {saving ? "Saving…" : "Save changes"}
          </Button>
        </div>
      </fieldset>
    </form>
  );
}

function Choices<T extends string>({
  legend,
  hint,
  name,
  options,
  value,
  onChange,
}: {
  legend: string;
  hint: string;
  name: string;
  options: readonly { value: T; label: string; hint: string }[];
  value: string;
  onChange: (value: T) => void;
}) {
  const id = useId();
  return (
    <fieldset className="grid gap-3" aria-describedby={id}>
      <legend className="font-semibold">{legend}</legend>
      <p id={id} className="text-sm text-muted">
        {hint}
      </p>
      {options.map((option) => (
        <Labelled key={option.value} hint={option.hint}>
          {(hintId) => (
            <input
              type="radio"
              name={name}
              value={option.value}
              checked={value === option.value}
              aria-describedby={hintId}
              onChange={() => {
                onChange(option.value);
              }}
              className="mt-1 size-4 accent-indigo-600"
            />
          )}
          {option.label}
        </Labelled>
      ))}
    </fieldset>
  );
}

function Check({
  label,
  hint,
  checked,
  onChange,
}: {
  label: string;
  hint?: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <Labelled hint={hint}>
      {(hintId) => (
        <input
          type="checkbox"
          checked={checked}
          aria-describedby={hintId}
          onChange={(event) => {
            onChange(event.target.checked);
          }}
          className="mt-1 size-4 accent-indigo-600"
        />
      )}
      {label}
    </Labelled>
  );
}

function Labelled({
  hint,
  children: [control, label],
}: {
  hint?: string;
  children: [(hintId: string | undefined) => ReactNode, ReactNode];
}) {
  const id = useId();
  const hintId = hint ? id : undefined;
  // The hint describes the control (aria-describedby) rather than being part
  // of its name, so "Merge commit" does not also match "No merge commits…".
  return (
    <div className="grid gap-0.5">
      <label className="flex items-start gap-2.5 font-medium">
        {control(hintId)}
        {label}
      </label>
      {hint && (
        <p id={hintId} className="pl-6.5 text-sm text-muted">
          {hint}
        </p>
      )}
    </div>
  );
}
