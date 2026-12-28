# Hazelrod

[![CI](https://github.com/echevemaster/hazelrod/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/echevemaster/hazelrod/actions/workflows/ci.yml)
[![CodeRabbit reviews](https://img.shields.io/coderabbit/prs/github/echevemaster/hazelrod)](https://coderabbit.ai)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue)](LICENSE)
[![Rust 1.88 or newer](https://img.shields.io/badge/rust-1.88%2B-orange?logo=rust)](Cargo.toml)

Self-hosted hybrid search, by keywords and by meaning, for any JSON catalog.
Written in Rust, with open models from Hugging Face.

[![Results by keywords and by meaning join in one list, like a forked branch](site/social.png)](https://echevemaster.github.io/hazelrod/)

**[See how the results are merged](https://echevemaster.github.io/hazelrod/)**, with recorded searches and measurements.

A hazel rod is the forked branch dowsers use to look for water.

> **Status:** early development (v0.1). The API may change.

- **Runs anywhere.** Any cloud, a VPS or a laptop with Docker. No managed cloud
  service is required.
- **Takes your JSON as it is.** Declare where the searchable data lives, even
  nested or in lists. Searches return your original documents.
- **Hybrid.** Keyword and semantic results are merged; reranking is optional.
- **Measurable.** `hazelrod eval` compares search modes with your own queries.

## Quick start

The default setup is sized for a server with 2 vCPU and 8 GB of memory.

```bash
git clone https://github.com/echevemaster/hazelrod.git && cd hazelrod &&
(umask 077; echo "HAZELROD_API_KEY=$(openssl rand -hex 32)" > .env) &&
case $(uname -m) in arm64|aarch64)
  echo "TEI_TAG=cpu-arm64-1.9@sha256:798cd7615e060a72ccbdf19aa0ada52289c6a0147490195bafaece6ce04d70f1" >> .env ;;
esac &&
docker compose up -d
```

Your API key is saved in `.env`, where Compose reads it on every start. Keep that
file private, and load it in your terminal for the next steps with `. ./.env`.

The first start downloads the embedding model (about 1.1 GB). Until it is
loaded, requests that need it fail with `embedder failed`; follow the progress
with `docker compose logs -f embedder`.

**1. Declare the structure of your documents**

```bash
curl -X PUT http://127.0.0.1:7700/indexes/shop \
  -H "Authorization: Bearer $HAZELROD_API_KEY" \
  -H "Content-Type: application/json" \
  --data @examples/definition.json
```

**2. Send documents**, one or a list, in the shape you already have:

```bash
curl -X POST http://127.0.0.1:7700/indexes/shop/documents \
  -H "Authorization: Bearer $HAZELROD_API_KEY" \
  -H "Content-Type: application/json" \
  --data '[{"sku": "P-1", "info": {"name": "Estufa eléctrica"},
            "brand": {"name": "Nordika"}, "variants": [{"price": 45900}]}]'
```

**3. Search**

```bash
curl -X POST http://127.0.0.1:7700/indexes/shop/search \
  -H "Authorization: Bearer $HAZELROD_API_KEY" \
  -H "Content-Type: application/json" \
  --data '{"query": "algo para calentar el departamento",
           "filters": {"price": {"lte": 70000}}, "size": 5}'
```

See [docs/api.md](docs/api.md) for every option and
[docs/architecture.md](docs/architecture.md) for the design.

## Limitations

- It runs on one machine: there is no cluster mode.
- Version 0.1 does not match unfinished or misspelled words. The next version
  does: see [Typing mistakes](docs/api.md#typing-mistakes).
- Search by meaning always returns the closest documents, even when none is a
  good match.
- Reranking improves results but is slow without a GPU, so it is off by default.

## Before exposing it

Only the API is published, on localhost. Put a reverse proxy with TLS in front,
and keep the API key on your server: whoever has it can also write and delete.
For applications that only search, set `HAZELROD_SEARCH_KEY` and use that key.

## Development

```bash
cargo test --workspace                 # no services needed
export HAZELROD_API_KEY=dev            # Compose requires a value
docker compose -f compose.yml -f compose.dev.yml --profile rerank \
  up -d manticore embedder reranker
cargo test --workspace -- --ignored    # against the real services
cargo clippy --workspace --all-targets -- -D warnings
```

CI runs the tests that need Manticore, but not those that need the models.

`compose.yml` runs the published image. To run your changes instead:

```bash
docker compose -f compose.yml -f compose.dev.yml up -d --build
```

### Site

`site` is a static page without dependencies. Preview it with
`python3 -m http.server -d site`; merging to `main` publishes it.

### Releasing

1. In a pull request, change `version` in `Cargo.toml` and run `cargo check` to
   update `Cargo.lock`.
2. Once merged, tag that commit of `main` with the same version:

   ```bash
   git switch main && git pull
   git tag v0.2.0 && git push origin v0.2.0
   ```

GitHub runs the checks, publishes the image for x86 and ARM in
`ghcr.io/echevemaster/hazelrod`, and creates the release. Only then, update the
image in `compose.yml`, so that it never points to one that does not exist.
Change its tag and digest together: Docker uses the digest and ignores the tag.
Dependabot proposes that change every week.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Report security problems in private, as
described in [SECURITY.md](SECURITY.md).

## License

[Apache-2.0](LICENSE). Manticore Search, which Hazelrod uses as a separate
service, is licensed under GPL-3.0.
