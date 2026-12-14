"use client";
import { useEffect, useId, useState } from "react";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import {
  useInfiniteQuery,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import {
  Book,
  FileArchive,
  GitCommitHorizontal,
  Image as ImageIcon,
  Link2,
  Milestone as Flag,
  Package,
  Pencil,
  Plus,
  Rocket,
  Tag,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { Breadcrumbs, NotFound, Person } from "@/features/issues/components";
import { isNotFound, type Project } from "@/features/issues/model";
import { useActiveMilestones } from "@/features/issues/queries";
import { ReleaseNotesGenerator } from "@/features/ai/release";
import { RefSelect } from "@/features/ci/pipelines";
import { MarkdownEditor } from "@/features/markdown/editor";
import { RenderedMarkdown } from "@/features/markdown/rendered";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { link } from "@/features/repository/model";
import { useRefs } from "@/features/repository/pages";
import { Alert, Retry, Skeleton } from "@/features/shared/form";
import { useFormat } from "@/features/shared/format";
import { useHydrated } from "@/features/shared/hydrated";
import { Confirm, Empty, failureText } from "@/features/content/ui";
import { api, ApiFailure, complete, read } from "@/lib/api/client";
import {
  isoDate,
  LINK_TYPES,
  linkChanges,
  localDate,
  MAX_LINKS,
  releaseLink,
  releaseSchema,
  type LinkType,
  type Release,
} from "./model";

const keys = {
  all: (project: number) => ["releases", project] as const,
  one: (project: number, tag: string) =>
    ["releases", project, "tag", tag] as const,
};
const canWrite = (project: Project) =>
  project.access_level >= 30 && !project.archived;

/** `/-/releases[/new|/permalink/latest|/<tag>[/edit]]` (GitLab: Deploy > Releases). */
export function ReleasePages({
  project,
  route,
}: {
  project: Project;
  route: string[];
}) {
  const [argument, action] = route;
  if (project.access_level < 20 && project.visibility !== "internal")
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={[{ label: "Releases" }]} />
        <NotFound what="page" />
      </div>
    );
  if (!argument) return <ReleaseList project={project} />;
  if (argument === "new") return <ReleaseEditor project={project} />;
  if (argument === "permalink") return <Latest project={project} />;
  if (action === "edit")
    return <EditRelease key={argument} project={project} tag={argument} />;
  return <ReleasePage key={argument} project={project} tag={argument} />;
}

function ReleaseList({ project }: { project: Project }) {
  const list = useInfiniteQuery({
    queryKey: keys.all(project.id),
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam }) => {
      const { response, data } = await api.GET(
        "/api/v1/projects/{id}/releases",
        {
          params: {
            path: { id: String(project.id) },
            query: { cursor: pageParam, per_page: 20 },
          },
        },
      );
      if (!response.ok || !data) throw new ApiFailure(response.status);
      const next = response.headers.get("X-Next-Cursor") || undefined;
      return { data, next: next !== pageParam ? next : undefined };
    },
    getNextPageParam: (page) => page.next,
  });
  const items = list.data?.pages.flatMap((page) => page.data) ?? [];
  const latest = items.find((release) => !release.upcoming_release)?.tag_name;
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs path={project.full_path} trail={[{ label: "Releases" }]} />
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">Releases</h1>
        {canWrite(project) && items.length > 0 && (
          <Button asChild>
            <Link href={releaseLink(project, "new")}>
              <Plus />
              New release
            </Link>
          </Button>
        )}
      </div>
      {list.isPending ? (
        <Skeleton />
      ) : list.isError ? (
        isNotFound(list.error) ? (
          <NotFound what="page" />
        ) : (
          <Retry error={list.error} refetch={list.refetch} />
        )
      ) : items.length ? (
        <>
          {items.map((release) => (
            <ReleaseCard
              key={release.tag_name}
              project={project}
              release={release}
              latest={release.tag_name === latest}
            />
          ))}
          {list.hasNextPage && (
            <Button
              variant="outline"
              className="justify-self-center"
              disabled={list.isFetchingNextPage}
              onClick={() => {
                void list.fetchNextPage();
              }}
            >
              {list.isFetchingNextPage ? "Loading…" : "Load more"}
            </Button>
          )}
        </>
      ) : (
        <Empty
          icon={<Rocket className="text-accent" size={36} aria-hidden />}
          title="Getting started with releases"
        >
          <p className="max-w-md text-muted">
            Releases are based on Git tags and mark specific points in a
            project’s development history. They can contain release notes and
            links to binaries and other assets.
          </p>
          {canWrite(project) && (
            <Button asChild>
              <Link href={releaseLink(project, "new")}>
                Create a new release
              </Link>
            </Button>
          )}
        </Empty>
      )}
    </div>
  );
}

