"use client";
import { useId, useState } from "react";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import { GitBranch, GitMerge } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAccount } from "@/features/auth/account";
import { Alert } from "@/features/shared/form";
import { useHydrated } from "@/features/shared/hydrated";
import { failureText } from "@/features/content/ui";
import { api, ApiFailure, failure, type Models } from "@/lib/api/client";

type Project = Pick<Models["Project"], "id" | "full_path">;

/** What a commit form produced: where to commit and whether to open a merge request. */
export type CommitTarget = {
  branch: string;
  start_branch?: string;
  commit_message: string;
  mergeRequest: boolean;
};

/** Git branch names the server accepts (a subset of `git check-ref-format`). */
export function branchProblem(name: string) {
  if (!name) return "Enter a branch name.";
  if (name.length > 255) return "Branch names can have at most 255 characters.";
  if (
    /[\s~^:?*[\\]|\.\.|@\{|\/\/|^[/.-]|[/.]$|\.lock$|^@$/.test(name) ||
    /[\p{Cc}]/u.test(name)
  )
    return "This is not a valid branch name.";
  return undefined;
}

/**
 * Where the commit goes: onto `current` (a branch), or onto a new branch
 * started from it. Refs that are not branches (tags, commits) always need a
 * new branch.
 */
export function commitTarget({
  current,
  isBranch,
  newBranch,
  branchName,
  message,
  fallbackMessage,
  mergeRequest,
}: {
  current: string;
  isBranch: boolean;
  newBranch: boolean;
  branchName: string;
  message: string;
  fallbackMessage: string;
  mergeRequest: boolean;
}): CommitTarget | { problem: string } {
  const commit_message = message.trim() || fallbackMessage;
  if (!commit_message) return { problem: "Enter a commit message." };
  if (newBranch || !isBranch) {
    const name = branchName.trim();
    const problem = branchProblem(name);
    if (problem) return { problem };
    if (name === current)
      return { problem: "Choose a name other than the current branch." };
    return {
      branch: name,
      start_branch: current,
      commit_message,
      mergeRequest,
    };
  }
  return { branch: current, commit_message, mergeRequest: false };
}

/** The message for a failed commit: conflicts and protected branches get their own. */
export function commitFailure(error: unknown) {
  if (error instanceof ApiFailure) {
    if (error.status === 409)
      return "Someone changed this file or the branch since you opened it. Your changes were not committed: copy them, reload the page and apply them again, or commit to a new branch.";
    if (error.status === 403)
      return "You are not allowed to push to this branch (it may be protected). Commit to a new branch and open a merge request instead.";
    if (error.status === 413)
      return "The file is too large to commit from the browser (at most 10 MiB).";
  }
  return failureText(error);
}

/**
 * Whether `ref` is a branch of the project. The API has no single-branch
 * read, so this pages through the branch list (default branch: no request).
 */
export function useIsBranch(
  project: Project & { default_branch?: string },
  ref: string,
) {
  return useQuery({
    queryKey: ["refs", project.id, "is-branch", ref],
    queryFn: async () => {
      if (ref === project.default_branch) return true;
      let cursor: string | undefined;
      for (let page = 0; page < 100; page++) {
        const { response, data, error } = await api.GET(
          "/api/v1/projects/{id}/repository/branches",
          {
            params: {
              path: { id: String(project.id) },
              query: { cursor, per_page: 100 },
            },
          },
        );
        if (!response.ok || !data) throw failure(response, error);
        if (data.some((branch) => branch.name === ref)) return true;
        const next = response.headers.get("X-Next-Cursor") || undefined;
        if (!next || next === cursor) return false;
        cursor = next;
      }
      return false;
    },
  });
}

/** The newest commit touching `path` at `ref` (`last_commit_id` for conflict checks). */
export function useLastCommit(
  project: Project,
  ref: string,
  path: string,
  enabled = true,
) {
  return useQuery({
    queryKey: ["file", project.id, ref, path, "last-commit"],
    enabled,
    staleTime: Infinity,
    queryFn: async () => {
      const { response, data, error } = await api.GET(
        "/api/v1/projects/{id}/repository/commits",
        {
          params: {
            path: { id: String(project.id) },
            query: { ref, path, per_page: 1 },
          },
        },
      );
      if (!response.ok || !data) throw failure(response, error);
      return data.at(0)?.id ?? null;
    },
  });
}

/** `?merge_request[source_branch]=…&merge_request[target_branch]=…` on the new merge request page. */
export function mergeRequestLink(
  project: Pick<Project, "full_path">,
  source: string,
  target: string,
) {
  return (
    "/" +
    project.full_path +
    "/-/merge_requests/new?" +
    new URLSearchParams({
      "merge_request[source_branch]": source,
      "merge_request[target_branch]": target,
    }).toString()
  );
}

/**
 * GitLab's "Commit changes" block: a commit message, the target branch or a
 * new branch (then "Start a new merge request"), and the submit button. The
 * caller performs the commit in `onCommit`; its failures are shown here.
 */
export function CommitForm({
  current,
  isBranch,
  defaultMessage,
  submit = "Commit changes",
  onCommit,
  disabled = false,
  extraProblem,
  cancel,
}: {
  current: string;
  isBranch: boolean;
  defaultMessage: string;
  submit?: string;
  onCommit: (target: CommitTarget) => Promise<void>;
  disabled?: boolean;
  /** A problem with the rest of the form (checked before committing). */
  extraProblem?: () => string | undefined;
  /** Where "Cancel" leads (no Cancel button without it). */
  cancel?: string;
}) {
  const id = useId();
  const hydrated = useHydrated();
  const account = useAccount();
  const [message, setMessage] = useState("");
  const [newBranch, setNewBranch] = useState(!isBranch);
  const [branchName, setBranchName] = useState(
    () =>
      (account.data?.username ?? "patch") +
      "-" +
      current.replace(/[^\w.-]+/g, "-").replace(/^[-.]+/, "") +
      "-patch-" +
      String(Math.floor(Math.random() * 90000) + 10000),
  );
  const [mergeRequest, setMergeRequest] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const useNew = newBranch || !isBranch;
  return (
    <form
      method="post"
      aria-label="Commit changes"
      className="grid gap-4 rounded-xl border border-line bg-panel p-4 shadow-xs sm:p-5"
      onSubmit={(event) => {
        event.preventDefault();
        if (busy) return;
        const problem = extraProblem?.();
        if (problem) {
          setError(problem);
          return;
        }
        const target = commitTarget({
          current,
          isBranch,
          newBranch,
          branchName,
          message,
          fallbackMessage: defaultMessage,
          mergeRequest,
        });
        if ("problem" in target) {
          setError(target.problem);
          return;
        }
        setBusy(true);
        setError("");
        onCommit(target)
          .catch((failure: unknown) => {
            setError(commitFailure(failure));
          })
          .finally(() => {
            setBusy(false);
          });
      }}
    >
      <h2 className="font-semibold">Commit changes</h2>
      <fieldset disabled={busy} className="grid min-w-0 gap-4">
        <label className="grid gap-1.5">
          <span className="font-medium">Commit message</span>
          <textarea
            value={message}
            placeholder={defaultMessage}
            rows={3}
            maxLength={10000}
            className="min-w-0 rounded-lg border border-zinc-300 bg-panel px-3 py-2 text-base shadow-xs sm:text-sm dark:border-zinc-600"
            onChange={(event) => {
              setMessage(event.target.value);
            }}
          />
        </label>
        <fieldset className="grid gap-2">
          <legend className="mb-1 font-medium">Branch</legend>
          {isBranch && (
            <label className="flex items-center gap-2">
              <input
                type="radio"
                name={id + "-branch"}
                checked={!newBranch}
                onChange={() => {
                  setNewBranch(false);
                }}
                className="size-4 accent-indigo-600"
              />
              <span>
                Commit to the current{" "}
                <code className="rounded bg-zinc-500/10 px-1 font-mono text-sm">
                  {current}
                </code>{" "}
                branch
              </span>
            </label>
          )}
          <label className="flex items-center gap-2">
            <input
              type="radio"
              name={id + "-branch"}
              checked={useNew}
              onChange={() => {
                setNewBranch(true);
              }}
              className="size-4 accent-indigo-600"
            />
            <span>
              {isBranch
                ? "Commit to a new branch"
                : "Commit to a new branch (" + current + " is not a branch)"}
            </span>
          </label>
          {useNew && (
            <div className="ml-6 grid gap-3">
              <label className="grid gap-1.5 sm:max-w-md">
                <span className="flex items-center gap-1.5 text-sm font-medium">
                  <GitBranch size={14} aria-hidden />
                  New branch name
                </span>
                <Input
                  value={branchName}
                  className="font-mono"
                  spellCheck={false}
                  maxLength={255}
                  onChange={(event) => {
                    setBranchName(event.target.value);
                  }}
                />
              </label>
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={mergeRequest}
                  onChange={(event) => {
                    setMergeRequest(event.target.checked);
                  }}
                  className="size-4 accent-indigo-600"
                />
                <span className="inline-flex items-center gap-1.5">
                  <GitMerge size={14} aria-hidden />
                  Create a merge request for this change
                </span>
              </label>
            </div>
          )}
        </fieldset>
        {error && <Alert>{error}</Alert>}
        <div className="flex flex-wrap gap-2">
          <Button type="submit" disabled={busy || disabled || !hydrated}>
            {busy ? "Committing…" : submit}
          </Button>
          {cancel && (
            <Button variant="ghost" asChild>
              <Link href={cancel}>Cancel</Link>
            </Button>
          )}
        </div>
      </fieldset>
    </form>
  );
}
