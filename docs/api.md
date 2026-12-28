# API

Send the key as `Authorization: Bearer <key>`. Errors are JSON:
`{"error": "...", "details": ["..."]}`, with `details` only for invalid
documents.

Without keys, the server only listens on localhost and only accepts requests
addressed to `localhost` or a loopback address such as `127.0.0.1`; others fail
with `403`. This stops web pages open on the same machine from reaching it.

There are two keys, of at least 16 characters each and without accents or other
special letters:

- `HAZELROD_API_KEY` allows everything.
- `HAZELROD_SEARCH_KEY`, optional, only allows searching. Other operations
  fail with `403`. Give this one to applications that only search.

Searches return whole documents, including the fields you did not declare. Do
not index data that whoever has the search key should not see.

The log records index creations and deletions, writes, and requests with a wrong
or insufficient key (one every 10 seconds at most, with a count of the others), never the key
itself.

Searches and index definitions can take up to 64 KB.

| Request | What it does |
|---|---|
| `GET /health` | Tells that the process is running; needs no key |
| `GET /indexes` | Lists the indexes and how they were built |
| `PUT /indexes/{name}` | Declares an index |
| `DELETE /indexes/{name}` | Deletes an index and its documents |
| `POST /indexes/{name}/documents` | Adds or replaces documents by id |
| `POST /indexes/{name}/search` | Searches |

## Declaring an index

The definition says where each piece of data lives in your documents. For
documents like this one:

```json
{
  "sku": "P-001",
  "info": {
    "name": "Estufa eléctrica halógena",
    "description": "Calefacción rápida para ambientes medianos"
  },
  "brand": { "name": "Nordika" },
  "categories": ["Climatización"],
  "variants": [{ "price": 45900 }, { "price": 50490 }],
  "in_stock": true
}
```

the definition is ([examples/definition.json](../examples/definition.json)):

```json
{
  "id_path": "sku",
  "language": "spanish",
  "fields": [
    { "name": "title", "path": "info.name", "type": "text", "boost": 3, "embed": true },
    { "name": "description", "path": "info.description", "type": "text", "embed": true },
    { "name": "brand", "path": "brand.name", "type": "text", "facet": true, "embed": true },
    { "name": "category", "path": "categories", "type": "keyword", "facet": true },
    { "name": "price", "path": "variants.price", "type": "number" },
    { "name": "in_stock", "type": "boolean", "facet": true }
  ]
}
```

If your documents have another shape, change the paths, not the documents.

- `id_path`: where the unique id lives, a string or an integer. Default: `id`.
- `language`: `spanish`, `english`, `portuguese`, `french`, `german`, `italian`
  or `none` (default). Used for word endings and stop words.
- `fields`:
  - `name`: used in filters and facets; lowercase letters, digits and `_`.
  - `path`: keys separated by dots. Lists are walked automatically, so
    `variants.price` finds the price of every variant. Default: the name. Keys
    that contain a dot cannot be reached.
  - `type`: `text`, `keyword`, `number` or `boolean`. Only `text` is searched by
    keywords. Every type can be used in filters, which compare whole values.
  - `boost`: weight in keyword search, 1 to 100. Default: 1. Only the
    proportion between fields matters.
  - `embed`: include it in the text used for semantic search. Default: `false`.
  - `facet`: count its values in each response. Not available for numbers.

Semantic search uses one vector per document, made from the values of its `embed`
fields in the order they are declared. For the document above, the text is:

```text
Estufa eléctrica halógena
Calefacción rápida para ambientes medianos
Nordika
```

Choose fields that describe what the document is, such as names, descriptions,
categories or materials. Prices, stock and codes add no meaning: use filters.

At least one `text` field and one field with `embed` are required. Anything
else in your documents is stored and returned, but not searched.

Declaring the same index again keeps its documents. If a deletion fails, send it
again: some or all documents may still be there. Declaring the index instead
makes it usable again with whatever was left. To change the definition or the
embedding model, delete the index and send the documents again.

