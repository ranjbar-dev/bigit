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
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api, type Models } from "@/lib/api/client";
import { makeUser } from "@/features/profile/testing";
import type { Project } from "@/features/issues/model";
import { Changes } from "./diffs";
import { MergeRequestDetail } from "./detail";
import { MrFilterBar } from "./list";
import { MrSidebar } from "./sidebar";
import {
  blockedReason,
  linePosition,
  mrFilterSearch,
  mrListQuery,
  mrPermissions,
  parseMrFilters,
  parseSuggestions,
  type MergeRequest,
  type Mergeability,
} from "./model";
import { ReviewProvider } from "./review";
import { MergeWidget } from "./widget";

const navigation = vi.hoisted(() => ({ search: "", push: vi.fn() }));
vi.mock("next/navigation", () => ({
  usePathname: () => "/eng/web/-/merge_requests/3/diffs",
  useSearchParams: () => new URLSearchParams(navigation.search),
  useRouter: () => ({ push: navigation.push }),
}));
vi.mock("next-themes", () => ({
  useTheme: () => ({ resolvedTheme: "light" }),
}));
vi.mock("@/features/repository/highlight", () => ({
  highlight: () => Promise.resolve(null),
}));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});
beforeEach(() => {
  navigation.search = "";
  navigation.push.mockReset();
});

const project: Project = {
  id: 7,
  namespace_id: 2,
  access_level: 30,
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
const ada = { id: 4, username: "ada", name: "Ada Lovelace" };
const bob = { id: 5, username: "bob", name: "Bob Ross" };
const refs = {
  base_sha: "b".repeat(40),
  start_sha: "s".repeat(40),
  head_sha: "h".repeat(40),
};
const mr: MergeRequest = {
  id: 300,
  iid: 3,
  project_id: 7,
  source_project_id: 7,
  target_project_id: 7,
  title: "Add greeting",
  description: "",
  description_html: "",
  state: "opened",
  draft: false,
  author: bob,
  assignees: [],
  reviewers: [],
  labels: [],
  milestone: null,
  award_emoji: [],
  blocking_discussions_resolved: true,
  has_conflicts: false,
  merge_status: "can_be_merged",
  sha: refs.head_sha,
  diff_refs: refs,
  should_remove_source_branch: true,
  squash: false,
  source_branch: "greet",
  target_branch: "main",
  created_at: "2026-12-01T10:00:00Z",
  updated_at: "2026-12-01T10:00:00Z",
  upvotes: 0,
  downvotes: 0,
  user_notes_count: 0,
  references: { short: "!3", full: "eng/web!3" },
};
const passing = [
  "not_open",
  "draft_status",
  "commits_status",
  "conflict",
  "discussions_not_resolved",
  "not_approved",
].map((name) => ({ name, status: "success", message: "" }));
function mergeability(extra: Partial<Mergeability> = {}): Mergeability {
  return {
    checks: passing,
    conflicts: [],
    default_merge_commit_message: "Merge branch 'greet' into 'main'",
    default_squash_commit_message: "Add greeting",
    detailed_merge_status: "mergeable",
    merge_method: "merge",
    mergeable: true,
    sha: refs.head_sha,
    squash_option: "default_off",
    user_can_merge: true,
    ...extra,
  };
}
const approvals = (
  extra: Partial<Models["Approvals"]> = {},
): Models["Approvals"] => ({
  approvals_left: 0,
  approvals_required: 0,
  approved: true,
  approved_by: [],
  user_can_approve: true,
  user_has_approved: false,
  ...extra,
});

function ok<T>(data: T, status = 200) {
  return { response: new Response(null, { status }), data };
}
function fail(status: number) {
  return {
    response: new Response(null, { status }),
    error: {
      type: "about:blank",
      status,
      title: "Conflict",
      detail: "Conflict",
    },
  };
}
function mount(node: ReactNode, user = makeUser({ id: 4 })) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  client.setQueryData(["user"], user);
  render(<QueryClientProvider client={client}>{node}</QueryClientProvider>);
  return client;
}
type Routes = Record<string, () => unknown>;
function mockGet(routes: Routes) {
  return vi.spyOn(api, "GET").mockImplementation((path: string) => {
    const route = routes[path] as (() => unknown) | undefined;
    return Promise.resolve(route ? route() : ok([]));
  });
}

