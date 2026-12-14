"use client";
import { useState } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useQueryClient } from "@tanstack/react-query";
import {
  Boxes,
  ChevronRight,
  Container,
  Layers,
  Settings,
  Terminal,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Panel, Retry, Section, Skeleton } from "@/features/shared/form";
import { LoadMore, usePages } from "@/features/shared/pages";
import { useFormat } from "@/features/shared/format";
import { Breadcrumbs, TimeAgo } from "@/features/issues/components";
import { projectLink, type Project } from "@/features/issues/model";
import { formatBytes } from "@/features/ci/model";
import { api, complete, type Models } from "@/lib/api/client";
import {
  registryKeys,
  tagsInProgress,
  useRegistrySettings,
  useRepository,
} from "./api";
import { ScanBadge, SignatureStatus } from "./badges";
import {
  findingsTotal,
  platformLabel,
  registryCommands,
  registryLink,
  registryPermissions,
  shortDigest,
  type RegistryRepository,
  type RegistryTag,
} from "./model";
import {
  CodeBlock,
  ConfirmDialog,
  CopyButton,
  Drawer,
  EmptyState,
  useKeyset,
  usePoll,
} from "./ui";
import { VulnerabilityList } from "./vulnerabilities";

/** GitLab's "CLI commands": sign in with a token (never an account password). */
export function RegistryInstructions({
  settings,
}: {
  settings: Models["RegistrySettings"];
}) {
  const commands = registryCommands(
    settings.registry_host,
    settings.image_prefix,
  );
  return (
    <div className="grid gap-4">
      <p className="text-sm text-muted">
        Sign in with a{" "}
        <Link
          href="/-/profile/tokens"
          className="text-accent underline underline-offset-2"
        >
          personal access token
        </Link>{" "}
        that has the <code className="font-mono">read_registry</code> scope to
        pull, or <code className="font-mono">write_registry</code> to push.
        Enter the token when Docker asks for the password; account passwords are
        not accepted.
      </p>
      <CodeBlock label="Sign in to the registry" code={commands.login} />
      <CodeBlock label="Build an image" code={commands.build} />
      <CodeBlock label="Push the image" code={commands.push} />
      <CodeBlock
        label="Sign in from a CI/CD job"
        code={
          'echo "$CI_REGISTRY_PASSWORD" | docker login -u "$CI_REGISTRY_USER" --password-stdin "$CI_REGISTRY"'
        }
      />
    </div>
  );
}

function CliCommands({ settings }: { settings: Models["RegistrySettings"] }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button
        variant="outline"
        onClick={() => {
          setOpen(true);
        }}
      >
        <Terminal />
        CLI commands
      </Button>
      <Drawer
        open={open}
        onOpenChange={setOpen}
        title="Push images with the Docker CLI"
        description={settings.image_prefix}
      >
        <RegistryInstructions settings={settings} />
      </Drawer>
    </>
  );
}

function RegistryHeader({
  project,
  trail,
}: {
  project: Project;
  trail: { label: string; href?: string }[];
}) {
  return (
    <Breadcrumbs
      path={project.full_path}
      trail={[
        { label: "Container registry", href: registryLink(project) },
        ...trail,
      ]}
    />
  );
}

