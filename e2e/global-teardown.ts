import type { FullConfig } from "@playwright/test";
import { localStack } from "./account";
import { revokeRunToken } from "./pool";

// Revokes the run's shared token (pool.ts `runToken`).
export default async function teardown(config: FullConfig) {
  const origin = config.projects[0]?.use.baseURL;
  if (!localStack(origin)) return;
  await revokeRunToken(origin, config.projects[0]?.use.channel);
}
