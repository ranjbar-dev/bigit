import { useState, type ReactNode } from "react";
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
import { api, ApiFailure } from "@/lib/api/client";
import type { Project } from "@/features/issues/model";
import {
  CommitForm,
  commitTarget,
  branchProblem,
} from "@/features/editor/commit";
import { isLfsPointer, lfsPointer, pathProblem } from "@/features/editor/model";
import { ImportPanel, ImportStatusPage } from "@/features/imports/status";
import { importBody, statRows } from "@/features/imports/model";
import { MirrorEditor } from "@/features/mirrors/mirrors";
import {
  mirrorBody,
  emptyForm,
  formOf,
  remoteUrlProblem,
  type Mirror,
} from "@/features/mirrors/model";
import {
  linkChanges,
  linkUrlProblem,
  releaseSchema,
} from "@/features/releases/model";
import { TemplatePicker, needsConfirm } from "@/features/templates/picker";
import { WikiEditor } from "@/features/wiki/wiki";
import { contentRoute } from "./routes";

const push = vi.fn();
vi.mock("next/navigation", () => ({
  usePathname: () => "/eng/web",
  useSearchParams: () => new URLSearchParams(),
  useRouter: () => ({ push, replace: vi.fn() }),
}));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
  push.mockReset();
});

const project = {
  id: 7,
  namespace_id: 2,
  access_level: 40,
  visibility: "private",
  archived: false,
  default_branch: "main",
  full_path: "eng/web",
  name: "Web",
} as Project;

const ok = <T,>(data: T) => ({ response: new Response(null), data });
const status = (code: number) => ({
  response: new Response(null, { status: code }),
  error: {},
});

function mount(node: ReactNode) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>{node}</QueryClientProvider>,
  );
}

describe("routes", () => {
  it("accepts the M7 pages and rejects the rest", () => {
    for (const route of [
      ["boards"],
      ["boards", "3"],
      ["wikis"],
      ["wikis", "docs", "setup", "edit"],
      ["snippets", "new"],
      ["snippets", "4", "edit"],
      ["releases", "v1.0"],
      ["releases", "v1.0", "edit"],
      ["releases", "permalink", "latest"],
      ["edit", "main", "src", "lib.rs"],
      ["new", "main"],
      ["upload", "main", "docs"],
      ["create_dir", "main"],
      ["settings", "mirroring"],
      ["import"],
    ])
      expect(contentRoute(route), route.join("/")).toBe(true);
    for (const route of [
      ["boards", "x"],
      ["wikis", ".."],
      ["snippets", "0"],
      ["edit", "main"],
      ["settings", "other"],
      ["import", "x"],
    ])
      expect(contentRoute(route), route.join("/")).toBe(false);
    expect(contentRoute(["boards", "3"], true)).toBe(true);
    expect(contentRoute(["wikis"], true)).toBe(false);
  });
});

