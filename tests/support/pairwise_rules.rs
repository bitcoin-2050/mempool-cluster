// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The rules of an optimal output, pair by pair, used as an oracle independent of the greedy
//! order this crate writes. No two transactions of a chunk, and no two chunks, could be swapped
//! into a better order. The chunks are recomputed from the order, not taken from the code
//! judged.

use std::cmp::Ordering;

use bitcoin2050_mempool_cluster::DependencyGraph;
use bitcoin2050_mempool_cluster::FallbackOrder;
use bitcoin2050_mempool_cluster::compare_fee_rate_then_smaller_weight;
use bitcoin2050_mempool_cluster::{Chunk, LinearizationError, chunk_linearization};
use bitcoin2050_mempool_cluster::{TransactionPosition, TransactionSet};

/// The rule an order breaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PairwiseRuleViolation {
    /// The order is not a linearization at all.
    NotALinearization(LinearizationError),
    /// Inside a chunk, `later` was ready when `earlier` was written, and has the better fee
    /// rate (or the same rate and a smaller weight).
    TransactionRate {
        earlier: TransactionPosition,
        later: TransactionPosition,
    },
    /// Inside a chunk, two transactions of the same fee and weight are not in fallback order.
    TransactionFallbackOrder {
        earlier: TransactionPosition,
        later: TransactionPosition,
    },
    /// A later chunk was ready when an earlier one was written, and has the better fee rate
    /// (or the same rate and a smaller weight). Chunks are named by their first transaction.
    ChunkRate {
        earlier: TransactionPosition,
        later: TransactionPosition,
    },
    /// Two chunks of the same fee and weight are not ordered by their highest transaction in
    /// fallback order. Named by those highest transactions.
    ChunkFallbackOrder {
        earlier_highest: TransactionPosition,
        later_highest: TransactionPosition,
    },
}

/// Checks `order` against the rules of an optimal output.
pub(crate) fn check_pairwise_rules(
    graph: &DependencyGraph,
    fallback_order: &FallbackOrder,
    order: &[TransactionPosition],
) -> Result<(), PairwiseRuleViolation> {
    let chunks =
        chunk_linearization(graph, order).map_err(PairwiseRuleViolation::NotALinearization)?;
    check_transactions_inside_chunks(graph, fallback_order, order, &chunks)?;
    check_chunk_order(graph, fallback_order, &chunks)
}

fn check_transactions_inside_chunks(
    graph: &DependencyGraph,
    fallback_order: &FallbackOrder,
    order: &[TransactionPosition],
    chunks: &[Chunk],
) -> Result<(), PairwiseRuleViolation> {
    let mut done = TransactionSet::EMPTY;
    let mut chunk_start = 0;
    for chunk in chunks {
        let chunk_end = chunk_start + chunk.transactions.count();
        let members = &order[chunk_start..chunk_end];
        for (first_index, &earlier) in members.iter().enumerate() {
            for &later in &members[first_index + 1..] {
                let later_was_ready = graph.ancestors(later).difference(done).count() == 1;
                if !later_was_ready {
                    continue;
                }
                let key = compare_fee_rate_then_smaller_weight(
                    graph.fee_and_weight(earlier),
                    graph.fee_and_weight(later),
                );
                if key == Ordering::Less {
                    return Err(PairwiseRuleViolation::TransactionRate { earlier, later });
                }
                let is_tie = graph.fee_and_weight(earlier) == graph.fee_and_weight(later);
                if is_tie && fallback_order.compare(earlier, later) != Ordering::Less {
                    return Err(PairwiseRuleViolation::TransactionFallbackOrder { earlier, later });
                }
            }
            done.insert(earlier);
        }
        chunk_start = chunk_end;
    }
    Ok(())
}

fn check_chunk_order(
    graph: &DependencyGraph,
    fallback_order: &FallbackOrder,
    chunks: &[Chunk],
) -> Result<(), PairwiseRuleViolation> {
    let highest = |set: TransactionSet| {
        set.iter()
            .max_by(|left, right| fallback_order.compare(*left, *right))
            .unwrap()
    };
    let mut done = TransactionSet::EMPTY;
    for (first_index, earlier) in chunks.iter().enumerate() {
        for later in &chunks[first_index + 1..] {
            let outside = graph.ancestors_of(later.transactions).difference(done);
            if !outside.is_subset_of(later.transactions) {
                continue;
            }
            let key =
                compare_fee_rate_then_smaller_weight(earlier.fee_and_weight, later.fee_and_weight);
            if key == Ordering::Less {
                return Err(PairwiseRuleViolation::ChunkRate {
                    earlier: earlier.transactions.first().unwrap(),
                    later: later.transactions.first().unwrap(),
                });
            }
            let (earlier_highest, later_highest) =
                (highest(earlier.transactions), highest(later.transactions));
            let is_tie = earlier.fee_and_weight == later.fee_and_weight;
            if is_tie && fallback_order.compare(earlier_highest, later_highest) != Ordering::Less {
                return Err(PairwiseRuleViolation::ChunkFallbackOrder {
                    earlier_highest,
                    later_highest,
                });
            }
        }
        done = done.union(earlier.transactions);
    }
    Ok(())
}
