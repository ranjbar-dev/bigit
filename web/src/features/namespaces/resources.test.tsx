import { render, screen, cleanup, fireEvent } from "@testing-library/react";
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
