"use client";
import { UserLink } from "@/features/shared/avatar";
import { useMemo, useState } from "react";
import Link from "next/link";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  CalendarClock,
  Pencil,
  Play,
  Plus,
  Trash2,
  UserCheck,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { Alert, describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { useAccount } from "@/features/auth/account";
import { Breadcrumbs, NotFound, TimeAgo } from "@/features/issues/components";
import {
  isNotFound,
  projectLink,
  readAll,
  type Project,
} from "@/features/issues/model";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { api, ApiFailure, complete, read } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { CRON_PRESETS, describeCron } from "./cron";
import {
  ciPermissions,
  MAINTAINER,
  pipelineLink,
  STATUSES,
  statusKind,
  type Schedule,
} from "./model";
import { RefField } from "@/features/repository/ref-selector";
import { variableInput, VariableRows, type VariableRow } from "./pipelines";
import { StatusIcon } from "./status";

const schedulesKey = (project: number) => ["ci", project, "schedules"] as const;

function useSchedules(project: Project) {
  return useQuery({
    queryKey: schedulesKey(project.id),
    queryFn: () =>
      readAll<Schedule>((cursor) =>
        api.GET("/api/v1/projects/{id}/pipeline_schedules", {
          params: {
            path: { id: String(project.id) },
            query: cursor ? { after: cursor } : undefined,
          },
        }),
      ),
  });
}

export function timeZones() {
  const local = Intl.DateTimeFormat().resolvedOptions().timeZone;
  const zones =
    typeof Intl.supportedValuesOf === "function"
      ? Intl.supportedValuesOf("timeZone")
      : [local];
  return [...new Set(["UTC", local, ...zones])];
}

function ScheduleRow({
  project,
  schedule,
}: {
  project: Project;
  schedule: Schedule;
}) {
  const client = useQueryClient();
  const account = useAccount();
  const can = ciPermissions(project);
  const owner = schedule.owner?.id === account.data?.id;
  const maintainer = project.access_level >= MAINTAINER && !project.archived;
  const [deleting, setDeleting] = useState(false);
  const refresh = () =>
    client.invalidateQueries({ queryKey: schedulesKey(project.id) });
  const path = { id: String(project.id), schedule_id: schedule.id };
  const play = useMutation({
    mutationFn: () =>
      read(
        api.POST(
          "/api/v1/projects/{id}/pipeline_schedules/{schedule_id}/play",
          { params: { path } },
        ),
      ),
    onSuccess: (pipeline) => {
      toast.success("Pipeline #" + String(pipeline.id) + " started.");
      void refresh();
    },
    onError: (error) =>
      toast.error(
        error instanceof ApiFailure && error.status === 400
          ? "No pipeline was created: the configuration creates no jobs for " +
              schedule.ref +
              "."
          : describeFailure(error),
      ),
  });
  const take = useMutation({
    mutationFn: () =>
      read(
        api.POST(
          "/api/v1/projects/{id}/pipeline_schedules/{schedule_id}/take_ownership",
          { params: { path } },
        ),
      ),
    onSuccess: () => {
      toast.success("You now own the schedule “" + schedule.description + "”.");
      void refresh();
    },
    onError: (error) => toast.error(describeFailure(error)),
  });
  const remove = useMutation({
    mutationFn: () =>
      complete(
        api.DELETE("/api/v1/projects/{id}/pipeline_schedules/{schedule_id}", {
          params: { path },
        }),
      ),
    onSuccess: () => {
      toast.success("Schedule deleted.");
      void refresh();
    },
    onError: (error) => toast.error(describeFailure(error)),
  });
  const last = schedule.last_pipeline_status
    ? statusKind(schedule.last_pipeline_status)
    : undefined;
  return (
    <tr>
      <td className="p-3">
        <div className="grid gap-0.5">
          <span className="font-medium wrap-anywhere">
            {schedule.description}
          </span>
          {!schedule.active && (
            <span className="text-xs text-muted">
              Inactive
              {schedule.deactivated_reason
                ? " · " + schedule.deactivated_reason
                : ""}
            </span>
          )}
        </div>
      </td>
      <td className="p-3 font-mono text-xs">{schedule.ref}</td>
      <td className="p-3">
        {schedule.last_pipeline_id && last ? (
          <Link
            href={pipelineLink(project, schedule.last_pipeline_id)}
            className="inline-flex items-center gap-1.5 text-accent hover:underline"
          >
            <StatusIcon kind={last} label={STATUSES[last].label} />#
            {schedule.last_pipeline_id}
          </Link>
        ) : (
          <span className="text-muted">None</span>
        )}
      </td>
      <td className="p-3">
        {schedule.active && schedule.next_run_at ? (
          <TimeAgo value={schedule.next_run_at} />
        ) : (
          <span className="text-muted">Inactive</span>
        )}
      </td>
      <td className="p-3">
        {schedule.owner ? (
          <UserLink user={schedule.owner} />
        ) : (
          <span className="text-muted">None</span>
        )}
      </td>
      <td className="p-3">
        <div className="flex justify-end gap-1.5">
          {can.run && (
            <Button
              variant="outline"
              size="icon"
              className="size-9"
              aria-label={"Run schedule " + schedule.description}
              title="Run pipeline schedule"
              disabled={play.isPending}
              onClick={() => {
                play.mutate();
              }}
            >
              <Play />
            </Button>
          )}
          {maintainer && !owner && (
            <Button
              variant="outline"
              size="icon"
              className="size-9"
              aria-label={"Take ownership of " + schedule.description}
              title="Take ownership"
              disabled={take.isPending}
              onClick={() => {
                take.mutate();
              }}
            >
              <UserCheck />
            </Button>
          )}
          {(maintainer || (owner && can.run)) && (
            <>
              <Button asChild variant="outline" size="icon" className="size-9">
                <Link
                  href={projectLink(
                    project,
                    "pipeline_schedules",
                    String(schedule.id),
                    "edit",
                  )}
                  aria-label={"Edit schedule " + schedule.description}
                  title="Edit"
                >
                  <Pencil />
                </Link>
              </Button>
              {deleting ? (
                <Button
                  className="bg-red-600 hover:bg-red-700"
                  disabled={remove.isPending}
                  onClick={() => {
                    remove.mutate();
                  }}
                >
                  Delete
                </Button>
              ) : (
                <Button
                  variant="outline"
                  size="icon"
                  className="size-9 text-red-700 dark:text-red-400"
                  aria-label={"Delete schedule " + schedule.description}
                  title="Delete"
                  onClick={() => {
                    setDeleting(true);
                  }}
                >
                  <Trash2 />
                </Button>
              )}
            </>
          )}
        </div>
      </td>
    </tr>
  );
}

/** `/-/pipeline_schedules` */
export function ScheduleList({ project }: { project: Project }) {
  const schedules = useSchedules(project);
  const can = ciPermissions(project);
  const [tab, setTab] = useState<"all" | "active" | "inactive">("all");
  const items = (schedules.data ?? []).filter(
    (s) => tab === "all" || (tab === "active") === s.active,
  );
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[{ label: "Pipeline schedules" }]}
      />
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">
          Pipeline schedules
        </h1>
        {can.run && (
          <Button asChild>
            <Link href={projectLink(project, "pipeline_schedules", "new")}>
              <Plus />
              New schedule
            </Link>
          </Button>
        )}
      </div>
      <nav
        aria-label="Schedule state"
        className="flex gap-1 border-b border-line"
      >
        {(["all", "active", "inactive"] as const).map((value) => (
          <button
            key={value}
            type="button"
            aria-pressed={tab === value}
            onClick={() => {
              setTab(value);
            }}
            className={cn(
              "border-b-2 px-2 py-2.5 font-medium capitalize",
              tab === value
                ? "border-accent"
                : "border-transparent text-muted hover:text-zinc-950 dark:hover:text-zinc-50",
            )}
          >
            {value}
            {schedules.data && (
              <span className="ml-2 rounded-full bg-zinc-100 px-2 text-xs dark:bg-zinc-800">
                {
                  schedules.data.filter(
                    (s) => value === "all" || (value === "active") === s.active,
                  ).length
                }
              </span>
            )}
          </button>
        ))}
      </nav>
      {schedules.isPending ? (
        <Loading />
      ) : schedules.isError ? (
        isNotFound(schedules.error) ||
        (schedules.error instanceof ApiFailure &&
          schedules.error.status === 403) ? (
          <Alert>
            You need at least the Developer role to see pipeline schedules.
          </Alert>
        ) : (
          <Retry error={schedules.error} refetch={schedules.refetch} />
        )
      ) : items.length ? (
        <Panel className="relative overflow-x-auto p-0 sm:p-0">
          <table className="w-full min-w-[48rem] text-sm">
            <caption className="sr-only">Pipeline schedules</caption>
            <thead className="border-b border-line text-left text-xs text-muted">
              <tr>
                <th className="p-3 font-semibold">Description</th>
                <th className="p-3 font-semibold">Target</th>
                <th className="p-3 font-semibold">Last pipeline</th>
                <th className="p-3 font-semibold">Next run</th>
                <th className="p-3 font-semibold">Owner</th>
                <th className="p-3">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody className="divide-y divide-line">
              {items.map((schedule) => (
                <ScheduleRow
                  key={schedule.id}
                  project={project}
                  schedule={schedule}
                />
              ))}
            </tbody>
          </table>
        </Panel>
      ) : (
        <Panel className="grid justify-items-center gap-3 py-12 text-center">
          <CalendarClock className="text-accent" size={36} aria-hidden />
          <h2 className="text-lg font-semibold">Schedule pipelines</h2>
          <p className="max-w-md text-muted">
            Run pipelines at regular intervals, for example every night on the
            default branch.
          </p>
          {can.run && (
            <Button asChild variant="outline">
              <Link href={projectLink(project, "pipeline_schedules", "new")}>
                Create a new schedule
              </Link>
            </Button>
          )}
        </Panel>
      )}
    </div>
  );
}

