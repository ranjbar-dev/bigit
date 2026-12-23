import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "@/lib/api/client";
import type { Project } from "@/features/issues/model";
import { aiKeys } from "./api";
import { AiChatPage } from "./chat";
import {
  activeTurn,
  agentSteps,
  chatContext,
  chatGroups,
  chatTopics,
  chatWorking,
  liveContext,
  messageTooLong,
  modelName,
  pipelineSummary,
  shortCount,
  type ChatDetail,
  type ChatOptions,
  type ChatPipeline,
  type ChatTurn,
} from "./chat-model";
import { AI_KINDS, aiRoute, type ProjectAiSettings } from "./model";

const push = vi.fn();
vi.mock("next/navigation", () => ({
  usePathname: () => "/eng/web/-/ai/chat",
  useSearchParams: () => new URLSearchParams(),
  useRouter: () => ({ push }),
}));

beforeEach(() => {
  Element.prototype.scrollTo = vi.fn();
  URL.createObjectURL = vi.fn(() => "blob:preview");
  URL.revokeObjectURL = vi.fn();
  const kept = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => kept.get(key) ?? null,
    setItem: (key: string, value: string) => {
      kept.set(key, value);
    },
  });
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  push.mockReset();
});

const project = {
  id: 7,
  name: "Web",
  full_path: "eng/web",
  default_branch: "main",
  access_level: 40,
  archived: false,
} as Project;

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
  ...extra,
});

const user = { id: 4, name: "Ada Lovelace", username: "ada" };

const turn = (
  id: number,
  status: string,
  extra: Partial<ChatTurn> = {},
): ChatTurn => ({
  task: {
    id,
    project_id: 7,
    kind: "chat",
    backend: "claude",
    status,
    trigger: "api",
    target_type: "project",
    requested_by: user,
    instructions: "Make it blue",
    links: [],
    created_at: "2026-12-23T10:00:00Z",
    job_id: 900 + id,
  },
  fix_attempt: 0,
  attachments: [],
  ...extra,
});

const pipeline = (extra: Partial<ChatPipeline> = {}): ChatPipeline => ({
  id: 55,
  status: "success",
  jobs: [
    {
      id: 71,
      name: "deploy",
      stage: "deploy",
      status: "manual",
      manual: true,
      allow_failure: true,
    },
  ],
  ...extra,
});

const detail = (turns: ChatTurn[]): ChatDetail => ({
  chat: {
    id: 3,
    project_id: 7,
    title: "Make it blue",
    created_by: user,
    status: turns.at(-1)?.task.status ?? "queued",
    created_at: "2026-12-23T10:00:00Z",
    updated_at: "2026-12-23T10:00:00Z",
  },
  turns,
  truncated: false,
});

const options = (extra: Partial<ChatOptions> = {}): ChatOptions => ({
  models: ["fable", "opus", "sonnet", "haiku"],
  efforts: ["low", "medium", "high", "xhigh", "max"],
  runner_online: true,
  limits: {
    status: "allowed",
    five_hour: { used_percent: 42.4, resets_at: "2026-12-23T18:00:00Z" },
    seven_day: { used_percent: 91, resets_at: "2026-12-28T09:00:00Z" },
    updated_at: "2026-12-23T14:00:00Z",
  },
  ...extra,
});

function mount(
  data?: ChatDetail,
  config = settings(),
  choices: ChatOptions = options(),
) {
  vi.spyOn(api, "GET").mockImplementation((path: string) =>
    Promise.resolve({
      response: new Response("{}"),
      data: path.endsWith("/log")
        ? "» Read src/app.css\n"
        : path.endsWith("/chats")
          ? data
            ? [data.chat]
            : []
          : path.endsWith("/settings")
            ? config
            : path.endsWith("/chat_options")
              ? choices
              : data,
    }),
  );
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  client.setQueryData(aiKeys.settings(7), config);
  client.setQueryData([...aiKeys.chats(7), "options"], choices);
  if (data) client.setQueryData([...aiKeys.chats(7), "one", 3], data);
  render(
    <QueryClientProvider client={client}>
      <AiChatPage project={project} id={data ? 3 : undefined} />
    </QueryClientProvider>,
  );
}

