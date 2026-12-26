import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api } from "@/lib/api/client";
import { aiKeys } from "./api";
import { AI_KINDS, type AiTask, type ProjectAiSettings } from "./model";
import { ReleaseNotesGenerator } from "./release";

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
  can_chat: false,
  deploy_jobs: [],
  deploy_default: false,
  preview_available: true,
  kinds: [...AI_KINDS],
  ...extra,
});

const task = (extra: Partial<AiTask> = {}): AiTask => ({
  id: 41,
  project_id: 7,
  kind: "release_notes",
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

function mount({
  level = 30,
  data = settings(),
  tags = ["v1.1.0", "v1.0.0"],
  to = "v1.1.0",
  current = "",
  onApply = vi.fn(),
}: {
  level?: number;
  data?: ProjectAiSettings;
  tags?: string[];
  to?: string;
  current?: string;
  onApply?: (notes: string) => void;
} = {}) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  client.setQueryData(aiKeys.settings(7), data);
  render(
    <QueryClientProvider client={client}>
      <ReleaseNotesGenerator
        project={{
          id: 7,
          full_path: "eng/web",
          access_level: level,
          archived: false,
        }}
        to={to}
        tags={tags}
        current={current}
        pristine=""
        onApply={onApply}
      />
    </QueryClientProvider>,
  );
  return { client, onApply };
}

const button = () =>
  screen.queryByRole("button", { name: "Generate release notes" });

describe("release notes generator", () => {
  it("is shown to a Developer when AI assist is available", () => {
    mount();
    expect(button()).not.toBeNull();
  });

  it.each([
    ["a Reporter", { level: 20 }],
    ["AI assist off or paused", { data: settings({ available: false }) }],
    ["the kind not allowed", { data: settings({ kinds: ["triage"] }) }],
  ])("is hidden for %s", (_, options) => {
    mount(options);
    expect(button()).toBeNull();
    expect(screen.queryByLabelText("Changes since")).toBeNull();
  });

  it("needs an earlier tag to compare with", () => {
    mount({ tags: ["v1.0.0"], to: "v1.0.0" });
    expect(button()?.hasAttribute("disabled")).toBe(true);
    expect(screen.getByText(/no other tag yet/)).not.toBeNull();
  });

  it("asks for the changes since the chosen tag and fills empty notes", async () => {
    const post = vi.spyOn(api, "POST").mockResolvedValue({
      response: new Response(null, { status: 201 }),
      data: task(),
    });
    const { client, onApply } = mount({
      tags: ["v1.2.0", "v1.1.0", "v1.0.0"],
      to: "v1.2.0",
    });
    const since = screen.getByLabelText<HTMLSelectElement>("Changes since");
    expect([...since.options].map((o) => o.value)).toEqual([
      "v1.1.0",
      "v1.0.0",
    ]);
    fireEvent.change(since, { target: { value: "v1.0.0" } });
    const generate = button();
    if (!generate) throw new Error("no button");
    fireEvent.click(generate);
    await waitFor(() => {
      expect(post).toHaveBeenCalledOnce();
    });
    expect(post.mock.calls[0][1]).toMatchObject({
      body: {
        kind: "release_notes",
        target_type: "project",
        from_ref: "v1.0.0",
        to_ref: "v1.2.0",
      },
    });
    act(() => {
      client.setQueryData(
        aiKeys.task(7, 41),
        task({ status: "succeeded", result: { notes: "- Login" } as never }),
      );
    });
    await waitFor(() => {
      expect(onApply).toHaveBeenCalledWith("- Login");
    });
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("asks before replacing notes the user wrote", async () => {
    vi.spyOn(api, "POST").mockResolvedValue({
      response: new Response(null, { status: 201 }),
      data: task(),
    });
    const { client, onApply } = mount({ current: "My notes" });
    const generate = button();
    if (!generate) throw new Error("no button");
    fireEvent.click(generate);
    await screen.findByText(/waiting for an agent runner/);
    act(() => {
      client.setQueryData(
        aiKeys.task(7, 41),
        task({ status: "succeeded", result: { notes: "- Login" } as never }),
      );
    });
    const dialog = await screen.findByRole("alertdialog");
    expect(dialog.textContent).toMatch(/Replace your release notes/);
    expect(onApply).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Replace" }));
    expect(onApply).toHaveBeenCalledWith("- Login");
  });
});
