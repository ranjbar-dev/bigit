"use client";
import { useEffect, useMemo, useRef, useState } from "react";
import dynamic from "next/dynamic";
import Link from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import { useQuery } from "@tanstack/react-query";
import {
  CircleAlert,
  CircleCheck,
  Copy,
  FileCode2,
  LoaderCircle,
  TriangleAlert,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { Alert, Panel, Retry, Skeleton } from "@/features/shared/form";
import { Breadcrumbs } from "@/features/issues/components";
import { projectLink, type Project } from "@/features/issues/model";
import { useUnsavedChanges } from "@/features/markdown/unsaved";
import { decode } from "@/features/repository/file";
import { link } from "@/features/repository/model";
import { api, ApiFailure, failure, read } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import {
  lintDiagnostics,
  lintStages,
  location,
  ownMessage,
  STARTER,
  TEMPLATES,
  type LintResult,
} from "./lint";
import { ciPermissions } from "./model";
import { RefSelect } from "./pipelines";
import type { YamlEditorHandle } from "./yaml-editor";

import { CiConvertDialog } from "@/features/ai/ci";
const YamlEditor = dynamic(() => import("./yaml-editor"), {
  ssr: false,
  loading: () => (
    <div
      className="h-full animate-pulse rounded-lg bg-zinc-100 dark:bg-zinc-800"
      role="status"
      aria-label="Loading editor"
    />
  ),
});

/** `value`, `delay` ms after it last changed. */
export function useDebounced<T>(value: T, delay = 500) {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => {
      setDebounced(value);
    }, delay);
    return () => {
      clearTimeout(timer);
    };
  }, [value, delay]);
  return debounced;
}

/** Lints `content` through `POST /ci/lint` (cached per text, so no request for unchanged text). */
export function useLint(
  project: Project,
  content: string | undefined,
  ref: string,
) {
  return useQuery({
    queryKey: ["ci", project.id, "lint", ref, content],
    enabled: content !== undefined && content.trim() !== "",
    staleTime: Infinity,
    retry: false,
    queryFn: () =>
      read(
        api.POST("/api/v1/projects/{id}/ci/lint", {
          params: { path: { id: String(project.id) } },
          body: { content: content ?? "", ref },
        }),
      ),
  });
}

