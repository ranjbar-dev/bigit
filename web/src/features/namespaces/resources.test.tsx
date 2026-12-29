import {
  render,
  screen,
  cleanup,
  fireEvent,
  within,
} from "@testing-library/react";
import { afterEach, it, expect, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { api, type Models } from "@/lib/api/client";
import { Overview, Create } from "./resources";
import { Credentials } from "@/features/auth/credentials";

function cache() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
}
function page(data: unknown[]) {
  return { pages: [{ data, next: undefined }], pageParams: [0] };
}
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});
it.each([0, 10, 20, 30, 40, 50])(
  "uses the effective project access level %i for membership editing",
  (access_level) => {
    const client = cache();
    const project: Models["Project"] = {
      archived: false,
      merge_method: "merge",
      squash_option: "default_off",
      only_allow_merge_if_all_discussions_are_resolved: true,
      reset_approvals_on_push: true,
      remove_source_branch_after_merge: false,
      default_branch: "main",
      name: "Example",
      id: 1,
      namespace_id: 1,
      full_path: "team/demo",
      visibility: "internal",
      access_level,
    };
    client.setQueryData(["resource", project.full_path], project);
    client.setQueryData(
      ["members", "/api/v1/projects/{id}/members", project.id],
      page([]),
    );
    render(
      <QueryClientProvider client={client}>
        <Overview path={project.full_path} members />
      </QueryClientProvider>,
    );
    expect(Boolean(screen.queryByRole("button", { name: "Add member" }))).toBe(
      access_level === 50,
    );
  },
);
it("lists the people who have access through a group, with that group", () => {
  const client = cache();
  const project: Models["Project"] = {
    archived: false,
    merge_method: "merge",
    squash_option: "default_off",
    only_allow_merge_if_all_discussions_are_resolved: true,
    reset_approvals_on_push: true,
    remove_source_branch_after_merge: false,
    default_branch: "main",
    name: "Example",
    id: 1,
    namespace_id: 1,
    full_path: "team/demo",
    visibility: "private",
    access_level: 50,
  };
  client.setQueryData(["resource", project.full_path], project);
  client.setQueryData(
    ["members", "/api/v1/projects/{id}/members", project.id],
    page([]),
  );
  const member: Models["InheritedMember"] = {
    user_id: 5,
    username: "sam",
    name: "Sam",
    access_level: 30,
    source: { id: 3, name: "Team", full_path: "team" },
  };
  client.setQueryData(
    ["members", "/api/v1/projects/{id}/members/inherited", project.id],
    page([member]),
  );
  render(
    <QueryClientProvider client={client}>
      <Overview path={project.full_path} members />
    </QueryClientProvider>,
  );
  const row = within(
    screen.getByRole("list", { name: "Inherited members" }),
  ).getByRole("listitem");
  expect(row.textContent).toContain("Developer");
  expect(
    within(row).getByRole("link", { name: "team" }).getAttribute("href"),
  ).toBe("/team/-/settings/members");
  // Inherited roles are changed on the group, not here.
  expect(within(row).queryByRole("button")).toBeNull();
});
it("uses namespace IDs and limits project creation to writable groups", () => {
  const client = cache();
  client.setQueryData(["user"], { id: 99, default_visibility: "internal" });
  const groups: Models["Group"][] = [30, 40, 50].map((access_level) => ({
    id: access_level + 1,
    require_2fa: false,
    grace_days: 0,
    namespace_id: access_level + 2,
    name: "Group",
    full_path: "group-" + String(access_level),
    access_level,
  }));
  client.setQueryData(["group", "list"], page(groups));
  render(
    <QueryClientProvider client={client}>
      <Create kind="project" />
    </QueryClientProvider>,
  );
  expect(screen.getByLabelText<HTMLSelectElement>("Visibility").value).toBe(
    "internal",
  );
  expect(screen.queryByRole("option", { name: "group-30" })).toBeNull();
  expect(
    screen.getByRole<HTMLOptionElement>("option", { name: "group-40" }).value,
  ).toBe("42");
  expect(
    screen.getByRole<HTMLOptionElement>("option", { name: "group-50" }).value,
  ).toBe("52");
});
it("requires a token scope before reauthenticating", async () => {
  const client = cache();
  client.setQueryData(["tokens"], page([]));
  const post = vi.spyOn(api, "POST");
  render(
    <QueryClientProvider client={client}>
      <Credentials kind="tokens" />
    </QueryClientProvider>,
  );
  fireEvent.click(screen.getByRole("button", { name: "Add new token" }));
  fireEvent.change(screen.getByLabelText("Token name"), {
    target: { value: "Build" },
  });
  fireEvent.change(screen.getByLabelText("Expiration date"), {
    target: {
      value: new Date(Date.now() + 48 * 3600000).toISOString().slice(0, 10),
    },
  });
  fireEvent.change(screen.getByLabelText("Current password"), {
    target: { value: crypto.randomUUID() },
  });
  fireEvent.click(screen.getByRole("button", { name: "Create token" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(/scope/);
  expect(post).not.toHaveBeenCalled();
});

const moved: Models["Group"] = {
  id: 7,
  require_2fa: false,
  grace_days: 0,
  namespace_id: 8,
  name: "Moved group",
  full_path: "moved",
  access_level: 10,
};
function redirectedTo(url: string) {
  return vi.spyOn(api, "GET").mockResolvedValue({
    data: moved,
    response: new Proxy(new Response(JSON.stringify(moved)), {
      get: (target, key) =>
        key === "redirected"
          ? true
          : key === "url"
            ? url
            : (Reflect.get(target, key, target) as unknown),
    }),
  });
}
it("follows an old group path's redirect to the group as it is now", async () => {
  const get = redirectedTo(window.location.origin + "/api/v1/groups/moved");
  render(
    <QueryClientProvider client={cache()}>
      <Overview path="old" members={false} />
    </QueryClientProvider>,
  );
  expect(
    await screen.findByRole("heading", { name: "Moved group" }),
  ).toBeTruthy();
  expect(get).toHaveBeenCalledWith(
    "/api/v1/groups/{id}",
    expect.objectContaining({ redirect: "follow" }),
  );
});
it("refuses a redirect that leaves this origin's API", async () => {
  redirectedTo("https://elsewhere.example/api/v1/groups/moved");
  render(
    <QueryClientProvider client={cache()}>
      <Overview path="old" members={false} />
    </QueryClientProvider>,
  );
  expect(await screen.findByRole("button", { name: "Try again" })).toBeTruthy();
  expect(screen.queryByRole("heading", { name: "Moved group" })).toBeNull();
});
const limitedGroup: Models["Group"] = {
  id: 3,
  namespace_id: 9,
  name: "Ranking",
  full_path: "ranking",
  access_level: 0,
  limited: true,
  require_2fa: false,
  grace_days: 0,
  description: "",
};
it("shows a limited group read-only with only the visible children", async () => {
  const client = cache();
  client.setQueryData(["resource", "ranking"], limitedGroup);
  const get = vi.spyOn(api, "GET").mockImplementation(((path: string) =>
    Promise.resolve({
      response: new Response(null),
      data: path.endsWith("/projects")
        ? [
            {
              id: 5,
              name: "fxexplorer",
              namespace_id: 9,
              full_path: "ranking/fxexplorer",
              visibility: "private",
              access_level: 30,
              archived: false,
              default_branch: "main",
              merge_method: "merge",
              squash_option: "default_off",
              only_allow_merge_if_all_discussions_are_resolved: false,
              reset_approvals_on_push: false,
              remove_source_branch_after_merge: false,
              description: "",
            },
          ]
        : [],
    })) as never);
  render(
    <QueryClientProvider client={client}>
      <Overview path="ranking" members={false} />
    </QueryClientProvider>,
  );
  expect(screen.getByText(/You are not a member of this group/)).toBeDefined();
  expect(screen.queryByText(/Your access level/)).toBeNull();
  expect(await screen.findByRole("link", { name: "fxexplorer" })).toBeDefined();
  expect(screen.queryByRole("link", { name: "Settings" })).toBeNull();
  expect(screen.queryByRole("link", { name: /New project/ })).toBeNull();
  expect(screen.queryByRole("link", { name: /New subgroup/ })).toBeNull();
  expect(
    screen.getByRole("link", { name: "Members" }).getAttribute("href"),
  ).toBe("/ranking/-/settings/members");
  // Only the two child lists were asked for; nothing hidden is requested.
  expect(get.mock.calls.map((call) => call[0]).sort()).toEqual([
    "/api/v1/groups/{id}/projects",
    "/api/v1/groups/{id}/subgroups",
  ]);
});
it("lists a limited group's members without management controls", () => {
  const client = cache();
  client.setQueryData(["resource", "ranking"], limitedGroup);
  client.setQueryData(
    ["members", "/api/v1/groups/{id}/members", limitedGroup.id],
    page([
      {
        user_id: 1,
        username: "owner",
        name: "Owner",
        avatar_path: null,
        is_bot: false,
        access_level: 50,
      },
    ]),
  );
  render(
    <QueryClientProvider client={client}>
      <Overview path="ranking" members />
    </QueryClientProvider>,
  );
  expect(
    screen.getByText("Who has access, directly or through a group."),
  ).toBeDefined();
  expect(screen.getByText("@owner")).toBeDefined();
  expect(screen.queryByRole("button", { name: "Add member" })).toBeNull();
  expect(screen.queryByRole("button", { name: /Edit role/ })).toBeNull();
  expect(screen.queryByRole("button", { name: /Remove/ })).toBeNull();
});

it("titles the tab after the project, and Members after the page", () => {
  const client = cache();
  const group: Models["Group"] = {
    id: 3,
    namespace_id: 3,
    name: "Team",
    full_path: "team",
    grace_days: 7,
    require_2fa: false,
    access_level: 50,
  };
  client.setQueryData(["resource", "team"], group);
  client.setQueryData(
    ["members", "/api/v1/groups/{id}/members", group.id],
    page([]),
  );
  render(
    <QueryClientProvider client={client}>
      <Overview path="team" members />
    </QueryClientProvider>,
  );
  expect(document.title).toBe("Members · team · BGit");
});

it("titles the new project page", () => {
  vi.spyOn(api, "GET").mockResolvedValue({
    response: new Response(),
    data: [],
  });
  render(
    <QueryClientProvider client={cache()}>
      <Create kind="project" />
    </QueryClientProvider>,
  );
  expect(document.title).toBe("New project · BGit");
});
