import type { ReactNode } from "react";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type Models } from "@/lib/api/client";
import { makeUser } from "@/features/profile/testing";
import type { Project } from "@/features/issues/model";
import { MergeWidget } from "@/features/merge_requests/widget";
import { ciKeys, findCiConfig } from "./api";
import { AdminCiList } from "./admin";
import { CommitPipeline } from "./commit";
import { JobRow } from "./components";
import { PipelineDetail } from "./pipeline";
import { describeCron } from "./cron";
import {
  linkPath,
  needsLinks,
  neighbour,
  related,
  stageColumns,
  type GraphJob,
} from "./graph";
import { lintDiagnostics, lintStages, location } from "./lint";
import { LogModel } from "./log";
import { LogView } from "./log-view";
import {
  ciRoute,
  formatDuration,
  isActive,
  isFinished,
  maskableProblem,
  parsePipelineFilters,
  pipelineFilterSearch,
  STATUSES,
  statusKind,
  type Pipeline,
  type Runner,
  type StatusKind,
} from "./model";
import { autoMergeState, headPipeline } from "./mr";
import {
  ownsRunner,
  registrationCommands,
  Runners,
  runnerSchema,
  runnerState,
} from "./runners";
import { generalSchema, triggerExample } from "./settings";
import { PipelineMeta } from "./pipelines";
import { StatusBadge } from "./status";
import {
  MrTestSummary,
  PipelineTests,
  successRate,
  testDuration,
} from "./tests";
import { Variables, variableSchema, type VariableDraft } from "./variables";

const routerPush = vi.hoisted(() => vi.fn());
vi.mock("next/navigation", () => ({
  usePathname: () => "/eng/web/-/merge_requests/3",
  useSearchParams: () => new URLSearchParams(),
  useRouter: () => ({ push: routerPush, replace: vi.fn() }),
}));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const project: Project = {
  id: 7,
  namespace_id: 2,
  access_level: 30,
  visibility: "private",
  archived: false,
  merge_method: "merge",
  squash_option: "default_off",
  only_allow_merge_if_all_discussions_are_resolved: false,
  reset_approvals_on_push: true,
  remove_source_branch_after_merge: false,
  default_branch: "main",
  full_path: "eng/web",
  name: "Web",
};

function job(
  id: number,
  name: string,
  stage: string,
  position: number,
  extra: Partial<GraphJob> = {},
): GraphJob {
  return {
    id,
    name,
    stage,
    stage_position: position,
    status: "success",
    needs: null,
    allow_failure: false,
    when: "on_success",
    ...extra,
  };
}

describe("Admin CI/CD", () => {
  const pipeline: Models["AdminCiPipeline"] = {
    id: 31,
    ref: "main",
    sha: "a".repeat(40),
    status: "running",
    project_path: "eng/web",
    can_read: true,
    created_at: "2026-12-14T00:00:00Z",
    warnings: false,
    source: "push",
  };

  it("links readable pipelines and filters across projects", async () => {
    const get = vi
      .spyOn(api, "GET")
      .mockResolvedValueOnce({
        response: new Response(null),
        data: [
          pipeline,
          { ...pipeline, id: 30, project_path: "ops/app", can_read: false },
        ],
      })
      .mockResolvedValue({ response: new Response(null), data: [] });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <AdminCiList kind="pipelines" />
      </QueryClientProvider>,
    );
    expect(
      (await screen.findByRole("link", { name: "#31" })).getAttribute("href"),
    ).toBe("/eng/web/-/pipelines/31");
    expect(screen.getByText("ops/app")).toBeTruthy();
    expect(screen.queryByRole("link", { name: "#30" })).toBeNull();
    fireEvent.change(screen.getByLabelText("Filter by status"), {
      target: { value: "failed" },
    });
    expect(
      await screen.findByText("No pipelines match this status."),
    ).toBeTruthy();
    expect(get).toHaveBeenLastCalledWith("/api/v1/admin/ci/pipelines", {
      params: { query: { status: "failed", per_page: 50, cursor: undefined } },
    });
  });

  it("shows the runner and links the job and its pipeline", async () => {
    const item: Models["AdminCiJob"] = {
      ...pipeline,
      id: 52,
      pipeline_id: 31,
      stage: "test",
      name: "unit",
      runner_id: 2,
      runner_description: "docker",
      allow_failure: false,
    };
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(null),
      data: [item],
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <AdminCiList kind="jobs" />
      </QueryClientProvider>,
    );
    expect(
      (await screen.findByRole("link", { name: "unit #52" })).getAttribute(
        "href",
      ),
    ).toBe("/eng/web/-/jobs/52");
    expect(screen.getByRole("link", { name: "#31" }).getAttribute("href")).toBe(
      "/eng/web/-/pipelines/31",
    );
    expect(screen.getByText(/#2 docker/)).toBeTruthy();
  });

  it("separates occupied slots from connectivity and pause state", async () => {
    const runners = [
      { online: true, running_jobs: 1 },
      { online: true, running_jobs: 0 },
      { online: true, running_jobs: 0, paused: true },
      { online: false, running_jobs: 0 },
    ].map((fields, i) => ({
      ...fields,
      id: i + 1,
      max_concurrent: 4,
      executors: [],
      tag_list: [],
    }));
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(null),
      data: runners,
    });
    render(
      <QueryClientProvider client={new QueryClient()}>
        <Runners scope={{ kind: "instance" }} />
      </QueryClientProvider>,
    );
    expect(await screen.findByText("Busy · 1/4 slots used")).toBeTruthy();
    expect(screen.getByText("Free · 0/4 slots used")).toBeTruthy();
    expect(screen.getAllByText("Idle · 0/4 slots used")).toHaveLength(2);
  });
});

