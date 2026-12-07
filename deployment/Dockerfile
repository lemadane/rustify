FROM rust:1.94-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock LICENSE THIRD_PARTY_NOTICES ./
COPY crates ./crates
RUN cargo build --locked --release -p rustify-web --example deployment

FROM debian:bookworm-slim
RUN groupadd --gid 10001 rustify && useradd --uid 10001 --gid 10001 --no-create-home rustify
COPY --from=build /src/target/release/examples/deployment /usr/local/bin/rustify-app
USER 10001:10001
ENV RUSTIFY_LISTEN=0.0.0.0:8080 RUSTIFY_DRAIN_DELAY_SECONDS=1
EXPOSE 8080
STOPSIGNAL SIGTERM
ENTRYPOINT ["/usr/local/bin/rustify-app"]
