// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! A reference for tests and fuzzing: the minimal chunks of an optimal linearization,
//! found by trying every ancestor-closed subset. Exponential: small clusters only.
//!
//! At each step, among the subsets of what remains that are closed under ancestors, it
//! takes one of the highest fee rate with the fewest transactions. Fewest transactions
//! means no smaller closed subset of the same rate exists inside it, which is what makes a
//! chunk minimal; the optimal diagram is the sequence of these rates.

use std::cmp::Ordering;
use std::fmt;

use crate::chunking::Chunk;
use crate::fee_rate::compare_fee_rates;
use crate::graph::DependencyGraph;
use crate::transaction_set::TransactionSet;

/// Most transactions the reference accepts: it visits up to `2^n` subsets per chunk.
pub const EXHAUSTIVE_TRANSACTION_LIMIT: usize = 16;

/// Why the reference declines a cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExhaustiveError {
    /// The cluster has more than [`EXHAUSTIVE_TRANSACTION_LIMIT`] transactions.
    TooManyTransactions {
        /// How many it has.
        transaction_count: usize,
    },
}

impl fmt::Display for ExhaustiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooManyTransactions { transaction_count } => write!(
                formatter,
                "{transaction_count} transactions exceed the exhaustive limit of {EXHAUSTIVE_TRANSACTION_LIMIT}"
            ),
        }
    }
}

impl std::error::Error for ExhaustiveError {}

/// The minimal chunks of an optimal linearization of `graph`, the first mined first.
///
/// # Errors
///
/// [`ExhaustiveError::TooManyTransactions`] above [`EXHAUSTIVE_TRANSACTION_LIMIT`].
pub fn exhaustive_minimal_chunks(graph: &DependencyGraph) -> Result<Vec<Chunk>, ExhaustiveError> {
    let transaction_count = graph.transaction_count();
    if transaction_count > EXHAUSTIVE_TRANSACTION_LIMIT {
        return Err(ExhaustiveError::TooManyTransactions { transaction_count });
    }
    let mut chunks = Vec::with_capacity(transaction_count);
    let mut remaining = graph.positions();
    while !remaining.is_empty() {
        let best = best_closed_subset(graph, remaining);
        chunks.push(best);
        remaining = remaining.difference(best.transactions);
    }
    Ok(chunks)
}

/// Among the non-empty subsets of `remaining` closed under ancestors within it, one of the
/// highest fee rate, and among those one with the fewest transactions.
fn best_closed_subset(graph: &DependencyGraph, remaining: TransactionSet) -> Chunk {
    let mut best: Option<Chunk> = None;
    for subset in non_empty_subsets(remaining) {
        if !is_closed_within(graph, subset, remaining) {
            continue;
        }
        let candidate = Chunk {
            transactions: subset,
            fee_and_weight: graph.fee_and_weight_of(subset),
        };
        best = Some(match best {
            None => candidate,
            Some(current) => better_candidate(current, candidate),
        });
    }
    best.unwrap_or(Chunk {
        transactions: remaining,
        fee_and_weight: graph.fee_and_weight_of(remaining),
    })
}

/// Higher fee rate wins; at equal rate, fewer transactions win; otherwise the current one.
fn better_candidate(current: Chunk, candidate: Chunk) -> Chunk {
    match compare_fee_rates(candidate.fee_and_weight, current.fee_and_weight) {
        Ordering::Greater => candidate,
        Ordering::Less => current,
        Ordering::Equal => {
            if candidate.transactions.count() < current.transactions.count() {
                return candidate;
            }
            current
        }
    }
}

/// Whether every ancestor, within `remaining`, of a transaction of `subset` is in `subset`.
fn is_closed_within(
    graph: &DependencyGraph,
    subset: TransactionSet,
    remaining: TransactionSet,
) -> bool {
    let needed = graph.ancestors_of(subset).intersection(remaining);
    needed.is_subset_of(subset)
}

