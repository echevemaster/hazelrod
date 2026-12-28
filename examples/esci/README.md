# Measuring with Amazon ESCI

A larger evaluation than the sample catalog: 300 real Spanish shopping queries
and the 8,218 products that people judged for them. The data comes from
[Amazon ESCI](https://github.com/amazon-science/esci-data) (Apache-2.0) and is
not included here.

1. Download `shopping_queries_dataset_examples.parquet` and
   `shopping_queries_dataset_products.parquet` (1.2 GB) into `data/esci`.
2. Create the files. The same seed always chooses the same queries:

   ```bash
   uv run examples/esci/prepare.py data/esci data/esci/300
   ```

3. Declare an index with `definition.json`, and import `products.jsonl` as
   described in [docs/api.md](../../docs/api.md).
4. Evaluate once for each reranker. The index does not change between them.
   `hazelrod` runs outside Compose here, so start the services as described in
   "Development" in the [README](../../README.md), which opens their ports:

   ```bash
   export HAZELROD_RERANKER_URL=http://127.0.0.1:8082
   hazelrod eval esci data/esci/300/queries.jsonl --details mmarco.jsonl
   ```

   `eval` stops if a model takes longer than `HAZELROD_MODEL_WAIT`: raise it, up
   to 120 seconds, to measure slow models.
   To measure another reranker, change `--model-id` and `--revision` of the
   `reranker` service in `compose.yml`, and raise its `mem_limit` for larger
   models. The site also shows `BAAI/bge-reranker-v2-m3`: about 30 seconds for
   each search on 2 CPUs, so its score and its 3.1 seconds were measured with
   PyTorch on the GPU of an Apple M4, not with this Compose setup.

5. Compare. The interval says whether a difference could be chance:

   ```bash
   python3 examples/esci/compare.py data/esci/300/queries.jsonl mmarco.jsonl
   ```

Exact products have grade 3, substitutes 1, and the rest 0. Products that nobody
judged for a query count as not relevant, and `compare.py` reports how many
there were. The queries come from Amazon in Spain, so they say little about
other regions.
