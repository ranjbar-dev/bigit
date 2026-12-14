import { randomBytes } from "node:crypto";
import { expect, test } from "@playwright/test";
import type { components } from "../web/src/lib/api/schema";
import { ciClient, ciExec, repository, RUNNER_REASON, runnerEnabled } from "./ci-client";
import { mintToken } from "./clients";
import { mutate } from "./git-client";
import { workspace, type Workspace } from "./m5-m6";
import { pushImage, registryToken } from "./oci";

type Schema = components["schemas"];

/**
 * The M5 gate "push and pull with CI_JOB_TOKEN (Kaniko in a pipeline)"
 * (docs/ROADMAP.md) on the development runner. A pipeline job builds an image
 * with Kaniko FROM a base image in the project's registry (a pull with the job
 * token) and pushes the result (a push with the job token), logging in through
 * /kaniko/.docker/config.json with CI_REGISTRY_USER and CI_REGISTRY_PASSWORD
 * as the documented template does. The image then shows in the registry API.
 *
 * Development stack specifics (docs/DEPLOYMENT.md, "Local CI runner"):
 * - Kaniko must run as root, so the job is tagged `kaniko`: the dev runner's
 *   `kaniko` entry keeps the image's own user; `docker` jobs stay unprivileged.
 * - Job containers cannot reach CI_REGISTRY (localhost:5443) or the token
 *   realm on http://localhost:3000; they use the runner gateway's registry
 *   origin https://bigit.ci.internal:5443, which serves the registry and its
 *   token endpoint under the gateway's throw-away CA. The job verifies TLS with
 *   that CA (a file variable), never with --skip-tls-verify.
 *
 *   docker compose -f deploy/docker-compose.dev.yml --profile ci up -d
 *   BIGIT_E2E_RUNNER=1 pnpm -C e2e exec playwright test kaniko.spec.ts
 */
test.skip(!runnerEnabled, RUNNER_REASON);
test.describe.configure({ mode: "serial" });

const KANIKO =
  "gcr.io/kaniko-project/executor:debug@sha256:2562c4fe551399514277ffff7dcca9a3b1628c4ea38cb017d7286dc6ea52f4cd";
const JOB_REGISTRY = "bigit.ci.internal:5443";
const PIPELINE_TIMEOUT = 420_000;

const CONFIG = `stages: [publish]

image:
  stage: publish
  tags: [kaniko]
  image:
    name: ${KANIKO}
    entrypoint: [""]
  variables:
    # The dev stack's registry address for job containers (CI_REGISTRY is localhost:5443).
    REGISTRY: ${JOB_REGISTRY}
  rules:
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH
  script:
    - mkdir -p /kaniko/.docker
    - |
      AUTH=$(printf '%s:%s' "$CI_REGISTRY_USER" "$CI_REGISTRY_PASSWORD" | base64 | tr -d '\\n')
      printf '{"auths":{"%s":{"auth":"%s"}}}' "$REGISTRY" "$AUTH" > /kaniko/.docker/config.json
    - echo "registry user is $CI_REGISTRY_USER"
    - >-
      /kaniko/executor
      --context "$CI_PROJECT_DIR"
      --dockerfile "$CI_PROJECT_DIR/Dockerfile"
      --build-arg "BASE=$REGISTRY/$CI_PROJECT_PATH/base:1"
      --destination "$REGISTRY/$CI_PROJECT_PATH:$CI_COMMIT_SHORT_SHA"
      --registry-certificate "$REGISTRY=$BIGIT_DEV_REGISTRY_CA"
`;

let w: Workspace;
let revoke: (() => Promise<unknown>) | undefined;
let repo: Awaited<ReturnType<typeof repository>> | undefined;
const marker = "built by kaniko " + randomBytes(6).toString("hex") + "\n";

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120_000);
  w = await workspace(browser, baseURL, "Kaniko");
  // The gateway's CA certificate (public), for the job to verify the registry.
  const ca = ciExec("runner", ["cat", "/trust/ca.pem"]);
  expect(ca).toContain("BEGIN CERTIFICATE");
  await mutate(
    w.page,
    w.api + "/variables",
    { key: "BIGIT_DEV_REGISTRY_CA", value: ca + "\n", variable_type: "file" } satisfies Schema["CiVariableInput"],
    "POST",
    201,
  );
  // A base image in the project's registry, pushed with a personal access token.
  const pat = await mintToken(w.page, "Kaniko base " + w.suffix, ["read_registry", "write_registry"]);
  revoke = pat.revoke;
  const base = w.project.full_path.toLowerCase() + "/base";
  const auth = await registryToken(base, w.owner.username, pat.token);
  await pushImage(base, auth, "1", { name: "base.txt", data: Buffer.from("base layer\n") });
});

test.afterAll(async () => {
  await repo?.dispose();
  await revoke?.();
  if (w) expect(w.errors, "Uncaught page errors").toEqual([]);
});

test("Kaniko builds FROM the project registry and pushes with CI_JOB_TOKEN", async () => {
  test.setTimeout(PIPELINE_TIMEOUT + 120_000);
  const ci = ciClient(w.page, w.project);
  repo = await repository(w.page, w.project, w.owner.username, "Kaniko push " + w.suffix);
  repo.write(".bigit-ci.yml", CONFIG);
  repo.write("Dockerfile", "ARG BASE\nFROM ${BASE}\nCOPY hello.txt /hello.txt\n");
  repo.write("hello.txt", marker);
  const sha = repo.push("Build the image with Kaniko");
  const pipeline = await ci.pipelineFor(sha);
  const done = await ci.finished(pipeline.id, PIPELINE_TIMEOUT);
  if (done.status !== "success")
    throw new Error("pipeline " + pipeline.id + " " + done.status + "\n" + (await ci.explain(pipeline.id)));
  const [job] = await ci.jobs(pipeline.id);
  expect(job.runner?.description).toContain("Kaniko");
  const log = await ci.trace(job.id);
  expect(log).toContain("registry user is gitlab-ci-token");
  expect(log).toMatch(/Retrieving image .*\/base:1/);
  expect(log).toMatch(/Pushed .*bigit\.ci\.internal:5443\//);
  // The job token never shows in the log, raw or base64-encoded in config.json.
  expect(log).not.toMatch(/bgj_[A-Za-z0-9_-]{8,}/);

  // The pushed image is in the registry, pushed by the job's user.
  const path = w.project.full_path.toLowerCase();
  const repos = await ci.get<Schema["RegistryRepository"][]>(w.api + "/registry/repositories");
  const image = repos.find((r) => r.path === path);
  expect(image, "the project's own image repository").toBeDefined();
  const short = sha.slice(0, 8);
  const detail = await ci.get<Schema["RegistryTagDetail"]>(
    w.api + "/registry/repositories/" + String(image?.id) + "/tags/" + short,
  );
  expect(detail.tag.pushed_by?.username).toBe(w.owner.username);
  expect(detail.tag.platforms.map((p) => p.os + "/" + p.architecture)).toEqual(["linux/amd64"]);
  // Base layer plus the COPY layer.
  expect(detail.layers.filter((l) => l.media_type.includes(".layer."))).toHaveLength(2);
});
