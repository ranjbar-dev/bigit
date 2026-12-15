"use client";
import { useRouter } from "next/navigation";
import { useQueryClient } from "@tanstack/react-query";
import { Copy } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Panel } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { api, read, type Models } from "@/lib/api/client";
import { CommitForm, mergeRequestLink, useLastCommit } from "./commit";

/**
 * The pipeline editor's "Commit changes": commits the configuration to the
 * branch (or a new one). Without the Developer role, copying stays the only
 * option.
 */
export function PipelineCommit({
  project,
  branch,
  path,
  content,
  exists,
  dirty,
}: {
  project: Models["Project"];
  branch: string;
  path: string;
  content: string;
  exists: boolean;
  /** Whether the content differs from the committed file. */
  dirty: boolean;
}) {
  const router = useRouter();
  const client = useQueryClient();
  const canCommit = project.access_level >= 30 && !project.archived;
  const last = useLastCommit(project, branch, path, canCommit && exists);
  const copy = (
    <Button
      type="button"
      variant="outline"
      className="justify-self-start"
      onClick={() => {
        void navigator.clipboard
          .writeText(content)
          .then(() => toast.success("Configuration copied."));
      }}
    >
      <Copy />
      Copy configuration
    </Button>
  );
  if (!canCommit)
    return (
      <Panel className="grid gap-3">
        <h2 className="font-semibold">Commit changes</h2>
        <p className="text-sm text-muted">
          You need at least the Developer role to commit here. Copy the
          configuration and propose it from your Git client instead.
        </p>
        {copy}
      </Panel>
    );
  if (exists && last.isPending) return <Loading />;
  return (
    <div className="grid gap-3">
      <CommitForm
        key={branch}
        current={branch}
        isBranch
        disabled={!dirty}
        defaultMessage={exists ? "Update " + path : "Add " + path}
        onCommit={async (target) => {
          const body = {
            branch: target.branch,
            start_branch: target.start_branch,
            commit_message: target.commit_message,
            content,
          };
          const params = { path: { id: String(project.id), path } };
          if (exists)
            await read(
              api.PUT("/api/v1/projects/{id}/repository/files/{path}", {
                params,
                body: { ...body, last_commit_id: last.data ?? undefined },
              }),
            );
          else
            await read(
              api.POST("/api/v1/projects/{id}/repository/files/{path}", {
                params,
                body,
              }),
            );
          await client.invalidateQueries({
            predicate: ({ queryKey }) =>
              queryKey[1] === project.id &&
              (queryKey[0] === "ci" ||
                queryKey[0] === "file" ||
                queryKey[0] === "refs" ||
                queryKey[0] === "tree"),
          });
          toast.success(
            "The configuration was committed. The push starts a pipeline.",
          );
          if (target.start_branch)
            router.push(
              target.mergeRequest
                ? mergeRequestLink(project, target.branch, branch)
                : "/" +
                    project.full_path +
                    "/-/ci/editor?branch_name=" +
                    encodeURIComponent(target.branch),
            );
        }}
      />
      {copy}
    </div>
  );
}
