// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The order in which nodes write out a linearization once its chunks are known.
//!
//! - chunks go out in a topological order; among the chunks whose outside ancestors are all
//!   placed, the next one is the highest chunk fee rate, then the smallest chunk weight,
//!   then the chunk whose highest transaction by the fallback order is the lowest;
//! - inside a chunk, among the transactions whose ancestors are all placed, the next one is
//!   the highest individual fee rate, then the smallest weight, then the lowest transaction
//!   by the fallback order.
//!
//! Choosing greedily by a strict total order gives the only order that satisfies these rules
//! for every pair.

use std::cmp::Ordering;
use std::fmt;

use crate::chunking::Chunk;
use crate::fee_rate::compare_fee_rate_then_smaller_weight;
use crate::graph::DependencyGraph;
use crate::optimal::{InternalFault, LinearizeError};
use crate::transaction_set::{PerTransaction, TransactionPosition, TransactionSet};

/// A strict order on the transactions of a cluster, used only to break ties. Nodes compare the
/// txids: number the positions by increasing txid, and [`FallbackOrder::by_position`] gives the
/// order they have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FallbackOrder {
    /// The rank of each position: lower ranks come first.
    rank_of_position: PerTransaction<usize>,
    /// What the order was built for.
    scope: FallbackScope,
}

/// Which transactions a fallback order ranks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FallbackScope {
    /// Every position, by its number: valid for any cluster.
    EveryPosition,
    /// Exactly these transactions, those of the cluster it was built for.
    Transactions(TransactionSet),
}

/// Why a list of positions is not a fallback order of a graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FallbackOrderError {
    /// A position of the list holds no transaction of the graph.
    UnknownTransaction {
        /// The position.
        position: TransactionPosition,
    },
    /// A position appears twice.
    DuplicateTransaction {
        /// The position.
        position: TransactionPosition,
    },
    /// Some transactions of the graph are missing from the list.
    MissingTransactions {
        /// The transactions not ranked.
        missing: TransactionSet,
    },
}

impl fmt::Display for FallbackOrderError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownTransaction { position } => write!(
                formatter,
                "fallback order ranks position {position}, which holds no transaction"
            ),
            Self::DuplicateTransaction { position } => {
                write!(
                    formatter,
                    "fallback order ranks transaction {position} twice"
                )
            }
            Self::MissingTransactions { missing } => write!(
                formatter,
                "fallback order leaves {} transactions unranked",
                missing.count()
            ),
        }
    }
}

impl std::error::Error for FallbackOrderError {}

impl FallbackOrder {
    /// The order of positions.
    #[must_use]
    pub fn by_position() -> Self {
        let mut rank_of_position = PerTransaction::filled(0);
        for position in TransactionPosition::all() {
            rank_of_position[position] = position.index();
        }
        Self {
            rank_of_position,
            scope: FallbackScope::EveryPosition,
        }
    }

    /// The order listing every transaction of `graph` once, the lowest first.
    ///
    /// # Errors
    ///
    /// [`FallbackOrderError`] when the list is not a permutation of the graph's positions.
    pub fn from_lowest_first(
        graph: &DependencyGraph,
        lowest_first: &[TransactionPosition],
    ) -> Result<Self, FallbackOrderError> {
        let mut rank_of_position = PerTransaction::filled(0);
        let mut ranked = TransactionSet::EMPTY;
        for (rank, &position) in lowest_first.iter().enumerate() {
            if !graph.positions().contains(position) {
                return Err(FallbackOrderError::UnknownTransaction { position });
            }
            if ranked.contains(position) {
                return Err(FallbackOrderError::DuplicateTransaction { position });
            }
            ranked.insert(position);
            rank_of_position[position] = rank;
        }
        let missing = graph.positions().difference(ranked);
        if !missing.is_empty() {
            return Err(FallbackOrderError::MissingTransactions { missing });
        }
        Ok(Self {
            rank_of_position,
            scope: FallbackScope::Transactions(ranked),
        })
    }

