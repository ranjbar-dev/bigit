import { afterEach, expect, it, vi } from "vitest";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { api, ApiFailure } from "@/lib/api/client";
import { Repository } from "./repository";
import { Clone, repositoryView } from "./browser";
import { History, Signature } from "./history";
import { decode, DownloadFile, FileView } from "./file";
import { highlight } from "./highlight";
import { refName, ruleSchema } from "./refs";
import { RepositorySettings } from "./settings";
import { link, repositoryRoute, matchPath, type Project } from "./model";
import { Create } from "@/features/namespaces/resources";
import type { ReactNode } from "react";
import { ShortcutsProvider } from "@/features/shortcuts/provider";

const push = vi.fn();
let pathname = "/group/release/-/tree/main";
vi.mock("next/navigation", () => ({
  usePathname: () => pathname,
  useSearchParams: () => new URLSearchParams(),
  useRouter: () => ({ push, replace: vi.fn() }),
}));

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
const browse = { project, revision: "main", path: "" };
function client() {
  return new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
}
function mount(node: ReactNode, cache = client()) {
  render(
    <QueryClientProvider client={cache}>
      <ShortcutsProvider>{node}</ShortcutsProvider>
    </QueryClientProvider>,
  );
}
function page(items: unknown[]) {
  return { pages: [{ data: items }], pageParams: [""] };
}
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

