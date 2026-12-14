#!/bin/sh
# bigit-agent-run: runs one AI task's CLI inside the agent sandbox (docs/AI_AGENTS.md §4).
#
# The runner starts this as uid 10001 with a read-only root, no capabilities, a tmpfs
# /tmp, the work tree at /work, the prompt and task.json at /context (read-only), the
# output directory at /output and the operator's CLI login at
# /run/bigit-agent/config/<backend> (read-only). The only way out is the egress proxy in
# HTTPS_PROXY. There is no job token and there are no CI variables.
#
# The CLI's final message goes to /output; the runner validates it. Nothing the CLI
# prints is kept in the job log.
set -eu
umask 077

backend="${BIGIT_AGENT_BACKEND:?}"
write="${BIGIT_AGENT_WRITE:-0}"
turns="${BIGIT_AGENT_MAX_TURNS:-40}"
prompt=/context/prompt.md
out=/output
login="/run/bigit-agent/config/$backend"

mkdir -p "$HOME"
cd /work

case "$backend" in
claude)
    # The login is mounted read-only; the CLI keeps its session state in a copy.
    mkdir -p "$HOME/.claude"
    if [ -d "$login" ]; then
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
    exec claude -p \
        --output-format json \
        --max-turns "$turns" \
        --permission-mode "$mode" \
        --allowedTools "$tools" \
        --disallowedTools "WebFetch,WebSearch" \
        <"$prompt" >"$out/cli.json" 2>"$out/cli.err"
    ;;
codex)
    mkdir -p "$HOME/.codex"
    if [ -d "$login" ]; then
        cp -R "$login/." "$HOME/.codex/"
    fi
    if [ "$write" = 1 ]; then
        sandbox=workspace-write
    else
        sandbox=read-only
    fi
    exec codex exec \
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