describe("status mapping", () => {
  const every: [string, StatusKind, string][] = [
    ["success", "success", "Passed"],
    ["failed", "failed", "Failed"],
    ["running", "running", "Running"],
    ["pending", "pending", "Pending"],
    ["created", "created", "Created"],
    ["canceled", "canceled", "Canceled"],
    ["skipped", "skipped", "Skipped"],
    ["manual", "manual", "Manual"],
    ["scheduled", "scheduled", "Delayed"],
    ["waiting_for_resource", "pending", "Pending"],
    ["preparing", "pending", "Pending"],
    ["something_new", "created", "Created"],
  ];
  it.each(every)("maps %s to %s", (status, kind, label) => {
    expect(statusKind(status)).toBe(kind);
    expect(STATUSES[kind].label).toBe(label);
  });

  it("shows passed with warnings and allowed failures as warnings", () => {
    expect(statusKind("success", { warnings: true })).toBe("warning");
    expect(statusKind("failed", { allowFailure: true })).toBe("warning");
    expect(statusKind("failed", { warnings: true })).toBe("failed");
  });

  it("separates active and finished statuses", () => {
    expect(isActive("running")).toBe(true);
    expect(isActive("manual")).toBe(false);
    expect(isFinished("canceled")).toBe(true);
    expect(isFinished("running")).toBe(false);
  });

  it.each(Object.keys(STATUSES) as StatusKind[])(
    "renders %s with an icon and text, never colour alone",
    (kind) => {
      render(<StatusBadge kind={kind} />);
      const badge = screen.getByText(STATUSES[kind].label);
      expect(badge.querySelector("svg")).not.toBeNull();
      expect(badge.textContent).toBe(STATUSES[kind].label);
    },
  );

  it("links a commit's newest pipeline by its status, and shows nothing without one", () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false, staleTime: Infinity } },
    });
    client.setQueryData(ciKeys.sha(project.id, "ab"), [
      { id: 12, status: "success", warnings: true },
    ]);
    client.setQueryData(ciKeys.sha(project.id, "cd"), []);
    render(
      <QueryClientProvider client={client}>
        <CommitPipeline project={project} sha="ab" />
        <CommitPipeline project={project} sha="cd" />
      </QueryClientProvider>,
    );
    const links = screen.getAllByRole("link");
    expect(links).toHaveLength(1);
    expect(links[0].getAttribute("aria-label")).toBe("Pipeline: warning");
    expect(links[0].getAttribute("href")).toBe("/eng/web/-/pipelines/12");
    expect(links[0].querySelector("[data-status=warning]")).not.toBeNull();
  });

  it("shows the commit title next to the commit, when there is one", () => {
    const pipeline = {
      ref: "main",
      tag: false,
      sha: "70d8e750".padEnd(40, "0"),
      commit_title: "Fix the watcher",
    } as Pipeline;
    const view = render(<PipelineMeta project={project} pipeline={pipeline} />);
    const title = screen.getByRole("link", { name: "Fix the watcher" });
    expect(title.getAttribute("href")).toBe(
      "/eng/web/-/commit/" + pipeline.sha,
    );
    expect(title.className).toContain("truncate");
    view.rerender(<PipelineMeta project={project} pipeline={pipeline} wrap />);
    expect(
      screen.getByRole("link", { name: "Fix the watcher" }).className,
    ).not.toContain("truncate");
    view.rerender(
      <PipelineMeta
        project={project}
        pipeline={{ ...pipeline, commit_title: null }}
      />,
    );
    expect(screen.getAllByRole("link")).toHaveLength(2);
  });

  it("opens the new attempt after retrying the viewed job from the sidebar, and marks old attempts", async () => {
    routerPush.mockClear();
    const failed = {
      id: 40,
      name: "deploy_backend",
      stage: "deploy",
      stage_position: 0,
      status: "failed",
      retried: false,
      allow_failure: false,
    } as unknown as Models["Job"];
    const old = { ...failed, id: 39, retried: true } as Models["Job"];
    const post = vi.spyOn(api, "POST").mockResolvedValue({
      data: { ...failed, id: 41, status: "pending" },
      response: new Response(null, { status: 201 }),
    });
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <QueryClientProvider client={client}>
        <ul>
          <JobRow project={project} job={failed} current />
          <JobRow project={project} job={old} />
        </ul>
      </QueryClientProvider>,
    );
    expect(screen.getAllByText("retried attempt")).toHaveLength(1);
    expect(
      screen.getAllByRole("button", { name: "Retry deploy_backend" }),
    ).toHaveLength(1);
    fireEvent.click(
      screen.getByRole("button", { name: "Retry deploy_backend" }),
    );
    await waitFor(() => {
      expect(routerPush).toHaveBeenCalledWith("/eng/web/-/jobs/41");
    });
    expect(post.mock.calls[0]?.[0]).toBe(
      "/api/v1/projects/{id}/jobs/{job_id}/retry",
    );
  });

  it("finds the configuration like the server: the configured file, then .gitlab-ci.yml", async () => {
    const files = (present: string[]) =>
      vi.spyOn(api, "GET").mockImplementation(((
        requested: string,
        init: { params: { path: { path?: string } } },
      ) =>
        Promise.resolve(
          requested.endsWith("/ci/settings")
            ? {
                response: new Response(null),
                data: { ci_config_path: "ci/main.yml" },
              }
            : present.includes(init.params.path.path ?? "")
              ? {
                  response: new Response(null),
                  data: { content: "" },
                }
              : { response: new Response(null, { status: 404 }), error: {} },
        )) as never);
    const maintainer = { ...project, access_level: 40 };
    files(["ci/main.yml", ".gitlab-ci.yml"]);
    expect((await findCiConfig(maintainer, "main")).path).toBe("ci/main.yml");
    vi.restoreAllMocks();
    files([".gitlab-ci.yml"]);
    const fallback = await findCiConfig(maintainer, "main");
    expect(fallback.path).toBe(".gitlab-ci.yml");
    expect(fallback.file).toBeDefined();
    // A Developer cannot read the settings: the default path is assumed.
    expect((await findCiConfig(project, "main")).path).toBe(".gitlab-ci.yml");
    vi.restoreAllMocks();
    files([]);
    expect(await findCiConfig(project, "main")).toEqual({
      path: ".bigit-ci.yml",
      file: undefined,
    });
  });

  it("formats durations like GitLab", () => {
    expect(formatDuration(5)).toBe("00:05");
    expect(formatDuration(65)).toBe("01:05");
    expect(formatDuration(3725)).toBe("01:02:05");
    expect(formatDuration(null)).toBe("");
  });
});