describe("model", () => {
  it("round-trips merge request filters through the URL", () => {
    const filters = parseMrFilters(
      new URLSearchParams(
        "state=merged&assignee_username=alice&reviewer_id=None&draft=no&target_branch=main&label_name[]=bug&sort=updated_desc&confidential=yes",
      ),
    );
    expect(filters).toMatchObject({
      state: "merged",
      assignee: "alice",
      reviewer: "None",
      draft: false,
      target: "main",
      labels: ["bug"],
    });
    const search = mrFilterSearch(filters);
    expect(search).toContain("state=merged");
    expect(search).toContain("assignee_username=alice");
    expect(search).toContain("reviewer_id=None");
    expect(search).toContain("draft=no");
    expect(search).not.toContain("confidential");
    expect(parseMrFilters(new URLSearchParams(search.slice(1)))).toEqual(
      filters,
    );
    expect(mrListQuery(filters)).toMatchObject({
      state: "merged",
      assignee_username: "alice",
      assignee_id: undefined,
      reviewer_id: "None",
      reviewer_username: undefined,
      draft: false,
      target_branch: "main",
      labels: "bug",
    });
    // Invalid values are dropped rather than sent to the API.
    expect(
      parseMrFilters(
        new URLSearchParams(
          "assignee_id=5&reviewer_username=a b&draft=maybe&state=x",
        ),
      ),
    ).toMatchObject({
      state: "opened",
      assignee: undefined,
      reviewer: undefined,
      draft: undefined,
    });
  });

  it("parses suggestion blocks and builds line positions", () => {
    expect(
      parseSuggestions(
        "Try:\n\n```suggestion:-1+2\nconst a = 1;\nconst b = 2;\n```\n\n````suggestion\n```\n````",
      ),
    ).toEqual([
      { above: 1, below: 2, lines: ["const a = 1;", "const b = 2;"] },
      { above: 0, below: 0, lines: ["```"] },
    ]);
    expect(parseSuggestions("```js\nnot a suggestion\n```")).toEqual([]);
    const file = { old_path: "a.ts", new_path: "a.ts" };
    expect(
      linePosition(refs, file, {
        type: "new",
        old_line: null,
        new_line: 4,
        line_code: "f_0_4",
      }),
    ).toEqual({
      ...refs,
      ...file,
      old_line: null,
      new_line: 4,
      line_code: "f_0_4",
      position_type: "text",
    });
    expect(
      linePosition(refs, file, {
        type: "old",
        old_line: 3,
        new_line: null,
        line_code: "f_3_0",
      }),
    ).toMatchObject({ old_line: 3, new_line: null });
  });

  it("explains why merging is blocked and who may act", () => {
    expect(blockedReason(mergeability())).toBeUndefined();
    expect(
      blockedReason(
        mergeability({
          mergeable: false,
          checks: [
            {
              name: "draft_status",
              status: "failed",
              message: "Merge request must not be a draft",
            },
          ],
        }),
      ),
    ).toBe("Merge request must not be a draft");
    expect(blockedReason(mergeability({ user_can_merge: false }))).toMatch(
      /not allowed/,
    );
    const can = mrPermissions(project, 4, mr);
    expect(can.approve).toBe(true);
    expect(mrPermissions(project, 5, mr).approve).toBe(false);
    expect(
      mrPermissions({ ...project, access_level: 20 }, 4, mr),
    ).toMatchObject({
      metadata: false,
      push: false,
      approve: false,
      update: false,
    });
  });
});

