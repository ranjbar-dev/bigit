import type { ReactNode } from "react";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { api } from "@/lib/api/client";
import { makeUser } from "@/features/profile/testing";
import { Breadcrumbs } from "./components";
import { FilterBar } from "./filters";
import { IssueList } from "./list";
import { parseFilters, type Issue, type Label, type Project } from "./model";
import { LabelPicker } from "./pickers";
import { IssueSidebar } from "./sidebar";

const navigation = vi.hoisted(() => ({
  search: "",
  push: vi.fn(),
}));
vi.mock("next/navigation", () => ({
  usePathname: () => "/eng/web/-/issues",
  useSearchParams: () => new URLSearchParams(navigation.search),
  useRouter: () => ({ push: navigation.push }),
}));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

const project: Project = {
  id: 7,
  namespace_id: 2,
  access_level: 20,
  visibility: "private",
  archived: false,
  merge_method: "merge",
  squash_option: "default_off",
  only_allow_merge_if_all_discussions_are_resolved: true,
  reset_approvals_on_push: true,
  remove_source_branch_after_merge: false,
  default_branch: "main",
  full_path: "eng/web",
  name: "Web",
};
const label = (id: number, name: string, color = "#6699cc"): Label => ({
  id,
  name,
  color,
  text_color: "#ffffff",
  description: "",
  project_id: 7,
});
const labels = [
  label(1, "bug", "#dc143c"),
  label(2, "priority::high"),
  label(3, "priority::low"),
];
const ada = { id: 4, username: "ada", name: "Ada Lovelace" };
const issue: Issue = {
  id: 100,
  iid: 1,
  project_id: 7,
  title: "Login fails",
  description: "",
  description_html: "",
  award_emoji: [],
  state: "opened",
  confidential: false,
  author: ada,
  assignees: [],
  labels: [labels[0], labels[1]],
  milestone: null,
  due_date: null,
  created_at: "2026-12-01T10:00:00Z",
  updated_at: "2026-12-01T10:00:00Z",
  upvotes: 0,
  downvotes: 0,
  user_notes_count: 0,
  references: { short: "#1", full: "eng/web#1" },
};

function ok<T>(data: T, headers: Record<string, string> = {}) {
  return { response: new Response(null, { status: 200, headers }), data };
}
function mount(node: ReactNode) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  client.setQueryData(["user"], makeUser({ id: 4 }));
  render(<QueryClientProvider client={client}>{node}</QueryClientProvider>);
  return client;
}
function mockApi() {
  return vi.spyOn(api, "GET").mockImplementation(((path: string) => {
    switch (path) {
      case "/api/v1/projects/{id}/issues":
        return Promise.resolve(ok([issue], { "X-Next-Cursor": "c2" }));
      case "/api/v1/projects/{id}/issues_statistics":
        return Promise.resolve(ok({ all: 3, opened: 2, closed: 1 }));
      case "/api/v1/projects/{id}/labels":
        return Promise.resolve(ok(labels));
      case "/api/v1/projects/{id}/users":
        return Promise.resolve(
          ok([{ ...ada, avatar_path: null, access_level: 50 }]),
        );
      case "/api/v1/projects/{id}/members":
        return Promise.resolve(
          ok([{ user_id: 4, username: "ada", access_level: 50 }]),
        );
      default:
        return Promise.resolve(ok([]));
    }
  }) as typeof api.GET);
}