function LintStatus({
  lint,
  stale,
  onJump,
  path,
}: {
  lint: ReturnType<typeof useLint>;
  stale: boolean;
  onJump: (line: number, column?: number) => void;
  /** The edited file (messages about it can jump to their line). */
  path?: string;
}) {
  if (lint.isFetching || stale)
    return (
      <p role="status" className="flex items-center gap-2 text-sm text-muted">
        <LoaderCircle
          size={16}
          className="motion-safe:animate-spin"
          aria-hidden
        />
        Validating the configuration…
      </p>
    );
  if (lint.isError)
    return (
      <Alert>
        {lint.error instanceof ApiFailure && lint.error.status === 429
          ? "Too many validations. Wait a moment and edit again."
          : "The configuration couldn’t be validated."}
      </Alert>
    );
  if (!lint.data) return null;
  const result = lint.data;
  return (
    <div className="grid gap-2" aria-live="polite">
      <p
        className={cn(
          "flex items-center gap-2 text-sm font-medium",
          result.valid
            ? "text-emerald-700 dark:text-emerald-400"
            : "text-red-700 dark:text-red-400",
        )}
      >
        {result.valid ? (
          <CircleCheck size={16} aria-hidden />
        ) : (
          <CircleAlert size={16} aria-hidden />
        )}
        {result.valid
          ? "Pipeline syntax is correct."
          : "This CI/CD configuration is invalid."}
      </p>
      {(result.errors.length > 0 || result.warnings.length > 0) && (
        <ul className="grid gap-1 text-sm" aria-label="Lint messages">
          {[
            ...result.errors.map((m) => ({ ...m, kind: "error" })),
            ...result.warnings.map((m) => ({ ...m, kind: "warning" })),
          ].map((message, index) => (
            <li key={index} className="flex items-start gap-2">
              {message.kind === "error" ? (
                <CircleAlert
                  size={15}
                  className="mt-0.5 shrink-0 text-red-700 dark:text-red-400"
                  aria-label="Error"
                  role="img"
                />
              ) : (
                <TriangleAlert
                  size={15}
                  className="mt-0.5 shrink-0 text-amber-700 dark:text-amber-400"
                  aria-label="Warning"
                  role="img"
                />
              )}
              <span className="min-w-0 wrap-anywhere">
                {message.path && (
                  <code className="mr-1 font-mono">{message.path}:</code>
                )}
                {message.message}
                {message.line && ownMessage(message, result, path) ? (
                  <>
                    {" "}
                    <button
                      type="button"
                      className="text-accent underline"
                      onClick={() => {
                        onJump(message.line ?? 1, message.column ?? undefined);
                      }}
                    >
                      {location(message)}
                    </button>
                  </>
                ) : message.line ? (
                  <span className="text-muted"> ({location(message)})</span>
                ) : null}
              </span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function Visualize({ result }: { result?: LintResult }) {
  if (!result)
    return (
      <p className="text-muted">
        Validate the configuration to see its pipeline.
      </p>
    );
  if (!result.valid)
    return <p className="text-muted">Fix the errors to see the pipeline.</p>;
  const stages = lintStages(result.jobs);
  if (!stages.length)
    return <p className="text-muted">This configuration creates no jobs.</p>;
  return (
    <div className="overflow-x-auto rounded-xl border border-line bg-zinc-50 dark:bg-zinc-950/40">
      <div
        className="flex w-max gap-8 p-5"
        role="list"
        aria-label="Pipeline stages"
      >
        {stages.map((stage) => (
          <section
            key={stage.name}
            role="listitem"
            aria-label={"Stage " + stage.name}
            className="grid w-52 content-start gap-2"
          >
            <h3 className="px-1 text-sm font-semibold capitalize">
              {stage.name}
            </h3>
            <ul className="grid gap-2">
              {stage.jobs.map((job) => (
                <li
                  key={job.name}
                  className="rounded-full border border-line bg-panel px-3 py-2 text-sm font-medium shadow-xs"
                >
                  <span className="block truncate">{job.name}</span>
                  {job.needs && job.needs.length > 0 && (
                    <span className="block truncate text-xs font-normal text-muted">
                      needs {job.needs.join(", ")}
                    </span>
                  )}
                </li>
              ))}
            </ul>
          </section>
        ))}
      </div>
    </div>
  );
}

function Validate({ result }: { result?: LintResult }) {
  if (!result) return <p className="text-muted">Validating…</p>;
  if (!result.jobs.length) return <p className="text-muted">No jobs.</p>;
  return (
    <Panel className="relative overflow-x-auto p-0 sm:p-0">
      <table className="w-full min-w-[40rem] text-sm">
        <caption className="sr-only">Jobs the configuration creates</caption>
        <thead className="border-b border-line text-left text-xs text-muted">
          <tr>
            <th className="p-3 font-semibold">Job</th>
            <th className="p-3 font-semibold">Stage</th>
            <th className="p-3 font-semibold">When</th>
            <th className="p-3 font-semibold">Script</th>
          </tr>
        </thead>
        <tbody className="divide-y divide-line align-top">
          {result.jobs.map((job) => (
            <tr key={job.name}>
              <td className="p-3">
                <span className="font-medium">{job.name}</span>
                <span className="block text-xs text-muted">
                  {[
                    job.allow_failure && "allowed to fail",
                    job.tag_list.length > 0 &&
                      "tags: " + job.tag_list.join(", "),
                    job.environment && "environment: " + job.environment,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </span>
              </td>
              <td className="p-3">{job.stage}</td>
              <td className="p-3">{job.when}</td>
              <td className="p-3">
                <pre className="max-w-md overflow-x-auto font-mono text-xs whitespace-pre-wrap wrap-anywhere">
                  {[
                    ...job.before_script,
                    ...job.script,
                    ...job.after_script,
                  ].join("\n")}
                </pre>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </Panel>
  );
}

type Tab = "edit" | "visualize" | "validate" | "merged";
const TABS: { value: Tab; label: string }[] = [
  { value: "edit", label: "Edit" },
  { value: "visualize", label: "Visualize" },
  { value: "validate", label: "Validate" },
  { value: "merged", label: "Full configuration" },
];

/** The configuration file at `branch` (undefined content when it does not exist yet). */
function useConfigFile(project: Project, branch: string) {
  return useQuery({
    queryKey: ["ci", project.id, "editor-file", branch],
    staleTime: Infinity,
    queryFn: async () => {
      const settings =
        project.access_level >= 40
          ? await api.GET("/api/v1/projects/{id}/ci/settings", {
              params: { path: { id: String(project.id) } },
            })
          : undefined;
      const path = settings?.data?.ci_config_path || ".bigit-ci.yml";
      const { response, data, error } = await api.GET(
        "/api/v1/projects/{id}/repository/files/{path}",
        {
          params: {
            path: { id: String(project.id), path },
            query: { ref: branch },
          },
        },
      );
      if (response.status === 404) return { path, content: undefined };
      if (!response.ok || !data) throw failure(response, error);
      const text = data.content ? decode(data.content) : "";
      return { path, content: text ?? "" };
    },
  });
}

/** `/-/ci/editor` (GitLab: Build > Pipeline editor). */
export function PipelineEditor({ project }: { project: Project }) {
  const params = useSearchParams();
  const router = useRouter();
  const pathname = usePathname();
  const branch = params.get("branch_name") || project.default_branch;
  const file = useConfigFile(project, branch);
  const trail = [{ label: "Pipeline editor" }];
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
      <Breadcrumbs path={project.full_path} trail={trail} />
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h1 className="text-2xl font-semibold tracking-tight">
          Pipeline editor
        </h1>
        <label className="flex items-center gap-2 text-sm">
          <span className="font-medium">Branch</span>
          <span className="w-56">
            <RefSelect
              project={project}
              tags={false}
              value={branch}
              onChange={(value) => {
                router.push(
                  pathname + "?branch_name=" + encodeURIComponent(value),
                );
              }}
            />
          </span>
        </label>
      </div>
      {file.isPending ? (
        <Skeleton />
      ) : file.isError ? (
        <Retry error={file.error} refetch={file.refetch} />
      ) : (
        <EditorBody
          key={branch + ":" + String(file.dataUpdatedAt)}
          project={project}
          branch={branch}
          path={file.data.path}
          saved={file.data.content}
        />
      )}
    </div>
  );
}

function EditorBody({
  project,
  branch,
  path,
  saved,
}: {
  project: Project;
  branch: string;
  path: string;
  saved: string | undefined;
}) {
  const [content, setContent] = useState<string | undefined>(saved);
  const [tab, setTab] = useState<Tab>("edit");
  const editor = useRef<YamlEditorHandle>(null);
  const debounced = useDebounced(content);
  const lint = useLint(project, debounced, branch);
  // Typing outdates the shown result until the debounced lint answers.
  const stale = content !== debounced && content?.trim() !== "";
  // Positions refer to the text that was linted (the editor clamps them).
  const diagnostics = useMemo(
    () =>
      lint.data && debounced !== undefined
        ? lintDiagnostics(lint.data, debounced, path)
        : [],
    [lint.data, debounced, path],
  );
  const dirty = content !== undefined && content !== (saved ?? "");
  useUnsavedChanges(dirty);
  if (content === undefined)
    return (
      <Panel className="grid justify-items-center gap-3 py-12 text-center">
        <FileCode2 className="text-accent" size={36} aria-hidden />
        <h2 className="text-lg font-semibold">
          Configure a pipeline to automate your builds
        </h2>
        <p className="max-w-lg text-muted">
          There is no <code className="font-mono">{path}</code> on{" "}
          <code className="font-mono">{branch}</code> yet. Start from a
          template, validate it here, then commit it to the repository.
        </p>
        <div className="flex flex-wrap justify-center gap-2">
          <Button
            onClick={() => {
              setContent(STARTER);
            }}
          >
            Configure pipeline
          </Button>
          <CiConvertDialog
            project={project}
            dirty={false}
            onAccept={setContent}
            className=""
          />
        </div>
      </Panel>
    );
  const jump = (line: number, column?: number) => {
    setTab("edit");
    requestAnimationFrame(() => {
      editor.current?.goto(line, column);
    });
  };
  return (
    <div className="grid min-w-0 gap-4">
      <Panel className="grid gap-2 p-4 sm:p-4">
        <p className="text-sm">
          <code className="font-mono font-semibold">{path}</code> on{" "}
          <Link
            href={link(project, "blob", branch, path)}
            className="font-mono text-accent hover:underline"
          >
            {branch}
          </Link>
          {dirty && <span className="ml-2 text-muted">· unsaved changes</span>}
        </p>
        <LintStatus lint={lint} stale={stale} onJump={jump} path={path} />
      </Panel>
      <div className="flex flex-wrap items-end justify-between gap-3 border-b border-line">
        <nav
          aria-label="Pipeline editor tabs"
          className="flex min-w-0 gap-1 overflow-x-auto"
          role="tablist"
        >
          {TABS.map((item) => (
            <button
              key={item.value}
              type="button"
              role="tab"
              id={"editor-tab-" + item.value}
              aria-selected={tab === item.value}
              aria-controls="editor-panel"
              onClick={() => {
                setTab(item.value);
              }}
              className={cn(
                "shrink-0 border-b-2 px-2 py-2.5 font-medium",
                tab === item.value
                  ? "border-accent"
                  : "border-transparent text-muted hover:text-zinc-950 dark:hover:text-zinc-50",
              )}
            >
              {item.label}
            </button>
          ))}
        </nav>
        {tab === "edit" && (
          <div className="flex flex-wrap items-end gap-2">
            <CiConvertDialog
              project={project}
              dirty={dirty}
              onAccept={setContent}
            />
            <label className="mb-2 flex items-center gap-2 text-sm">
              <span>Template</span>
              <Select
                className="h-9 w-48"
                value=""
                onChange={(event) => {
                  const template = TEMPLATES.find(
                    (item) => item.name === event.target.value,
                  );
                  if (
                    template &&
                    (!dirty ||
                      window.confirm(
                        "Replace the configuration with the " +
                          template.name +
                          " template?",
                      ))
                  )
                    setContent(template.content);
                }}
              >
                <option value="" disabled>
                  Insert a template…
                </option>
                {TEMPLATES.map((item) => (
                  <option key={item.name}>{item.name}</option>
                ))}
              </Select>
            </label>
          </div>
        )}
      </div>
      <div
        id="editor-panel"
        role="tabpanel"
        aria-labelledby={"editor-tab-" + tab}
      >
        <div hidden={tab !== "edit"} className="grid gap-2">
          <div className="h-[min(65dvh,40rem)] overflow-hidden rounded-xl border border-line">
            <YamlEditor
              value={content}
              onChange={setContent}
              diagnostics={diagnostics}
              label={"Edit " + path}
              handle={editor}
            />
          </div>
          <p className="text-xs text-muted">
            Tab indents. Press Esc, then Tab, to move focus out of the editor.
          </p>
        </div>
        {tab === "visualize" && <Visualize result={lint.data} />}
        {tab === "validate" && <Validate result={lint.data} />}
        {tab === "merged" &&
          (lint.data?.merged_yaml ? (
            <pre
              aria-label="Merged configuration"
              className="overflow-x-auto rounded-xl border border-line bg-panel p-4 font-mono text-xs leading-5"
            >
              {lint.data.merged_yaml}
            </pre>
          ) : (
            <p className="text-muted">
              {lint.data && !lint.data.valid
                ? "Fix the errors to see the full configuration."
                : "Validating…"}
            </p>
          ))}
      </div>
      <Panel className="grid gap-3">
        <h2 className="font-semibold">Commit changes</h2>
        <p className="text-sm text-muted">
          Commit the configuration from your Git client: copy it, save it as{" "}
          <code className="font-mono">{path}</code> on{" "}
          <code className="font-mono">{branch}</code> and push. The push starts
          a pipeline.
        </p>
        <Button
          variant="outline"
          className="justify-self-start"
          onClick={() => {
            void navigator.clipboard
              .writeText(content)
              .then(() => toast.success("Configuration copied."));
          }}
        >
          <Copy />
          Copy configuration
        </Button>
      </Panel>
    </div>
  );
}

/** `/-/ci/lint` (GitLab's CI Lint tool). */
export function CiLint({ project }: { project: Project }) {
  const [content, setContent] = useState("");
  const [submitted, setSubmitted] = useState<string>();
  const lint = useQuery({
    queryKey: ["ci", project.id, "lint-tool", submitted],
    enabled: submitted !== undefined,
    staleTime: Infinity,
    queryFn: () =>
      read(
        api.POST("/api/v1/projects/{id}/ci/lint", {
          params: { path: { id: String(project.id) } },
          body: { content: submitted ?? "", ref: project.default_branch },
        }),
      ),
  });
  const editor = useRef<YamlEditorHandle>(null);
  const diagnostics = useMemo(
    () =>
      lint.data && submitted !== undefined
        ? lintDiagnostics(lint.data, submitted)
        : [],
    [lint.data, submitted],
  );
  if (!ciPermissions(project).run)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={[{ label: "CI Lint" }]} />
        <Alert>
          You need at least the Developer role to validate CI/CD configurations.
        </Alert>
      </div>
    );
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[
          { label: "Pipelines", href: projectLink(project, "pipelines") },
          { label: "CI Lint" },
        ]}
      />
      <h1 className="text-2xl font-semibold tracking-tight">
        Validate your CI/CD configuration
      </h1>
      <p className="text-muted">
        Checks the YAML against BiGit’s CI/CD rules, with includes resolved on{" "}
        <code className="font-mono">{project.default_branch}</code>.
      </p>
      <div className="h-[min(50dvh,28rem)] overflow-hidden rounded-xl border border-line">
        <YamlEditor
          value={content}
          onChange={setContent}
          diagnostics={diagnostics}
          label="CI/CD configuration to validate"
          handle={editor}
        />
      </div>
      <div className="flex gap-2">
        <Button
          disabled={!content.trim() || lint.isFetching}
          onClick={() => {
            setSubmitted(content);
            void lint.refetch();
          }}
        >
          {lint.isFetching ? "Validating…" : "Validate"}
        </Button>
        <Button
          variant="outline"
          onClick={() => {
            setContent("");
            setSubmitted(undefined);
          }}
        >
          Clear
        </Button>
      </div>
      {submitted !== undefined && (
        <LintStatus
          lint={lint}
          stale={false}
          onJump={(line, column) => {
            editor.current?.goto(line, column);
          }}
        />
      )}
      {lint.data?.valid && <Validate result={lint.data} />}
    </div>
  );
}
