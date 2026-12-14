import { render, screen, fireEvent, cleanup } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { api, ApiFailure, type Models } from "@/lib/api/client";
import { Overview } from "./resources";
import { Restore } from "./settings";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});
const project: Models["Project"] = {
  id: 7,
  namespace_id: 12,
  name: "Release",
  full_path: "team/release",
  archived: false,
  merge_method: "merge",
  squash_option: "default_off",
  only_allow_merge_if_all_discussions_are_resolved: true,
  reset_approvals_on_push: true,
  remove_source_branch_after_merge: false,
  default_branch: "main",
  access_level: 50,
  visibility: "private",
};
function setup({
  members = false,
  archived = false,
  access_level = 50,
  group = false,
  own = 1,
} = {}) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  const item = group
    ? {
        id: 7,
        namespace_id: 12,
        name: "Team",
        full_path: "team",
        access_level,
        grace_days: 1,
        require_2fa: false,
      }
    : { ...project, access_level, archived };
  const endpoint = group
    ? "/api/v1/groups/{id}/members"
    : "/api/v1/projects/{id}/members";
  client.setQueryData(["resource", item.full_path], item);
  client.setQueryData(["user"], { id: own });
  client.setQueryData(["members", endpoint, 7], {
    pages: [
      {
        data: [
          { user_id: 1, username: "owner", access_level: 50 },
          { user_id: 2, username: "dev", access_level: 30 },
        ],
      },
    ],
    pageParams: [0],
  });
  client.setQueryData(["group", "list"], {
    pages: [
      {
        data: [
          { id: 2, namespace_id: 12, full_path: "team", access_level: 50 },
          { id: 3, namespace_id: 13, full_path: "other", access_level: 40 },
          { id: 4, namespace_id: 14, full_path: "next", access_level: 50 },
        ],
      },
    ],
    pageParams: [0],
  });
  render(
    <QueryClientProvider client={client}>
      <Overview path={item.full_path} members={members} settings={!members} />
    </QueryClientProvider>,
  );
}
function click(name: string) {
  fireEvent.click(screen.getByRole("button", { name }));
}
function fill(name: string, value: string) {
  fireEvent.change(screen.getByLabelText(name), { target: { value } });
}
it("does not expose project settings to maintainers", () => {
  setup({ access_level: 40 });
  expect(screen.getByRole("heading", { name: "Page not found" })).toBeDefined();
  expect(screen.queryByRole("button")).toBeNull();
});
it("only allows an archived project to be unarchived", () => {
  setup({ archived: true });
  expect(screen.getByRole("button").textContent).toBe("Unarchive project");
});
it("blocks all archived project membership changes", () => {
  setup({ archived: true, members: true });
  expect(screen.queryByRole("button")).toBeNull();
});
it.each([false, true])(
  "updates roles with numeric IDs and blocks self changes for group=%s",
  async (group) => {
    const patch = vi.spyOn(api, "PATCH").mockRejectedValue(new ApiFailure(404));
    setup({ group, members: true });
    expect(screen.queryByRole("button", { name: "Remove @owner" })).toBeNull();
    click("Edit role for @dev");
    fill("Role for @dev", "40");
    click("Save role");
    expect(await screen.findByRole("alert")).toBeDefined();
    expect(patch).toHaveBeenCalledWith(
      group
        ? "/api/v1/groups/{id}/members/{user_id}"
        : "/api/v1/projects/{id}/members/{user_id}",
      { params: { path: { id: 7, user_id: 2 } }, body: { access_level: 40 } },
    );
  },
);
it("protects the last direct owner even for an inherited owner", () => {
  setup({ own: 3, members: true });
  expect(
    screen.queryByRole("button", { name: "Edit role for @owner" }),
  ).toBeNull();
});
it("confirms removal before sending DELETE", async () => {
  const remove = vi.spyOn(api, "DELETE").mockRejectedValue(new ApiFailure(404));
  setup({ members: true });
  click("Remove @dev");
  expect(remove).not.toHaveBeenCalled();
  click("Confirm removal");
  expect(await screen.findByRole("alert")).toBeDefined();
  expect(remove).toHaveBeenCalledWith(
    "/api/v1/projects/{id}/members/{user_id}",
    { params: { path: { id: 7, user_id: 2 } } },
  );
});
it("only submits changed settings", async () => {
  const patch = vi.spyOn(api, "PATCH").mockRejectedValue(new ApiFailure(409));
  setup();
  fill("Project path", "renamed");
  click("Save changes");
  expect(await screen.findByRole("alert")).toBeDefined();
  expect(patch).toHaveBeenCalledWith("/api/v1/projects/{id}", {
    params: { path: { id: 7 } },
    body: { path: "renamed" },
  });
});
it("requires the full project path then sudo before deletion", async () => {
  const remove = vi.spyOn(api, "DELETE");
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(401));
  setup();
  click("Delete project");
  fill("Confirm project path", "other/release");
  fill("Current password", crypto.randomUUID());
  click("Confirm deletion");
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /full project path/,
  );
  expect(post).not.toHaveBeenCalled();
  fill("Confirm project path", project.full_path);
  click("Confirm deletion");
  expect(await screen.findByText(/credentials or session/)).toBeDefined();
  expect(post.mock.calls[0]?.[0]).toBe("/api/v1/auth/sudo");
  expect(remove).not.toHaveBeenCalled();
});
it("only transfers to a different owned namespace", async () => {
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(409));
  setup();
  click("Transfer project");
  expect(
    screen.getAllByRole("option").map((opt) => opt.textContent),
  ).not.toContain("other");
  expect(
    screen.getAllByRole("option").map((opt) => opt.textContent),
  ).not.toContain("team");
  fill("Destination group", "14");
  fill("Confirm project path", project.full_path);
  click("Confirm transfer");
  expect(await screen.findByRole("alert")).toBeDefined();
  expect(post).toHaveBeenCalledWith("/api/v1/projects/{id}/transfer", {
    params: { path: { id: 7 } },
    body: { namespace_id: 14 },
  });
});
it("requires explicit restoration even with a valid link", async () => {
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(404));
  render(<Restore projectId="7" />);
  expect(post).not.toHaveBeenCalled();
  click("Restore project");
  expect(await screen.findByRole("alert")).toBeDefined();
  expect(post).toHaveBeenCalledWith("/api/v1/projects/{id}/restore", {
    params: { path: { id: 7 } },
  });
});
