import type { ReactNode } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HoverCard } from "@/components/ui/hover-card";
import { api } from "@/lib/api/client";
import { CommitPipeline } from "./commit";
import type { Job, Pipeline } from "./model";
import { JobPreview } from "./previews";

beforeEach(() => {
  vi.useFakeTimers();
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const project = { id: 7, full_path: "eng/web" };
const job = (extra: Partial<Job>) =>
  ({
    id: 71,
    name: "build-admin",
    stage: "build",
    status: "running",
    allow_failure: false,
    retried: false,
    erased: false,
    trace_size: 0,
    ...extra,
  }) as Job;

function serve(answer: (path: string, query: unknown) => unknown) {
  return vi
    .spyOn(api, "GET")
    .mockImplementation(
      (path: string, init?: { params?: { query?: unknown } }) =>
        Promise.resolve({
          response: new Response("{}"),
          data: answer(path, init?.params?.query),
        }),
    );
}

const mount = (node: ReactNode) =>
  render(
    <QueryClientProvider
      client={
        new QueryClient({ defaultOptions: { queries: { retry: false } } })
      }
    >
      {node}
    </QueryClientProvider>,
  );
const wait = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));

describe("HoverCard", () => {
  const card = () => screen.queryByRole("group", { name: "Preview" });
  const show = () => {
    mount(
      <HoverCard
        label="Preview"
        content={() => <button type="button">inside</button>}
      >
        <button type="button">job</button>
      </HoverCard>,
    );
    return screen.getByRole("button", { name: "job" });
  };

  it("opens after a pause, can be pointed at, and closes on leaving", async () => {
    const link = show();
    fireEvent.pointerEnter(link, { pointerType: "mouse" });
    await wait(100);
    expect(card()).toBeNull();
    await wait(200);
    expect(card()).toBeTruthy();
    // On the way into the card the pointer leaves the link for a moment.
    fireEvent.pointerLeave(link);
    await wait(100);
    fireEvent.pointerEnter(link, { pointerType: "mouse" });
    await wait(300);
    expect(card()).toBeTruthy();
    fireEvent.pointerLeave(link);
    await wait(250);
    expect(card()).toBeNull();
  });

  it("closes with Escape and stays shut for touch", async () => {
    const link = show();
    fireEvent.pointerEnter(link, { pointerType: "touch" });
    await wait(400);
    expect(card()).toBeNull();
    fireEvent.pointerEnter(link, { pointerType: "mouse" });
    await wait(300);
    fireEvent.keyDown(document, { key: "Escape" });
    expect(card()).toBeNull();
  });
});

describe("JobPreview", () => {
  it("reads only the end of a long log and follows it while the job runs", async () => {
    let size = 100_000;
    const get = serve((_, query) => {
      const { offset } = query as { offset: number };
      const content = offset < 100_000 ? "cut line\nnewest line\n" : "later\n";
      return {
        content,
        next_offset: size,
        size,
        complete: false,
        truncated: false,
      };
    });
    mount(<JobPreview project={project} job={job({ trace_size: 100_000 })} />);
    await wait(0);
    expect(get.mock.calls[0][1]).toMatchObject({
      params: { query: { offset: 100_000 - 16 * 1024 } },
    });
    const log = screen.getByRole("log");
    expect(within(log).getByText("newest line")).toBeTruthy();
    // The first line starts somewhere in the middle: it is left out.
    expect(within(log).queryByText("cut line")).toBeNull();
    size += 6;
    await wait(2100);
    expect(within(log).getByText("later")).toBeTruthy();
  });

  it("says why there is no log yet, without asking for one", () => {
    const get = serve(() => undefined);
    mount(<JobPreview project={project} job={job({ status: "created" })} />);
    expect(screen.getByText("Waiting for earlier stages.")).toBeTruthy();
    cleanup();
    mount(<JobPreview project={project} job={job({ status: "manual" })} />);
    expect(screen.getByText("Starts when somebody runs it.")).toBeTruthy();
    expect(get).not.toHaveBeenCalled();
  });
});

describe("CommitPipeline", () => {
  it("lists the pipeline's jobs by stage when pointed at", async () => {
    const pipeline = {
      id: 554,
      status: "running",
      warnings: false,
      stages: [
        { name: "build", position: 0, status: "success", warnings: false },
        { name: "deploy", position: 1, status: "running", warnings: false },
      ],
    } as unknown as Pipeline;
    const get = serve((path) =>
      path.endsWith("/jobs")
        ? [
            job({ status: "success", duration: 65 }),
            job({ id: 72, name: "deploy-admin", stage: "deploy" }),
            job({ id: 60, name: "old-attempt", retried: true }),
          ]
        : path.endsWith("/pipelines")
          ? [pipeline]
          : pipeline,
    );
    mount(<CommitPipeline project={project} sha={"a".repeat(40)} />);
    await wait(0);
    expect(get).toHaveBeenCalledTimes(1);
    fireEvent.pointerEnter(
      screen.getByRole("link", { name: "Pipeline: running" }),
      { pointerType: "mouse" },
    );
    await wait(300);
    await wait(0);
    const card = screen.getByRole("group", { name: "Jobs of pipeline #554" });
    const deploy = within(card).getByRole("link", { name: /deploy-admin/ });
    expect(deploy.textContent).toContain("Running");
    expect(deploy.getAttribute("href")).toBe("/eng/web/-/jobs/72");
    expect(
      within(card).getByRole("link", { name: /build-admin/ }).textContent,
    ).toContain("01:05");
    expect(within(card).queryByText("old-attempt")).toBeNull();
  });
});
