"""Compares hybrid search with and without reranking, query by query.

Usage: python3 examples/esci/compare.py <queries.jsonl> <details.jsonl>...

Each details file comes from `hazelrod eval --details`, one per reranker.
"""

import json
import random
import statistics
import sys


def lines(path):
    with open(path, encoding="utf-8") as file:
        return [json.loads(line) for line in file if line.strip()]


def interval(differences, rounds=10_000):
    """95% bootstrap interval of the mean."""
    rng = random.Random(1)
    size = len(differences)
    means = sorted(
        statistics.fmean(rng.choices(differences, k=size)) for _ in range(rounds)
    )
    return means[int(rounds * 0.025)], means[int(rounds * 0.975)]


def main():
    judged = {line["query"]: line["relevant"] for line in lines(sys.argv[1])}
    for path in sys.argv[2:]:
        runs = {}
        for line in lines(path):
            runs.setdefault(line["search"], {})[line["query"]] = line
        print(path)
        for search, results in runs.items():
            if results.keys() != judged.keys():
                raise SystemExit(f"{search}: not the same queries")
            ndcg = statistics.fmean(line["ndcg"] for line in results.values())
            recall = statistics.fmean(line["recall"] for line in results.values())
            unknown = statistics.fmean(
                sum(id not in judged[query] for id in line["ids"])
                for query, line in results.items()
            )
            print(
                f"  {search:<16} nDCG {ndcg:.3f}  recall {recall:.3f}"
                f"  not judged {unknown:.1f} per query"
            )
        base, reranked = runs["hybrid"], runs["hybrid + rerank"]
        differences = [reranked[query]["ndcg"] - base[query]["ndcg"] for query in judged]
        low, high = interval(differences)
        better = sum(difference > 1e-9 for difference in differences)
        worse = sum(difference < -1e-9 for difference in differences)
        print(
            f"  rerank - hybrid: {statistics.fmean(differences):+.3f}"
            f" (95% {low:+.3f} to {high:+.3f}), {better} better, {worse} worse"
        )


if __name__ == "__main__":
    main()
