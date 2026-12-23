#!/bin/bash
# bigit-agent-run: runs one AI task's CLI inside the agent sandbox (docs/AI_AGENTS.md §4).
#
# The runner starts this as uid 10001 with a read-only root, no capabilities, a tmpfs
# /tmp (HOME is /tmp/home), the work tree at /work, the prompt and task.json at /context
# (read-only) and the output directory at /output. There is no job token, there are no
# CI variables and there is no provider credential: the CLI talks to the job's
# credential gateway (BIGIT_AGENT_CREDENTIAL=gateway) with a per-task placeholder that
# the gateway swaps for the real credential outside the sandbox, and anything else goes
# through the egress proxy in HTTPS_PROXY (docs/AI_AGENTS.md section 4.2).
#
# Only when the operator set allow_credential_in_sandbox = true (unsafe) is an
# interactive login mounted read-only at /run/bigit-agent/config/<backend>
# (BIGIT_AGENT_CREDENTIAL=login); it is copied to the tmpfs because the CLI refreshes it.
#
# The CLI's final message goes to /output; the runner validates it. Nothing the CLI
# prints is kept in the job log, except in a chat (BIGIT_AGENT_KIND=chat): there
# bigit-agent-stream prints one line per step, which the runner checks and shows.
set -eu
umask 077

backend="${BIGIT_AGENT_BACKEND:?}"
write="${BIGIT_AGENT_WRITE:-0}"
turns="${BIGIT_AGENT_MAX_TURNS:-40}"
prompt=/context/prompt.md
out=/output
credential="${BIGIT_AGENT_CREDENTIAL:-gateway}"
kind="${BIGIT_AGENT_KIND:-}"
login="/run/bigit-agent/config/$backend"

mkdir -p "$HOME"
if [ "$kind" = chat ]; then
    # Without it a failed CLI behind the pipe would look like a success.
    set -o pipefail
    mkdir -p "${TMPDIR:-/tmp}"
fi
cd /work

case "$backend" in
claude)
    mkdir -p "$HOME/.claude"
    # Gateway mode: ANTHROPIC_BASE_URL and the placeholder (ANTHROPIC_AUTH_TOKEN or
    # CLAUDE_CODE_OAUTH_TOKEN) come from the runner. Unsafe login mode: the login is
    # mounted read-only and the CLI keeps its session state in a copy.
    if [ "$credential" = login ] && [ -d "$login" ]; then
        cp -R "$login/." "$HOME/.claude/"
        if [ -f "$login/.claude.json" ]; then
            cp "$login/.claude.json" "$HOME/.claude.json"
        fi
    fi
    if [ "$write" = 1 ]; then
        tools="Read,Grep,Glob,LS,Edit,MultiEdit,Write,Bash"
        mode=acceptEdits
    else
        tools="Read,Grep,Glob,LS"
        mode=default
    fi
    # The checkout holds no instruction or settings files (the helper withholds them);
    # these flags also keep the CLI from loading any from the work tree. (A chat's
    # checkout has CLAUDE.md and AGENTS.md; the prompt says to read them.)
    if [ "$kind" = chat ]; then
        # The runner passes known values only.
        options=()
        [ -z "${BIGIT_AGENT_MODEL:-}" ] || options+=(--model "$BIGIT_AGENT_MODEL")
        [ -z "${BIGIT_AGENT_EFFORT:-}" ] || options+=(--effort "$BIGIT_AGENT_EFFORT")
        [ ! -d /context/attachments ] || options+=(--add-dir /context/attachments)
        claude -p \
            "${options[@]}" \
            --setting-sources user \
            --strict-mcp-config \
            --output-format stream-json \
            --verbose \
            --max-turns "$turns" \
            --permission-mode "$mode" \
            --allowedTools "$tools" \
            --disallowedTools "WebFetch,WebSearch" \
            <"$prompt" 2>"$out/cli.err" | bigit-agent-stream claude "$out"
        exit
    fi
    exec claude -p \
        --setting-sources user \
        --strict-mcp-config \
        --output-format json \
        --max-turns "$turns" \
        --permission-mode "$mode" \
        --allowedTools "$tools" \
        --disallowedTools "WebFetch,WebSearch" \
        <"$prompt" >"$out/cli.json" 2>"$out/cli.err"
    ;;
codex)
    mkdir -p "$HOME/.codex"
    if [ "$credential" = login ] && [ -d "$login" ]; then
        cp -R "$login/." "$HOME/.codex/"
    else
        # Gateway mode: a user-level provider pointing at the gateway, authenticated with
        # the placeholder in BIGIT_AGENT_GATEWAY_TOKEN (Codex sends it as a bearer token).
        cat >"$HOME/.codex/config.toml" <<EOF
model_provider = "bigit"
check_for_update_on_startup = false

[model_providers.bigit]
name = "BGit credential gateway"
base_url = "${BIGIT_AGENT_GATEWAY_URL:?}"
env_key = "BIGIT_AGENT_GATEWAY_TOKEN"
wire_api = "responses"

[analytics]
enabled = false

[feedback]
enabled = false
EOF
    fi
    if [ "$write" = 1 ]; then
        sandbox=workspace-write
    else
        sandbox=read-only
    fi
    if [ "$kind" = chat ]; then
        # The container is the sandbox: Codex's own one would cut off the package
        # registries that the runner allows.
        codex exec \
            -c project_doc_max_bytes=0 \
            --json \
            --skip-git-repo-check \
            --sandbox danger-full-access \
            --cd /work \
            --output-last-message "$out/last-message.txt" \
            - <"$prompt" 2>"$out/cli.err" | bigit-agent-stream codex "$out"
        exit
    fi
    # As for Claude: no AGENTS.md from the work tree.
    exec codex exec \
        -c project_doc_max_bytes=0 \
        --json \
        --skip-git-repo-check \
        --sandbox "$sandbox" \
        --cd /work \
        --output-last-message "$out/last-message.txt" \
        - <"$prompt" >"$out/events.jsonl" 2>"$out/cli.err"
    ;;
*)
    echo "bigit-agent-run: unknown backend" >&2
    exit 64
    ;;
esac
