import { randomBytes } from "node:crypto";
import { confidential } from "./account";
import { origin } from "./git-client";

/**
 * A scripted agent runner for the AI assist UI tests (docs/AI_AGENTS.md §2).
 * It speaks the runner protocol like the real `agent` executor, but instead of
 * running a CLI it streams a scripted log and submits a scripted result
 * (`PUT /runner/jobs/:id/ai_result`). For write kinds the test pushes the
 * task's `ai/` branch with the job's AI token first. Tokens stay in memory and
 * never appear in failure messages.
 */
export type AgentJob = {
  id: number;
  token: string;
  projectPath: string;
  agent: {
    task_id: number;
    prompt: string;
    kind: string;
    backend: string;
    branch: string | null;
    write: boolean;
    model?: string;
    effort?: string;
    attachments?: { id: number; name: string; size: number }[];
  };
};

const json = { "Content-Type": "application/json" };

async function call(
  name: string,
  path: string,
  init: RequestInit,
  expected: number[],
) {
  const response = await confidential(name, () =>
    fetch(origin + "/api/v1" + path, init),
  );
  if (!expected.includes(response.status))
    throw new Error(name + " returned " + String(response.status));
  return response;
}

export class FakeAgentRunner {
  readonly tag = "agent-" + randomBytes(4).toString("hex");
  private token = "";
  id = 0;
  private sent = new Map<number, number>();

  /** Registers a project runner that offers only the `agent` executor and `this.tag`. */
  async register(registrationToken: string) {
    const response = await call(
      "Agent runner registration",
      "/runner/register",
      {
        method: "POST",
        headers: json,
        body: JSON.stringify({
          registration_token: registrationToken,
          description: "AI UI test agent runner",
          tags: [this.tag],
          run_untagged: false,
          executors: ["agent"],
          max_concurrent: 1,
          version: "e2e",
          platform: "linux",
          architecture: "amd64",
        }),
      },
      [201, 200],
    );
    const body = (await response.json()) as { id: number; token: string };
    this.id = body.id;
    this.token = body.token;
  }

  /** Takes the next agent job, waiting up to `timeout` ms (the server long-polls). */
  async take(timeout = 60_000): Promise<AgentJob> {
    const deadline = Date.now() + timeout;
    let cursor = "";
    while (Date.now() < deadline) {
      const response = await call(
        "Agent job request",
        "/runner/jobs/request",
        {
          method: "POST",
          headers: json,
          body: JSON.stringify({
            token: this.token,
            last_update: cursor,
            executors: ["agent"],
            capacity: 1,
          }),
          signal: AbortSignal.timeout(Math.max(1000, deadline - Date.now())),
        },
        [201, 204],
      ).catch((error: unknown) => {
        if (Date.now() >= deadline) return undefined;
        throw error;
      });
      if (!response) break;
      cursor = response.headers.get("X-BiGit-Last-Update") ?? "";
      if (response.status === 201) {
        const job = (await response.json()) as {
          id: number;
          token: string;
          executor: string;
          project: { full_path: string };
          agent: AgentJob["agent"];
        };
        if (job.executor !== "agent") throw new Error("Not an agent job");
        this.sent.set(job.id, 0);
        return {
          id: job.id,
          token: job.token,
          projectPath: job.project.full_path,
          agent: job.agent,
        };
      }
    }
    throw new Error(
      "No agent job for runner " +
        this.tag +
        " within " +
        String(timeout) +
        " ms",
    );
  }

  /** Appends `text` to the job's log. */
  async trace(job: AgentJob, text: string) {
    const bytes = Buffer.from(text, "utf8");
    const start = this.sent.get(job.id) ?? 0;
    await call(
      "Agent trace update",
      "/runner/jobs/" + String(job.id) + "/trace",
      {
        method: "PATCH",
        headers: {
          "JOB-TOKEN": job.token,
          "Content-Type": "text/plain",
          "Content-Range":
            "bytes " + String(start) + "-" + String(start + bytes.length - 1),
        },
        body: bytes,
      },
      [202],
    );
    this.sent.set(job.id, start + bytes.length);
  }

  /** Submits the agent's validated output (and, for write kinds, the pushed commit). */
  async result(
    job: AgentJob,
    output: object,
    pushed?: { branch: string; sha: string },
  ) {
    const response = await call(
      "AI result submission",
      "/runner/jobs/" + String(job.id) + "/ai_result",
      {
        method: "PUT",
        headers: { ...json, "JOB-TOKEN": job.token },
        body: JSON.stringify({
          output,
          usage: {
            cost_usd: 0.0123,
            duration_ms: 4200,
            tokens_in: 1500,
            tokens_out: 320,
          },
          ...(pushed ? { pushed } : {}),
        }),
      },
      [200],
    );
    return (await response.json()) as { task_id: number; status: string };
  }

  /** Reports the model, context and plan limits of a run. */
  async usage(job: AgentJob, body: object) {
    await call(
      "AI usage report",
      "/runner/jobs/" + String(job.id) + "/ai_usage",
      {
        method: "PUT",
        headers: { ...json, "JOB-TOKEN": job.token },
        body: JSON.stringify(body),
      },
      [204],
    );
  }

  /** Reports the job's final state. */
  async finish(job: AgentJob, state: "success" | "failed") {
    await call(
      "Agent job state update",
      "/runner/jobs/" + String(job.id),
      {
        method: "PUT",
        headers: json,
        body: JSON.stringify({
          token: job.token,
          state,
          exit_code: state === "failed" ? 1 : 0,
          ...(state === "failed" ? { failure_reason: "script_failure" } : {}),
        }),
      },
      [200, 403],
    );
  }

  async unregister() {
    if (!this.token) return;
    await call(
      "Agent runner removal",
      "/runner",
      {
        method: "DELETE",
        headers: json,
        body: JSON.stringify({ token: this.token }),
      },
      [204, 403],
    );
    this.token = "";
  }
}