const posts = (reply: unknown) =>
  vi.spyOn(api, "POST").mockResolvedValue({
    response: new Response("{}", { status: 201 }),
    data: reply,
  });

describe("model", () => {
  it("routes the chat pages", () => {
    expect(aiRoute(["ai", "chat"])).toBe(true);
    expect(aiRoute(["ai", "chat", "3"])).toBe(true);
    expect(aiRoute(["ai", "chat", "x"])).toBe(false);
    expect(aiRoute(["ai", "chat", "3", "4"])).toBe(false);
  });

  it("reads the agent's steps and leaves the runner's lines out", () => {
    const lines = [
      "Using the agent executor (claude backend)",
      "│ I will look at",
      "│ the styles.",
      "» Bash npm test -- --run",
      "» LS",
      "│ Done.",
    ].map((text, i) => ({ text, number: i + 1 }));
    expect(agentSteps(lines)).toEqual([
      { kind: "text", text: "I will look at\nthe styles.", line: 2 },
      { kind: "tool", tool: "Bash", detail: "npm test -- --run", line: 4 },
      { kind: "tool", tool: "LS", detail: "", line: 5 },
      { kind: "text", text: "Done.", line: 6 },
    ]);
  });

  it("knows when something is still going to change", () => {
    const done = detail([turn(1, "succeeded", { pipeline: pipeline() })]);
    expect(chatWorking(done)).toBe(false);
    expect(activeTurn(done)).toBeUndefined();
    const running = pipeline({ status: "running" });
    expect(
      chatWorking(detail([turn(1, "succeeded", { pipeline: running })])),
    ).toBe(true);
    const both = detail([
      turn(1, "succeeded", { pipeline: running }),
      turn(2, "running"),
    ]);
    expect(chatTopics(7, both)).toEqual([
      "project:7:pipelines",
      "job:902",
      "pipeline:55",
    ]);
  });

  it("reads the context the agent reports while it works", () => {
    const lines = ["◔ 12000", "» Read a", "◔ 45000", "│ ◔ 9"].map((text) => ({
      text,
    }));
    expect(liveContext(lines)).toBe(45000);
    expect(liveContext([{ text: "» Read ◔ 1" }])).toBeUndefined();
    // The last turn that reported one counts; its window may come from another.
    expect(
      chatContext([
        turn(1, "succeeded", { context_tokens: 10, context_window: 200_000 }),
        turn(2, "failed", { context_tokens: 20 }),
        turn(3, "queued"),
      ]),
    ).toEqual({ tokens: 20, window: 200_000 });
    expect([999, 45_200, 1_000_000].map(shortCount)).toEqual([
      "999",
      "45k",
      "1M",
    ]);
  });

  it("names models the way people do", () => {
    expect(modelName("claude-opus-5-6")).toBe("Opus 5.6");
    expect(modelName("claude-haiku-4-5-20251001")).toBe("Haiku 4.5");
    expect(modelName("claude-sonnet-5")).toBe("Sonnet 5");
    expect(modelName("something-else")).toBe("something-else");
  });

  it("groups chats by when they were last used", () => {
    const at = (id: number, updated_at: string) => ({
      ...detail([turn(1, "succeeded")]).chat,
      id,
      updated_at,
    });
    const now = new Date(2026, 11, 23, 12);
    const groups = chatGroups(
      [
        at(1, new Date(2026, 11, 23, 9).toISOString()),
        at(2, new Date(2026, 11, 22, 9).toISOString()),
        at(3, new Date(2026, 9, 1).toISOString()),
      ],
      now,
    );
    expect(groups.map((g) => [g.label, g.chats.map((c) => c.id)])).toEqual([
      ["Today", [1]],
      ["Yesterday", [2]],
      ["Older", [3]],
    ]);
  });

  it("measures messages in bytes, like the server", () => {
    expect(messageTooLong("é".repeat(8000))).toBe(false);
    expect(messageTooLong("é".repeat(8001))).toBe(true);
  });

  it("names the failed jobs, also when the pipeline passed", () => {
    const job = { ...pipeline().jobs[0], status: "failed" };
    expect(pipelineSummary(pipeline({ jobs: [job] }))).toBe("failed: deploy");
    expect(pipelineSummary(pipeline())).toBe("passed");
    // Only optional manual jobs: nothing was skipped, they wait for a person.
    expect(pipelineSummary(pipeline({ status: "skipped" }))).toBe(
      "is waiting for you to start a job",
    );
    expect(pipelineSummary(pipeline({ status: "skipped", jobs: [] }))).toBe(
      "was skipped",
    );
  });
});

