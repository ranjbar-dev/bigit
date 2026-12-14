# The AI agent sandbox image (docs/AI_AGENTS.md §4): the Claude Code and Codex CLIs, git,
# ripgrep and the `bigit-agent-run` entry point. The runner's `agent` executor starts it as
# uid 10001 with a read-only root, no capabilities, resource limits and no network except
# the job's egress proxy. It holds no credentials: the operator's CLI logins are mounted
# read-only at run time.
#
#   docker build -f deploy/docker/agent.Dockerfile -t bigit-agent:latest \
#     --build-arg CLAUDE_CODE_VERSION=<version> --build-arg CODEX_VERSION=<version> deploy/docker
#
# Pin both CLI versions in production builds so an upgrade is a deliberate change.
FROM cgr.dev/chainguard/wolfi-base:latest@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b
ARG CLAUDE_CODE_VERSION=latest
ARG CODEX_VERSION=latest
RUN apk add --no-cache nodejs npm git ripgrep ca-certificates coreutils && \
    npm install -g --no-fund --no-audit \
      "@anthropic-ai/claude-code@${CLAUDE_CODE_VERSION}" \
      "@openai/codex@${CODEX_VERSION}" && \
    npm cache clean --force && \
    test -x "$(command -v claude)" && test -x "$(command -v codex)"
COPY agent-run.sh /usr/local/bin/bigit-agent-run
RUN chmod 0755 /usr/local/bin/bigit-agent-run
USER 10001:10001
WORKDIR /work
ENTRYPOINT ["/usr/local/bin/bigit-agent-run"]
