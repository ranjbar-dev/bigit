"use client";
import { UserLink } from "@/features/shared/avatar";
import { useId, useState } from "react";
import dynamic from "next/dynamic";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Copy,
  Download,
  FileCode,
  FileText,
  Globe2,
  Lock,
  Pencil,
  Plus,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAccount } from "@/features/auth/account";
import {
  Breadcrumbs,
  NotFound,
  Person,
  TimeAgo,
} from "@/features/issues/components";
import { isNotFound, type Project } from "@/features/issues/model";
import { MarkdownEditor } from "@/features/markdown/editor";
import { markdownTooLong } from "@/features/markdown/format";
import { RenderedMarkdown } from "@/features/markdown/rendered";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { Source } from "@/features/repository/file";
import { Alert, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { usePageTitle } from "@/features/shared/title";
import { LoadMore, usePages } from "@/features/shared/pages";
import {
  CloneFields,
  Confirm,
  Empty,
  failureText,
} from "@/features/content/ui";
import { api, failure, read } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import {
  canManage,
  fileActions,
  fileProblem,
  MAX_FILES,
  snippetLink,
  type EditorFile,
  type Snippet,
} from "./model";

const CodeEditor = dynamic(() => import("@/features/editor/code-editor"), {
  ssr: false,
  loading: () => <Loading label="Loading editor" className="h-full" />,
});

type Scope = { project?: Project };
const base = ({ project }: Scope) =>
  project ? "/" + project.full_path + "/-/snippets" : "/-/snippets";
const keys = {
  list: (scope: Scope, all = false) =>
    [
      "snippets",
      scope.project?.id ?? "personal",
      all ? "all" : "mine",
    ] as const,
  one: (scope: Scope, id: number) =>
    ["snippets", scope.project?.id ?? "personal", "snippet", id] as const,
};

function getSnippet(scope: Scope, id: number) {
  return read(
    scope.project
      ? api.GET("/api/v1/projects/{id}/snippets/{snippet_id}", {
          params: { path: { id: String(scope.project.id), snippet_id: id } },
        })
      : api.GET("/api/v1/snippets/{id}", { params: { path: { id } } }),
  );
}

/** The raw text of one file at the snippet's current commit. */
function rawFile(scope: Scope, snippet: Snippet, path: string) {
  const ref = snippet.head_sha ?? "main";
  return read(
    scope.project
      ? api.GET(
          "/api/v1/projects/{id}/snippets/{snippet_id}/files/{ref}/{file_path}/raw",
          {
            params: {
              path: {
                id: String(scope.project.id),
                snippet_id: snippet.id,
                ref,
                file_path: path,
              },
            },
            parseAs: "text",
          },
        )
      : api.GET("/api/v1/snippets/{id}/files/{ref}/{file_path}/raw", {
          params: { path: { id: snippet.id, ref, file_path: path } },
          parseAs: "text",
        }),
  );
}

/** `/<project>/-/snippets[/new|/<id>[/edit]]` (GitLab: Code > Snippets). */
export function ProjectSnippets({
  project,
  route,
}: {
  project: Project;
  route: string[];
}) {
  return <SnippetRoutes scope={{ project }} route={route} />;
}

/** `/-/snippets[/new|/<id>[/edit]]`: personal snippets. */
export function PersonalSnippets({ route }: { route: string[] }) {
  return <SnippetRoutes scope={{}} route={route} />;
}

function SnippetRoutes({ scope, route }: { scope: Scope; route: string[] }) {
  const [argument, action] = route;
  if (!argument) return <SnippetList scope={scope} />;
  if (argument === "new") return <SnippetForm scope={scope} />;
  const id = Number(argument);
  if (!Number.isSafeInteger(id) || id <= 0)
    return (
      <NotFound
        what="snippet"
        back={{ href: base(scope), label: "Back to snippets" }}
      />
    );
  return action === "edit" ? (
    <EditSnippet key={id} scope={scope} id={id} />
  ) : (
    <SnippetView key={id} scope={scope} id={id} />
  );
}

/** Sets the tab title of a personal-snippet view (project views get it from `Breadcrumbs`). */
function TabTitle({ parts }: { parts: string[] }) {
  usePageTitle(...parts);
  return null;
}

/** `$3`, or `Title ($3)` once the snippet is loaded. */
const snippetName = (id: number, title?: string) =>
  title ? `${title} ($${String(id)})` : "$" + String(id);

function crumbs(
  scope: Scope,
  rest: { label: string; href?: string }[] = [],
  title?: string[],
) {
  const trail = [{ label: "Snippets", href: base(scope) }, ...rest];
  return scope.project ? (
    <Breadcrumbs
      path={scope.project.full_path}
      trail={trail}
      title={title && [...title, "Snippets"]}
    />
  ) : (
    <nav aria-label="Breadcrumb">
      <TabTitle
        parts={
          title ? [...title, "Snippets"] : trail.map((c) => c.label).reverse()
        }
      />
      <ol className="flex flex-wrap items-center gap-2 text-xs text-muted">
        {trail.map((crumb, i) => (
          <li key={i} className="flex items-center gap-2">
            {i > 0 && <span aria-hidden>/</span>}
            {crumb.href && i < trail.length - 1 ? (
              <Link className="hover:underline" href={crumb.href}>
                {crumb.label}
              </Link>
            ) : (
              <span aria-current={i === trail.length - 1 ? "page" : undefined}>
                {crumb.label}
              </span>
            )}
          </li>
        ))}
      </ol>
    </nav>
  );
}

function Visibility({ value }: { value: string }) {
  const Icon = value === "internal" ? Globe2 : Lock;
  return (
    <span className="inline-flex items-center gap-1 text-xs text-muted capitalize">
      <Icon size={13} aria-hidden />
      {value}
    </span>
  );
}

function canCreate(scope: Scope) {
  return (
    !scope.project ||
    (scope.project.access_level >= 20 && !scope.project.archived)
  );
}

/** Lists snippets: the project's, yours, or every personal snippet you can read (`all`). */
export function SnippetList({
  scope: own,
  all = false,
}: {
  scope: Scope;
  all?: boolean;
}) {
  const list = usePages<Snippet>(keys.list(own, all), (query) =>
    own.project
      ? api.GET("/api/v1/projects/{id}/snippets", {
          params: { path: { id: String(own.project.id) }, query },
        })
      : all
        ? api.GET("/api/v1/snippets/all", { params: { query } })
        : api.GET("/api/v1/snippets", { params: { query } }),
  );
  return (
    <div className="grid min-w-0 gap-5">
      {crumbs(own)}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">Snippets</h1>
        {canCreate(own) && (
          <Button asChild>
            <Link href={base(own) + "/new"}>
              <Plus />
              New snippet
            </Link>
          </Button>
        )}
      </div>
      {!own.project && (
        <nav
          aria-label="Snippet lists"
          className="flex gap-1 border-b border-line"
        >
          {[
            { href: "/-/snippets", label: "Your snippets", active: !all },
            {
              href: "/explore/snippets",
              label: "Explore snippets",
              active: all,
            },
          ].map((tab) => (
            <Link
              key={tab.href}
              href={tab.href}
              aria-current={tab.active ? "page" : undefined}
              className={cn(
                "border-b-2 px-2 py-2.5 font-medium",
                tab.active
                  ? "border-accent"
                  : "border-transparent text-muted hover:text-zinc-950 dark:hover:text-zinc-50",
              )}
            >
              {tab.label}
            </Link>
          ))}
        </nav>
      )}
      {list.isPending ? (
        <Loading variant="page" />
      ) : list.isError ? (
        isNotFound(list.error) ? (
          <NotFound what="page" />
        ) : (
          <Retry error={list.error} refetch={list.refetch} />
        )
      ) : list.items.length ? (
        <>
          <Panel className="p-0 sm:p-0">
            <ul aria-label="Snippets" className="divide-y divide-line">
              {list.items.map((snippet) => (
                <li
                  key={snippet.id}
                  className="flex flex-wrap items-start gap-3 p-4"
                >
                  <FileCode
                    className="mt-0.5 shrink-0 text-muted"
                    size={18}
                    aria-hidden
                  />
                  <div className="grid min-w-0 flex-1 gap-1">
                    <Link
                      href={snippetLink(snippet, own.project?.full_path)}
                      className="font-semibold wrap-anywhere hover:text-accent hover:underline"
                    >
                      {snippet.title}
                    </Link>
                    <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted">
                      <span>${snippet.id}</span>
                      <span aria-hidden>·</span>
                      <span>
                        created <TimeAgo value={snippet.created_at} /> by{" "}
                        <UserLink user={snippet.author} size={16} />
                      </span>
                    </p>
                  </div>
                  <div className="flex shrink-0 flex-col items-end gap-1 text-xs text-muted">
                    <span>
                      {snippet.files.length}{" "}
                      {snippet.files.length === 1 ? "file" : "files"}
                    </span>
                    <Visibility value={snippet.visibility} />
                    <span>
                      updated <TimeAgo value={snippet.updated_at} />
                    </span>
                  </div>
                </li>
              ))}
            </ul>
          </Panel>
          <LoadMore list={list} />
        </>
      ) : (
        <Empty
          icon={<FileCode className="text-accent" size={36} aria-hidden />}
          title={
            all
              ? "No snippets to explore"
              : "Store, share, and embed small pieces of code and text"
          }
        >
          <p className="max-w-md text-muted">
            {all
              ? "Internal snippets of other people appear here."
              : "Snippets keep code samples, configuration and notes with their own version history."}
          </p>
          {canCreate(own) && !all && (
            <Button asChild>
              <Link href={base(own) + "/new"}>New snippet</Link>
            </Button>
          )}
        </Empty>
      )}
    </div>
  );
}

function SnippetView({ scope, id }: { scope: Scope; id: number }) {
  const router = useRouter();
  const client = useQueryClient();
  const account = useAccount();
  const snippet = useQuery({
    queryKey: keys.one(scope, id),
    queryFn: () => getSnippet(scope, id),
  });
  if (snippet.isPending) return <Loading variant="page" />;
  if (snippet.isError)
    return isNotFound(snippet.error) ? (
      <div className="grid gap-5">
        {crumbs(scope, [{ label: "$" + String(id) }])}
        <NotFound
          what="snippet"
          back={{ href: base(scope), label: "Back to snippets" }}
        />
      </div>
    ) : (
      <Retry error={snippet.error} refetch={snippet.refetch} />
    );
  const data = snippet.data;
  const manage = canManage(data, account.data?.id, scope.project);
  return (
    <div className="grid min-w-0 gap-5">
      {crumbs(
        scope,
        [{ label: "$" + String(data.id) }],
        [snippetName(data.id, data.title)],
      )}
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="grid min-w-0 gap-1.5">
          <h1 className="text-2xl font-semibold tracking-tight wrap-anywhere">
            {data.title}
          </h1>
          <p className="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-muted">
            <Visibility value={data.visibility} />
            <span aria-hidden>·</span>
            <span className="inline-flex items-center gap-1">
              Authored <TimeAgo value={data.created_at} /> by{" "}
              <Person user={data.author} size={20} />
            </span>
          </p>
        </div>
        {manage && (
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" asChild>
              <Link
                href={snippetLink(data, scope.project?.full_path) + "/edit"}
              >
                <Pencil />
                Edit
              </Link>
            </Button>
            <Confirm
              trigger={
                <Button
                  variant="outline"
                  className="text-red-700 dark:text-red-300"
                >
                  <Trash2 />
                  Delete
                </Button>
              }
              title="Delete snippet?"
              description={
                "“" + data.title + "” and all its files are deleted."
              }
              confirm="Delete snippet"
              onConfirm={async () => {
                const { response, error } = await (scope.project
                  ? api.DELETE("/api/v1/projects/{id}/snippets/{snippet_id}", {
                      params: {
                        path: {
                          id: String(scope.project.id),
                          snippet_id: data.id,
                        },
                      },
                    })
                  : api.DELETE("/api/v1/snippets/{id}", {
                      params: { path: { id: data.id } },
                    }));
                if (!response.ok) throw failure(response, error);
                client.removeQueries({ queryKey: keys.one(scope, id) });
                await client.invalidateQueries({ queryKey: ["snippets"] });
                toast.success("Snippet deleted.");
                router.push(base(scope));
              }}
            />
          </div>
        )}
      </div>
      {data.description.trim() && (
        <Panel>
          <RenderedMarkdown html={data.description_html} />
        </Panel>
      )}
      <details className="rounded-xl border border-line bg-panel p-4 shadow-xs">
        <summary className="cursor-pointer font-medium">Clone</summary>
        <div className="mt-3">
          <CloneFields
            urls={{ HTTPS: data.http_url_to_repo, SSH: data.ssh_url_to_repo }}
          />
        </div>
      </details>
      {data.files.map((file) => (
        <SnippetFile
          key={file.path}
          scope={scope}
          snippet={data}
          path={file.path}
        />
      ))}
    </div>
  );
}

function SnippetFile({
  scope,
  snippet,
  path,
}: {
  scope: Scope;
  snippet: Snippet;
  path: string;
}) {
  const content = useQuery({
    queryKey: [...keys.one(scope, snippet.id), "raw", snippet.head_sha, path],
    queryFn: () => rawFile(scope, snippet, path),
  });
  const raw = snippet.files.find((file) => file.path === path)?.raw_url;
  return (
    <Panel className="overflow-hidden p-0 sm:p-0">
      <div className="flex flex-wrap items-center gap-2 border-b border-line p-3">
        <FileText size={16} className="text-muted" aria-hidden />
        <h2 className="mr-auto font-semibold wrap-anywhere">{path}</h2>
        <Button
          variant="outline"
          className="h-8"
          disabled={!content.data && content.data !== ""}
          aria-label={"Copy contents of " + path}
          onClick={() => {
            void navigator.clipboard.writeText(content.data ?? "").then(
              () => toast.success("Copied " + path + "."),
              () => toast.error("Select the text and copy it manually."),
            );
          }}
        >
          <Copy />
          Copy
        </Button>
        {raw && (
          <Button variant="outline" className="h-8" asChild>
            <a
              href={raw}
              target="_blank"
              rel="noreferrer"
              aria-label={"Open raw " + path}
            >
              Raw
            </a>
          </Button>
        )}
        {raw && (
          <Button variant="outline" className="h-8" asChild>
            <a href={raw} download={path} aria-label={"Download " + path}>
              <Download />
            </a>
          </Button>
        )}
      </div>
      {content.isPending ? (
        <div className="p-4">
          <Loading />
        </div>
      ) : content.isError ? (
        <div className="p-4">
          <Retry error={content.error} refetch={content.refetch} />
        </div>
      ) : (
        <Source
          file={{ id: (snippet.head_sha ?? "") + path, path }}
          text={content.data}
        />
      )}
    </Panel>
  );
}

function EditSnippet({ scope, id }: { scope: Scope; id: number }) {
  const account = useAccount();
  const loaded = useQuery({
    queryKey: [...keys.one(scope, id), "form"],
    staleTime: Infinity,
    queryFn: async () => {
      const snippet = await getSnippet(scope, id);
      const contents = await Promise.all(
        snippet.files.map((file) => rawFile(scope, snippet, file.path)),
      );
      return { snippet, contents };
    },
  });
  if (loaded.isPending) return <Loading variant="page" />;
  if (loaded.isError)
    return isNotFound(loaded.error) ? (
      <NotFound
        what="snippet"
        back={{ href: base(scope), label: "Back to snippets" }}
      />
    ) : (
      <Retry error={loaded.error} refetch={loaded.refetch} />
    );
  const { snippet, contents } = loaded.data;
  if (account.data && !canManage(snippet, account.data.id, scope.project))
    return (
      <div className="grid gap-5">
        {crumbs(scope, [{ label: "$" + String(id) }])}
        <Alert>
          Only the author{scope.project ? " or a maintainer" : ""} can edit this
          snippet.
        </Alert>
      </div>
    );
  return (
    <SnippetForm
      scope={scope}
      snippet={snippet}
      files={snippet.files.map((file, i) => ({
        key: "f" + String(i),
        original: file.path,
        path: file.path,
        content: contents[i],
        saved: contents[i],
      }))}
    />
  );
}

let next = 0;
const blank = (): EditorFile => ({
  key: "new" + String(++next),
  path: "",
  content: "",
});

/** New snippet, or edit one (`snippet` with its loaded `files`). */
export function SnippetForm({
  scope,
  snippet,
  files: initial,
}: {
  scope: Scope;
  snippet?: Snippet;
  files?: EditorFile[];
}) {
  const router = useRouter();
  const client = useQueryClient();
  const hydrated = useHydrated();
  const id = useId();
  const [title, setTitle] = useState(snippet?.title ?? "");
  const [description, setDescription] = useState(snippet?.description ?? "");
  const [visibility, setVisibility] = useState(
    snippet?.visibility ?? "private",
  );
  const [files, setFiles] = useState<EditorFile[]>(initial ?? [blank()]);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const dirty =
    !saving &&
    (title !== (snippet?.title ?? "") ||
      description !== (snippet?.description ?? "") ||
      files.some(
        (file) =>
          file.content !== (file.saved ?? "") ||
          file.path !== (file.original ?? ""),
      ) ||
      files.length !== (initial?.length ?? 1));
  useUnsavedChanges(dirty);
  const heading = snippet ? "Edit snippet" : "New snippet";
  function update(key: string, change: Partial<EditorFile>) {
    setFiles((current) =>
      current.map((file) => (file.key === key ? { ...file, ...change } : file)),
    );
  }
  async function save() {
    const name = title.trim();
    if (!name) {
      setError("A title is required.");
      return;
    }
    if (name.length > 255) {
      setError("Titles can have at most 255 characters.");
      return;
    }
    if (markdownTooLong(description)) {
      setError("The description is too long.");
      return;
    }
    const problem = fileProblem(files);
    if (problem) {
      setError(problem);
      return;
    }
    setError("");
    setSaving(true);
    try {
      let saved: Snippet;
      if (!snippet) {
        const body = {
          title: name,
          description: description || undefined,
          visibility,
          files: files.map((file) => ({
            file_path: file.path.trim(),
            content: file.content,
          })),
        };
        saved = await read(
          scope.project
            ? api.POST("/api/v1/projects/{id}/snippets", {
                params: { path: { id: String(scope.project.id) } },
                body,
              })
            : api.POST("/api/v1/snippets", { body }),
        );
      } else {
        const actions = fileActions(
          files,
          snippet.files.map((file) => file.path),
        );
        const body = {
          title: name !== snippet.title ? name : undefined,
          description:
            description !== snippet.description ? description : undefined,
          visibility:
            visibility !== snippet.visibility ? visibility : undefined,
          files: actions.length ? actions : undefined,
        };
        saved = await read(
          scope.project
            ? api.PUT("/api/v1/projects/{id}/snippets/{snippet_id}", {
                params: {
                  path: {
                    id: String(scope.project.id),
                    snippet_id: snippet.id,
                  },
                },
                body,
              })
            : api.PUT("/api/v1/snippets/{id}", {
                params: { path: { id: snippet.id } },
                body,
              }),
        );
      }
      await client.invalidateQueries({ queryKey: ["snippets"] });
      toast.success(snippet ? "Snippet saved." : "Snippet created.");
      router.push(snippetLink(saved, scope.project?.full_path));
    } catch (failure) {
      setSaving(false);
      setError(failureText(failure));
    }
  }
  return (
    <div className="grid min-w-0 gap-5">
      {crumbs(
        scope,
        [
          ...(snippet
            ? [
                {
                  label: "$" + String(snippet.id),
                  href: snippetLink(snippet, scope.project?.full_path),
                },
              ]
            : []),
          { label: snippet ? "Edit" : "New" },
        ],
        snippet ? [heading, snippetName(snippet.id, snippet.title)] : [heading],
      )}
      <h1 className="text-2xl font-semibold tracking-tight">{heading}</h1>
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
          <label className="grid gap-1.5">
            <span className="font-medium">Title</span>
            <Input
              value={title}
              required
              maxLength={255}
              autoFocus={!snippet}
              onChange={(event) => {
                setTitle(event.target.value);
              }}
            />
          </label>
          <MarkdownEditor
            label="Description (optional)"
            value={description}
            onChange={setDescription}
            placeholder="Describe what the snippet does or how to use it…"
            minHeight={100}
          />
          <div className="grid gap-4" aria-label="Files" role="group">
            {files.map((file, index) => (
              <section
                key={file.key}
                aria-label={"File " + String(index + 1)}
                className="overflow-hidden rounded-xl border border-line bg-panel shadow-xs"
              >
                <div className="flex items-center gap-2 border-b border-line p-2">
                  <label className="flex min-w-0 flex-1 items-center gap-2">
                    <span className="sr-only">
                      {"File name " + String(index + 1)}
                    </span>
                    <Input
                      value={file.path}
                      placeholder="Give your file a name to add code highlighting, e.g. example.rb"
                      aria-label={"File name " + String(index + 1)}
                      className="font-mono"
                      maxLength={255}
                      spellCheck={false}
                      onChange={(event) => {
                        update(file.key, { path: event.target.value });
                      }}
                    />
                  </label>
                  {files.length > 1 && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="icon"
                      aria-label={
                        "Delete file " + (file.path || String(index + 1))
                      }
                      onClick={() => {
                        setFiles(
                          files.filter((other) => other.key !== file.key),
                        );
                      }}
                    >
                      <Trash2 />
                    </Button>
                  )}
                </div>
                <div className="h-64">
                  <CodeEditor
                    value={file.content}
                    path={file.path}
                    label={
                      "Content of " + (file.path || "file " + String(index + 1))
                    }
                    onChange={(content) => {
                      update(file.key, { content });
                    }}
                  />
                </div>
              </section>
            ))}
            <Button
              type="button"
              variant="outline"
              className="justify-self-start"
              disabled={files.length >= MAX_FILES}
              onClick={() => {
                setFiles([...files, blank()]);
              }}
            >
              <Plus />
              Add another file
            </Button>
            <p className="text-xs text-muted">
              Up to {MAX_FILES} files of at most 1 MiB each.
            </p>
          </div>
          <fieldset className="grid gap-2">
            <legend className="mb-1 font-medium">Visibility level</legend>
            {[
              {
                value: "private",
                label: "Private",
                hint: scope.project
                  ? "The snippet is visible only to project members."
                  : "The snippet is visible only to you.",
                Icon: Lock,
              },
              {
                value: "internal",
                label: "Internal",
                hint:
                  "The snippet is visible to any signed-in user" +
                  (scope.project ? " who can see the project." : "."),
                Icon: Globe2,
              },
            ].map((option) => (
              <label key={option.value} className="flex items-start gap-2.5">
                <input
                  type="radio"
                  name={id + "-visibility"}
                  value={option.value}
                  checked={visibility === option.value}
                  onChange={() => {
                    setVisibility(option.value);
                  }}
                  className="mt-1 size-4 accent-indigo-600"
                />
                <span className="grid">
                  <span className="inline-flex items-center gap-1.5 font-medium">
                    <option.Icon size={14} aria-hidden />
                    {option.label}
                  </span>
                  <span className="text-sm text-muted">{option.hint}</span>
                </span>
              </label>
            ))}
          </fieldset>
          {error && <Alert>{error}</Alert>}
          <div className="flex flex-wrap gap-2">
            <Button type="submit" disabled={saving || !hydrated}>
              {saving ? "Saving…" : snippet ? "Save changes" : "Create snippet"}
            </Button>
            <Button variant="ghost" asChild>
              <Link
                href={
                  snippet
                    ? snippetLink(snippet, scope.project?.full_path)
                    : base(scope)
                }
              >
                Cancel
              </Link>
            </Button>
          </div>
        </fieldset>
      </form>
    </div>
  );
}
