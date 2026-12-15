"use client";
import { useState, type ReactNode } from "react";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { ChevronLeft, ChevronRight, SearchX } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { api, failure, read, type Models } from "@/lib/api/client";
import { Breadcrumbs, CountTabs } from "@/features/issues/components";
import { FilterBar } from "@/features/issues/filters";
import { IssueRow } from "@/features/issues/list";
import {
  filterSearch,
  hasFilters,
  listQuery,
  parseFilters,
  readAll,
  referenceProject,
  type Group,
  type IssueFilters,
  type IssueState,
} from "@/features/issues/model";
import { keys, useLabels } from "@/features/issues/queries";
import { MrFilterBar, MrRow } from "@/features/merge_requests/list";
import {
  hasMrFilters,
  mrFilterSearch,
  mrListQuery,
  parseMrFilters,
  type MrFilters,
  type MrState,
} from "@/features/merge_requests/model";

const ISSUE_TABS: { value: IssueState; label: string }[] = [
  { value: "opened", label: "Open" },
  { value: "closed", label: "Closed" },
  { value: "all", label: "All" },
];
const MR_TABS: { value: MrState; label: string }[] = [
  { value: "opened", label: "Open" },
  { value: "merged", label: "Merged" },
  { value: "closed", label: "Closed" },
  { value: "all", label: "All" },
];

/** Active milestones and direct members of the group, for the filter choices. */
function useGroupChoices(group: Group) {
  const labels = useLabels({ kind: "group", item: group });
  const milestones = useQuery({
    queryKey: [...keys.milestones({ kind: "group", item: group }), "active"],
    queryFn: () =>
      readAll<Models["Milestone"]>((cursor) =>
        api.GET("/api/v1/groups/{id}/milestones", {
          params: {
            path: { id: String(group.id) },
            query: { state: "active", cursor, per_page: 100 },
          },
        }),
      ),
  });
  const people = useQuery({
    queryKey: ["members", "/api/v1/groups/{id}/members", group.id, "choices"],
    staleTime: 60000,
    queryFn: () =>
      read(
        api.GET("/api/v1/groups/{id}/members", {
          params: { path: { id: String(group.id) }, query: { per_page: 100 } },
        }),
      ),
  });
  return {
    labels: labels.data ?? [],
    milestones: (milestones.data ?? []).map((m) => m.title),
    people: (people.data ?? []).map((m) => ({ username: m.username })),
  };
}

/** Keyset pages in the URL; "Previous" walks back through the cursors seen. */
function usePager<F extends { cursor?: string }>(
  search: (filters: F) => string,
) {
  const router = useRouter();
  const pathname = usePathname();
  const [previous, setPrevious] = useState<string[]>([]);
  const go = (next: F, keepPages = false) => {
    if (!keepPages) setPrevious([]);
    router.push(pathname + search(next), { scroll: false });
  };
  const pager = (filters: F, next: string | null) =>
    (filters.cursor || next) && (
      <nav aria-label="Pagination" className="flex justify-center gap-2">
        <Button
          variant="outline"
          disabled={!filters.cursor}
          onClick={() => {
            const back = previous.at(-1);
            setPrevious(previous.slice(0, -1));
            go({ ...filters, cursor: back || undefined }, true);
          }}
        >
          <ChevronLeft />
          Previous
        </Button>
        <Button
          variant="outline"
          disabled={!next}
          onClick={() => {
            if (!next) return;
            setPrevious([...previous, filters.cursor ?? ""]);
            go({ ...filters, cursor: next }, true);
          }}
        >
          Next
          <ChevronRight />
        </Button>
      </nav>
    );
  return { go, pager, pathname };
}

function Empty({
  filtered,
  title,
  onClear,
}: {
  filtered: boolean;
  title: string;
  onClear: () => void;
}) {
  return (
    <Panel className="grid justify-items-center gap-3 py-12 text-center">
      <SearchX className="text-muted" size={32} aria-hidden />
      <h2 className="text-lg font-semibold">
        {filtered ? "No results found" : title}
      </h2>
      {filtered && (
        <>
          <p className="text-muted">Edit your search and try again.</p>
          <Button variant="outline" onClick={onClear}>
            Clear filters
          </Button>
        </>
      )}
    </Panel>
  );
}

function Page({
  group,
  title,
  description,
  children,
}: {
  group: Group;
  title: string;
  description: string;
  children: ReactNode;
}) {
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs path={group.full_path} trail={[{ label: title }]} />
      <div className="grid gap-1.5">
        <h1 className="text-2xl font-semibold tracking-tight">{title}</h1>
        <p className="text-muted">{description}</p>
      </div>
      {children}
    </div>
  );
}

