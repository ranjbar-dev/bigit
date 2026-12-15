import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { api, type Models } from "@/lib/api/client";
import type { Project } from "./model";
import { RepositorySettings } from "./settings";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

const project: Project = {
  id: 19,
  namespace_id: 4,
  access_level: 40,
  visibility: "private",
  archived: false,
  merge_method: "merge",
  squash_option: "default_off",
  only_allow_merge_if_all_discussions_are_resolved: true,
  reset_approvals_on_push: true,
  remove_source_branch_after_merge: false,
  default_branch: "main",
  full_path: "group/release",
  name: "Release",
};
const rule = (
  id: number,
  kind: "branch" | "tag",
  pattern: string,
): Models["ProtectedRef"] => ({
  id,
  kind,
  pattern,
  project_id: 19,
  push_access_level: 40,
  merge_access_level: 30,
  required_approvals: 1,
  require_signed_commits: kind === "branch",
  allow_force_push: false,
  allow_delete: false,
  code_owner_approval: false,
});
const rules = [rule(1, "branch", "main"), rule(2, "tag", "v*")];

function mountSettings(
  properties: Partial<Project> = {},
  seed?: (client: QueryClient) => void,
) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  client.setQueryData(["rules", 19], {
    pages: [{ data: rules }],
    pageParams: [""],
  });
  seed?.(client);
  render(
    <QueryClientProvider client={client}>
      <RepositorySettings project={{ ...project, ...properties }} />
    </QueryClientProvider>,
  );
  return client;
}
const expand = (title: string) => {
  fireEvent.click(screen.getByRole("button", { name: "Expand " + title }));
};
const section = (title: string) => screen.getByRole("region", { name: title });

describe("Repository settings", () => {
  it.each([0, 10, 20, 30])("is not found for access level %i", (level) => {
    const get = vi.spyOn(api, "GET");
    mountSettings({ access_level: level });
    expect(
      screen.getByRole("heading", { name: "Page not found" }),
    ).toBeDefined();
    expect(get).not.toHaveBeenCalled();
  });

  it("shows Deploy tokens to Owners only", () => {
    mountSettings({ access_level: 50 });
    expect(
      screen.getByRole("heading", { name: "Deploy tokens" }),
    ).toBeDefined();
    cleanup();
    mountSettings({ access_level: 40 });
    expect(screen.queryByRole("heading", { name: "Deploy tokens" })).toBeNull();
  });

  it("has GitLab's blocks in GitLab's order", () => {
    mountSettings({ access_level: 50 });
    expect(
      screen.getByRole("heading", { level: 1, name: "Repository settings" }),
    ).toBeDefined();
    expect(
      screen.getAllByRole("heading", { level: 2 }).map((h) => h.textContent),
    ).toEqual([
      "Mirroring repositories",
      "Protected branches",
      "Protected tags",
      "Deploy keys",
      "Deploy tokens",
      "Git Large File Storage (LFS)",
    ]);
    expand("Mirroring repositories");
    expect(
      screen
        .getByRole("link", { name: "Go to Mirroring repositories" })
        .getAttribute("href"),
    ).toBe("/group/release/-/settings/mirroring");
  });

  it("splits branch and tag rules", () => {
    mountSettings();
    expand("Protected branches");
    expand("Protected tags");
    const branches = within(section("Protected branches"));
    const tags = within(section("Protected tags"));
    expect(branches.getByText("main", { selector: "strong" })).toBeDefined();
    expect(branches.queryByText("v*", { selector: "strong" })).toBeNull();
    expect(tags.getByText("v*", { selector: "strong" })).toBeDefined();
    expect(
      tags.getByText("Allowed to create · Maintainers and above"),
    ).toBeDefined();
    expect(screen.queryByText(/Code Owner/)).toBeNull();
  });

  it("protects a branch without any Code Owner option", async () => {
    const post = vi.spyOn(api, "POST").mockResolvedValue({
      response: new Response(),
      data: rule(3, "branch", "release/*"),
    });
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(),
      data: [],
    });
    mountSettings();
    expand("Protected branches");
    const branches = within(section("Protected branches"));
    fireEvent.click(
      branches.getByRole("button", { name: "Add protected branch" }),
    );
    expect(screen.queryByLabelText(/Code Owner/)).toBeNull();
    fireEvent.change(branches.getByLabelText("Branch"), {
      target: { value: "release/*" },
    });
    fireEvent.change(branches.getByLabelText("Allowed to push and merge"), {
      target: { value: "0" },
    });
    fireEvent.click(branches.getByLabelText("Allow force push"));
    fireEvent.click(branches.getByRole("button", { name: "Protect" }));
    await waitFor(() => {
      expect(post).toHaveBeenCalledWith(
        "/api/v1/projects/{id}/protected_refs",
        {
          params: { path: { id: "19" } },
          body: {
            kind: "branch",
            pattern: "release/*",
            push_access_level: 0,
            merge_access_level: 40,
            required_approvals: 0,
            require_signed_commits: false,
            allow_force_push: true,
            allow_delete: false,
            code_owner_approval: false,
          },
        },
      );
    });
  });

  it("edits a tag rule with Allowed to create, keeping hidden values", async () => {
    const patch = vi.spyOn(api, "PATCH").mockResolvedValue({
      response: new Response(),
      data: rules[1],
    });
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(),
      data: [],
    });
    mountSettings();
    expand("Protected tags");
    const tags = within(section("Protected tags"));
    fireEvent.click(tags.getByRole("button", { name: "Edit v*" }));
    expect(tags.queryByLabelText("Allowed to merge")).toBeNull();
    expect(tags.queryByLabelText("Require signed commits")).toBeNull();
    fireEvent.change(tags.getByLabelText("Allowed to create"), {
      target: { value: "50" },
    });
    fireEvent.click(tags.getByRole("button", { name: "Save changes" }));
    await waitFor(() => {
      expect(patch).toHaveBeenCalledWith(
        "/api/v1/projects/{id}/protected_refs/{pid}",
        {
          params: { path: { id: "19", pid: 2 } },
          body: expect.objectContaining({
            kind: "tag",
            pattern: "v*",
            push_access_level: 50,
            merge_access_level: 30,
            required_approvals: 1,
            code_owner_approval: false,
          }) as unknown,
        },
      );
    });
  });

  it("is read-only on an archived project", () => {
    mountSettings({ archived: true });
    expand("Protected branches");
    expect(
      screen.queryByRole("button", { name: "Add protected branch" }),
    ).toBeNull();
    expect(screen.queryByRole("button", { name: "Edit main" })).toBeNull();
  });
});
