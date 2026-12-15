"use client";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import { ChevronRight, Download, File, Folder } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { Breadcrumbs, NotFound, TimeAgo } from "@/features/issues/components";
import { isNotFound, projectLink, type Project } from "@/features/issues/model";
import { api, ApiFailure, read } from "@/lib/api/client";
import { ciKeys, useJob } from "./api";
import { artifactsDownload } from "./job";
import { artifactsLink, formatBytes, jobLink, pipelineLink } from "./model";

/** `/-/jobs/<id>/artifacts/browse[/<path>]` (GitLab's artifacts browser). */
/** One file out of the archive (`GET …/artifacts/*path`; served as an attachment). */
export const artifactFile = (
  project: { id: number },
  job: number,
  path: string,
) =>
  "/api/v1/projects/" +
  String(project.id) +
  "/jobs/" +
  String(job) +
  "/artifacts/" +
  path.split("/").map(encodeURIComponent).join("/");

export function ArtifactsBrowser({
  project,
  id,
  path,
}: {
  project: Project;
  id: number;
  path: string;
}) {
  const job = useJob(project, id);
  const tree = useQuery({
    queryKey: ciKeys.artifacts(project.id, id, path),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/jobs/{job_id}/artifacts/tree", {
          params: {
            path: { id: String(project.id), job_id: id },
            query: path ? { path } : undefined,
          },
        }),
      ),
  });
  const parts = path.split("/").filter(Boolean);
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[
          { label: "Pipelines", href: projectLink(project, "pipelines") },
          ...(job.data
            ? [
                {
                  label: "#" + String(job.data.pipeline.id),
                  href: pipelineLink(project, job.data.pipeline.id),
                },
                { label: job.data.name, href: jobLink(project, id) },
              ]
            : [{ label: "Job #" + String(id), href: jobLink(project, id) }]),
          { label: "Artifacts" },
        ]}
        title={[
          "Artifacts",
          (job.data?.name ?? "Job") + " (#" + String(id) + ")",
          "Jobs",
        ]}
      />
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="grid gap-1">
          <h1 className="text-2xl font-semibold tracking-tight">Artifacts</h1>
          {job.data?.artifacts_file && (
            <p className="text-sm text-muted">
              {formatBytes(job.data.artifacts_file.size)}
              {job.data.artifacts_file.expire_at && (
                <>
                  {" · "}
                  {Date.parse(job.data.artifacts_file.expire_at) > Date.now()
                    ? "removed "
                    : "expired "}
                  <TimeAgo value={job.data.artifacts_file.expire_at} />
                </>
              )}
            </p>
          )}
        </div>
        <Button asChild variant="outline">
          <a href={artifactsDownload(project, id)} download>
            <Download />
            Download artifacts archive
          </a>
        </Button>
      </div>
      <nav aria-label="Artifacts path">
        <ol className="flex flex-wrap items-center gap-1 font-mono text-sm">
          <li>
            <Link
              href={artifactsLink(project, id)}
              className="text-accent hover:underline"
              aria-current={parts.length ? undefined : "page"}
            >
              artifacts
            </Link>
          </li>
          {parts.map((part, index) => {
            const current = index === parts.length - 1;
            return (
              <li key={index} className="flex items-center gap-1">
                <ChevronRight size={14} aria-hidden className="text-muted" />
                {current ? (
                  <span aria-current="page">{part}</span>
                ) : (
                  <Link
                    href={artifactsLink(
                      project,
                      id,
                      parts.slice(0, index + 1).join("/"),
                    )}
                    className="text-accent hover:underline"
                  >
                    {part}
                  </Link>
                )}
              </li>
            );
          })}
        </ol>
      </nav>
      {tree.isPending ? (
        <Loading />
      ) : tree.isError ? (
        isNotFound(tree.error) ? (
          <NotFound
            what="artifact"
            back={{ href: jobLink(project, id), label: "Back to the job" }}
          />
        ) : tree.error instanceof ApiFailure && tree.error.status === 422 ? (
          <Panel className="text-muted">
            The artifacts archive can’t be read. Download it instead.
          </Panel>
        ) : (
          <Retry error={tree.error} refetch={tree.refetch} />
        )
      ) : (
        <>
          <Panel className="relative overflow-x-auto p-0 sm:p-0">
            <table className="w-full text-sm">
              <caption className="sr-only">
                Files in {path || "the artifacts archive"}
              </caption>
              <thead className="border-b border-line text-left text-xs text-muted">
                <tr>
                  <th className="p-3 font-semibold">Name</th>
                  <th className="w-32 p-3 text-right font-semibold">Size</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-line">
                {parts.length > 0 && (
                  <tr>
                    <td className="p-3" colSpan={2}>
                      <Link
                        href={artifactsLink(
                          project,
                          id,
                          parts.slice(0, -1).join("/"),
                        )}
                        className="font-mono text-accent hover:underline"
                        aria-label="Up to the parent directory"
                      >
                        ..
                      </Link>
                    </td>
                  </tr>
                )}
                {[...tree.data.entries]
                  .sort((a, b) =>
                    a.type === b.type
                      ? a.name.localeCompare(b.name)
                      : a.type === "directory"
                        ? -1
                        : 1,
                  )
                  .map((entry) => (
                    <tr key={entry.path}>
                      <td className="p-3">
                        {entry.type === "directory" ? (
                          <Link
                            href={artifactsLink(project, id, entry.path)}
                            className="flex items-center gap-2 text-accent hover:underline"
                          >
                            <Folder
                              size={16}
                              aria-hidden
                              className="shrink-0"
                            />
                            <span className="font-mono wrap-anywhere">
                              {entry.name}
                            </span>
                          </Link>
                        ) : (
                          <a
                            href={artifactFile(project, id, entry.path)}
                            className="flex items-center gap-2 text-accent hover:underline"
                            title={"Download " + entry.name}
                          >
                            <File
                              size={16}
                              aria-hidden
                              className="shrink-0 text-muted"
                            />
                            <span className="font-mono wrap-anywhere">
                              {entry.name}
                            </span>
                          </a>
                        )}
                      </td>
                      <td className="p-3 text-right text-muted">
                        {entry.size != null && entry.type !== "directory"
                          ? formatBytes(entry.size)
                          : ""}
                      </td>
                    </tr>
                  ))}
              </tbody>
            </table>
            {!tree.data.entries.length && (
              <p className="p-4 text-muted">This directory is empty.</p>
            )}
          </Panel>
          {tree.data.truncated && (
            <p className="text-sm text-muted">
              The archive has more entries than can be listed. Download it to
              see every file.
            </p>
          )}
        </>
      )}
    </div>
  );
}
