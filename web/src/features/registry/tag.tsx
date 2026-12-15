"use client";
import { UserHandle } from "@/features/shared/avatar";
import { useRouter } from "next/navigation";
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { RotateCw, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Panel, Retry, Section } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useFormat } from "@/features/shared/format";
import { Breadcrumbs, TimeAgo } from "@/features/issues/components";
import type { Project } from "@/features/issues/model";
import { formatBytes } from "@/features/ci/model";
import { api, complete, read, type Models } from "@/lib/api/client";
import { registryKeys, useRepository, useTagDetail } from "./api";
import { ScanBadge, SignatureStatus } from "./badges";
import {
  platformLabel,
  registryLink,
  registryPermissions,
  shortDigest,
} from "./model";
import { CodeBlock, ConfirmDialog, CopyButton, Fact, toastFailure } from "./ui";
import { VulnerabilityList } from "./vulnerabilities";

function ConfigSummary({ config }: { config: Models["ImageConfig"] }) {
  const format = useFormat();
  const labels = Object.entries(config.labels);
  return (
    <div className="grid gap-3">
      <dl className="grid grid-cols-[repeat(auto-fit,minmax(10rem,1fr))] gap-4">
        <Fact term="OS / architecture">
          {[config.os, config.architecture, config.variant]
            .filter(Boolean)
            .join("/") || "—"}
        </Fact>
        <Fact term="Created">
          {config.created ? format.dateTime(config.created) : "—"}
        </Fact>
      </dl>
      {labels.length > 0 && (
        <div className="grid gap-1.5">
          <h3 className="text-xs font-semibold text-muted">Labels</h3>
          <dl className="grid gap-1 rounded-lg border border-line p-3 font-mono text-xs">
            {labels.map(([key, value]) => (
              <div
                key={key}
                className="grid gap-x-3 sm:grid-cols-[minmax(0,16rem)_minmax(0,1fr)]"
              >
                <dt className="font-semibold wrap-anywhere">{key}</dt>
                <dd className="wrap-anywhere text-muted">{value}</dd>
              </div>
            ))}
          </dl>
        </div>
      )}
    </div>
  );
}

