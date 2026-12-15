"use client";
import { useState } from "react";
import Link from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  CalendarDays,
  Milestone as Flag,
  Pencil,
  Plus,
  Search,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { MarkdownEditor } from "@/features/markdown/editor";
import { markdownTooLong } from "@/features/markdown/format";
import { RenderedMarkdown } from "@/features/markdown/rendered";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { Alert, describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useFormat } from "@/features/shared/format";
import { LoadMore, usePages } from "@/features/shared/pages";
import { api, ApiFailure, complete, read } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { Breadcrumbs, CountTabs, NotFound, StateBadge } from "./components";
import {
  filterSearch,
  isNotFound,
  issueLink,
  referenceProject,
  parseFilters,
  projectLink,
  REPORTER,
  type Milestone,
} from "./model";
import { keys, type Owner } from "./queries";

const DATE = /^(\d{4}-\d{2}-\d{2})?$/;
const milestoneSchema = z
  .object({
    title: z
      .string()
      .trim()
      .min(1, "A title is required.")
      .max(255, "Titles can have at most 255 characters."),
    start_date: z.string().regex(DATE, "Enter a valid start date."),
    due_date: z.string().regex(DATE, "Enter a valid due date."),
    description: z
      .string()
      .refine((text) => !markdownTooLong(text), "The description is too long."),
  })
  .refine(
    (m) => !m.start_date || !m.due_date || m.start_date <= m.due_date,
    "The start date must be on or before the due date.",
  );

const base = (owner: Owner) => "/" + owner.item.full_path + "/-/milestones";
const writable = (owner: Owner) =>
  owner.item.access_level >= REPORTER &&
  !("archived" in owner.item && owner.item.archived);

function milestoneFailure(error: unknown) {
  if (error instanceof ApiFailure && error.status === 409)
    return "A milestone with this title already exists.";
  if (error instanceof ApiFailure && error.status === 400)
    return "Check the title and dates: the start date must be on or before the due date.";
  return describeFailure(error);
}

/** Progress from the issue counts the API returns for this viewer. */
export function Progress({ milestone }: { milestone: Milestone }) {
  const total = milestone.open_issues_count + milestone.closed_issues_count;
  const percent = total
    ? Math.round((milestone.closed_issues_count / total) * 100)
    : 0;
  return (
    <div className="grid gap-1.5">
      <div
        role="progressbar"
        aria-label={"Progress of " + milestone.title}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent}
        className="h-2 overflow-hidden rounded-full bg-zinc-200 dark:bg-zinc-800"
      >
        <div
          className="h-full rounded-full bg-emerald-600 dark:bg-emerald-500"
          style={{ width: String(percent) + "%" }}
        />
      </div>
      <p className="text-xs text-muted">
        <strong className="text-zinc-950 dark:text-zinc-50">{percent}%</strong>{" "}
        complete · {milestone.open_issues_count} open ·{" "}
        {milestone.closed_issues_count} closed
      </p>
    </div>
  );
}

function Dates({ milestone }: { milestone: Milestone }) {
  const format = useFormat();
  if (!milestone.start_date && !milestone.due_date)
    return <span className="text-muted">No dates</span>;
  return (
    <span className="inline-flex flex-wrap items-center gap-1.5">
      <CalendarDays size={14} aria-hidden className="text-muted" />
      {milestone.start_date
        ? format.date(milestone.start_date)
        : "No start date"}
      {" – "}
      {milestone.due_date ? format.date(milestone.due_date) : "No due date"}
      {milestone.expired && milestone.state === "active" && (
        <span className="rounded-full bg-red-100 px-2 text-xs font-semibold text-red-800 dark:bg-red-400/15 dark:text-red-300">
          Expired
        </span>
      )}
    </span>
  );
}

function MilestoneState({ state }: { state: string }) {
  return <StateBadge state={state === "active" ? "opened" : "closed"} />;
}

