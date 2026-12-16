"use client";
import { useMemo, useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import Link from "next/link";
import { usePathname, useRouter } from "next/navigation";
import { useQuery } from "@tanstack/react-query";
import {
  Check,
  Copy,
  File,
  Folder,
  GitBranch,
  GitFork,
  Search,
  X,
} from "lucide-react";
import { api, read } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Field, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { LoadMore } from "@/features/shared/pages";
import { DownloadFile, FileView } from "./file";
import { History } from "./history";
import { useTree } from "./pages";
import { RefSelector } from "./ref-selector";
import { useShortcuts } from "@/features/shortcuts/provider";
import { cloneUrls } from "@/features/content/ui";
import {
  link,
  matchPath,
  validParts,
  type Browse,
  type Project,
} from "./model";

export function Clone({ browse }: { browse: Browse }) {
  const [status, setStatus] = useState("");
  const { project } = browse;
  return (
    <Dialog.Root>
      <Dialog.Trigger asChild>
        <Button>Code</Button>
      </Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid max-h-[90dvh] w-[min(94vw,32rem)] -translate-x-1/2 -translate-y-1/2 gap-4 overflow-auto rounded-xl border border-line bg-panel p-6 shadow-xl">
          <div className="flex items-center justify-between">
            <Dialog.Title className="text-lg font-semibold">
              Clone repository
            </Dialog.Title>
            <Dialog.Close aria-label="Close">
              <X />
            </Dialog.Close>
          </div>
          <Dialog.Description className="text-muted">
            Use an access token with HTTPS or a registered SSH key.
          </Dialog.Description>
          {Object.entries(cloneUrls(project.full_path + ".git", project)).map(
            ([method, url]) => (
              <div
                key={method}
                className="grid grid-cols-[1fr_auto] items-end gap-2"
              >
                <Field label={"Clone with " + method}>
                  <Input
                    readOnly
                    className="font-mono"
                    value={url}
                    onFocus={(e) => {
                      e.target.select();
                    }}
                  />
                </Field>
                <Button
                  aria-label={"Copy " + method + " URL"}
                  variant="outline"
                  onClick={() => {
                    void (async () => {
                      try {
                        await navigator.clipboard.writeText(url);
                        setStatus(method + " URL copied");
                      } catch {
                        setStatus("Select the URL and copy it manually.");
                      }
                    })();
                  }}
                >
                  {status === method + " URL copied" ? <Check /> : <Copy />}
                </Button>
              </div>
            ),
          )}
          <span role="status" className="text-xs text-muted">
            {status}
          </span>
          <Dialog.Close asChild>
            <Link className="text-accent hover:underline" href="/-/ssh-help">
              Verify SSH host key
            </Link>
          </Dialog.Close>
          <div className="flex flex-wrap items-center gap-3 border-t border-line pt-4">
            <strong className="mr-auto">Download source</strong>
            <DownloadFile {...browse} format="zip" />
            <DownloadFile {...browse} format="tar.gz" />
            <DownloadFile {...browse} format="SHA256SUMS" />
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function FileResults({ browse, query }: { browse: Browse; query: string }) {
  const result = useTree({ ...browse, path: "" }, true);
  const files = useMemo(
    () =>
      result.items
        .filter((e) => e.kind === "blob" && validParts(e.path.split("/")))
        .map((e) => ({ path: e.path, score: matchPath(e.path, query) }))
        .filter((e) => e.score >= 0)
        .sort((a, b) => a.score - b.score),
    [query, result.items],
  );
  if (result.isPending) return <Loading variant="page" />;
  if (result.error)
    return <Retry error={result.error} refetch={result.refetch} />;
  return (
    <div className="grid gap-1 overflow-auto">
      {files.length ? (
        files.map((entry) => (
          <Dialog.Close asChild key={entry.path}>
            <Link
              className="rounded-md p-2 font-mono wrap-anywhere hover:bg-indigo-500/10"
              href={link(browse.project, "blob", browse.revision, entry.path)}
            >
              {entry.path}
            </Link>
          </Dialog.Close>
        ))
      ) : (
        <p>No matching files.</p>
      )}
      <LoadMore list={result} />
    </div>
  );
}

function FileSearch({ browse }: { browse: Browse }) {
  const [query, setQuery] = useState("");
  return (
    <>
      <Input
        aria-label="Search files"
        value={query}
        onChange={(event) => {
          setQuery(event.target.value);
        }}
        autoComplete="off"
      />
      <FileResults browse={browse} query={query} />
    </>
  );
}

/** The repository view of a path (`tree`, `blob`, `blame`, …) from the URL. */
export function repositoryView(pathname: string | null) {
  const at = pathname?.indexOf("/-/") ?? -1;
  const view = at < 0 ? "" : (pathname?.slice(at + 3).split("/")[0] ?? "");
  return ["tree", "blob", "blame", "raw", "commits"].includes(view)
    ? view
    : "tree";
}

/**
 * The ref selector of the repository pages: picking a branch, tag or commit
 * opens the same view and path on it, like GitLab.
 */
function RevisionPicker({ browse }: { browse: Browse }) {
  const router = useRouter();
  const view = repositoryView(usePathname());
  return (
    <RefSelector
      project={browse.project}
      value={browse.revision}
      label="Switch branch or tag"
      commits
      onSelect={(ref) => {
        router.push(link(browse.project, view, ref, browse.path || undefined));
      }}
    />
  );
}

/** "Find file" (`t`): a fuzzy search over every file of the revision. */
export function Picker({
  browse,
  files = false,
}: {
  browse: Browse;
  files?: boolean;
}) {
  return files ? (
    <FilePicker browse={browse} />
  ) : (
    <RevisionPicker browse={browse} />
  );
}

function FilePicker({ browse }: { browse: Browse }) {
  const [open, setOpen] = useState(false);
  useShortcuts([
    {
      keys: "t",
      description: "Find a file",
      group: "Repository",
      run: () => {
        setOpen(true);
      },
    },
  ]);
  return (
    <Dialog.Root open={open} onOpenChange={setOpen}>
      <Dialog.Trigger asChild>
        <Button variant="outline" className="max-w-full" aria-keyshortcuts="t">
          <Search />
          Find file{" "}
          <kbd aria-hidden className="rounded border border-line px-1 text-xs">
            t
          </kbd>
        </Button>
      </Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-[12dvh] left-1/2 z-50 flex max-h-[75dvh] w-[min(94vw,34rem)] -translate-x-1/2 flex-col gap-4 rounded-xl border border-line bg-panel p-5 shadow-xl">
          <div className="flex items-center justify-between">
            <Dialog.Title className="text-lg font-semibold">
              Find file
            </Dialog.Title>
            <Dialog.Close aria-label="Close">
              <X />
            </Dialog.Close>
          </div>
          <Dialog.Description className="sr-only">
            Search files by name or path
          </Dialog.Description>
          <FileSearch browse={browse} />
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

export function Languages({ project }: { project: Project }) {
  const result = useQuery({
    queryKey: ["languages", project.id],
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/languages", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
  if (result.error)
    return <Retry error={result.error} refetch={result.refetch} />;
  if (!result.data) return null;
  const languages = Object.entries(result.data).sort((a, b) => b[1] - a[1]);
  if (!languages.length) return null;
  const colors = [
    "bg-indigo-500",
    "bg-sky-500",
    "bg-violet-400",
    "bg-emerald-500",
    "bg-amber-500",
    "bg-rose-400",
  ];
  return (
    <section aria-label="Languages" className="grid gap-2">
      <div className="flex h-2 overflow-hidden rounded-full">
        {languages.map(([name, pct], i) => (
          <div
            className={colors[i % colors.length]}
            key={name}
            style={{ width: String(pct) + "%" }}
          />
        ))}
      </div>
      <ul className="flex flex-wrap gap-4 text-xs text-muted">
        {languages.map(([name, pct], i) => (
          <li key={name} className="flex items-center gap-1.5">
            <span
              className={"size-2 rounded-full " + colors[i % colors.length]}
            />
            {name} {pct.toFixed(1)}%
          </li>
        ))}
      </ul>
    </section>
  );
}

export function Tree({ browse, home }: { browse: Browse; home: boolean }) {
  const { project, path, revision } = browse;
  const list = useTree(browse);
  const [details, setDetails] = useState("");
  if (list.isPending) return <Loading variant="page" />;
  if (list.error) return <Retry error={list.error} refetch={list.refetch} />;
  if (!list.items.length)
    return (
      <Panel className="grid justify-items-center gap-3 py-10 text-center">
        <GitBranch size={30} className="text-accent" />
        <h2 className="text-lg font-semibold">
          {home ? "The repository is empty" : "No entries found"}
        </h2>
        <p className="text-muted">
          {home
            ? "Use Code to copy a clone URL and push your first commit."
            : "Select another revision to continue."}
        </p>
      </Panel>
    );
  const readme = list.items.find(
    (entry) =>
      entry.kind === "blob" && /^readme(?:\.md|\.markdown)?$/i.test(entry.name),
  );
  return (
    <>
      <History browse={browse} latest />
      <Panel className="p-0 sm:p-0">
        <ul aria-label="Repository files" className="divide-y divide-line">
          {path && (
            <li>
              <Link
                href={link(
                  project,
                  "tree",
                  revision,
                  path.split("/").slice(0, -1).join("/"),
                )}
                className="block px-4 py-2 text-accent"
              >
                ..
              </Link>
            </li>
          )}
          {list.items.map((entry) => {
            const Icon =
              entry.kind === "tree"
                ? Folder
                : entry.kind === "commit"
                  ? GitFork
                  : File;
            const name = (
              <span className="flex min-w-0 items-center gap-3">
                <Icon
                  size={16}
                  className={
                    entry.kind === "tree"
                      ? "shrink-0 text-accent"
                      : "shrink-0 text-muted"
                  }
                />
                <span className="wrap-anywhere">{entry.name}</span>
              </span>
            );
            return (
              <li
                key={entry.path}
                className="flex flex-wrap items-center gap-3 px-4 py-2.5 hover:bg-indigo-500/5"
              >
                {entry.kind === "commit" ||
                !validParts(entry.path.split("/")) ? (
                  name
                ) : (
                  <Link
                    className="min-w-0 hover:text-accent hover:underline"
                    href={link(
                      project,
                      entry.kind === "tree" ? "tree" : "blob",
                      revision,
                      entry.path,
                    )}
                    prefetch={false}
                  >
                    {name}
                  </Link>
                )}
                <span className="ml-auto font-mono text-xs text-muted">
                  {entry.kind === "commit" ? entry.id.slice(0, 8) : entry.mode}
                </span>
                {validParts(entry.path.split("/")) && (
                  <button
                    type="button"
                    aria-label={"Last commit for " + entry.name}
                    className="text-xs font-medium text-accent hover:underline"
                    aria-expanded={details === entry.path}
                    onClick={() => {
                      setDetails(details === entry.path ? "" : entry.path);
                    }}
                  >
                    Last commit
                  </button>
                )}
                {details === entry.path && (
                  <div className="w-full">
                    <History browse={{ ...browse, path: entry.path }} latest />
                  </div>
                )}
              </li>
            );
          })}
        </ul>
      </Panel>
      <LoadMore list={list} />
      {readme && <FileView browse={{ ...browse, path: readme.path }} preview />}
      {/* After the README: languages load on their own and must not push it down. */}
      {home && <Languages project={project} />}
    </>
  );
}