describe("AiChatPage", () => {
  it("starts a chat with Enter and opens it", async () => {
    const post = posts(detail([turn(1, "queued")]));
    mount();
    expect(screen.getByText(/Nobody reviews the change first/)).toBeTruthy();
    const box = screen.getByRole("textbox", { name: "Message to the AI" });
    fireEvent.change(box, { target: { value: " Make it blue " } });
    fireEvent.keyDown(box, { key: "Enter", shiftKey: true });
    expect(post).not.toHaveBeenCalled();
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => {
      expect(push).toHaveBeenCalledWith("/eng/web/-/ai/chat/3");
    });
    expect(post.mock.calls[0]).toMatchObject([
      "/api/v1/projects/{id}/ai/chats",
      { body: { message: "Make it blue", attachments: [] } },
    ]);
  });

  it("uploads pasted screenshots and sends them with the message", async () => {
    const post = vi.spyOn(api, "POST").mockImplementation((path: string) =>
      Promise.resolve({
        response: new Response("{}", { status: 201 }),
        data: path.endsWith("/uploads")
          ? {
              alt: "pasted-image-1.png",
              url: "/uploads/" + "a".repeat(32) + "/pasted-image-1.png",
              full_path: "/-/uploads/7/x/pasted-image-1.png",
              markdown: "",
              size: 3,
            }
          : detail([turn(1, "queued")]),
      }),
    );
    mount();
    const box = screen.getByRole("textbox", { name: "Message to the AI" });
    const send = screen.getByRole<HTMLButtonElement>("button", {
      name: "Send",
    });
    expect(send.disabled).toBe(true);
    const shot = new File(["png"], "image.png", { type: "image/png" });
    fireEvent.paste(box, {
      clipboardData: { files: [shot], getData: () => "" },
    });
    const files = await screen.findByRole("list", { name: "Attached files" });
    expect(within(files).getByText("pasted-image-1.png")).toBeTruthy();
    // A file alone can be sent, once it is uploaded.
    await waitFor(() => {
      expect(send.disabled).toBe(false);
    });
    fireEvent.click(send);
    await waitFor(() => {
      const calls: unknown[][] = post.mock.calls;
      expect(calls[calls.length - 1]).toMatchObject([
        "/api/v1/projects/{id}/ai/chats",
        { body: { message: "", attachments: ["a".repeat(32)] } },
      ]);
    });
  });

  it("turns long pasted text into a file and refuses files over the limit", async () => {
    const post = posts({
      alt: "pasted-text-1.txt",
      url: "/uploads/" + "b".repeat(32) + "/pasted-text-1.txt",
    });
    mount();
    const box = screen.getByRole<HTMLTextAreaElement>("textbox", {
      name: "Message to the AI",
    });
    fireEvent.paste(box, {
      clipboardData: { files: [], getData: () => "x".repeat(6001) },
    });
    expect(await screen.findByText("pasted-text-1.txt")).toBeTruthy();
    expect(box.value).toBe("");
    const big = new File(["x"], "big.zip");
    Object.defineProperty(big, "size", { value: 11 * 1024 * 1024 });
    fireEvent.change(screen.getByLabelText("Files to attach"), {
      target: { files: [big] },
    });
    expect(screen.queryByText("big.zip")).toBeNull();
    expect(post).toHaveBeenCalledTimes(1);
    fireEvent.click(
      screen.getByRole("button", { name: "Remove pasted-text-1.txt" }),
    );
    expect(screen.queryByText("pasted-text-1.txt")).toBeNull();
  });

  it("sends the chosen model and effort, and remembers them", async () => {
    const post = posts(detail([turn(1, "queued")]));
    mount();
    for (const [menu, item] of [
      ["Model: Default model", "Opus"],
      ["Effort: Default effort", "Extra high"],
    ]) {
      fireEvent.keyDown(screen.getByRole("button", { name: menu }), {
        key: "Enter",
      });
      fireEvent.click(
        await screen.findByRole("menuitemradio", {
          name: new RegExp("^" + item),
        }),
      );
    }
    const box = screen.getByRole("textbox", { name: "Message to the AI" });
    fireEvent.change(box, { target: { value: "Go" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => {
      expect(post.mock.calls[0]).toMatchObject([
        "/api/v1/projects/{id}/ai/chats",
        { body: { message: "Go", model: "opus", effort: "xhigh" } },
      ]);
    });
    cleanup();
    mount();
    expect(screen.getByRole("button", { name: "Model: Opus" })).toBeTruthy();
  });

  it("offers only Claude Code, with what is used and left", () => {
    mount(
      detail([
        turn(1, "succeeded", {
          context_tokens: 45_000,
          context_window: 200_000,
          model_used: "claude-opus-5-6",
          effort: "high",
        }),
      ]),
    );
    expect(screen.queryByText(/Codex/)).toBeNull();
    const meter = (name: string) =>
      screen.getByRole("meter", { name }).getAttribute("aria-valuetext");
    expect(meter("Context")).toBe("23% used, 77% left");
    expect(screen.getByText("23% used · 45k of 200k")).toBeTruthy();
    expect(meter("5-hour limit")).toBe("42% used, 58% left");
    expect(meter("Weekly limit")).toBe("91% used, 9% left");
    expect(screen.getByText(/^Opus 5\.6 · High effort/)).toBeTruthy();
  });

  it("says why nothing happens when no runner takes the message", () => {
    mount(
      detail([turn(1, "queued")]),
      settings(),
      options({ runner_online: false, limits: null }),
    );
    expect(screen.getByText(/No agent runner is taking/)).toBeTruthy();
    expect(
      screen
        .getByRole("meter", { name: "Weekly limit" })
        .getAttribute("aria-valuetext"),
    ).toBe("Not known yet");
  });

  it("shows the commit, its pipeline and runs a manual job on request", async () => {
    const post = posts({ id: 71, name: "deploy" });
    mount(
      detail([
        turn(1, "succeeded", {
          reply_html: "<p>It is blue now.</p>",
          commit_sha: "a".repeat(40),
          commit_title: "Make it blue",
          pipeline: pipeline(),
        }),
      ]),
    );
    expect(screen.getByText("It is blue now.")).toBeTruthy();
    expect(
      screen.getByRole("link", { name: "Pipeline #55" }).getAttribute("href"),
    ).toBe("/eng/web/-/pipelines/55");
    expect(post).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Run deploy" }));
    await waitFor(() => {
      expect(post.mock.calls[0]).toMatchObject([
        "/api/v1/projects/{id}/jobs/{job_id}/play",
        { params: { path: { id: "7", job_id: 71 } } },
      ]);
    });
  });

  it("shows live steps and offers Stop while the AI works", async () => {
    const post = posts(turn(1, "canceled").task);
    mount(detail([turn(1, "running")]));
    const steps = await screen.findByRole("list", { name: "Steps" });
    expect(within(steps).getByText("src/app.css")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await waitFor(() => {
      expect(post.mock.calls[0][0]).toBe(
        "/api/v1/projects/{id}/ai/tasks/{task_id}/cancel",
      );
    });
  });

  it("explains an automatic repair and when repairs stopped", () => {
    const failed = pipeline({
      status: "failed",
      jobs: [{ ...pipeline().jobs[0], status: "failed", manual: false }],
    });
    const repair = turn(4, "succeeded", {
      fix_attempt: 3,
      commit_sha: "b".repeat(40),
      pipeline: failed,
    });
    repair.task.instructions = null;
    mount(detail([repair]));
    expect(screen.getByText(/Automatic fix 3 of 3/)).toBeTruthy();
    expect(screen.getByText(/3 automatic fixes didn’t repair/)).toBeTruthy();
  });

  it("is read-only for people who can’t push to the default branch", () => {
    mount(detail([turn(1, "failed")]), settings({ can_chat: false }));
    expect(screen.queryByRole("textbox")).toBeNull();
    expect(screen.queryByRole("button", { name: "Try again" })).toBeNull();
    expect(screen.getByText(/Only people who can push to main/)).toBeTruthy();
  });
});
