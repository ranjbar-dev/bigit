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
import type { Project } from "./model";
import { DeployKeys, deployKeySchema } from "./deploy_keys";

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
const KEY =
  "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl ci@example";
const deployKey: Models["DeployKey"] = {
  id: 4,
  title: "CI server",
  key: KEY,
  key_type: "ssh-ed25519",
  fingerprint_sha256: "SHA256:abcdef",
  can_push: true,
  created_at: "2026-12-01T00:00:00Z",
  expires_at: null,
  last_used_at: null,
};

function mount(properties: Partial<Project> = {}, items = [deployKey]) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  client.setQueryData(["deploy-keys", 19], {
    pages: [{ data: items }],
    pageParams: [0],
  });
  render(
    <QueryClientProvider client={client}>
      <DeployKeys project={{ ...project, ...properties }} />
    </QueryClientProvider>,
  );
}
const click = (name: string) => {
  fireEvent.click(screen.getByRole("button", { name }));
};
const fill = (name: string, value: string) => {
  fireEvent.change(screen.getByLabelText(name), { target: { value } });
};
const sudoOk = () => ({
  response: new Response(null, { status: 204 }),
  data: undefined,
});

describe("deploy keys", () => {
  it("lists title, type, fingerprint, permission, expiry and last use", () => {
    mount();
    const list = screen.getByRole("list", { name: "Deploy keys" });
    expect(list.textContent).toContain("CI server");
    expect(list.textContent).toContain("ssh-ed25519 · SHA256:abcdef");
    expect(list.textContent).toContain("Read-write");
    expect(list.textContent).toContain("Never expires");
    expect(list.textContent).toContain("Last used never");
    expect(
      screen.getByText(/can never push to protected branches or tags/),
    ).toBeDefined();
  });

  it("validates the key before asking for the password", async () => {
    const post = vi.spyOn(api, "POST");
    mount();
    click("Add new key");
    fill("Title", "Deploy");
    fill("Key", "-----BEGIN OPENSSH PRIVATE KEY-----");
    fill("Current password", crypto.randomUUID());
    click("Add key");
    expect((await screen.findByRole("alert")).textContent).toMatch(
      /OpenSSH public key/,
    );
    expect(post).not.toHaveBeenCalled();
  });

  it("adds a key with write access after sudo", async () => {
    const post = vi
      .spyOn(api, "POST")
      .mockResolvedValueOnce(sudoOk())
      .mockResolvedValueOnce({ response: new Response(), data: deployKey });
    vi.spyOn(api, "GET").mockImplementation((path: string) =>
      Promise.resolve({
        response: new Response(),
        data: path === "/api/v1/user" ? { sudo_expires_at: null } : [],
      }),
    );
    mount();
    click("Add new key");
    fill("Title", "Deploy");
    fill("Key", KEY);
    fireEvent.click(screen.getByLabelText(/Grant write permissions/));
    fill("Current password", crypto.randomUUID());
    click("Add key");
    await waitFor(() => {
      expect(toast.success).toHaveBeenCalledWith("Deploy key added.");
    });
    expect(post.mock.calls[0]?.[0]).toBe("/api/v1/auth/sudo");
    expect(post).toHaveBeenLastCalledWith("/api/v1/projects/{id}/deploy_keys", {
      params: { path: { id: 19 } },
      body: { title: "Deploy", key: KEY, can_push: true, expires_at: null },
    });
  });

  it("explains a key that is already registered", async () => {
    vi.spyOn(api, "POST")
      .mockResolvedValueOnce(sudoOk())
      .mockRejectedValueOnce(new ApiFailure(409));
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(),
      data: { sudo_expires_at: null },
    });
    mount();
    click("Add new key");
    fill("Title", "Deploy");
    fill("Key", KEY);
    fill("Current password", crypto.randomUUID());
    click("Add key");
    expect((await screen.findByRole("alert")).textContent).toMatch(
      /already registered/,
    );
  });

  it("removes a key after confirmation and sudo", async () => {
    vi.spyOn(api, "POST").mockResolvedValue(sudoOk());
    vi.spyOn(api, "GET").mockImplementation((path: string) =>
      Promise.resolve({
        response: new Response(),
        data: path === "/api/v1/user" ? { sudo_expires_at: null } : [],
      }),
    );
    const remove = vi.spyOn(api, "DELETE").mockResolvedValue(sudoOk());
    mount();
    click("Remove deploy key CI server");
    expect(remove).not.toHaveBeenCalled();
    fill("Current password", crypto.randomUUID());
    click("Remove deploy key");
    await waitFor(() => {
      expect(remove).toHaveBeenCalledWith(
        "/api/v1/projects/{id}/deploy_keys/{key_id}",
        { params: { path: { id: 19, key_id: 4 } } },
      );
    });
    expect(toast.success).toHaveBeenCalledWith("Deploy key removed.");
  });

  it("cannot add keys to an archived project but can remove them", () => {
    mount({ archived: true });
    expect(screen.queryByRole("button", { name: "Add new key" })).toBeNull();
    expect(
      screen.getByRole("button", { name: "Remove deploy key CI server" }),
    ).toBeDefined();
  });

  it("parses an expiry date as midnight UTC", () => {
    const next = new Date(Date.now() + 3 * 86400000).toISOString().slice(0, 10);
    expect(
      deployKeySchema.parse({ title: "a", key: KEY, expires_at: next })
        .expires_at,
    ).toBe(next + "T00:00:00Z");
  });
});