/// Every non-empty subset of `set`.
fn non_empty_subsets(set: TransactionSet) -> Vec<TransactionSet> {
    let members: Vec<_> = set.iter().collect();
    let subset_count = 1_usize << members.len();
    let mut subsets = Vec::with_capacity(subset_count.saturating_sub(1));
    for selection in 1..subset_count {
        let mut subset = TransactionSet::EMPTY;
        for (bit, member) in members.iter().enumerate() {
            if selection & (1 << bit) != 0 {
                subset.insert(*member);
            }
        }
        subsets.push(subset);
    }
    subsets
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fee_rate::FeeAndWeight;
    use crate::graph::ClusterTransaction;
    use crate::test_graphs::{graph, position, set};

    fn chain(length: usize) -> DependencyGraph {
        let listed: Vec<ClusterTransaction> = (0..length)
            .map(|index| ClusterTransaction {
                position: position(index),
                fee_and_weight: FeeAndWeight::transaction(1, 1).unwrap(),
                parents: index.checked_sub(1).map(position).into_iter().collect(),
            })
            .collect();
        DependencyGraph::new(&listed).unwrap()
    }

    /// The transactions of each chunk, the first mined first.
    fn chunk_order(cluster: &DependencyGraph) -> Vec<TransactionSet> {
        let chunks = exhaustive_minimal_chunks(cluster).unwrap();
        chunks.iter().map(|chunk| chunk.transactions).collect()
    }

    #[test]
    fn passing_equal_rate_chain_splits_into_single_transactions() {
        let chunks = exhaustive_minimal_chunks(&chain(4)).unwrap();
        assert_eq!(chunks.len(), 4);
        assert_eq!(
            chunks[0].transactions,
            TransactionSet::singleton(position(0))
        );
    }

    #[test]
    fn breaking_cluster_above_the_limit_is_declined() {
        let too_long = chain(EXHAUSTIVE_TRANSACTION_LIMIT + 1);
        assert_eq!(
            exhaustive_minimal_chunks(&too_long),
            Err(ExhaustiveError::TooManyTransactions {
                transaction_count: EXHAUSTIVE_TRANSACTION_LIMIT + 1
            })
        );
    }

    #[test]
    fn passing_cluster_at_the_limit_is_accepted() {
        let longest = chain(EXHAUSTIVE_TRANSACTION_LIMIT);
        let chunks = exhaustive_minimal_chunks(&longest).unwrap();
        assert_eq!(chunks.len(), EXHAUSTIVE_TRANSACTION_LIMIT);
    }

    #[test]
    fn derived_equal_rates_put_the_fewest_transactions_first() {
        // {0, 1} and {2} both pay 1 per unit, and {0, 1} is visited first.
        let cluster = graph(&[(0, 0, 1, &[]), (1, 2, 1, &[0]), (2, 1, 1, &[])]);
        assert_eq!(chunk_order(&cluster), vec![set(&[2]), set(&[0, 1])]);
    }

    #[test]
    fn neutral_equal_rates_and_counts_keep_the_order_of_the_positions() {
        let cluster = graph(&[(0, 1, 1, &[]), (1, 1, 1, &[]), (2, 1, 1, &[])]);
        assert_eq!(chunk_order(&cluster), vec![set(&[0]), set(&[1]), set(&[2])]);
    }

    #[test]
    fn neutral_empty_cluster_has_no_chunk() {
        let empty = DependencyGraph::new(&[]).unwrap();
        assert_eq!(exhaustive_minimal_chunks(&empty).unwrap(), Vec::new());
    }

    #[test]
    fn inverse_chunks_partition_the_cluster() {
        let graph = chain(6);
        let chunks = exhaustive_minimal_chunks(&graph).unwrap();
        let mut covered = TransactionSet::EMPTY;
        for chunk in &chunks {
            assert!(!chunk.transactions.overlaps(covered));
            covered = covered.union(chunk.transactions);
        }
        assert_eq!(covered, graph.positions());
    }

    #[test]
    fn derived_subset_count_is_two_to_the_n_minus_one() {
        let set: TransactionSet = (0..5).map(position).collect();
        assert_eq!(non_empty_subsets(set).len(), 31);
    }
}
