# Architecture

## Portability rules

1. The core never depends on a cloud provider SDK.
2. Every required component can be self-hosted.
3. Configuration comes from arguments and environment variables, not from a
   provider-specific store.
4. Provider integrations are optional adapters.

## Structure

Hexagonal: `crates/core` defines ports, and adapters implement them.

| Crate | Responsibility |
|---|---|
| `core` | Index definitions, extraction from JSON, search, ranking, metrics |
| `manticore` | `SearchIndex` on Manticore Search |
| `tei` | `Embedder` and `Reranker` on Text Embeddings Inference |
| `hazelrod` | HTTP API and commands |

## Query flow

1. Embed the query and search by meaning, while searching by keywords.
2. Merge both rankings with Reciprocal Rank Fusion (RRF).
3. Rerank the first candidates, when asked.
4. Count facets over the candidates and return one page.

## Decisions

- **Manticore Search first.** With 20,000 documents and 768 dimensions it used
  211 MB, against 1 GB for OpenSearch with a minimal heap. An adapter for
  OpenSearch would suit deployments that need several nodes.
- **`multilingual-e5-base` by default.** On a small CPU it was as accurate as
  newer models of its size in a small Spanish sample, and much faster.
- **Vectors are tied to their model.** Each index records model, revision,
  dimension, pooling and prefixes. The running model is compared after every
  embedding, and a difference is an error instead of a silent mix.
- **Facets come from the candidates.** Semantic search has no natural cut-off,
  so there is no exact set of matches to count.
