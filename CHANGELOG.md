# Changelog

Versions follow [semantic versioning](https://semver.org).

## 1.0.0

First version. Puts transactions that depend on one another in their best order for a miner, and fills a block with them from the best paid down.

- Fill a block from a list of transactions that may depend on each other, best paid first, parents before children: `fill_block`.
- Read what the block holds, pays and weighs, and whether every cluster was put in its best order: `FilledBlock`.
- Describe a cluster by a list where each transaction names its parents, `DependencyGraph::of_list`, or with positions you choose, `DependencyGraph::new`.
- Ask a cluster for the `ancestors`, `descendants` and `reduced_parents` of a transaction, and for the total of a set: `fee_and_weight_of`.
- Put one cluster in its best order, cut into chunks to take or leave whole: `linearize` gives a `ClusterLinearization`.
- Order many clusters one after the other with the same working memory: `Linearizer`.
- Choose how much work a cluster may take, `WorkCap`. Past it, a simpler order is given, and `LinearizationQuality` says so.
- Read how much work an order took, counted without a clock: `LinearizationWork`.
- Decide between transactions that are equal, by position or in an order of your own: `FallbackOrder`.
- Check an order that comes from elsewhere with `check_linearization`, and cut it into chunks with `chunk_linearization`.
- Run on any valid order the last pass that mempools run on those they keep: `post_linearize`.
- Compare what two versions of a cluster earn at every block size, before a replacement for example: `FeeRateDiagram`, `DiagramComparison`.
- Compare two fee rates exactly, without a division: `compare_fee_rates`, `compare_fee_rate_then_smaller_weight`.
- Hold the fee and the weight of a transaction, or the total of a set, checked against their bounds: `FeeAndWeight`.
- Work with sets of positions of a cluster, union, intersection, difference and the rest: `TransactionSet`, `TransactionPosition`.
- Learn which transaction makes a list impossible, a missing parent, a circle or a bad weight: `FillBlockError`, `GraphError`, `FeeRateError`.
- Find the best chunks by trying every order of a small cluster, for tests alone, with the feature `test-support`: `exhaustive::exhaustive_minimal_chunks`.
- A cluster holds 64 transactions at most: `MAX_CLUSTER_TRANSACTIONS`.
- It is not a mempool: you say what each transaction pays, what it weighs and which ones it depends on.
- Rust 1.89 or later, on Linux, macOS and Windows, without `unsafe` code.
