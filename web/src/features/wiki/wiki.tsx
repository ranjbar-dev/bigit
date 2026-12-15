"use client";
import { GitAuthor } from "@/features/shared/avatar";
import { useMemo, useState, type ReactNode } from "react";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BookText,
  ChevronRight,
  Copy,
  FileText,
  Folder,
  History as Clock,
  Pencil,
  Plus,
  RotateCw,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Breadcrumbs, NotFound, TimeAgo } from "@/features/issues/components";
import { isNotFound, type Project } from "@/features/issues/model";
import { MarkdownEditor } from "@/features/markdown/editor";
import { RenderedMarkdown } from "@/features/markdown/rendered";
import {
  MarkdownToolsProvider,
  projectMarkdownTools,
  type MarkdownTools,
} from "@/features/markdown/tools";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { useGitPages } from "@/features/repository/pages";
import { Alert, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { LoadMore } from "@/features/shared/pages";
import {
  CloneFields,
  cloneUrls,
  Confirm,
  Empty,
  failureText,
} from "@/features/content/ui";
import { api, ApiFailure, failure, read, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { useEditShortcut } from "@/features/shortcuts/pages";
import {
  diffLines,
  pageTree,
  slugOf,
  titleOf,
  wikiLink,
  wikiRoute,
  type TreeNode,
  type WikiPage,
} from "./model";

const keys = {
  all: (project: number) => ["wiki", project] as const,
  pages: (project: number) => ["wiki", project, "pages"] as const,
  page: (project: number, slug: string, version?: string) =>
    ["wiki", project, "page", slug, version ?? ""] as const,
};

const canEdit = (project: Project) =>
  project.access_level >= 30 && !project.archived;

/** Editor services for wiki pages: preview through the project, attachments into the wiki. */
export function wikiTools(project: number): MarkdownTools {
  return {
    preview: projectMarkdownTools(project).preview,
    upload: async (file) => {
      const result = await read(
        api.POST("/api/v1/projects/{id}/wikis/attachments", {
          params: {
            path: { id: String(project) },
            query: { filename: file.name || "file" },
          },
          body: [],
          bodySerializer: () => file,
          headers: { "Content-Type": "application/octet-stream" },
        }),
      );
      return {
        alt: result.file_name,
        url: result.link.url,
        full_path: result.file_path,
        markdown: result.link.markdown,
        size: file.size,
      };
    },
  };
}

function usePages(project: Project) {
  return useQuery({
    queryKey: keys.pages(project.id),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/wikis", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
}

function usePage(project: Project, slug: string, version?: string) {
  return useQuery({
    queryKey: keys.page(project.id, slug, version),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/wikis/{slug}", {
          params: {
            path: { id: String(project.id), slug },
            query: { render_html: true, version },
          },
        }),
      ),
  });
}

/** `/-/wikis/…` (GitLab: Plan > Wiki). */
export function WikiPages({
  project,
  route,
}: {
  project: Project;
  route: string[];
}) {
  const tools = useMemo(() => wikiTools(project.id), [project.id]);
  const target = wikiRoute(route);
  const pages = usePages(project);
  if (pages.isPending) return <Loading variant="page" />;
  if (pages.isError)
    return isNotFound(pages.error) ? (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={[{ label: "Wiki" }]} />
        <NotFound what="wiki" />
      </div>
    ) : (
      <Retry error={pages.error} refetch={pages.refetch} />
    );
  let body: ReactNode;
  switch (target.view) {
    case "pages":
      body = <AllPages project={project} pages={pages.data} />;
      break;
    case "git_access":
      body = <GitAccess project={project} />;
      break;
    case "new":
      body = <EditPage key="new" project={project} />;
      break;
    case "edit":
      body = (
        <EditPage key={target.slug} project={project} slug={target.slug} />
      );
      break;
    case "history":
      body = <History key={target.slug} project={project} slug={target.slug} />;
      break;
    case "diff":
      body = <Diff key={target.slug} project={project} slug={target.slug} />;
      break;
    default:
      body =
        !pages.data.length && target.slug === "home" ? (
          <EmptyWiki project={project} />
        ) : (
          <PageView key={target.slug} project={project} slug={target.slug} />
        );
  }
  const sidebar = target.view === "page" && pages.data.length > 0;
  return (
    <MarkdownToolsProvider value={tools}>
      <div
        className={cn(
          "grid min-w-0 grid-cols-[minmax(0,1fr)] gap-6",
          sidebar && "lg:grid-cols-[minmax(0,1fr)_16rem] lg:items-start",
        )}
      >
        <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
          {body}
        </div>
        {sidebar && <Sidebar project={project} pages={pages.data} />}
      </div>
    </MarkdownToolsProvider>
  );
}

function trail(project: Project, ...rest: { label: string; href?: string }[]) {
  return (
    <Breadcrumbs
      path={project.full_path}
      trail={[{ label: "Wiki", href: wikiLink(project) }, ...rest]}
    />
  );
}

function EmptyWiki({ project }: { project: Project }) {
  return (
    <>
      {trail(project)}
      <Empty
        icon={<BookText className="text-accent" size={36} aria-hidden />}
        title="Get started with wikis"
        heading="h1"
      >
        <p className="max-w-md text-muted">
          Use the wiki to share documentation and information about this
          project. Its pages are stored in a separate Git repository you can
          clone.
        </p>
        {canEdit(project) ? (
          <Button asChild>
            <Link href={wikiLink(project, "home", "edit")}>
              Create your first page
            </Link>
          </Button>
        ) : (
          <p className="text-sm text-muted">
            Developers and maintainers of this project can create pages.
          </p>
        )}
      </Empty>
    </>
  );
}

function PageActions({ project, slug }: { project: Project; slug: string }) {
  useEditShortcut("Edit the wiki page", "Wiki", canEdit(project));
  return (
    <div className="flex flex-wrap gap-2">
      {canEdit(project) && (
        <Button variant="outline" asChild>
          <Link href={wikiLink(project, "new")}>
            <Plus />
            New page
          </Link>
        </Button>
      )}
      <Button variant="outline" asChild>
        <Link href={wikiLink(project, slug, "history")}>
          <Clock />
          Page history
        </Link>
      </Button>
      {canEdit(project) && (
        <Button asChild>
          <Link href={wikiLink(project, slug, "edit")} data-shortcut="edit">
            <Pencil />
            Edit
          </Link>
        </Button>
      )}
    </div>
  );
}

function LastChange({ project, slug }: { project: Project; slug: string }) {
  const last = useQuery({
    queryKey: [...keys.page(project.id, slug), "last"],
    queryFn: async () =>
      (
        await read(
          api.GET("/api/v1/projects/{id}/wikis/{slug}/history", {
            params: {
              path: { id: String(project.id), slug },
              query: { per_page: 1 },
            },
          }),
        )
      ).at(0) ?? null,
  });
  if (!last.data) return null;
  return (
    <p className="text-sm text-muted">
      Last edited by{" "}
      <GitAuthor
        user={last.data.author_user}
        name={last.data.author_name}
        className="font-medium text-zinc-950 dark:text-zinc-50"
      />{" "}
      <TimeAgo value={last.data.authored_at} />
    </p>
  );
}

function PageView({ project, slug }: { project: Project; slug: string }) {
  const params = useSearchParams();
  const version = params.get("version_id") ?? undefined;
  const page = usePage(project, slug, version);
  if (page.isPending) return <Loading variant="page" />;
  if (page.isError) {
    if (!isNotFound(page.error))
      return <Retry error={page.error} refetch={page.refetch} />;
    return (
      <>
        {trail(project, { label: titleOf(slug) })}
        <Empty
          icon={<FileText className="text-muted" size={36} aria-hidden />}
          title="This page doesn’t exist"
        >
          <p className="max-w-md text-muted">
            {canEdit(project)
              ? "Create it now: its title becomes " + titleOf(slug) + "."
              : "The page may have been renamed or deleted."}
          </p>
          <div className="flex flex-wrap justify-center gap-2">
            {canEdit(project) && (
              <Button asChild>
                <Link href={wikiLink(project, slug, "edit")}>Create page</Link>
              </Button>
            )}
            <Button variant="outline" asChild>
              <Link href={wikiLink(project, "pages")}>View all pages</Link>
            </Button>
          </div>
        </Empty>
      </>
    );
  }
  const data = page.data;
  return (
    <>
      {trail(project, { label: data.title })}
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="grid min-w-0 gap-1">
          <h1 className="text-2xl font-semibold tracking-tight wrap-anywhere">
            {data.title}
          </h1>
          {!version && <LastChange project={project} slug={data.slug} />}
        </div>
        <PageActions project={project} slug={data.slug} />
      </div>
      {version && (
        <p
          role="status"
          className="rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-sm"
        >
          You are viewing an older version of this page (
          <code className="font-mono">{version.slice(0, 8)}</code>).{" "}
          <Link
            className="font-medium text-accent underline"
            href={wikiLink(project, data.slug)}
          >
            View the current version
          </Link>
        </p>
      )}
      <Panel>
        {data.content.trim() ? (
          <RenderedMarkdown html={data.rendered_html ?? ""} />
        ) : (
          <p className="text-muted">This page is empty.</p>
        )}
      </Panel>
    </>
  );
}

function Sidebar({
  project,
  pages,
}: {
  project: Project;
  pages: Models["WikiPageEntry"][];
}) {
  const custom = pages.some((page) => page.slug === "_sidebar");
  const sidebar = useQuery({
    queryKey: keys.page(project.id, "_sidebar"),
    enabled: custom,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/wikis/{slug}", {
          params: {
            path: { id: String(project.id), slug: "_sidebar" },
            query: { render_html: true },
          },
        }),
      ),
  });
  const tree = useMemo(() => pageTree(pages), [pages]);
  return (
    <aside aria-label="Wiki pages" className="grid gap-3">
      <Panel className="grid gap-3 p-4 sm:p-4">
        <div className="flex items-center justify-between gap-2">
          <h2 className="font-semibold">Pages</h2>
          {canEdit(project) && custom && (
            <Link
              href={wikiLink(project, "_sidebar", "edit")}
              className="text-sm text-accent hover:underline"
            >
              Edit sidebar
            </Link>
          )}
        </div>
        {custom ? (
          sidebar.data ? (
            <RenderedMarkdown
              className="text-sm"
              html={sidebar.data.rendered_html ?? ""}
            />
          ) : sidebar.isError ? (
            <Alert>The custom sidebar couldn’t be loaded.</Alert>
          ) : (
            <Loading />
          )
        ) : (
          <Tree project={project} nodes={tree} />
        )}
        <div className="flex flex-wrap gap-x-4 gap-y-1 border-t border-line pt-3 text-sm">
          <Link
            className="text-accent hover:underline"
            href={wikiLink(project, "pages")}
          >
            View all pages
          </Link>
          <Link
            className="text-accent hover:underline"
            href={wikiLink(project, "git_access")}
          >
            Clone repository
          </Link>
        </div>
      </Panel>
    </aside>
  );
}