    /// Checks that this order ranks exactly `positions`, the transactions of the cluster
    /// about to be linearized. An order built for another
    /// cluster would rank the missing transactions first, silently.
    ///
    /// # Errors
    ///
    /// [`LinearizeError::FallbackOrderMismatch`], with the transactions left unranked and
    /// those ranked but absent.
    pub fn check_ranks(&self, positions: TransactionSet) -> Result<(), LinearizeError> {
        let FallbackScope::Transactions(ranked) = self.scope else {
            return Ok(());
        };
        if ranked == positions {
            return Ok(());
        }
        Err(LinearizeError::FallbackOrderMismatch {
            unranked: positions.difference(ranked),
            foreign: ranked.difference(positions),
        })
    }

    /// Compares two transactions: `Less` when `left` comes first.
    #[must_use]
    pub fn compare(&self, left: TransactionPosition, right: TransactionPosition) -> Ordering {
        self.rank_of_position[left].cmp(&self.rank_of_position[right])
    }

    /// The rank of the highest transaction of `set` by this order.
    fn highest_rank_in(&self, set: TransactionSet) -> usize {
        let mut highest_rank = 0;
        for position in set {
            highest_rank = highest_rank.max(self.rank_of_position[position]);
        }
        highest_rank
    }
}

/// Buffers of [`order_chunks`], kept from one cluster to the next.
#[derive(Debug, Default)]
pub(crate) struct OrderScratch {
    pending: Vec<PendingChunk>,
    is_written: Vec<bool>,
    members: Vec<TransactionPosition>,
}

/// Writes out `chunks`, a partition of the graph into the chunks of an optimal linearization,
/// in the network's order. Returns the transactions and the chunks, in that order.
pub(crate) fn order_chunks(
    graph: &DependencyGraph,
    chunks: &[Chunk],
    fallback_order: &FallbackOrder,
    scratch: &mut OrderScratch,
) -> Result<(Vec<TransactionPosition>, Vec<Chunk>), InternalFault> {
    scratch.pending.clear();
    for chunk in chunks {
        scratch
            .pending
            .push(PendingChunk::new(graph, *chunk, fallback_order));
    }
    // Best first: then the next chunk is always the first ready one.
    scratch
        .pending
        .sort_by(|left, right| compare_chunks_for_output(right, left));
    scratch.is_written.clear();
    scratch.is_written.resize(chunks.len(), false);
    let mut written = WrittenOrder {
        order: Vec::with_capacity(graph.transaction_count()),
        placed: TransactionSet::EMPTY,
    };
    let mut ordered_chunks = Vec::with_capacity(chunks.len());
    // Chunks before this index are all written: the scans start here.
    let mut first_unwritten = 0;
    while let Some((next_index, chunk)) = first_ready_chunk(
        &scratch.pending,
        &scratch.is_written,
        first_unwritten,
        written.placed,
    )? {
        if let Some(is_written) = scratch.is_written.get_mut(next_index) {
            *is_written = true;
        }
        append_chunk_transactions(
            graph,
            chunk.transactions,
            fallback_order,
            &mut scratch.members,
            &mut written,
        )?;
        ordered_chunks.push(chunk);
        while scratch
            .is_written
            .get(first_unwritten)
            .copied()
            .unwrap_or(false)
        {
            first_unwritten += 1;
        }
    }
    Ok((written.order, ordered_chunks))
}

/// The transactions written so far, in order, and the same as a set.
struct WrittenOrder {
    order: Vec<TransactionPosition>,
    placed: TransactionSet,
}

/// A chunk waiting to be written, with what its place depends on.
#[derive(Debug, Clone, Copy)]
struct PendingChunk {
    chunk: Chunk,
    /// Its ancestors outside itself: all must be placed before it.
    outside_ancestors: TransactionSet,
    /// The rank of its highest transaction by the fallback order.
    highest_fallback_rank: usize,
}

impl PendingChunk {
    fn new(graph: &DependencyGraph, chunk: Chunk, fallback_order: &FallbackOrder) -> Self {
        let outside_ancestors = graph
            .ancestors_of(chunk.transactions)
            .difference(chunk.transactions);
        Self {
            chunk,
            outside_ancestors,
            highest_fallback_rank: fallback_order.highest_rank_in(chunk.transactions),
        }
    }
}

