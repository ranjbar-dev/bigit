"use client";
import { UserLink } from "@/features/shared/avatar";
import { useState } from "react";
import Link from "next/link";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import {
  CircleAlert,
  CircleCheck,
  CircleMinus,
  GitMerge,
  GitPullRequestClosed,
  ThumbsUp,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Alert, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { UserAvatar } from "@/features/profile/avatar";
import { TimeAgo } from "@/features/issues/components";
import { issueLink, type Project } from "@/features/issues/model";
import { link } from "@/features/repository/model";
import { api, read, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { mrKeys, useApprovals, useClosingIssues, useMergeability } from "./api";
import { mrFailure } from "./failures";
import { AutoMerge, MrPipeline } from "@/features/ci/mr";
import { MrTestSummary } from "@/features/ci/tests";
import {
  blockedReason,
  CHECKS,
  MERGE_METHODS,
  mrPermissions,
  type MergeRequest,
  type Mergeability,
} from "./model";

const id = (project: Project, mr: MergeRequest) => ({
  id: String(project.id),
  iid: mr.iid,
});

/** Refetches everything the merge widget and page show about `mr`. */
export function useRefreshMr(project: Project, iid: number) {
  const client = useQueryClient();
  return () =>
    Promise.all([
      client.invalidateQueries({ queryKey: mrKeys.mr(project.id, iid) }),
      client.invalidateQueries({ queryKey: mrKeys.list(project.id) }),
      client.invalidateQueries({
        queryKey: mrKeys.discussions(project.id, iid),
      }),
    ]);
}

/**
 * GitLab's merge widget: approvals, the list of merge checks, merge options
 * (method, squash, delete source branch, commit message) and the Merge,
 * Rebase and draft actions; merged and closed requests show their outcome.
 */
export function MergeWidget({
  project,
  mr,
  me,
}: {
  project: Project;
  mr: MergeRequest;
  me: number;
}) {
  const open = mr.state === "opened" || mr.state === "locked";
  const mergeability = useMergeability(project, mr.iid, open);
  return (
    <section
      aria-label="Merge request status"
      className="overflow-hidden rounded-xl border border-line bg-panel shadow-xs"
    >
      <MrPipeline project={project} mr={mr} />
      <MrTestSummary project={project} mr={mr} />
      <Approvals project={project} mr={mr} me={me} />
      {mr.state === "merged" ? (
        <Merged project={project} mr={mr} />
      ) : mr.state === "closed" ? (
        <div className="flex items-start gap-3 border-t border-line p-4">
          <GitPullRequestClosed
            className="mt-0.5 shrink-0 text-red-600 dark:text-red-400"
            size={20}
            aria-hidden
          />
          <p>
            <strong>Closed</strong>
            {mr.closed_by && (
              <>
                {" "}
                by <UserLink user={mr.closed_by} size={16} />
              </>
            )}
            {mr.closed_at && (
              <>
                {" "}
                <TimeAgo value={mr.closed_at} />
              </>
            )}
            . The changes were not merged into{" "}
            <code className="font-mono">{mr.target_branch}</code>.
          </p>
        </div>
      ) : mergeability.isPending ? (
        <div className="border-t border-line p-4">
          <Loading />
        </div>
      ) : mergeability.isError ? (
        <div className="border-t border-line p-4">
          <Retry error={mergeability.error} refetch={mergeability.refetch} />
        </div>
      ) : (
        <Ready
          project={project}
          mr={mr}
          me={me}
          mergeability={mergeability.data}
        />
      )}
    </section>
  );
}

function Approvals({
  project,
  mr,
  me,
}: {
  project: Project;
  mr: MergeRequest;
  me: number;
}) {
  const approvals = useApprovals(project, mr.iid);
  const client = useQueryClient();
  const refresh = useRefreshMr(project, mr.iid);
  const key = mrKeys.part(project.id, mr.iid, "approvals");
  const can = mrPermissions(project, me, mr);
  const toggle = useMutation({
    mutationFn: async (approve: boolean) =>
      approve
        ? read(
            api.POST("/api/v1/projects/{id}/merge_requests/{iid}/approve", {
              params: { path: id(project, mr), query: { sha: mr.sha } },
            }),
          )
        : read(
            api.POST("/api/v1/projects/{id}/merge_requests/{iid}/unapprove", {
              params: { path: id(project, mr) },
            }),
          ),
    onSuccess: (data) => {
      client.setQueryData(key, data);
    },
    onError: (error) => {
      toast.error(mrFailure(error, "approve"));
    },
    onSettled: async () => {
      await Promise.all([
        client.invalidateQueries({ queryKey: key }),
        client.invalidateQueries({
          queryKey: mrKeys.part(project.id, mr.iid, "mergeability"),
        }),
        refresh(),
      ]);
    },
  });
  if (approvals.isPending)
    return (
      <div className="p-4">
        <Loading />
      </div>
    );
  if (approvals.isError)
    return (
      <div className="p-4">
        <Retry error={approvals.error} refetch={approvals.refetch} />
      </div>
    );
  const data = approvals.data;
  const summary =
    data.approvals_required > 0
      ? data.approvals_left > 0
        ? "Requires " +
          String(data.approvals_left) +
          (data.approvals_left === 1 ? " approval" : " approvals") +
          " from eligible users."
        : "All required approvals given."
      : data.approved_by.length
        ? ""
        : "Approval is optional.";
  return (
    <div
      aria-label="Approvals"
      role="group"
      className="flex flex-wrap items-center gap-3 p-4"
    >
      <span
        className={cn(
          "grid size-8 shrink-0 place-items-center rounded-full",
          data.approved && data.approved_by.length
            ? "bg-emerald-100 text-emerald-700 dark:bg-emerald-400/15 dark:text-emerald-300"
            : "bg-zinc-100 text-muted dark:bg-zinc-800",
        )}
      >
        <ThumbsUp size={16} aria-hidden />
      </span>
      {(data.user_can_approve || data.user_has_approved) && can.approve && (
        <Button
          variant={data.user_has_approved ? "outline" : "default"}
          disabled={toggle.isPending}
          onClick={() => {
            toggle.mutate(!data.user_has_approved);
          }}
        >
          {data.user_has_approved ? "Revoke approval" : "Approve"}
        </Button>
      )}
      <p className="min-w-0 flex-1">
        <span className="font-medium">{summary}</span>
        {data.approved_by.length > 0 && (
          <span className="ml-1 inline-flex flex-wrap items-center gap-1 align-middle text-muted">
            Approved by
            <span className="inline-flex -space-x-1.5">
              {data.approved_by.map((approval) => (
                <UserAvatar
                  key={approval.user.id}
                  user={approval.user}
                  size={24}
                  className="ring-2 ring-panel"
                />
              ))}
            </span>
            <span>
              {data.approved_by
                .map((approval) => approval.user.name)
                .join(", ")}
            </span>
          </span>
        )}
      </p>
    </div>
  );
}

function CheckRow({ check }: { check: Models["MergeCheck"] }) {
  const passed = check.status === "success";
  const inactive = check.status === "inactive";
  const Icon = passed ? CircleCheck : inactive ? CircleMinus : CircleAlert;
  return (
    <li
      className={cn(
        "flex items-start gap-2.5 py-1.5",
        inactive && "text-muted",
      )}
    >
      <Icon
        size={18}
        aria-hidden
        className={cn(
          "mt-0.5 shrink-0",
          passed
            ? "text-emerald-600 dark:text-emerald-400"
            : inactive
              ? "text-muted"
              : "text-red-600 dark:text-red-400",
        )}
      />
      <span className="min-w-0">
        <span className="sr-only">
          {passed ? "Passed: " : inactive ? "Not required: " : "Failed: "}
        </span>
        {passed || inactive
          ? (CHECKS[check.name] ?? check.message)
          : check.message || CHECKS[check.name]}
      </span>
    </li>
  );
}

function Ready({
  project,
  mr,
  me,
  mergeability,
}: {
  project: Project;
  mr: MergeRequest;
  me: number;
  mergeability: Mergeability;
}) {
  const client = useQueryClient();
  const refresh = useRefreshMr(project, mr.iid);
  const can = mrPermissions(project, me, mr);
  const option = mergeability.squash_option;
  const forcedSquash =
    mergeability.merge_method === "squash" || option === "always";
  const [squash, setSquash] = useState(
    forcedSquash || (option !== "never" && mr.squash),
  );
  const [removeSource, setRemoveSource] = useState(
    mr.should_remove_source_branch,
  );
  const [editing, setEditing] = useState(false);
  const [mergeMessage, setMergeMessage] = useState(
    mergeability.default_merge_commit_message,
  );
  const [squashMessage, setSquashMessage] = useState(
    mergeability.default_squash_commit_message,
  );
  const [error, setError] = useState("");
  const willSquash = forcedSquash || squash;
  const method =
    mergeability.merge_method === "ff" && !willSquash
      ? "ff"
      : willSquash
        ? "squash"
        : "merge";
  const reason = blockedReason(mergeability);
  const needsRebase = mergeability.checks.some(
    (check) => check.name === "need_rebase" && check.status === "failed",
  );
  const reload = () =>
    Promise.all([
      refresh(),
      client.invalidateQueries({
        queryKey: mrKeys.part(project.id, mr.iid, "mergeability"),
      }),
      client.invalidateQueries({
        queryKey: mrKeys.part(project.id, mr.iid, "approvals"),
      }),
      client.invalidateQueries({
        queryKey: mrKeys.part(project.id, mr.iid, "versions"),
      }),
      client.invalidateQueries({
        queryKey: mrKeys.part(project.id, mr.iid, "commits"),
      }),
    ]);
  const merge = useMutation({
    mutationFn: () =>
      read(
        api.PUT("/api/v1/projects/{id}/merge_requests/{iid}/merge", {
          params: { path: id(project, mr) },
          body: {
            sha: mergeability.sha,
            squash:
              option === "always" || option === "never" ? undefined : squash,
            should_remove_source_branch: removeSource,
            merge_commit_message:
              editing && method === "merge" ? mergeMessage : undefined,
            squash_commit_message:
              editing && method === "squash" ? squashMessage : undefined,
          },
        }),
      ),
    onSuccess: (merged) => {
      client.setQueryData(mrKeys.mr(project.id, mr.iid), merged);
      toast.success("Merged into " + mr.target_branch);
    },
    onError: (failure) => {
      setError(mrFailure(failure, "merge"));
    },
    onSettled: reload,
  });
  const rebase = useMutation({
    mutationFn: () =>
      read(
        api.POST("/api/v1/projects/{id}/merge_requests/{iid}/rebase", {
          params: { path: id(project, mr) },
        }),
      ),
    onSuccess: (result) => {
      toast.success(
        result.rebased
          ? "Rebased onto " + mr.target_branch
          : "Already up to date with " + mr.target_branch,
      );
    },
    onError: (failure) => {
      setError(mrFailure(failure, "rebase"));
    },
    onSettled: reload,
  });
  const draft = useMutation({
    mutationFn: (value: boolean) =>
      read(
        api.PATCH("/api/v1/projects/{id}/merge_requests/{iid}", {
          params: { path: id(project, mr) },
          body: { draft: value },
        }),
      ),
    onSuccess: (updated) => {
      client.setQueryData(mrKeys.mr(project.id, mr.iid), updated);
    },
    onError: (failure) => {
      toast.error(mrFailure(failure, "update"));
    },
    onSettled: reload,
  });
  const failed = mergeability.checks.filter((c) => c.status === "failed");
  const busy = merge.isPending || rebase.isPending;
  const open = mr.state === "opened";
  return (
    <div className="grid gap-4 border-t border-line p-4">
      <div className="flex items-start gap-3">
        <GitMerge
          size={20}
          aria-hidden
          className={cn(
            "mt-0.5 shrink-0",
            reason ? "text-muted" : "text-emerald-600 dark:text-emerald-400",
          )}
        />
        <div className="grid min-w-0 flex-1 gap-1">
          <p className="font-semibold">
            {reason
              ? failed.length > 1
                ? "Merge blocked: " + String(failed.length) + " checks failed"
                : "Merge blocked"
              : "Ready to merge!"}
          </p>
          <ul aria-label="Merge checks" className="grid">
            {mergeability.checks
              .filter((check) => check.status !== "inactive")
              .map((check) => (
                <CheckRow key={check.name} check={check} />
              ))}
          </ul>
          {mergeability.conflicts.length > 0 && (
            <div className="mt-1 rounded-lg border border-red-500/30 bg-red-500/5 p-3 text-sm">
              <p className="font-medium">Conflicting files</p>
              <ul className="mt-1 grid gap-0.5 font-mono text-xs">
                {mergeability.conflicts.map((file) => (
                  <li key={file} className="wrap-anywhere">
                    {file}
                  </li>
                ))}
              </ul>
              <p className="mt-2 text-muted">
                Resolve the conflicts locally, for example by merging{" "}
                <code>{mr.target_branch}</code> into{" "}
                <code>{mr.source_branch}</code>, then push.
              </p>
            </div>
          )}
        </div>
      </div>
      {can.update && (
        <div className="flex flex-wrap items-center gap-2">
          <Button
            variant="outline"
            disabled={draft.isPending}
            onClick={() => {
              draft.mutate(!mr.draft);
            }}
          >
            {mr.draft ? "Mark as ready" : "Mark as draft"}
          </Button>
        </div>
      )}
      {needsRebase && can.push && (
        <div className="flex flex-wrap items-center gap-2 rounded-lg bg-amber-500/10 p-3">
          <p className="min-w-0 flex-1">
            Fast-forward merge is not possible. Rebase the source branch onto
            the target branch.
          </p>
          <Button
            variant="outline"
            disabled={busy}
            onClick={() => {
              setError("");
              rebase.mutate();
            }}
          >
            {rebase.isPending ? "Rebasing…" : "Rebase"}
          </Button>
        </div>
      )}
      {mergeability.user_can_merge && (
        <form
          aria-label="Merge"
          className="grid gap-3"
          onSubmit={(event) => {
            event.preventDefault();
            if (reason || busy) return;
            setError("");
            merge.mutate();
          }}
        >
          <p className="text-sm text-muted">
            Merge method:{" "}
            <strong className="text-zinc-950 dark:text-zinc-50">
              {MERGE_METHODS[method]}
            </strong>
            {method === "ff" &&
              " — the target branch moves to the source branch’s last commit; no merge commit is created."}
          </p>
          <div className="flex flex-wrap gap-x-5 gap-y-2">
            <label className="flex items-center gap-2">
              <input
                type="checkbox"
                checked={removeSource}
                onChange={(event) => {
                  setRemoveSource(event.target.checked);
                }}
                className="size-4 accent-indigo-600"
              />
              Delete source branch
            </label>
            {option !== "never" && mergeability.merge_method !== "squash" && (
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={willSquash}
                  disabled={option === "always"}
                  onChange={(event) => {
                    setSquash(event.target.checked);
                  }}
                  className="size-4 accent-indigo-600"
                />
                Squash commits
                {option === "always" && (
                  <span className="text-xs text-muted">
                    (required in this project)
                  </span>
                )}
              </label>
            )}
            {method !== "ff" && (
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={editing}
                  onChange={(event) => {
                    setEditing(event.target.checked);
                  }}
                  className="size-4 accent-indigo-600"
                />
                Edit commit message
              </label>
            )}
          </div>
          {editing && method !== "ff" && (
            <label className="grid gap-1.5">
              <span className="font-medium">
                {method === "squash"
                  ? "Squash commit message"
                  : "Merge commit message"}
              </span>
              <textarea
                value={method === "squash" ? squashMessage : mergeMessage}
                rows={method === "squash" ? 3 : 6}
                maxLength={65536}
                onChange={(event) => {
                  if (method === "squash") setSquashMessage(event.target.value);
                  else setMergeMessage(event.target.value);
                }}
                className="rounded-lg border border-zinc-300 bg-panel px-3 py-2 font-mono text-xs leading-5 dark:border-zinc-600"
              />
            </label>
          )}
          <div className="flex flex-wrap items-center gap-3">
            <Button
              type="submit"
              disabled={!!reason || busy}
              aria-describedby={reason ? "merge-blocked" : undefined}
              className="bg-emerald-700 hover:bg-emerald-800"
            >
              {merge.isPending ? "Merging…" : "Merge"}
            </Button>
            {reason && (
              <span id="merge-blocked" className="text-sm text-muted">
                {reason}
              </span>
            )}
          </div>
        </form>
      )}
      {open && (
        <AutoMerge
          project={project}
          mr={mr}
          mergeability={mergeability}
          onChange={reload}
        />
      )}
      {!mergeability.user_can_merge && (
        <p className="text-sm text-muted">
          Ready to merge by members who can write to{" "}
          <code className="font-mono">{mr.target_branch}</code>.
        </p>
      )}
      {error && <Alert>{error}</Alert>}
    </div>
  );
}

function Merged({ project, mr }: { project: Project; mr: MergeRequest }) {
  const closes = useClosingIssues(project, mr.iid);
  return (
    <div className="grid gap-3 border-t border-line p-4">
      <div className="flex items-start gap-3">
        <GitMerge
          className="mt-0.5 shrink-0 text-indigo-600 dark:text-indigo-400"
          size={20}
          aria-hidden
        />
        <p className="min-w-0">
          <strong>Merged</strong>
          {mr.merged_by && (
            <>
              {" "}
              by <UserLink user={mr.merged_by} size={16} />
            </>
          )}
          {mr.merged_at && (
            <>
              {" "}
              <TimeAgo value={mr.merged_at} />
            </>
          )}
          . The changes were merged into{" "}
          <code className="font-mono">{mr.target_branch}</code>
          {mr.merge_commit_sha && (
            <>
              {" "}
              with{" "}
              <Link
                href={link(project, "commit", mr.merge_commit_sha)}
                className="font-mono text-accent hover:underline"
              >
                {mr.merge_commit_sha.slice(0, 8)}
              </Link>
            </>
          )}
          .
        </p>
      </div>
      {closes.data && closes.data.length > 0 && (
        <div>
          <p className="text-sm font-medium">
            {closes.data.length === 1
              ? "Closed this issue:"
              : "Closed these issues:"}
          </p>
          <ul aria-label="Closed issues" className="mt-1 grid gap-1">
            {closes.data.map((issue) => (
              <li key={issue.id} className="flex min-w-0 items-center gap-2">
                <Link
                  href={issueLink(project, issue.iid)}
                  className="text-accent hover:underline"
                >
                  {issue.references.short}
                </Link>
                <span className="truncate">{issue.title}</span>
                <span className="text-xs text-muted">
                  ({issue.state === "closed" ? "closed" : "open"})
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}
