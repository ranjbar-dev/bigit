"use client";
import { useEffect, useMemo, useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import Link from "next/link";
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
import { Field, Panel, Retry, Skeleton } from "@/features/shared/form";
import { LoadMore } from "@/features/shared/pages";
import { DownloadFile, FileView } from "./file";
import { History } from "./history";
import { useTree, useRefs } from "./pages";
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
          {Object.entries({
            HTTPS: "https://bigit.nshub.net/" + project.full_path + ".git",
            SSH: "git@bigit.nshub.net:" + project.full_path + ".git",
          }).map(([method, url]) => (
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
          ))}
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
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function SearchList({ browse, files }: { browse: Browse; files: boolean }) {
  const [query, setQuery] = useState("");
  const [tags, setTags] = useState(false);
  return (
    <>
      <Input
        aria-label={files ? "Search files" : "Search revisions"}
        value={query}
        onChange={(event) => {
          setQuery(event.target.value);
        }}
        autoComplete="off"
      />
      {files ? (
        <FileResults browse={browse} query={query} />
      ) : (
        <>
          <div className="flex gap-2">
            {["Branches", "Tags"].map((label, index) => (
              <Button
                key={label}
                aria-pressed={tags === !!index}
                variant={tags === !!index ? "default" : "outline"}
                onClick={() => {
                  setTags(!!index);
                }}
              >
                {label}
              </Button>
            ))}
          </div>
          <RefResults project={browse.project} tags={tags} query={query} />
        </>
      )}
    </>
  );
}
function RefResults({
  project,
  tags,
  query,
}: {
  project: Project;
  tags: boolean;
  query: string;
}) {
  const result = useRefs(project, tags);
  if (result.isPending) return <Skeleton />;
  if (result.error)
    return <Retry error={result.error} refetch={result.refetch} />;
  const refs = result.items.filter((ref) =>
    ref.name.toLowerCase().includes(query.toLowerCase()),
  );
  return (
    <div className="grid gap-1 overflow-auto">
      {refs.length ? (
        refs.map((ref) => (
          <Dialog.Close asChild key={ref.name}>
            <Link
              className="rounded-md p-2 text-left font-mono wrap-anywhere hover:bg-indigo-500/10"
              href={link(project, "tree", ref.name)}
            >
              {ref.name}
              {ref.default && (
                <span className="ml-2 font-sans text-xs text-muted">
                  Default
                </span>
              )}
            </Link>
          </Dialog.Close>
        ))
      ) : (
        <p>No matching revisions.</p>
      )}
      <LoadMore list={result} />
    </div>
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
  if (result.isPending) return <Skeleton />;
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

export function Picker({
  browse,
  files = false,
}: {
  browse: Browse;
  files?: boolean;
}) {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    if (!files) return;
    function onKey(e: KeyboardEvent) {
      if (
        e.key !== "t" ||
        e.ctrlKey ||
        e.metaKey ||
        e.altKey ||
        document.querySelector('[role="dialog"]') ||
        (e.target instanceof HTMLElement &&
          e.target.closest("input, textarea, select, [contenteditable]"))
      )
        return;
      e.preventDefault();
      setOpen(true);
    }
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("keydown", onKey);
    };
  }, [files]);
  return (
    <Dialog.Root open={open} onOpenChange={setOpen}>
      <Dialog.Trigger asChild>
        <Button
          variant="outline"
          className="max-w-full"
          aria-label={files ? "Find file" : "Switch revision"}
        >
          {files ? (
            <>
              <Search />
              Find file{" "}
              <kbd className="rounded border border-line px-1 text-xs">t</kbd>
            </>
          ) : (
            <>
              <GitBranch />
              <span className="max-w-48 truncate">{browse.revision}</span>
            </>
          )}
        </Button>
      </Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-[12dvh] left-1/2 z-50 flex max-h-[75dvh] w-[min(94vw,34rem)] -translate-x-1/2 flex-col gap-4 rounded-xl border border-line bg-panel p-5 shadow-xl">
          <div className="flex items-center justify-between">
            <Dialog.Title className="text-lg font-semibold">
              {files ? "Find file" : "Switch revision"}
            </Dialog.Title>
            <Dialog.Close aria-label="Close">
              <X />
            </Dialog.Close>
          </div>
          <Dialog.Description className="sr-only">
            {files ? "Search files by name or path" : "Select a branch or tag"}
          </Dialog.Description>
          <SearchList browse={browse} files={files} />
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
  if (list.isPending) return <Skeleton />;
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
      {home && <Languages project={project} />}
      {readme && <FileView browse={{ ...browse, path: readme.path }} preview />}
    </>
  );
}