/// The first chunk not yet written, in best-first order, whose outside ancestors are
/// placed, with its index; `None` once every chunk is written.
///
/// # Errors
///
/// [`InternalFault::NoReadyChunk`] when chunks remain but none is ready: the chunks of an
/// optimal linearization never depend on each other in a cycle, so this would be a fault
/// of the algorithm, reported instead of writing a chunk before its ancestors.
fn first_ready_chunk(
    pending: &[PendingChunk],
    is_written: &[bool],
    first_unwritten: usize,
    placed: TransactionSet,
) -> Result<Option<(usize, Chunk)>, InternalFault> {
    let mut unwritten = TransactionSet::EMPTY;
    let candidates = pending
        .iter()
        .zip(is_written)
        .enumerate()
        .skip(first_unwritten);
    for (index, (candidate, &written)) in candidates {
        if written {
            continue;
        }
        if candidate.outside_ancestors.is_subset_of(placed) {
            return Ok(Some((index, candidate.chunk)));
        }
        unwritten = unwritten.union(candidate.chunk.transactions);
    }
    if unwritten.is_empty() {
        return Ok(None);
    }
    Err(InternalFault::NoReadyChunk { unwritten })
}

/// `Greater` when `left` is written before `right`.
fn compare_chunks_for_output(left: &PendingChunk, right: &PendingChunk) -> Ordering {
    let by_rate_then_weight =
        compare_fee_rate_then_smaller_weight(left.chunk.fee_and_weight, right.chunk.fee_and_weight);
    if by_rate_then_weight != Ordering::Equal {
        return by_rate_then_weight;
    }
    right.highest_fallback_rank.cmp(&left.highest_fallback_rank)
}

/// Appends the transactions of `chunk` in the network's order inside a chunk.
fn append_chunk_transactions(
    graph: &DependencyGraph,
    chunk: TransactionSet,
    fallback_order: &FallbackOrder,
    members: &mut Vec<TransactionPosition>,
    written: &mut WrittenOrder,
) -> Result<(), InternalFault> {
    members.clear();
    members.extend(chunk.iter());
    // Best first: then the next transaction is always the first ready one.
    members.sort_by(|left, right| {
        compare_transactions_for_output(graph, fallback_order, *right, *left)
    });
    let mut remaining = chunk;
    while let Some(next) = first_ready_transaction(graph, members, remaining, written.placed)? {
        written.order.push(next);
        written.placed.insert(next);
        remaining.remove(next);
    }
    Ok(())
}

/// The first transaction of `remaining`, in the best-first order of `members`, whose
/// ancestors are placed; `None` once `remaining` is empty.
///
/// # Errors
///
/// [`InternalFault::NoReadyTransaction`] when transactions remain but none is ready, which
/// a chunk closed under its outside ancestors never allows.
fn first_ready_transaction(
    graph: &DependencyGraph,
    members: &[TransactionPosition],
    remaining: TransactionSet,
    placed: TransactionSet,
) -> Result<Option<TransactionPosition>, InternalFault> {
    for &candidate in members {
        if !remaining.contains(candidate) {
            continue;
        }
        let strict_ancestors = graph
            .ancestors(candidate)
            .difference(TransactionSet::singleton(candidate));
        if strict_ancestors.is_subset_of(placed) {
            return Ok(Some(candidate));
        }
    }
    if remaining.is_empty() {
        return Ok(None);
    }
    Err(InternalFault::NoReadyTransaction { remaining })
}

