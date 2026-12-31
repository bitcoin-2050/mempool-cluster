// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Seeded cluster generators shared by the integration tests: no clock, no randomness
//! from the system, the same graphs on every run.

#![allow(
    dead_code,
    reason = "each integration test binary uses a different part of the support module"
)]
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "test support, outside the reach of clippy's test exemptions: a failure here is the failure of the test that called it, as in a #[test] function"
)]

pub(crate) mod cluster_files;
pub(crate) mod pairwise_rules;
pub(crate) mod reference_records;

use bitcoin2050_mempool_cluster::{ClusterTransaction, DependencyGraph};
use bitcoin2050_mempool_cluster::{TransactionPosition, TransactionSet};

mod generated_clusters;

pub(crate) use generated_clusters::{ClusterShape, SeededGenerator};

/// A random acyclic cluster of the given shape, at shuffled positions (holes included).
pub(crate) fn random_cluster(
    generator: &mut SeededGenerator,
    shape: ClusterShape,
) -> DependencyGraph {
    generated_clusters::random_cluster(generator, shape).unwrap()
}

/// A random topological order of `graph`.
pub(crate) fn random_topological_order(
    generator: &mut SeededGenerator,
    graph: &DependencyGraph,
) -> Vec<TransactionPosition> {
    let mut order = Vec::with_capacity(graph.transaction_count());
    let mut placed = TransactionSet::EMPTY;
    while order.len() < graph.transaction_count() {
        let ready: Vec<TransactionPosition> = graph
            .positions()
            .difference(placed)
            .iter()
            .filter(|position| {
                graph
                    .ancestors(*position)
                    .difference(TransactionSet::singleton(*position))
                    .is_subset_of(placed)
            })
            .collect();
        let pick =
            usize::try_from(generator.next_u64() % u64::try_from(ready.len()).unwrap()).unwrap();
        let chosen = ready[pick];
        order.push(chosen);
        placed.insert(chosen);
    }
    order
}

/// The same cluster with its positions renamed by `renaming` (old index to new position).
pub(crate) fn relabel(
    graph: &DependencyGraph,
    renaming: &[TransactionPosition],
) -> DependencyGraph {
    let rename = |position: TransactionPosition| renaming[position.index()];
    let transactions: Vec<ClusterTransaction> = graph
        .transactions()
        .into_iter()
        .map(|transaction| ClusterTransaction {
            position: rename(transaction.position),
            fee_and_weight: transaction.fee_and_weight,
            parents: transaction.parents.iter().map(rename).collect(),
        })
        .collect();
    DependencyGraph::new(&transactions).unwrap()
}
