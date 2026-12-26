import type { ReactNode } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api } from "@/lib/api/client";
import { aiKeys, useTaskLog } from "./api";
import {
  AiActionButton,
  AiChip,
  AiGenerateButton,
  AiStatusBadge,
  BotChip,
} from "./components";
import { DescriptionGenerator, BotDraftNotice } from "./mr";
import {
  AI_KINDS,
  aiRoute,
  aiStatus,
  applyDecision,
  canStart,
  formatCost,
  isBot,
  keepDraft,
  parseResult,
  resultLinks,
  taskPermissions,
  type AiKind,
  type AiTask,
  type ProjectAiSettings,
} from "./model";

vi.mock("next/navigation", () => ({
  usePathname: () => "/eng/web/-/merge_requests/3",
  useSearchParams: () => new URLSearchParams(),
  useRouter: () => ({ push: vi.fn() }),
}));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const settings = (
  extra: Partial<ProjectAiSettings> = {},
): ProjectAiSettings => ({
  enabled: true,
  available: true,
  auto_review: false,
  backends: ["claude"],
  effective_backend: "claude",
  kinds: [...AI_KINDS],
  can_chat: true,
  deploy_jobs: [],
  deploy_default: false,
  preview_available: true,
  ...extra,
});

const project = (access_level: number, archived = false) => ({
  id: 7,
  full_path: "eng/web",
  access_level,
  archived,
});

const task = (extra: Partial<AiTask> = {}): AiTask => ({
  id: 41,
  project_id: 7,
  kind: "mr_description",
  backend: "claude",
  status: "queued",
  trigger: "api",
  target_type: "project",
  requested_by: { id: 4, name: "Ada Lovelace", username: "ada" },
  links: [],
  created_at: "2026-12-01T10:00:00Z",
  job_id: 900,
  ...extra,
});

function mount(node: ReactNode, data?: ProjectAiSettings) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  if (data) client.setQueryData(aiKeys.settings(7), data);
  render(<QueryClientProvider client={client}>{node}</QueryClientProvider>);
  return client;
}

describe("visibility", () => {
  // availability × role × kind
  const cases: [
    string,
    ProjectAiSettings | undefined,
    number,
    AiKind,
    boolean,
  ][] = [
    ["available, Developer, allowed kind", settings(), 30, "mr_review", true],
    ["available, Maintainer", settings(), 40, "mr_review", true],
    ["available, Reporter", settings(), 20, "mr_review", false],
    ["available, Guest", settings(), 10, "mr_review", false],
    ["not loaded", undefined, 40, "mr_review", false],
    ["paused or off", settings({ available: false }), 50, "mr_review", false],
    [
      "kind not allowed",
      settings({ kinds: ["triage"] }),
      40,
      "mr_review",
      false,
    ],
    ["other kind allowed", settings({ kinds: ["triage"] }), 40, "triage", true],
  ];
  it.each(cases)("canStart: %s", (_, data, level, kind, expected) => {
    expect(canStart(data, project(level), kind)).toBe(expected);
  });
  it("hides every action in an archived project", () => {
    expect(canStart(settings(), project(50, true), "mr_review")).toBe(false);
  });
  it.each(cases)("AiActionButton: %s", (_, data, level, kind, expected) => {
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response("[]"),
      data: [],
    });
    mount(
      <AiActionButton
        project={project(level)}
        kind={kind}
        target={{ type: "merge_request", id: 3 }}
        label="Run it"
      />,
      data,
    );
    expect(screen.queryByRole("button", { name: "Run it" }) !== null).toBe(
      expected,
    );
  });
  it.each(cases)("AiGenerateButton: %s", (_, data, level, kind, expected) => {
    mount(
      <AiGenerateButton
        project={project(level)}
        kind={kind === "mr_review" ? "mr_description" : "triage"}
        request={{ target_type: "project" }}
        label="Generate"
        onResult={vi.fn()}
      />,
      data &&
        settings({
          ...data,
          kinds: data.kinds.map((k) =>
            k === "mr_review" ? "mr_description" : k,
          ),
        }),
    );
    expect(screen.queryByRole("button", { name: "Generate" }) !== null).toBe(
      expected,
    );
  });
  it("offers a backend menu when several backends are offered", () => {
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response("[]"),
      data: [],
    });
    mount(
      <AiActionButton
        project={project(30)}
        kind="mr_review"
        target={{ type: "merge_request", id: 3 }}
        label="AI review"
      />,
      settings({ backends: ["claude", "codex"] }),
    );
    expect(
      screen.getByRole("button", { name: "AI review: choose the AI backend" }),
    ).toBeDefined();
  });
});