describe("test reports", () => {
  it("formats durations and success rates like GitLab", () => {
    expect(testDuration(0.25)).toBe("250ms");
    expect(testDuration(12.5)).toBe("12.5s");
    expect(testDuration(3)).toBe("3s");
    expect(testDuration(185)).toBe("3m 05s");
    expect(successRate(39, 40)).toBe("97.5%");
    expect(successRate(2, 3)).toBe("66.6%");
    expect(successRate(0, 0)).toBe("0%");
  });
});

describe("test report views", () => {
  const failing: Models["TestCase"] = {
    classname: "calc",
    execution_time: 0.25,
    job_id: 9,
    name: "parses <input>",
    status: "failed",
    suite_name: "calc",
    message: "unexpected token",
    system_output: "unexpected token\nat calc.rs:12",
  };
  function mountWith(path: string, data: unknown, node: ReactNode) {
    vi.spyOn(api, "GET").mockImplementation((requested: string) =>
      Promise.resolve(
        requested === path
          ? { response: new Response(null), data }
          : { response: new Response(null, { status: 404 }), error: {} },
      ),
    );
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(<QueryClientProvider client={client}>{node}</QueryClientProvider>);
  }

  it("shows totals, suites and failure output as text", async () => {
    mountWith(
      "/api/v1/projects/{id}/pipelines/{pipeline_id}/test_report",
      {
        total_count: 3,
        success_count: 1,
        failed_count: 2,
        error_count: 0,
        skipped_count: 0,
        total_time: 0.75,
        test_suites: [
          {
            name: "unit",
            build_ids: [9],
            total_count: 3,
            success_count: 1,
            failed_count: 2,
            error_count: 0,
            skipped_count: 0,
            total_time: 0.75,
            truncated: false,
            test_cases: [failing],
          },
        ],
      },
      <PipelineTests
        project={project}
        pipeline={pipeline({ status: "failed" })}
      />,
    );
    const suites = await screen.findByRole("table", { name: "Test suites" });
    expect(suites.textContent).toContain("unit");
    expect(screen.getByText("33.3%")).toBeTruthy();
    const item = within(
      screen.getByRole("list", { name: "Failed tests" }),
    ).getByRole("listitem");
    fireEvent.click(within(item).getByRole("button", { name: "View output" }));
    expect(item.querySelector("pre")?.textContent).toContain("at calc.rs:12");
    expect(item.querySelector("input")).toBeNull();
  });

  it("shows an empty state without reports", async () => {
    mountWith(
      "none",
      null,
      <PipelineTests project={project} pipeline={pipeline()} />,
    );
    expect(
      await screen.findByText("There are no test reports for this pipeline"),
    ).toBeTruthy();
  });

  it("summarizes new failures in the merge request", async () => {
    mountWith(
      "/api/v1/projects/{id}/merge_requests/{iid}/test_report_summary",
      {
        status: "parsed",
        new_failures_count: 1,
        existing_failures_count: 1,
        resolved_failures_count: 2,
        new_failures: [failing],
        total: {
          count: 40,
          success: 38,
          failed: 2,
          error: 0,
          skipped: 0,
          time: 3,
        },
      },
      <MrTestSummary project={project} mr={{ iid: 3, sha }} />,
    );
    const group = await screen.findByRole("group", { name: "Test summary" });
    expect(group.textContent).toContain(
      "1 new failed, 1 existing failed, 2 fixed, 40 total tests",
    );
    fireEvent.click(
      within(group).getByRole("button", { name: "Show new failures" }),
    );
    expect(
      within(group).getByRole("list", { name: "New failures" }).textContent,
    ).toContain("parses <input>");
  });
});

describe("routes and filters", () => {
  it.each([
    [["pipelines"], true],
    [["pipelines", "new"], true],
    [["pipelines", "12"], true],
    [["pipelines", "12", "builds"], true],
    [["pipelines", "12", "failures"], true],
    [["pipelines", "12", "test_report"], true],
    [["pipelines", "12", "nope"], false],
    [["pipelines", "x"], false],
    [["jobs", "5"], true],
    [["jobs", "5", "raw"], true],
    [["jobs", "5", "artifacts", "browse"], true],
    [["jobs", "5", "artifacts", "browse", "dist", "a.txt"], true],
    [["jobs", "5", "artifacts", "browse", ".."], false],
    [["pipeline_schedules"], true],
    [["pipeline_schedules", "new"], true],
    [["pipeline_schedules", "3", "edit"], true],
    [["ci", "editor"], true],
    [["ci", "lint"], true],
    [["settings", "ci_cd"], true],
    [["settings", "ci"], false],
  ])("checks %j", (route, valid) => {
    expect(ciRoute(route)).toBe(valid);
  });

  it("only allows CI/CD settings for groups", () => {
    expect(ciRoute(["settings", "ci_cd"], true)).toBe(true);
    expect(ciRoute(["pipelines"], true)).toBe(false);
  });

  it("round-trips pipeline filters through the URL", () => {
    const filters = parsePipelineFilters(
      new URLSearchParams("status=failed&ref=main&source=push&junk=1"),
    );
    expect(filters).toMatchObject({
      status: "failed",
      ref: "main",
      source: "push",
    });
    expect(
      parsePipelineFilters(new URLSearchParams(pipelineFilterSearch(filters))),
    ).toEqual(filters);
    expect(
      parsePipelineFilters(new URLSearchParams("status=bogus")).status,
    ).toBe(undefined);
  });
});