type Draft = {
  description: string;
  cron: string;
  cron_timezone: string;
  ref: string;
  active: boolean;
};

/** `/-/pipeline_schedules/new` and `/-/pipeline_schedules/<id>/edit`. */
export function ScheduleForm({
  project,
  id,
}: {
  project: Project;
  id?: number;
}) {
  const existing = useQuery({
    queryKey: [...schedulesKey(project.id), id],
    enabled: id !== undefined,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/pipeline_schedules/{schedule_id}", {
          params: { path: { id: String(project.id), schedule_id: id ?? 0 } },
        }),
      ),
  });
  const trail = [
    {
      label: "Pipeline schedules",
      href: projectLink(project, "pipeline_schedules"),
    },
    { label: id === undefined ? "New schedule" : "Edit" },
  ];
  const heading = id === undefined ? "New schedule" : "Edit schedule";
  if (id !== undefined && existing.isPending)
    return (
      <div className="grid gap-5">
        <Breadcrumbs
          path={project.full_path}
          trail={trail}
          title={[heading, "Pipeline schedules"]}
        />
        <Loading />
      </div>
    );
  if (id !== undefined && existing.isError)
    return (
      <div className="grid gap-5">
        <Breadcrumbs
          path={project.full_path}
          trail={trail}
          title={[heading, "Pipeline schedules"]}
        />
        {isNotFound(existing.error) ? (
          <NotFound what="schedule" />
        ) : (
          <Retry error={existing.error} refetch={existing.refetch} />
        )}
      </div>
    );
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={trail}
        title={[heading, "Pipeline schedules"]}
      />
      <h1 className="text-2xl font-semibold tracking-tight">
        {id === undefined ? "New schedule" : "Edit pipeline schedule"}
      </h1>
      <ScheduleEditor
        key={existing.data?.updated_at ?? "new"}
        project={project}
        schedule={existing.data}
      />
    </div>
  );
}