/// `Greater` when `left` is written before `right`.
fn compare_transactions_for_output(
    graph: &DependencyGraph,
    fallback_order: &FallbackOrder,
    left: TransactionPosition,
    right: TransactionPosition,
) -> Ordering {
    let by_rate_then_weight = compare_fee_rate_then_smaller_weight(
        graph.fee_and_weight(left),
        graph.fee_and_weight(right),
    );
    if by_rate_then_weight != Ordering::Equal {
        return by_rate_then_weight;
    }
    fallback_order.compare(right, left)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fee_rate::FeeAndWeight;
    use crate::graph::ClusterTransaction;

    fn position(index: usize) -> TransactionPosition {
        TransactionPosition::new(index).unwrap()
    }

    fn lone_transactions(fees_and_weights: &[(usize, i64, i64)]) -> DependencyGraph {
        let listed: Vec<ClusterTransaction> = fees_and_weights
            .iter()
            .map(|(index, fee_sats, weight_units)| ClusterTransaction {
                position: position(*index),
                fee_and_weight: FeeAndWeight::transaction(*fee_sats, *weight_units).unwrap(),
                parents: TransactionSet::EMPTY,
            })
            .collect();
        DependencyGraph::new(&listed).unwrap()
    }

    fn singleton_chunks(graph: &DependencyGraph) -> Vec<Chunk> {
        graph
            .positions()
            .iter()
            .map(|position| Chunk {
                transactions: TransactionSet::singleton(position),
                fee_and_weight: graph.fee_and_weight(position),
            })
            .collect()
    }

    fn indices(order: &[TransactionPosition]) -> Vec<usize> {
        order.iter().map(|position| position.index()).collect()
    }

    #[test]
    fn passing_higher_rate_chunks_go_first() {
        let graph = lone_transactions(&[(0, 1, 1), (1, 5, 1), (2, 3, 1)]);
        let (order, _) = order_chunks(
            &graph,
            &singleton_chunks(&graph),
            &FallbackOrder::by_position(),
            &mut OrderScratch::default(),
        )
        .unwrap();
        assert_eq!(indices(&order), vec![1, 2, 0]);
    }

    #[test]
    fn breaking_fallback_order_with_a_foreign_or_repeated_position_is_refused() {
        let graph = lone_transactions(&[(0, 1, 1), (1, 5, 1)]);
        assert_eq!(
            FallbackOrder::from_lowest_first(&graph, &[position(0), position(9)]),
            Err(FallbackOrderError::UnknownTransaction {
                position: position(9)
            })
        );
        assert_eq!(
            FallbackOrder::from_lowest_first(&graph, &[position(1), position(1)]),
            Err(FallbackOrderError::DuplicateTransaction {
                position: position(1)
            })
        );
        assert_eq!(
            FallbackOrder::from_lowest_first(&graph, &[position(1)]),
            Err(FallbackOrderError::MissingTransactions {
                missing: TransactionSet::singleton(position(0))
            })
        );
    }

    #[test]
    fn neutral_fallback_order_only_breaks_exact_ties() {
        let graph = lone_transactions(&[(0, 1, 1), (1, 5, 1), (2, 3, 1)]);
        let reversed =
            FallbackOrder::from_lowest_first(&graph, &[position(2), position(1), position(0)])
                .unwrap();
        let (order, _) = order_chunks(
            &graph,
            &singleton_chunks(&graph),
            &reversed,
            &mut OrderScratch::default(),
        )
        .unwrap();
        assert_eq!(indices(&order), vec![1, 2, 0]);
    }

    #[test]
    fn inverse_reversing_the_fallback_order_reverses_exact_ties() {
        let graph = lone_transactions(&[(0, 2, 1), (1, 2, 1), (2, 2, 1)]);
        let (forward, _) = order_chunks(
            &graph,
            &singleton_chunks(&graph),
            &FallbackOrder::by_position(),
            &mut OrderScratch::default(),
        )
        .unwrap();
        let reversed_order =
            FallbackOrder::from_lowest_first(&graph, &[position(2), position(1), position(0)])
                .unwrap();
        let (backward, _) = order_chunks(
            &graph,
            &singleton_chunks(&graph),
            &reversed_order,
            &mut OrderScratch::default(),
        )
        .unwrap();
        assert_eq!(indices(&forward), vec![0, 1, 2]);
        assert_eq!(indices(&backward), vec![2, 1, 0]);
    }

    #[test]
    fn derived_equal_rates_put_the_smaller_chunk_first() {
        // Same rate 2: weight 2 (position 0) and weight 1 (position 1). Smaller first.
        let graph = lone_transactions(&[(0, 4, 2), (1, 2, 1)]);
        let (order, _) = order_chunks(
            &graph,
            &singleton_chunks(&graph),
            &FallbackOrder::by_position(),
            &mut OrderScratch::default(),
        )
        .unwrap();
        assert_eq!(indices(&order), vec![1, 0]);
    }
}