/** `/-/milestones`: Open / Closed / All, with search, kept in the URL. */
export function MilestonesPage({ owner }: { owner: Owner }) {
  const params = useSearchParams();
  const router = useRouter();
  const pathname = usePathname();
  const raw = params.get("state");
  const state = raw === "closed" || raw === "all" ? raw : "active";
  const search = params.get("search_title")?.slice(0, 255) ?? "";
  const [text, setText] = useState(search);
  const query = {
    state: state === "all" ? undefined : state,
    search: search || undefined,
    include_ancestors: owner.kind === "project" ? true : undefined,
  };
  const list = usePages<Milestone>(
    [...keys.milestones(owner), "list", query],
    (page) => {
      const options = {
        params: {
          path: { id: String(owner.item.id) },
          query: { ...query, ...page },
        },
      };
      return owner.kind === "project"
        ? api.GET("/api/v1/projects/{id}/milestones", options)
        : api.GET("/api/v1/groups/{id}/milestones", options);
    },
  );
  const href = (next: string, title = search) => {
    const out = new URLSearchParams();
    if (next !== "active") out.set("state", next);
    if (title) out.set("search_title", title);
    const value = out.toString();
    return pathname + (value ? "?" + value : "");
  };
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={owner.item.full_path}
        trail={[{ label: "Milestones" }]}
      />
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">Milestones</h1>
        {writable(owner) && (
          <Button asChild>
            <Link href={base(owner) + "/new"}>
              <Plus />
              New milestone
            </Link>
          </Button>
        )}
      </div>
      <div className="flex flex-wrap items-end justify-between gap-3 border-b border-line">
        <CountTabs
          label="Milestone state"
          current={state}
          href={(value) => href(value)}
          tabs={[
            { value: "active", label: "Open" },
            { value: "closed", label: "Closed" },
            { value: "all", label: "All" },
          ]}
        />
        <form
          role="search"
          aria-label="Milestones"
          className="relative mb-2 w-full sm:w-72"
          onSubmit={(event) => {
            event.preventDefault();
            router.push(href(state, text.trim()));
          }}
        >
          <Search
            size={16}
            aria-hidden
            className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted"
          />
          <Input
            type="search"
            aria-label="Search milestones"
            placeholder="Search by title"
            value={text}
            maxLength={255}
            onChange={(event) => {
              setText(event.target.value);
            }}
            className="pl-9"
          />
        </form>
      </div>
      {list.isPending ? (
        <Loading />
      ) : list.isError ? (
        <Retry error={list.error} refetch={list.refetch} />
      ) : list.items.length ? (
        <>
          <Panel className="p-0 sm:p-0">
            <ul aria-label="Milestones" className="divide-y divide-line">
              {list.items.map((milestone) => {
                const inherited =
                  owner.kind === "project" &&
                  milestone.project_id !== owner.item.id;
                return (
                  <li
                    key={milestone.id}
                    className="grid gap-3 p-4 sm:grid-cols-[minmax(0,1fr)_minmax(12rem,18rem)] sm:items-center sm:gap-6"
                  >
                    <div className="grid min-w-0 gap-1">
                      <div className="flex min-w-0 flex-wrap items-center gap-2">
                        {inherited ? (
                          <span className="font-semibold wrap-anywhere">
                            {milestone.title}
                          </span>
                        ) : (
                          <Link
                            href={base(owner) + "/" + String(milestone.id)}
                            className="font-semibold wrap-anywhere hover:text-accent hover:underline"
                          >
                            {milestone.title}
                          </Link>
                        )}
                        {state === "all" && (
                          <MilestoneState state={milestone.state} />
                        )}
                        {inherited && (
                          <span className="rounded-full border border-line px-2 text-xs text-muted">
                            Group milestone
                          </span>
                        )}
                      </div>
                      <div className="text-xs text-muted">
                        <Dates milestone={milestone} />
                      </div>
                    </div>
                    <div className="grid gap-1">
                      <Progress milestone={milestone} />
                      {owner.kind === "project" && (
                        <Link
                          className="text-xs text-accent hover:underline"
                          href={
                            projectLink(owner.item, "issues") +
                            filterSearch({
                              ...parseFilters(new URLSearchParams()),
                              state: "all",
                              milestone: milestone.title,
                            })
                          }
                        >
                          View issues
                        </Link>
                      )}
                    </div>
                  </li>
                );
              })}
            </ul>
          </Panel>
          <LoadMore list={list} />
        </>
      ) : (
        <Panel className="grid justify-items-center gap-3 py-14 text-center">
          <Flag className="text-accent" size={36} aria-hidden />
          <h2 className="text-lg font-semibold">
            {search
              ? "No milestones match your search"
              : state === "closed"
                ? "No closed milestones"
                : "Use milestones to track issues over a fixed period of time"}
          </h2>
          {!search && state !== "closed" && (
            <p className="max-w-md text-muted">
              Milestones group issues toward a goal, such as a release, and show
              the progress made.
            </p>
          )}
          {writable(owner) && !search && (
            <Button asChild>
              <Link href={base(owner) + "/new"}>New milestone</Link>
            </Button>
          )}
        </Panel>
      )}
    </div>
  );
}