function Tree({ project, nodes }: { project: Project; nodes: TreeNode[] }) {
  return (
    <ul className="grid gap-0.5 text-sm">
      {nodes.map((node) => (
        <li key={node.path} className="min-w-0">
          {node.page ? (
            <Link
              href={wikiLink(project, node.path)}
              className="flex min-w-0 items-center gap-1.5 rounded px-1 py-0.5 hover:bg-zinc-100 hover:text-accent dark:hover:bg-zinc-800"
            >
              <FileText size={14} className="shrink-0 text-muted" aria-hidden />
              <span className="wrap-anywhere">{node.page.title}</span>
            </Link>
          ) : (
            <span className="flex items-center gap-1.5 px-1 py-0.5 font-medium">
              <Folder size={14} className="shrink-0 text-muted" aria-hidden />
              <span className="wrap-anywhere">{node.name}</span>
            </span>
          )}
          {node.children.length > 0 && (
            <div className="ml-3 border-l border-line pl-2">
              <Tree project={project} nodes={node.children} />
            </div>
          )}
        </li>
      ))}
    </ul>
  );
}

function AllPages({
  project,
  pages,
}: {
  project: Project;
  pages: Models["WikiPageEntry"][];
}) {
  const tree = useMemo(() => pageTree(pages), [pages]);
  return (
    <>
      {trail(project, { label: "All pages" })}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">
          All pages{" "}
          <span className="text-base font-normal text-muted">
            ({pages.filter((p) => p.slug !== "_sidebar").length})
          </span>
        </h1>
        <div className="flex flex-wrap gap-2">
          <Button variant="outline" asChild>
            <Link href={wikiLink(project, "git_access")}>Clone repository</Link>
          </Button>
          {canEdit(project) && (
            <Button asChild>
              <Link href={wikiLink(project, "new")}>
                <Plus />
                New page
              </Link>
            </Button>
          )}
        </div>
      </div>
      <Panel>
        {tree.length ? (
          <Tree project={project} nodes={tree} />
        ) : (
          <p className="text-muted">This wiki has no pages yet.</p>
        )}
      </Panel>
    </>
  );
}

