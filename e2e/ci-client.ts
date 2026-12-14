import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, type Page } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { mintToken } from "./clients";
import { gitClient } from "./git-client";

type Schema = components["schemas"];

/**
 * Helpers for specs that run pipelines on the development runner (Compose
 * profile `ci`, BIGIT_E2E_RUNNER=1): push a commit, find its pipeline, wait
 * for it, read jobs and raw logs.
 */
export const runnerEnabled = process.env.BIGIT_E2E_RUNNER === "1";
export const RUNNER_REASON =
  "Needs the development CI runner: start the stack with `--profile ci` and set BIGIT_E2E_RUNNER=1";
export const FINISHED = ["success", "failed", "canceled", "skipped"];

const compose = resolve(__dirname, "../deploy/docker-compose.dev.yml");

/** `docker compose --profile ci exec -T <service> <args>` (public data only). */
export function ciExec(service: string, args: string[], timeout = 30_000) {
  const result = spawnSync(
    "docker",
    ["compose", "-f", compose, "--profile", "ci", "exec", "-T", service, ...args],
    { encoding: "utf8", timeout },
  );
  expect(result.status, service + ": " + args.join(" ")).toBe(0);
  return result.stdout.trim();
}

export function ciClient(page: Page, project: Schema["Project"]) {
  const api = "/projects/" + String(project.id);
  const get = async <T>(endpoint: string): Promise<T> => {
    const response = await page.request.get("/api/v1" + endpoint);
    expect(response.status(), "GET " + endpoint).toBe(200);
    return response.json();
  };
  const pipelineFor = async (sha: string) => {
    let found: Schema["Pipeline"] | undefined;
    await expect
      .poll(
        async () => {
          found = (
            await get<Schema["Pipeline"][]>(api + "/pipelines?sha=" + sha + "&per_page=100")
          ).find((p) => p.source === "push");
          return found?.id;
        },
        { timeout: 60_000, message: "pipeline for " + sha },
      )
      .toBeDefined();
    return found as Schema["Pipeline"];
  };
  const finished = async (id: number, timeout: number) => {
    let pipeline: Schema["Pipeline"] | undefined;
    await expect
      .poll(
        async () => {
          pipeline = await get<Schema["Pipeline"]>(api + "/pipelines/" + id);
          return pipeline.status;
        },
        { timeout, intervals: [1000, 2000, 3000], message: "pipeline " + id + " finishes" },
      )
      .toMatch(new RegExp("^(" + FINISHED.join("|") + ")$"));
    return pipeline as Schema["Pipeline"];
  };
  const jobs = (pipeline: number) =>
    get<Schema["Job"][]>(api + "/pipelines/" + pipeline + "/jobs");
  const trace = async (job: number) => {
    let text = "";
    let offset = 0;
    for (;;) {
      const part = await get<Schema["JobTrace"]>(
        api + "/jobs/" + job + "/trace?offset=" + offset + "&limit=1048576",
      );
      text += part.content;
      if (part.next_offset >= part.size) return text;
      offset = part.next_offset;
    }
  };
  /** Why a pipeline failed: every job's status and the end of its log. */
  const explain = async (pipeline: number) => {
    const out = [];
    for (const j of await jobs(pipeline)) {
      const log = j.trace_size > 0 ? (await trace(j.id)).slice(-2500) : "";
      out.push([j.name, j.status, j.failure_reason ?? ""].join(" ") + "\n" + log);
    }
    return out.join("\n");
  };
  return { api, get, pipelineFor, finished, jobs, trace, explain };
}

/**
 * A clone of `project` over HTTPS with a fresh token (revoked by `dispose`),
 * to commit files and push them.
 */
export async function repository(
  page: Page,
  project: Schema["Project"],
  username: string,
  label: string,
) {
  const { token, revoke } = await mintToken(page, label, [
    "read_repository",
    "write_repository",
  ]);
  const root = mkdtempSync(join(tmpdir(), "bigit-ci-"));
  const git = gitClient(root, username, token);
  git("", ["clone", "https://localhost:8443/" + project.full_path + ".git", "https"]);
  return {
    write: (file: string, content: string) => writeFileSync(join(root, "https", file), content),
    /** Commits everything and pushes `main`; returns the commit. */
    push: (message: string) => {
      git("https", ["add", "-A"]);
      git("https", [
        "-c",
        "user.name=" + username,
        "-c",
        "user.email=" + username + "@example.test",
        "commit",
        "-m",
        message,
      ]);
      git("https", ["push", "origin", "main"]);
      return git("https", ["rev-parse", "HEAD"]);
    },
    dispose: async () => {
      rmSync(root, { recursive: true, force: true });
      await revoke();
    },
  };
}
