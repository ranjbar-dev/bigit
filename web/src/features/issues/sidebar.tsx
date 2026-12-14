"use client";
import { useState } from "react";
import Link from "next/link";
import {
  CalendarDays,
  Copy,
  EyeOff,
  Eye,
  Milestone as Flag,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { UserAvatar } from "@/features/profile/avatar";
import { Retry } from "@/features/shared/form";
import { useFormat } from "@/features/shared/format";
import type { Models } from "@/lib/api/client";
import { LabelChip, Person } from "./components";
import {
  filterSearch,
  parseFilters,
  permissions,
  projectLink,
  type Issue,
  type Project,
  type UserRef,
} from "./model";
import { useUpdateIssue } from "./mutations";
import {
  AssigneePicker,
  Editable,
  LabelPicker,
  MilestonePicker,
} from "./pickers";
import { useActiveMilestones, useAssignable, useLabels } from "./queries";
import { NotificationsToggle } from "./subscription";
import { AiTriage } from "@/features/ai/issue";

const today = () => new Date().toISOString().slice(0, 10);

/** Link to a milestone: its page for project milestones, else the filtered list. */
export function milestoneHref(
  project: Project,
  milestone: Pick<Models["MilestoneRef"], "id" | "title" | "project_id">,
) {
  return milestone.project_id === project.id
    ? projectLink(project, "milestones", String(milestone.id))
    : projectLink(project, "issues") +
        filterSearch({
          ...parseFilters(new URLSearchParams()),
          state: "all",
          milestone: milestone.title,
        });
}

/**
 * The right-hand issue sidebar: assignees, labels, milestone, due date,
 * confidentiality, participants and the reference. Editors only appear for
 * actions the viewer's role allows; refusals roll back with a toast.
 */
export function IssueSidebar({
  project,
  issue,
  me,
  participants,
}: {
  project: Project;
  issue: Issue;
  me: Pick<Models["User"], "id" | "username">;
  participants: UserRef[];
}) {
  const can = permissions(project, me.id, issue);
  const update = useUpdateIssue(project, issue.iid);
  const format = useFormat();
  const owner = { kind: "project", item: project } as const;
  const labels = useLabels(owner);
  const milestones = useActiveMilestones(project);
  const candidates = useAssignable(project, can.metadata);
  const [due, setDue] = useState(issue.due_date ?? "");
  const overdue =
    issue.state === "opened" && !!issue.due_date && issue.due_date < today();
  const assigneeIds = issue.assignees.map((a) => a.id);
  const assign = (ids: number[]) => {
    const known = new Map<number, UserRef>(
      issue.assignees.map((a) => [a.id, a]),
    );
    for (const person of candidates.data ?? [])
      if (!known.has(person.id))
        known.set(person.id, {
          id: person.id,
          username: person.username,
          name: person.username,
        });
    update.mutate({
      body: { assignee_ids: ids },
      optimistic: {
        assignees: ids.flatMap((id) => {
          const person = known.get(id);
          return person ? [person] : [];
        }),
      },
    });
  };
  const selfAssignable =
    can.metadata &&
    !assigneeIds.includes(me.id) &&
    !!candidates.data?.some((person) => person.id === me.id);
  return (
    <aside
      aria-label="Issue details"
      className="grid content-start gap-5 rounded-xl border border-line bg-panel p-4 shadow-xs lg:sticky lg:top-4"
    >
      <Editable
        title="Assignees"
        canEdit={can.metadata}
        editor={() =>
          candidates.isError ? (
            <Retry error={candidates.error} refetch={candidates.refetch} />
          ) : (
            <AssigneePicker
              project={project}
              candidates={candidates.data ?? []}
              selected={assigneeIds}
              onChange={assign}
            />
          )
        }
      >
        {issue.assignees.length ? (
          <ul className="grid gap-2">
            {issue.assignees.map((person) => (
              <li key={person.id}>
                <Person user={person} size={24} />
              </li>
            ))}
          </ul>
        ) : (
          <p className="text-muted">
            None
            {selfAssignable && (
              <>
                {" – "}
                <button
                  type="button"
                  className="cursor-pointer text-accent hover:underline"
                  onClick={() => {
                    assign([me.id]);
                  }}
                >
                  assign yourself
                </button>
              </>
            )}
          </p>
        )}
      </Editable>
      <Editable
        title="Labels"
        canEdit={can.metadata}
        editor={() =>
          labels.isError ? (
            <Retry error={labels.error} refetch={labels.refetch} />
          ) : (
            <LabelPicker
              labels={labels.data ?? []}
              selected={issue.labels.map((l) => l.name)}
              onChange={(names) => {
                const all = [...issue.labels, ...(labels.data ?? [])];
                update.mutate({
                  body: { labels: names },
                  optimistic: {
                    labels: names.flatMap((name) => {
                      const label = all.find((l) => l.name === name);
                      return label ? [label] : [];
                    }),
                  },
                });
              }}
            />
          )
        }
      >
        {issue.labels.length ? (
          <ul aria-label="Applied labels" className="flex flex-wrap gap-1.5">
            {issue.labels.map((label) => (
              <li key={label.id} className="min-w-0">
                <Link
                  href={
                    projectLink(project, "issues") +
                    filterSearch({
                      ...parseFilters(new URLSearchParams()),
                      labels: [label.name],
                    })
                  }
                  className="rounded-full"
                >
                  <LabelChip label={label} />
                </Link>
              </li>
            ))}
          </ul>
        ) : (
          <p className="text-muted">None</p>
        )}
      </Editable>
      <Editable
        title="Milestone"
        canEdit={can.metadata}
        editor={(close) =>
          milestones.isError ? (
            <Retry error={milestones.error} refetch={milestones.refetch} />
          ) : (
            <MilestonePicker
              milestones={milestones.data ?? []}
              selected={issue.milestone?.id}
              onChange={(id) => {
                const found = milestones.data?.find((m) => m.id === id);
                update.mutate({
                  body: { milestone_id: id ?? 0 },
                  optimistic: { milestone: found ?? null },
                });
                close();
              }}
            />
          )
        }
      >
        {issue.milestone ? (
          <Link
            className="inline-flex items-center gap-1.5 font-medium wrap-anywhere hover:text-accent hover:underline"
            href={milestoneHref(project, issue.milestone)}
          >
            <Flag size={15} aria-hidden className="shrink-0 text-muted" />
            {issue.milestone.title}
          </Link>
        ) : (
          <p className="text-muted">None</p>
        )}
      </Editable>
      <Editable
        title="Due date"
        canEdit={can.metadata}
        editor={(close) => (
          <form
            className="grid gap-2"
            onSubmit={(event) => {
              event.preventDefault();
              update.mutate({
                body: { due_date: due },
                optimistic: { due_date: due || null },
              });
              close();
            }}
          >
            <label className="grid gap-1 text-sm">
              <span className="font-medium">Due date</span>
              <Input
                type="date"
                value={due}
                onChange={(event) => {
                  setDue(event.target.value);
                }}
              />
            </label>
            <div className="flex flex-wrap gap-2">
              <Button type="submit" className="h-9">
                Save
              </Button>
              {issue.due_date && (
                <Button
                  type="button"
                  variant="ghost"
                  className="h-9"
                  onClick={() => {
                    setDue("");
                    update.mutate({
                      body: { due_date: "" },
                      optimistic: { due_date: null },
                    });
                    close();
                  }}
                >
                  Remove due date
                </Button>
              )}
            </div>
          </form>
        )}
      >
        {issue.due_date ? (
          <p className="inline-flex flex-wrap items-center gap-1.5">
            <CalendarDays size={15} aria-hidden className="text-muted" />
            <span
              className={
                overdue
                  ? "font-medium text-red-700 dark:text-red-300"
                  : undefined
              }
            >
              {format.date(issue.due_date)}
            </span>
            {overdue && (
              <span className="rounded-full bg-red-100 px-2 text-xs font-semibold text-red-800 dark:bg-red-400/15 dark:text-red-300">
                Past due
              </span>
            )}
          </p>
        ) : (
          <p className="text-muted">None</p>
        )}
      </Editable>
      <Editable
        title="Confidentiality"
        canEdit={can.update}
        editor={(close) => (
          <div className="grid gap-2 p-1">
            <p className="text-xs text-muted">
              {issue.confidential
                ? "Everyone who can see the project will be able to see this issue."
                : "Only members with at least the Reporter role, the author and assignees will see this issue."}
            </p>
            <Button
              type="button"
              variant="outline"
              className="h-9"
              onClick={() => {
                update.mutate({
                  body: { confidential: !issue.confidential },
                  optimistic: { confidential: !issue.confidential },
                });
                close();
              }}
            >
              {issue.confidential
                ? "Turn off confidentiality"
                : "Turn on confidentiality"}
            </Button>
          </div>
        )}
      >
        <p className="inline-flex items-center gap-1.5">
          {issue.confidential ? (
            <>
              <EyeOff
                size={15}
                aria-hidden
                className="text-amber-700 dark:text-amber-300"
              />
              This issue is confidential
            </>
          ) : (
            <>
              <Eye size={15} aria-hidden className="text-muted" />
              Not confidential
            </>
          )}
        </p>
      </Editable>
      <NotificationsToggle project={project.id} kind="issues" iid={issue.iid} />
      <AiTriage project={project} issue={issue} canApply={can.metadata} />
      {participants.length > 0 && (
        <section aria-label="Participants" className="grid gap-2">
          <h2 className="font-semibold">
            {participants.length}{" "}
            {participants.length === 1 ? "participant" : "participants"}
          </h2>
          <ul className="flex flex-wrap gap-1.5">
            {participants.map((person) => (
              <li
                key={person.id}
                title={person.name + " (@" + person.username + ")"}
              >
                <UserAvatar user={person} size={28} />
                <span className="sr-only">
                  {person.name} (@{person.username})
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}
      <section aria-label="Reference" className="grid gap-2">
        <h2 className="font-semibold">Reference</h2>
        <div className="flex min-w-0 items-center gap-2">
          <code className="min-w-0 flex-1 truncate rounded-md bg-zinc-500/10 px-2 py-1 text-xs">
            {issue.references.full}
          </code>
          <Button
            type="button"
            size="icon"
            variant="ghost"
            className="size-8 shrink-0"
            aria-label="Copy reference"
            title="Copy reference"
            onClick={() => {
              void navigator.clipboard
                .writeText(issue.references.full)
                .then(() => toast.success("Reference copied"))
                .catch(() => toast.error("The reference couldn’t be copied."));
            }}
          >
            <Copy />
          </Button>
        </div>
      </section>
      {!can.metadata && !project.archived && (
        <p className="border-t border-line pt-3 text-xs text-muted">
          Only members with at least the Reporter role can change assignees,
          labels, the milestone and the due date.
        </p>
      )}
      {project.archived && (
        <p className="border-t border-line pt-3 text-xs text-muted">
          This project is archived and read-only.
        </p>
      )}
    </aside>
  );
}
