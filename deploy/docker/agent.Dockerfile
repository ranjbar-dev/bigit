# The AI agent sandbox image (docs/AI_AGENTS.md §4): the Claude Code and Codex CLIs, git,
# ripgrep and the `bigit-agent-run` entry point. The runner's `agent` executor starts it as
# uid 10001 with a read-only root, no capabilities, resource limits and no network except
# the job's egress proxy and credential gateway. It holds no credentials, and none is put
# in it at run time: the CLIs get the gateway's URL and a per-task placeholder (only the
# unsafe `allow_credential_in_sandbox` mode mounts an interactive login).
#
#   docker build -f deploy/docker/agent.Dockerfile -t bigit-agent:latest deploy/docker
#
# Both CLI versions are pinned to exact releases below, so an upgrade is a deliberate,
# reviewed change; the build refuses anything but an exact version (no `latest`, no ranges).
# To update: look up the release (`npm view @anthropic-ai/claude-code version`,
# `npm view @openai/codex version`), read its changelog, change the default below in a
# commit of its own, rebuild the image and run an AI agent job on a test project before the
# runner host uses it (docs/AI_AGENTS.md §4). `--build-arg` overrides are for trying a
# release before that commit.
FROM cgr.dev/chainguard/wolfi-base:latest@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b
ARG CLAUDE_CODE_VERSION=2.1.346
ARG CODEX_VERSION=0.177.4
RUN for v in "$CLAUDE_CODE_VERSION" "$CODEX_VERSION"; do \
      echo "$v" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+' || { echo "pin an exact CLI version, not '$v'" >&2; exit 1; }; \
    done && \
    apk add --no-cache nodejs npm git ripgrep ca-certificates coreutils && \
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
