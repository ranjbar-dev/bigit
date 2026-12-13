"use client";
import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { Alert, Panel } from "@/features/shared/form";
import { api, read, type Models } from "@/lib/api/client";
import type { Label, Milestone, Project } from "./model";
import { updateFailure } from "./mutations";
import type { Candidate } from "./queries";
import { keys } from "./queries";

/**
 * GitLab's bulk edit: change the state, labels, milestone or assignee of the
 * selected issues in one request (Reporter and above).
 */
export function BulkEdit({
  project,
  selected,
  labels,
  milestones,
  people,
  onDone,
}: {
  project: Project;
  selected: number[];
  labels: Label[];
  milestones: Milestone[];
  people: Candidate[];
  onDone: () => void;
}) {
  const client = useQueryClient();
  const [state, setState] = useState("");
  const [add, setAdd] = useState("");
  const [remove, setRemove] = useState("");
  const [milestone, setMilestone] = useState("");
  const [assignee, setAssignee] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const body: Models["BulkUpdateIssues"] = { iids: selected };
  if (state) body.state_event = state;
  if (add) body.add_labels = [add];
  if (remove) body.remove_labels = [remove];
  if (milestone) body.milestone_id = Number(milestone);
  if (assignee) body.assignee_ids = assignee === "0" ? [] : [Number(assignee)];
  const changed = Object.keys(body).length > 1;
  async function apply() {
    setSaving(true);
    setError("");
    try {
      const result = await read(
        api.PUT("/api/v1/projects/{id}/issues/bulk", {
          params: { path: { id: String(project.id) } },
          body,
        }),
      );
      toast.success(
        String(result.iids.length) +
          (result.iids.length === 1 ? " issue updated" : " issues updated"),
      );
      await client.invalidateQueries({ queryKey: keys.issues(project.id) });
      await client.invalidateQueries({ queryKey: ["issue", project.id] });
      onDone();
    } catch (failure) {
      setError(updateFailure(failure));
    } finally {
      setSaving(false);
    }
  }
  const field = (
    label: string,
    value: string,
    set: (value: string) => void,
    options: [string, string][],
  ) => (
    <label className="grid gap-1.5">
      <span className="font-medium">{label}</span>
      <Select
        value={value}
        onChange={(event) => {
          set(event.target.value);
        }}
      >
        <option value="">No change</option>
        {options.map(([key, text]) => (
          <option key={key} value={key}>
            {text}
          </option>
        ))}
      </Select>
    </label>
  );
  return (
    <Panel className="grid gap-4">
      <form
        aria-label="Bulk edit issues"
        className="grid gap-4"
        onSubmit={(event) => {
          event.preventDefault();
          if (changed && selected.length && !saving) void apply();
        }}
      >
        <p aria-live="polite" className="font-medium">
          {selected.length === 1
            ? "1 issue selected"
            : String(selected.length) + " issues selected"}
        </p>
        <fieldset
          disabled={saving}
          className="grid gap-4 sm:grid-cols-2 lg:grid-cols-5"
        >
          {field("State", state, setState, [
            ["close", "Closed"],
            ["reopen", "Open"],
          ])}
          {field(
            "Add label",
            add,
            setAdd,
            labels.map((l) => [l.name, l.name]),
          )}
          {field(
            "Remove label",
            remove,
            setRemove,
            labels.map((l) => [l.name, l.name]),
          )}
          {field("Milestone", milestone, setMilestone, [
            ["0", "No milestone"],
            ...milestones.map((m): [string, string] => [String(m.id), m.title]),
          ])}
          {field("Assignee", assignee, setAssignee, [
            ["0", "Unassigned"],
            ...people.map((p): [string, string] => [
              String(p.id),
              "@" + p.username,
            ]),
          ])}
        </fieldset>
        {error && <Alert>{error}</Alert>}
        <div className="flex flex-wrap gap-2">
          <Button
            type="submit"
            disabled={saving || !changed || !selected.length}
          >
            {saving ? "Updating…" : "Update selected"}
          </Button>
          <Button type="button" variant="ghost" onClick={onDone}>
            Cancel
          </Button>
        </div>
      </form>
    </Panel>
  );
}
