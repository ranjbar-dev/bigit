FROM rust:1.100-alpine@sha256:2f8c15e04967a212aa08ed42123f793030e0db65b3d5da840b54cc48ef4bd51b AS builder
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry cargo build --release --locked -p bigit-runner

FROM cgr.dev/chainguard/wolfi-base:latest@sha256:bfabb3bc945076de490603cd5bd0592c5cc1ae32b5f98450816754a08bd0ab3b AS helper
RUN apk add --no-cache git git-lfs zstd ca-certificates
COPY --from=builder /src/target/release/bigit-runner /usr/local/bin/
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/bigit-runner"]

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd AS runner
COPY --from=builder /src/target/release/bigit-runner /usr/local/bin/
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/bigit-runner"]