function useMilestone(owner: Owner, id: number) {
  return useQuery({
    enabled: id > 0,
    queryKey: [...keys.milestones(owner), "one", id],
    queryFn: () => {
      const params = { path: { id: String(owner.item.id), milestone_id: id } };
      return read(
        owner.kind === "project"
          ? api.GET("/api/v1/projects/{id}/milestones/{milestone_id}", {
              params,
            })
          : api.GET("/api/v1/groups/{id}/milestones/{milestone_id}", {
              params,
            }),
      );
    },
  });
}

/** `/-/milestones/new` and `/-/milestones/<id>/edit`. */
export function MilestoneEditor({ owner, id }: { owner: Owner; id?: number }) {
  const existing = useMilestone(owner, id ?? 0);
  const trail = [
    { label: "Milestones", href: base(owner) },
    ...(id
      ? [
          {
            label: existing.data?.title ?? "#" + String(id),
            href: base(owner) + "/" + String(id),
          },
          { label: "Edit" },
        ]
      : [{ label: "New" }]),
  ];
  const head = (
    <Breadcrumbs
      path={owner.item.full_path}
      trail={trail}
      title={
        id
          ? ["Edit milestone", existing.data?.title, "Milestones"].filter(
              (part): part is string => Boolean(part),
            )
          : ["New milestone", "Milestones"]
      }
    />
  );
  if (!writable(owner))
    return (
      <div className="grid gap-5">
        {head}
        <NotFound
          what="page"
          back={{ href: base(owner), label: "Back to milestones" }}
        />
      </div>
    );
  if (id && existing.isPending)
    return (
      <div className="grid gap-5">
        {head}
        <Loading />
      </div>
    );
  if (id && existing.isError)
    return (
      <div className="grid gap-5">
        {head}
        {isNotFound(existing.error) ? (
          <NotFound
            what="milestone"
            back={{ href: base(owner), label: "Back to milestones" }}
          />
        ) : (
          <Retry error={existing.error} refetch={existing.refetch} />
        )}
      </div>
    );
  return (
    <div className="grid min-w-0 gap-5">
      {head}
      <h1 className="text-2xl font-semibold tracking-tight">
        {id ? "Edit milestone" : "New milestone"}
      </h1>
      <MilestoneForm owner={owner} milestone={id ? existing.data : undefined} />
    </div>
  );
}

function MilestoneForm({
  owner,
  milestone,
}: {
  owner: Owner;
  milestone?: Milestone;
}) {
  const router = useRouter();
  const client = useQueryClient();
  const [title, setTitle] = useState(milestone?.title ?? "");
  const [start, setStart] = useState(milestone?.start_date ?? "");
  const [due, setDue] = useState(milestone?.due_date ?? "");
  const [description, setDescription] = useState(milestone?.description ?? "");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  useUnsavedChanges(
    !saving &&
      (title !== (milestone?.title ?? "") ||
        description !== (milestone?.description ?? "")),
  );
  async function save() {
    const parsed = milestoneSchema.safeParse({
      title,
      start_date: start,
      due_date: due,
      description,
    });
    if (!parsed.success) {
      setError(parsed.error.issues[0]?.message ?? "Check your entries.");
      return;
    }
    setError("");
    setSaving(true);
    const path = { id: String(owner.item.id) };
    try {
      let saved: Milestone;
      if (milestone) {
        const params = { path: { ...path, milestone_id: milestone.id } };
        const body = parsed.data;
        saved = await read(
          owner.kind === "project"
            ? api.PATCH("/api/v1/projects/{id}/milestones/{milestone_id}", {
                params,
                body,
              })
            : api.PATCH("/api/v1/groups/{id}/milestones/{milestone_id}", {
                params,
                body,
              }),
        );
      } else {
        const body = {
          title: parsed.data.title,
          description: parsed.data.description || undefined,
          start_date: parsed.data.start_date || undefined,
          due_date: parsed.data.due_date || undefined,
        };
        saved = await read(
          owner.kind === "project"
            ? api.POST("/api/v1/projects/{id}/milestones", {
                params: { path },
                body,
              })
            : api.POST("/api/v1/groups/{id}/milestones", {
                params: { path },
                body,
              }),
        );
      }
      await client.invalidateQueries({ queryKey: keys.milestones(owner) });
      router.push(base(owner) + "/" + String(saved.id));
    } catch (failure) {
      setSaving(false);
      setError(milestoneFailure(failure));
    }
  }
  return (
    <Panel className="max-w-3xl">
      <form
        aria-label={milestone ? "Edit milestone" : "New milestone"}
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
              autoFocus
              onChange={(event) => {
                setTitle(event.target.value);
              }}
            />
          </label>
          <div className="grid gap-5 sm:grid-cols-2">
            <label className="grid gap-1.5">
              <span className="font-medium">Start date</span>
              <Input
                type="date"
                value={start}
                onChange={(event) => {
                  setStart(event.target.value);
                }}
              />
            </label>
            <label className="grid gap-1.5">
              <span className="font-medium">Due date</span>
              <Input
                type="date"
                value={due}
                onChange={(event) => {
                  setDue(event.target.value);
                }}
              />
            </label>
          </div>
          <MarkdownEditor
            label="Description"
            value={description}
            onChange={setDescription}
            placeholder="Write a description…"
            onSubmit={() => {
              if (!saving) void save();
            }}
          />
          {error && <Alert>{error}</Alert>}
          <div className="flex flex-wrap gap-2">
            <Button type="submit">
              {saving
                ? "Saving…"
                : milestone
                  ? "Save changes"
                  : "Create milestone"}
            </Button>
            <Button asChild variant="ghost">
              <Link
                href={
                  milestone
                    ? base(owner) + "/" + String(milestone.id)
                    : base(owner)
                }
              >
                Cancel
              </Link>
            </Button>
          </div>
        </fieldset>
      </form>
    </Panel>
  );
}