describe("task status and permissions", () => {
  it("maps every status to a label and a CI status icon", () => {
    expect(aiStatus("queued")).toEqual({ label: "Queued", kind: "pending" });
    expect(aiStatus("running")).toEqual({ label: "Running", kind: "running" });
    expect(aiStatus("succeeded")).toEqual({
      label: "Succeeded",
      kind: "success",
    });
    expect(aiStatus("failed")).toEqual({ label: "Failed", kind: "failed" });
    expect(aiStatus("canceled")).toEqual({
      label: "Canceled",
      kind: "canceled",
    });
    expect(aiStatus("exploded").label).toBe("exploded");
  });
  it("shows the status as an icon and text", () => {
    render(<AiStatusBadge status="failed" />);
    expect(screen.getByText("Failed")).toBeDefined();
  });
  it("lets the requester or a Developer cancel, and Developers retry", () => {
    const active = task({ status: "running" });
    expect(taskPermissions(project(20), 4, active)).toEqual({
      cancel: true,
      retry: false,
    });
    expect(taskPermissions(project(20), 5, active)).toEqual({
      cancel: false,
      retry: false,
    });
    expect(taskPermissions(project(30), 5, active).cancel).toBe(true);
    const done = task({ status: "failed" });
    expect(taskPermissions(project(30), 5, done)).toEqual({
      cancel: false,
      retry: true,
    });
    expect(taskPermissions(project(20), 4, done).retry).toBe(false);
    expect(taskPermissions(project(40, true), 4, done).retry).toBe(false);
  });
  it("routes the AI pages", () => {
    expect(aiRoute(["ai", "tasks"])).toBe(true);
    expect(aiRoute(["ai", "tasks", "12"])).toBe(true);
    expect(aiRoute(["settings", "ai"])).toBe(true);
    expect(aiRoute(["ai", "tasks", "x"])).toBe(false);
    expect(aiRoute(["ai"])).toBe(false);
  });
  it("validates results and ignores malformed ones", () => {
    expect(
      parseResult("mr_description", { title: "T", description: "D" }),
    ).toMatchObject({ title: "T", description: "D" });
    expect(parseResult("mr_description", { title: 3 })).toBeUndefined();
    expect(parseResult("ci_convert", null)).toBeUndefined();
  });
  it("links results and counts comments", () => {
    const { links, comments } = resultLinks(
      project(30),
      task({
        kind: "mr_review",
        target_type: "merge_request",
        target_id: 3,
        links: [
          { type: "note", id: 1 },
          { type: "note", id: 2 },
          { type: "merge_request", iid: 9 },
        ],
      }),
    );
    expect(comments).toBe(2);
    expect(links.map((link) => link.href)).toContain(
      "/eng/web/-/merge_requests/9",
    );
    expect(links.map((link) => link.label)).toEqual([
      "Comment on !3 (1)",
      "Comment on !3 (2)",
      "Merge request !9",
    ]);
  });
  it("formats costs", () => {
    expect(formatCost(undefined)).toBe("");
    expect(formatCost(0.01234)).toContain("0.0123");
  });
});

describe("AI chip", () => {
  it("marks content by the bot, with text", () => {
    render(<BotChip user={{ username: "bigit-bot" }} />);
    expect(screen.getByText("AI")).toBeDefined();
    expect(screen.getByText(/written by the AI assistant/)).toBeDefined();
  });
  it("marks nobody else", () => {
    const { container } = render(<BotChip user={{ username: "ada" }} />);
    expect(container.textContent).toBe("");
    expect(isBot({ username: "bigit-bot-2" })).toBe(false);
  });
  it("renders standalone", () => {
    render(<AiChip />);
    expect(screen.getByTitle(/AI assistant/)).toBeDefined();
  });
  it("tells reviewers a bot draft needs a human to mark it ready", () => {
    render(
      <BotDraftNotice
        mr={{
          iid: 3,
          state: "opened",
          draft: true,
          author: { username: "bigit-bot" },
        }}
      />,
    );
    expect(screen.getByRole("note").textContent).toMatch(/marks it as ready/);
  });
});