describe("pipeline graph", () => {
  const jobs = [
    job(1, "build", "build", 0),
    job(2, "test 10/10", "test", 1, { needs: ["build"] }),
    job(3, "test 2/10", "test", 1, { needs: ["build"] }),
    job(4, "lint", "test", 1, { needs: [] }),
    job(5, "deploy", "deploy", 2, { needs: ["test", "lint"] }),
    job(6, "pack: [linux, amd64]", "build", 0),
    job(7, "ship", "deploy", 2, { needs: ["pack"] }),
  ];

  it("orders stages and sorts jobs naturally", () => {
    const columns = stageColumns(jobs, [
      { name: "deploy", position: 2, status: "created" },
      { name: "empty", position: 3, status: "skipped" },
      { name: "build", position: 0, status: "success" },
      { name: "test", position: 1, status: "success" },
    ]);
    expect(columns.map((column) => column.name)).toEqual([
      "build",
      "test",
      "deploy",
    ]);
    expect(columns[1].jobs.map((item) => item.name)).toEqual([
      "lint",
      "test 2/10",
      "test 10/10",
    ]);
    expect(columns[0].status).toBe("success");
  });

  it("marks a stage with a failed allowed-to-fail job as passed with warnings", () => {
    const stageJobs = [
      job(1, "deploy_backend", "deploy", 0, {
        status: "failed",
        allow_failure: true,
      }),
      job(2, "deploy_gateway", "deploy", 0, { status: "success" }),
      job(3, "deploy_admin", "deploy", 0, { status: "manual" }),
      job(4, "verify", "verify", 1, { status: "success" }),
    ];
    const [deploy, verify] = stageColumns(stageJobs, [
      { name: "deploy", position: 0, status: "success" },
      { name: "verify", position: 1, status: "success" },
    ]);
    expect(deploy.warnings).toBe(true);
    expect(statusKind(deploy.status ?? "", { warnings: deploy.warnings })).toBe(
      "warning",
    );
    expect(verify.warnings).toBe(false);
    // The server's flag counts on its own too.
    expect(
      stageColumns(
        [job(5, "a", "s", 0, { status: "success" })],
        [{ name: "s", position: 0, status: "success", warnings: true }],
      )[0].warnings,
    ).toBe(true);
  });

  it("links needs to parallel and matrix jobs", () => {
    const links = needsLinks(jobs);
    expect(links).toEqual(
      expect.arrayContaining([
        { from: 1, to: 2 },
        { from: 1, to: 3 },
        { from: 2, to: 5 },
        { from: 3, to: 5 },
        { from: 4, to: 5 },
        { from: 6, to: 7 },
      ]),
    );
    expect(links).toHaveLength(6);
    expect([...related(links, 5)].sort()).toEqual([2, 3, 4, 5]);
  });

  it("draws forward curves and loops back within a stage", () => {
    const a = { left: 0, right: 100, top: 0, bottom: 20 };
    const b = { left: 200, right: 300, top: 40, bottom: 60 };
    expect(linkPath(a, b)).toBe("M 100 10 C 150 10, 150 50, 200 50");
    const below = { left: 0, right: 100, top: 40, bottom: 60 };
    expect(linkPath(a, below)).toBe("M 100 10 C 124 10, 124 50, 100 50");
  });

  it("moves focus with the arrow keys", () => {
    const columns = stageColumns(jobs);
    expect(neighbour(columns, { column: 0, row: 1 }, "ArrowRight")).toEqual({
      column: 1,
      row: 1,
    });
    expect(neighbour(columns, { column: 1, row: 2 }, "ArrowRight")).toEqual({
      column: 2,
      row: 1,
    });
    expect(neighbour(columns, { column: 0, row: 0 }, "ArrowLeft")).toEqual({
      column: 0,
      row: 0,
    });
    expect(neighbour(columns, { column: 1, row: 2 }, "ArrowDown")).toEqual({
      column: 1,
      row: 2,
    });
    expect(neighbour(columns, { column: 1, row: 2 }, "Home")).toEqual({
      column: 1,
      row: 0,
    });
  });
});

describe("cron preview", () => {
  it.each([
    ["0 4 * * *", "At 04:00, every day."],
    ["30 2 * * 1-5", "At 02:30, on Monday through Friday."],
    ["*/15 * * * *", "Every 15 minutes."],
    ["0 4 1 * *", "At 04:00, on day 1 of the month."],
    ["0 0 * 1,7 0", "At 00:00, on Sunday, in January and July."],
  ])("describes %s", (expression, text) => {
    expect(describeCron(expression)).toEqual({ valid: true, text });
  });

  it.each([
    "",
    "* * * *",
    "61 * * * *",
    "* 24 * * *",
    "*/0 * * * *",
    "a b c d e",
  ])("rejects %j", (expression) => {
    expect(describeCron(expression).valid).toBe(false);
  });
});