function GitAccess({ project }: { project: Project }) {
  return (
    <>
      {trail(project, { label: "Clone repository" })}
      <h1 className="text-2xl font-semibold tracking-tight">
        Clone repository
      </h1>
      <Panel className="grid max-w-2xl gap-4">
        <p className="text-muted">
          The wiki is a Git repository of Markdown pages on the{" "}
          <code className="font-mono">main</code> branch. Clone it to edit pages
          locally, then push your changes back. Use a personal access token with
          HTTPS, or a registered SSH key.
        </p>
        <CloneFields
          urls={cloneUrls(project.full_path + ".wiki.git", project)}
        />
        <h2 className="font-semibold">Start editing locally</h2>
        <pre
          tabIndex={0}
          aria-label="Commands to edit the wiki locally"
          className="overflow-x-auto rounded-lg bg-zinc-500/10 p-4 font-mono text-xs leading-6"
        >
          {"git clone " +
            wikiCloneUrl(project) +
            "\ncd " +
            (project.full_path.split("/").at(-1) ?? "project") +
            '.wiki\n# edit home.md\ngit commit -am "Update home"\ngit push origin main'}
        </pre>
      </Panel>
    </>
  );
}

/** The wiki's SSH clone URL, or HTTPS when the instance offers no SSH URL. */
function wikiCloneUrl(project: Project) {
  const urls = cloneUrls(project.full_path + ".wiki.git", project);
  return urls.SSH ?? urls.HTTPS ?? "";
}