describe("generate description", () => {
  it("applies into a pristine form, asks first in a dirty one", () => {
    expect(
      applyDecision({ description: "", pristine: { description: "" } }),
    ).toBe("apply");
    expect(
      applyDecision({
        description: "Saved",
        pristine: { description: "Saved" },
      }),
    ).toBe("apply");
    expect(
      applyDecision({ description: "Typed", pristine: { description: "" } }),
    ).toBe("confirm");
    expect(
      applyDecision({
        title: "Mine",
        description: "",
        pristine: { description: "" },
      }),
    ).toBe("confirm");
  });
  it("keeps the draft prefix of a draft merge request", () => {
    expect(keepDraft("Add login", true)).toBe("Draft: Add login");
    expect(keepDraft("[Draft] Add login", false)).toBe("Add login");
    expect(keepDraft("Draft: Add login", true)).toBe("Draft: Add login");
  });

  async function generate(current: { title?: string; description: string }) {
    const post = vi.spyOn(api, "POST").mockResolvedValue({
      response: new Response(null, { status: 201 }),
      data: task({ status: "queued" }),
    });
    const onApply = vi.fn();
    const client = mount(
      <DescriptionGenerator
        project={project(30)}
        request={{ target_type: "merge_request", target_id: 3 }}
        current={current}
        pristine={{ description: "" }}
        onApply={onApply}
      />,
      settings(),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Generate description" }),
    );
    await waitFor(() => {
      expect(post).toHaveBeenCalledOnce();
    });
    expect(post.mock.calls[0][1]).toMatchObject({
      body: {
        kind: "mr_description",
        target_type: "merge_request",
        target_id: 3,
      },
    });
    await screen.findByText(/waiting for an agent runner/);
    act(() => {
      client.setQueryData(
        aiKeys.task(7, 41),
        task({
          status: "succeeded",
          result: {
            title: "Add login",
            description: "Adds a login form.",
          } as never,
        }),
      );
    });
    return onApply;
  }

  it("fills a pristine form without asking", async () => {
    const onApply = await generate({ description: "" });
    await waitFor(() => {
      expect(onApply).toHaveBeenCalledWith(
        expect.objectContaining({
          title: "Add login",
          description: "Adds a login form.",
        }),
      );
    });
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("asks before overwriting text the user typed", async () => {
    const onApply = await generate({ description: "My own words" });
    const dialog = await screen.findByRole("alertdialog");
    expect(dialog.textContent).toMatch(/Replace your text/);
    expect(onApply).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Keep my text" }));
    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(onApply).not.toHaveBeenCalled();
  });

  it("replaces the text when the user confirms", async () => {
    const onApply = await generate({ description: "My own words" });
    fireEvent.click(await screen.findByRole("button", { name: "Replace" }));
    expect(onApply).toHaveBeenCalledOnce();
  });
});

describe("useTaskLog", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });
  it("reads a running log every 2 s while live updates do not carry it", async () => {
    // jsdom has no EventSource, so no stream carries `job:900`.
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const text = (body: string) =>
      ({ data: body, response: new Response(body) }) as never;
    const get = vi
      .spyOn(api, "GET")
      .mockResolvedValueOnce(text("Cloning\n"))
      .mockResolvedValue(text("Cloning\nReviewing\n"));
    const { result, rerender } = renderHook(
      ({ status }: { status: AiTask["status"] }) =>
        useTaskLog({ id: 7 }, task({ status })),
      { initialProps: { status: "running" } },
    );
    await waitFor(() => {
      expect(result.current.bytes).toBe(8);
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(2_000);
    });
    expect(result.current.bytes).toBe(18);
    const reads = get.mock.calls.length;
    // A finished task's log is not read again.
    rerender({ status: "succeeded" });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10_000);
    });
    expect(get.mock.calls.length).toBeLessThanOrEqual(reads + 1);
  });
});
