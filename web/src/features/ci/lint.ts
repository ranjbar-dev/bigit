import type { Models } from "@/lib/api/client";

export type LintResult = Models["LintResult"];
export type LintMessage = Models["LintMessage"];

export type EditorDiagnostic = {
  from: number;
  to: number;
  severity: "error" | "warning";
  message: string;
};

/**
 * Whether `message` is about the edited file rather than an included one: the
 * server names the file it linted (the project's configuration path), so a
 * message belongs to the editor unless its file is one of the includes.
 */
export function ownMessage(
  message: LintMessage,
  result: Pick<LintResult, "includes">,
  path?: string,
) {
  if (!message.file || message.file === path) return true;
  const file = message.file;
  return !result.includes.some(
    (include) =>
      include.location === file || include.location.endsWith("/" + file),
  );
}

/**
 * Maps lint messages to character ranges of `text` for the editor. A
 * message with a line marks that line from its column (or its first
 * non-space character) to the end; one without a line, or for an included
 * file, marks the first line. Lines past the end clamp to the last line.
 */
export function lintDiagnostics(
  result: Pick<LintResult, "errors" | "warnings" | "includes">,
  text: string,
  path?: string,
): EditorDiagnostic[] {
  const starts = [0];
  for (let i = 0; i < text.length; i++)
    if (text[i] === "\n") starts.push(i + 1);
  const range = (message: LintMessage) => {
    const own = ownMessage(message, result, path);
    const line =
      own && message.line
        ? Math.min(Math.max(message.line, 1), starts.length)
        : 1;
    const start = starts[line - 1];
    const end = line < starts.length ? starts[line] - 1 : text.length;
    const indent = /^\s*/.exec(text.slice(start, end))?.[0].length ?? 0;
    const column =
      message.column && message.column > 0 ? message.column - 1 : indent;
    const from = Math.min(start + column, end);
    return { from, to: Math.max(end, from) };
  };
  const describe = (message: LintMessage) =>
    (ownMessage(message, result, path) ? "" : String(message.file) + ": ") +
    (message.path ? message.path + ": " : "") +
    message.message;
  return [
    ...result.errors.map((message) => ({
      ...range(message),
      severity: "error" as const,
      message: describe(message),
    })),
    ...result.warnings.map((message) => ({
      ...range(message),
      severity: "warning" as const,
      message: describe(message),
    })),
  ];
}

/** "line 3, column 5" for a lint message (empty without a location). */
export function location(message: LintMessage) {
  if (!message.line) return "";
  return (
    (message.file ? message.file + ", " : "") +
    "line " +
    String(message.line) +
    (message.column ? ", column " + String(message.column) : "")
  );
}

/** Stage columns of a lint result, in the order the jobs list them. */
export function lintStages(jobs: LintResult["jobs"]) {
  const stages = new Map<string, LintResult["jobs"]>();
  for (const job of jobs) {
    const list = stages.get(job.stage) ?? [];
    list.push(job);
    stages.set(job.stage, list);
  }
  return [...stages].map(([name, list]) => ({ name, jobs: list }));
}

/** A starter configuration (GitLab's basic template, adapted to BiGit's lint rules). */
export const STARTER = `# A basic pipeline with build, test and deploy stages.
# Edit the jobs to build and test your project. See CI_SPEC for every keyword.
default:
  image: alpine:3.21

stages:
  - build
  - test
  - deploy

build-job:
  stage: build
  script:
    - echo "Compiling the code..."
    - echo "Compile complete."

unit-test-job:
  stage: test
  script:
    - echo "Running unit tests..."

lint-test-job:
  stage: test
  script:
    - echo "Linting code..."

deploy-job:
  stage: deploy
  environment: production
  script:
    - echo "Deploying application..."
  rules:
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH
`;

/** CI_SPEC §7 templates: Rust, Node, Docker build with Kaniko, deploy over SSH. */
export const TEMPLATES: { name: string; content: string }[] = [
  { name: "Basic", content: STARTER },
  {
    name: "Rust",
    content: `stages: [build, test]
default:
  image: rust:1.83
  cache:
    key:
      files: [Cargo.lock]
    paths: [target/, .cargo/]

build:
  stage: build
  script:
    - cargo build --release --locked
  artifacts:
    paths: [target/release/]
    expire_in: 1 week

test:
  stage: test
  needs: [build]
  script:
    - cargo test --locked
`,
  },
  {
    name: "Node",
    content: `stages: [install, test]
default:
  image: node:22-alpine
  cache:
    key:
      files: [package-lock.json]
    paths: [.npm/]

install:
  stage: install
  script:
    - npm ci --cache .npm --prefer-offline
  artifacts:
    paths: [node_modules/]
    expire_in: 1 day

test:
  stage: test
  needs: [install]
  script:
    - npm test
`,
  },
  {
    name: "Docker build with Kaniko",
    content: `stages: [publish]

image:
  stage: publish
  image:
    name: gcr.io/kaniko-project/executor:debug
    entrypoint: [""]
  rules:
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH
  script:
    - /kaniko/executor --context "$CI_PROJECT_DIR" --destination "$CI_REGISTRY_IMAGE:$CI_COMMIT_SHORT_SHA"
`,
  },
  {
    name: "Deploy over SSH",
    content: `stages: [deploy]

deploy:
  stage: deploy
  image: alpine:3.21
  environment: production
  rules:
    - if: $CI_COMMIT_BRANCH == $CI_DEFAULT_BRANCH
      when: manual
  script:
    - apk add --no-cache openssh-client
    # SSH_PRIVATE_KEY and SSH_KNOWN_HOSTS are file variables (Settings > CI/CD > Variables).
    - ssh -i "$SSH_PRIVATE_KEY" -o UserKnownHostsFile="$SSH_KNOWN_HOSTS" deploy@example.com ./deploy.sh "$CI_COMMIT_SHA"
`,
  },
];
