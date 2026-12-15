"use client";
import { useState } from "react";
import Link from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import {
  ChevronLeft,
  ChevronRight,
  Flag,
  GitMerge,
  MessageSquare,
  Plus,
  SearchX,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { UserAvatar } from "@/features/profile/avatar";
import { api, failure } from "@/lib/api/client";
import {
  Breadcrumbs,
  CountTabs,
  LabelChip,
  TimeAgo,
} from "@/features/issues/components";
import {
  commonTokens,
  FilterShell,
  type FilterToken,
} from "@/features/issues/filters";
import { LabelPicker } from "@/features/issues/pickers";
import {
  projectLink,
  SORTS,
  type Label,
  type Project,
} from "@/features/issues/model";
import {
  useActiveMilestones,
  useAssignable,
  useLabels,
  type Candidate,
} from "@/features/issues/queries";
import { mrKeys, useBranches, useMrStatistics } from "./api";
import { BranchName, DraftBadge, MrStateBadge } from "./components";
import {
  DEVELOPER,
  hasMrFilters,
  mrFilterQuery,
  mrFilterSearch,
  mrLink,
  mrListQuery,
  parseMrFilters,
  type MergeRequest,
  type MrFilters,
  type MrState,
} from "./model";

import { BotChip } from "@/features/ai/components";
const STATE_TABS: { value: MrState; label: string }[] = [
  { value: "opened", label: "Open" },
  { value: "merged", label: "Merged" },
  { value: "closed", label: "Closed" },
  { value: "all", label: "All" },
];

/** `/<project>/-/merge_requests`: tabs, filters, sort and keyset pages in the URL. */
export function MergeRequestList({ project }: { project: Project }) {
  const params = useSearchParams();
  const router = useRouter();
  const pathname = usePathname();
  const filters = parseMrFilters(new URLSearchParams(params.toString()));
  const [previous, setPrevious] = useState<string[]>([]);
  const go = (next: MrFilters, keepPages = false) => {
    if (!keepPages) setPrevious([]);
    router.push(pathname + mrFilterSearch(next), { scroll: false });
  };
  const query = mrListQuery(filters);
  const list = useQuery({
    queryKey: [...mrKeys.list(project.id), "list", query],
    placeholderData: keepPreviousData,
    queryFn: async () => {
      const { response, data, error } = await api.GET(
        "/api/v1/projects/{id}/merge_requests",
        { params: { path: { id: String(project.id) }, query } },
      );
      if (!response.ok || !data) throw failure(response, error);
      return { items: data, next: response.headers.get("X-Next-Cursor") };
    },
  });
  const statistics = useMrStatistics(project, mrFilterQuery(filters));
  const counts = statistics.data;
  const tabs = STATE_TABS.map((tab) => ({
    ...tab,
    count: counts?.[tab.value],
  }));
  const labels = useLabels({ kind: "project", item: project });
  const milestones = useActiveMilestones(project);
  const people = useAssignable(project);
  const branches = useBranches(project);
  const canCreate = project.access_level >= DEVELOPER && !project.archived;
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[{ label: "Merge requests" }]}
      />
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">
          Merge requests
        </h1>
        {canCreate && (
          <Button asChild>
            <Link href={projectLink(project, "merge_requests", "new")}>
              <Plus />
              New merge request
            </Link>
          </Button>
        )}
      </div>
      <div className="border-b border-line">
        <CountTabs
          label="Merge request state"
          tabs={tabs}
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
        choices={{
          labels: labels.data ?? [],
          milestones: (milestones.data ?? []).map((m) => m.title),
          people: people.data ?? [],
          branches: (branches.data ?? []).map((b) => b.name),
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
              aria-label="Merge requests"
              aria-busy={list.isPlaceholderData}
              className="divide-y divide-line"
            >
              {list.data.items.map((mr) => (
                <MrRow
                  key={mr.id}
                  project={project}
                  mr={mr}
                  showState={filters.state === "all"}
                />
              ))}
            </ul>
          </Panel>
          {(filters.cursor || list.data.next) && (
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
      ) : hasMrFilters(filters) ? (
        <Panel className="grid justify-items-center gap-3 py-12 text-center">
          <SearchX className="text-muted" size={32} aria-hidden />
          <h2 className="text-lg font-semibold">No results found</h2>
          <p className="text-muted">Edit your search and try again.</p>
          <Button
            variant="outline"
            onClick={() => {
              go({ state: filters.state, sort: filters.sort, labels: [] });
            }}
          >
            Clear filters
          </Button>
        </Panel>
      ) : (
        <Panel className="grid justify-items-center gap-3 py-14 text-center">
          <GitMerge className="text-accent" size={36} aria-hidden />
          <h2 className="text-lg font-semibold">
            {filters.state === "opened"
              ? "There are no open merge requests"
              : filters.state === "merged"
                ? "There are no merged merge requests"
                : filters.state === "closed"
                  ? "There are no closed merge requests"
                  : "Make a merge request to propose changes"}
          </h2>
          <p className="max-w-md text-muted">
            Merge requests are a place to propose changes you have made to a
            project and discuss them with others.
          </p>
          {canCreate && (
            <Button asChild>
              <Link href={projectLink(project, "merge_requests", "new")}>
                New merge request
              </Link>
            </Button>
          )}
        </Panel>
      )}
    </div>
  );
}

/** One merge request in a list; group lists show the full reference. */
export function MrRow({
  project,
  mr,
  showState,
  fullReference = false,
}: {
  project: { full_path: string };
  mr: MergeRequest;
  showState: boolean;
  fullReference?: boolean;
}) {
  const reviewers = mr.reviewers.map((r) => r.user);
  return (
    <li className="flex flex-col gap-2 p-4 sm:flex-row sm:items-start sm:gap-4">
      <div className="grid min-w-0 flex-1 gap-1.5">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          {mr.draft && <DraftBadge />}
          <Link
            href={mrLink(project, mr.iid)}
            className="min-w-0 font-semibold wrap-anywhere hover:text-accent hover:underline"
          >
            {mr.title}
          </Link>
        </div>
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted">
          <span>
            {fullReference ? mr.references.full : mr.references.short}
          </span>
          <span aria-hidden>·</span>
          <span>
            created <TimeAgo value={mr.created_at} /> by {mr.author.name}{" "}
            <BotChip user={mr.author} className="align-middle" />
          </span>
          <span className="inline-flex min-w-0 items-center gap-1">
            <span className="sr-only">Target branch:</span>
            <BranchName
              project={project}
              name={mr.target_branch}
              linked={false}
            />
          </span>
          {mr.milestone && (
            <span className="inline-flex items-center gap-1">
              <Flag size={13} aria-hidden />
              <span className="sr-only">Milestone:</span>
              {mr.milestone.title}
            </span>
          )}
          {mr.labels.length > 0 && (
            <ul aria-label="Labels" className="flex flex-wrap gap-1">
              {mr.labels.map((label) => (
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
          {showState && mr.state !== "opened" && (
            <MrStateBadge state={mr.state} />
          )}
          <Avatars people={mr.assignees} label="Assigned to" />
          <Avatars people={reviewers} label="Reviewers:" />
          <span className="inline-flex items-center gap-1" title="Comments">
            <MessageSquare size={14} aria-hidden />
            {mr.user_notes_count}
            <span className="sr-only">comments</span>
          </span>
        </div>
        <span>
          updated <TimeAgo value={mr.updated_at} />
        </span>
      </div>
    </li>
  );
}

function Avatars({
  people,
  label,
}: {
  people: MergeRequest["assignees"];
  label: string;
}) {
  if (!people.length) return null;
  const names = people.map((p) => p.name).join(", ");
  return (
    <span className="flex -space-x-1.5" title={label + " " + names}>
      {people.slice(0, 3).map((person) => (
        <UserAvatar
          key={person.id}
          user={person}
          size={22}
          className="ring-2 ring-panel"
        />
      ))}
      <span className="sr-only">
        {label} {names}
      </span>
    </span>
  );
}

type Choices = {
  labels: Label[];
  milestones: string[];
  people: Pick<Candidate, "username">[];
  branches: string[];
};
const PRESENCE: Record<string, string> = { None: "None", Any: "Any" };

/** The merge request filter bar (shares the issue list's shell and tokens). */
export function MrFilterBar({
  filters,
  onChange,
  choices,
}: {
  filters: MrFilters;
  onChange: (filters: MrFilters) => void;
  choices: Choices;
}) {
  const change = (next: Partial<MrFilters>) => {
    onChange({ ...filters, ...next, cursor: undefined });
  };
  const person = (value: string) => PRESENCE[value] ?? "@" + value;
  const tokens: FilterToken[] = commonTokens(filters, choices.labels, change);
  for (const [key, value] of [
    ["assignee", filters.assignee],
    ["reviewer", filters.reviewer],
  ] as const)
    if (value)
      tokens.push({
        key,
        text:
          (key === "assignee" ? "Assignee: " : "Reviewer: ") + person(value),
        label: person(value),
        clear: () => {
          change({ [key]: undefined });
        },
      });
  if (filters.draft !== undefined)
    tokens.push({
      key: "draft",
      text: "Draft: " + (filters.draft ? "Yes" : "No"),
      label: filters.draft ? "Yes" : "No",
      clear: () => {
        change({ draft: undefined });
      },
    });
  if (filters.target)
    tokens.push({
      key: "target branch",
      text: "Target branch: " + filters.target,
      label: <span className="font-mono">{filters.target}</span>,
      clear: () => {
        change({ target: undefined });
      },
    });
  return (
    <FilterShell
      noun="merge requests"
      search={filters.search}
      onSearch={(search) => {
        change({ search });
      }}
      sort={filters.sort}
      sorts={SORTS}
      onSort={(sort) => {
        change({ sort });
      }}
      tokens={tokens}
      filtered={hasMrFilters(filters)}
      onClearAll={() => {
        onChange({ state: filters.state, sort: filters.sort, labels: [] });
      }}
      panel={(close) => (
        <MrFilterPanel
          filters={filters}
          choices={choices}
          onApply={(next) => {
            close();
            change(next);
          }}
          onCancel={close}
        />
      )}
    />
  );
}

function MrFilterPanel({
  filters,
  choices,
  onApply,
  onCancel,
}: {
  filters: MrFilters;
  choices: Choices;
  onApply: (next: Partial<MrFilters>) => void;
  onCancel: () => void;
}) {
  const [author, setAuthor] = useState(filters.author ?? "");
  const [assignee, setAssignee] = useState(filters.assignee ?? "");
  const [reviewer, setReviewer] = useState(filters.reviewer ?? "");
  const presence = filters.labels.find((l) => l === "None" || l === "Any");
  const [labelMode, setLabelMode] = useState(presence ?? "");
  const [labels, setLabels] = useState(presence ? [] : filters.labels);
  const [milestone, setMilestone] = useState(filters.milestone ?? "");
  const [draft, setDraft] = useState(
    filters.draft === undefined ? "" : filters.draft ? "yes" : "no",
  );
  const [target, setTarget] = useState(filters.target ?? "");
  const people = (
    value: string,
    set: (value: string) => void,
    noun: string,
  ) => (
    <Select
      value={value}
      onChange={(event) => {
        set(event.target.value);
      }}
    >
      <option value="">Anyone or no one</option>
      <option value="Any">Any {noun}</option>
      <option value="None">No {noun}</option>
      {[
        ...new Set([
          ...choices.people.map((p) => p.username),
          ...(value && !PRESENCE[value] ? [value] : []),
        ]),
      ].map((username) => (
        <option key={username} value={username}>
          @{username}
        </option>
      ))}
    </Select>
  );
  return (
    <form
      aria-label="Filter merge requests"
      className="grid gap-4 rounded-xl border border-line bg-panel p-4 shadow-xs"
      onSubmit={(event) => {
        event.preventDefault();
        onApply({
          author: author.trim().replace(/^@/, "") || undefined,
          assignee: assignee || undefined,
          reviewer: reviewer || undefined,
          labels: labelMode ? [labelMode] : labels,
          milestone: milestone || undefined,
          draft: draft === "yes" ? true : draft === "no" ? false : undefined,
          target: target || undefined,
        });
      }}
    >
      <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
        <label className="grid gap-1.5">
          <span className="font-medium">Author</span>
          <Input
            value={author}
            placeholder="Username"
            autoComplete="off"
            spellCheck={false}
            maxLength={64}
            onChange={(event) => {
              setAuthor(event.target.value);
            }}
          />
        </label>
        <label className="grid gap-1.5">
          <span className="font-medium">Assignee</span>
          {people(assignee, setAssignee, "assignee")}
        </label>
        <label className="grid gap-1.5">
          <span className="font-medium">Reviewer</span>
          {people(reviewer, setReviewer, "reviewer")}
        </label>
        <label className="grid gap-1.5">
          <span className="font-medium">Milestone</span>
          <Select
            value={milestone}
            onChange={(event) => {
              setMilestone(event.target.value);
            }}
          >
            <option value="">Any or none</option>
            <option value="Any">Any milestone</option>
            <option value="None">No milestone</option>
            {choices.milestones.map((title) => (
              <option key={title} value={title}>
                {title}
              </option>
            ))}
          </Select>
        </label>
        <label className="grid gap-1.5">
          <span className="font-medium">Draft</span>
          <Select
            value={draft}
            onChange={(event) => {
              setDraft(event.target.value);
            }}
          >
            <option value="">Drafts and ready</option>
            <option value="yes">Drafts only</option>
            <option value="no">Ready only</option>
          </Select>
        </label>
        <label className="grid gap-1.5">
          <span className="font-medium">Target branch</span>
          <Select
            value={target}
            onChange={(event) => {
              setTarget(event.target.value);
            }}
          >
            <option value="">Any branch</option>
            {[
              ...new Set([...choices.branches, ...(target ? [target] : [])]),
            ].map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
          </Select>
        </label>
      </div>
      <div className="grid gap-2">
        <label className="grid gap-1.5 sm:max-w-sm">
          <span className="font-medium">Labels</span>
          <Select
            value={labelMode}
            onChange={(event) => {
              setLabelMode(event.target.value);
            }}
          >
            <option value="">With all the selected labels</option>
            <option value="Any">With any label</option>
            <option value="None">Without labels</option>
          </Select>
        </label>
        {!labelMode && (
          <div className="rounded-lg border border-line p-2 sm:max-w-md">
            <LabelPicker
              labels={choices.labels}
              selected={labels}
              onChange={setLabels}
              autoFocus={false}
            />
          </div>
        )}
      </div>
      <div className="flex flex-wrap gap-2">
        <Button type="submit">Apply filters</Button>
        <Button type="button" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </form>
  );
}
