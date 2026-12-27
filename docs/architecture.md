# Architecture

Status: draft. Nothing here is implemented yet.

## Portability rules

1. The core never depends on a cloud provider SDK.
2. Every required component can be self-hosted.
3. Configuration comes from files and environment variables, not from a
   provider-specific secret or parameter store.
4. Provider integrations are optional adapters, disabled by default.

## Structure

Hexagonal: the core defines ports, and adapters implement them.

| Port | Responsibility |
|---|---|
| `DocumentSource` | Reads the documents to index |
| `Embedder` | Turns text into vectors |
| `SearchIndex` | Stores documents; runs keyword and vector queries, filters and facets |
| `Reranker` | Reorders the top candidates (optional) |

## Query flow

1. Embed the query.
2. Run the keyword and vector searches concurrently.
3. Merge both rankings with Reciprocal Rank Fusion (RRF).
4. Rerank the top candidates, when enabled.

## Index metadata

Vectors from different models are not comparable, so the index records the
model, revision, dimension, pooling and prefixes used to build it. A mismatch
with the running configuration is an error that requires a reindex.

## Open decisions

- **First `SearchIndex` adapter.** An embedded index keeps a small VPS viable
  with no extra service to run. OpenSearch scales further but needs its own
  JVM service.
- **Default models.** Candidates still have to be tested.
