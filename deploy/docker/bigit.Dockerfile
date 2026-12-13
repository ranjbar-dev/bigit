FROM rust:1.100-trixie@sha256:df62ac7989cb1de3fe91497ed50fdb5148534baafcb75bdabef0a5f7b965f7a2 AS builder
WORKDIR /src
ENV SQLX_OFFLINE=true
COPY . .
RUN cargo build --release --locked -p bigit-server -p bigit-worker -p bigit-admin -p bigit-registry -p bigit-hooks

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
COPY --from=builder /src/target/release/bigit-server /src/target/release/bigit-worker /src/target/release/bigit-admin /src/target/release/bigit-registry /src/target/release/bigit-hooks /usr/local/bin/
USER 10001:10001
ENTRYPOINT ["/usr/local/bin/bigit-server"]