const LINK_ICONS = {
  other: Link2,
  runbook: Book,
  package: Package,
  image: ImageIcon,
};

export function ReleaseCard({
  project,
  release,
  latest,
  heading = "h2",
}: {
  project: Project;
  release: Release;
  latest: boolean;
  heading?: "h1" | "h2";
}) {
  const format = useFormat();
  const Heading = heading;
  // Sections of the card sit one level below its title.
  const Subheading = heading === "h1" ? "h2" : "h3";
  const groups = (Object.keys(LINK_TYPES) as LinkType[])
    .map((type) => ({
      type,
      links: release.assets.links.filter((item) => item.link_type === type),
    }))
    .filter((group) => group.links.length);
  return (
    <article
      aria-labelledby={"release-" + release.tag_name}
      className="overflow-hidden rounded-xl border border-line bg-panel shadow-xs"
    >
      <header className="flex flex-wrap items-center gap-2 border-b border-line p-4">
        <Heading
          id={"release-" + release.tag_name}
          className="mr-1 text-lg font-semibold wrap-anywhere"
        >
          <Link
            className="hover:underline"
            href={releaseLink(project, release.tag_name)}
          >
            {release.name || release.tag_name}
          </Link>
        </Heading>
        {latest && (
          <span className="rounded-full bg-emerald-100 px-2.5 py-0.5 text-xs font-semibold text-emerald-800 dark:bg-emerald-400/15 dark:text-emerald-300">
            Latest release
          </span>
        )}
        {release.upcoming_release && (
          <span className="rounded-full bg-amber-100 px-2.5 py-0.5 text-xs font-semibold text-amber-900 dark:bg-amber-400/15 dark:text-amber-200">
            Upcoming release
          </span>
        )}
        {canWrite(project) && (
          <Button
            variant="outline"
            size="icon"
            className="ml-auto size-8"
            asChild
          >
            <Link
              href={releaseLink(project, release.tag_name, "edit")}
              aria-label={"Edit release " + (release.name || release.tag_name)}
            >
              <Pencil />
            </Link>
          </Button>
        )}
      </header>
      <div className="grid gap-4 p-4">
        <p className="flex flex-wrap items-center gap-x-4 gap-y-1 text-sm text-muted">
          <Link
            className="inline-flex items-center gap-1 font-mono hover:text-accent hover:underline"
            href={link(project, "tree", release.tag_name)}
          >
            <Tag size={14} aria-hidden />
            <span className="sr-only">Tag</span>
            {release.tag_name}
          </Link>
          <Link
            className="inline-flex items-center gap-1 font-mono hover:text-accent hover:underline"
            href={link(project, "commit", release.commit_id)}
          >
            <GitCommitHorizontal size={14} aria-hidden />
            <span className="sr-only">Commit</span>
            {release.commit_id.slice(0, 8)}
          </Link>
          {release.milestones.map((milestone) => {
            const content = (
              <>
                <Flag size={14} aria-hidden />
                <span className="sr-only">Milestone</span>
                {milestone.title}
              </>
            );
            return milestone.project_id ? (
              <Link
                key={milestone.id}
                className="inline-flex items-center gap-1 hover:text-accent hover:underline"
                href={link(project, "milestones", String(milestone.id))}
              >
                {content}
              </Link>
            ) : (
              <span
                key={milestone.id}
                className="inline-flex items-center gap-1"
              >
                {content}
              </span>
            );
          })}
          <span className="inline-flex items-center gap-1">
            {release.upcoming_release ? "Will be released " : "Released "}
            <time
              dateTime={release.released_at}
              title={format.dateTime(release.released_at)}
            >
              {format.relative(release.released_at)}
            </time>
            {release.author && (
              <>
                {" by "}
                <Person user={release.author} size={18} />
              </>
            )}
          </span>
        </p>
        <section aria-label="Assets" className="grid gap-2">
          <Subheading className="flex items-center gap-2 text-sm font-semibold">
            Assets
            <span className="rounded-full bg-zinc-100 px-2 text-xs dark:bg-zinc-800">
              {release.assets.count}
            </span>
          </Subheading>
          <ul className="grid gap-1.5 text-sm">
            {release.assets.sources.map((source) => (
              <li key={source.format}>
                <a
                  className="inline-flex items-center gap-2 text-accent hover:underline"
                  href={source.url}
                >
                  <FileArchive size={15} aria-hidden />
                  Source code ({source.format})
                </a>
              </li>
            ))}
          </ul>
          {groups.map((group) => {
            const Icon = LINK_ICONS[group.type];
            return (
              <div key={group.type} className="grid gap-1">
                <h4 className="text-xs font-medium text-muted">
                  {LINK_TYPES[group.type]}
                  {group.links.length > 1 ? "s" : ""}
                </h4>
                <ul className="grid gap-1.5 text-sm">
                  {group.links.map((item) => (
                    <li key={item.id}>
                      <a
                        className="inline-flex items-center gap-2 text-accent hover:underline wrap-anywhere"
                        href={item.url}
                        target="_blank"
                        rel="noreferrer noopener"
                      >
                        <Icon size={15} aria-hidden />
                        {item.name}
                        <span className="sr-only">
                          ({LINK_TYPES[group.type]}, opens in a new tab)
                        </span>
                      </a>
                    </li>
                  ))}
                </ul>
              </div>
            );
          })}
        </section>
        {release.description.trim() ? (
          <section
            aria-label="Release notes"
            className="border-t border-line pt-4"
          >
            <RenderedMarkdown html={release.description_html} />
          </section>
        ) : null}
      </div>
    </article>
  );
}

