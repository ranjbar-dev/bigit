"use client";
import { useState } from "react";
import { useFormat } from "@/features/shared/format";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import {
  BadgeCheck,
  Check,
  Copy,
  Ellipsis,
  GitCommitHorizontal,
} from "lucide-react";
import { z } from "zod";
import { api, read, type Models } from "@/lib/api/client";
import { Form, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { LoadMore } from "@/features/shared/pages";
import { CommitPipeline } from "@/features/ci/commit";
import { GitAuthor, UserAvatar } from "@/features/shared/avatar";
import { Button } from "@/components/ui/button";
import { titlePath, usePageTitle } from "@/features/shared/title";
import { useGitPages } from "./pages";
import { RefField } from "./ref-selector";
import { link, type Project, type Browse } from "./model";

type Commit = Models["Commit"];
function commitPath(project: Project, sha: string) {
  return { path: { id: String(project.id), sha } };
}
export function Signature({
  project,
  sha,
  quiet = false,
}: {
  project: Project;
  sha: string;
  /**
   * GitLab's commit header: show a badge only for a signed commit, and
   * nothing while it is checked, when it can't be read or when unsigned.
   */
  quiet?: boolean;
}) {
  const result = useQuery({
    queryKey: ["signature", project.id, sha],
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/repository/commits/{sha}/signature", {
          params: commitPath(project, sha),
        }),
      ),
  });
  if (
    quiet &&
    (result.isPending ||
      result.error ||
      ["unsigned", "pending"].includes(result.data.status))
  )
    return null;
  if (result.isPending)
    return <span className="text-xs text-muted">Checking signature…</span>;
  if (result.error)
    return <span className="text-xs text-muted">Signature unavailable</span>;
  const { status, key_id } = result.data;
  const valid = status === "verified";
  return (
    <span
      title={[status, key_id].filter(Boolean).join(" · ")}
      className={
        "inline-flex items-center gap-1 rounded-full border px-2 py-1 text-xs font-medium " +
        (valid
          ? "border-emerald-500/40 text-emerald-700 dark:text-emerald-300"
          : "border-line text-muted")
      }
    >
      {valid && <BadgeCheck size={15} />}
      {valid ? "Verified" : "Unverified"}
    </span>
  );
}
function CommitRow({
  project,
  commit,
  signature = false,
}: {
  project: Project;
  commit: Commit;
  signature?: boolean;
}) {
  const format = useFormat();
  const href = link(project, "commit", commit.id);
  return (
    <div className="flex flex-wrap items-center gap-3 p-4">
      <GitCommitHorizontal size={18} className="text-muted" />
      <div className="grid min-w-36 flex-1 gap-1 wrap-anywhere">
        <Link href={href} className="font-semibold hover:underline">
          {commit.title || commit.id.slice(0, 8)}
        </Link>
        <p className="flex min-w-0 flex-wrap items-center gap-x-1 text-xs text-muted">
          <GitAuthor
            user={commit.author_user}
            name={commit.author_name}
            className="font-medium text-zinc-900 dark:text-zinc-100"
          />{" "}
          ·{" "}
          <time dateTime={commit.authored_at}>
            {format.dateTime(commit.authored_at)}
          </time>
        </p>
      </div>
      {signature && <CommitPipeline project={project} sha={commit.id} />}
      {signature && <Signature project={project} sha={commit.id} />}
      <Link
        className="rounded-md border border-line px-2 py-1 font-mono text-xs hover:text-accent"
        href={href}
      >
        {commit.id.slice(0, 8)}
      </Link>
    </div>
  );
}
/** Copies a commit SHA, joined to the SHA box as in GitLab. */
function CopySha({ sha }: { sha: string }) {
  const [copied, setCopied] = useState(false);
  const label = copied ? "Copied" : "Copy commit SHA";
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={() => {
        void navigator.clipboard.writeText(sha).then(() => {
          setCopied(true);
          setTimeout(() => {
            setCopied(false);
          }, 1500);
        });
      }}
      className="grid h-9 w-9 cursor-pointer place-items-center border-l border-line text-muted hover:bg-zinc-100 hover:text-zinc-950 dark:hover:bg-zinc-800 dark:hover:text-zinc-50"
    >
      {copied ? (
        <Check size={15} aria-hidden />
      ) : (
        <Copy size={15} aria-hidden />
      )}
    </button>
  );
}
/**
 * GitLab's last-commit header above a file list: author avatar, title,
 * "<author> authored <time ago>", then the pipeline status, the signature
 * badge (signed commits only), the short SHA with a copy button and History.
 */
