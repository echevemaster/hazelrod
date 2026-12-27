# /// script
# requires-python = ">=3.10,<3.14"
# dependencies = ["pyarrow==21.0.0"]
# ///
"""Turns the Spanish part of Amazon ESCI into files for `hazelrod eval`.

Usage: uv run examples/esci/prepare.py <folder with the parquet files> <output folder>

The dataset (Apache-2.0) is at https://github.com/amazon-science/esci-data
"""

import argparse
import html
import json
import random
import re
from collections import defaultdict
from pathlib import Path

import pyarrow.parquet as pq

# Complement and Irrelevant are written too, so that a result nobody judged
# can be told apart from a bad one.
GRADES = {"E": 3, "S": 1, "C": 0, "I": 0}


def clean(*texts, limit):
    text = " ".join(text for text in texts if text)
    text = re.sub(r"<[^>]*>", " ", html.unescape(text))
    text = " ".join(text.split())
    if len(text) <= limit:
        return text
    return text[:limit].rsplit(" ", 1)[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--queries", type=int, default=300)
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--description-limit", type=int, default=500)
    args = parser.parse_args()

    examples = pq.read_table(
        args.source / "shopping_queries_dataset_examples.parquet",
        columns=["query", "product_id", "esci_label"],
        filters=[
            ("product_locale", "=", "es"),
            ("small_version", "=", 1),
            ("split", "=", "test"),
        ],
    )
    judged = defaultdict(dict)
    for row in examples.to_pylist():
        judged[row["query"]][row["product_id"]] = GRADES[row["esci_label"]]
    # Without any good answer, every search would score zero.
    useful = sorted(query for query, grades in judged.items() if any(grades.values()))
    chosen = random.Random(args.seed).sample(useful, args.queries)

    wanted = {product for query in chosen for product in judged[query]}
    products = pq.read_table(
        args.source / "shopping_queries_dataset_products.parquet",
        columns=[
            "product_id",
            "product_title",
            "product_description",
            "product_bullet_point",
            "product_brand",
        ],
        filters=[("product_locale", "=", "es"), ("product_id", "in", wanted)],
    ).to_pylist()
    missing = wanted - {product["product_id"] for product in products}
    if missing:
        raise SystemExit(f"{len(missing)} judged products are not in the dataset")

    args.output.mkdir(parents=True, exist_ok=True)
    with open(args.output / "products.jsonl", "w", encoding="utf-8") as file:
        for product in sorted(products, key=lambda product: product["product_id"]):
            document = {
                "id": product["product_id"],
                "title": clean(product["product_title"], limit=300),
                "description": clean(
                    product["product_bullet_point"],
                    product["product_description"],
                    limit=args.description_limit,
                ),
                "brand": clean(product["product_brand"], limit=100),
            }
            file.write(json.dumps(document, ensure_ascii=False) + "\n")
    with open(args.output / "queries.jsonl", "w", encoding="utf-8") as file:
        for query in chosen:
            line = {"query": query, "relevant": judged[query]}
            file.write(json.dumps(line, ensure_ascii=False) + "\n")
    print(f"{len(chosen)} of {len(useful)} queries, {len(products)} products")


if __name__ == "__main__":
    main()