function useRelease(project: Project, tag: string) {
  return useQuery({
    queryKey: keys.one(project.id, tag),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/releases/{tag_name}", {
          params: { path: { id: String(project.id), tag_name: tag } },
        }),
      ),
  });
}

function ReleasePage({ project, tag }: { project: Project; tag: string }) {
  const release = useRelease(project, tag);
  const latest = useQuery({
    queryKey: [...keys.all(project.id), "latest"],
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/releases/permalink/latest", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
  const trail = [
    { label: "Releases", href: releaseLink(project) },
    { label: tag },
  ];
  if (release.isPending) return <Skeleton />;
  if (release.isError)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} />
        {isNotFound(release.error) ? (
          <NotFound
            what="release"
            back={{ href: releaseLink(project), label: "Back to releases" }}
          />
        ) : (
          <Retry error={release.error} refetch={release.refetch} />
        )}
      </div>
    );
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs path={project.full_path} trail={trail} />
      <ReleaseCard
        project={project}
        release={release.data}
        latest={latest.data?.tag_name === release.data.tag_name}
        heading="h1"
      />
    </div>
  );
}

function Latest({ project }: { project: Project }) {
  const router = useRouter();
  const latest = useQuery({
    queryKey: [...keys.all(project.id), "latest"],
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/releases/permalink/latest", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
  const tag = latest.data?.tag_name;
  useEffect(() => {
    if (tag) router.replace(releaseLink(project, tag));
  }, [tag, project, router]);
  if (latest.isError)
    return (
      <div className="grid gap-5">
        <Breadcrumbs
          path={project.full_path}
          trail={[
            { label: "Releases", href: releaseLink(project) },
            { label: "Latest" },
          ]}
        />
        {isNotFound(latest.error) ? (
          <NotFound
            what="release"
            back={{ href: releaseLink(project), label: "Back to releases" }}
          />
        ) : (
          <Retry error={latest.error} refetch={latest.refetch} />
        )}
      </div>
    );
  return <Skeleton />;
}

function EditRelease({ project, tag }: { project: Project; tag: string }) {
  const release = useRelease(project, tag);
  if (release.isPending) return <Skeleton />;
  if (release.isError)
    return isNotFound(release.error) ? (
      <NotFound
        what="release"
        back={{ href: releaseLink(project), label: "Back to releases" }}
      />
    ) : (
      <Retry error={release.error} refetch={release.refetch} />
    );
  return (
    <ReleaseEditor
      key={release.dataUpdatedAt}
      project={project}
      release={release.data}
    />
  );
}

type LinkRow = {
  key: string;
  id?: number;
  name: string;
  url: string;
  link_type: LinkType;
};
let rowKey = 0;

/** New release (tag picker, "create tag from") or edit one. */
export function ReleaseEditor({
  project,
  release,
}: {
  project: Project;
  release?: Release;
}) {
  const router = useRouter();
  const client = useQueryClient();
  const hydrated = useHydrated();
  const id = useId();
  const tags = useRefs(project, true);
  const milestones = useActiveMilestones(project);
  const params = useSearchParams();
  const [tag, setTag] = useState(
    release?.tag_name ?? params.get("tag_name") ?? "",
  );
  const [ref, setRef] = useState(project.default_branch);
  const [name, setName] = useState(release?.name ?? "");
  const [description, setDescription] = useState(release?.description ?? "");
  const [releasedAt, setReleasedAt] = useState(
    release ? localDate(release.released_at) : "",
  );
  const [chosen, setChosen] = useState<string[]>(
    release?.milestones.map((m) => m.title) ?? [],
  );
  const [rows, setRows] = useState<LinkRow[]>(
    release?.assets.links.map((item) => ({
      key: "l" + String(item.id),
      id: item.id,
      name: item.name,
      url: item.url,
      link_type: (item.link_type in LINK_TYPES
        ? item.link_type
        : "other") as LinkType,
    })) ?? [],
  );
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const exists =
    !!release || tags.items.some((item) => item.name === tag.trim());
  const dirty =
    !saving &&
    (name !== (release?.name ?? "") ||
      description !== (release?.description ?? "") ||
      (!release && !!tag));
  useUnsavedChanges(dirty);
  const heading = release ? "Edit release" : "New release";
  const milestoneTitles = [
    ...new Set([...(milestones.data ?? []).map((m) => m.title), ...chosen]),
  ];
  async function save() {
    const parsed = releaseSchema.safeParse({
      tag_name: tag,
      ref: exists ? "" : ref,
      name,
      description,
      released_at: releasedAt,
      milestones: chosen,
      links: rows.map(({ id: linkId, name: linkName, url, link_type }) => ({
        id: linkId,
        name: linkName,
        url,
        link_type,
      })),
    });
    if (!parsed.success) {
      setError(parsed.error.issues[0]?.message ?? "Check your entries.");
      return;
    }
    const form = parsed.data;
    if (!exists && !form.ref) {
      setError("Choose the branch to create the tag from.");
      return;
    }
    setError("");
    setSaving(true);
    const path = { id: String(project.id) };
    try {
      if (!release) {
        await read(
          api.POST("/api/v1/projects/{id}/releases", {
            params: { path },
            body: {
              tag_name: form.tag_name,
              ref: exists ? undefined : form.ref,
              name: form.name || undefined,
              description: form.description || undefined,
              released_at: isoDate(form.released_at),
              milestones: form.milestones.length ? form.milestones : undefined,
              assets: form.links.length
                ? {
                    links: form.links.map((item) => ({
                      name: item.name,
                      url: item.url.trim(),
                      link_type: item.link_type,
                    })),
                  }
                : undefined,
            },
          }),
        );
      } else {
        const tagPath = { ...path, tag_name: release.tag_name };
        await read(
          api.PUT("/api/v1/projects/{id}/releases/{tag_name}", {
            params: { path: tagPath },
            body: {
              name: form.name,
              description: form.description,
              released_at: isoDate(form.released_at),
              milestones: form.milestones,
            },
          }),
        );
        const changes = linkChanges(release.assets.links, form.links);
        for (const linkId of changes.remove)
          await complete(
            api.DELETE(
              "/api/v1/projects/{id}/releases/{tag_name}/assets/links/{link_id}",
              { params: { path: { ...tagPath, link_id: linkId } } },
            ),
          );
        for (const { id: linkId, ...body } of changes.update)
          await read(
            api.PUT(
              "/api/v1/projects/{id}/releases/{tag_name}/assets/links/{link_id}",
              { params: { path: { ...tagPath, link_id: linkId } }, body },
            ),
          );
        for (const body of changes.create)
          await read(
            api.POST("/api/v1/projects/{id}/releases/{tag_name}/assets/links", {
              params: { path: tagPath },
              body,
            }),
          );
      }
      await client.invalidateQueries({ queryKey: keys.all(project.id) });
      await client.invalidateQueries({ queryKey: ["refs", project.id] });
      toast.success(release ? "Release saved." : "Release created.");
      router.push(releaseLink(project, form.tag_name));
    } catch (failure) {
      setSaving(false);
      setError(
        failure instanceof ApiFailure && failure.status === 409 && !release
          ? "A release for this tag already exists, or the tag couldn’t be created."
          : failureText(failure),
      );
    }
  }
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[
          { label: "Releases", href: releaseLink(project) },
          ...(release
            ? [
                {
                  label: release.tag_name,
                  href: releaseLink(project, release.tag_name),
                },
              ]
            : []),
          { label: release ? "Edit" : "New" },
        ]}
      />
      <h1 className="text-2xl font-semibold tracking-tight">{heading}</h1>
      {!canWrite(project) ? (
        <Alert>
          You need at least the Developer role to create or edit releases.
        </Alert>
      ) : (
        <form
          method="post"
          aria-label={heading}
          className="grid max-w-3xl min-w-0 gap-5"
          onSubmit={(event) => {
            event.preventDefault();
            if (!saving) void save();
          }}
        >
          <fieldset disabled={saving} className="grid min-w-0 gap-5">
            <div className="grid items-start gap-4 sm:grid-cols-2">
              <div className="grid gap-1.5">
                <label className="grid gap-1.5">
                  <span className="font-medium">Tag name</span>
                  <Input
                    value={tag}
                    list={id + "-tags"}
                    required
                    readOnly={!!release}
                    maxLength={255}
                    className="font-mono"
                    spellCheck={false}
                    autoComplete="off"
                    placeholder="Search or create tag name"
                    aria-describedby={id + "-tag-hint"}
                    onChange={(event) => {
                      setTag(event.target.value);
                    }}
                  />
                  <datalist id={id + "-tags"}>
                    {tags.items.map((item) => (
                      <option key={item.name} value={item.name} />
                    ))}
                  </datalist>
                </label>
                <span id={id + "-tag-hint"} className="text-xs text-muted">
                  {release
                    ? "The tag of a release can’t be changed."
                    : !tag.trim()
                      ? "Choose an existing tag or type a new one."
                      : exists
                        ? "An existing tag."
                        : "This tag doesn’t exist yet: it is created with the release."}
                </span>
              </div>
              {!exists && tag.trim() && (
                <div className="grid gap-1.5">
                  <label className="grid gap-1.5">
                    <span className="font-medium">Create from</span>
                    <RefSelect
                      project={project}
                      value={ref}
                      onChange={setRef}
                      tags={false}
                    />
                  </label>
                  <span className="text-xs text-muted">
                    The branch the new tag points to (its latest commit).
                  </span>
                </div>
              )}
            </div>
            <label className="grid gap-1.5">
              <span className="font-medium">Release title</span>
              <Input
                value={name}
                maxLength={255}
                placeholder={tag || "Release title"}
                onChange={(event) => {
                  setName(event.target.value);
                }}
              />
            </label>
            {milestoneTitles.length > 0 && (
              <fieldset className="grid gap-2">
                <legend className="mb-1 font-medium">Milestones</legend>
                <div className="flex flex-wrap gap-x-4 gap-y-2">
                  {milestoneTitles.map((title) => (
                    <label key={title} className="flex items-center gap-2">
                      <input
                        type="checkbox"
                        className="size-4 accent-indigo-600"
                        checked={chosen.includes(title)}
                        onChange={(event) => {
                          setChosen(
                            event.target.checked
                              ? [...chosen, title]
                              : chosen.filter((other) => other !== title),
                          );
                        }}
                      />
                      {title}
                    </label>
                  ))}
                </div>
              </fieldset>
            )}
            <div className="grid gap-1.5 sm:max-w-xs">
              <label className="grid gap-1.5">
                <span className="font-medium">Release date</span>
                <Input
                  type="datetime-local"
                  value={releasedAt}
                  onChange={(event) => {
                    setReleasedAt(event.target.value);
                  }}
                />
              </label>
              <span className="text-xs text-muted">
                Leave empty for now. A date in the future marks an upcoming
                release.
              </span>
            </div>
            <MarkdownEditor
              label="Release notes"
              value={description}
              onChange={setDescription}
              placeholder="Write your release notes or drag files here…"
              minHeight={200}
            />
            <ReleaseNotesGenerator
              project={project}
              to={exists ? tag.trim() : ref}
              tags={tags.items.map((item) => item.name)}
              current={description}
              pristine={release?.description ?? ""}
              onApply={setDescription}
            />
            <fieldset className="grid gap-3">
              <legend className="mb-1 font-medium">Release assets</legend>
              <p className="text-sm text-muted">
                Add links to binaries, packages, runbooks or images. Source code
                archives are added automatically.
              </p>
              {rows.map((row, index) => (
                <div
                  key={row.key}
                  role="group"
                  aria-label={"Asset link " + String(index + 1)}
                  className="grid items-end gap-2 rounded-lg border border-line p-3 sm:grid-cols-[2fr_1.5fr_1fr_auto]"
                >
                  <label className="grid gap-1">
                    <span className="text-sm font-medium">URL</span>
                    <Input
                      type="url"
                      value={row.url}
                      placeholder="https://example.com/download"
                      maxLength={2048}
                      onChange={(event) => {
                        setRows(
                          rows.map((r) =>
                            r.key === row.key
                              ? { ...r, url: event.target.value }
                              : r,
                          ),
                        );
                      }}
                    />
                  </label>
                  <label className="grid gap-1">
                    <span className="text-sm font-medium">Link title</span>
                    <Input
                      value={row.name}
                      maxLength={255}
                      onChange={(event) => {
                        setRows(
                          rows.map((r) =>
                            r.key === row.key
                              ? { ...r, name: event.target.value }
                              : r,
                          ),
                        );
                      }}
                    />
                  </label>
                  <label className="grid gap-1">
                    <span className="text-sm font-medium">Type</span>
                    <Select
                      value={row.link_type}
                      onChange={(event) => {
                        const type = event.target.value as LinkType;
                        setRows(
                          rows.map((r) =>
                            r.key === row.key ? { ...r, link_type: type } : r,
                          ),
                        );
                      }}
                    >
                      {(Object.entries(LINK_TYPES) as [LinkType, string][]).map(
                        ([value, label]) => (
                          <option key={value} value={value}>
                            {label}
                          </option>
                        ),
                      )}
                    </Select>
                  </label>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label={"Remove asset link " + String(index + 1)}
                    onClick={() => {
                      setRows(rows.filter((r) => r.key !== row.key));
                    }}
                  >
                    <Trash2 />
                  </Button>
                </div>
              ))}
              <Button
                type="button"
                variant="outline"
                className="justify-self-start"
                disabled={rows.length >= MAX_LINKS}
                onClick={() => {
                  setRows([
                    ...rows,
                    {
                      key: "n" + String(++rowKey),
                      name: "",
                      url: "",
                      link_type: "other",
                    },
                  ]);
                }}
              >
                <Plus />
                {rows.length ? "Add another link" : "Add link"}
              </Button>
            </fieldset>
            {error && <Alert>{error}</Alert>}
            <div className="flex flex-wrap items-center gap-2">
              <Button type="submit" disabled={saving || !hydrated}>
                {saving
                  ? "Saving…"
                  : release
                    ? "Save changes"
                    : "Create release"}
              </Button>
              <Button variant="ghost" asChild>
                <Link
                  href={
                    release
                      ? releaseLink(project, release.tag_name)
                      : releaseLink(project)
                  }
                >
                  Cancel
                </Link>
              </Button>
              {release && (
                <span className="ml-auto">
                  <Confirm
                    trigger={
                      <Button
                        type="button"
                        variant="outline"
                        className="text-red-700 dark:text-red-300"
                      >
                        Delete release
                      </Button>
                    }
                    title="Delete release?"
                    description={
                      "The release " +
                      (release.name || release.tag_name) +
                      " and its asset links are deleted. The tag " +
                      release.tag_name +
                      " is kept."
                    }
                    confirm="Delete release"
                    onConfirm={async () => {
                      await complete(
                        api.DELETE(
                          "/api/v1/projects/{id}/releases/{tag_name}",
                          {
                            params: {
                              path: {
                                id: String(project.id),
                                tag_name: release.tag_name,
                              },
                            },
                          },
                        ),
                      );
                      await client.invalidateQueries({
                        queryKey: keys.all(project.id),
                      });
                      toast.success("Release deleted.");
                      router.push(releaseLink(project));
                    }}
                  />
                </span>
              )}
            </div>
          </fieldset>
        </form>
      )}
    </div>
  );
}
