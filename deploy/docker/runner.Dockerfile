FROM rust:1.100-trixie@sha256:df62ac7989cb1de3fe91497ed50fdb5148534baafcb75bdabef0a5f7b965f7a2 AS builder
WORKDIR /src
COPY . .
RUN rustup target add x86_64-unknown-linux-musl && cargo build --release --locked -p bigit-runner --target x86_64-unknown-linux-musl

FROM cgr.dev/chainguard/wolfi-base:latest@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b AS helper
RUN apk add --no-cache git git-lfs zstd ca-certificates
COPY --from=builder /src/target/x86_64-unknown-linux-musl/release/bigit-runner /usr/local/bin/
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/bigit-runner"]

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd AS runner
COPY --from=builder /src/target/x86_64-unknown-linux-musl/release/bigit-runner /usr/local/bin/
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/bigit-runner"]
