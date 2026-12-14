#!/bin/sh
# shellcheck shell=busybox
# Development only (deploy/docker-compose.dev.yml, profile `ci`): imports the runner helper
# image into the runner's own Docker daemon (Docker-in-Docker). The runner uses it with pull
# policy `never`, so the helper is never fetched from a registry. Idempotent: the image is
# re-imported only when the helper's files changed.
set -eu
set -o pipefail # BusyBox ash (the docker:dind image)
image=${HELPER_IMAGE:-bigit-runner-helper:dev}
label=net.nshub.bigit.helper.sha256
want=$(cat /helper-rootfs.sha256)
for _ in $(seq 1 60); do
	docker info >/dev/null 2>&1 && break
	sleep 1
done
have=$(docker image inspect --format "{{ index .Config.Labels \"$label\" }}" "$image" 2>/dev/null || true)
if [ "$have" = "$want" ]; then
	echo "$image is current"
	exit 0
fi
tar -C /helper-rootfs -cf - . | docker image import \
	--change 'ENV PATH=/usr/local/sbin:/usr/local/bin:/usr/bin:/usr/sbin:/sbin:/bin' \
	--change 'ENV SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt' \
	--change 'USER 10001:10001' \
	--change 'ENTRYPOINT ["/usr/local/bin/bigit-runner"]' \
	--change "LABEL $label=$want" \
	- "$image" >/dev/null
# Drop superseded helper images (untagged by the import above).
docker image prune --force --filter "label=$label" >/dev/null
echo "imported $image"
