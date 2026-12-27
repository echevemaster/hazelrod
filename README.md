# Hazelrod

Self-hosted hybrid search (keyword + semantic) in Rust, using open models from
Hugging Face.

A hazel rod is the forked branch dowsers use to look for water.

> **Status:** design stage. There is no runnable code yet.

## Goals

- **Runs anywhere.** Any cloud, a plain VPS or a laptop. No managed cloud
  service is ever required.
- **Domain agnostic.** Catalogs are described in configuration, not in code.
- **Open models.** Embedding and reranking models are replaceable.
- **Measurable.** Search quality is evaluated with nDCG and recall.

## Planned for v0.1

- Index documents from JSONL
- Hybrid search with filters and facets
- Optional reranking
- HTTP API
- Docker Compose deployment
- Evaluation command

Out of scope for v0.1: admin UI, multi-tenancy, LLM-based classification.

See [docs/architecture.md](docs/architecture.md) for the design.

## License

[Apache-2.0](LICENSE)