/** One tag: pull commands, platforms, layers, signatures and the scan. */
export function TagPage({
  project,
  repository: repositoryId,
  tag: name,
}: {
  project: Project;
  repository: number;
  tag: string;
}) {
  const repository = useRepository(project, repositoryId);
  const detail = useTagDetail(project, repositoryId, name);
  const can = registryPermissions(project);
  const router = useRouter();
  const client = useQueryClient();
  const [removing, setRemoving] = useState(false);
  const [platform, setPlatform] = useState<string>();
  const signatures = useQuery({
    queryKey: [
      ...registryKeys.tag(project.id, repositoryId, name),
      "signatures",
    ],
    queryFn: () =>
      read(
        api.GET(
          "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}/signatures",
          {
            params: {
              path: {
                id: String(project.id),
                repository_id: repositoryId,
                tag: name,
              },
            },
          },
        ),
      ),
  });
  const rescan = useMutation({
    mutationFn: () =>
      read(
        api.POST(
          "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}/scan",
          {
            params: {
              path: {
                id: String(project.id),
                repository_id: repositoryId,
                tag: name,
              },
            },
          },
        ),
      ),
    onSuccess: () => {
      toast.success("A new vulnerability scan was queued.");
      void client.invalidateQueries({
        queryKey: registryKeys.tag(project.id, repositoryId, name),
      });
      void client.invalidateQueries({
        queryKey: registryKeys.tags(project.id, repositoryId),
      });
    },
    onError: (error) => {
      toastFailure(error, "A scan of this tag is already queued.");
    },
  });
  if (detail.isPending || repository.isPending)
    return <Loading variant="page" />;
  if (detail.isError)
    return <Retry error={detail.error} refetch={detail.refetch} />;
  if (repository.isError)
    return <Retry error={repository.error} refetch={repository.refetch} />;
  const { tag } = detail.data;
  const repo = repository.data;
  const multi = detail.data.manifests.length > 0;
  const scanning =
    tag.scan.status === "pending" || tag.scan.status === "scanning";
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[
          { label: "Container registry", href: registryLink(project) },
          {
            label: repo.name || repo.path,
            href: registryLink(project, repositoryId),
          },
          { label: tag.name },
        ]}
      />
      <Section
        title={repo.path + ":" + tag.name}
        description={
          formatBytes(tag.total_size) +
          (multi
            ? " · Multi-arch image with " +
              String(detail.data.manifests.length) +
              " platforms"
            : "")
        }
        actions={
          can.remove ? (
            <Button
              variant="outline"
              className="text-red-700 dark:text-red-400"
              onClick={() => {
                setRemoving(true);
              }}
            >
              <Trash2 />
              Delete tag
            </Button>
          ) : undefined
        }
      >
        <Panel className="grid gap-4">
          <dl className="grid grid-cols-[repeat(auto-fit,minmax(12rem,1fr))] gap-4">
            <Fact term="Digest">
              <span className="inline-flex max-w-full items-center gap-1">
                <code className="truncate font-mono text-xs" title={tag.digest}>
                  {shortDigest(tag.digest)}
                </code>
                <CopyButton
                  className="size-7"
                  text={tag.digest}
                  label="Copy digest"
                />
              </span>
            </Fact>
            <Fact term="Published">
              <TimeAgo value={tag.created_at} />
              {tag.pushed_by && (
                <span className="text-muted">
                  {" "}
                  by <UserHandle user={tag.pushed_by} />
                </span>
              )}
            </Fact>
            <Fact term="Last pulled">
              {tag.last_pulled_at ? (
                <TimeAgo value={tag.last_pulled_at} />
              ) : (
                "Never"
              )}
            </Fact>
            <Fact term="Media type">
              <code className="font-mono text-xs">
                {tag.artifact_type ?? tag.media_type}
              </code>
            </Fact>
            <Fact term="Vulnerabilities">
              <ScanBadge scan={tag.scan} />
            </Fact>
            <Fact term="Signature">
              <SignatureStatus signature={tag.signature} />
            </Fact>
          </dl>
          <CodeBlock
            label="Pull this tag"
            code={"docker pull " + tag.location}
          />
          <CodeBlock
            label="Pull by digest"
            code={
              "docker pull " +
              tag.location.replace(/:[^:/]+$/, "") +
              "@" +
              tag.digest
            }
          />
        </Panel>

        {multi && (
          <Panel className="grid gap-3 p-0 sm:p-0">
            <h2 className="border-b border-line p-4 font-semibold">
              Platforms
            </h2>
            <div className="relative overflow-x-auto">
              <table className="w-full min-w-[36rem] text-sm">
                <caption className="sr-only">Platform manifests</caption>
                <thead className="border-b border-line text-left text-xs text-muted">
                  <tr>
                    <th className="p-3 font-semibold">Platform</th>
                    <th className="p-3 font-semibold">Digest</th>
                    <th className="p-3 font-semibold">Size</th>
                    <th className="p-3 font-semibold">Vulnerabilities</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-line">
                  {detail.data.manifests.map((entry) => (
                    <tr key={entry.digest}>
                      <td className="p-3">
                        {entry.platform ? platformLabel(entry.platform) : "—"}
                      </td>
                      <td className="p-3">
                        <code
                          className="font-mono text-xs"
                          title={entry.digest}
                        >
                          {shortDigest(entry.digest)}
                        </code>
                      </td>
                      <td className="p-3">{formatBytes(entry.size)}</td>
                      <td className="p-3">
                        <ScanBadge scan={entry.scan} />
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </Panel>
        )}

        {detail.data.config && (
          <Panel className="grid gap-3">
            <h2 className="font-semibold">Image configuration</h2>
            <ConfigSummary config={detail.data.config} />
          </Panel>
        )}

        {detail.data.layers.length > 0 && (
          <Panel className="grid gap-3 p-0 sm:p-0">
            <h2 className="border-b border-line p-4 font-semibold">
              Config and layers ({detail.data.layers.length})
            </h2>
            <ol className="divide-y divide-line">
              {detail.data.layers.map((layer, index) => (
                <li
                  key={layer.digest + String(index)}
                  className="flex flex-wrap items-center gap-x-4 gap-y-1 px-4 py-2.5 text-xs"
                >
                  <code className="font-mono" title={layer.digest}>
                    {shortDigest(layer.digest)}
                  </code>
                  <span
                    className="min-w-0 flex-1 truncate text-muted"
                    title={layer.media_type}
                  >
                    {layer.media_type}
                  </span>
                  <span className="whitespace-nowrap">
                    {formatBytes(layer.size)}
                  </span>
                </li>
              ))}
            </ol>
          </Panel>
        )}

        <Panel className="grid gap-3">
          <h2 className="font-semibold">Signatures</h2>
          {signatures.isPending ? (
            <Loading />
          ) : signatures.isError ? (
            <Retry error={signatures.error} refetch={signatures.refetch} />
          ) : signatures.data.length ? (
            <ul className="grid gap-2" aria-label="Signatures">
              {signatures.data.map((signature) => (
                <li
                  key={signature.signature_digest + signature.manifest_digest}
                  className="flex flex-wrap items-center gap-2 rounded-lg border border-line p-3 text-xs"
                >
                  <SignatureStatus
                    signature={{
                      status: signature.verified ? "verified" : "unknown_key",
                      key_name: signature.key_name,
                      key_id: signature.key_id,
                      checked_at: signature.checked_at,
                    }}
                  />
                  <span className="text-muted">Signature</span>
                  <code
                    className="font-mono"
                    title={signature.signature_digest}
                  >
                    {shortDigest(signature.signature_digest)}
                  </code>
                  <span className="text-muted">for</span>
                  <code className="font-mono" title={signature.manifest_digest}>
                    {shortDigest(signature.manifest_digest)}
                  </code>
                  <span className="text-muted">
                    · checked <TimeAgo value={signature.checked_at} />
                  </span>
                </li>
              ))}
            </ul>
          ) : (
            <p className="text-muted">
              This tag is not signed. Sign it with{" "}
              <code className="font-mono">cosign sign</code> and add the public
              key under Settings › Packages and registries.
            </p>
          )}
        </Panel>

        <Panel className="grid gap-4">
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="grid gap-1">
              <h2 className="font-semibold">Vulnerabilities</h2>
              <p className="text-xs text-muted">
                {tag.scan.scanned_at ? (
                  <>
                    Scanned <TimeAgo value={tag.scan.scanned_at} />
                    {tag.scan.scanner_version
                      ? " with Trivy " + tag.scan.scanner_version
                      : ""}
                  </>
                ) : (
                  "Scanned with Trivy on every push and nightly."
                )}
              </p>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <ScanBadge scan={tag.scan} />
              {can.rescan && tag.scan.status !== "unsupported" && (
                <Button
                  variant="outline"
                  disabled={rescan.isPending || scanning}
                  onClick={() => {
                    rescan.mutate();
                  }}
                >
                  <RotateCw />
                  {scanning ? "Scan in progress" : "Scan again"}
                </Button>
              )}
            </div>
          </div>
          {multi && (
            <label className="grid max-w-xs gap-1.5 text-sm">
              <span className="font-medium">Platform</span>
              <select
                className="h-10 rounded-lg border border-zinc-300 bg-panel px-3 dark:border-zinc-600"
                value={platform ?? ""}
                onChange={(event) => {
                  setPlatform(event.target.value || undefined);
                }}
              >
                <option value="">All platforms</option>
                {detail.data.manifests.map((entry) => (
                  <option key={entry.digest} value={entry.digest}>
                    {entry.platform
                      ? platformLabel(entry.platform)
                      : shortDigest(entry.digest)}
                  </option>
                ))}
              </select>
            </label>
          )}
          {tag.scan.status === "done" ? (
            <VulnerabilityList
              key={platform ?? ""}
              project={project}
              repository={repositoryId}
              tag={tag.name}
              digest={platform}
            />
          ) : tag.scan.status === "failed" ? (
            <p className="text-sm text-muted">
              The scan failed{tag.scan.error ? ": " + tag.scan.error : "."}
            </p>
          ) : tag.scan.status === "unsupported" ? (
            <p className="text-sm text-muted">
              This artifact is not a container image, so it is not scanned.
            </p>
          ) : (
            <p role="status" className="text-sm text-muted">
              {scanning
                ? "The scan is running. Results appear here when it finishes."
                : "This tag has not been scanned yet."}
            </p>
          )}
        </Panel>
      </Section>
      {removing && (
        <ConfirmDialog
          open
          onOpenChange={setRemoving}
          title="Delete tag?"
          confirmText={tag.name}
          action="Delete tag"
          onConfirm={async () => {
            await complete(
              api.DELETE(
                "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}",
                {
                  params: {
                    path: {
                      id: String(project.id),
                      repository_id: repositoryId,
                      tag: tag.name,
                    },
                  },
                },
              ),
            );
            toast.success("Tag " + tag.name + " deleted.");
            await client.invalidateQueries({
              queryKey: registryKeys.repository(project.id, repositoryId),
            });
            router.push(registryLink(project, repositoryId));
          }}
        >
          <p>
            <strong>{repo.path + ":" + tag.name}</strong> will be deleted.
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}
