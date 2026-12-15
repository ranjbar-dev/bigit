"use client";
import { UserHandle } from "@/features/shared/avatar";
import { useEffect, useState } from "react";
import Link from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Download,
  Package as PackageIcon,
  Search,
  Settings,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { Panel, Retry, Section } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { LoadMore, usePages } from "@/features/shared/pages";
import { useFormat } from "@/features/shared/format";
import { Breadcrumbs, TimeAgo } from "@/features/issues/components";
import { isNotFound, projectLink, type Project } from "@/features/issues/model";
import { formatBytes, pipelineLink } from "@/features/ci/model";
import { RenderedMarkdown } from "@/features/markdown/rendered";
import { api, complete, read } from "@/lib/api/client";
import { packagesLink, registryPermissions } from "@/features/registry/model";
import {
  CodeBlock,
  ConfirmDialog,
  CopyButton,
  EmptyState,
  Fact,
} from "@/features/registry/ui";
import {
  cargoInfo,
  fileDownload,
  httpUrl,
  installSnippets,
  npmInfo,
  PACKAGE_TYPES,
  parsePackageFilters,
  STATUS_LABEL,
  typeLabel,
  type Package,
  type PackageFile,
} from "./model";

const packageKeys = {
  all: (project: number) => ["packages", project] as const,
  settings: (project: number) => ["packages", project, "settings"] as const,
  list: (project: number, filters: object) =>
    ["packages", project, "list", filters] as const,
  detail: (project: number, id: number) =>
    ["packages", project, "detail", id] as const,
};