/** `/-/milestones/<id>`: dates, progress, description and (for projects) issues. */
export function MilestoneDetail({ owner, id }: { owner: Owner; id: number }) {
  const milestone = useMilestone(owner, id);
  const router = useRouter();
  const client = useQueryClient();
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const trail = [
    { label: "Milestones", href: base(owner) },
    { label: milestone.data?.title ?? "#" + String(id) },
  ];
  const head = <Breadcrumbs path={owner.item.full_path} trail={trail} />;
  if (milestone.isPending)
    return (
      <div className="grid gap-5">
        {head}
        <Loading />
      </div>
    );
  if (milestone.isError)
    return (
      <div className="grid gap-5">
        {head}
        {isNotFound(milestone.error) ? (
          <NotFound
            what="milestone"
            back={{ href: base(owner), label: "Back to milestones" }}
          />
        ) : (
          <Retry error={milestone.error} refetch={milestone.refetch} />
        )}
      </div>
    );
  const item = milestone.data;
  const params = { path: { id: String(owner.item.id), milestone_id: item.id } };
  async function run(action: "close" | "activate" | "delete") {
    setBusy(true);
    try {
      if (action === "delete") {
        await complete(
          owner.kind === "project"
            ? api.DELETE("/api/v1/projects/{id}/milestones/{milestone_id}", {
                params,
              })
            : api.DELETE("/api/v1/groups/{id}/milestones/{milestone_id}", {
                params,
              }),
        );
        await client.invalidateQueries({ queryKey: keys.milestones(owner) });
        toast.success("Milestone deleted");
        router.push(base(owner));
        return;
      }
      const body = { state_event: action };
      const saved = await read(
        owner.kind === "project"
          ? api.PATCH("/api/v1/projects/{id}/milestones/{milestone_id}", {
              params,
              body,
            })
          : api.PATCH("/api/v1/groups/{id}/milestones/{milestone_id}", {
              params,
              body,
            }),
      );
      client.setQueryData([...keys.milestones(owner), "one", id], saved);
      await client.invalidateQueries({ queryKey: keys.milestones(owner) });
      toast.success(
        action === "close" ? "Milestone closed" : "Milestone reopened",
      );
    } catch (error) {
      toast.error(
        "The milestone couldn’t be updated. " + describeFailure(error),
      );
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="grid min-w-0 gap-5">
      {head}
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="grid min-w-0 gap-2">
          <div className="flex flex-wrap items-center gap-2 text-sm">
            <MilestoneState state={item.state} />
            <span className="text-muted">
              <Dates milestone={item} />
            </span>
          </div>
          <h1 className="text-2xl font-semibold tracking-tight wrap-anywhere">
            {item.title}
          </h1>
        </div>
        {writable(owner) && (
          <div className="flex flex-wrap gap-2">
            <Button asChild variant="outline">
              <Link href={base(owner) + "/" + String(item.id) + "/edit"}>
                <Pencil />
                Edit
              </Link>
            </Button>
            <Button
              variant="outline"
              disabled={busy}
              onClick={() => {
                void run(item.state === "active" ? "close" : "activate");
              }}
            >
              {item.state === "active" ? "Close milestone" : "Reopen milestone"}
            </Button>
            <Button
              variant="ghost"
              disabled={busy}
              className="text-red-700 dark:text-red-300"
              onClick={() => {
                setConfirming(true);
              }}
            >
              <Trash2 />
              Delete
            </Button>
          </div>
        )}
      </div>
      {confirming && (
        <div
          role="alertdialog"
          aria-label="Delete milestone"
          className="flex flex-wrap items-center gap-2 rounded-lg border border-red-500/30 bg-red-500/5 p-3"
        >
          <span className="mr-auto">
            Delete {item.title}? Its issues stay, but lose this milestone.
          </span>
          <Button
            autoFocus
            className="bg-red-600 hover:bg-red-700"
            disabled={busy}
            onClick={() => {
              void run("delete");
            }}
          >
            Delete milestone
          </Button>
          <Button
            variant="ghost"
            onClick={() => {
              setConfirming(false);
            }}
          >
            Cancel
          </Button>
        </div>
      )}
      <Panel className="grid gap-4">
        <Progress milestone={item} />
        {item.description_html ? (
          <RenderedMarkdown html={item.description_html} />
        ) : (
          <p className="text-muted">No description.</p>
        )}
      </Panel>
      <div className="grid gap-4 md:grid-cols-2">
        <MilestoneIssues owner={owner} milestone={item} state="opened" />
        <MilestoneIssues owner={owner} milestone={item} state="closed" />
      </div>
    </div>
  );
}

function MilestoneIssues({
  owner,
  milestone,
  state,
}: {
  owner: Owner;
  milestone: Milestone;
  state: "opened" | "closed";
}) {
  const query = { milestone: milestone.title, state, per_page: 20 };
  const params = { path: { id: String(owner.item.id) }, query };
  const list = useQuery({
    queryKey:
      owner.kind === "project"
        ? [...keys.issues(owner.item.id), "list", query]
        : ["group_issues", owner.item.id, query],
    queryFn: () =>
      read(
        owner.kind === "project"
          ? api.GET("/api/v1/projects/{id}/issues", { params })
          : api.GET("/api/v1/groups/{id}/issues", { params }),
      ),
  });
  const group = owner.kind === "group";
  const title = state === "opened" ? "Open issues" : "Closed issues";
  const count =
    state === "opened"
      ? milestone.open_issues_count
      : milestone.closed_issues_count;
  return (
    <Panel className="p-0 sm:p-0">
      <h2 className="flex items-center justify-between gap-2 border-b border-line p-4 font-semibold">
        {title}
        <span className="rounded-full bg-zinc-100 px-2 text-xs dark:bg-zinc-800">
          {count}
        </span>
      </h2>
      {list.isPending ? (
        <div className="p-4">
          <Loading />
        </div>
      ) : list.isError ? (
        <div className="p-4">
          <Retry error={list.error} refetch={list.refetch} />
        </div>
      ) : list.data.length ? (
        <ul className="divide-y divide-line">
          {list.data.map((issue) => (
            <li
              key={issue.id}
              className="flex min-w-0 items-baseline gap-2 px-4 py-3"
            >
              <span className="shrink-0 text-xs text-muted">
                {group ? issue.references.full : issue.references.short}
              </span>
              <Link
                className={cn(
                  "min-w-0 wrap-anywhere hover:text-accent hover:underline",
                )}
                href={issueLink(
                  referenceProject(issue.references.full),
                  issue.iid,
                )}
              >
                {issue.title}
              </Link>
            </li>
          ))}
          {count > list.data.length && (
            <li className="px-4 py-3">
              <Link
                className="text-sm text-accent hover:underline"
                href={
                  projectLink(owner.item, "issues") +
                  filterSearch({
                    ...parseFilters(new URLSearchParams()),
                    state,
                    milestone: milestone.title,
                  })
                }
              >
                View all {count} {state === "opened" ? "open" : "closed"} issues
              </Link>
            </li>
          )}
        </ul>
      ) : (
        <p className="p-4 text-muted">
          {state === "opened" ? "No open issues." : "No closed issues."}
        </p>
      )}
    </Panel>
  );
}
