import { spawnSync } from "node:child_process";
import { resolve } from "node:path";
import type { FullConfig } from "@playwright/test";
import { localStack } from "./account";
import { createPool } from "./pool";

// The dev stack sees every browser as one client address, so the fixed 15-minute
// rate-limit windows of a previous run would fail this one. Start each run on the
// local Compose stack with empty windows; limits stay enforced during the run.
export default async function setup(config: FullConfig) {
  const origin = config.projects[0]?.use.baseURL;
  if (!localStack(origin)) return;
  const result = spawnSync(
    "docker",
    [
      "compose",
      "-f",
      resolve(__dirname, "../deploy/docker-compose.dev.yml"),
      "exec",
      "-T",
      "postgres",
      "psql",
      "-q",
      "-U",
      "bigit_owner",
      "-d",
      "bigit",
      "-c",
      "DELETE FROM rate_limit_buckets",
    ],
    { encoding: "utf8", timeout: 20000 },
  );
  if (result.status !== 0)
    throw new Error("Unable to reset rate-limit windows on the local stack");
  await createPool(origin, config.projects[0]?.use.channel);
}