function usePackageSettings(project: Project, enabled = true) {
  return useQuery({
    queryKey: packageKeys.settings(project.id),
    enabled,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/packages/settings", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
}

function TypeBadge({ type }: { type: string }) {
  return (
    <span className="inline-flex h-5 items-center rounded-full border border-line px-2 text-xs font-medium">
      {typeLabel(type)}
    </span>
  );
}

function StatusChip({ status }: { status: string }) {
  if (!(status in STATUS_LABEL)) return null;
  return (
    <span className="inline-flex h-5 items-center rounded-full border border-amber-600/30 bg-amber-50 px-2 text-xs font-medium text-amber-800 dark:border-amber-400/30 dark:bg-amber-400/10 dark:text-amber-300">
      {STATUS_LABEL[status]}
    </span>
  );
}

function Disabled({ project }: { project: Project }) {
  const can = registryPermissions(project);
  return (
    <EmptyState
      icon={<PackageIcon size={36} />}
      title="The package registry is turned off"
    >
      {can.settings ? (
        <>
          Turn it on in{" "}
          <Link
            href={projectLink(project, "settings", "registry")}
            className="text-accent hover:underline"
          >
            Settings › Packages and registries
          </Link>
          .
        </>
      ) : (
        "Ask a project Maintainer to turn it on."
      )}
    </EmptyState>
  );
}

/** Deploy > Package registry: packages newest first, filtered by type and name. */
export function PackageList({ project }: { project: Project }) {
  const params = useSearchParams();
  const router = useRouter();
  const pathname = usePathname();
  const filters = parsePackageFilters(params);
  const [text, setText] = useState(filters.search ?? "");
  const can = registryPermissions(project);
  const format = useFormat();
  const list = usePages<Package>(
    packageKeys.list(project.id, filters),
    (query) =>
      api.GET("/api/v1/projects/{id}/packages", {
        params: {
          path: { id: String(project.id) },
          query: {
            ...query,
            package_type: filters.type,
            package_name: filters.search,
          },
        },
      }),
  );
  const missing = list.isError && isNotFound(list.error);
  const settings = usePackageSettings(project, missing);
  useEffect(() => {
    setText(filters.search ?? "");
  }, [filters.search]);
  function apply(next: { type?: string; search?: string }) {
    const query = new URLSearchParams();
    if (next.type) query.set("type", next.type);
    if (next.search?.trim()) query.set("search", next.search.trim());
    const suffix = query.toString();
    router.replace(pathname + (suffix ? "?" + suffix : ""));
  }
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[{ label: "Package registry" }]}
      />
      <Section
        title="Package registry"
        description="Publish and share npm, Cargo and generic packages."
        actions={
          can.settings ? (
            <Button variant="outline" asChild>
              <Link
                href={
                  projectLink(project, "settings", "registry") +
                  "#package-registry"
                }
              >
                <Settings />
                Settings
              </Link>
            </Button>
          ) : undefined
        }
      >
        {missing && settings.data?.packages_enabled === false ? (
          <Disabled project={project} />
        ) : (
          <>
            <form
              method="post"
              role="search"
              aria-label="Filter packages"
              className="flex flex-wrap items-end gap-2"
              onSubmit={(event) => {
                event.preventDefault();
                apply({ type: filters.type, search: text });
              }}
            >
              <label className="grid gap-1 text-xs font-medium">
                Type
                <Select
                  className="w-40"
                  value={filters.type ?? ""}
                  onChange={(event) => {
                    apply({ type: event.target.value, search: filters.search });
                  }}
                >
                  <option value="">All types</option>
                  {PACKAGE_TYPES.map(([value, label]) => (
                    <option key={value} value={value}>
                      {label}
                    </option>
                  ))}
                </Select>
              </label>
              <label className="grid min-w-48 flex-1 gap-1 text-xs font-medium">
                Name
                <Input
                  type="search"
                  value={text}
                  maxLength={255}
                  placeholder="Filter by name"
                  onChange={(event) => {
                    setText(event.target.value);
                  }}
                />
              </label>
              <Button type="submit" variant="outline" aria-label="Filter">
                <Search />
              </Button>
            </form>
            {list.isPending ? (
              <Loading variant="page" />
            ) : list.isError ? (
              <Retry error={list.error} refetch={list.refetch} />
            ) : list.items.length ? (
              <>
                <Panel className="p-0 sm:p-0">
                  <ul className="divide-y divide-line" aria-label="Packages">
                    {list.items.map((item) => (
                      <li
                        key={item.id}
                        className="grid gap-1 p-4 sm:flex sm:items-center sm:gap-4"
                      >
                        <div className="grid min-w-0 flex-1 gap-1">
                          <div className="flex min-w-0 flex-wrap items-center gap-2">
                            <Link
                              href={packagesLink(project, item.id)}
                              className="font-semibold wrap-anywhere text-accent hover:underline"
                            >
                              {item.name}
                            </Link>
                            <TypeBadge type={item.package_type} />
                            <StatusChip status={item.status} />
                          </div>
                          <span className="text-xs text-muted">
                            <span className="font-mono">{item.version}</span> ·{" "}
                            {format.number(item.files_count)}{" "}
                            {item.files_count === 1 ? "file" : "files"} ·{" "}
                            {formatBytes(item.size)}
                            {item.pipeline && (
                              <>
                                {" "}
                                · published by{" "}
                                <Link
                                  href={pipelineLink(project, item.pipeline.id)}
                                  className="text-accent hover:underline"
                                >
                                  pipeline #{item.pipeline.id}
                                </Link>
                              </>
                            )}
                          </span>
                        </div>
                        <span className="text-xs text-muted sm:text-right">
                          Published <TimeAgo value={item.created_at} />
                          {item.creator && (
                            <>
                              {" "}
                              by <UserHandle user={item.creator} />
                            </>
                          )}
                        </span>
                      </li>
                    ))}
                  </ul>
                </Panel>
                <LoadMore list={list} />
              </>
            ) : filters.type || filters.search ? (
              <EmptyState
                icon={<Search size={36} />}
                title="No packages match your filters"
              >
                Try another name or type.
              </EmptyState>
            ) : (
              <EmptyState
                icon={<PackageIcon size={36} />}
                title="There are no packages yet"
              >
                <p>
                  Publish a package with npm, Cargo or a plain HTTP upload, then
                  it appears here.
                </p>
                <div className="mt-4 text-left">
                  <CodeBlock
                    label="Upload a generic package"
                    code={
                      'curl --fail --header "PRIVATE-TOKEN: ${BIGIT_TOKEN}" --upload-file tool.tar.gz "' +
                      location.origin +
                      "/api/v1/projects/" +
                      String(project.id) +
                      '/packages/generic/tool/1.0.0/tool.tar.gz"'
                    }
                  />
                </div>
              </EmptyState>
            )}
          </>
        )}
      </Section>
    </div>
  );
}