describe("lint mapping", () => {
  const text = "stages: [build]\nbuild:\n  script: make\n";
  it("maps errors and warnings to editor ranges", () => {
    const diagnostics = lintDiagnostics(
      {
        errors: [
          { message: "unknown key", path: "build", line: 3, column: 3 },
          { message: "file broken", path: "", file: "ci/other.yml", line: 9 },
        ],
        warnings: [{ message: "no rules", path: "", line: 99 }],
        includes: [
          { type: "local", location: "ci/other.yml", included_from: null },
        ],
      },
      text,
    );
    expect(diagnostics[0]).toMatchObject({
      severity: "error",
      from: text.indexOf("script"),
      to: text.indexOf("make") + 4,
      message: "build: unknown key",
    });
    // An included file's error marks the first line.
    expect(diagnostics[1]).toMatchObject({
      from: 0,
      to: 15,
      message: "ci/other.yml: file broken",
    });
    // Lines past the end clamp to the last (empty) line.
    expect(diagnostics[2]).toMatchObject({
      severity: "warning",
      from: text.length,
      to: text.length,
    });
  });

  it("treats the linted configuration file as the edited text", () => {
    const [own] = lintDiagnostics(
      {
        errors: [
          {
            message: "bad",
            path: "",
            file: ".bigit-ci.yml",
            line: 2,
            column: 1,
          },
        ],
        warnings: [],
        includes: [],
      },
      text,
      ".bigit-ci.yml",
    );
    expect(own).toMatchObject({ from: text.indexOf("build:"), message: "bad" });
  });

  it("formats locations and groups jobs into stages", () => {
    expect(location({ message: "x", path: "", line: 3, column: 5 })).toBe(
      "line 3, column 5",
    );
    expect(location({ message: "x", path: "" })).toBe("");
    const jobs = [
      { name: "a", stage: "build" },
      { name: "b", stage: "test" },
      { name: "c", stage: "build" },
    ] as Models["LintResult"]["jobs"];
    expect(
      lintStages(jobs).map((stage) => [stage.name, stage.jobs.length]),
    ).toEqual([
      ["build", 2],
      ["test", 1],
    ]);
  });
});

describe("inherited variables", () => {
  const entry = (key: string, extra: object = {}) => ({
    key,
    variable_type: "env_var",
    protected: false,
    masked: false,
    raw: true,
    environment_scope: "*",
    description: null,
    ...extra,
  });
  it("lists group variables read-only, flagged and linked to their group", async () => {
    vi.spyOn(api, "GET").mockImplementation(((path: string) =>
      Promise.resolve({
        response: new Response(),
        data: path.endsWith("/inherited_variables")
          ? [
              entry("SSH_KEY", { group_path: "eng" }),
              entry("SSH_IP", { group_path: "eng" }),
              entry("SSH_IP", { group_path: "eng/ops", can_reveal: true }),
              entry("OWN", { group_path: "eng" }),
            ]
          : [entry("OWN")],
      })) as never);
    render(
      <QueryClientProvider client={new QueryClient()}>
        <Variables scope={{ kind: "project", id: 7 }} />
      </QueryClientProvider>,
    );
    await screen.findByText("SSH_KEY");
    const rows = screen
      .getAllByRole("row")
      .slice(1)
      .map((row) => ({
        key: row.querySelector("code")?.textContent,
        group: row.querySelector("a")?.getAttribute("href"),
        overridden: row.textContent.includes("Overridden"),
        editable: !!row.querySelector("[aria-label^=Edit]"),
        reveal: !!row.querySelector("[aria-label^=Reveal]"),
      }));
    const eng = "/eng/-/settings/ci_cd";
    const ops = "/eng/ops/-/settings/ci_cd";
    expect(rows).toEqual([
      {
        key: "OWN",
        group: undefined,
        overridden: false,
        editable: true,
        reveal: true,
      },
      // Only Maintainers of the group that defines a variable can reveal it.
      {
        key: "SSH_IP",
        group: ops,
        overridden: false,
        editable: false,
        reveal: true,
      },
      {
        key: "SSH_KEY",
        group: eng,
        overridden: false,
        editable: false,
        reveal: false,
      },
      {
        key: "SSH_IP",
        group: eng,
        overridden: true,
        editable: false,
        reveal: false,
      },
      {
        key: "OWN",
        group: eng,
        overridden: true,
        editable: false,
        reveal: false,
      },
    ]);
  });

  it("reveals a value with the account password only, every time", async () => {
    vi.spyOn(api, "GET").mockImplementation(((path: string) =>
      Promise.resolve({
        response: new Response(),
        data: path.endsWith("/inherited_variables")
          ? [entry("SHARED", { group_path: "eng/ops", can_reveal: true })]
          : [entry("TOKEN", { environment_scope: "production" })],
      })) as never);
    const post = vi.spyOn(api, "POST").mockImplementation(((
      _path: string,
      options: { body: { password: string } },
    ) =>
      Promise.resolve(
        options.body.password === "right one"
          ? { response: new Response(), data: { value: "line 1\nline 2" } }
          : {
              response: new Response(null, { status: 401 }),
              error: { code: "wrong_password" },
            },
      )) as never);
    render(
      <QueryClientProvider client={new QueryClient()}>
        <Variables scope={{ kind: "project", id: 7 }} />
      </QueryClientProvider>,
    );
    const open = async (key: string) => {
      fireEvent.click(
        await screen.findByRole("button", { name: "Reveal value of " + key }),
      );
      return screen.getByRole("dialog");
    };
    const submit = (dialog: HTMLElement, password: string) => {
      fireEvent.change(within(dialog).getByLabelText("Current password"), {
        target: { value: password },
      });
      fireEvent.click(
        within(dialog).getByRole("button", { name: "Reveal value" }),
      );
    };
    let dialog = await open("TOKEN");
    fireEvent.click(
      within(dialog).getByRole("button", { name: "Reveal value" }),
    );
    submit(dialog, "wrong one");
    expect(await within(dialog).findByRole("alert")).toHaveProperty(
      "textContent",
      "The password is incorrect.",
    );
    expect(screen.queryByText(/line 1/)).toBeNull();
    submit(dialog, "right one");
    expect(
      (await within(dialog).findByLabelText("Value of TOKEN")).textContent,
    ).toBe("line 1\nline 2");
    expect(within(dialog).queryByLabelText("Current password")).toBeNull();
    expect(post.mock.lastCall).toEqual([
      "/api/v1/projects/{id}/variables/{key}/reveal",
      {
        params: {
          path: { id: "7", key: "TOKEN" },
          query: { environment_scope: "production" },
        },
        body: { password: "right one" },
      },
    ]);
    // Closing forgets the value; the next one needs the password again.
    fireEvent.click(
      within(dialog).getAllByRole("button", { name: "Close" })[0],
    );
    expect(screen.queryByText(/line 1/)).toBeNull();
    dialog = await open("SHARED");
    expect(within(dialog).queryByLabelText("Value of SHARED")).toBeNull();
    submit(dialog, "right one");
    await within(dialog).findByLabelText("Value of SHARED");
    expect(post.mock.lastCall?.[0]).toBe(
      "/api/v1/groups/{id}/variables/{key}/reveal",
    );
    expect(post.mock.lastCall?.[1]).toHaveProperty("params.path.id", "eng/ops");
  });
});