describe("MrFilterBar", () => {
  it("shows the merge request tokens and applies the draft filter", async () => {
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(null, { status: 200 }),
      data: [],
    });
    const onChange = vi.fn();
    const filters = parseMrFilters(
      new URLSearchParams("reviewer_username=bob&target_branch=release"),
    );
    mount(
      <MrFilterBar
        filters={filters}
        onChange={onChange}
        choices={{
          labels: [],
          milestones: [],
          people: { source: { kind: "project", id: 7 } },
          branches: ["main", "release"],
        }}
      />,
    );
    const active = screen.getByRole("list", { name: "Active filters" });
    within(active).getByRole("button", {
      name: "Remove filter Reviewer: @bob",
    });
    fireEvent.click(
      within(active).getByRole("button", {
        name: "Remove filter Target branch: release",
      }),
    );
    expect(onChange).toHaveBeenLastCalledWith(
      expect.objectContaining({ target: undefined, reviewer: "bob" }),
    );
    fireEvent.click(screen.getByRole("button", { name: /^Filters/ }));
    const form = screen.getByRole("form", { name: "Filter merge requests" });
    fireEvent.change(within(form).getByLabelText("Draft"), {
      target: { value: "yes" },
    });
    // The reviewer from the address bar is shown as the current choice.
    expect(
      within(form).getByRole("list", { name: "Selected: Reviewer" })
        .textContent,
    ).toContain("@bob");
    fireEvent.focus(within(form).getByRole("combobox", { name: "Assignee" }));
    fireEvent.click(
      await within(form).findByRole("option", { name: "No assignee" }),
    );
    fireEvent.click(
      within(form).getByRole("button", { name: "Apply filters" }),
    );
    expect(onChange).toHaveBeenLastCalledWith(
      expect.objectContaining({
        draft: true,
        assignee: "None",
        reviewer: "bob",
      }),
    );
  });
});

describe("MrSidebar reviewers", () => {
  it("picks reviewers from the project's people and keeps Guests out", async () => {
    mockGet({
      "/api/v1/projects/{id}/users": () =>
        ok([
          { ...ada, avatar_path: null, access_level: 30 },
          { id: 8, username: "gus", name: "Gus Guest", access_level: 10 },
        ]),
      "/api/v1/projects/{id}/merge_requests/{iid}/approvals": () =>
        ok(approvals()),
    });
    const patch = vi.spyOn(api, "PATCH").mockResolvedValue(ok(mr));
    mount(<MrSidebar project={project} mr={mr} me={4} participants={[bob]} />);
    fireEvent.click(screen.getByRole("button", { name: "Edit reviewers" }));
    const list = await screen.findByRole("listbox", { name: "Reviewers" });
    await within(list).findByRole("option", { name: /@gus/ });
    const [me, guest] = within(list).getAllByRole("option");
    expect(me.textContent).toContain("You");
    expect(guest.getAttribute("aria-disabled")).toBe("true");
    expect(guest.textContent).toContain("Guests cannot review");
    fireEvent.click(guest);
    expect(patch).not.toHaveBeenCalled();
    fireEvent.click(me);
    await waitFor(() => {
      expect(patch).toHaveBeenCalledWith(
        "/api/v1/projects/{id}/merge_requests/{iid}",
        { params: { path: { id: "7", iid: 3 } }, body: { reviewer_ids: [4] } },
      );
    });
  });
});