/** The project's image repositories (Deploy > Container registry). */
export function RegistryList({ project }: { project: Project }) {
  const settings = useRegistrySettings(project);
  const can = registryPermissions(project);
  const format = useFormat();
  const enabled = settings.data?.registry_enabled === true;
  const repositories = usePages<RegistryRepository>(
    [...registryKeys.repositories(project.id), enabled],
    (query) =>
      enabled
        ? api.GET("/api/v1/projects/{id}/registry/repositories", {
            params: { path: { id: String(project.id) }, query },
          })
        : Promise.resolve({ response: new Response("[]"), data: [] }),
  );
  const [removing, setRemoving] = useState<RegistryRepository>();
  const client = useQueryClient();
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[{ label: "Container registry" }]}
      />
      {settings.isPending ? (
        <Skeleton />
      ) : settings.isError ? (
        <Retry error={settings.error} refetch={settings.refetch} />
      ) : (
        <Section
          title="Container registry"
          description={
            enabled
              ? "Storage used: " + formatBytes(settings.data.storage_size)
              : undefined
          }
          actions={
            <div className="flex flex-wrap gap-2">
              {enabled && <CliCommands settings={settings.data} />}
              {can.settings && (
                <Button variant="outline" asChild>
                  <Link href={projectLink(project, "settings", "registry")}>
                    <Settings />
                    Settings
                  </Link>
                </Button>
              )}
            </div>
          }
        >
          {!enabled ? (
            <EmptyState
              icon={<Container size={36} />}
              title="The container registry is turned off"
            >
              {can.settings
                ? "Turn it on in the project’s Packages and registries settings to push images."
                : "Ask a project Maintainer to turn it on."}
            </EmptyState>
          ) : repositories.isPending ? (
            <Skeleton />
          ) : repositories.isError ? (
            <Retry error={repositories.error} refetch={repositories.refetch} />
          ) : repositories.items.length ? (
            <>
              <Panel className="p-0 sm:p-0">
                <h2 className="border-b border-line p-4 font-semibold">
                  Image repositories
                </h2>
                <ul
                  className="divide-y divide-line"
                  aria-label="Image repositories"
                >
                  {repositories.items.map((repository) => (
                    <li
                      key={repository.id}
                      className="flex flex-wrap items-center gap-3 p-4"
                    >
                      <Boxes
                        aria-hidden
                        size={18}
                        className="shrink-0 text-muted"
                      />
                      <div className="grid min-w-0 flex-1 gap-0.5">
                        <Link
                          href={registryLink(project, repository.id)}
                          className="font-semibold wrap-anywhere text-accent hover:underline"
                        >
                          {repository.path}
                        </Link>
                        <span className="text-xs text-muted">
                          {format.number(repository.tags_count)}{" "}
                          {repository.tags_count === 1 ? "tag" : "tags"} ·
                          Created <TimeAgo value={repository.created_at} />
                        </span>
                      </div>
                      <CopyButton
                        text={repository.location}
                        label={"Copy image path " + repository.path}
                      />
                      {can.remove && (
                        <Button
                          variant="outline"
                          size="icon"
                          className="size-8"
                          aria-label={
                            "Delete image repository " + repository.path
                          }
                          title="Delete image repository"
                          onClick={() => {
                            setRemoving(repository);
                          }}
                        >
                          <Trash2 />
                        </Button>
                      )}
                      <ChevronRight
                        aria-hidden
                        size={16}
                        className="text-muted"
                      />
                    </li>
                  ))}
                </ul>
              </Panel>
              <LoadMore list={repositories} />
            </>
          ) : (
            <EmptyState
              icon={<Container size={36} />}
              title="There are no container images stored for this project"
            >
              <p>
                With the container registry, every project can have its own
                space to store its images.
              </p>
              <div className="mt-4 text-left">
                <RegistryInstructions settings={settings.data} />
              </div>
            </EmptyState>
          )}
        </Section>
      )}
      {removing && (
        <ConfirmDialog
          open
          onOpenChange={(open) => {
            if (!open) setRemoving(undefined);
          }}
          title="Delete image repository?"
          confirmText={removing.path}
          action="Delete image repository"
          onConfirm={async () => {
            await complete(
              api.DELETE(
                "/api/v1/projects/{id}/registry/repositories/{repository_id}",
                {
                  params: {
                    path: {
                      id: String(project.id),
                      repository_id: removing.id,
                    },
                  },
                },
              ),
            );
            toast.success("Image repository " + removing.path + " deleted.");
            await client.invalidateQueries({
              queryKey: registryKeys.all(project.id),
            });
          }}
        >
          <p>
            Every tag of <strong>{removing.path}</strong> will be deleted.
            Images that other tags still reference are kept until garbage
            collection.
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}

function Platforms({ tag }: { tag: RegistryTag }) {
  if (!tag.platforms.length) return <span className="text-muted">—</span>;
  const multi = tag.platforms.some((platform) => platform.digest);
  return (
    <span className="inline-flex min-w-0 flex-wrap items-center gap-1">
      {multi && (
        <span className="inline-flex items-center gap-1 rounded-full border border-line px-2 text-xs leading-5">
          <Layers aria-hidden size={12} />
          Multi-arch · {tag.platforms.length}
        </span>
      )}
      <span className="text-xs whitespace-nowrap text-muted">
        {tag.platforms.map(platformLabel).join(", ")}
      </span>
    </span>
  );
}

/** One image repository: its tags with scan and signature badges. */
export function RepositoryPage({
  project,
  id,
}: {
  project: Project;
  id: number;
}) {
  const repository = useRepository(project, id);
  const format = useFormat();
  const can = registryPermissions(project);
  const router = useRouter();
  const client = useQueryClient();
  const tags = useKeyset<RegistryTag>(
    registryKeys.tags(project.id, id),
    (cursor) =>
      api.GET(
        "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags",
        {
          params: {
            path: { id: String(project.id), repository_id: id },
            query: { cursor, per_page: 50 },
          },
        },
      ),
  );
  const polling = tagsInProgress(tags.items);
  const [findings, setFindings] = useState<RegistryTag>();
  const [removing, setRemoving] = useState<RegistryTag>();
  const [removingRepository, setRemovingRepository] = useState(false);
  // Refresh while a scan or signature check is running (no registry event topic).
  usePoll(polling, () => {
    void tags.refetch();
  });
  if (repository.isPending) return <Skeleton />;
  if (repository.isError)
    return <Retry error={repository.error} refetch={repository.refetch} />;
  const repo = repository.data;
  return (
    <div className="grid min-w-0 gap-5">
      <RegistryHeader
        project={project}
        trail={[{ label: repo.name || repo.path }]}
      />
      <Section
        title={repo.path}
        description={
          String(repo.tags_count) + (repo.tags_count === 1 ? " tag" : " tags")
        }
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <code className="max-w-full truncate rounded-md border border-line px-2 py-1 font-mono text-xs">
              {repo.location}
            </code>
            <CopyButton text={repo.location} label="Copy image path" />
            {can.remove && (
              <Button
                variant="outline"
                className="text-red-700 dark:text-red-400"
                onClick={() => {
                  setRemovingRepository(true);
                }}
              >
                <Trash2 />
                Delete repository
              </Button>
            )}
          </div>
        }
      >
        {tags.isPending ? (
          <Skeleton />
        ) : tags.isError ? (
          <Retry error={tags.error} refetch={tags.refetch} />
        ) : tags.items.length ? (
          <>
            <Panel className="relative overflow-x-auto p-0 sm:p-0">
              <table className="w-full min-w-[56rem] text-sm">
                <caption className="sr-only">Tags of {repo.path}</caption>
                <thead className="border-b border-line text-left text-xs text-muted">
                  <tr>
                    <th className="p-3 font-semibold">Tag</th>
                    <th className="p-3 font-semibold">Digest</th>
                    <th className="p-3 font-semibold">Size</th>
                    <th className="p-3 font-semibold">Platforms</th>
                    <th className="p-3 font-semibold">Vulnerabilities</th>
                    <th className="p-3 font-semibold">Signature</th>
                    <th className="p-3 font-semibold">Published</th>
                    <th className="p-3">
                      <span className="sr-only">Actions</span>
                    </th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-line">
                  {tags.items.map((tag) => (
                    <tr key={tag.name}>
                      <td className="p-3 align-top">
                        <Link
                          href={registryLink(project, id, tag.name)}
                          className="font-mono font-semibold whitespace-nowrap text-accent hover:underline"
                        >
                          {tag.name}
                        </Link>
                      </td>
                      <td className="p-3 align-top">
                        <span className="inline-flex items-center gap-1">
                          <code
                            className="font-mono text-xs"
                            title={tag.digest}
                          >
                            {shortDigest(tag.digest)}
                          </code>
                          <CopyButton
                            className="size-7"
                            text={tag.digest}
                            label={"Copy digest of " + tag.name}
                          />
                        </span>
                      </td>
                      <td className="p-3 align-top whitespace-nowrap">
                        {formatBytes(tag.total_size)}
                      </td>
                      <td className="p-3 align-top">
                        <Platforms tag={tag} />
                      </td>
                      <td className="p-3 align-top">
                        {tag.scan.status === "done" &&
                        findingsTotal(tag.scan) > 0 ? (
                          <button
                            type="button"
                            className="rounded-full"
                            aria-haspopup="dialog"
                            aria-label={"Show vulnerabilities of " + tag.name}
                            onClick={() => {
                              setFindings(tag);
                            }}
                          >
                            <ScanBadge scan={tag.scan} />
                          </button>
                        ) : (
                          <ScanBadge scan={tag.scan} />
                        )}
                      </td>
                      <td className="p-3 align-top">
                        <SignatureStatus signature={tag.signature} />
                      </td>
                      <td className="p-3 align-top text-xs">
                        <TimeAgo value={tag.created_at} />
                        {tag.pushed_by && (
                          <span className="block text-muted">
                            by @{tag.pushed_by.username}
                          </span>
                        )}
                        {tag.last_pulled_at && (
                          <span className="block text-muted">
                            Last pulled <TimeAgo value={tag.last_pulled_at} />
                          </span>
                        )}
                      </td>
                      <td className="p-3 align-top">
                        <span className="flex justify-end gap-1">
                          <CopyButton
                            className="size-7"
                            text={"docker pull " + tag.location}
                            label={"Copy pull command for " + tag.name}
                          />
                          {can.remove && (
                            <Button
                              variant="outline"
                              size="icon"
                              className="size-7"
                              aria-label={"Delete tag " + tag.name}
                              title="Delete tag"
                              onClick={() => {
                                setRemoving(tag);
                              }}
                            >
                              <Trash2 />
                            </Button>
                          )}
                        </span>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </Panel>
            <LoadMore list={tags} />
            {polling && (
              <p role="status" className="text-xs text-muted">
                Scans and signature checks are running; this list refreshes on
                its own.
              </p>
            )}
          </>
        ) : (
          <EmptyState
            icon={<Container size={36} />}
            title="This image repository has no tags"
          />
        )}
      </Section>
      {findings && (
        <Drawer
          open
          onOpenChange={(open) => {
            if (!open) setFindings(undefined);
          }}
          title={"Vulnerabilities in " + repo.path + ":" + findings.name}
          description={
            findings.scan.scanned_at
              ? "Scanned " + format.dateTime(findings.scan.scanned_at)
              : undefined
          }
        >
          <VulnerabilityList
            project={project}
            repository={id}
            tag={findings.name}
          />
        </Drawer>
      )}
      {removing && (
        <ConfirmDialog
          open
          onOpenChange={(open) => {
            if (!open) setRemoving(undefined);
          }}
          title="Delete tag?"
          confirmText={removing.name}
          action="Delete tag"
          onConfirm={async () => {
            await complete(
              api.DELETE(
                "/api/v1/projects/{id}/registry/repositories/{repository_id}/tags/{tag}",
                {
                  params: {
                    path: {
                      id: String(project.id),
                      repository_id: id,
                      tag: removing.name,
                    },
                  },
                },
              ),
            );
            toast.success("Tag " + removing.name + " deleted.");
            await client.invalidateQueries({
              queryKey: registryKeys.repository(project.id, id),
            });
          }}
        >
          <p>
            <strong>{repo.path + ":" + removing.name}</strong> will be deleted.
            Other tags that point to the same digest are kept.
          </p>
        </ConfirmDialog>
      )}
      {removingRepository && (
        <ConfirmDialog
          open
          onOpenChange={setRemovingRepository}
          title="Delete image repository?"
          confirmText={repo.path}
          action="Delete image repository"
          onConfirm={async () => {
            await complete(
              api.DELETE(
                "/api/v1/projects/{id}/registry/repositories/{repository_id}",
                {
                  params: {
                    path: { id: String(project.id), repository_id: id },
                  },
                },
              ),
            );
            toast.success("Image repository " + repo.path + " deleted.");
            await client.invalidateQueries({
              queryKey: registryKeys.all(project.id),
            });
            router.push(registryLink(project));
          }}
        >
          <p>
            Every tag of <strong>{repo.path}</strong> will be deleted.
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}