function LatestCommit({ browse, commit }: { browse: Browse; commit: Commit }) {
  const { project, revision, path } = browse;
  const format = useFormat();
  const [expanded, setExpanded] = useState(false);
  const href = link(project, "commit", commit.id);
  const body = commit.message
    .slice(commit.message.indexOf("\n") + 1 || commit.message.length)
    .trim();
  return (
    <Panel className="p-0 sm:p-0">
      <div className="flex flex-wrap items-center gap-3 px-4 py-3">
        <UserAvatar
          user={commit.author_user ?? { name: commit.author_name }}
          size={32}
        />
        <div className="grid min-w-36 flex-1 gap-0.5 wrap-anywhere">
          <span className="flex min-w-0 items-center gap-2">
            <Link
              href={href}
              className="truncate font-semibold hover:text-accent hover:underline"
              title={commit.title}
            >
              {commit.title || commit.id.slice(0, 8)}
            </Link>
            {body && (
              <button
                type="button"
                aria-label={
                  expanded
                    ? "Hide commit description"
                    : "Show commit description"
                }
                aria-expanded={expanded}
                onClick={() => {
                  setExpanded(!expanded);
                }}
                className="grid h-5 w-6 shrink-0 cursor-pointer place-items-center rounded border border-line text-muted hover:bg-zinc-100 dark:hover:bg-zinc-800"
              >
                <Ellipsis size={14} aria-hidden />
              </button>
            )}
          </span>
          <p className="truncate text-xs text-muted">
            <span
              className="font-medium text-zinc-900 dark:text-zinc-100"
              title={
                commit.author_user?.username
                  ? "@" + commit.author_user.username
                  : undefined
              }
            >
              {commit.author_name}
            </span>{" "}
            authored{" "}
            <time
              dateTime={commit.authored_at}
              title={format.dateTime(commit.authored_at)}
            >
              {format.relative(commit.authored_at)}
            </time>
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <CommitPipeline project={project} sha={commit.id} />
          <Signature project={project} sha={commit.id} quiet />
          <span className="inline-flex h-9 items-stretch overflow-hidden rounded-lg border border-line bg-panel">
            <Link
              href={href}
              className="flex items-center px-3 font-mono text-sm hover:bg-zinc-100 hover:text-accent dark:hover:bg-zinc-800"
            >
              {commit.id.slice(0, 8)}
            </Link>
            <CopySha sha={commit.id} />
          </span>
          <Button asChild variant="outline" className="h-9">
            <Link href={link(project, "commits", revision, path || undefined)}>
              History
            </Link>
          </Button>
        </div>
      </div>
      {expanded && body && (
        <pre className="border-t border-line px-4 py-3 font-sans text-sm whitespace-pre-wrap text-muted wrap-anywhere">
          {body}
        </pre>
      )}
    </Panel>
  );
}
export function History({
  browse,
  latest = false,
}: {
  browse: Browse;
  latest?: boolean;
}) {
  const { project, revision, path } = browse;
  const list = useGitPages<Commit>(
    ["commits", project.id, revision, path, latest],
    (query) =>
      api.GET("/api/v1/projects/{id}/repository/commits", {
        params: {
          path: { id: String(project.id) },
          query: {
            ...query,
            per_page: latest ? 1 : 30,
            ref: revision,
            path: path || undefined,
          },
        },
      }),
  );
  // The latest-commit strip is one row: reserve a row, not a page, so the
  // file list below it does not move when the commit arrives.
  if (list.isPending)
    return latest ? (
      <Loading variant="inline" className="min-h-[4.5rem] justify-center" />
    ) : (
      <Loading variant="page" />
    );
  if (list.error) return <Retry error={list.error} refetch={list.refetch} />;
  if (!list.items.length)
    return <p className="text-muted">No commits for this revision.</p>;
  if (latest && list.items[0])
    return <LatestCommit browse={browse} commit={list.items[0]} />;
  return (
    <>
      <Panel className="divide-y divide-line p-0 sm:p-0">
        {list.items.map((commit, i) => (
          <CommitRow
            key={commit.id}
            commit={commit}
            project={project}
            signature={i === 0}
          />
        ))}
      </Panel>
      <LoadMore list={list} />
    </>
  );
}
function Changes({ diffs }: { diffs: Models["FileDiff"][] }) {
  if (!diffs.length) return <p className="text-muted">No file changes.</p>;
  return (
    <div className="grid min-w-0 gap-4">
      {diffs.map((diff, index) => (
        <details
          open
          className="min-w-0 overflow-hidden rounded-xl border border-line bg-panel"
          key={index}
        >
          <summary className="cursor-pointer border-b border-line p-3 font-mono text-sm wrap-anywhere">
            {diff.new_file
              ? "Added "
              : diff.deleted_file
                ? "Deleted "
                : diff.renamed_file
                  ? diff.old_path + " → "
                  : ""}
            {diff.deleted_file ? diff.old_path : diff.new_path}
          </summary>
          {diff.binary ? (
            <p className="p-4">Binary file changed</p>
          ) : (
            <pre
              tabIndex={0}
              aria-label={
                "Changes to " +
                (diff.deleted_file ? diff.old_path : diff.new_path)
              }
              className="overflow-x-auto py-2 text-xs leading-6"
            >
              <code>
                {diff.diff.split("\n").map((line, i) => (
                  <span
                    key={i}
                    className={
                      "block w-max min-w-full px-4 " +
                      (line.startsWith("+")
                        ? "bg-emerald-500/15"
                        : line.startsWith("-")
                          ? "bg-red-500/15"
                          : line.startsWith("@@")
                            ? "bg-indigo-500/10 text-accent"
                            : "")
                    }
                  >
                    {line || " "}
                  </span>
                ))}
              </code>
            </pre>
          )}
          {diff.truncated && (
            <p className="p-3 text-muted">This diff is truncated.</p>
          )}
        </details>
      ))}
    </div>
  );
}
export function CommitView({
  project,
  sha,
}: {
  project: Project;
  sha: string;
}) {
  const params = commitPath(project, sha);
  const format = useFormat();
  const commit = useQuery({
    queryKey: ["commit", project.id, sha],
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/repository/commits/{sha}", { params }),
      ),
  });
  const changes = useQuery({
    queryKey: ["changes", project.id, sha],
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/repository/commits/{sha}/diff", {
          params,
        }),
      ),
  });
  usePageTitle(
    commit.data && commit.data.title + " (" + commit.data.id.slice(0, 8) + ")",
    "Commits",
    titlePath(project.full_path),
  );
  if (commit.error)
    return <Retry error={commit.error} refetch={commit.refetch} />;
  if (!commit.data) return <Loading variant="page" />;
  const data = commit.data;
  return (
    <>
      <Panel className="grid gap-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h2 className="text-lg font-semibold wrap-anywhere">{data.title}</h2>
          <span className="flex items-center gap-3">
            <CommitPipeline project={project} sha={data.id} />
            <Signature project={project} sha={data.id} />
          </span>
        </div>
        <span className="flex min-w-0 flex-wrap items-center gap-x-1 wrap-anywhere">
          <GitAuthor
            user={data.author_user}
            name={data.author_name}
            size={24}
            className="font-medium"
          />{" "}
          authored {format.dateTime(data.authored_at)}
          {(data.committer_name !== data.author_name ||
            data.committer_email !== data.author_email) && (
            <>
              {" "}
              · committed by{" "}
              <GitAuthor
                user={data.committer_user}
                name={data.committer_name}
                size={24}
                className="font-medium"
              />
            </>
          )}
        </span>
        <code className="wrap-anywhere">{data.id}</code>
        {data.message.includes("\n") && (
          <p className="whitespace-pre-wrap wrap-anywhere">
            {data.message.slice(data.message.indexOf("\n") + 1).trim()}
          </p>
        )}
        <div className="flex flex-wrap gap-3 text-accent">
          <Link href={link(project, "tree", data.id)}>Browse files</Link>
          {data.parent_ids.map((pid) => (
            <Link key={pid} href={link(project, "commit", pid)}>
              Parent {pid.slice(0, 8)}
            </Link>
          ))}
        </div>
      </Panel>
      {changes.error ? (
        <Retry error={changes.error} refetch={changes.refetch} />
      ) : changes.data ? (
        <Changes diffs={changes.data} />
      ) : (
        <Loading />
      )}
    </>
  );
}
const revision = z
  .string()
  .trim()
  .min(1)
  .max(1024)
  .refine(
    (v) =>
      !v.includes("...") &&
      !v.startsWith("-") &&
      !v.split("/").some((p) => !p || p === "." || p === ".."),
    "Enter a branch, tag or commit.",
  );
