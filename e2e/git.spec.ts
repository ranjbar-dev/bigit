import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { accept, account, provisionAdmin } from "./account";
import { gitClient, mutate, origin, publicFile } from "./git-client";

type Schema = components["schemas"];

test("signed Git pushes over HTTPS and SSH, protected main and repository browser", async ({
  page,
  baseURL,
}) => {
  test.setTimeout(180000);
  if (baseURL !== origin) throw new Error("Git tests require local Compose");
  const root = mkdtempSync(join(tmpdir(), "bigit-git-"));
  try {
    const host = publicFile("server", "/ssh/ssh_host_ed25519_key.pub");
    const hash = createHash("sha256")
      .update(Buffer.from(host.split(" ")[1], "base64"))
      .digest("base64")
      .replace(/=+$/, "");
    await page.goto("/-/ssh-help");
    await expect(page.getByText("SHA256:" + hash, { exact: true })).toBeVisible();
    const user = account("git");
    await accept(page, provisionAdmin(user, baseURL), user);
    const signing = join(root, "signing").replaceAll("\\", "/");
    const keygen = spawnSync(
      "ssh-keygen",
      ["-q", "-t", "ed25519", "-C", user.email, "-N", "", "-f", signing],
      { timeout: 10000 },
    );
    expect(keygen.status, "Generate ephemeral SSH signing key").toBe(0);
    const expires_at = new Date(Date.now() + 3600000).toISOString();
    await mutate(page, "/user/ssh_keys", {
      title: "Git transport and signing",
      public_key: readFileSync(signing + ".pub", "utf8").trim(),
      expires_at,
    } satisfies Schema["AddSshKey"]);
    const issued = await mutate<Schema["IssuedToken"]>(page, "/user/tokens", {
      name: "Git transport",
      scopes: ["read_repository", "write_repository"],
      expires_at,
    } satisfies Schema["CreateToken"]);
    const git = gitClient(root, user.username, issued.token);
    const group = (path: string) =>
      mutate<Schema["Group"]>(page, "/groups", {
        name: path,
        path,
      } satisfies Schema["CreateGroup"]);
    const namespace = await group("team-" + user.username.slice(4));
    const project = await mutate<Schema["Project"]>(page, "/projects", {
      name: "Signed releases",
      path: "releases",
      visibility: "private",
      namespace_id: namespace.namespace_id,
      initialize_with_readme: true,
      gitignore: "Rust",
      license: "MIT",
    } satisfies Schema["CreateProject"]);
    const api = "/projects/" + project.id;
    const https = "https://localhost:8443/" + project.full_path + ".git";
    const ssh = "ssh://git@localhost:2222/" + project.full_path + ".git";
    const tip = (url: string) =>
      git("", ["ls-remote", url, "refs/heads/main"]).split(/\s/)[0];
    const commit = (repo: string, text: string) => {
      writeFileSync(join(root, repo, "release.txt"), text + "\n");
      git(repo, ["add", "release.txt"]);
      git(repo, [
        "-c",
        "user.name=" + user.username,
        "-c",
        "user.email=" + user.email,
        "-c",
        "gpg.format=ssh",
        "-c",
        "user.signingkey=" + signing,
        "commit",
        "-S",
        "-m",
        text,
      ]);
      return git(repo, ["rev-parse", "HEAD"]);
    };
    const first = await test.step("Clone and push via smart HTTPS", () => {
      git("", ["clone", https, "https"]);
      expect(git("https", ["ls-files"]).split(/\r?\n/)).toEqual(
        expect.arrayContaining(["README.md", ".gitignore", "LICENSE"]),
      );
      const sha = commit("https", "First release");
      git("https", ["push", "origin", "main"]);
      expect(tip(https)).toBe(sha);
      return sha;
    });
    const second = await test.step("Clone and push via SSH", () => {
      git("", ["clone", ssh, "ssh"]);
      expect(git("ssh", ["rev-parse", "HEAD"])).toBe(first);
      const sha = commit("ssh", "Second release");
      git("ssh", ["push", "origin", "main"]);
      expect(tip(ssh)).toBe(sha);
      return sha;
    });
    await test.step("Reject a protected rewind and retain the pushed tip", async () => {
      await mutate(page, api + "/protected_refs", {
        kind: "branch",
        pattern: "main",
        push_access_level: 40,
        merge_access_level: 40,
        allow_delete: false,
        allow_force_push: false,
        require_signed_commits: false,
        required_approvals: 0,
        code_owner_approval: false,
      } satisfies Schema["Protection"]);
      git(
        "ssh",
        ["push", "--force", "origin", first + ":refs/heads/main"],
        true,
      );
      expect(tip(https)).toBe(second);
    });
    await test.step("Read the file and inspect the SSH signature", async () => {
      const path = "/" + project.full_path;
      await page.goto(path);
      await expect(
        page.getByText("Verified", { exact: true }).first(),
      ).toBeVisible();
      await page
        .getByRole("link", { name: "release.txt", exact: true })
        .click();
      await page.waitForURL(path + "/-/blob/main/release.txt");
      await expect(page.locator("pre#source")).toContainText("Second release");
      await page.goto(path + "/-/commit/" + second);
      await expect(
        page.getByText("Verified", { exact: true }).first(),
      ).toBeVisible();
    });
    await test.step("Follow old clone URLs after rename and transfer", async () => {
      const renamed = await mutate<Schema["Project"]>(
        page,
        api,
        { path: "stable" },
        "PATCH",
      );
      expect(renamed.full_path).toBe(namespace.full_path + "/stable");
      expect(tip(https)).toBe(second);
      const target = await group("moved-" + user.username.slice(4));
      const moved = await mutate<Schema["Project"]>(page, api + "/transfer", {
        namespace_id: target.namespace_id,
      } satisfies Schema["TransferProject"]);
      expect(moved.full_path).toBe(target.full_path + "/stable");
      expect(tip(https)).toBe(second);
      expect(tip(ssh)).toBe(second);
      expect(tip("https://localhost:8443/" + moved.full_path + ".git")).toBe(
        second,
      );
    });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