it("encodes refs as one segment and preserves literal file characters", () => {
  expect(link(project, "blob", "feature/one", "src/file #?.rs")).toBe(
    "/group/release/-/blob/feature%2Fone/src/file%20%23%3F.rs",
  );
  expect(repositoryRoute(["blob", "feature/one", "src", "file #?.rs"])).toBe(
    true,
  );
  for (const route of [
    ["blob", "main"],
    ["raw", "../branch", "doc"],
    ["blob", "main", "docs/pass"],
    ["tree", "main", ".."],
    ["tree", "main", "a\\b"],
    ["compare", "...bad"],
    ["settings", "unknown"],
  ])
    expect(repositoryRoute(route)).toBe(false);
});
it("ranks ordered fuzzy matches and rejects out-of-order letters", () => {
  expect(matchPath("src/bin/main.rs", "sbmr")).toBeGreaterThanOrEqual(0);
  expect(matchPath("src/bin/main.rs", "BMS")).toBeGreaterThanOrEqual(0);
  expect(matchPath("README.md", "mzr")).toBe(-1);
});
it("does not fetch private files or offer clone URLs to guests", () => {
  const get = vi.spyOn(api, "GET");
  mount(<Repository project={{ ...project, access_level: 10 }} route={[]} />);
  expect(screen.getByText(/Reporter role/)).toBeDefined();
  expect(get).not.toHaveBeenCalled();
});
it("offers the SSH and HTTPS clone URLs the API reports", () => {
  mount(
    <Clone
      browse={{
        ...browse,
        project: {
          ...project,
          http_url_to_repo: "https://git.example.org/group/release.git",
          ssh_url_to_repo: "git@git.example.org:group/release.git",
        },
      }}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Code" }));
  expect(
    screen
      .getByRole("link", { name: "Verify SSH host key" })
      .getAttribute("href"),
  ).toBe("/-/ssh-help");
  expect(
    screen.getByLabelText<HTMLInputElement>("Clone with HTTPS").value,
  ).toBe("https://git.example.org/group/release.git");
  expect(screen.getByLabelText<HTMLInputElement>("Clone with SSH").value).toBe(
    "git@git.example.org:group/release.git",
  );
});
it("opens file finder with t and only includes matching file paths", () => {
  const cache = client();
  cache.setQueryData(["tree", 19, "main", "", false], page([]));
  cache.setQueryData(
    ["tree", 19, "main", "", true],
    page([
      { kind: "blob", path: "src/lib.rs" },
      { kind: "tree", path: "src" },
      { kind: "blob", path: "README.md" },
    ]),
  );
  mount(<Repository project={project} route={[]} />, cache);
  expect(screen.getByText(/repository is empty/)).toBeDefined();
  fireEvent.keyDown(document, { key: "t" });
  fireEvent.change(screen.getByLabelText("Search files"), {
    target: { value: "slrs" },
  });
  expect(
    screen.getByRole("link", { name: "src/lib.rs" }).getAttribute("href"),
  ).toBe("/group/release/-/blob/main/src/lib.rs");
  expect(screen.queryByText("README.md")).toBeNull();
});
it("highlights Rust source without interpreting markup as HTML", async () => {
  const source = 'let value = "<script>";';
  const tokens = await highlight("src/lib.rs", source, false);
  expect(tokens?.[0].map((token) => token.content).join("")).toBe(source);
  expect(new Set(tokens?.[0].map((token) => token.color)).size).toBeGreaterThan(
    1,
  );
  expect(await highlight("src/file.unknown", source, false)).toBeNull();
});
it("distinguishes UTF-8 text from binary data", () => {
  expect(decode("4pyT")).toBe("✓");
  expect(decode("AA==")).toBeNull();
  expect(decode("/w==")).toBeNull();
});
it("renders only sanitized HTML from the Markdown endpoint", () => {
  const cache = client();
  cache.setQueryData(["file", 19, "main", "README.md"], {
    id: "a",
    path: "README.md",
    size: 30,
    content: btoa("<script>bad()</script>"),
    rendered_html: "<h2>Welcome</h2>",
  });
  mount(<FileView browse={{ ...browse, path: "README.md" }} />, cache);
  expect(screen.getByRole("heading", { name: "Welcome" })).toBeDefined();
  expect(document.querySelector("article script")).toBeNull();
});
it("shows the SHA-256 of a file", () => {
  const cache = client();
  const sha256 = "ab".repeat(32);
  cache.setQueryData(["file", 19, "main", "a.txt"], {
    id: "a",
    path: "a.txt",
    size: 1,
    content: btoa("a"),
    sha256,
  });
  mount(<FileView browse={{ ...browse, path: "a.txt" }} />, cache);
  expect(screen.getByText(sha256)).toBeDefined();
});
it("reports a failed integrity check when downloading checksums", async () => {
  const get = vi.spyOn(api, "GET").mockRejectedValue(new ApiFailure(422));
  mount(<DownloadFile {...browse} format="SHA256SUMS" />);
  fireEvent.click(screen.getByRole("button", { name: "SHA256SUMS" }));
  expect(await screen.findByText(/Integrity check failed/)).toBeDefined();
  expect(get.mock.calls[0]?.[0]).toBe(
    "/api/v1/projects/{id}/repository/checksums",
  );
});
it.each(["verified", "unverified", "unknown_key", "bad"])(
  "reports signature status %s without false positives",
  (status) => {
    const cache = client();
    cache.setQueryData(["signature", 19, "ab"], { status });
    mount(<Signature project={project} sha="ab" />, cache);
    expect(
      screen.getByText(status === "verified" ? "Verified" : "Unverified"),
    ).toBeDefined();
  },
);
it("sends the initialization options together with the project", async () => {
  const cache = client();
  cache.setQueryData(["user"], { id: 7, default_visibility: "private" });
  cache.setQueryData(
    ["group", "list"],
    page([{ id: 12, namespace_id: 4, access_level: 40, full_path: "group" }]),
  );
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(409));
  mount(<Create kind="project" />, cache);
  for (const [label, value] of [
    ["Project name", "Test"],
    ["Project path", "test"],
    ["Project namespace", "4"],
    [".gitignore template", "Rust"],
    ["License", "MIT"],
  ])
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  fireEvent.click(screen.getByLabelText("Initialize repository with a README"));
  fireEvent.click(screen.getByRole("button", { name: "Create project" }));
  await waitFor(() => {
    expect(post).toHaveBeenCalledWith("/api/v1/projects", {
      body: {
        name: "Test",
        path: "test",
        visibility: "private",
        namespace_id: 4,
        gitignore: "Rust",
        license: "MIT",
        initialize_with_readme: true,
      },
    });
  });
});
it("denies invalid Git ref names and accepts hierarchical names", () => {
  for (const ref of [
    "../main",
    "-flag",
    "hello.lock",
    "a//b",
    "x[",
    "user@{1}",
    "head:tag",
    ".tmp",
  ])
    expect(refName.safeParse(ref).success).toBe(false);
  expect(refName.parse("fix/new-feature")).toBe("fix/new-feature");
});
it("limits protection editing to maintainers and disallows unsupported access levels", () => {
  const get = vi.spyOn(api, "GET");
  mount(<RepositorySettings project={{ ...project, access_level: 30 }} />);
  expect(screen.getByRole("heading", { name: "Page not found" })).toBeDefined();
  expect(get).not.toHaveBeenCalled();
  const base = {
    kind: "branch",
    pattern: "release-*",
    push_access_level: "0",
    merge_access_level: "40",
    required_approvals: "1",
    require_signed_commits: "on",
  };
  expect(ruleSchema.parse(base)).toMatchObject({
    push_access_level: 0,
    merge_access_level: 40,
    allow_force_push: false,
    allow_delete: false,
    require_signed_commits: true,
    code_owner_approval: false,
  });
  expect(
    ruleSchema.safeParse({ ...base, push_access_level: "10" }).success,
  ).toBe(false);
  expect(
    ruleSchema.safeParse({ ...base, required_approvals: "101" }).success,
  ).toBe(false);
});
it.each([true, false])(
  "uses the correct endpoint when creating refs for tags=%s",
  async (tags) => {
    const cache = client();
    cache.setQueryData(["refs", 19, tags], page([]));
    const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(409));
    mount(
      <Repository project={project} route={[tags ? "tags" : "branches"]} />,
      cache,
    );
    const noun = tags ? "tag" : "branch";
    fireEvent.click(screen.getByRole("button", { name: "New " + noun }));
    fireEvent.change(screen.getByLabelText(tags ? "Tag name" : "Branch name"), {
      target: { value: "release/v1" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create " + noun }));
    expect(await screen.findByRole("alert")).toBeDefined();
    expect(post).toHaveBeenCalledWith(
      "/api/v1/projects/{id}/repository/" + (tags ? "tags" : "branches"),
      {
        params: { path: { id: "19" } },
        body: { name: "release/v1", ref_name: "main" },
      },
    );
  },
);
it("switches the ref from the dropdown and keeps the view and path", async () => {
  pathname = "/group/release/-/tree/main/src";
  const cache = client();
  cache.setQueryData(["tree", 19, "main", "src", false], page([]));
  cache.setQueryData(
    ["refs", 19, false],
    page([
      { name: "main", default: true, protected: true, target: "a" },
      { name: "feature/one", default: false, protected: false, target: "b" },
    ]),
  );
  cache.setQueryData(["refs", 19, true], page([]));
  mount(
    <Repository project={project} route={["tree", "main", "src"]} />,
    cache,
  );
  const trigger = screen.getByRole("button", {
    name: "main, Switch branch or tag",
  });
  fireEvent.click(trigger);
  expect(screen.queryByRole("dialog")).toBeNull();
  fireEvent.click(await screen.findByRole("option", { name: "feature/one" }));
  expect(push).toHaveBeenCalledWith("/group/release/-/tree/feature%2Fone/src");
  expect(repositoryView("/group/release/-/blame/main/a.rs")).toBe("blame");
  expect(repositoryView("/group/release/-/settings/general")).toBe("tree");
  expect(repositoryView(null)).toBe("tree");
});

it("titles the tab after the file, ref and project", () => {
  mount(
    <Repository
      project={project}
      route={["blob", "main", "src", "README.md"]}
    />,
  );
  expect(document.title).toBe("src/README.md · main · group / release · BiGit");
});

it("titles the branches page", () => {
  mount(<Repository project={project} route={["branches"]} />);
  expect(document.title).toBe("Branches · group / release · BiGit");
});
it("shows the last commit as GitLab's header with copy and History", () => {
  vi.spyOn(api, "GET").mockRejectedValue(new ApiFailure(404));
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.assign(navigator, { clipboard: { writeText } });
  const sha = "699f9c57aa11bb22cc33dd44ee55ff6677889900";
  const cache = client();
  cache.setQueryData(
    ["commits", 19, "main", "", true],
    page([
      {
        id: sha,
        title: "update ports to local",
        message: "update ports to local\n\nMove every port to localhost.",
        author_name: "Amir",
        author_email: "amir@example.com",
        authored_at: new Date(Date.now() - 3 * 86_400_000).toISOString(),
        committed_at: new Date().toISOString(),
        committer_name: "Amir",
        committer_email: "amir@example.com",
        parent_ids: [],
      },
    ]),
  );
  cache.setQueryData(["signature", 19, sha], { status: "unsigned" });
  mount(<History browse={browse} latest />, cache);
  expect(screen.getByText("authored", { exact: false })).toBeDefined();
  expect(screen.getByText("3 days ago")).toBeDefined();
  expect(screen.queryByText("Unverified")).toBeNull();
  expect(
    screen.getByRole("link", { name: "History" }).getAttribute("href"),
  ).toBe("/group/release/-/commits/main");
  expect(screen.getByRole("link", { name: "699f9c57" })).toBeDefined();
  fireEvent.click(screen.getByRole("button", { name: "Copy commit SHA" }));
  expect(writeText).toHaveBeenCalledWith(sha);
  fireEvent.click(
    screen.getByRole("button", { name: "Show commit description" }),
  );
  expect(screen.getByText("Move every port to localhost.")).toBeDefined();
});
it("shows the last commit of each entry and the project information on the home page", () => {
  const cache = client();
  cache.setQueryData(
    ["tree", 19, "main", "", false],
    page([
      { id: "1", kind: "tree", name: "src", path: "src", mode: "040000" },
      { id: "2", kind: "blob", name: "a.txt", path: "a.txt", mode: "100644" },
    ]),
  );
  cache.setQueryData(
    ["tree-commits", 19, "main", "", 0],
    [
      {
        path: "src",
        commit_id: "ab".repeat(20),
        title: "Split the parser",
        committed_at: "2026-01-02T03:04:05Z",
      },
    ],
  );
  cache.setQueryData(["languages", 19], { Rust: 100 });
  cache.setQueryData(["summary", 19], {
    commit_count: 2798,
    branch_count: 1,
    tag_count: 0,
    repository_size: 2048,
    readme: null,
    license: "LICENSE",
    changelog: null,
    contributing: null,
    ci_config: null,
    created_at: "2024-04-26T10:00:00Z",
  });
  vi.spyOn(api, "GET").mockRejectedValue(new ApiFailure(500));
  mount(<Repository project={project} route={[]} />, cache);
  const files = screen.getByRole("table", { name: "Repository files" });
  expect(
    within(files)
      .getAllByRole("columnheader")
      .map((cell) => cell.textContent),
  ).toEqual(["Name", "Last commit", "Last update"]);
  expect(
    within(files)
      .getByRole("link", { name: "Split the parser" })
      .getAttribute("href"),
  ).toBe("/group/release/-/commit/" + "ab".repeat(20));
  expect(within(files).queryByText("100644")).toBeNull();
  const info = screen.getByRole("complementary", {
    name: "Project information",
  });
  expect(info.textContent).toContain("2,798 Commits");
  expect(info.textContent).toContain("1 Branch");
  expect(info.textContent).toContain("2.0 KiB");
  expect(
    within(info).getByRole("link", { name: "LICENSE" }).getAttribute("href"),
  ).toBe("/group/release/-/blob/main/LICENSE");
  expect(
    within(info)
      .getByRole("link", { name: "Add CHANGELOG" })
      .getAttribute("href"),
  ).toBe("/group/release/-/new/main?file_name=CHANGELOG.md");
  expect(within(info).queryByRole("link", { name: "Add LICENSE" })).toBeNull();
  expect(screen.queryByRole("navigation", { name: "Repository" })).toBeNull();
});
