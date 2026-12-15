"use client";
import { useId, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { Alert, Panel } from "@/features/shared/form";
import { api, read, type Models } from "@/lib/api/client";
import type { Label, Milestone, Project } from "./model";
import { updateFailure } from "./mutations";
import { keys } from "./queries";
import { UserPicker, type PickerUser } from "@/features/users/user-picker";

const UNASSIGNED: PickerUser = {
  id: 0,
  username: "Unassigned",
  name: "Unassigned",
  special: true,
};

/**
 * GitLab's bulk edit: change the state, labels, milestone or assignee of the
 * selected issues in one request (Reporter and above).
 */
export function BulkEdit({
  project,
  selected,
  labels,
  milestones,
  onDone,
}: {
  project: Project;
  selected: number[];
  labels: Label[];
  milestones: Milestone[];
  onDone: () => void;
}) {
  const client = useQueryClient();
  const [state, setState] = useState("");
  const [add, setAdd] = useState("");
  const [remove, setRemove] = useState("");
  const [milestone, setMilestone] = useState("");
  const [assignee, setAssignee] = useState<PickerUser[]>([]);
  const assigneeId = useId();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const body: Models["BulkUpdateIssues"] = { iids: selected };
  if (state) body.state_event = state;
  if (add) body.add_labels = [add];
  if (remove) body.remove_labels = [remove];
  if (milestone) body.milestone_id = Number(milestone);
  const chosen = assignee.at(0);
  if (chosen) body.assignee_ids = chosen.special ? [] : [chosen.id];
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
          <div className="grid min-w-0 content-start gap-1.5">
            <label htmlFor={assigneeId} className="font-medium">
              Assignee
            </label>
            <UserPicker
              id={assigneeId}
              label="Assignee"
              placeholder="No change"
              source={{ kind: "project", id: project.id }}
              pinMe={project.access_level >= 10}
              specials={[UNASSIGNED]}
              value={assignee}
              onChange={setAssignee}
            />
          </div>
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
