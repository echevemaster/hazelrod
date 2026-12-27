FROM rust:1-slim-trixie AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p hazelrod

FROM debian:trixie-slim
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
