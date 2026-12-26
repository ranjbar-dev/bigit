import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const alive = (pid: number) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

/**
 * Takes turns between spec files that change the same instance-wide setting:
 * Playwright runs files in parallel workers. Resolves to the release function.
 * A lock whose worker is gone is taken over.
 */
export async function lock(name: string, timeout = 240_000) {
  const path = join(tmpdir(), "bigit-e2e-" + name + ".lock");
  const owner = join(path, "pid");
  const deadline = Date.now() + timeout;
  for (;;) {
    try {
      mkdirSync(path);
      writeFileSync(owner, String(process.pid));
      return () => {
        rmSync(path, { recursive: true, force: true });
      };
    } catch {
      let pid = NaN;
      try {
        pid = Number(readFileSync(owner, "utf8"));
      } catch {
        // Just created or just released: look again.
      }
      if (pid && !alive(pid)) rmSync(path, { recursive: true, force: true });
    }
    if (Date.now() > deadline) throw new Error("Timed out waiting for " + name);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}
