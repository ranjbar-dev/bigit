"use client";
import { useState } from "react";
import Link from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import {
  CalendarDays,
  ChevronLeft,
  ChevronRight,
  CircleDot,
  EyeOff,
  MessageSquare,
  Milestone as Flag,
  ListChecks,
  Plus,
  SearchX,
  ThumbsUp,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { useFormat } from "@/features/shared/format";
import { Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { UserAvatar } from "@/features/profile/avatar";
import { api, ApiFailure } from "@/lib/api/client";
import {
  Breadcrumbs,
  CountTabs,
  LabelChip,
  StateBadge,
  TimeAgo,
} from "./components";
import { BulkEdit } from "./bulk";
import { FilterBar } from "./filters";
import {
  filterQuery,
  filterSearch,
  hasFilters,
  issueLink,
  listQuery,
  parseFilters,
  projectLink,
  REPORTER,
  type Issue,
  type IssueFilters,
  type IssueState,
  type Project,
} from "./model";
import {
  keys,
  useActiveMilestones,
  useAssignable,
  useLabels,
  useStatistics,
} from "./queries";

const today = () => new Date().toISOString().slice(0, 10);

/** `/<project>/-/issues`: tabs, filters, sorting and keyset pages, all in the URL. */
export function IssueList({ project }: { project: Project }) {
  const params = useSearchParams();
  const router = useRouter();
  const pathname = usePathname();
  const filters = parseFilters(new URLSearchParams(params.toString()));
  const [previous, setPrevious] = useState<string[]>([]);
  const [bulk, setBulk] = useState(false);
  const [selected, setSelected] = useState<number[]>([]);
  const canBulk = project.access_level >= REPORTER && !project.archived;
  const go = (next: IssueFilters, keepPages = false) => {
    if (!keepPages) setPrevious([]);
    router.push(pathname + filterSearch(next), { scroll: false });
  };
  const query = listQuery(filters);
  const list = useQuery({
    queryKey: [...keys.issues(project.id), "list", query],
    placeholderData: keepPreviousData,
    queryFn: async () => {
      const { response, data } = await api.GET("/api/v1/projects/{id}/issues", {
        params: { path: { id: String(project.id) }, query },
      });
      if (!response.ok || !data) throw new ApiFailure(response.status);
      return { items: data, next: response.headers.get("X-Next-Cursor") };
    },
  });
  const statistics = useStatistics(project, filterQuery(filters));
  const totals = useStatistics(project);
  const labels = useLabels({ kind: "project", item: project });
  const milestones = useActiveMilestones(project);
  const people = useAssignable(project);
  const counts = statistics.data;
  const tabs: { value: IssueState; label: string; count?: number }[] = [
    { value: "opened", label: "Open", count: counts?.opened },
    { value: "closed", label: "Closed", count: counts?.closed },
    { value: "all", label: "All", count: counts?.all },
  ];
  const empty = totals.data?.all === 0;
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs path={project.full_path} trail={[{ label: "Issues" }]} />
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">Issues</h1>
        <div className="flex flex-wrap gap-2">
          {canBulk && !empty && (
            <Button
              variant="outline"
              aria-pressed={bulk}
              onClick={() => {
                setBulk(!bulk);
                setSelected([]);
              }}
            >
              <ListChecks />
              {bulk ? "Cancel bulk edit" : "Bulk edit"}
            </Button>
          )}
          {!project.archived && (
            <Button asChild>
              <Link href={projectLink(project, "issues", "new")}>
                <Plus />
                New issue
              </Link>
            </Button>
          )}
        </div>
      </div>
      {empty ? (
        <Panel className="grid justify-items-center gap-3 py-14 text-center sm:py-16">
          <CircleDot className="text-accent" size={36} aria-hidden />
          <h2 className="text-lg font-semibold">
            Use issues to collaborate on ideas, solve problems, and plan work
          </h2>
          <p className="max-w-md text-muted">
            Track bugs, features and tasks. Labels, milestones and assignees
            help you organize them.
          </p>
          {!project.archived && (
            <Button asChild>
              <Link href={projectLink(project, "issues", "new")}>
                New issue
              </Link>
            </Button>
          )}
        </Panel>
      ) : (
        <>
          <div className="border-b border-line">
            <CountTabs
              label="Issue state"
              tabs={tabs}
              current={filters.state}
              href={(state) =>
                pathname +
                filterSearch({ ...filters, state, cursor: undefined })
              }
            />
          </div>
          <FilterBar
            filters={filters}
            onChange={(next) => {
              go(next);
            }}
            choices={{
              labels: labels.data ?? [],
              milestones: (milestones.data ?? []).map((m) => m.title),
              people: (people.data ?? []).map((p) => p.username),
            }}
          />
          {list.isPending ? (
            <Loading variant="page" />
          ) : list.isError ? (
            <Retry error={list.error} refetch={list.refetch} />
          ) : list.data.items.length ? (
            <>
              {bulk && (
                <BulkEdit
                  project={project}
                  selected={selected}
                  labels={labels.data ?? []}
                  milestones={milestones.data ?? []}
                  people={people.data ?? []}
                  onDone={() => {
                    setBulk(false);
                    setSelected([]);
                  }}
                />
              )}
              <Panel className="p-0 sm:p-0">
                {bulk && (
                  <label className="flex items-center gap-3 border-b border-line px-4 py-3 font-medium">
                    <input
                      type="checkbox"
                      className="size-4 accent-indigo-600"
                      checked={list.data.items.every((i) =>
                        selected.includes(i.iid),
                      )}
                      onChange={(event) => {
                        setSelected(
                          event.target.checked
                            ? list.data.items.map((i) => i.iid)
                            : [],
                        );
                      }}
                    />
                    Select all on this page
                  </label>
                )}
                <ul
                  aria-label="Issues"
                  aria-busy={list.isPlaceholderData}
                  className="divide-y divide-line"
                >
                  {list.data.items.map((issue) => (
                    <IssueRow
                      key={issue.id}
                      project={project}
                      issue={issue}
                      showState={filters.state === "all"}
                      select={
                        bulk
                          ? {
                              checked: selected.includes(issue.iid),
                              toggle: () => {
                                setSelected(
                                  selected.includes(issue.iid)
                                    ? selected.filter((i) => i !== issue.iid)
                                    : [...selected, issue.iid],
                                );
                              },
                            }
                          : undefined
                      }
                    />
                  ))}
                </ul>
              </Panel>
              {(filters.cursor || list.data.next) && (
                <nav
                  aria-label="Pagination"
                  className="flex justify-center gap-2"
                >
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
                    disabled={!list.data.next}
                    onClick={() => {
                      const next = list.data.next;
                      if (!next) return;
                      setPrevious([...previous, filters.cursor ?? ""]);
                      go({ ...filters, cursor: next }, true);
                    }}
                  >
                    Next
                    <ChevronRight />
                  </Button>
                </nav>
              )}
            </>
          ) : (
            <Panel className="grid justify-items-center gap-3 py-12 text-center">
              <SearchX className="text-muted" size={32} aria-hidden />
              <h2 className="text-lg font-semibold">
                {hasFilters(filters)
                  ? "No results found"
                  : filters.state === "closed"
                    ? "There are no closed issues"
                    : "There are no open issues"}
              </h2>
              {hasFilters(filters) && (
                <>
                  <p className="text-muted">Edit your search and try again.</p>
                  <Button
                    variant="outline"
                    onClick={() => {
                      go({
                        state: filters.state,
                        sort: filters.sort,
                        labels: [],
                      });
                    }}
                  >
                    Clear filters
                  </Button>
                </>
              )}
            </Panel>
          )}
        </>
      )}
    </div>
  );
}

/** One issue in a list; group lists show the full reference (`group/project#1`). */
export function IssueRow({
  project,
  issue,
  showState,
  select,
  fullReference = false,
}: {
  project: { full_path: string };
  issue: Issue;
  showState: boolean;
  select?: { checked: boolean; toggle: () => void };
  fullReference?: boolean;
}) {
  const format = useFormat();
  const overdue =
    issue.state === "opened" && !!issue.due_date && issue.due_date < today();
  return (
    <li className="flex flex-col gap-2 p-4 sm:flex-row sm:items-start sm:gap-4">
      {select && (
        <input
          type="checkbox"
          aria-label={"Select issue " + issue.references.short}
          checked={select.checked}
          onChange={select.toggle}
          className="mt-1 size-4 shrink-0 accent-indigo-600"
        />
      )}
      <div className="grid min-w-0 flex-1 gap-1.5">
        <div className="flex min-w-0 items-start gap-2">
          {issue.confidential && (
            <span
              title="Confidential"
              className="mt-1 text-amber-700 dark:text-amber-300"
            >
              <EyeOff size={15} aria-hidden />
              <span className="sr-only">Confidential</span>
            </span>
          )}
          <Link
            href={issueLink(project, issue.iid)}
            className="min-w-0 font-semibold wrap-anywhere hover:text-accent hover:underline"
          >
            {issue.title}
          </Link>
        </div>
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted">
          <span>
            {fullReference ? issue.references.full : issue.references.short}
          </span>
          <span aria-hidden>·</span>
          <span>
            created <TimeAgo value={issue.created_at} /> by {issue.author.name}
          </span>
          {issue.milestone && (
            <span className="inline-flex items-center gap-1">
              <Flag size={13} aria-hidden />
              <span className="sr-only">Milestone:</span>
              {issue.milestone.title}
            </span>
          )}
          {issue.due_date && (
            <span
              className={
                "inline-flex items-center gap-1 " +
                (overdue ? "font-medium text-red-700 dark:text-red-300" : "")
              }
            >
              <CalendarDays size={13} aria-hidden />
              <span className="sr-only">Due date:</span>
              {format.date(issue.due_date)}
              {overdue && " (past due)"}
            </span>
          )}
          {issue.labels.length > 0 && (
            <ul aria-label="Labels" className="flex flex-wrap gap-1">
              {issue.labels.map((label) => (
                <li key={label.id} className="min-w-0">
                  <LabelChip label={label} />
                </li>
              ))}
            </ul>
          )}
        </div>
      </div>
      <div className="flex shrink-0 flex-wrap items-center gap-3 text-xs text-muted sm:flex-col sm:items-end sm:gap-1.5">
        <div className="flex items-center gap-3">
          {showState && issue.state === "closed" && (
            <StateBadge state="closed" />
          )}
          {issue.assignees.length > 0 && (
            <span
              className="flex -space-x-1.5"
              title={issue.assignees.map((a) => a.name).join(", ")}
            >
              {issue.assignees.slice(0, 3).map((person) => (
                <UserAvatar
                  key={person.id}
                  user={person}
                  size={22}
                  className="ring-2 ring-panel"
                />
              ))}
              <span className="sr-only">
                Assigned to {issue.assignees.map((a) => a.name).join(", ")}
              </span>
            </span>
          )}
          {issue.upvotes > 0 && (
            <span className="inline-flex items-center gap-1" title="Upvotes">
              <ThumbsUp size={14} aria-hidden />
              {issue.upvotes}
              <span className="sr-only">upvotes</span>
            </span>
          )}
          <span className="inline-flex items-center gap-1" title="Comments">
            <MessageSquare size={14} aria-hidden />
            {issue.user_notes_count}
            <span className="sr-only">comments</span>
          </span>
        </div>
        <span>
          updated <TimeAgo value={issue.updated_at} />
        </span>
      </div>
    </li>
  );
}
