"use client";
import { useState } from "react";
import Link from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useQuery } from "@tanstack/react-query";
import {
  CalendarClock,
  GitBranch,
  GitCommitHorizontal,
  Plus,
  Rocket,
  RotateCw,
  CircleSlash,
  Tag,
  Timer,
  Trash2,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { Alert, Field, Panel, Retry, Skeleton } from "@/features/shared/form";
import { useHydrated } from "@/features/shared/hydrated";
import { Breadcrumbs, TimeAgo } from "@/features/issues/components";
import { projectLink, type Project } from "@/features/issues/model";
import { UserAvatar } from "@/features/profile/avatar";
import { useRefs } from "@/features/repository/pages";
import { link } from "@/features/repository/model";
import { api, read } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import {
  actionFailure,
  useLivePipelines,
  usePipelineAction,
  usePipelines,
} from "./api";
import { live, MiniGraph } from "./components";
import {
  ciPermissions,
  FILTER_STATUSES,
  formatDuration,
  parsePipelineFilters,
  pipelineFilterSearch,
  pipelineLink,
  sourceLabel,
  SOURCES,
  STATUSES,
  statusKind,
  VARIABLE_KEY,
  type Pipeline,
  type PipelineFilters,
} from "./model";
import { StatusBadge } from "./status";

/** The CI configuration file, for the "no pipelines yet" empty state. */
export function useCiConfig(project: Project) {
  return useQuery({
    queryKey: ["ci", project.id, "config", project.default_branch],
    queryFn: async () => {
      const settings =
        project.access_level >= 40
          ? await api.GET("/api/v1/projects/{id}/ci/settings", {
              params: { path: { id: String(project.id) } },
            })
          : undefined;
      const file = settings?.data?.ci_config_path || ".bigit-ci.yml";
      const found = await api.GET(
        "/api/v1/projects/{id}/repository/files/{path}",
        {
          params: {
            path: { id: String(project.id), path: file },
            query: { ref: project.default_branch },
          },
        },
      );
      return { file, exists: found.response.ok };
    },
  });
}

export function PipelineMeta({
  project,
  pipeline,
}: {
  project: Project;
  pipeline: Pipeline;
}) {
  return (
    <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 text-sm">
      <span className="flex min-w-0 items-center gap-1">
        {pipeline.tag ? (
          <Tag size={14} aria-label="Tag" className="shrink-0 text-muted" />
        ) : (
          <GitBranch
            size={14}
            aria-label="Branch"
            className="shrink-0 text-muted"
          />
        )}
        <Link
          href={link(project, "commits", pipeline.ref)}
          className="truncate font-mono text-xs hover:underline"
        >
          {pipeline.ref}
        </Link>
      </span>
      <span className="flex items-center gap-1">
        <GitCommitHorizontal
          size={14}
          aria-label="Commit"
          className="shrink-0 text-muted"
        />
        <Link
          href={link(project, "commit", pipeline.sha)}
          className="font-mono text-xs text-accent hover:underline"
        >
          {pipeline.sha.slice(0, 8)}
        </Link>
      </span>
    </div>
  );
}

function SourceBadges({ pipeline }: { pipeline: Pipeline }) {
  const badges = [
    sourceLabel(pipeline.source),
    ...(pipeline.yaml_errors ? ["yaml invalid"] : []),
    ...(pipeline.protected ? ["protected"] : []),
  ];
  return (
    <span className="flex flex-wrap gap-1">
      {badges.map((badge) => (
        <span
          key={badge}
          className={cn(
            "rounded-full border px-2 text-xs leading-5",
            badge === "yaml invalid"
              ? "border-red-600/30 text-red-700 dark:text-red-400"
              : "border-line text-muted",
          )}
        >
          {badge}
        </span>
      ))}
    </span>
  );
}

function PipelineActions({
  project,
  pipeline,
}: {
  project: Project;
  pipeline: Pipeline;
}) {
  const action = usePipelineAction(project);
  if (!ciPermissions(project).run) return null;
  const canCancel = live(pipeline.status) && pipeline.status !== "manual";
  const canRetry =
    pipeline.status === "failed" || pipeline.status === "canceled";
  return (
    <div className="flex gap-2">
      {canRetry && (
        <Button
          variant="outline"
          size="icon"
          className="size-9"
          title="Retry"
          aria-label={"Retry pipeline #" + String(pipeline.id)}
          disabled={action.isPending}
          onClick={() => {
            action.mutate({ pipeline, action: "retry" });
          }}
        >
          <RotateCw />
        </Button>
      )}
      {canCancel && (
        <Button
          variant="outline"
          size="icon"
          className="size-9"
          title="Cancel"
          aria-label={"Cancel pipeline #" + String(pipeline.id)}
          disabled={action.isPending}
          onClick={() => {
            action.mutate({ pipeline, action: "cancel" });
          }}
        >
          <CircleSlash />
        </Button>
      )}
    </div>
  );
}

export function PipelineRow({
  project,
  pipeline,
}: {
  project: Project;
  pipeline: Pipeline;
}) {
  const kind = statusKind(pipeline.status, { warnings: pipeline.warnings });
  return (
    <li className="grid gap-3 p-4 lg:grid-cols-[8.5rem_minmax(0,1fr)_5.5rem_minmax(8rem,12rem)_8.5rem_5.5rem] lg:items-center">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 lg:grid lg:gap-1">
        <Link
          href={pipelineLink(project, pipeline.id)}
          aria-label={
            "Pipeline #" + String(pipeline.id) + ": " + STATUSES[kind].label
          }
          className="w-fit"
        >
          <StatusBadge kind={kind} />
        </Link>
        {(pipeline.duration || pipeline.finished_at) && (
          <span className="flex flex-wrap items-center gap-x-2 text-xs text-muted lg:hidden">
            {pipeline.duration ? (
              <span className="flex items-center gap-1">
                <Timer size={12} aria-hidden />
                {formatDuration(pipeline.duration)}
              </span>
            ) : null}
            {pipeline.finished_at && (
              <span className="flex items-center gap-1">
                <CalendarClock size={12} aria-hidden />
                <TimeAgo value={pipeline.finished_at} />
              </span>
            )}
          </span>
        )}
      </div>
      <div className="grid min-w-0 gap-1">
        <span className="flex min-w-0 flex-wrap items-center gap-2">
          <Link
            href={pipelineLink(project, pipeline.id)}
            className="font-semibold text-accent hover:underline"
          >
            {pipeline.name || "#" + String(pipeline.id)}
          </Link>
          {pipeline.name && (
            <span className="text-xs text-muted">#{pipeline.id}</span>
          )}
          <span className="text-xs text-muted">IID {pipeline.iid}</span>
          <SourceBadges pipeline={pipeline} />
        </span>
        <PipelineMeta project={project} pipeline={pipeline} />
      </div>
      <div className="hidden lg:block">
        {pipeline.user && (
          <span title={"Triggered by " + pipeline.user.name}>
            <UserAvatar
              user={{ ...pipeline.user, avatar_path: null }}
              size={26}
            />
            <span className="sr-only">Triggered by {pipeline.user.name}</span>
          </span>
        )}
      </div>
      <MiniGraph project={project} pipeline={pipeline} />
      <div className="hidden gap-1 text-xs text-muted lg:grid">
        {pipeline.duration ? (
          <span className="flex items-center gap-1">
            <Timer size={12} aria-hidden />
            {formatDuration(pipeline.duration)}
          </span>
        ) : null}
        {pipeline.finished_at ? (
          <span className="flex items-center gap-1">
            <CalendarClock size={12} aria-hidden />
            <TimeAgo value={pipeline.finished_at} />
          </span>
        ) : (
          <span className="flex items-center gap-1">
            <CalendarClock size={12} aria-hidden />
            <TimeAgo value={pipeline.created_at} prefix="created " />
          </span>
        )}
      </div>
      <div className="lg:justify-self-end">
        <PipelineActions project={project} pipeline={pipeline} />
      </div>
    </li>
  );
}

function Filters({
  filters,
  apply,
}: {
  filters: PipelineFilters;
  apply: (filters: PipelineFilters) => void;
}) {
  const [ref, setRef] = useState(filters.ref ?? "");
  return (
    <form
      role="search"
      aria-label="Filter pipelines"
      className="flex flex-wrap items-end gap-3"
      onSubmit={(event) => {
        event.preventDefault();
        apply({ ...filters, ref: ref.trim() || undefined });
      }}
    >
      <label className="grid gap-1 text-sm">
        <span className="font-medium">Status</span>
        <Select
          className="w-40"
          value={filters.status ?? ""}
          onChange={(event) => {
            apply({ ...filters, status: event.target.value || undefined });
          }}
        >
          <option value="">Any status</option>
          {FILTER_STATUSES.map((status) => (
            <option key={status} value={status}>
              {STATUSES[statusKind(status)].label}
            </option>
          ))}
        </Select>
      </label>
      <label className="grid gap-1 text-sm">
        <span className="font-medium">Source</span>
        <Select
          className="w-40"
          value={filters.source ?? ""}
          onChange={(event) => {
            apply({ ...filters, source: event.target.value || undefined });
          }}
        >
          <option value="">Any source</option>
          {Object.entries(SOURCES).map(([value, label]) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </Select>
      </label>
      <label className="grid min-w-40 flex-1 gap-1 text-sm sm:max-w-64">
        <span className="font-medium">Branch or tag</span>
        <Input
          value={ref}
          spellCheck={false}
          placeholder="main"
          className="font-mono"
          onChange={(event) => {
            setRef(event.target.value);
          }}
        />
      </label>
      <Button type="submit" variant="outline">
        Filter
      </Button>
      {(filters.status || filters.source || filters.ref) && (
        <Button
          type="button"
          variant="ghost"
          onClick={() => {
            setRef("");
            apply({});
          }}
        >
          Clear filters
        </Button>
      )}
    </form>
  );
}

/** `/-/pipelines` */
export function PipelineList({ project }: { project: Project }) {
  const params = useSearchParams();
  const router = useRouter();
  const pathname = usePathname();
  const filters = parsePipelineFilters(new URLSearchParams(params.toString()));
  const list = usePipelines(project, filters);
  const can = ciPermissions(project);
  const filtered = !!(filters.status || filters.source || filters.ref);
  const config = useCiConfig(project);
  useLivePipelines(
    project,
    list.items
      .filter((pipeline) => live(pipeline.status))
      .slice(0, 40)
      .map((pipeline) => pipeline.id),
  );
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
      <Breadcrumbs path={project.full_path} trail={[{ label: "Pipelines" }]} />
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">Pipelines</h1>
        <div className="flex flex-wrap gap-2">
          {can.run && (
            <Button asChild variant="outline">
              <Link href={projectLink(project, "ci", "lint")}>CI lint</Link>
            </Button>
          )}
          {can.run && (
            <Button asChild>
              <Link href={projectLink(project, "pipelines", "new")}>
                <Plus />
                Run pipeline
              </Link>
            </Button>
          )}
        </div>
      </div>
      <Filters
        key={pipelineFilterSearch(filters)}
        filters={filters}
        apply={(next) => {
          router.push(pathname + pipelineFilterSearch(next));
        }}
      />
      {list.isPending ? (
        <Skeleton />
      ) : list.isError ? (
        <Retry error={list.error} refetch={list.refetch} />
      ) : list.items.length ? (
        <>
          <Panel className="p-0 sm:p-0">
            <div
              aria-hidden
              className="hidden gap-3 border-b border-line px-4 py-2 text-xs font-semibold text-muted lg:grid lg:grid-cols-[8.5rem_minmax(0,1fr)_5.5rem_minmax(8rem,12rem)_8.5rem_5.5rem]"
            >
              <span>Status</span>
              <span>Pipeline</span>
              <span>Created by</span>
              <span>Stages</span>
              <span>Duration</span>
              <span />
            </div>
            <ul className="divide-y divide-line" aria-label="Pipelines">
              {list.items.map((pipeline) => (
                <PipelineRow
                  key={pipeline.id}
                  project={project}
                  pipeline={pipeline}
                />
              ))}
            </ul>
          </Panel>
          {list.hasNextPage && (
            <Button
              variant="outline"
              className="justify-self-start"
              disabled={list.isFetchingNextPage}
              onClick={() => {
                void list.fetchNextPage();
              }}
            >
              {list.isFetchingNextPage ? "Loading…" : "Load more"}
            </Button>
          )}
        </>
      ) : filtered ? (
        <Panel className="grid justify-items-center gap-3 py-12 text-center">
          <h2 className="text-lg font-semibold">
            No pipelines match these filters
          </h2>
          <Button
            variant="outline"
            onClick={() => {
              router.push(pathname);
            }}
          >
            Clear filters
          </Button>
        </Panel>
      ) : (
        <Panel className="grid justify-items-center gap-3 py-12 text-center">
          <Rocket className="text-accent" size={36} aria-hidden />
          {config.data && !config.data.exists ? (
            <>
              <h2 className="text-lg font-semibold">Get started with CI/CD</h2>
              <p className="max-w-md text-muted">
                Add a <code className="font-mono">{config.data.file}</code> file
                to the repository to build, test and deploy your code
                automatically.
              </p>
              {can.run && (
                <Button asChild>
                  <Link href={projectLink(project, "ci", "editor")}>
                    Configure pipeline
                  </Link>
                </Button>
              )}
            </>
          ) : (
            <>
              <h2 className="text-lg font-semibold">
                There are no pipelines yet
              </h2>
              <p className="max-w-md text-muted">
                Pipelines run when you push to the repository
                {can.run ? " or when you run one for a branch or tag." : "."}
              </p>
              {can.run && (
                <Button asChild variant="outline">
                  <Link href={projectLink(project, "pipelines", "new")}>
                    Run pipeline
                  </Link>
                </Button>
              )}
            </>
          )}
        </Panel>
      )}
    </div>
  );
}

/** A branch and tag `<select>` (first 100 of each). */
export function RefSelect({
  project,
  value,
  onChange,
  id,
  tags = true,
  ...props
}: {
  project: Project;
  value: string;
  onChange: (value: string) => void;
  id?: string;
  tags?: boolean;
  "aria-describedby"?: string;
}) {
  const branches = useRefs(project, false);
  const tagList = useRefs(project, true);
  const names = branches.items.map((item) => item.name);
  return (
    <Select
      id={id}
      value={value}
      aria-describedby={props["aria-describedby"]}
      onChange={(event) => {
        onChange(event.target.value);
      }}
    >
      {!names.includes(value) && <option value={value}>{value}</option>}
      <optgroup label="Branches">
        {names.map((name) => (
          <option key={name} value={name}>
            {name}
          </option>
        ))}
      </optgroup>
      {tags && tagList.items.length > 0 && (
        <optgroup label="Tags">
          {tagList.items.map((item) => (
            <option key={"tag:" + item.name} value={item.name}>
              {item.name}
            </option>
          ))}
        </optgroup>
      )}
    </Select>
  );
}

export type VariableRow = {
  key: string;
  value: string;
  variable_type: "env_var" | "file";
};

/** GitLab's key/value variable rows (type, key, value, remove). */
export function VariableRows({
  rows,
  onChange,
  max = 50,
}: {
  rows: VariableRow[];
  onChange: (rows: VariableRow[]) => void;
  max?: number;
}) {
  const update = (index: number, change: Partial<VariableRow>) => {
    onChange(rows.map((row, i) => (i === index ? { ...row, ...change } : row)));
  };
  return (
    <fieldset className="grid gap-2">
      <legend className="mb-1.5 font-medium">Variables</legend>
      {rows.map((row, index) => (
        <div
          key={index}
          className="grid gap-2 sm:grid-cols-[9rem_minmax(0,1fr)_minmax(0,1.5fr)_auto]"
        >
          <Select
            aria-label={"Type of variable " + String(index + 1)}
            value={row.variable_type}
            onChange={(event) => {
              update(index, {
                variable_type:
                  event.target.value === "file" ? "file" : "env_var",
              });
            }}
          >
            <option value="env_var">Variable</option>
            <option value="file">File</option>
          </Select>
          <Input
            aria-label={"Key of variable " + String(index + 1)}
            placeholder="Input variable key"
            value={row.key}
            spellCheck={false}
            className="font-mono"
            maxLength={255}
            aria-invalid={row.key !== "" && !VARIABLE_KEY.test(row.key)}
            onChange={(event) => {
              update(index, { key: event.target.value });
            }}
          />
          <textarea
            aria-label={"Value of variable " + String(index + 1)}
            placeholder="Input variable value"
            value={row.value}
            rows={1}
            maxLength={10000}
            spellCheck={false}
            className="min-h-10 rounded-lg border border-zinc-300 bg-panel px-3 py-2 font-mono text-sm dark:border-zinc-600"
            onChange={(event) => {
              update(index, { value: event.target.value });
            }}
          />
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={"Remove variable " + String(index + 1)}
            onClick={() => {
              onChange(rows.filter((_, i) => i !== index));
            }}
          >
            <Trash2 />
          </Button>
        </div>
      ))}
      {rows.length < max && (
        <Button
          type="button"
          variant="outline"
          className="justify-self-start"
          onClick={() => {
            onChange([
              ...rows,
              { key: "", value: "", variable_type: "env_var" },
            ]);
          }}
        >
          <Plus />
          Add variable
        </Button>
      )}
    </fieldset>
  );
}

/** Validates variable rows (empty rows are dropped). */
export function variableInput(rows: VariableRow[]) {
  const filled = rows.filter((row) => row.key || row.value);
  const bad = filled.find((row) => !VARIABLE_KEY.test(row.key));
  if (bad)
    return {
      error:
        "Variable keys can contain only letters, digits and “_” (at most 255 characters).",
    };
  const keys = new Set(filled.map((row) => row.key));
  if (keys.size !== filled.length)
    return { error: "Each variable key can be used once." };
  return { variables: filled };
}

/** `/-/pipelines/new` (GitLab: Run pipeline). */
export function NewPipeline({ project }: { project: Project }) {
  const params = useSearchParams();
  const hydrated = useHydrated();
  const [ref, setRef] = useState(params.get("ref") || project.default_branch);
  const [rows, setRows] = useState<VariableRow[]>([
    { key: "", value: "", variable_type: "env_var" },
  ]);
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const can = ciPermissions(project);
  const trail = [
    { label: "Pipelines", href: projectLink(project, "pipelines") },
    { label: "Run pipeline" },
  ];
  if (!can.run)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} />
        <Alert>You need at least the Developer role to run pipelines.</Alert>
      </div>
    );
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
      <Breadcrumbs path={project.full_path} trail={trail} />
      <h1 className="text-2xl font-semibold tracking-tight">Run pipeline</h1>
      <Panel className="max-w-3xl">
        <form
          method="post"
          className="grid gap-5"
          onSubmit={(event) => {
            event.preventDefault();
            const checked = variableInput(rows);
            if (checked.error !== undefined) {
              setError(checked.error);
              return;
            }
            setError("");
            setSaving(true);
            void read(
              api.POST("/api/v1/projects/{id}/pipeline", {
                params: { path: { id: String(project.id) } },
                body: { ref, variables: checked.variables },
              }),
            )
              .then((pipeline) => {
                location.assign(pipelineLink(project, pipeline.id));
              })
              .catch((failure: unknown) => {
                setSaving(false);
                setError(
                  failure instanceof Error &&
                    "status" in failure &&
                    failure.status === 400
                    ? "No pipeline was created for " +
                        ref +
                        ". Check that the ref exists and that the CI/CD configuration creates jobs for it."
                    : actionFailure(failure, "run a pipeline"),
                );
              });
          }}
        >
          <Field
            label="Run for branch name or tag"
            hint="Pipelines run with the configuration of the selected ref."
          >
            <RefSelect project={project} value={ref} onChange={setRef} />
          </Field>
          <VariableRows rows={rows} onChange={setRows} />
          <p className="text-xs text-muted">
            Specify variable values to be used in this run. Values are stored
            with the pipeline and never shown again.
          </p>
          {error && <Alert>{error}</Alert>}
          <div className="flex flex-wrap gap-2">
            <Button type="submit" disabled={!hydrated || saving}>
              {saving ? "Running…" : "Run pipeline"}
            </Button>
            <Button asChild variant="outline">
              <Link href={projectLink(project, "pipelines")}>Cancel</Link>
            </Button>
          </div>
        </form>
      </Panel>
    </div>
  );
}
