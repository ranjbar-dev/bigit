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
  chatTopics,
  chatWorking,
  messageTooLong,
  pipelineSummary,
  type ChatDetail,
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
  Element.prototype.scrollIntoView = vi.fn();
});
afterEach(() => {
  cleanup();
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

function mount(data?: ChatDetail, config = settings()) {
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
            : data,
    }),
  );
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  client.setQueryData(aiKeys.settings(7), config);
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
      { body: { message: "Make it blue" } },
    ]);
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