describe("MergeWidget", () => {
  const widget = () =>
    screen.getByRole("region", { name: "Merge request status" });

  it.each([
    ["not_open", "Merge request must be open"],
    ["draft_status", "Merge request must not be a draft"],
    ["commits_status", "Source branch must exist and contain changes"],
    ["conflict", "Merge conflicts must be resolved"],
    ["need_rebase", "Source branch must be rebased onto the target branch"],
    ["discussions_not_resolved", "All threads must be resolved"],
    ["not_approved", "All required approvals must be given"],
    ["code_owner_approval", "Code owner approval is required"],
  ])("blocks merging while %s fails", async (name, message) => {
    mockGet({
      "/api/v1/projects/{id}/merge_requests/{iid}/approvals": () =>
        ok(approvals()),
      "/api/v1/projects/{id}/merge_requests/{iid}/mergeability": () =>
        ok(
          mergeability({
            mergeable: false,
            checks: [
              ...passing.filter((c) => c.name !== name),
              { name, status: "failed", message },
            ],
          }),
        ),
    });
    mount(<MergeWidget project={project} mr={mr} me={4} />);
    const merge = await within(widget()).findByRole("button", {
      name: "Merge",
    });
    expect((merge as HTMLButtonElement).disabled).toBe(true);
    const reason = document.getElementById(
      merge.getAttribute("aria-describedby") ?? "",
    );
    expect(reason?.textContent).toBe(message);
    expect(
      within(widget()).getByText(/^Failed:/).parentElement?.textContent,
    ).toContain(message);
    if (name === "need_rebase")
      within(widget()).getByRole("button", { name: "Rebase" });
  });

  it("approves with the head sha and shows the approver", async () => {
    let state = approvals({
      approvals_required: 1,
      approvals_left: 1,
      approved: false,
    });
    mockGet({
      "/api/v1/projects/{id}/merge_requests/{iid}/approvals": () => ok(state),
      "/api/v1/projects/{id}/merge_requests/{iid}/mergeability": () =>
        ok(mergeability()),
    });
    const post = vi.spyOn(api, "POST").mockImplementation(() => {
      state = approvals({
        approvals_required: 1,
        approved_by: [{ user: ada, created_at: "2026-12-02T10:00:00Z" }],
        user_has_approved: true,
        user_can_approve: false,
      });
      return Promise.resolve(ok(state));
    });
    mount(<MergeWidget project={project} mr={mr} me={4} />);
    expect(
      await within(widget()).findByText(/Requires 1 approval/),
    ).toBeTruthy();
    fireEvent.click(within(widget()).getByRole("button", { name: "Approve" }));
    await within(widget()).findByRole("button", { name: "Revoke approval" });
    expect(post).toHaveBeenCalledWith(
      "/api/v1/projects/{id}/merge_requests/{iid}/approve",
      { params: { path: { id: "7", iid: 3 }, query: { sha: refs.head_sha } } },
    );
    expect(widget().textContent).toContain("Approved by");
    expect(widget().textContent).toContain("Ada Lovelace");
  });

  it("explains a 409 from a stale head and reloads the checks", async () => {
    const get = mockGet({
      "/api/v1/projects/{id}/merge_requests/{iid}/approvals": () =>
        ok(approvals()),
      "/api/v1/projects/{id}/merge_requests/{iid}/mergeability": () =>
        ok(mergeability()),
    });
    const put = vi.spyOn(api, "PUT").mockResolvedValue(fail(409));
    mount(<MergeWidget project={project} mr={mr} me={4} />);
    expect(await within(widget()).findByText("Ready to merge!")).toBeTruthy();
    const checks = () =>
      get.mock.calls.filter((call) => String(call[0]).endsWith("/mergeability"))
        .length;
    const before = checks();
    fireEvent.click(
      within(widget()).getByRole("checkbox", { name: "Squash commits" }),
    );
    fireEvent.click(within(widget()).getByRole("button", { name: "Merge" }));
    expect((await within(widget()).findByRole("alert")).textContent).toMatch(
      /source branch changed or another merge is in progress/,
    );
    expect(put.mock.calls[0][1]).toMatchObject({
      body: {
        sha: refs.head_sha,
        squash: true,
        should_remove_source_branch: true,
      },
    });
    await waitFor(() => {
      expect(checks()).toBeGreaterThan(before);
    });
  });

  it("shows the merged outcome with the merge commit and closed issues", async () => {
    mockGet({
      "/api/v1/projects/{id}/merge_requests/{iid}/approvals": () =>
        ok(approvals()),
      "/api/v1/projects/{id}/merge_requests/{iid}/closes_issues": () =>
        ok([
          {
            id: 1,
            iid: 9,
            project_id: 7,
            state: "closed",
            title: "Greeting missing",
            references: { short: "#9", full: "eng/web#9" },
          },
        ]),
    });
    mount(
      <MergeWidget
        project={project}
        mr={{
          ...mr,
          state: "merged",
          merged_by: ada,
          merge_commit_sha: "c".repeat(40),
        }}
        me={4}
      />,
    );
    const closed = await within(widget()).findByRole("list", {
      name: "Closed issues",
    });
    expect(closed.textContent).toContain("#9");
    expect(
      within(widget())
        .getByRole("link", { name: "cccccccc" })
        .getAttribute("href"),
    ).toBe("/eng/web/-/commit/" + "c".repeat(40));
    expect(widget().textContent).toContain("Merged by Ada Lovelace");
  });
});