/** `/<group>/-/issues`: issues of every project in the group and its subgroups. */
export function GroupIssueList({ group }: { group: Group }) {
  const params = useSearchParams();
  const filters = parseFilters(new URLSearchParams(params.toString()));
  const { go, pager, pathname } = usePager<IssueFilters>(filterSearch);
  const choices = useGroupChoices(group);
  const query = listQuery(filters);
  const list = useQuery({
    queryKey: ["group_issues", group.id, query],
    placeholderData: keepPreviousData,
    queryFn: async () => {
      const { response, data, error } = await api.GET(
        "/api/v1/groups/{id}/issues",
        { params: { path: { id: String(group.id) }, query } },
      );
      if (!response.ok || !data) throw failure(response, error);
      return { items: data, next: response.headers.get("X-Next-Cursor") };
    },
  });
  return (
    <Page
      group={group}
      title="Issues"
      description="Issues from all projects in this group and its subgroups that you can see."
    >
      <div className="border-b border-line">
        <CountTabs
          label="Issue state"
          tabs={ISSUE_TABS}
          current={filters.state}
          href={(state) =>
            pathname + filterSearch({ ...filters, state, cursor: undefined })
          }
        />
      </div>
      <FilterBar
        filters={filters}
        onChange={(next) => {
          go(next);
        }}
        choices={{
          labels: choices.labels,
          milestones: choices.milestones,
          people: choices.people.map((p) => p.username),
        }}
      />
      {list.isPending ? (
        <Loading variant="page" />
      ) : list.isError ? (
        <Retry error={list.error} refetch={list.refetch} />
      ) : list.data.items.length ? (
        <>
          <Panel className="p-0 sm:p-0">
            <ul
              aria-label="Issues"
              aria-busy={list.isPlaceholderData}
              className="divide-y divide-line"
            >
              {list.data.items.map((issue) => (
                <IssueRow
                  key={issue.id}
                  project={referenceProject(issue.references.full)}
                  issue={issue}
                  showState={filters.state === "all"}
                  fullReference
                />
              ))}
            </ul>
          </Panel>
          {pager(filters, list.data.next)}
        </>
      ) : (
        <Empty
          filtered={hasFilters(filters)}
          title={
            filters.state === "closed"
              ? "There are no closed issues"
              : "There are no open issues"
          }
          onClear={() => {
            go({ state: filters.state, sort: filters.sort, labels: [] });
          }}
        />
      )}
    </Page>
  );
}

/** `/<group>/-/merge_requests`: merge requests across the group and its subgroups. */
export function GroupMergeRequestList({ group }: { group: Group }) {
  const params = useSearchParams();
  const filters = parseMrFilters(new URLSearchParams(params.toString()));
  const { go, pager, pathname } = usePager<MrFilters>(mrFilterSearch);
  const choices = useGroupChoices(group);
  const query = mrListQuery(filters);
  const list = useQuery({
    queryKey: ["group_merge_requests", group.id, query],
    placeholderData: keepPreviousData,
    queryFn: async () => {
      const { response, data, error } = await api.GET(
        "/api/v1/groups/{id}/merge_requests",
        { params: { path: { id: String(group.id) }, query } },
      );
      if (!response.ok || !data) throw failure(response, error);
      return { items: data, next: response.headers.get("X-Next-Cursor") };
    },
  });
  return (
    <Page
      group={group}
      title="Merge requests"
      description="Merge requests from all projects in this group and its subgroups that you can see."
    >
      <div className="border-b border-line">
        <CountTabs
          label="Merge request state"
          tabs={MR_TABS}
          current={filters.state}
          href={(state) =>
            pathname + mrFilterSearch({ ...filters, state, cursor: undefined })
          }
        />
      </div>
      <MrFilterBar
        filters={filters}
        onChange={(next) => {
          go(next);
        }}
        choices={{ ...choices, branches: [] }}
      />
      {list.isPending ? (
        <Loading variant="page" />
      ) : list.isError ? (
        <Retry error={list.error} refetch={list.refetch} />
      ) : list.data.items.length ? (
        <>
          <Panel className="p-0 sm:p-0">
            <ul
              aria-label="Merge requests"
              aria-busy={list.isPlaceholderData}
              className="divide-y divide-line"
            >
              {list.data.items.map((mr) => (
                <MrRow
                  key={mr.id}
                  project={referenceProject(mr.references.full)}
                  mr={mr}
                  showState={filters.state === "all"}
                  fullReference
                />
              ))}
            </ul>
          </Panel>
          {pager(filters, list.data.next)}
        </>
      ) : (
        <Empty
          filtered={hasMrFilters(filters)}
          title={
            filters.state === "merged"
              ? "There are no merged merge requests"
              : filters.state === "closed"
                ? "There are no closed merge requests"
                : filters.state === "all"
                  ? "There are no merge requests"
                  : "There are no open merge requests"
          }
          onClear={() => {
            go({ state: filters.state, sort: filters.sort, labels: [] });
          }}
        />
      )}
    </Page>
  );
}
