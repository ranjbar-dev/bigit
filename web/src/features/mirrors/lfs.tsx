"use client";
import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { HardDrive } from "lucide-react";
import { toast } from "sonner";
import { Alert, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useFormat } from "@/features/shared/format";
import { formatBytes } from "@/features/ci/model";
import { failureText } from "@/features/content/ui";
import { isNotFound } from "@/features/issues/model";
import { api, read, type Models } from "@/lib/api/client";

type Project = Models["Project"];

/**
 * Settings > Repository > Git Large File Storage: the switch and the usage.
 * `embedded` leaves out the panel and its heading (inside a settings block).
 */
export function LfsSettings({
  project,
  embedded = false,
}: {
  project: Project;
  embedded?: boolean;
}) {
  const client = useQueryClient();
  const format = useFormat();
  const key = ["lfs", project.id] as const;
  const settings = useQuery({
    queryKey: key,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/lfs", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const canChange = !project.archived;
  if (settings.isPending) return <Loading />;
  if (settings.isError)
    return isNotFound(settings.error) ? null : (
      <Retry error={settings.error} refetch={settings.refetch} />
    );
  const data = settings.data;
  const share = data.storage_limit
    ? Math.min(100, (data.storage_size / data.storage_limit) * 100)
    : 0;
  const body = (
    <>
      <label className="flex items-start gap-2.5">
        <input
          type="checkbox"
          className="mt-1 size-4 accent-indigo-600"
          checked={data.lfs_enabled}
          disabled={!canChange || busy}
          onChange={(event) => {
            const enabled = event.target.checked;
            setBusy(true);
            setError("");
            read(
              api.PUT("/api/v1/projects/{id}/lfs", {
                params: { path: { id: String(project.id) } },
                body: { lfs_enabled: enabled },
              }),
            )
              .then((updated) => {
                client.setQueryData(key, updated);
                toast.success(
                  enabled ? "Git LFS is enabled." : "Git LFS is disabled.",
                );
              })
              .catch((failure: unknown) => {
                setError(failureText(failure));
              })
              .finally(() => {
                setBusy(false);
              });
          }}
        />
        <span className="grid">
          <span className="font-medium">Enable Git LFS for this project</span>
          <span className="text-sm text-muted">
            {canChange
              ? "With LFS off, LFS pushes and downloads are refused."
              : "Archived projects can’t change this setting."}
          </span>
        </span>
      </label>
      {error && <Alert>{error}</Alert>}
      <div className="grid gap-2">
        <p className="text-sm">
          <span className="font-medium">Storage used:</span>{" "}
          {formatBytes(data.storage_size)} of {formatBytes(data.storage_limit)}{" "}
          ({format.number(data.objects_count)}{" "}
          {data.objects_count === 1 ? "object" : "objects"})
        </p>
        <div
          role="meter"
          aria-label="LFS storage used"
          aria-valuemin={0}
          aria-valuemax={data.storage_limit}
          aria-valuenow={data.storage_size}
          aria-valuetext={
            formatBytes(data.storage_size) +
            " of " +
            formatBytes(data.storage_limit)
          }
          className="h-2 overflow-hidden rounded-full bg-zinc-200 dark:bg-zinc-800"
        >
          <div
            className="h-full rounded-full bg-indigo-600 dark:bg-indigo-400"
            style={{ width: String(share) + "%" }}
          />
        </div>
        <p className="text-xs text-muted">
          Files larger than {formatBytes(data.max_object_size)} can’t be
          uploaded.
        </p>
      </div>
      <div className="grid gap-2">
        <h3 className="text-sm font-semibold">Set up the Git LFS client</h3>
        <pre
          tabIndex={0}
          aria-label="Git LFS client setup"
          className="overflow-x-auto rounded-lg bg-zinc-500/10 p-4 font-mono text-xs leading-6"
        >
          {
            'git lfs install\ngit lfs track "*.psd"\ngit add .gitattributes\ngit commit -m "Track PSD files with Git LFS"\ngit push'
          }
        </pre>
        <p className="text-xs text-muted">
          Push over HTTPS with a personal access token. Over SSH, the client
          authenticates with{" "}
          <code className="font-mono">git-lfs-authenticate</code> and transfers
          objects over HTTPS.
        </p>
      </div>
    </>
  );
  if (embedded) return <div className="grid max-w-2xl gap-4">{body}</div>;
  return (
    <Panel className="grid gap-4">
      <div className="grid gap-1">
        <h2 className="flex items-center gap-2 font-semibold">
          <HardDrive size={18} aria-hidden />
          Git Large File Storage (LFS)
        </h2>
        <p className="text-sm text-muted">
          Store large files such as audio, video and graphics outside the Git
          repository. Git keeps small pointer files.
        </p>
      </div>
      {body}
    </Panel>
  );
}
