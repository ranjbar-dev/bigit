FROM rust:1.100-trixie@sha256:df62ac7989cb1de3fe91497ed50fdb5148534baafcb75bdabef0a5f7b965f7a2 AS builder
WORKDIR /src
ENV SQLX_OFFLINE=true
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p bigit-server -p bigit-worker -p bigit-admin -p bigit-registry -p bigit-hooks && \
    mkdir /out && cp target/release/bigit-server target/release/bigit-worker target/release/bigit-admin target/release/bigit-registry target/release/bigit-hooks /out/

FROM cgr.dev/chainguard/wolfi-base:latest@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b
RUN apk add --no-cache gpg ca-certificates
COPY --from=builder /out/ /usr/local/bin/
RUN ln -s bigit-admin /usr/local/bin/bigit
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/bigit-server"]
