#!/bin/sh
# Development runner entrypoint (deploy/docker-compose.dev.yml, profile `ci`). Registers the
# runners once with the instance registration token that `runner-token` minted, then runs
# them. Idempotent: an existing registration is reused while the server accepts its token;
# when the server rejects it (for example after the database was recreated) the runners
# register again. Tokens stay in files (mode 0600) and never appear in argv or the logs.
#
# Two runner entries share the Docker-in-Docker daemon and the `concurrent` limit:
# - `dev` (tags `docker,linux`): job scripts run as the unprivileged default user (1000:1000).
# - `kaniko` (tag `kaniko`): job scripts run as the image's own user (root for Kaniko), which
#   image builds with Kaniko need. Only jobs tagged `kaniko` run there.
set -eu
config=/etc/bigit-runner/config.toml
name=dev
builder=kaniko
gateway=https://bigit.ci.internal
gateway_ip=${BIGIT_RUNNER_GATEWAY_IP:?}

register() {
	bigit-runner register \
		--url "$gateway" \
		--tls-ca-file /trust/ca.pem \
		--registration-token-file /registration/token \
		--executor docker \
		--docker-host unix:///run/bigit-dind/docker.sock \
		--docker-image alpine:3.21 \
		--helper-image bigit-runner-helper:dev \
		--helper-server-url "$gateway" \
		--extra-hosts "bigit.ci.internal:$gateway_ip" \
		"$@"
}

# The `kaniko` entry, unless it is configured already: registered like `dev`, then its
# `[runners.docker] user` (the only `user` line in its section) set to `image`.
ensure_builder() {
	grep -q "^name = \"$builder\"\$" "$config" && return 0
	register --name "$builder" \
		--description "BiGit development runner for image builds (Kaniko, image user)" \
		--tags kaniko
	tmp=$(mktemp /etc/bigit-runner/config.XXXXXX)
	awk -v entry="$builder" '
		/^\[\[runners\]\]$/ { current = "" }
		$0 == "name = \"" entry "\"" { current = entry }
		current == entry && $0 == "user = \"1000:1000\"" { $0 = "user = \"image\"" }
		{ print }
	' "$config" >"$tmp"
	grep -q '^user = "image"$' "$tmp" || {
		rm -f "$tmp"
		echo "could not set the user of the $builder runner" >&2
		exit 1
	}
	chmod 0600 "$tmp"
	mv "$tmp" "$config"
}

# Removes the `kaniko` entry (and its token) from the configuration.
drop_builder() {
	tmp=$(mktemp /etc/bigit-runner/config.XXXXXX)
	awk -v entry="$builder" '
		function flush() { if (!drop) printf "%s", section; section = ""; drop = 0 }
		/^\[\[runners\]\]$/ { flush(); inside = 1 }
		inside { section = section $0 "\n"; if ($0 == "name = \"" entry "\"") drop = 1; next }
		{ print }
		END { flush() }
	' "$config" >"$tmp"
	chmod 0600 "$tmp"
	mv "$tmp" "$config"
	rm -f "/etc/bigit-runner/$builder.token"
}

if [ -f "$config" ]; then
	for _ in 1 2 3 4 5 6 7 8 9 10; do
		if out=$(bigit-runner verify --name "$name" 2>&1); then
			if grep -q "^name = \"$builder\"\$" "$config"; then
				case $(bigit-runner verify --name "$builder" 2>&1 || true) in
				*"server answered 403"*)
					echo "the server no longer knows the $builder runner; registering it again" >&2
					drop_builder
					;;
				esac
			fi
			ensure_builder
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
	rm -f "$config" "/etc/bigit-runner/$name.token" "/etc/bigit-runner/$builder.token"
fi

register --name "$name" \
	--description "BiGit development runner (Docker-in-Docker)" \
	--tags docker,linux \
	--concurrent 2
ensure_builder
exec bigit-runner run