describe("variables", () => {
  const draft = (extra: Partial<VariableDraft> = {}): VariableDraft => ({
    key: "DEPLOY_TOKEN",
    value: "s3cr3t-value",
    variable_type: "env_var",
    environment_scope: "*",
    protected: false,
    masked: false,
    expand: true,
    description: "",
    ...extra,
  });
  const issues = (editing: boolean, extra: Partial<VariableDraft>) => {
    const result = variableSchema(editing).safeParse(draft(extra));
    return result.success ? [] : result.error.issues.map((i) => i.message);
  };

  it("accepts a valid variable", () => {
    expect(issues(false, {})).toEqual([]);
  });
  it("validates the key", () => {
    expect(issues(false, { key: "BAD KEY" })[0]).toMatch(/Keys can contain/);
    expect(issues(false, { key: "" })).not.toEqual([]);
  });
  it("requires a value on create but keeps it on edit", () => {
    expect(issues(false, { value: "" })).toEqual(["Enter a value."]);
    expect(issues(true, { value: "" })).toEqual([]);
  });
  it("applies the server's masked-value rule", () => {
    expect(issues(false, { masked: true, value: "short" })[0]).toMatch(
      /at least 8/,
    );
    expect(issues(false, { masked: true, value: "has space here" })[0]).toMatch(
      /without spaces/,
    );
    expect(issues(false, { masked: true, value: "dollar$sign" })[0]).toMatch(
      /can contain only/,
    );
    // Raw (not expanded) values may contain other characters.
    expect(
      issues(false, { masked: true, expand: false, value: "dollar$sign" }),
    ).toEqual([]);
    expect(maskableProblem("abc:def/ghi@jk", false)).toBeUndefined();
  });
  it("needs an environment scope", () => {
    expect(issues(false, { environment_scope: " " })[0]).toMatch(
      /environment scope/,
    );
  });
});

describe("runners and settings", () => {
  const now = Date.parse("2026-12-14T12:00:00Z");
  it.each([
    [{ online: true, contacted_at: "2026-12-14T11:59:00Z" }, "online"],
    [{ online: false, contacted_at: "2026-12-13T12:00:00Z" }, "offline"],
    [{ online: false, contacted_at: "2026-12-01T12:00:00Z" }, "stale"],
    [{ online: false, contacted_at: null }, "never"],
  ] as const)("classifies %j", (runner, state) => {
    expect(
      runnerState({ ...runner, created_at: "2026-12-12T00:00:00Z" }, now),
    ).toBe(state);
  });

  it("manages only the scope's own runners", () => {
    const project = { kind: "project", id: 7 } as const;
    expect(ownsRunner(project, { runner_type: "project_type" })).toBe(true);
    expect(ownsRunner(project, { runner_type: "instance_type" })).toBe(false);
    expect(
      ownsRunner({ kind: "group", id: 2 }, { runner_type: "group_type" }),
    ).toBe(true);
    expect(
      ownsRunner({ kind: "instance" }, { runner_type: "project_type" }),
    ).toBe(true);
  });

  it("never puts the registration token on the command line", () => {
    const commands = registrationCommands("https://bigit.example.org");
    expect(commands).toContain("--registration-token-file");
    expect(commands).toContain("umask 077");
    expect(commands).not.toMatch(/--registration-token\s/);
    expect(commands).toContain("--url https://bigit.example.org");
  });

  it.each([
    [{ kind: "instance" } as const, 2 as const, "Instance runners"],
    [
      { kind: "project", id: 7 } as const,
      3 as const,
      "Assigned project runners",
    ],
    [{ kind: "group", id: 2 } as const, undefined, "Group runners"],
  ])(
    "keeps the heading order for %j at level %s",
    async (scope, headingLevel, listTitle) => {
      const runner: Runner = {
        id: 4,
        description: "build-01",
        runner_type: scope.kind + "_type",
        access_level: "not_protected",
        created_at: "2026-12-14T00:00:00Z",
        executors: ["docker"],
        locked: false,
        max_concurrent: 1,
        online: true,
        paused: false,
        run_untagged: true,
        tag_list: [],
        token_prefix: "glrt-",
      };
      vi.spyOn(api, "GET").mockResolvedValue({
        response: new Response(null),
        data: [runner],
      });
      const client = new QueryClient({
        defaultOptions: { queries: { retry: false } },
      });
      const level = headingLevel ?? 3;
      // As on the pages: the admin page's h1 directly, the CI/CD settings
      // page's h1 and then the h2 of the "Runners" settings block.
      render(
        <QueryClientProvider client={client}>
          <h1>Page</h1>
          {level === 3 && <h2>Runners</h2>}
          <Runners scope={scope} headingLevel={headingLevel} />
        </QueryClientProvider>,
      );
      expect(
        await screen.findByRole("heading", { level, name: listTitle }),
      ).toBeTruthy();
      expect(
        screen.getByRole("heading", { level, name: /^Register a / }),
      ).toBeTruthy();
      const levels = screen
        .getAllByRole("heading")
        .map((heading) => Number(heading.tagName.slice(1)));
      expect(levels).toEqual(level === 2 ? [1, 2, 2] : [1, 2, 3, 3]);
      // axe heading-order: a heading is at most one level below the previous.
      levels.forEach((value, index) => {
        if (index > 0) expect(value).toBeLessThanOrEqual(levels[index - 1] + 1);
      });
    },
  );

  it("keeps the trigger token out of the URL", () => {
    const example = triggerExample("https://bigit.example.org", 7, "main");
    const url = /https:\/\/\S+/.exec(example)?.[0] ?? "";
    expect(url).toBe(
      "https://bigit.example.org/api/v1/projects/7/trigger/pipeline",
    );
    expect(url).not.toMatch(/token/i);
    expect(example).toContain("$TRIGGER_TOKEN");
  });

  it("parses runner tags and the general settings", () => {
    const runner = runnerSchema.safeParse({
      description: "build-01",
      tag_list: "docker, linux,docker,",
      run_untagged: false,
      access_level: "not_protected",
      maximum_timeout: "",
    });
    expect(runner.success && runner.data.tag_list).toEqual(["docker", "linux"]);
    const general = (ci_config_path: string, timeout: string) =>
      generalSchema.safeParse({
        ci_config_path,
        build_timeout: timeout,
        auto_cancel_pending_pipelines: true,
      }).success;
    expect(general(".bigit-ci.yml", "60")).toBe(true);
    expect(general("", "60")).toBe(false);
    expect(general("../x.yml", "60")).toBe(false);
    expect(general("/abs.yml", "60")).toBe(false);
    expect(general(".bigit-ci.yml", "5")).toBe(false);
  });
});