beforeEach(() => {
  navigation.search = "";
  navigation.push.mockReset();
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("syncs the issue list with the address bar", async () => {
  navigation.search = "state=all&label_name[]=bug&sort=updated_desc";
  const get = mockApi();
  mount(<IssueList project={project} />);
  expect(
    await screen.findByRole("link", { name: "Login fails" }),
  ).toBeDefined();
  expect(get).toHaveBeenCalledWith("/api/v1/projects/{id}/issues", {
    params: {
      path: { id: "7" },
      query: expect.objectContaining({
        state: "all",
        labels: "bug",
        order_by: "updated_at",
        sort: "desc",
        per_page: 20,
      }) as unknown,
    },
  });
  const tabs = screen.getByRole("navigation", { name: "Issue state" });
  expect(
    within(tabs)
      .getByRole("link", { name: /Open\s*2/ })
      .getAttribute("href"),
  ).toBe("/eng/web/-/issues?label_name%5B%5D=bug&sort=updated_desc");
  expect(screen.getByLabelText<HTMLSelectElement>("Sort by").value).toBe(
    "updated_desc",
  );

  fireEvent.change(screen.getByLabelText("Search issues"), {
    target: { value: " login " },
  });
  fireEvent.submit(screen.getByRole("search"));
  expect(navigation.push).toHaveBeenLastCalledWith(
    "/eng/web/-/issues?state=all&search=login&label_name%5B%5D=bug&sort=updated_desc",
    { scroll: false },
  );
  fireEvent.click(
    screen.getByRole("button", { name: "Remove filter Label: bug" }),
  );
  expect(navigation.push).toHaveBeenLastCalledWith(
    "/eng/web/-/issues?state=all&sort=updated_desc",
    { scroll: false },
  );
  fireEvent.click(screen.getByRole("button", { name: /Next/ }));
  expect(navigation.push).toHaveBeenLastCalledWith(
    "/eng/web/-/issues?state=all&label_name%5B%5D=bug&sort=updated_desc&cursor=c2",
    { scroll: false },
  );
});

it("applies filters from the panel and resets pagination", async () => {
  const get = mockApi();
  const change = vi.fn();
  mount(
    <FilterBar
      filters={parseFilters(new URLSearchParams("cursor=xyz&search=old"))}
      onChange={change}
      choices={{
        labels,
        milestones: ["v1.0"],
        people: { source: { kind: "project", id: 7 } },
      }}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Filters" }));
  // The author list shows the project's people before anything is typed.
  fireEvent.focus(screen.getByRole("combobox", { name: "Author" }));
  const author = await screen.findByRole("option", { name: /@ada/ });
  expect(get).toHaveBeenCalledWith("/api/v1/projects/{id}/users", {
    params: {
      path: { id: "7" },
      query: { search: undefined, cursor: undefined, per_page: 20 },
    },
  });
  fireEvent.click(author);
  fireEvent.focus(screen.getByRole("combobox", { name: "Assignee" }));
  fireEvent.click(await screen.findByRole("option", { name: "No assignee" }));
  fireEvent.change(screen.getByLabelText("Milestone"), {
    target: { value: "None" },
  });
  fireEvent.change(screen.getByLabelText("Confidentiality"), {
    target: { value: "no" },
  });
  fireEvent.click(screen.getByRole("checkbox", { name: /priority::high/ }));
  fireEvent.click(screen.getByRole("button", { name: "Apply filters" }));
  expect(change).toHaveBeenCalledWith({
    state: "opened",
    sort: "created_date",
    search: "old",
    author: "ada",
    assignee: "None",
    labels: ["priority::high"],
    milestone: "None",
    confidential: false,
    cursor: undefined,
  });
});

it("shows scoped labels as exclusive in the label picker", () => {
  const change = vi.fn();
  render(
    <LabelPicker
      labels={labels}
      selected={["bug", "priority::low"]}
      onChange={change}
    />,
  );
  expect(
    screen.getByText(/choosing one replaces any other label/),
  ).toBeDefined();
  const high = screen.getByRole<HTMLInputElement>("checkbox", {
    name: "priority::high",
  });
  const low = screen.getByRole<HTMLInputElement>("checkbox", {
    name: "priority::low",
  });
  expect(low.checked).toBe(true);
  fireEvent.click(high);
  expect(change).toHaveBeenLastCalledWith(["bug", "priority::high"]);
  expect(high.checked).toBe(true);
  expect(low.checked).toBe(false);
  fireEvent.change(screen.getByLabelText("Search labels"), {
    target: { value: "bu" },
  });
  expect(screen.getAllByRole("checkbox")).toHaveLength(1);
});

it("offers sidebar editors only to roles that may use them and rolls back refusals", async () => {
  mockApi();
  const patch = vi.spyOn(api, "PATCH").mockResolvedValue({
    response: new Response(null, { status: 403 }),
    data: undefined,
  });
  const { toast } = await import("sonner");
  const guest = { ...project, access_level: 10 };
  const client = mount(
    <IssueSidebar
      project={guest}
      issue={issue}
      me={{ id: 9, username: "guest" }}
      participants={[ada]}
    />,
  );
  const aside = screen.getByRole("complementary", { name: "Issue details" });
  expect(
    within(aside).queryByRole("button", { name: "Edit labels" }),
  ).toBeNull();
  expect(
    within(aside).queryByRole("button", { name: "Edit confidentiality" }),
  ).toBeNull();
  expect(within(aside).getByText(/at least the Reporter role/)).toBeDefined();
  cleanup();

  client.clear();
  const cache = mount(
    <IssueSidebar
      project={project}
      issue={issue}
      me={{ id: 4, username: "ada" }}
      participants={[ada]}
    />,
  );
  cache.setQueryData(["issue", 7, 1], issue);
  fireEvent.click(screen.getByRole("button", { name: "Edit labels" }));
  fireEvent.click(
    await screen.findByRole("checkbox", { name: "priority::low" }),
  );
  await waitFor(() => {
    expect(patch).toHaveBeenCalledWith("/api/v1/projects/{id}/issues/{iid}", {
      params: { path: { id: "7", iid: 1 } },
      body: { labels: ["bug", "priority::low"] },
    });
  });
  await waitFor(() => {
    expect(toast.error).toHaveBeenCalledWith(
      expect.stringMatching(/Reporter role/),
    );
  });
  expect(
    cache.getQueryData<Issue>(["issue", 7, 1])?.labels.map((l) => l.name),
  ).toEqual(["bug", "priority::high"]);
  expect(screen.queryByText(/only members with at least/i)).toBeNull();
});

it("assigns people from the picker in the issue sidebar", async () => {
  mockApi();
  const patch = vi.spyOn(api, "PATCH").mockResolvedValue({
    response: new Response(null, { status: 200 }),
    data: { ...issue, assignees: [ada] },
  });
  const cache = mount(
    <IssueSidebar
      project={project}
      issue={issue}
      me={{ id: 4, username: "ada" }}
      participants={[ada]}
    />,
  );
  cache.setQueryData(["issue", 7, 1], issue);
  fireEvent.click(screen.getByRole("button", { name: "Edit assignees" }));
  const field = screen.getByRole("combobox", { name: "Search assignees" });
  expect(document.activeElement).toBe(field);
  const option = await screen.findByRole("option", { name: /@ada/ });
  expect(option.textContent).toContain("You");
  fireEvent.keyDown(field, { key: "Enter" });
  await waitFor(() => {
    expect(patch).toHaveBeenCalledWith("/api/v1/projects/{id}/issues/{iid}", {
      params: { path: { id: "7", iid: 1 } },
      body: { assignee_ids: [4] },
    });
  });
  expect(
    cache
      .getQueryData<Issue>(["issue", 7, 1])
      ?.assignees.map((a) => a.username),
  ).toEqual(["ada"]);
});

it("titles the tab from the breadcrumb trail, then the namespace", () => {
  render(
    <Breadcrumbs
      path="eng/web"
      trail={[
        { label: "Pipelines", href: "/eng/web/-/pipelines" },
        { label: "#4", href: "/eng/web/-/pipelines/4" },
        { label: "deploy" },
      ]}
    />,
  );
  expect(document.title).toBe("deploy · #4 · Pipelines · eng / web · BiGit");
});

it("lets a page replace the trail part of the tab title", () => {
  render(
    <Breadcrumbs
      path="eng/web"
      trail={[{ label: "Issues", href: "/eng/web/-/issues" }, { label: "#3" }]}
      title={["Fix the login (#3)", "Issues"]}
    />,
  );
  expect(document.title).toBe(
    "Fix the login (#3) · Issues · eng / web · BiGit",
  );
});
