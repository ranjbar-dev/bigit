#!/bin/sh
# Development runner entrypoint (deploy/docker-compose.dev.yml, profile `ci`). Registers the
# runner once with the instance registration token that `runner-token` minted, then runs it.
# Idempotent: an existing registration is reused while the server accepts its token; when
# the server rejects it (for example after the database was recreated) the runner registers
# again. Tokens stay in files (mode 0600) and never appear in argv or the logs.
set -eu
config=/etc/bigit-runner/config.toml
name=dev
gateway=https://bigit.ci.internal
gateway_ip=${BIGIT_RUNNER_GATEWAY_IP:?}

if [ -f "$config" ]; then
	for _ in 1 2 3 4 5 6 7 8 9 10; do
		if out=$(bigit-runner verify --name "$name" 2>&1); then
			exec bigit-runner run
		fi
		case $out in
		*"server answered 403"*) break ;;
		esac
		echo "waiting for BiGit: $out" >&2
		sleep 3
	done
	case ${out:-} in
	*"server answered 403"*) echo "the server no longer knows this runner; registering again" >&2 ;;
	*) exit 1 ;;
	esac
	rm -f "$config" "/etc/bigit-runner/$name.token"
fi

bigit-runner register \
	--url "$gateway" \
	--tls-ca-file /trust/ca.pem \
	--registration-token-file /registration/token \
	--name "$name" \
	--description "BiGit development runner (Docker-in-Docker)" \
	--executor docker \
	--tags docker,linux \
	--concurrent 2 \
	--docker-host unix:///run/bigit-dind/docker.sock \
	--docker-image alpine:3.21 \
	--helper-image bigit-runner-helper:dev \
	--helper-server-url "$gateway" \
	--extra-hosts "bigit.ci.internal:$gateway_ip"
exec bigit-runner run