describe("log viewer", () => {
  it("shows lines appended after the first render", () => {
    const model = new LogModel();
    model.append("first line\n");
    const { rerender } = render(
      <LogView model={model} version={model.version} running />,
    );
    expect(
      screen.getByRole("region", { name: "Job log" }).textContent,
    ).toContain("first line");
    model.append("second line\n");
    rerender(<LogView model={model} version={model.version} running />);
    expect(
      screen.getByRole("region", { name: "Job log" }).textContent,
    ).toContain("second line");
  });

  it("follows #L deep links, also on hash changes", async () => {
    const model = new LogModel();
    model.append("one\ntwo\nthree\n");
    render(<LogView model={model} version={model.version} running={false} />);
    window.location.hash = "#L2";
    window.dispatchEvent(new HashChangeEvent("hashchange"));
    await waitFor(() => {
      expect(
        document.querySelector("[data-line='2']")?.getAttribute("aria-current"),
      ).toBe("location");
    });
    window.location.hash = "";
  });

  it("renders a 5 MB log as a bounded window of text nodes", () => {
    const model = new LogModel();
    const line = "\u001b[32mok\u001b[0m step <b>not html</b> " + "x".repeat(60);
    const lines: string[] = [];
    lines.push("section_start:1700000000:build\r\u001b[0KBuilding");
    const count = Math.ceil((5 * 1024 * 1024) / (line.length + 1));
    for (let i = 0; i < count; i++) lines.push(line);
    lines.push("section_end:1700000065:build\r\u001b[0K");
    model.append(lines.join("\n") + "\n");
    model.finish();
    expect(model.length).toBeGreaterThan(50000);
    const started = performance.now();
    const { container } = render(
      <LogView model={model} version={model.version} running={false} />,
    );
    expect(performance.now() - started).toBeLessThan(3000);
    const rows = container.querySelectorAll("[data-line]");
    expect(rows.length).toBeGreaterThan(0);
    expect(rows.length).toBeLessThan(200);
    // Markup in the log stays text.
    expect(container.querySelector("b")).toBeNull();
    expect(container.textContent).toContain("<b>not html</b>");
    expect(screen.getByText("01:05")).toBeTruthy();
  });
});

const ada = { id: 4, username: "ada", name: "Ada Lovelace" };
const sha = "h".repeat(40);
function pipeline(extra: Partial<Pipeline> = {}): Pipeline {
  return {
    id: 41,
    iid: 3,
    project_id: 7,
    ref: "greet",
    sha,
    source: "push",
    status: "running",
    tag: false,
    protected: false,
    warnings: false,
    created_at: "2026-12-14T10:00:00Z",
    updated_at: "2026-12-14T10:00:00Z",
    stages: [
      { name: "build", position: 0, status: "success" },
      { name: "test", position: 1, status: "running" },
    ],
    ...extra,
  };
}
function note(body: string, id: number): Models["Discussion"] {
  return {
    id,
    individual_note: true,
    resolvable: false,
    resolved: false,
    notes: [
      {
        id,
        discussion_id: id,
        author: ada,
        award_emoji: [],
        body,
        body_html: body,
        created_at: "2026-12-14T10:0" + String(id) + ":00Z",
        updated_at: "2026-12-14T10:0" + String(id) + ":00Z",
        system: true,
        system_action: "merge_when_pipeline_succeeds",
      },
    ],
  };
}