## Sending documents

The body is one document or a list of up to 1000, and at most 16 MB. Requests
with more, or with an excessive number of values, fail with `413`. The values of
the declared fields can add up to 32 MB, counting a text once for each field
that takes it. If any document is invalid,
none is written, and the response lists each problem. Each document can take up
to 256 KB as JSON, because a search holds many of them at once. A search over
documents of that size can need 200 MB: if yours are close to it, lower
`HAZELROD_CANDIDATES` or give Hazelrod more memory. The request returns once
the documents can be searched; embedding is the slow part, so send batches of a
few hundred.

If a service fails during a large write (`502`), some documents may already be
stored. Send the whole request again: documents with the same id are replaced.

If the index is deleted and declared again during a write, the write fails with
`409` and nothing is stored: send it again.

Two writes are processed at once and the others wait. One that waits for more
than a minute fails with `503`: send it again later. An upload that takes more
than 30 seconds fails with `408`.

For large files, with one document per line, use the import command:

```bash
docker compose run --rm -v "$PWD:/data:ro" hazelrod import shop /data/products.jsonl
```

Do not delete and declare the index again while the command runs: it notices
before each batch, but a batch that is already being stored could end up in the
new index.

## Searching

```json
{
  "query": "estufa",
  "mode": "hybrid",
  "filters": {
    "brand": ["Nordika", "Brisal"],
    "price": { "gte": 10000, "lte": 70000 }
  },
  "rerank": false,
  "correct": true,
  "from": 0,
  "size": 10
}
```

- `query`: up to 1000 characters.
- `mode`: `hybrid` (default), `keyword` or `semantic`.
- `filters`: a list matches any of its values; `gte` and `lte` limit numbers.
  Filters on different fields must all match. A document with several values
  matches when any of them does.
- `rerank`: needs a reranker. It is slower and does not always improve results:
  measure it with `hazelrod eval` first. Its `--details <file>` option also
  writes the result of each query, to compare two runs.

- `correct`: fix words with typing mistakes and complete an unfinished last
  word. Default: `true`. See below.

`candidates` in the response is how many results were considered, not how many
documents match. Facets are counted over those candidates, with up to
10,000 different values each, and `from + size`
cannot go beyond them (100 for each search by default).

If a model server fails, or takes longer than `HAZELROD_MODEL_WAIT` (5 seconds
by default), the search goes on without it and the response says
`"partial": true`:

- Without the embedder, `hybrid` returns keyword results only. `semantic` has
  nothing to fall back on and fails with `502`.
- Without the reranker, results keep their merged order and `reranked` is
  `false`.

An embedder that answers with a different model than the one used to build the
index is always an error (`409`).

### Typing mistakes

Not available in version 0.1. When no document has a word, the search uses the
most similar word that some document has, and `corrections` says so:

```json
{ "corrections": [{ "from": "fubda", "to": "funda" }, { "from": "auric", "to": "auric*" }] }
```

- Words from 4 letters may have one mistake, and from 8 letters two. A letter
  missing, added, changed or swapped with the next one is a mistake.
- If the last word is the beginning of others, from 3 characters, all of those
  match. `to` then ends in `*`.
- Words that some document has, and codes with digits, are never replaced. At
  most 8 words change in each search.
- The corrected words are also given to the models.

A correct word that your catalog does not have can be replaced with one that
means something else. Show the corrections to the person who searches, and send
`"correct": false` to search for the exact words.

Indexes created with version 0.1 keep working without corrections. To have them,
delete the index, declare it and send the documents again.

## Settings

Run `hazelrod --help` and `hazelrod serve --help`. Every setting is also an
environment variable. To use another embedding model, change it in
`compose.yml` and set `HAZELROD_QUERY_PREFIX` and `HAZELROD_PASSAGE_PREFIX` to
the text that model expects.

Run a single `hazelrod serve` per Manticore: index definitions are kept in
memory.
