"use client";
import Link from "next/link";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Copy, Milestone as Flag } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { UserAvatar } from "@/features/profile/avatar";
import { Retry } from "@/features/shared/form";
import { api, read, type Models } from "@/lib/api/client";
import { LabelChip, Person } from "@/features/issues/components";
import {
  projectLink,
  type Project,
  type UserRef,
} from "@/features/issues/model";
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
import { milestoneHref } from "@/features/issues/sidebar";
import { NotificationsToggle } from "@/features/issues/subscription";
import { mrKeys, useApprovals } from "./api";
import { mrFailure } from "./failures";
import {
  mrFilterSearch,
  mrPermissions,
  parseMrFilters,
  type MergeRequest,
} from "./model";

const REVIEW_STATE: Record<string, string> = {
  pending: "Review requested",
  reviewed: "Reviewed",
  requested_changes: "Requested changes",
};

/** Saves a merge request change and refreshes the page's merge request data. */
export function useUpdateMr(project: Project, iid: number) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (body: Models["UpdateMergeRequest"]) =>
      read(
        api.PATCH("/api/v1/projects/{id}/merge_requests/{iid}", {
          params: { path: { id: String(project.id), iid } },
          body,
        }),
      ),
    onSuccess: (mr) => {
      client.setQueryData(mrKeys.mr(project.id, iid), mr);
    },
    onError: (error) => {
      toast.error(mrFailure(error, "update"));
    },
    onSettled: () =>
      Promise.all([
        client.invalidateQueries({ queryKey: mrKeys.mr(project.id, iid) }),
        client.invalidateQueries({ queryKey: mrKeys.list(project.id) }),
        client.invalidateQueries({
          queryKey: mrKeys.discussions(project.id, iid),
        }),
        client.invalidateQueries({
          queryKey: mrKeys.part(project.id, iid, "mergeability"),
        }),
      ]),
  });
}

/**
 * The merge request sidebar: assignees, reviewers (with their review and
 * approval state), labels, milestone, participants and the reference.
 */
export function MrSidebar({
  project,
  mr,
  me,
  participants,
}: {
  project: Project;
  mr: MergeRequest;
  me: number;
  participants: UserRef[];
}) {
  const can = mrPermissions(project, me, mr);
  const update = useUpdateMr(project, mr.iid);
  const owner = { kind: "project", item: project } as const;
  const labels = useLabels(owner);
  const milestones = useActiveMilestones(project);
  const candidates = useAssignable(project, can.metadata);
  const approvals = useApprovals(project, mr.iid);
  const approved = new Set(
    approvals.data?.approved_by.map((a) => a.user.id) ?? [],
  );
  const people = (
    title: "Assignees" | "Reviewers",
    users: UserRef[],
    field: "assignee_ids" | "reviewer_ids",
  ) => (
    <Editable
      title={title}
      canEdit={can.metadata}
      editor={() =>
        candidates.isError ? (
          <Retry error={candidates.error} refetch={candidates.refetch} />
        ) : (
          <AssigneePicker
            project={project}
            label={title}
            candidates={candidates.data ?? []}
            selected={users.map((u) => u.id)}
            onChange={(ids) => {
              update.mutate({ [field]: ids });
            }}
          />
        )
      }
    >
      {users.length ? (
        <ul className="grid gap-2">
          {users.map((person) => {
            const review = mr.reviewers.find((r) => r.user.id === person.id);
            return (
              <li
                key={person.id}
                className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5"
              >
                <Person user={person} size={24} />
                {field === "reviewer_ids" && (
                  <span className="text-xs text-muted">
                    {approved.has(person.id)
                      ? "Approved"
                      : (REVIEW_STATE[review?.state ?? "pending"] ??
                        review?.state)}
                  </span>
                )}
              </li>
            );
          })}
        </ul>
      ) : (
        <p className="text-muted">
          None
          {can.metadata && !users.some((u) => u.id === me) && (
            <>
              {" – "}
              <button
                type="button"
                className="cursor-pointer text-accent hover:underline"
                onClick={() => {
                  update.mutate({ [field]: [me] });
                }}
              >
                {field === "assignee_ids"
                  ? "assign yourself"
                  : "request a review from yourself"}
              </button>
            </>
          )}
        </p>
      )}
    </Editable>
  );
  return (
    <aside
      aria-label="Merge request details"
      className="grid content-start gap-5 rounded-xl border border-line bg-panel p-4 shadow-xs lg:sticky lg:top-4"
    >
      {people("Assignees", mr.assignees, "assignee_ids")}
      {people(
        "Reviewers",
        mr.reviewers.map((r) => r.user),
        "reviewer_ids",
      )}
      <Editable
        title="Labels"
        canEdit={can.metadata}
        editor={() =>
          labels.isError ? (
            <Retry error={labels.error} refetch={labels.refetch} />
          ) : (
            <LabelPicker
              labels={labels.data ?? []}
              selected={mr.labels.map((l) => l.name)}
              onChange={(names) => {
                update.mutate({ labels: names });
              }}
            />
          )
        }
      >
        {mr.labels.length ? (
          <ul aria-label="Applied labels" className="flex flex-wrap gap-1.5">
            {mr.labels.map((label) => (
              <li key={label.id} className="min-w-0">
                <Link
                  href={
                    projectLink(project, "merge_requests") +
                    mrFilterSearch({
                      ...parseMrFilters(new URLSearchParams()),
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
              selected={mr.milestone?.id}
              onChange={(id) => {
                update.mutate({ milestone_id: id ?? 0 });
                close();
              }}
            />
          )
        }
      >
        {mr.milestone ? (
          <Link
            className="inline-flex items-center gap-1.5 font-medium wrap-anywhere hover:text-accent hover:underline"
            href={milestoneHref(project, mr.milestone)}
          >
            <Flag size={15} aria-hidden className="shrink-0 text-muted" />
            {mr.milestone.title}
          </Link>
        ) : (
          <p className="text-muted">None</p>
        )}
      </Editable>
      <NotificationsToggle
        project={project.id}
        kind="merge_requests"
        iid={mr.iid}
      />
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
            {mr.references.full}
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
                .writeText(mr.references.full)
                .then(() => toast.success("Reference copied"))
                .catch(() => toast.error("The reference couldn’t be copied."));
            }}
          >
            <Copy />
          </Button>
        </div>
        <div className="flex min-w-0 items-center gap-2 text-xs text-muted">
          <span className="shrink-0">Source branch</span>
          <code className="min-w-0 flex-1 truncate rounded-md bg-zinc-500/10 px-2 py-1">
            {mr.source_branch}
          </code>
          <Button
            type="button"
            size="icon"
            variant="ghost"
            className="size-8 shrink-0"
            aria-label="Copy source branch name"
            title="Copy source branch name"
            onClick={() => {
              void navigator.clipboard
                .writeText(mr.source_branch)
                .then(() => toast.success("Branch name copied"))
                .catch(() =>
                  toast.error("The branch name couldn’t be copied."),
                );
            }}
          >
            <Copy />
          </Button>
        </div>
      </section>
      {!can.metadata && !project.archived && (
        <p className="border-t border-line pt-3 text-xs text-muted">
          Only members with at least the Developer role can change assignees,
          reviewers, labels and the milestone.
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