describe("merge request pipeline", () => {
  it("picks the head pipeline and reads the auto-merge state", () => {
    const old = pipeline({ id: 1, sha: "o".repeat(40) });
    expect(headPipeline([old, pipeline()], sha)?.id).toBe(41);
    expect(headPipeline([old], sha)?.id).toBe(1);
    expect(headPipeline([], sha)).toBeUndefined();
    expect(autoMergeState([note("enabled an automatic merge", 1)])?.by).toBe(
      ada,
    );
    expect(
      autoMergeState([
        note("enabled an automatic merge", 1),
        note("canceled the automatic merge", 2),
      ]),
    ).toBeUndefined();
  });

  const mr: Models["MergeRequest"] = {
    id: 300,
    iid: 3,
    project_id: 7,
    source_project_id: 7,
    target_project_id: 7,
    title: "Add greeting",
    description: "",
    description_html: "",
    state: "opened",
    draft: false,
    author: ada,
    assignees: [],
    reviewers: [],
    labels: [],
    milestone: null,
    award_emoji: [],
    blocking_discussions_resolved: true,
    has_conflicts: false,
    merge_status: "can_be_merged",
    sha,
    diff_refs: {
      base_sha: "b".repeat(40),
      start_sha: "s".repeat(40),
      head_sha: sha,
    },
    should_remove_source_branch: true,
    squash: false,
    source_branch: "greet",
    target_branch: "main",
    created_at: "2026-12-01T10:00:00Z",
    updated_at: "2026-12-01T10:00:00Z",
    upvotes: 0,
    downvotes: 0,
    user_notes_count: 0,
    references: { short: "!3", full: "eng/web!3" },
  };
  const ok = <T,>(data: T) => ({ response: new Response(null), data });
  function setup(
    head: Pipeline | undefined,
    discussions: Models["Discussion"][] = [],
  ) {
    const checks = [
      { name: "not_open", status: "success", message: "" },
      head && head.status !== "success"
        ? {
            name: "ci_must_pass",
            status: "failed",
            message: "Pipeline must succeed",
          }
        : { name: "ci_must_pass", status: "success", message: "" },
    ];
    vi.spyOn(api, "GET").mockImplementation((path: string) => {
      const routes: Record<string, unknown> = {
        "/api/v1/projects/{id}/merge_requests/{iid}/pipelines": head
          ? [head]
          : [],
        "/api/v1/projects/{id}/merge_requests/{iid}/discussions": discussions,
        "/api/v1/projects/{id}/merge_requests/{iid}/approvals": {
          approvals_left: 0,
          approvals_required: 0,
          approved: true,
          approved_by: [],
          user_can_approve: false,
          user_has_approved: false,
        },
        "/api/v1/projects/{id}/merge_requests/{iid}/mergeability": {
          checks,
          conflicts: [],
          default_merge_commit_message: "Merge",
          default_squash_commit_message: "Add greeting",
          detailed_merge_status: checks.some((c) => c.status === "failed")
            ? "ci_must_pass"
            : "mergeable",
          merge_method: "merge",
          mergeable: !checks.some((c) => c.status === "failed"),
          sha,
          squash_option: "default_off",
          user_can_merge: true,
        },
      };
      return Promise.resolve(ok(routes[path] ?? []));
    });
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false, staleTime: Infinity } },
    });
    client.setQueryData(["user"], makeUser({ id: 4 }));
    render(
      <QueryClientProvider client={client}>
        <MergeWidget project={project} mr={mr} me={4} />
      </QueryClientProvider>,
    );
  }
  const widget = () =>
    screen.getByRole("region", { name: "Merge request status" });
  const group = () =>
    within(widget()).findByRole("group", { name: "Pipeline" });

  it("offers merge when pipeline succeeds while the pipeline runs", async () => {
    setup(pipeline());
    expect((await group()).textContent).toMatch(/Pipeline #41 running/);
    await within(await group()).findByRole("list", {
      name: "Stages of pipeline #41",
    });
    const post = vi.spyOn(api, "POST").mockResolvedValue({
      response: new Response(null, { status: 204 }),
    });
    fireEvent.click(
      await within(widget()).findByRole("button", {
        name: "Merge when pipeline succeeds",
      }),
    );
    await waitFor(() => {
      expect(post).toHaveBeenCalledWith(
        "/api/v1/projects/{id}/merge_requests/{iid}/merge_when_pipeline_succeeds",
        expect.anything(),
      );
    });
    expect(
      within(widget()).getAllByText("Pipeline must succeed").length,
    ).toBeGreaterThan(0);
  });

  it("shows who set auto-merge and lets them cancel it", async () => {
    setup(pipeline(), [
      note("enabled an automatic merge when the pipeline succeeds", 1),
    ]);
    expect(
      (await within(widget()).findByText(/to be merged automatically/))
        .textContent,
    ).toContain("Ada Lovelace");
    within(widget()).getByRole("button", { name: "Cancel auto-merge" });
    expect(
      within(widget()).queryByRole("button", {
        name: "Merge when pipeline succeeds",
      }),
    ).toBeNull();
  });

  it("does not offer auto-merge for a failed pipeline", async () => {
    setup(pipeline({ status: "failed" }));
    expect((await group()).textContent).toMatch(/Pipeline #41 failed/);
    within(await group()).getByRole("img", { name: "Failed" });
    expect(
      within(widget()).queryByRole("button", {
        name: "Merge when pipeline succeeds",
      }),
    ).toBeNull();
  });

  it("shows a passed pipeline and no pipeline section without pipelines", async () => {
    setup(pipeline({ status: "success", duration: 65 }));
    expect((await group()).textContent).toMatch(/passed.*in 01:05/);
    cleanup();
    vi.restoreAllMocks();
    setup(undefined);
    await within(widget()).findByRole("button", { name: "Merge" });
    expect(
      within(widget()).queryByRole("group", { name: "Pipeline" }),
    ).toBeNull();
  });
});

describe("tab title", () => {
  it("names a pipeline page by its number", () => {
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(null, { status: 404 }),
      error: {},
    });
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <QueryClientProvider client={client}>
        <PipelineDetail project={project} id={4} tab="pipeline" />
      </QueryClientProvider>,
    );
    expect(document.title).toBe("Pipeline #4 · Pipelines · eng / web · BGit");
  });
});
