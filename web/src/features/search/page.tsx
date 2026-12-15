"use client";
import { UserAvatar, UserHandle } from "@/features/shared/avatar";
import { useEffect, useState } from "react";
import Link from "next/link";
import { useRouter, useSearchParams } from "next/navigation";
import { useQuery } from "@tanstack/react-query";
import {
  CircleDot,
  FileCode2,
  FolderGit2,
  GitMerge,
  Lock,
  Search,
  ServerCrash,
  X,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Alert, describeFailure, Panel, Section } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { TimeAgo } from "@/features/issues/components";
import { api, ApiFailure, read, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { usePageTitle } from "@/features/shared/title";
import { splitHighlights } from "./highlight";
import {
  CODE_FILTERS,
  lineChunks,
  MAX_PAGE,
  MAX_QUERY,
  parseSearch,
  PER_PAGE,
  resultLinks,
  SCOPES,
  searchHref,
  type SearchParams,
  type SearchResults,
} from "./model";

/** One code line with its matches as `<mark>` around text nodes (never HTML). */
export function HighlightedLine({
  text,
  highlights,
}: {
  text: string;
  highlights: number[][];
}) {
  return (
    <>
      {splitHighlights(text, highlights).map((segment, index) =>
        segment.match ? (
          <mark
            key={index}
            className="rounded-sm bg-amber-200 text-inherit dark:bg-amber-400/30"
          >
            {segment.text}
          </mark>
        ) : (
          segment.text
        ),
      )}
    </>
  );
}

function CodeResult({ blob }: { blob: Models["SearchBlob"] }) {
  return (
    <li className="overflow-hidden rounded-xl border border-line bg-panel">
      <div className="flex flex-wrap items-center gap-2 border-b border-line px-4 py-2.5">
        <FileCode2 aria-hidden size={16} className="shrink-0 text-muted" />
        <Link
          href={resultLinks.blob(blob)}
          className="min-w-0 font-mono text-sm wrap-anywhere text-accent hover:underline"
        >
          <span className="text-muted">{blob.project_path} / </span>
          {blob.path}
        </Link>
      </div>
      <div className="relative overflow-x-auto font-mono text-xs">
        {lineChunks(blob.lines).map((chunk, index) => (
          <ol
            key={index}
            className="border-t border-line first:border-t-0"
            aria-label={
              "Lines " +
              String(chunk[0].number) +
              " to " +
              String(chunk[chunk.length - 1].number)
            }
          >
            {chunk.map((line) => (
              <li key={line.number} className="flex min-w-max">
                <Link
                  href={resultLinks.blob(blob, line.number)}
                  className="sticky left-0 w-14 shrink-0 bg-zinc-50 px-2 py-0.5 text-right text-muted select-none hover:text-accent dark:bg-zinc-900"
                  aria-label={"Line " + String(line.number)}
                >
                  {line.number}
                </Link>
                <code className="px-3 py-0.5 whitespace-pre">
                  <HighlightedLine
                    text={line.text}
                    highlights={line.highlights}
                  />
                </code>
              </li>
            ))}
          </ol>
        ))}
      </div>
    </li>
  );
}

function State({ state }: { state: string }) {
  return (
    <span className="inline-flex h-5 items-center rounded-full border border-line px-2 text-xs capitalize">
      {state}
    </span>
  );
}

function Results({ data }: { data: SearchResults }) {
  switch (data.scope) {
    case "projects":
      return (
        <ul
          className="divide-y divide-line rounded-xl border border-line bg-panel"
          aria-label="Projects"
        >
          {data.projects.map((project) => (
            <li key={project.id} className="flex items-start gap-3 p-4">
              <FolderGit2
                aria-hidden
                size={18}
                className="mt-0.5 shrink-0 text-muted"
              />
              <div className="grid min-w-0 flex-1 gap-0.5">
                <Link
                  href={resultLinks.project(project)}
                  className="font-semibold wrap-anywhere text-accent hover:underline"
                >
                  {project.path_with_namespace}
                </Link>
                {project.description && (
                  <p className="text-sm text-muted wrap-anywhere">
                    {project.description}
                  </p>
                )}
              </div>
              {project.archived && <State state="archived" />}
              <span className="inline-flex items-center gap-1 text-xs text-muted capitalize">
                {project.visibility === "private" && (
                  <Lock aria-hidden size={12} />
                )}
                {project.visibility}
              </span>
            </li>
          ))}
        </ul>
      );
    case "issues":
      return (
        <ul
          className="divide-y divide-line rounded-xl border border-line bg-panel"
          aria-label="Issues"
        >
          {data.issues.map((issue) => (
            <li key={issue.id} className="flex items-start gap-3 p-4">
              <CircleDot
                aria-hidden
                size={18}
                className="mt-0.5 shrink-0 text-muted"
              />
              <div className="grid min-w-0 flex-1 gap-0.5">
                <Link
                  href={resultLinks.issue(issue)}
                  className="font-semibold wrap-anywhere text-accent hover:underline"
                >
                  {issue.title}
                </Link>
                <span className="text-xs text-muted">
                  {issue.project_path}#{issue.iid} · opened{" "}
                  <TimeAgo value={issue.created_at} /> by{" "}
                  <UserHandle user={issue.author} />
                  {issue.confidential && " · Confidential"}
                </span>
              </div>
              <State state={issue.state} />
            </li>
          ))}
        </ul>
      );
    case "merge_requests":
      return (
        <ul
          className="divide-y divide-line rounded-xl border border-line bg-panel"
          aria-label="Merge requests"
        >
          {data.merge_requests.map((mr) => (
            <li key={mr.id} className="flex items-start gap-3 p-4">
              <GitMerge
                aria-hidden
                size={18}
                className="mt-0.5 shrink-0 text-muted"
              />
              <div className="grid min-w-0 flex-1 gap-0.5">
                <Link
                  href={resultLinks.mergeRequest(mr)}
                  className="font-semibold wrap-anywhere text-accent hover:underline"
                >
                  {mr.draft && <span className="text-muted">Draft: </span>}
                  {mr.title}
                </Link>
                <span className="text-xs text-muted wrap-anywhere">
                  {mr.project_path}!{mr.iid} ·{" "}
                  <span className="font-mono">{mr.source_branch}</span> →{" "}
                  <span className="font-mono">{mr.target_branch}</span> · opened{" "}
                  <TimeAgo value={mr.created_at} /> by{" "}
                  <UserHandle user={mr.author} />
                </span>
              </div>
              <State state={mr.state} />
            </li>
          ))}
        </ul>
      );
    case "users":
      return (
        <ul
          className="divide-y divide-line rounded-xl border border-line bg-panel"
          aria-label="Users"
        >
          {data.users.map((user) => (
            <li key={user.id} className="flex items-center gap-3 p-4">
              <UserAvatar user={user} size={32} />
              <div className="grid min-w-0 gap-0.5">
                <span className="font-semibold wrap-anywhere">{user.name}</span>
                <span className="text-xs text-muted">@{user.username}</span>
              </div>
            </li>
          ))}
        </ul>
      );
    default:
      return (
        <ul className="grid gap-4" aria-label="Code">
          {data.blobs.map((blob) => (
            <CodeResult
              key={String(blob.project_id) + ":" + blob.path}
              blob={blob}
            />
          ))}
        </ul>
      );
  }
}

const count = (data: SearchResults) =>
  data.scope === "projects"
    ? data.projects.length
    : data.scope === "issues"
      ? data.issues.length
      : data.scope === "merge_requests"
        ? data.merge_requests.length
        : data.scope === "users"
          ? data.users.length
          : data.blobs.length;

function CodeFilterHints() {
  return (
    <details className="rounded-lg border border-line px-4 py-3 text-sm">
      <summary className="cursor-pointer font-medium">
        Code search filters
      </summary>
      <dl className="mt-3 grid gap-2">
        {CODE_FILTERS.map(([name, example, help]) => (
          <div
            key={name}
            className="grid gap-x-4 sm:grid-cols-[10rem_minmax(0,1fr)]"
          >
            <dt>
              <code className="font-mono">{example}</code>
            </dt>
            <dd className="text-muted">{help}</dd>
          </div>
        ))}
      </dl>
      <p className="mt-3 text-xs text-muted">
        Words match whole identifiers, including the parts of camelCase and
        snake_case names. Use “quotes” for a phrase. Wildcards and regular
        expressions are not supported.
      </p>
    </details>
  );
}

/** `/search?search=…&scope=…` (GitLab's global search page). */
export function SearchPage() {
  const params = parseSearch(useSearchParams());
  const router = useRouter();
  const hydrated = useHydrated();
  const [text, setText] = useState(params.search);
  useEffect(() => {
    setText(params.search);
  }, [params.search]);
  const query = params.search.trim();
  usePageTitle(query, "Search");
  const results = useQuery<SearchResults>({
    queryKey: ["search", params],
    enabled: query.length > 0,
    // Paging or a new term keeps the results of the same scope on screen
    // until the new ones arrive (another scope renders differently).
    placeholderData: (previous, previousQuery) =>
      (previousQuery?.queryKey[1] as typeof params | undefined)?.scope ===
      params.scope
        ? previous
        : undefined,
    staleTime: 30000,
    queryFn: ({ signal }) =>
      read(
        api.GET("/api/v1/search", {
          params: {
            query: {
              search: query,
              scope: params.scope,
              project_id: params.project_id,
              group_id: params.group_id,
              page: params.page,
              per_page: PER_PAGE,
            },
          },
          signal,
        }),
      ),
  });
  const go = (next: Partial<SearchParams>) => {
    router.push(searchHref({ ...params, page: 1, ...next }));
  };
  const target = params.project_id ?? params.group_id;
  const failure = results.error;
  return (
    <Section title="Search">
      <form
        method="post"
        role="search"
        aria-label="Search BiGit"
        className="flex flex-wrap gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          if (text.trim()) go({ search: text.trim() });
        }}
      >
        <Input
          type="search"
          name="search"
          aria-label="Search for"
          value={text}
          maxLength={MAX_QUERY}
          placeholder={
            params.scope === "blobs"
              ? "Search code, e.g. parseConfig path:src"
              : "Search BiGit"
          }
          className="max-w-2xl flex-1 basis-64"
          onChange={(event) => {
            setText(event.target.value);
          }}
        />
        <Button type="submit" disabled={!hydrated}>
          <Search />
          Search
        </Button>
      </form>
      {target && (
        <p className="flex flex-wrap items-center gap-2 text-sm">
          <span className="inline-flex items-center gap-1 rounded-full border border-line px-3 py-1">
            {params.project_id ? "Project" : "Group"}:{" "}
            <strong className="wrap-anywhere">{target}</strong>
            <Link
              href={searchHref({ search: params.search, scope: params.scope })}
              className="ml-1 rounded-full p-0.5 hover:bg-zinc-100 dark:hover:bg-zinc-800"
              aria-label="Search all of BiGit instead"
              title="Search all of BiGit"
            >
              <X aria-hidden size={14} />
            </Link>
          </span>
        </p>
      )}
      <nav
        aria-label="Search scopes"
        className="-mb-2 overflow-x-auto border-b border-line"
      >
        <ul className="flex min-w-max gap-1">
          {SCOPES.map(([value, label]) => {
            const current = value === params.scope;
            return (
              <li key={value}>
                <Link
                  href={searchHref({ ...params, scope: value, page: 1 })}
                  aria-current={current ? "page" : undefined}
                  className={cn(
                    "inline-flex h-10 items-center border-b-2 px-3 font-medium",
                    current
                      ? "border-indigo-600 text-accent"
                      : "border-transparent text-muted hover:text-zinc-950 dark:hover:text-zinc-50",
                  )}
                >
                  {label}
                </Link>
              </li>
            );
          })}
        </ul>
      </nav>
      {params.scope === "blobs" && <CodeFilterHints />}
      {!query ? (
        <Panel className="grid justify-items-center gap-2 py-12 text-center text-muted">
          <Search aria-hidden size={32} className="text-accent" />
          <p>
            Enter a search term to find projects, code, issues, merge requests
            and users.
          </p>
        </Panel>
      ) : results.isPending ? (
        <Loading variant="page" />
      ) : failure ? (
        failure instanceof ApiFailure && failure.status === 503 ? (
          <Panel className="grid justify-items-center gap-2 py-12 text-center">
            <ServerCrash aria-hidden size={32} className="text-muted" />
            <h2 className="text-lg font-semibold">
              Search is temporarily unavailable
            </h2>
            <p className="max-w-md text-muted">
              The search index is not ready. Try again in a few minutes.
            </p>
            <Button
              variant="outline"
              onClick={() => {
                void results.refetch();
              }}
            >
              Try again
            </Button>
          </Panel>
        ) : failure instanceof ApiFailure && failure.status === 400 ? (
          <Alert>
            {failure.detail ??
              "This search can’t be run. Use at most 256 characters and 32 terms, without wildcards or regular expressions."}
          </Alert>
        ) : failure instanceof ApiFailure && failure.status === 404 ? (
          <Alert>
            The project or group to search in doesn’t exist or you don’t have
            access to it.
          </Alert>
        ) : (
          <div className="grid justify-items-start gap-3">
            <Alert>{describeFailure(failure)}</Alert>
            <Button
              variant="outline"
              onClick={() => {
                void results.refetch();
              }}
            >
              Try again
            </Button>
          </div>
        )
      ) : count(results.data) ? (
        <div className="grid gap-4" aria-busy={results.isPlaceholderData}>
          <p className="text-sm text-muted" role="status">
            Showing results {(params.page - 1) * PER_PAGE + 1}–
            {(params.page - 1) * PER_PAGE + count(results.data)} for{" "}
            <strong className="text-zinc-950 dark:text-zinc-50">{query}</strong>
          </p>
          <Results data={results.data} />
          {(params.page > 1 || results.data.next_page) && (
            <nav
              aria-label="Pagination"
              className="flex items-center justify-center gap-2"
            >
              {params.page > 1 ? (
                <Button variant="outline" asChild>
                  <Link href={searchHref({ ...params, page: params.page - 1 })}>
                    Previous
                  </Link>
                </Button>
              ) : (
                <Button variant="outline" disabled>
                  Previous
                </Button>
              )}
              <span className="px-2 text-sm text-muted">
                Page {params.page}
              </span>
              {results.data.next_page && params.page < MAX_PAGE ? (
                <Button variant="outline" asChild>
                  <Link
                    href={searchHref({
                      ...params,
                      page: results.data.next_page,
                    })}
                  >
                    Next
                  </Link>
                </Button>
              ) : (
                <Button variant="outline" disabled>
                  Next
                </Button>
              )}
            </nav>
          )}
        </div>
      ) : (
        <Panel className="grid justify-items-center gap-2 py-12 text-center">
          <Search aria-hidden size={32} className="text-muted" />
          <h2 className="text-lg font-semibold">
            We couldn’t find any{" "}
            {SCOPES.find(
              ([value]) => value === params.scope,
            )?.[1].toLowerCase()}{" "}
            matching <span className="wrap-anywhere">“{query}”</span>
          </h2>
          {params.page > 1 && (
            <Link
              href={searchHref({ ...params, page: 1 })}
              className="text-accent hover:underline"
            >
              Back to the first page
            </Link>
          )}
        </Panel>
      )}
    </Section>
  );
}
