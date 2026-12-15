import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { toast } from "sonner";
import { api, ApiFailure, type Models } from "@/lib/api/client";
import { makeUser } from "@/features/profile/testing";
import { buildNav, navLinks } from "@/features/shell/nav";
import { ContentPages } from "@/features/content/pages";
import { contentCreateLinks } from "@/features/content/routes";
import { registryKeys } from "@/features/registry/api";
import { ReadOnlySession } from "@/features/shared/form";
import { featureKeys, ProjectFeatures } from "./features";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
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
  access_level: 40,
  visibility: "private",
  wiki_enabled: true,
  snippets_enabled: false,
};
const registry: Models["RegistrySettings"] = {
  image_prefix: "registry.example/team/release",
  quota_bytes: 0,
  registry_enabled: true,
  registry_host: "registry.example",
  require_signed_images: false,
  storage_size: 0,
};
const packages: Models["PackageSettings"] = {
  files_count: 0,
  packages_enabled: false,
  quota_bytes: 0,
  used_bytes: 0,
};

function ok<T>(data: T) {
  return { response: new Response(), data };
}
function mount(lfs?: Models["LfsSettings"], readOnly = false) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  client.setQueryData(registryKeys.settings(7), registry);
  client.setQueryData(featureKeys.packages(7), packages);
  if (lfs) client.setQueryData(featureKeys.lfs(7), lfs);
  render(
    <QueryClientProvider client={client}>
      <ReadOnlySession.Provider value={readOnly}>
        <ProjectFeatures project={project} />
      </ReadOnlySession.Provider>
    </QueryClientProvider>,
  );
  return client;
}
const lfs: Models["LfsSettings"] = {
  lfs_enabled: true,
  max_object_size: 1,
  objects_count: 0,
  storage_limit: 1,
  storage_size: 0,
};
const toggle = (name: string) => {
  fireEvent.click(screen.getByRole("switch", { name: new RegExp("^" + name) }));
};

describe("project features", () => {
  it("shows the current state of every feature", () => {
    mount(lfs);
    const state: Record<string, boolean> = {};
    for (const input of screen.getAllByRole<HTMLInputElement>("switch")) {
      const label = input.closest("label")?.querySelector(".font-medium");
      state[label?.textContent ?? ""] = input.checked;
    }
    expect(state).toEqual({
      Wiki: true,
      Snippets: false,
      "Container registry": true,
      "Package registry": false,
      "Git Large File Storage (LFS)": true,
    });
    expect(
      screen.getByRole<HTMLButtonElement>("button", { name: "Save changes" })
        .disabled,
    ).toBe(true);
  });

  it("leaves out a feature that is off for the instance", async () => {
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(null, { status: 404 }),
      data: undefined,
    });
    mount();
    await waitFor(() => {
      expect(screen.getAllByRole("switch")).toHaveLength(4);
    });
    expect(screen.queryByText("Git Large File Storage (LFS)")).toBeNull();
  });

  it("saves each changed feature on its endpoint and updates the caches", async () => {
    const updated = { ...project, wiki_enabled: false };
    const patch = vi.spyOn(api, "PATCH").mockResolvedValue(ok(updated));
    const put = vi
      .spyOn(api, "PUT")
      .mockResolvedValue(ok({ ...registry, registry_enabled: false }));
    const client = mount(lfs);
    toggle("Wiki");
    toggle("Container registry");
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => {
      expect(toast.success).toHaveBeenCalledWith("Project features saved.");
    });
    expect(patch).toHaveBeenCalledWith("/api/v1/projects/{id}", {
      params: { path: { id: 7 } },
      body: { wiki_enabled: false },
    });
    expect(put).toHaveBeenCalledTimes(1);
    expect(put).toHaveBeenCalledWith(
      "/api/v1/projects/{id}/registry/settings",
      {
        params: { path: { id: "7" } },
        body: { registry_enabled: false },
      },
    );
    expect(client.getQueryData(["resource", "team/release"])).toEqual(updated);
    expect(
      client.getQueryData<Models["RegistrySettings"]>(registryKeys.settings(7))
        ?.registry_enabled,
    ).toBe(false);
  });

  it("cannot change anything in a read-only session", () => {
    mount(lfs, true);
    for (const toggle of screen.getAllByRole<HTMLInputElement>("switch"))
      expect(toggle.matches(":disabled")).toBe(true);
  });

  it("shows a failure and keeps the changes", async () => {
    vi.spyOn(api, "PATCH").mockRejectedValue(new ApiFailure(403));
    mount(lfs);
    toggle("Snippets");
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    expect((await screen.findByRole("alert")).textContent).toMatch(
      /permission/,
    );
    expect(
      screen.getByRole<HTMLInputElement>("switch", { name: /^Snippets/ })
        .checked,
    ).toBe(true);
  });
});

describe("turned-off features", () => {
  const user = makeUser();
  const hrefs = (item: Models["Project"]) =>
    navLinks(buildNav({ pathname: "/team/release", user, project: item })).map(
      (link) => link.href,
    );
  it("leave the sidebar and the create menu", () => {
    expect(hrefs({ ...project, snippets_enabled: true })).toEqual(
      expect.arrayContaining([
        "/team/release/-/wikis",
        "/team/release/-/snippets",
      ]),
    );
    const off = hrefs({
      ...project,
      wiki_enabled: false,
      snippets_enabled: false,
    });
    expect(off).not.toContain("/team/release/-/wikis");
    expect(off).not.toContain("/team/release/-/snippets");
    expect(contentCreateLinks(project).map((link) => link.label)).not.toContain(
      "New snippet in this project",
    );
  });

  it.each([
    ["wikis", { wiki_enabled: false }],
    ["snippets", { snippets_enabled: false }],
  ] as const)("render /-/%s as not found", (view, off) => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ContentPages item={{ ...project, ...off }} route={[view]} />
      </QueryClientProvider>,
    );
    expect(
      screen.getByRole("heading", { name: "Page not found" }),
    ).toBeDefined();
  });
});

describe("project General for Maintainers", () => {
  it("is in the sidebar for Maintainers, not Developers", () => {
    const user = makeUser();
    const general = (access_level: number) =>
      navLinks(
        buildNav({
          pathname: "/team/release",
          user,
          project: { ...project, access_level },
        }),
      ).some((link) => link.href === "/team/release/-/settings/general");
    expect(general(40)).toBe(true);
    expect(general(30)).toBe(false);
  });
});
