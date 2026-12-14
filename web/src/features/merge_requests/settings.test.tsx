import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { renderToString } from "react-dom/server";
import { afterEach, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { toast } from "sonner";
import { api, type Models } from "@/lib/api/client";
import { Form } from "@/features/shared/form";
import { MergeRequestSettings } from "./settings";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.mocked(toast.success).mockClear();
  vi.mocked(toast.error).mockClear();
});

const project: Models["Project"] = {
  id: 7,
  namespace_id: 12,
  name: "Release",
  full_path: "team/release",
  archived: false,
  merge_method: "merge",
  squash_option: "default_off",
  only_allow_merge_if_all_discussions_are_resolved: false,
  reset_approvals_on_push: true,
  remove_source_branch_after_merge: true,
  default_branch: "main",
  access_level: 40,
  visibility: "private",
};

function mount(item: Models["Project"]) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(
    <QueryClientProvider client={client}>
      <MergeRequestSettings project={item} />
    </QueryClientProvider>,
  );
  return client;
}

it("saves only the changed merge request settings", async () => {
  const patch = vi.spyOn(api, "PATCH").mockResolvedValue({
    response: new Response(null, { status: 200 }),
    data: {
      ...project,
      merge_method: "ff",
      only_allow_merge_if_all_discussions_are_resolved: true,
    },
  });
  const client = mount(project);
  const save = screen.getByRole("button", { name: "Save changes" });
  expect(save).toHaveProperty("disabled", true);
  fireEvent.click(screen.getByRole("radio", { name: /Fast-forward merge/ }));
  fireEvent.click(
    screen.getByRole("checkbox", { name: /All threads must be resolved/ }),
  );
  expect(save).toHaveProperty("disabled", false);
  fireEvent.click(save);
  await vi.waitFor(() => {
    expect(toast.success).toHaveBeenCalledWith("Merge request settings saved.");
  });
  expect(patch).toHaveBeenCalledWith("/api/v1/projects/{id}", {
    params: { path: { id: 7 } },
    body: {
      merge_method: "ff",
      only_allow_merge_if_all_discussions_are_resolved: true,
    },
  });
  expect(
    client.getQueryData<Models["Project"]>(["resource", "team/release"])
      ?.merge_method,
  ).toBe("ff");
  // Saved values become the new baseline.
  expect(screen.getByRole("button", { name: "Save changes" })).toHaveProperty(
    "disabled",
    true,
  );
});

it("sets “Pipelines must succeed” and the skipped-pipeline option", async () => {
  const patch = vi.spyOn(api, "PATCH").mockResolvedValue({
    response: new Response(null, { status: 200 }),
    data: {
      ...project,
      only_allow_merge_if_pipeline_succeeds: true,
      allow_merge_on_skipped_pipeline: true,
    },
  });
  mount({
    ...project,
    only_allow_merge_if_pipeline_succeeds: false,
    allow_merge_on_skipped_pipeline: false,
  });
  expect(
    screen.queryByRole("checkbox", { name: /Skipped pipelines/ }),
  ).toBeNull();
  fireEvent.click(
    screen.getByRole("checkbox", { name: /Pipelines must succeed/ }),
  );
  fireEvent.click(
    screen.getByRole("checkbox", { name: /Skipped pipelines are considered/ }),
  );
  fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
  await vi.waitFor(() => {
    expect(patch).toHaveBeenCalledWith("/api/v1/projects/{id}", {
      params: { path: { id: 7 } },
      body: {
        only_allow_merge_if_pipeline_succeeds: true,
        allow_merge_on_skipped_pipeline: true,
      },
    });
  });
});

it("explains why the settings are read-only below Maintainer", () => {
  const patch = vi.spyOn(api, "PATCH");
  mount({ ...project, access_level: 30 });
  expect(screen.getByRole("note").textContent).toMatch(
    /Only project Maintainers and Owners/,
  );
  const radio = screen.getByRole("radio", { name: /Squash and merge/ });
  expect(radio.matches(":disabled")).toBe(true);
  expect(screen.getByRole("radio", { name: /Merge commit/ })).toHaveProperty(
    "checked",
    true,
  );
  expect(screen.getByRole("button", { name: "Save changes" })).toHaveProperty(
    "disabled",
    true,
  );
  expect(patch).not.toHaveBeenCalled();
});

it("renders submit buttons disabled until the page is hydrated", () => {
  // Server HTML: a native submission before hydration would put the fields
  // (passwords included) in a request, so the button starts disabled.
  const html = renderToString(
    <Form submit="Sign in" onSave={() => Promise.resolve()}>
      <input type="password" name="password" />
    </Form>,
  );
  expect(html).toMatch(
    /<button[^>]*disabled=""[^>]*type="submit"|<button[^>]*type="submit"[^>]*disabled=""/,
  );
  render(
    <Form submit="Sign in" onSave={() => Promise.resolve()}>
      <input type="password" name="password" />
    </Form>,
  );
  expect(screen.getByRole("button", { name: "Sign in" })).toHaveProperty(
    "disabled",
    false,
  );
});
