import { randomBytes } from "node:crypto";
import { gzipSync } from "node:zlib";
import { expect } from "@playwright/test";
import { confidential } from "./account";
import { origin } from "./git-client";

/**
 * A scripted CI runner for UI tests (docs/CI_SPEC.md §5). It speaks the runner
 * protocol directly: registers with a registration token, takes jobs, streams
 * traces, uploads artifacts and reports states, so the CI pages can be tested
 * without Docker. Tokens stay in memory and never appear in failure messages.
 */
export type RunnerJob = {
  id: number;
  name: string;
  token: string;
  stage: string;
  variables: { key: string; value: string; masked: boolean }[];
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

export class FakeRunner {
  readonly tag = "fake-" + randomBytes(4).toString("hex");
  private token = "";
  id = 0;
  private sent = new Map<number, number>();

  /** Registers a project runner with only `this.tag` (it never runs untagged jobs). */
  async register(registrationToken: string, description = "UI test runner") {
    const response = await call(
      "Runner registration",
      "/runner/register",
      {
        method: "POST",
        headers: json,
        body: JSON.stringify({
          registration_token: registrationToken,
          description,
          tags: [this.tag],
          run_untagged: false,
          executors: ["shell"],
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

  /** Takes the next job, waiting up to `timeout` ms (the server long-polls). */
  async take(timeout = 60_000): Promise<RunnerJob> {
    const deadline = Date.now() + timeout;
    let cursor = "";
    while (Date.now() < deadline) {
      const response = await call(
        "Job request",
        "/runner/jobs/request",
        {
          method: "POST",
          headers: json,
          body: JSON.stringify({
            token: this.token,
            last_update: cursor,
            executors: ["shell"],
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
          variables: RunnerJob["variables"];
        };
        this.sent.set(job.id, 0);
        const variable = (key: string) =>
          job.variables.find((item) => item.key === key)?.value ?? "";
        return {
          id: job.id,
          token: job.token,
          name: variable("CI_JOB_NAME"),
          stage: variable("CI_JOB_STAGE"),
          variables: job.variables,
        };
      }
    }
    throw new Error(
      "No job for runner " + this.tag + " within " + String(timeout) + " ms",
    );
  }

  /** Appends `text` to the job's trace, masking masked variable values like the real runner. */
  async trace(job: RunnerJob, text: string) {
    let masked = text;
    for (const variable of job.variables)
      if (variable.masked && variable.value)
        masked = masked.replaceAll(variable.value, "[MASKED]");
    const bytes = Buffer.from(masked, "utf8");
    const start = this.sent.get(job.id) ?? 0;
    const response = await call(
      "Trace update",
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
    return response.headers.get("Job-Status");
  }

  /** Uploads a zip archive of `files` as the job's artifacts. */
  async artifacts(job: RunnerJob, files: Record<string, string>) {
    const form = new FormData();
    form.append(
      "file",
      new Blob([new Uint8Array(zip(files))], { type: "application/zip" }),
      "artifacts.zip",
    );
    await call(
      "Artifact upload",
      "/runner/jobs/" +
        String(job.id) +
        "/artifacts?artifact_type=archive&artifact_format=zip&expire_in=1d",
      { method: "POST", headers: { "JOB-TOKEN": job.token }, body: form },
      [201, 200],
    );
  }

  /** Uploads a JUnit XML report (gzip), as `artifacts:reports:junit` does. */
  async junit(job: RunnerJob, xml: string) {
    const form = new FormData();
    form.append(
      "file",
      new Blob([new Uint8Array(gzipSync(Buffer.from(xml, "utf8")))], {
        type: "application/gzip",
      }),
      "junit.xml.gz",
    );
    await call(
      "Test report upload",
      "/runner/jobs/" +
        String(job.id) +
        "/artifacts?artifact_type=junit&artifact_format=gzip&expire_in=1d",
      { method: "POST", headers: { "JOB-TOKEN": job.token }, body: form },
      [201, 200],
    );
  }

  /** Reports the job's state; returns the server's `remote_state`. */
  async finish(
    job: RunnerJob,
    state: "running" | "success" | "failed",
    exitCode = state === "failed" ? 1 : 0,
  ) {
    const response = await call(
      "Job state update",
      "/runner/jobs/" + String(job.id),
      {
        method: "PUT",
        headers: json,
        body: JSON.stringify({
          token: job.token,
          state,
          exit_code: exitCode,
          ...(state === "failed" ? { failure_reason: "script_failure" } : {}),
        }),
      },
      [200],
    );
    const body = (await response.json()) as { remote_state: string };
    return body.remote_state;
  }

  /** Deletes the runner. */
  async unregister() {
    if (!this.token) return;
    await call(
      "Runner removal",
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

/** GitLab-style section markers around `body`. */
export function section(
  name: string,
  header: string,
  body: string,
  seconds: number,
) {
  const start = 1_765_000_000;
  return (
    "\u001b[0Ksection_start:" +
    String(start) +
    ":" +
    name +
    "\r\u001b[0K" +
    header +
    "\n" +
    body +
    "\u001b[0Ksection_end:" +
    String(start + seconds) +
    ":" +
    name +
    "\r\u001b[0K\n"
  );
}

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();
function crc32(data: Buffer) {
  let crc = 0xffffffff;
  for (const byte of data) crc = CRC_TABLE[(crc ^ byte) & 0xff] ^ (crc >>> 8);
  return (crc ^ 0xffffffff) >>> 0;
}

/** A minimal stored (uncompressed) zip; directories come from the paths. */
export function zip(files: Record<string, string>) {
  const locals: Buffer[] = [];
  const centrals: Buffer[] = [];
  let offset = 0;
  for (const [name, text] of Object.entries(files)) {
    const data = Buffer.from(text, "utf8");
    const path = Buffer.from(name, "utf8");
    const crc = crc32(data);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0x0800, 6);
    local.writeUInt16LE(0, 8);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(data.length, 18);
    local.writeUInt32LE(data.length, 22);
    local.writeUInt16LE(path.length, 26);
    locals.push(local, path, data);
    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0x0800, 8);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(data.length, 20);
    central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(path.length, 28);
    central.writeUInt32LE(offset, 42);
    centrals.push(central, path);
    offset += 30 + path.length + data.length;
  }
  const directory = Buffer.concat(centrals);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(Object.keys(files).length, 8);
  end.writeUInt16LE(Object.keys(files).length, 10);
  end.writeUInt32LE(directory.length, 12);
  end.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, directory, end]);
}

export async function eventually<T>(
  read: () => Promise<T>,
  done: (value: T) => boolean,
  timeout = 30_000,
) {
  const deadline = Date.now() + timeout;
  for (;;) {
    const value = await read();
    if (done(value)) return value;
    expect(Date.now(), "condition not met in time").toBeLessThan(deadline);
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
}

/** A JUnit report: `cases` maps test names to `null` (passed) or a failure message. */
export function junitXml(suite: string, cases: Record<string, string | null>) {
  const escape = (text: string) =>
    text.replace(
      /[<>&"]/g,
      (c) =>
        ({ "<": "&lt;", ">": "&gt;", "&": "&amp;", '"': "&quot;" })[c] ?? c,
    );
  const entries = Object.entries(cases);
  const failures = entries.filter(([, failure]) => failure !== null).length;
  return (
    '<?xml version="1.0" encoding="UTF-8"?>\n<testsuites>\n' +
    '<testsuite name="' +
    escape(suite) +
    '" tests="' +
    String(entries.length) +
    '" failures="' +
    String(failures) +
    '">\n' +
    entries
      .map(
        ([name, failure]) =>
          '<testcase classname="' +
          escape(suite) +
          '" name="' +
          escape(name) +
          '" time="0.25">' +
          (failure === null
            ? ""
            : '<failure message="' +
              escape(failure) +
              '">' +
              escape(failure) +
              "\nat calc.rs:12</failure>") +
          "</testcase>",
      )
      .join("\n") +
    "\n</testsuite>\n</testsuites>\n"
  );
}
