# bigit-runner images (docs/CI_SPEC.md §6, docs/DEPLOYMENT.md §7).
#   runner        the runner daemon (non-root). Production runs the binary under systemd.
#   helper        the per-job helper image (git, git-lfs, zstd, the runner binary).
#   helper-loader development only: imports the helper image into the runner's own
#                 Docker-in-Docker daemon (deploy/docker-compose.dev.yml, profile `ci`).
FROM rust:1.100-alpine@sha256:2f8c15e04967a212aa08ed42123f793030e0db65b3d5da840b54cc48ef4bd51b AS builder
WORKDIR /src
COPY . .
RUN --mount=type=cache,id=bigit-cargo-registry,sharing=locked,target=/usr/local/cargo/registry \
    --mount=type=cache,id=bigit-runner-target,sharing=locked,target=/src/target \
    cargo build --release --locked -p bigit-runner && \
    install -D -m 0755 target/release/bigit-runner /out/bigit-runner

FROM cgr.dev/chainguard/wolfi-base:latest@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b AS helper
RUN apk add --no-cache git git-lfs zstd ca-certificates && \
    git --version && git-lfs version && zstd --version
COPY --from=builder /out/bigit-runner /usr/local/bin/
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/bigit-runner"]

FROM cgr.dev/chainguard/wolfi-base:latest@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b AS runner
RUN apk add --no-cache ca-certificates && \
    addgroup -S -g 10001 bigit-runner && adduser -S -D -H -u 10001 -G bigit-runner bigit-runner && \
    install -d -m 0700 -o 10001 -g 10001 /etc/bigit-runner
COPY --from=builder /out/bigit-runner /usr/local/bin/
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/bigit-runner"]
CMD ["run"]

# The helper's root filesystem next to a Docker CLI; deploy/docker/runner-helper-load.sh
# imports it into the development runner daemon (which never pulls the helper image).
FROM docker:29-dind@sha256:ff6bd2b68a433ad63bb88db1db2087d0e6d1a5a913b3ca42dfe3cb3bd6475881 AS helper-loader
COPY --from=helper / /helper-rootfs/
RUN cd /helper-rootfs && find . -type f -exec sha256sum {} + | LC_ALL=C sort -k2 | sha256sum | cut -d' ' -f1 > /helper-rootfs.sha256