export function Compare({
  project,
  pair,
}: {
  project: Project;
  pair?: string;
}) {
  const [from, to] = pair?.split("...") ?? [project.default_branch, ""];
  const [source, setSource] = useState(from);
  const [target, setTarget] = useState(to);
  const result = useQuery({
    queryKey: ["compare", project.id, from, to],
    enabled: !!pair,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/repository/compare", {
          params: { path: { id: String(project.id) }, query: { from, to } },
        }),
      ),
  });
  return (
    <>
      <Panel>
        <Form
          submit="Compare"
          className="items-end sm:grid-cols-[1fr_1fr_auto]"
          onSave={async (fields) => {
            const body = await z
              .object({ from: revision, to: revision })
              .parseAsync(fields);
            location.assign(
              link(project, "compare", body.from + "..." + body.to),
            );
          }}
        >
          <RefField
            project={project}
            label="From"
            name="from"
            commits
            value={source}
            onSelect={setSource}
          />
          <RefField
            project={project}
            label="To"
            name="to"
            commits
            value={target}
            onSelect={setTarget}
          />
        </Form>
      </Panel>
      {pair &&
        (result.error ? (
          <Retry error={result.error} refetch={result.refetch} />
        ) : result.data ? (
          <>
            {result.data.truncated && (
              <p role="status">Comparison truncated.</p>
            )}
            <Panel className="divide-y divide-line p-0 sm:p-0">
              {result.data.commits.length ? (
                result.data.commits.map((c) => (
                  <CommitRow key={c.id} project={project} commit={c} />
                ))
              ) : (
                <p className="p-4">No new commits.</p>
              )}
            </Panel>
            <Changes diffs={result.data.diffs} />
          </>
        ) : (
          <Loading />
        ))}
    </>
  );
}
export function Blame({ browse }: { browse: Browse }) {
  const { project, revision, path } = browse;
  const list = useGitPages<Models["BlameRange"]>(
    ["blame", project.id, revision, path],
    (query) =>
      api.GET("/api/v1/projects/{id}/repository/blame/{path}", {
        params: {
          path: { id: String(project.id), path },
          query: { ...query, ref: revision },
        },
      }),
  );
  if (list.isPending) return <Loading variant="page" />;
  if (list.error) return <Retry error={list.error} refetch={list.refetch} />;
  return (
    <>
      <Panel className="overflow-auto p-0 sm:p-0">
        {list.items.length ? (
          list.items.map((range) => (
            <div
              key={range.start}
              className="flex min-w-max border-b border-line"
            >
              <Link
                className="w-52 bg-zinc-100 px-3 py-1 text-xs text-accent dark:bg-zinc-900"
                title={range.commit.title}
                href={link(project, "commit", range.commit.id)}
              >
                <span className="flex items-center gap-1.5">
                  {range.commit.id.slice(0, 8)} ·{" "}
                  <GitAuthor
                    user={range.commit.author_user}
                    name={range.commit.author_name}
                    size={16}
                  />
                </span>
              </Link>
              <pre className="text-[13px] leading-6">
                {range.lines.map((line, i) => (
                  <span
                    id={"L" + String(range.start + i)}
                    className="block"
                    key={i}
                  >
                    <span className="inline-block w-14 pr-4 text-right text-muted">
                      {range.start + i}
                    </span>
                    {line}
                  </span>
                ))}
              </pre>
            </div>
          ))
        ) : (
          <p className="p-4">No lines to annotate.</p>
        )}
      </Panel>
      <LoadMore list={list} />
    </>
  );
}
