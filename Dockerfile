FROM rust:1-slim-trixie@sha256:ad7ede69a91f2774ba938f9beeb7971568f056854f269b7be7b27cfb4d72062e AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p hazelrod

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979
# The HTTP client needs the system certificates to start.
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --no-create-home hazelrod
COPY --from=build /src/target/release/hazelrod /usr/local/bin/hazelrod
USER hazelrod
ENV HAZELROD_LISTEN=0.0.0.0:7700
EXPOSE 7700
ENTRYPOINT ["hazelrod"]
CMD ["serve"]