/** Create (no `slug`, or a slug without a page) or edit a page. */
export function EditPage({
  project,
  slug,
}: {
  project: Project;
  slug?: string;
}) {
  const page = useQuery({
    queryKey: keys.page(project.id, slug ?? "", "edit"),
    enabled: slug !== undefined,
    queryFn: async () => {
      const { response, data, error } = await api.GET(
        "/api/v1/projects/{id}/wikis/{slug}",
        { params: { path: { id: String(project.id), slug: slug ?? "" } } },
      );
      if (response.status === 404) return null;
      if (!response.ok || !data) throw failure(response, error);
      return data;
    },
    staleTime: Infinity,
  });
  if (!canEdit(project))
    return (
      <>
        {trail(project, { label: "Edit" })}
        <Alert>You need at least the Developer role to edit this wiki.</Alert>
      </>
    );
  if (slug !== undefined && page.isPending) return <Loading variant="page" />;
  if (page.isError) return <Retry error={page.error} refetch={page.refetch} />;
  return (
    <WikiEditor
      key={page.data?.last_commit_sha ?? "new"}
      project={project}
      slug={slug}
      page={page.data ?? undefined}
      onReload={() => page.refetch()}
    />
  );
}

/** The page form: title (renames), content, commit message; 409 keeps the text and offers a reload. */
export function WikiEditor({
  project,
  slug,
  page,
  onReload,
}: {
  project: Project;
  slug?: string;
  page?: WikiPage;
  onReload: () => Promise<unknown>;
}) {
  const router = useRouter();
  const client = useQueryClient();
  const hydrated = useHydrated();
  const creating = !page;
  const initialTitle = page?.title ?? (slug ? titleOf(slug) : "");
  // The full title includes the directories (`guide/getting started`).
  const [title, setTitle] = useState(
    (page?.slug ?? slug ?? "").replace(/-/g, " "),
  );
  const [content, setContent] = useState(page?.content ?? "");
  const [message, setMessage] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const [conflict, setConflict] = useState(false);
  const dirty =
    !saving &&
    (content !== (page?.content ?? "") ||
      (!!page && slugOf(title) !== page.slug));
  useUnsavedChanges(dirty);
  const defaultMessage =
    (creating ? "Create " : "Update ") + (title.trim() || initialTitle);
  async function save() {
    const text = title.trim();
    if (!text) {
      setError("A title is required.");
      return;
    }
    setSaving(true);
    setError("");
    try {
      const path = { id: String(project.id) };
      const saved = page
        ? await read(
            api.PUT("/api/v1/projects/{id}/wikis/{slug}", {
              params: { path: { ...path, slug: page.slug } },
              body: {
                title: slugOf(text) === page.slug ? undefined : text,
                content,
                message: message.trim() || defaultMessage,
                last_commit_sha: page.last_commit_sha,
              },
            }),
          )
        : await read(
            api.POST("/api/v1/projects/{id}/wikis", {
              params: { path },
              body: {
                title: text,
                content,
                format: "markdown",
                message: message.trim() || defaultMessage,
              },
            }),
          );
      await client.invalidateQueries({ queryKey: keys.all(project.id) });
      toast.success(creating ? "Page created." : "Page saved.");
      router.push(wikiLink(project, saved.slug));
    } catch (failure) {
      setSaving(false);
      if (failure instanceof ApiFailure && failure.status === 409) {
        if (page) setConflict(true);
        else
          setError(
            "A page with this title already exists. Choose another title.",
          );
      } else setError(failureText(failure));
    }
  }
  const heading = creating ? "New page" : "Edit page";
  return (
    <>
      {trail(
        project,
        ...(page
          ? [{ label: page.title, href: wikiLink(project, page.slug) }]
          : []),
        { label: creating ? "New page" : "Edit" },
      )}
      <h1 className="text-2xl font-semibold tracking-tight">{heading}</h1>
      {conflict && (
        <div
          role="alert"
          className="grid gap-3 rounded-lg border border-red-500/30 bg-red-500/5 p-4 text-sm"
        >
          <p className="font-semibold text-red-700 dark:text-red-300">
            Someone else edited this page while you were editing it.
          </p>
          <p>
            Your changes were not saved. Copy your text, reload the page to get
            the latest version, then apply your changes again.
          </p>
          <div className="flex flex-wrap gap-2">
            <Button
              variant="outline"
              onClick={() => {
                void navigator.clipboard.writeText(content).then(
                  () => toast.success("Your text was copied."),
                  () => toast.error("Select the text and copy it manually."),
                );
              }}
            >
              <Copy />
              Copy my text
            </Button>
            <Button
              variant="outline"
              onClick={() => {
                void onReload();
              }}
            >
              <RotateCw />
              Reload the page
            </Button>
          </div>
        </div>
      )}
      <form
        method="post"
        aria-label={heading}
        className="grid min-w-0 gap-5"
        onSubmit={(event) => {
          event.preventDefault();
          if (!saving) void save();
        }}
      >
        <fieldset disabled={saving} className="grid min-w-0 gap-5">
          <div className="grid gap-1.5">
            <label className="grid gap-1.5">
              <span className="font-medium">Title</span>
              <Input
                value={title}
                required
                maxLength={255}
                autoFocus={creating}
                onChange={(event) => {
                  setTitle(event.target.value);
                }}
              />
            </label>
            <span className="text-xs text-muted">
              {page && slugOf(title) !== page.slug && title.trim()
                ? "Saving moves the page to " + slugOf(title) + "."
                : "Use / in the title to create the page in a directory, for example guide/getting started."}
            </span>
          </div>
          <MarkdownEditor
            label="Content"
            value={content}
            onChange={setContent}
            onSubmit={() => {
              if (!saving) void save();
            }}
            placeholder="Write your page in Markdown…"
            minHeight={320}
          />
          <p className="text-xs text-muted">
            Link to other pages with [[Page title]] or [[text|Page title]].
            Attached files are committed to the wiki repository.
          </p>
          <label className="grid gap-1.5">
            <span className="font-medium">Commit message</span>
            <Input
              value={message}
              placeholder={defaultMessage}
              maxLength={1000}
              onChange={(event) => {
                setMessage(event.target.value);
              }}
            />
          </label>
          {error && <Alert>{error}</Alert>}
          <div className="flex flex-wrap items-center gap-2">
            <Button type="submit" disabled={saving || !hydrated}>
              {saving ? "Saving…" : creating ? "Create page" : "Save changes"}
            </Button>
            <Button variant="ghost" asChild>
              <Link
                href={page ? wikiLink(project, page.slug) : wikiLink(project)}
              >
                Cancel
              </Link>
            </Button>
            {page && (
              <span className="ml-auto">
                <Confirm
                  trigger={
                    <Button
                      type="button"
                      variant="outline"
                      className="text-red-700 dark:text-red-300"
                    >
                      Delete page
                    </Button>
                  }
                  title="Delete page?"
                  description={
                    "“" +
                    page.title +
                    "” is removed from the wiki. Its history stays in the wiki repository."
                  }
                  confirm="Delete page"
                  onConfirm={async () => {
                    const { response, error: problem } = await api.DELETE(
                      "/api/v1/projects/{id}/wikis/{slug}",
                      {
                        params: {
                          path: { id: String(project.id), slug: page.slug },
                        },
                      },
                    );
                    if (!response.ok) throw failure(response, problem);
                    await client.invalidateQueries({
                      queryKey: keys.all(project.id),
                    });
                    toast.success("Page deleted.");
                    setContent(page.content);
                    router.push(wikiLink(project, "pages"));
                  }}
                />
              </span>
            )}
          </div>
        </fieldset>
      </form>
    </>
  );
}

