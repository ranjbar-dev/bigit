import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, test, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { accept, account, confidential, provisionAdmin } from "./account";

type Schema = components["schemas"];
const origin = "http://localhost:3000";

async function mutate<T>(
  page: Page,
  endpoint: string,
  data: object,
  method = "POST",
): Promise<T> {
  const response = await confidential(method + " " + endpoint, async () => {
    const csrf = await page.request.get("/api/v1/csrf");
    expect(csrf.status()).toBe(200);
    const { token }: Schema["Csrf"] = await csrf.json();
    return page.request.fetch("/api/v1" + endpoint, {
      method,
      data,
      headers: { Origin: origin, "X-CSRF-Token": token },
      maxRedirects: 0,
    });
  });
  expect(response.status(), method + " " + endpoint).toBe(200);
  return response.json();
}

function publicFile(service: string, file: string) {
  const result = spawnSync(
    "docker",
    [
      "compose",
      "-f",
      resolve(__dirname, "../deploy/docker-compose.dev.yml"),
      "exec",
      "-T",
      service,
      "cat",
      file,
    ],
    { encoding: "utf8", timeout: 15000 },
  );
  expect(result.status, "Read public trust material from " + service).toBe(0);
  return result.stdout.trim();
}

function gitClient(root: string, username: string, token: string) {
  const path = (name: string) => join(root, name).replaceAll("\\", "/");
  const quote = (name: string) =>
    "'" + path(name).replaceAll("'", "'\\''") + "'";
  const host = publicFile("server", "/ssh/ssh_host_ed25519_key.pub");
  const ca = publicFile("proxy", "/data/caddy/pki/authorities/local/root.crt");
  writeFileSync(path("known_hosts"), "[localhost]:2222 " + host + "\n");
  writeFileSync(path("ca.pem"), ca + "\n");
  writeFileSync(path("gitconfig"), "");
  const auth = Buffer.from(username + ":" + token).toString("base64");
  return (cwd: string, args: string[], reject = false) => {
    const https =
      (cwd === "https" && args[0] === "push") ||
      args.some((arg) => arg.startsWith("https://"));
    const env: NodeJS.ProcessEnv = {
      ...process.env,
      GIT_TERMINAL_PROMPT: "0",
      LC_ALL: "C",
      GIT_CONFIG_GLOBAL: path("gitconfig"),
      GIT_CONFIG_NOSYSTEM: "1",
      GIT_SSL_CAINFO: path("ca.pem"),
      GIT_SSH_COMMAND: [
        "ssh -F none -o BatchMode=yes -o IdentitiesOnly=yes -o StrictHostKeyChecking=yes",
        "-o GlobalKnownHostsFile=none -o UserKnownHostsFile=" +
          quote("known_hosts"),
        "-i " + quote("signing"),
      ].join(" "),
      GIT_CONFIG_COUNT: "0",
    };
    // Keep the PAT out of argv, repository config and SSH processes.
    if (https) {
      env.GIT_CONFIG_COUNT = process.platform === "win32" ? "2" : "1";
      if (process.platform === "win32") {
        env.GIT_CONFIG_KEY_1 = "http.sslBackend";
        env.GIT_CONFIG_VALUE_1 = "openssl";
      }
      env.GIT_CONFIG_KEY_0 = "http.https://localhost:8443/.extraHeader";
      env.GIT_CONFIG_VALUE_0 = "Authorization: Basic " + auth;
    }
    for (const key of Object.keys(env)) {
      if (
        /^(GIT_TRACE|GIT_SSL_NO_VERIFY|GIT_CURL_VERBOSE|GIT_CONFIG_PARAMETERS)/i.test(
          key,
        )
      )
        delete env[key];
    }
    const result = spawnSync("git", args, {
      env,
      cwd: path(cwd),
      encoding: "utf8",
      timeout: 30000,
    });
    if (reject) {
      expect(result.status).toBe(1);
      expect(
        /remote rejected.*pre-receive hook declined|protected ref/i.test(
          result.stderr,
        ),
      ).toBe(true);
    } else {
      expect(result.status, "git " + args[0] + " in " + cwd).toBe(0);
    }
    return result.stdout.trim();
  };
}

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
