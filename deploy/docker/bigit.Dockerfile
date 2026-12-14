FROM rust:1.100-trixie@sha256:df62ac7989cb1de3fe91497ed50fdb5148534baafcb75bdabef0a5f7b965f7a2 AS toolchain
# Trivy client for image scanning (REGISTRY.md "Scanning"); same pinned image as the
# trivy server service.
FROM aquasec/trivy:latest@sha256:6c905f47039ccead7e05e9c452b9a880e02d5a410d7eb6b70fa71fd9f7f54a36 AS trivy

FROM toolchain AS builder
WORKDIR /src
ENV SQLX_OFFLINE=true
COPY . .
RUN --mount=type=cache,id=bigit-cargo-registry,sharing=locked,target=/usr/local/cargo/registry \
    --mount=type=cache,id=bigit-target,sharing=locked,target=/src/target \
    cargo build --release --locked -p bigit-server -p bigit-worker -p bigit-admin -p bigit-hooks && \
    mkdir /out && cp target/release/bigit-server target/release/bigit-worker target/release/bigit-admin target/release/bigit-hooks /out/

FROM cgr.dev/chainguard/wolfi-base:latest@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b AS runtime
RUN apk add --no-cache ca-certificates git git-lfs openssh-keygen && \
    git --version && git-lfs version && command -v ssh-keygen
RUN addgroup -S -g 10001 bigit && adduser -S -D -H -u 10001 -G bigit bigit && \
    mkdir -p /data/repos /data/storage /ssh && chown 10001:10001 /data/repos /data/storage /ssh && chmod 0700 /data/repos /data/storage /ssh
USER 10001:10001

FROM runtime
COPY --from=builder /out/ /usr/local/bin/
COPY --from=trivy /usr/local/bin/trivy /usr/local/bin/trivy
USER 0
RUN ln -s bigit-admin /usr/local/bin/bigit && chmod 0755 /usr/local/bin/bigit-hooks
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/bigit-server"]