function FileRow({
  project,
  pkg,
  file,
  onDelete,
}: {
  project: Project;
  pkg: number;
  file: PackageFile;
  onDelete?: () => void;
}) {
  return (
    <tr>
      <td className="p-3 align-top">
        <a
          href={fileDownload(project.id, pkg, file.id)}
          download
          className="inline-flex items-center gap-1.5 font-mono text-accent wrap-anywhere hover:underline"
        >
          <Download aria-hidden size={14} className="shrink-0" />
          {file.file_name}
        </a>
      </td>
      <td className="p-3 align-top whitespace-nowrap">
        {formatBytes(file.size)}
      </td>
      <td className="p-3 align-top">
        <span className="inline-flex items-center gap-1">
          <code className="font-mono text-xs" title={file.file_sha256}>
            {file.file_sha256.slice(0, 16)}…
          </code>
          <CopyButton
            className="size-7"
            text={file.file_sha256}
            label={"Copy SHA-256 of " + file.file_name}
          />
        </span>
      </td>
      <td className="p-3 align-top text-xs">
        <TimeAgo value={file.created_at} />
      </td>
      <td className="p-3 text-right align-top">
        {onDelete && (
          <Button
            variant="outline"
            size="icon"
            className="size-7"
            aria-label={"Delete file " + file.file_name}
            title="Delete file"
            onClick={onDelete}
          >
            <Trash2 />
          </Button>
        )}
      </td>
    </tr>
  );
}