function History({ project, slug }: { project: Project; slug: string }) {
  const history = useGitPages<Models["Commit"]>(
    ["wiki", project.id, "history", slug],
    (query) =>
      api.GET("/api/v1/projects/{id}/wikis/{slug}/history", {
        params: { path: { id: String(project.id), slug }, query },
      }),
  );
  return (
    <>
      {trail(
        project,
        { label: titleOf(slug), href: wikiLink(project, slug) },
        { label: "History" },
      )}
      <h1 className="text-2xl font-semibold tracking-tight wrap-anywhere">
        History of {titleOf(slug)}
      </h1>
      {history.isPending ? (
        <Loading />
      ) : history.isError ? (
        isNotFound(history.error) ? (
          <NotFound
            what="page"
            back={{ href: wikiLink(project, "pages"), label: "View all pages" }}
          />
        ) : (
          <Retry error={history.error} refetch={history.refetch} />
        )
      ) : (
        <>
          <Panel className="relative overflow-x-auto p-0 sm:p-0">
            <table className="w-full min-w-[36rem] text-sm">
              <caption className="sr-only">Versions of the page</caption>
              <thead className="border-b border-line text-left text-muted">
                <tr>
                  <th className="p-3 font-medium">Version</th>
                  <th className="p-3 font-medium">Author</th>
                  <th className="p-3 font-medium">Message</th>
                  <th className="p-3 font-medium">Last updated</th>
                  <th className="p-3 font-medium">
                    <span className="sr-only">Changes</span>
                  </th>
                </tr>
              </thead>
              <tbody className="divide-y divide-line">
                {history.items.map((commit, index) => {
                  const older = history.items.at(index + 1);
                  return (
                    <tr key={commit.id}>
                      <td className="p-3">
                        <Link
                          className="font-mono text-accent hover:underline"
                          href={
                            wikiLink(project, slug) +
                            (index === 0
                              ? ""
                              : "?version_id=" + encodeURIComponent(commit.id))
                          }
                        >
                          {commit.id.slice(0, 8)}
                        </Link>
                        {index === 0 && (
                          <span className="ml-2 text-xs text-muted">
                            current
                          </span>
                        )}
                      </td>
                      <td className="p-3">
                        <GitAuthor
                          user={commit.author_user}
                          name={commit.author_name}
                        />
                      </td>
                      <td className="p-3 wrap-anywhere">{commit.title}</td>
                      <td className="p-3 text-muted">
                        <TimeAgo value={commit.authored_at} />
                      </td>
                      <td className="p-3 text-right">
                        {older && (
                          <Link
                            className="text-accent hover:underline"
                            href={
                              wikiLink(project, slug, "diff") +
                              "?from=" +
                              encodeURIComponent(older.id) +
                              "&to=" +
                              encodeURIComponent(commit.id)
                            }
                          >
                            View changes
                          </Link>
                        )}
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </Panel>
          <LoadMore list={history} />
        </>
      )}
    </>
  );
}

function Diff({ project, slug }: { project: Project; slug: string }) {
  const params = useSearchParams();
  const from = params.get("from") ?? "";
  const to = params.get("to") ?? undefined;
  const diff = useQuery({
    queryKey: ["wiki", project.id, "diff", slug, from, to],
    enabled: /^[\da-f]{7,64}$/i.test(from),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/wikis/{slug}/diff", {
          params: {
            path: { id: String(project.id), slug },
            query: { from, to },
          },
        }),
      ),
  });
  const lines = useMemo(() => diffLines(diff.data?.diff ?? ""), [diff.data]);
  return (
    <>
      {trail(
        project,
        { label: titleOf(slug), href: wikiLink(project, slug) },
        { label: "History", href: wikiLink(project, slug, "history") },
        { label: "Changes" },
      )}
      <h1 className="text-2xl font-semibold tracking-tight wrap-anywhere">
        Changes to {titleOf(slug)}
      </h1>
      {!/^[\da-f]{7,64}$/i.test(from) ? (
        <Alert>Choose two versions on the page history to compare them.</Alert>
      ) : diff.isPending ? (
        <Loading />
      ) : diff.isError ? (
        <Retry error={diff.error} refetch={diff.refetch} />
      ) : (
        <Panel className="overflow-hidden p-0 sm:p-0">
          <p className="flex flex-wrap items-center gap-1 border-b border-line p-3 text-sm text-muted">
            <code className="font-mono">{diff.data.from.slice(0, 8)}</code>
            <ChevronRight size={14} aria-hidden />
            <code className="font-mono">{diff.data.to.slice(0, 8)}</code>
          </p>
          {lines.length ? (
            <pre
              tabIndex={0}
              aria-label="Unified diff"
              className="overflow-x-auto py-2 font-mono text-[13px] leading-6"
            >
              {lines.map((line, i) => (
                <span
                  key={i}
                  className={cn(
                    "block w-max min-w-full px-4",
                    line.kind === "added" &&
                      "bg-emerald-500/10 text-emerald-900 dark:text-emerald-200",
                    line.kind === "removed" &&
                      "bg-red-500/10 text-red-900 dark:text-red-200",
                    line.kind === "hunk" && "bg-indigo-500/10 text-muted",
                    line.kind === "file" && "text-muted",
                  )}
                >
                  {line.text || " "}
                </span>
              ))}
            </pre>
          ) : (
            <p className="p-4 text-muted">The versions are identical.</p>
          )}
        </Panel>
      )}
    </>
  );
}