describe("Changes", () => {
  const file = (
    extra: Partial<Models["DiffFile"]> = {},
  ): Models["DiffFile"] => ({
    old_path: "src/greet.ts",
    new_path: "src/greet.ts",
    old_id: "0".repeat(40),
    new_id: "1".repeat(40),
    old_mode: "100644",
    new_mode: "100644",
    file_hash: "abc",
    status: "modified",
    additions: 1,
    deletions: 1,
    binary: false,
    collapsed: false,
    too_large: false,
    new_file: false,
    deleted_file: false,
    renamed_file: false,
    submodule: false,
    viewed: false,
    hunks: [
      {
        header: "@@ -1,2 +1,2 @@",
        old_start: 1,
        old_lines: 2,
        new_start: 1,
        new_lines: 2,
        lines: [
          {
            type: "context",
            old_line: 1,
            new_line: 1,
            text: "export function greet() {",
            line_code: "abc_1_1",
            no_newline: false,
          },
          {
            type: "old",
            old_line: 2,
            new_line: null,
            text: "  let a = 1;",
            line_code: "abc_2_1",
            no_newline: false,
          },
          {
            type: "new",
            old_line: null,
            new_line: 2,
            text: "  let a = 2;",
            line_code: "abc_2_2",
            no_newline: false,
          },
        ],
      },
    ],
    ...extra,
  });
  const suggestionNote: Models["Note"] = {
    id: 41,
    discussion_id: 40,
    author: ada,
    body: "Prefer const.\n\n```suggestion:-0+0\n  const a = 2;\n```",
    body_html:
      '<p>Prefer const.</p><div class="md-suggestion"><pre><code>  const a = 2;</code></pre></div>',
    award_emoji: [],
    created_at: "2026-12-02T10:00:00Z",
    updated_at: "2026-12-02T10:00:00Z",
    system: false,
    position: {
      ...refs,
      old_path: "src/greet.ts",
      new_path: "src/greet.ts",
      old_line: null,
      new_line: 2,
      line_code: "abc_2_2",
      position_type: "text",
    },
  };
  function routes(
    files: Models["DiffFile"][],
    discussions: Models["Discussion"][] = [],
  ) {
    return mockGet({
      "/api/v1/projects/{id}/merge_requests/{iid}/versions": () =>
        ok([
          {
            id: 12,
            head_commit_sha: refs.head_sha,
            start_commit_sha: refs.start_sha,
            base_commit_sha: refs.base_sha,
            commits_count: 1,
            created_at: "2026-12-01T10:00:00Z",
          },
        ]),
      "/api/v1/projects/{id}/merge_requests/{iid}/changes": () =>
        ok({
          additions: 1,
          deletions: 1,
          diff_refs: refs,
          files,
          overflow: false,
          total_files: files.length,
          version_id: 12,
        }),
      "/api/v1/projects/{id}/merge_requests/{iid}/changes/file": () =>
        ok(
          file({ file_hash: "big", new_path: "big.txt", old_path: "big.txt" }),
        ),
      "/api/v1/projects/{id}/merge_requests/{iid}/discussions": () =>
        ok(discussions),
    });
  }
  const view = () =>
    mount(
      <ReviewProvider project={project} mr={mr} me={4}>
        <Changes />
      </ReviewProvider>,
    );

  it("anchors lines by line code and shows collapsed and too-large files", async () => {
    routes([
      file(),
      file({
        file_hash: "big",
        new_path: "big.txt",
        old_path: "big.txt",
        collapsed: true,
        hunks: [],
      }),
      file({
        file_hash: "huge",
        new_path: "huge.bin",
        old_path: "huge.bin",
        too_large: true,
        hunks: [],
      }),
    ]);
    view();
    const greet = await screen.findByRole("listitem", { name: "src/greet.ts" });
    const added = within(greet)
      .getByText("let a = 2;", { exact: false })
      .closest("tr");
    if (!added) throw new Error("The added line has no row");
    expect(added.getAttribute("id")).toBe("abc_2_2");
    expect(
      within(added).getByRole("link", { name: "2" }).getAttribute("href"),
    ).toBe("#abc_2_2");
    expect(
      within(
        await screen.findByRole("listitem", { name: "huge.bin" }),
      ).getByText(/too large to display/),
    ).toBeTruthy();
    const big = await screen.findByRole("listitem", { name: "big.txt" });
    fireEvent.click(within(big).getByRole("button", { name: "Load diff" }));
    expect(
      await within(big).findByText("let a = 2;", { exact: false }),
    ).toBeTruthy();
  });

  it("starts a diff thread with the line's position and inserts a suggestion", async () => {
    routes([file()]);
    const post = vi.spyOn(api, "POST").mockResolvedValue(ok({}));
    view();
    fireEvent.click(
      await screen.findByRole("button", {
        name: "Add a comment to new line 2 of src/greet.ts",
      }),
    );
    const form = screen.getByRole("form", { name: "Comment on line 2" });
    const editor = within(form).getByRole("textbox", {
      name: "Comment on line 2",
    });
    fireEvent.click(
      within(form).getByRole("button", { name: "Insert suggestion" }),
    );
    expect((editor as HTMLTextAreaElement).value).toBe(
      "```suggestion:-0+0\n  let a = 2;\n```\n",
    );
    fireEvent.click(
      within(form).getByRole("button", { name: "Start a thread" }),
    );
    await waitFor(() => {
      expect(post).toHaveBeenCalled();
    });
    expect(post.mock.calls[0][0]).toBe(
      "/api/v1/projects/{id}/merge_requests/{iid}/discussions",
    );
    expect(post.mock.calls[0][1]).toMatchObject({
      body: {
        body: "```suggestion:-0+0\n  let a = 2;\n```\n",
        position: {
          ...refs,
          old_path: "src/greet.ts",
          new_path: "src/greet.ts",
          old_line: null,
          new_line: 2,
          line_code: "abc_2_2",
          position_type: "text",
        },
      },
    });
  });

  it("renders a suggestion next to its line and applies it", async () => {
    routes(
      [file()],
      [
        {
          id: 40,
          individual_note: false,
          resolvable: true,
          resolved: false,
          outdated: false,
          notes: [suggestionNote],
        },
      ],
    );
    const post = vi.spyOn(api, "POST").mockResolvedValue(ok({}));
    view();
    const thread = await screen.findByRole("group", {
      name: "Thread on this line",
    });
    const card = within(thread).getByRole("figure", {
      name: "Suggested change",
    });
    expect(within(card).getByText("let a = 2;", { exact: false })).toBeTruthy();
    expect(
      within(card).getByText("const a = 2;", { exact: false }),
    ).toBeTruthy();
    fireEvent.click(
      within(card).getByRole("button", { name: "Apply suggestion" }),
    );
    await waitFor(() => {
      expect(post).toHaveBeenCalledWith(
        "/api/v1/projects/{id}/merge_requests/{iid}/suggestions/{note_id}/apply",
        {
          params: { path: { id: "7", iid: 3, note_id: 41 } },
          body: { commit_message: null },
        },
      );
    });
  });

  it("explains a stale suggestion (409)", async () => {
    const { toast } = await import("sonner");
    routes(
      [file()],
      [
        {
          id: 40,
          individual_note: false,
          resolvable: true,
          resolved: false,
          outdated: false,
          notes: [suggestionNote],
        },
      ],
    );
    vi.spyOn(api, "POST").mockResolvedValue(fail(409));
    view();
    const card = await screen.findByRole("figure", {
      name: "Suggested change",
    });
    fireEvent.click(
      within(card).getByRole("button", { name: "Apply suggestion" }),
    );
    await waitFor(() => {
      expect(toast.error).toHaveBeenCalledWith(
        expect.stringMatching(/can’t be applied/),
      );
    });
  });
});

describe("tab title", () => {
  it("starts from the merge request number while it loads", () => {
    mockGet({});
    mount(<MergeRequestDetail project={project} iid={3} tab="overview" />);
    expect(document.title).toBe("!3 · Merge requests · eng / web · BiGit");
  });
});