/** One package version: install snippets, README, files and other versions. */
export function PackagePage({ project, id }: { project: Project; id: number }) {
  const router = useRouter();
  const client = useQueryClient();
  const can = registryPermissions(project);
  const detail = useQuery({
    queryKey: packageKeys.detail(project.id, id),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/packages/{package_id}", {
          params: { path: { id: String(project.id), package_id: id } },
        }),
      ),
  });
  const [removing, setRemoving] = useState(false);
  const [removingFile, setRemovingFile] = useState<PackageFile>();
  if (detail.isPending) return <Loading variant="page" />;
  if (detail.isError)
    return <Retry error={detail.error} refetch={detail.refetch} />;
  const pkg = detail.data;
  const snippets = installSnippets(pkg);
  const info =
    pkg.package_type === "cargo"
      ? cargoInfo(pkg.metadata)
      : pkg.package_type === "npm"
        ? npmInfo(pkg.metadata)
        : [];
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[
          { label: "Package registry", href: packagesLink(project) },
          { label: pkg.name + " " + pkg.version },
        ]}
      />
      <Section
        title={pkg.name}
        description={"Version " + pkg.version}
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
              Delete version
            </Button>
          ) : undefined
        }
      >
        <Panel className="grid gap-4">
          <div className="flex flex-wrap items-center gap-2">
            <TypeBadge type={pkg.package_type} />
            <StatusChip status={pkg.status} />
            {pkg.tags.map((tag) => (
              <span
                key={tag}
                className="inline-flex h-5 items-center rounded-full bg-indigo-50 px-2 font-mono text-xs text-indigo-800 dark:bg-indigo-400/10 dark:text-indigo-200"
                title="npm dist-tag"
              >
                {tag}
              </span>
            ))}
          </div>
          <dl className="grid grid-cols-[repeat(auto-fit,minmax(11rem,1fr))] gap-4">
            <Fact term="Published">
              <TimeAgo value={pkg.created_at} />
              {pkg.creator && (
                <span className="text-muted">
                  {" "}
                  by <UserHandle user={pkg.creator} />
                </span>
              )}
            </Fact>
            <Fact term="Size">{formatBytes(pkg.size)}</Fact>
            {pkg.pipeline && (
              <Fact term="Pipeline">
                <Link
                  href={pipelineLink(project, pkg.pipeline.id)}
                  className="text-accent hover:underline"
                >
                  #{pkg.pipeline.id}
                </Link>{" "}
                <span className="text-muted">
                  on <span className="font-mono">{pkg.pipeline.ref}</span> (
                  {pkg.pipeline.status})
                </span>
              </Fact>
            )}
            {info.map(([key, value]) => {
              const href =
                key === "description" || key === "license"
                  ? undefined
                  : httpUrl(value);
              return (
                <Fact key={key} term={key[0].toUpperCase() + key.slice(1)}>
                  {href ? (
                    <a
                      href={href}
                      target="_blank"
                      rel="noopener noreferrer nofollow"
                      className="text-accent hover:underline"
                    >
                      {value}
                    </a>
                  ) : (
                    value
                  )}
                </Fact>
              );
            })}
          </dl>
        </Panel>

        {snippets.length > 0 && (
          <Panel className="grid gap-4">
            <h2 className="font-semibold">Installation</h2>
            <p className="text-sm text-muted">
              Export a{" "}
              <Link
                href="/-/profile/tokens"
                className="text-accent underline underline-offset-2"
              >
                personal access token
              </Link>{" "}
              with the <code className="font-mono">read_package</code> scope (
              <code className="font-mono">write_package</code> to publish) as{" "}
              <code className="font-mono">BIGIT_TOKEN</code>. Never paste a
              token into a file you commit.
            </p>
            {snippets.map((snippet) => (
              <CodeBlock
                key={snippet.label}
                label={snippet.label}
                code={snippet.code}
              />
            ))}
          </Panel>
        )}

        {pkg.readme_html && (
          <Panel className="grid gap-3">
            <h2 className="font-semibold">Readme</h2>
            <RenderedMarkdown html={pkg.readme_html} />
          </Panel>
        )}

        <Panel className="p-0 sm:p-0">
          <h2 className="border-b border-line p-4 font-semibold">
            Files ({pkg.files.length})
          </h2>
          {pkg.files.length ? (
            <div className="relative overflow-x-auto">
              <table className="w-full min-w-[36rem] text-sm">
                <caption className="sr-only">Package files</caption>
                <thead className="border-b border-line text-left text-xs text-muted">
                  <tr>
                    <th className="p-3 font-semibold">Name</th>
                    <th className="p-3 font-semibold">Size</th>
                    <th className="p-3 font-semibold">SHA-256</th>
                    <th className="p-3 font-semibold">Created</th>
                    <th className="p-3">
                      <span className="sr-only">Actions</span>
                    </th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-line">
                  {pkg.files.map((file) => (
                    <FileRow
                      key={file.id}
                      project={project}
                      pkg={pkg.id}
                      file={file}
                      onDelete={
                        can.remove
                          ? () => {
                              setRemovingFile(file);
                            }
                          : undefined
                      }
                    />
                  ))}
                </tbody>
              </table>
            </div>
          ) : (
            <p className="p-4 text-muted">This version has no files.</p>
          )}
        </Panel>

        {pkg.versions.length > 1 && (
          <Panel className="p-0 sm:p-0">
            <h2 className="border-b border-line p-4 font-semibold">
              Other versions
            </h2>
            <ul className="divide-y divide-line" aria-label="Other versions">
              {pkg.versions
                .filter((version) => version.id !== pkg.id)
                .map((version) => (
                  <li
                    key={version.id}
                    className="flex flex-wrap items-center gap-3 px-4 py-2.5"
                  >
                    <Link
                      href={packagesLink(project, version.id)}
                      className="font-mono text-accent hover:underline"
                    >
                      {version.version}
                    </Link>
                    <StatusChip status={version.status} />
                    <span className="ml-auto text-xs text-muted">
                      <TimeAgo value={version.created_at} />
                    </span>
                  </li>
                ))}
            </ul>
          </Panel>
        )}
      </Section>
      {removing && (
        <ConfirmDialog
          open
          onOpenChange={setRemoving}
          title="Delete package version?"
          confirmText={pkg.version}
          action="Delete version"
          conflict="This project is archived; its packages can’t be deleted."
          onConfirm={async () => {
            await complete(
              api.DELETE("/api/v1/projects/{id}/packages/{package_id}", {
                params: {
                  path: { id: String(project.id), package_id: pkg.id },
                },
              }),
            );
            toast.success(pkg.name + " " + pkg.version + " deleted.");
            await client.invalidateQueries({
              queryKey: packageKeys.all(project.id),
            });
            router.push(packagesLink(project));
          }}
        >
          <p>
            <strong>{pkg.name + " " + pkg.version}</strong> and its{" "}
            {pkg.files.length} {pkg.files.length === 1 ? "file" : "files"} will
            be deleted. Clients that depend on this version can no longer
            install it.
          </p>
        </ConfirmDialog>
      )}
      {removingFile && (
        <ConfirmDialog
          open
          onOpenChange={(open) => {
            if (!open) setRemovingFile(undefined);
          }}
          title="Delete file?"
          action="Delete file"
          conflict="This project is archived; its packages can’t be changed."
          onConfirm={async () => {
            await complete(
              api.DELETE(
                "/api/v1/projects/{id}/packages/{package_id}/package_files/{file_id}",
                {
                  params: {
                    path: {
                      id: String(project.id),
                      package_id: pkg.id,
                      file_id: removingFile.id,
                    },
                  },
                },
              ),
            );
            toast.success(removingFile.file_name + " deleted.");
            await client.invalidateQueries({
              queryKey: packageKeys.all(project.id),
            });
          }}
        >
          <p>
            <strong className="font-mono">{removingFile.file_name}</strong> will
            be deleted from {pkg.name} {pkg.version}.
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}