describe("wiki conflicts", () => {
  const page = {
    slug: "home",
    title: "home",
    format: "markdown",
    content: "Old text",
    last_commit_sha: "a".repeat(40),
  };

  it("keeps the text, explains the conflict and reloads on request", async () => {
    const put = vi.spyOn(api, "PUT").mockResolvedValue(status(409));
    const onReload = vi.fn(() => Promise.resolve());
    mount(<WikiEditor project={project} page={page} onReload={onReload} />);
    fireEvent.change(screen.getByLabelText("Content"), {
      target: { value: "My new text" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await screen.findByText(
      "Someone else edited this page while you were editing it.",
    );
    expect(put).toHaveBeenCalledWith(
      "/api/v1/projects/{id}/wikis/{slug}",
      expect.objectContaining({
        body: expect.objectContaining({
          content: "My new text",
          last_commit_sha: page.last_commit_sha,
        }) as unknown,
      }),
    );
    expect(screen.getByLabelText<HTMLTextAreaElement>("Content").value).toBe(
      "My new text",
    );
    screen.getByRole("button", { name: "Copy my text" });
    fireEvent.click(screen.getByRole("button", { name: "Reload the page" }));
    expect(onReload).toHaveBeenCalled();
    expect(push).not.toHaveBeenCalled();
  });

  it("asks for another title when a new page exists", async () => {
    vi.spyOn(api, "POST").mockResolvedValue(status(409));
    mount(<WikiEditor project={project} slug="setup" onReload={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Create page" }));
    await screen.findByText(
      "A page with this title already exists. Choose another title.",
    );
  });
});

describe("release form", () => {
  const valid = {
    tag_name: "v1.0.0",
    ref: "main",
    name: "First",
    description: "",
    released_at: "",
    milestones: [],
    links: [
      { name: "Binary", url: "https://example.com/bin", link_type: "package" },
    ],
  };
  const problem = (change: object) => {
    const result = releaseSchema.safeParse({ ...valid, ...change });
    return result.success ? undefined : result.error.issues[0]?.message;
  };

  it("validates tags, dates and asset links", () => {
    expect(problem({})).toBeUndefined();
    expect(problem({ tag_name: "" })).toBe("Choose or create a tag.");
    expect(problem({ tag_name: "bad tag" })).toBe(
      "This is not a valid tag name.",
    );
    expect(problem({ tag_name: "a..b" })).toBe("This is not a valid tag name.");
    expect(problem({ released_at: "not a date" })).toBe(
      "Enter a valid release date.",
    );
    expect(
      problem({ links: [{ ...valid.links[0], url: "ftp://example.com/x" }] }),
    ).toBe("Only http and https URLs are allowed.");
    expect(
      problem({
        links: [{ ...valid.links[0], url: "https://u:p@example.com" }],
      }),
    ).toBe("URLs can’t contain a username or password.");
    expect(problem({ links: [{ ...valid.links[0], name: " " }] })).toBe(
      "Every asset link needs a name.",
    );
    expect(
      problem({
        links: [valid.links[0], { ...valid.links[0], name: "Other" }],
      }),
    ).toBe("Every asset link needs a different URL.");
    expect(linkUrlProblem("example.com")).toMatch(/full URL/);
  });

  it("turns edited links into create, update and delete calls", () => {
    const saved = [
      { id: 1, name: "a", url: "https://a.test", link_type: "other" },
      { id: 2, name: "b", url: "https://b.test", link_type: "other" },
    ];
    const changes = linkChanges(saved, [
      { id: 1, name: "a2", url: "https://a.test", link_type: "other" },
      { name: "c", url: " https://c.test ", link_type: "image" },
    ]);
    expect(changes).toEqual({
      remove: [2],
      create: [{ name: "c", url: "https://c.test", link_type: "image" }],
      update: [
        { id: 1, name: "a2", url: "https://a.test", link_type: "other" },
      ],
    });
  });
});

describe("web editor commit form", () => {
  it("targets the branch or a new branch started from it", () => {
    const base = {
      current: "main",
      isBranch: true,
      newBranch: false,
      branchName: "",
      message: "",
      fallbackMessage: "Update a.md",
      mergeRequest: true,
    };
    expect(commitTarget(base)).toEqual({
      branch: "main",
      commit_message: "Update a.md",
      mergeRequest: false,
    });
    expect(
      commitTarget({
        ...base,
        newBranch: true,
        branchName: "fix-a",
        message: "Fix",
      }),
    ).toEqual({
      branch: "fix-a",
      start_branch: "main",
      commit_message: "Fix",
      mergeRequest: true,
    });
    // A tag or commit always needs a new branch.
    expect(commitTarget({ ...base, isBranch: false, branchName: "" })).toEqual({
      problem: "Enter a branch name.",
    });
    expect(
      commitTarget({ ...base, newBranch: true, branchName: "main" }),
    ).toEqual({ problem: "Choose a name other than the current branch." });
    expect(branchProblem("feature/ok")).toBeUndefined();
    expect(branchProblem("bad..name")).toBeDefined();
    expect(branchProblem("ends.lock")).toBeDefined();
  });

  it("commits to a new branch and reports conflicts", async () => {
    vi.spyOn(api, "GET").mockResolvedValue(status(404));
    const onCommit = vi
      .fn()
      .mockRejectedValueOnce(new ApiFailure(409))
      .mockResolvedValueOnce(undefined);
    mount(
      <CommitForm
        current="main"
        isBranch
        defaultMessage="Update a.md"
        onCommit={onCommit}
      />,
    );
    fireEvent.click(screen.getByLabelText("Commit to a new branch"));
    fireEvent.change(screen.getByLabelText("New branch name"), {
      target: { value: "fix-docs" },
    });
    fireEvent.change(screen.getByLabelText("Commit message"), {
      target: { value: "Fix the docs" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Commit changes" }));
    await screen.findByText(/Someone changed this file or the branch/);
    expect(onCommit).toHaveBeenCalledWith({
      branch: "fix-docs",
      start_branch: "main",
      commit_message: "Fix the docs",
      mergeRequest: true,
    });
    fireEvent.click(screen.getByRole("button", { name: "Commit changes" }));
    await waitFor(() => {
      expect(onCommit).toHaveBeenCalledTimes(2);
    });
    await waitFor(() => {
      expect(screen.queryByRole("alert")).toBeNull();
    });
  });

  it("explains protected branches", async () => {
    vi.spyOn(api, "GET").mockResolvedValue(status(404));
    mount(
      <CommitForm
        current="main"
        isBranch
        defaultMessage="Update a.md"
        onCommit={() => Promise.reject(new ApiFailure(403))}
      />,
    );
    fireEvent.click(screen.getByRole("button", { name: "Commit changes" }));
    await screen.findByText(/not allowed to push to this branch/);
  });

  it("recognizes Git LFS pointers and checks paths", () => {
    const pointer =
      "version https://git-lfs.github.com/spec/v1\noid sha256:" +
      "a".repeat(64) +
      "\nsize 12345\n";
    expect(isLfsPointer(pointer)).toBe(true);
    expect(lfsPointer(pointer)).toEqual({ oid: "a".repeat(64), size: 12345 });
    expect(isLfsPointer("plain text")).toBe(false);
    expect(pathProblem("docs/a.md")).toBeUndefined();
    expect(pathProblem("docs/../a.md")).toBeDefined();
    expect(pathProblem(".git/config")).toBeDefined();
    expect(pathProblem("docs/")).toBeDefined();
  });
});

describe("description templates", () => {
  function Harness({ initial }: { initial: string }) {
    const [text, setText] = useState(initial);
    return (
      <>
        <TemplatePicker
          project={7}
          kind="issues"
          description={text}
          onApply={setText}
        />
        <output aria-label="Description">{text}</output>
      </>
    );
  }
  function mockTemplates() {
    vi.spyOn(api, "GET").mockImplementation(((path: string) =>
      Promise.resolve(
        path === "/api/v1/projects/{id}/templates/{type}"
          ? ok([{ key: "bug", name: "Bug" }])
          : ok({ name: "Bug", content: "## Steps" }),
      )) as never);
  }

  it("applies a template to an empty description at once", async () => {
    mockTemplates();
    mount(<Harness initial="" />);
    fireEvent.change(await screen.findByLabelText("Description template"), {
      target: { value: "bug" },
    });
    await waitFor(() => {
      expect(screen.getByLabelText("Description").textContent).toBe("## Steps");
    });
  });

  it("asks before replacing typed text", async () => {
    mockTemplates();
    mount(<Harness initial="My notes" />);
    fireEvent.change(await screen.findByLabelText("Description template"), {
      target: { value: "bug" },
    });
    await screen.findByText(/Replace the description with the Bug template/);
    expect(screen.getByLabelText("Description").textContent).toBe("My notes");
    fireEvent.click(screen.getByRole("button", { name: "Keep my text" }));
    expect(screen.getByLabelText("Description").textContent).toBe("My notes");
    fireEvent.change(screen.getByLabelText("Description template"), {
      target: { value: "bug" },
    });
    fireEvent.click(
      await screen.findByRole("button", { name: "Replace description" }),
    );
    expect(screen.getByLabelText("Description").textContent).toBe("## Steps");
    expect(needsConfirm("## Steps", "## Steps")).toBe(false);
    expect(needsConfirm("  ", undefined)).toBe(false);
  });

  it("stays hidden without templates", async () => {
    const get = vi.spyOn(api, "GET").mockResolvedValue(ok([]));
    mount(<Harness initial="" />);
    await waitFor(() => {
      expect(get).toHaveBeenCalled();
    });
    expect(screen.queryByLabelText("Description template")).toBeNull();
  });
});

describe("mirrors", () => {
  const mirror: Mirror = {
    id: 3,
    project_id: 7,
    direction: "pull",
    url: "https://example.com/a.git",
    auth_method: "password",
    credentials_set: true,
    enabled: true,
    only_protected_branches: false,
    keep_divergent_refs: false,
    mirror_overwrites_diverged_branches: false,
    mirror_trigger_builds: false,
    interval_minutes: 30,
    update_status: "finished",
    created_at: "2026-01-01T00:00:00Z",
  };

  it("validates remote URLs", () => {
    expect(remoteUrlProblem("https://example.com/a.git")).toBeUndefined();
    expect(remoteUrlProblem("git@example.com:a.git")).toMatch(/SSH/);
    expect(remoteUrlProblem("https://user:pw@example.com/a.git")).toMatch(
      /own fields/,
    );
    expect(remoteUrlProblem("https://example.com/a.git?x=1")).toMatch(/query/);
    expect(remoteUrlProblem("file:///etc")).toMatch(/https/);
  });

  it("never loads credentials and sends them only when typed", () => {
    const form = formOf(mirror);
    expect(form.username).toBe("");
    expect(form.password).toBe("");
    const unchanged = mirrorBody(form, mirror);
    expect("update" in unchanged && "password" in unchanged.update).toBe(false);
    expect("update" in unchanged && "url" in unchanged.update).toBe(false);
    const typed = mirrorBody({ ...form, password: "s3cret" }, mirror);
    expect("update" in typed && typed.update.password).toBe("s3cret");
    // A new URL needs the password again.
    expect(
      mirrorBody({ ...form, url: "https://other.test/b.git" }, mirror),
    ).toEqual({
      problem: expect.stringMatching(/again/) as unknown,
    });
    expect(
      mirrorBody({
        ...emptyForm(),
        url: "https://a.test/x.git",
        auth_method: "password",
      }),
    ).toEqual({ problem: "Enter the password or access token." });
  });

  it("shows stored credentials as write-only fields", async () => {
    const patch = vi.spyOn(api, "PATCH").mockResolvedValue(ok(mirror));
    const onDone = vi.fn();
    mount(
      <MirrorEditor
        project={project}
        mirror={mirror}
        hasPull={false}
        onDone={onDone}
      />,
    );
    const password = screen.getByLabelText<HTMLInputElement>(
      "Password or access token",
    );
    expect(password.type).toBe("password");
    expect(password.value).toBe("");
    expect(password.placeholder).toBe("Stored (not shown)");
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => {
      expect(onDone).toHaveBeenCalled();
    });
    const body = (patch.mock.calls[0]?.[1] as { body: object }).body;
    expect(body).not.toHaveProperty("password");
    expect(body).not.toHaveProperty("username");
  });
});

describe("imports", () => {
  const base = {
    project_id: 9,
    import_source: "url",
    import_url: "https://example.com/a.git",
    import_stage: "repository",
    stats: {},
    created_at: "2026-01-01T00:00:00Z",
  };

  it("counts imported and skipped items", () => {
    expect(
      statRows({ issues: 4, skipped_issues: 1, merge_requests: 2 }),
    ).toEqual([
      { key: "issues", label: "Issues", count: 4, skipped: 1 },
      { key: "merge_requests", label: "Merge requests", count: 2, skipped: 0 },
    ]);
  });

  it("polls a running import only while live updates are not delivered", async () => {
    // jsdom has no EventSource: no stream carries `project:<id>:import`, so
    // the running import is checked every 5 s (with a stream, its events
    // refetch it instead; see features/live/connection.test.ts).
    vi.useFakeTimers({ shouldAdvanceTime: true });
    const get = vi
      .spyOn(api, "GET")
      .mockResolvedValueOnce(ok({ ...base, import_status: "started" }))
      .mockResolvedValue(
        ok({
          ...base,
          import_status: "failed",
          import_error: "The remote repository could not be read.",
          finished_at: "2026-01-01T00:01:00Z",
        }),
      );
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    render(
      <QueryClientProvider client={client}>
        <ImportStatusPage project={project} />
      </QueryClientProvider>,
    );
    await screen.findByText("Import importing");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
    });
    await screen.findByText("Import failed");
    screen.getByText("The remote repository could not be read.");
    expect(get).toHaveBeenCalledTimes(2);
    // Settled: no more checks.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(20_000);
    });
    expect(get).toHaveBeenCalledTimes(2);
  });

  it("links to the project when finished", () => {
    mount(
      <ImportPanel
        project={project}
        status={{ ...base, import_status: "finished", stats: {} }}
      />,
    );
    screen.getByText("Import finished");
    expect(
      screen
        .getByRole("link", { name: "Go to the project" })
        .getAttribute("href"),
    ).toBe("/eng/web");
  });

  it("sends GitLab tokens and skips empty URL credentials", () => {
    const fields = {
      url: "https://gitlab.example.com",
      name: "Web",
      namespace_id: "2",
      path: "web",
      visibility: "private",
    };
    expect(
      importBody({ ...fields, source: "url", username: "", password: "" }),
    ).toEqual({
      body: {
        source: "url",
        url: "https://gitlab.example.com",
        name: "Web",
        namespace_id: 2,
        path: "web",
        visibility: "private",
        username: undefined,
        password: undefined,
      },
    });
    expect(
      importBody({
        ...fields,
        source: "gitlab",
        source_project: "g/p",
        password: "",
      }),
    ).toEqual({ problem: "Enter a personal access token." });
    expect(
      importBody({
        ...fields,
        source: "gitlab",
        source_project: "g/p",
        password: "glpat",
      }),
    ).toMatchObject({ body: { source_project: "g/p", password: "glpat" } });
    expect(
      importBody({ ...fields, source: "url", path: "Bad Path" }),
    ).toMatchObject({
      problem: expect.stringMatching(/lowercase/) as unknown,
    });
  });
});
