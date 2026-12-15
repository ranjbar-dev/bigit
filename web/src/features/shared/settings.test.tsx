import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { api, type Models } from "@/lib/api/client";
import { GroupCiSettings, ProjectCiSettings } from "@/features/ci/settings";
import {
  GroupRegistrySettings,
  ProjectRegistrySettings,
} from "@/features/registry/settings";
import { registryKeys } from "@/features/registry/api";
import { HookList } from "@/features/webhooks/pages";
import { Overview } from "@/features/namespaces/resources";
import { cloneBases, cloneUrls } from "@/features/content/ui";
import { SettingsBlock } from "./settings";

vi.mock("next/navigation", () => ({
  useRouter: () => ({ push: vi.fn(), replace: vi.fn() }),
  usePathname: () => "/team/release",
  useSearchParams: () => new URLSearchParams(),
}));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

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
  access_level: 40,
  visibility: "private",
  http_url_to_repo: "https://git.example.org/team/release.git",
  ssh_url_to_repo: "ssh://git@git.example.org:2222/team/release.git",
};
const group: Models["Group"] = {
  id: 3,
  namespace_id: 9,
  name: "Team",
  full_path: "team",
  access_level: 40,
  grace_days: 0,
  require_2fa: false,
};

function mount(node: ReactNode, seed?: (client: QueryClient) => void) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  seed?.(client);
  render(<QueryClientProvider client={client}>{node}</QueryClientProvider>);
  return client;
}
const h1 = () => screen.getByRole("heading", { level: 1 }).textContent;

describe("settings pages", () => {
  it.each([
    [
      "project CI/CD",
      () => <ProjectCiSettings project={{ ...project, access_level: 30 }} />,
    ],
    [
      "group CI/CD",
      () => <GroupCiSettings group={{ ...group, access_level: 30 }} />,
    ],
    [
      "project Packages and registries",
      () => (
        <ProjectRegistrySettings project={{ ...project, access_level: 30 }} />
      ),
    ],
    [
      "group Packages and registries",
      () => <GroupRegistrySettings group={{ ...group, access_level: 30 }} />,
    ],
  ])("%s below Maintainer reads Page not found", (_, page) => {
    const get = vi.spyOn(api, "GET");
    mount(page());
    expect(h1()).toBe("Page not found");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(get).not.toHaveBeenCalled();
  });

  it.each([
    ["CI/CD settings", () => <ProjectCiSettings project={project} />],
    ["CI/CD settings", () => <GroupCiSettings group={group} />],
    [
      "Packages and registries settings",
      () => <ProjectRegistrySettings project={project} />,
    ],
    [
      "Packages and registries settings",
      () => <GroupRegistrySettings group={group} />,
    ],
  ])("titles the page %s", (title, page) => {
    vi.spyOn(api, "GET").mockReturnValue(new Promise(() => undefined));
    mount(page());
    expect(h1()).toBe(title);
    expect(
      screen.getByRole("navigation", { name: "Breadcrumb" }).textContent,
    ).toContain("Settings");
  });

  it("titles the webhooks page Webhook settings", () => {
    vi.spyOn(api, "GET").mockReturnValue(new Promise(() => undefined));
    mount(
      <HookList
        scope={{ kind: "project", id: 7, full_path: "team/release" }}
      />,
    );
    expect(h1()).toBe("Webhook settings");
  });

  it("titles the merge request settings page", () => {
    mount(
      <Overview
        path="team/release"
        members={false}
        route={["settings", "merge_requests"]}
      />,
      (client) => {
        client.setQueryData(["resource", "team/release"], project);
      },
    );
    expect(h1()).toBe("Merge request settings");
  });

  it("shows the registry storage against its quota", () => {
    mount(<ProjectRegistrySettings project={project} />, (client) => {
      client.setQueryData(registryKeys.settings(7), {
        image_prefix: "registry.example/team/release",
        quota_bytes: 1024 * 1024,
        registry_enabled: true,
        registry_host: "registry.example",
        require_signed_images: false,
        storage_size: 512 * 1024,
      } satisfies Models["RegistrySettings"]);
    });
    expect(screen.getByRole("meter", { name: "Storage used" })).toBeDefined();
    expect(screen.getByText(/of 1(\.0)? MiB \(50%\)/)).toBeDefined();
  });

  it("names each Expand button after its block", () => {
    render(
      <SettingsBlock id="x" title="Protected tags" description="Tags.">
        <p>Inside</p>
      </SettingsBlock>,
    );
    const button = screen.getByRole("button", {
      name: "Expand Protected tags",
    });
    expect(screen.queryByText("Inside")).toBeNull();
    fireEvent.click(button);
    expect(screen.getByText("Inside")).toBeDefined();
    expect(button.getAttribute("aria-expanded")).toBe("true");
  });
});

describe("clone URLs", () => {
  it("come from the project's clone URLs, also for the wiki", () => {
    expect(cloneBases(project)).toEqual({
      https: "https://git.example.org",
      ssh: "ssh://git@git.example.org:2222/",
    });
    expect(cloneUrls("team/release.wiki.git", project)).toEqual({
      HTTPS: "https://git.example.org/team/release.wiki.git",
      SSH: "ssh://git@git.example.org:2222/team/release.wiki.git",
    });
    expect(
      cloneUrls("team/release.git", {
        ...project,
        ssh_url_to_repo: "git@git.example.org:team/release.git",
      }).SSH,
    ).toBe("git@git.example.org:team/release.git");
  });

  it("leave out a method the project offers no URL for", () => {
    expect(
      cloneUrls("team/release.wiki.git", {
        ...project,
        ssh_url_to_repo: null,
      }),
    ).toEqual({ HTTPS: "https://git.example.org/team/release.wiki.git" });
  });
});