function ScheduleEditor({
  project,
  schedule,
}: {
  project: Project;
  schedule?: Schedule;
}) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const zones = useMemo(timeZones, []);
  const initial: Draft = {
    description: schedule?.description ?? "",
    cron: schedule?.cron ?? CRON_PRESETS[0].value,
    cron_timezone:
      schedule?.cron_timezone ??
      Intl.DateTimeFormat().resolvedOptions().timeZone,
    ref: schedule?.ref ?? project.default_branch,
    active: schedule?.active ?? true,
  };
  const [draft, setDraft] = useState(initial);
  const [rows, setRows] = useState<VariableRow[]>([]);
  const [removed, setRemoved] = useState<string[]>([]);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const dirty =
    JSON.stringify(draft) !== JSON.stringify(initial) ||
    rows.some((row) => row.key || row.value) ||
    removed.length > 0;
  useUnsavedChanges(dirty && !saving);
  const cron = describeCron(draft.cron);
  const preset = CRON_PRESETS.find((item) => item.value === draft.cron.trim());
  const [custom, setCustom] = useState(!preset);
  const set = <K extends keyof Draft>(key: K, value: Draft[K]) => {
    setDraft((current) => ({ ...current, [key]: value }));
  };
  async function save() {
    if (!draft.description.trim()) {
      setError("Enter a description.");
      return;
    }
    if (!cron.valid) {
      setError(cron.error);
      return;
    }
    const checked = variableInput(rows);
    if (checked.error !== undefined) {
      setError(checked.error);
      return;
    }
    setError("");
    setSaving(true);
    try {
      const body = {
        ...draft,
        description: draft.description.trim(),
        cron: draft.cron.trim(),
      };
      const saved = schedule
        ? await read(
            api.PUT("/api/v1/projects/{id}/pipeline_schedules/{schedule_id}", {
              params: {
                path: { id: String(project.id), schedule_id: schedule.id },
              },
              body,
            }),
          )
        : await read(
            api.POST("/api/v1/projects/{id}/pipeline_schedules", {
              params: { path: { id: String(project.id) } },
              body,
            }),
          );
      const path = { id: String(project.id), schedule_id: saved.id };
      for (const key of removed)
        await complete(
          api.DELETE(
            "/api/v1/projects/{id}/pipeline_schedules/{schedule_id}/variables/{key}",
            { params: { path: { ...path, key } } },
          ),
        );
      for (const variable of checked.variables)
        await read(
          api.POST(
            "/api/v1/projects/{id}/pipeline_schedules/{schedule_id}/variables",
            { params: { path }, body: variable },
          ),
        );
      await client.invalidateQueries({ queryKey: schedulesKey(project.id) });
      toast.success(schedule ? "Schedule saved." : "Schedule created.");
      location.assign(projectLink(project, "pipeline_schedules"));
    } catch (failure) {
      setSaving(false);
      setError(
        failure instanceof ApiFailure && failure.status === 400
          ? (failure.detail ??
              "Check the interval pattern, the time zone and the target branch or tag.")
          : describeFailure(failure),
      );
    }
  }
  const kept = (schedule?.variables ?? []).filter(
    (variable) => !removed.includes(variable.key),
  );
  return (
    <Panel className="max-w-3xl">
      <form
        method="post"
        className="grid gap-5"
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <label className="grid gap-1.5">
          <span className="font-medium">Description</span>
          <Input
            value={draft.description}
            maxLength={255}
            required
            onChange={(e) => {
              set("description", e.target.value);
            }}
          />
        </label>
        <fieldset className="grid gap-2">
          <legend className="mb-1 font-medium">Interval pattern</legend>
          {CRON_PRESETS.map((item) => (
            <label key={item.value} className="flex items-center gap-2">
              <input
                type="radio"
                name="interval"
                className="size-4 accent-indigo-600"
                checked={!custom && draft.cron.trim() === item.value}
                onChange={() => {
                  setCustom(false);
                  set("cron", item.value);
                }}
              />
              {item.label}
            </label>
          ))}
          <label className="flex items-center gap-2">
            <input
              type="radio"
              name="interval"
              className="size-4 accent-indigo-600"
              checked={custom}
              onChange={() => {
                setCustom(true);
              }}
            />
            Custom (cron syntax)
          </label>
          <Input
            aria-label="Cron expression"
            value={draft.cron}
            className="max-w-xs font-mono"
            spellCheck={false}
            aria-invalid={!cron.valid}
            aria-describedby="cron-preview"
            onChange={(e) => {
              setCustom(true);
              set("cron", e.target.value);
            }}
          />
          <p
            id="cron-preview"
            aria-live="polite"
            className={cn(
              "text-sm",
              cron.valid ? "text-muted" : "text-red-700 dark:text-red-400",
            )}
          >
            {cron.valid
              ? cron.text + " (" + draft.cron_timezone + ")"
              : cron.error}
          </p>
          {schedule?.next_run_at && schedule.active && (
            <p className="text-sm text-muted">
              Next run (saved pattern): <TimeAgo value={schedule.next_run_at} />
            </p>
          )}
        </fieldset>
        <label className="grid gap-1.5">
          <span className="font-medium">Cron time zone</span>
          <Select
            value={draft.cron_timezone}
            onChange={(e) => {
              set("cron_timezone", e.target.value);
            }}
          >
            {zones.map((zone) => (
              <option key={zone} value={zone}>
                {zone}
              </option>
            ))}
          </Select>
        </label>
        <RefField
          project={project}
          label="Select target branch or tag"
          value={draft.ref}
          onSelect={(value) => {
            set("ref", value);
          }}
        />
        {kept.length > 0 && (
          <div className="grid gap-2">
            <p className="font-medium">Saved variables</p>
            <ul className="grid gap-1">
              {kept.map((variable) => (
                <li key={variable.key} className="flex items-center gap-2">
                  <code className="font-mono">{variable.key}</code>
                  <span className="text-xs text-muted">
                    {variable.variable_type === "file" ? "file · " : ""}value
                    hidden
                  </span>
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    aria-label={"Remove variable " + variable.key}
                    onClick={() => {
                      setRemoved([...removed, variable.key]);
                    }}
                  >
                    <Trash2 />
                  </Button>
                </li>
              ))}
            </ul>
            <p className="text-xs text-muted">
              To change a value, remove the variable and add it again.
            </p>
          </div>
        )}
        <VariableRows rows={rows} onChange={setRows} />
        <label className="flex items-center gap-2">
          <input
            type="checkbox"
            className="size-4 accent-indigo-600"
            checked={draft.active}
            onChange={(e) => {
              set("active", e.target.checked);
            }}
          />
          Activated
        </label>
        {error && <Alert>{error}</Alert>}
        <div className="flex flex-wrap gap-2">
          <Button type="submit" disabled={!hydrated || saving}>
            {saving
              ? "Saving…"
              : schedule
                ? "Save changes"
                : "Create pipeline schedule"}
          </Button>
          <Button asChild variant="outline">
            <Link href={projectLink(project, "pipeline_schedules")}>
              Cancel
            </Link>
          </Button>
        </div>
      </form>
    </Panel>
  );
}
