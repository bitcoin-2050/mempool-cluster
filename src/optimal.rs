// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Optimal linearization with minimal chunks, by parametric minimum cut.
//!
//! # Why it is optimal
//!
//! 1. Every ancestor-closed set is a possible prefix of a linearization, and every vertex of
//!    a linearization's diagram is such a prefix. So the best possible diagram is the upper
//!    concave envelope of the points (weight, fee) of all closed sets.
//! 2. For a set `X` still to order, at its own fee rate `λ`, let `Y` be the smallest closed
//!    subset of `X` maximizing `fee − λ × weight` (module `max_closure`). If the maximum
//!    is zero, no closed subset rises above the chord from the start of `X` to its end:
//!    `X` is one straight segment of the envelope. Otherwise `Y` is a vertex of it.
//! 3. For `λ' > λ`, any maximizer at `λ'` lies inside any maximizer at `λ`: with `A` the
//!    first and `B` the second, the weight is modular on closed sets and `weight(A \ B) > 0`,
//!    so `A ∪ B` would lose at `λ` unless `A ⊆ B`. Hence the envelope over `X` is the
//!    envelope over `Y` followed by the envelope over `X \ Y`, and both halves are solved
//!    alone.
//! 4. Each minimum cut either confirms a segment of at least two transactions or splits a
//!    set in two non-empty halves, and a set whose dependencies fall apart is first split
//!    into its connected parts at no cost; a chain needs no cut (its only order is
//!    optimal). With `s` confirmed segments, at most `n − s` final parts remain, so at most
//!    `n − s − 1` splits: at most `n − 1` cuts for `n` transactions. One cut is a maximum flow on two layers of at most 64
//!    transactions (module `max_closure`), by Dinic's algorithm: at most 64 phases, each a
//!    breadth-first search and at most `64 + 32 × 32` augmentations. Every step adds one to
//!    [`LinearizationWork::nodes_visited`], deterministically; the written bound for a
//!    whole cluster is [`WORST_CASE_NODES_VISITED`]. It is polynomial but loose: the worst
//!    cluster found by guided searches visits 13 952 nodes.
//! 5. Inside a segment, the minimal chunks are the strongly connected components of the
//!    residual network of its last cut; they are written out in the network's order
//!    ([`crate::output_order`]).
//! 6. Mempools then post-linearize that order; so does this crate ([`crate::post_linearize`]),
//!    which gives the order they keep.

use std::fmt;

use crate::ancestor_set_order::ancestor_set_order;
use crate::chunking::{Chunk, chunk_valid_linearization};
use crate::graph::DependencyGraph;
use crate::max_closure::{ClosureOutcome, ClosureSolver, CutResult};
use crate::output_order::{FallbackOrder, OrderScratch, order_chunks};
use crate::post_linearize::post_linearize_valid;
use crate::transaction_set::{MAX_CLUSTER_TRANSACTIONS, TransactionPosition, TransactionSet};

/// Most nodes one phase of a cut can visit: its breadth-first search reaches each of the
/// 64 transactions once, and each of its at most `64 + 32 × 32` augmentations walks at
/// most 33 layers, plus one step per transaction set aside.
const WORST_CASE_NODES_PER_PHASE: u64 = 64 + (64 + 32 * 32) * 33 + 64;

/// Most phases of one cut.
const WORST_CASE_PHASES_PER_CUT: u64 = 64;

/// Most cuts for one cluster: `n − 1` with `n` at most 64.
const WORST_CASE_CUTS: u64 = 63;

/// The written bound on [`LinearizationWork::nodes_visited`] for any cluster:
/// 63 cuts × 64 phases × 36 032 nodes = 145 281 024. It is polynomial and loose: the
/// costliest cluster guided searches found visits 13 952 nodes (`tests/worst_case_work.rs`).
pub const WORST_CASE_NODES_VISITED: u64 =
    WORST_CASE_CUTS * WORST_CASE_PHASES_PER_CUT * WORST_CASE_NODES_PER_PHASE;

/// The work a linearization did, counted without any clock: the same cluster always gives
/// the same counts, whatever the machine and its load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct LinearizationWork {
    /// Minimum cuts computed (at most `n − 1`).
    pub minimum_cuts: u64,
    /// Phases of the maximum flows: one breadth-first search each.
    pub phases: u64,
    /// Augmenting paths pushed.
    pub augmentations: u64,
    /// Transactions reached by the searches and entered by the walks: the measure of work.
    pub nodes_visited: u64,
}

/// A fault inside the algorithm. None can happen if the proofs of the modules hold; each is
/// reported instead of looping or growing without bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InternalFault {
    /// A cut claimed a split that does not split: the top is empty or the whole set.
    CutWithoutProgress {
        /// The set that was cut.
        component: TransactionSet,
        /// The top the cut returned.
        top: TransactionSet,
    },
    /// One cut needed more augmentations than its written bound.
    AugmentationLimitExceeded {
        /// The bound.
        limit: u64,
    },
    /// An augmenting path could not be traced, or carried nothing.
    BrokenAugmentingPath {
        /// The transaction where the path should end.
        end: TransactionPosition,
    },
    /// Chunks remained to be written, but none had its outside ancestors placed.
    NoReadyChunk {
        /// The transactions of the chunks not yet written.
        unwritten: TransactionSet,
    },
    /// Transactions of a chunk remained to be written, but none had its ancestors placed.
    NoReadyTransaction {
        /// The transactions of the chunk not yet written.
        remaining: TransactionSet,
    },
}

impl fmt::Display for InternalFault {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CutWithoutProgress { component, top } => write!(
                formatter,
                "a cut of {} transactions returned a top of {}: no progress",
                component.count(),
                top.count()
            ),
            Self::AugmentationLimitExceeded { limit } => write!(
                formatter,
                "a cut needed more than {limit} augmentations, its written bound"
            ),
            Self::BrokenAugmentingPath { end } => write!(
                formatter,
                "the augmenting path ending at transaction {end} could not be pushed"
            ),
            Self::NoReadyChunk { unwritten } => write!(
                formatter,
                "{} transactions of chunks remain, but no chunk has its outside ancestors placed",
                unwritten.count()
            ),
            Self::NoReadyTransaction { remaining } => write!(
                formatter,
                "{} transactions of a chunk remain, but none has its ancestors placed",
                remaining.count()
            ),
        }
    }
}

impl std::error::Error for InternalFault {}

/// Why a cluster was not linearized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinearizeError {
    /// The fallback order was built for other transactions than the graph's.
    FallbackOrderMismatch {
        /// Transactions of the graph the fallback order does not rank.
        unranked: TransactionSet,
        /// Transactions the fallback order ranks that the graph does not hold.
        foreign: TransactionSet,
    },
    /// A fault of the algorithm itself.
    Internal(InternalFault),
}

impl fmt::Display for LinearizeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FallbackOrderMismatch { unranked, foreign } => write!(
                formatter,
                "the fallback order belongs to another cluster: {} transactions unranked, {} foreign",
                unranked.count(),
                foreign.count()
            ),
            Self::Internal(fault) => write!(formatter, "internal fault of the linearizer: {fault}"),
        }
    }
}

impl std::error::Error for LinearizeError {}

impl From<InternalFault> for LinearizeError {
    fn from(fault: InternalFault) -> Self {
        Self::Internal(fault)
    }
}

/// The default work cap, in nodes visited. No cluster of the samples in `tests/data` comes near
/// it (1 451 nodes at most): only clusters made to be costly reach it. It bounds the time any
/// cluster can take from a mempool.
pub const DEFAULT_WORK_CAP_NODES: u64 = 10_000;

/// Most nodes one breadth-first search of a phase visits: each of the 64 transactions once.
const MOST_NODES_PER_SEARCH: u64 = 64;

/// Most nodes one augmenting walk visits: each step either sets a transaction aside (at
/// most 64), goes one layer forward (at most 32 layers, plus one per positive transaction
/// set aside, after which the walk steps back), or ends the walk.
const MOST_NODES_PER_WALK: u64 = 64 + (32 + 64) + 1;

/// Most nodes a linearization visits past its work cap before it stops. The cap is checked
/// after each search and each augmentation; between two checks run at most the last walk
/// of a phase, which finds no path, and the search of the next phase. A linearization that
/// stops has thus visited at most `cap + MAX_NODES_VISITED_PAST_THE_CAP` nodes; one that
/// finishes, at most `cap`.
pub const MAX_NODES_VISITED_PAST_THE_CAP: u64 = MOST_NODES_PER_WALK + MOST_NODES_PER_SEARCH;

/// How much work one cluster may take before the linearizer falls back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkCap {
    /// Fall back once [`LinearizationWork::nodes_visited`] passes this many nodes.
    NodesVisited(u64),
    /// Never fall back: always the exact optimum, whatever it costs (tests, studies).
    Unlimited,
}

impl WorkCap {
    /// The cap of a node: [`DEFAULT_WORK_CAP_NODES`].
    pub const DEFAULT: Self = Self::NodesVisited(DEFAULT_WORK_CAP_NODES);

    fn nodes_visited_cap(self) -> u64 {
        match self {
            Self::NodesVisited(cap) => cap,
            Self::Unlimited => u64::MAX,
        }
    }
}

/// What a linearization guarantees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinearizationQuality {
    /// The exact optimum, with minimal chunks, in the network's order.
    Optimal,
    /// The work cap was reached: the ancestor-set order, post-linearized. A valid
    /// linearization, not proven optimal.
    WorkCapFallback,
}

/// A linearization of a cluster, its chunks, what it guarantees, and the work it took.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ClusterLinearization {
    /// What the result guarantees.
    pub quality: LinearizationQuality,
    /// The order before post-linearization: the one written at the optimum, or the ancestor-set
    /// order after a fallback.
    pub linearize_order: Vec<TransactionPosition>,
    /// The order a mempool keeps: `linearize_order` once post-linearized.
    pub mempool_order: Vec<TransactionPosition>,
    /// The chunks of `mempool_order`, from the first mined: at the optimum, its minimal
    /// chunks.
    pub chunks: Vec<Chunk>,
    /// The work it took.
    pub work: LinearizationWork,
}

/// Linearizes clusters, keeping the scratch space of the minimum cuts from one cluster to
/// the next.
#[derive(Debug)]
pub struct Linearizer {
    solver: ClosureSolver,
    order_scratch: OrderScratch,
    work_cap: WorkCap,
}

impl Default for Linearizer {
    fn default() -> Self {
        Self::with_work_cap(WorkCap::DEFAULT)
    }
}

impl Linearizer {
    /// A linearizer with empty scratch space and the default work cap.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A linearizer with empty scratch space and the given work cap.
    #[must_use]
    pub fn with_work_cap(work_cap: WorkCap) -> Self {
        Self {
            solver: ClosureSolver::new(),
            order_scratch: OrderScratch::default(),
            work_cap,
        }
    }

    /// The optimal linearization of `graph` with minimal chunks, written out in the network's
    /// order with `fallback_order` breaking exact ties, then post-linearized. Past the work
    /// cap, the ancestor-set order, post-linearized
    /// ([`LinearizationQuality::WorkCapFallback`]).
    ///
    /// # Errors
    ///
    /// [`LinearizeError::FallbackOrderMismatch`] when the fallback order does not rank
    /// exactly the graph's transactions; [`LinearizeError::Internal`] for a fault of the
    /// algorithm.
    pub fn linearize(
        &mut self,
        graph: &DependencyGraph,
        fallback_order: &FallbackOrder,
    ) -> Result<ClusterLinearization, LinearizeError> {
        fallback_order.check_ranks(graph.positions())?;
        let mut work = LinearizationWork::default();
        let Some(minimal_chunks) = self.find_minimal_chunks(graph, &mut work)? else {
            return Ok(fall_back(graph, fallback_order, work));
        };
        let (linearize_order, chunks) = order_chunks(
            graph,
            &minimal_chunks,
            fallback_order,
            &mut self.order_scratch,
        )?;
        let mempool_order = post_linearize_valid(graph, &linearize_order);
        Ok(ClusterLinearization {
            quality: LinearizationQuality::Optimal,
            linearize_order,
            mempool_order,
            chunks,
            work,
        })
    }

    /// The minimal chunks of an optimal linearization, in no particular order; `None` once
    /// the work cap is reached.
    fn find_minimal_chunks(
        &mut self,
        graph: &DependencyGraph,
        work: &mut LinearizationWork,
    ) -> Result<Option<Vec<Chunk>>, InternalFault> {
        let mut minimal_chunks = Vec::with_capacity(graph.transaction_count());
        let mut sets_to_solve = Vec::with_capacity(graph.transaction_count());
        push_components(graph, graph.positions(), &mut sets_to_solve);
        while let Some(component) = sets_to_solve.pop() {
            if component.count() == 1 {
                push_chunk(graph, component, &mut minimal_chunks);
                continue;
            }
            if let Some(only_order) = total_order_of(graph, component) {
                minimal_chunks.extend(chunk_valid_linearization(graph, &only_order));
                continue;
            }
            work.minimum_cuts += 1;
            let nodes_visited_cap = self.work_cap.nodes_visited_cap();
            let cut = self
                .solver
                .solve(graph, component, work, nodes_visited_cap)?;
            let CutResult::Finished(outcome) = cut else {
                return Ok(None);
            };
            let found = apply_cut(graph, component, outcome, &mut sets_to_solve)?;
            for chunk in found {
                push_chunk(graph, chunk, &mut minimal_chunks);
            }
        }
        Ok(Some(minimal_chunks))
    }
}

/// Applies the outcome of the cut of `component`: a split pushes both halves back to be
/// solved, a segment gives its minimal chunks, returned.
fn apply_cut(
    graph: &DependencyGraph,
    component: TransactionSet,
    outcome: ClosureOutcome,
    sets_to_solve: &mut Vec<TransactionSet>,
) -> Result<Vec<TransactionSet>, InternalFault> {
    match outcome {
        ClosureOutcome::Split { top } => {
            check_split_progress(component, top)?;
            push_components(graph, component.difference(top), sets_to_solve);
            push_components(graph, top, sets_to_solve);
            Ok(Vec::new())
        }
        ClosureOutcome::Segment { minimal_chunks } => Ok(minimal_chunks),
    }
}

/// The fallback past the work cap: the ancestor-set order, post-linearized, and the chunks
/// of the result.
fn fall_back(
    graph: &DependencyGraph,
    fallback_order: &FallbackOrder,
    work: LinearizationWork,
) -> ClusterLinearization {
    let linearize_order = ancestor_set_order(graph, fallback_order);
    let mempool_order = post_linearize_valid(graph, &linearize_order);
    let chunks = chunk_valid_linearization(graph, &mempool_order);
    ClusterLinearization {
        quality: LinearizationQuality::WorkCapFallback,
        linearize_order,
        mempool_order,
        chunks,
        work,
    }
}

/// The linearization of `graph`, with a fresh [`Linearizer`] and the default work cap.
///
/// # Errors
///
/// As [`Linearizer::linearize`].
pub fn linearize(
    graph: &DependencyGraph,
    fallback_order: &FallbackOrder,
) -> Result<ClusterLinearization, LinearizeError> {
    Linearizer::new().linearize(graph, fallback_order)
}

/// A split must leave both halves non-empty: otherwise the same set would be solved again,
/// forever.
fn check_split_progress(
    component: TransactionSet,
    top: TransactionSet,
) -> Result<(), InternalFault> {
    let is_proper_non_empty = !top.is_empty() && top.is_subset_of(component) && top != component;
    if is_proper_non_empty {
        return Ok(());
    }
    Err(InternalFault::CutWithoutProgress { component, top })
}

/// Pushes the connected components of `subset`: two transactions are connected when one is
/// an ancestor of the other inside `subset`. Closures of `subset` are unions of closures of
/// its components, so each component is solved alone, and a lone transaction needs no cut.
fn push_components(
    graph: &DependencyGraph,
    subset: TransactionSet,
    components: &mut Vec<TransactionSet>,
) {
    let mut unassigned = subset;
    while let Some(seed) = unassigned.first() {
        let mut component = TransactionSet::singleton(seed);
        let mut frontier = component;
        while !frontier.is_empty() {
            let mut neighbours = TransactionSet::EMPTY;
            for position in frontier {
                neighbours = neighbours
                    .union(graph.ancestors(position))
                    .union(graph.descendants(position));
            }
            frontier = neighbours.intersection(subset).difference(component);
            component = component.union(frontier);
        }
        unassigned = unassigned.difference(component);
        components.push(component);
    }
}

/// The only order of `component` when its transactions form a chain (each one an ancestor
/// or a descendant of every other), else `None`.
///
/// A chain has one linearization, so it is optimal, and its chunks as they are formed (a new
/// chunk absorbs the previous one only while strictly better) are minimal: every proper prefix
/// of a merged chunk has a strictly lower rate. Such a component needs no cut. In a chain, the
/// number of ancestors inside it is distinct for every transaction, from 0 to its size minus
/// one, and that count is the place in the order.
fn total_order_of(
    graph: &DependencyGraph,
    component: TransactionSet,
) -> Option<Vec<TransactionPosition>> {
    let mut by_ancestor_count = [None; MAX_CLUSTER_TRANSACTIONS];
    for position in component {
        let ancestors_inside = graph.ancestors(position).intersection(component).count() - 1;
        let slot = by_ancestor_count.get_mut(ancestors_inside)?;
        if slot.is_some() {
            return None;
        }
        *slot = Some(position);
    }
    by_ancestor_count
        .iter()
        .take(component.count())
        .copied()
        .collect()
}

/// Records `transactions` as one chunk.
fn push_chunk(graph: &DependencyGraph, transactions: TransactionSet, chunks: &mut Vec<Chunk>) {
    chunks.push(Chunk {
        transactions,
        fee_and_weight: graph.fee_and_weight_of(transactions),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunking::{DiagramComparison, FeeRateDiagram, check_linearization};
    use crate::post_linearize::post_linearize;
    use crate::test_graphs::{graph, indices, position};

    #[test]
    fn passing_child_pays_for_parent_ahead_of_a_lone_transaction() {
        // 0 (fee 1) <- 1 (fee 9) at rate 5, then 2 (fee 4) alone.
        let cluster = graph(&[(0, 1, 1, &[]), (1, 9, 1, &[0]), (2, 4, 1, &[])]);
        let result = linearize(&cluster, &FallbackOrder::by_position()).unwrap();
        assert_eq!(indices(&result.linearize_order), vec![0, 1, 2]);
        assert_eq!(result.chunks.len(), 2);
    }

    #[test]
    fn passing_parent_shared_by_two_children_forms_one_chunk() {
        // 0 (fee 0) <- 1 (fee 5) and 0 <- 2 (fee 4): all three at rate 3 beat {0, 1} at 2.5.
        let cluster = graph(&[(0, 0, 1, &[]), (1, 5, 1, &[0]), (2, 4, 1, &[0])]);
        let result = linearize(&cluster, &FallbackOrder::by_position()).unwrap();
        assert_eq!(result.chunks.len(), 1);
        assert_eq!(result.chunks[0].fee_and_weight.fee_sats(), 9);
        assert_eq!(indices(&result.linearize_order), vec![0, 1, 2]);
    }

    #[test]
    fn neutral_empty_cluster_gives_an_empty_linearization() {
        let empty = DependencyGraph::new(&[]).unwrap();
        let result = linearize(&empty, &FallbackOrder::by_position()).unwrap();
        assert_eq!(result.linearize_order, Vec::new());
        assert_eq!(result.chunks, Vec::new());
        assert_eq!(result.work.minimum_cuts, 0);
    }

    #[test]
    fn inverse_reversed_chain_keeps_its_only_order() {
        // A chain can only go one way, whatever the fees.
        let cluster = graph(&[
            (0, 1, 1, &[]),
            (1, 2, 1, &[0]),
            (2, 30, 1, &[1]),
            (3, 0, 1, &[2]),
        ]);
        let result = linearize(&cluster, &FallbackOrder::by_position()).unwrap();
        assert_eq!(indices(&result.linearize_order), vec![0, 1, 2, 3]);
        assert_eq!(result.chunks.len(), 2);
        assert_eq!(result.chunks[0].fee_and_weight.fee_sats(), 33);
    }

    #[test]
    fn derived_output_is_topological_and_at_least_as_good_as_the_input_order() {
        let cluster = graph(&[
            (0, 3, 2, &[]),
            (1, 1, 1, &[0]),
            (2, 10, 3, &[0]),
            (3, 7, 1, &[1, 2]),
            (4, -2, 1, &[]),
            (5, 6, 1, &[4]),
        ]);
        let result = linearize(&cluster, &FallbackOrder::by_position()).unwrap();
        check_linearization(&cluster, &result.linearize_order).unwrap();
        let input_order: Vec<TransactionPosition> = cluster.positions().iter().collect();
        let optimal = FeeRateDiagram::of_linearization(&cluster, &result.linearize_order).unwrap();
        let given = FeeRateDiagram::of_linearization(&cluster, &input_order).unwrap();
        assert_ne!(optimal.compare(&given), DiagramComparison::Worse);
        assert_ne!(optimal.compare(&given), DiagramComparison::Incomparable);
    }

    #[test]
    fn derived_chain_is_chunked_without_any_cut() {
        // 0 (fee 1) <- 1 (fee 9) <- 2 (fee 2) <- 3 (fee 2): chunks {0, 1} at 5, then {2}
        // and {3} at 2 each (equal rates stay apart, as minimal chunks).
        let cluster = graph(&[
            (0, 1, 1, &[]),
            (1, 9, 1, &[0]),
            (2, 2, 1, &[1]),
            (3, 2, 1, &[2]),
        ]);
        let result = linearize(&cluster, &FallbackOrder::by_position()).unwrap();
        assert_eq!(result.work.minimum_cuts, 0);
        assert_eq!(indices(&result.linearize_order), vec![0, 1, 2, 3]);
        let chunk_fees: Vec<i64> = result
            .chunks
            .iter()
            .map(|chunk| chunk.fee_and_weight.fee_sats())
            .collect();
        assert_eq!(chunk_fees, vec![10, 2, 2]);
    }

    #[test]
    fn neutral_diamond_is_not_mistaken_for_a_chain() {
        // 1 and 2 both have one ancestor inside: not a chain, so a cut is needed.
        let cluster = graph(&[
            (0, 0, 1, &[]),
            (1, 5, 1, &[0]),
            (2, 4, 1, &[0]),
            (3, 1, 1, &[1, 2]),
        ]);
        assert_eq!(total_order_of(&cluster, cluster.positions()), None);
        let result = linearize(&cluster, &FallbackOrder::by_position()).unwrap();
        assert!(result.work.minimum_cuts >= 1);
    }

    #[test]
    fn breaking_a_cut_that_makes_no_progress_is_reported_not_repeated() {
        // A split whose top is empty or the whole set would push the same set back forever.
        let component: TransactionSet = (0..4).map(position).collect();
        assert_eq!(
            check_split_progress(component, component),
            Err(InternalFault::CutWithoutProgress {
                component,
                top: component
            })
        );
        assert_eq!(
            check_split_progress(component, TransactionSet::EMPTY),
            Err(InternalFault::CutWithoutProgress {
                component,
                top: TransactionSet::EMPTY
            })
        );
        assert_eq!(
            check_split_progress(component, TransactionSet::singleton(position(0))),
            Ok(())
        );
    }

    /// A cluster that needs cuts: a diamond, 0 at the top, 3 at the bottom.
    fn diamond() -> DependencyGraph {
        graph(&[
            (0, 0, 1, &[]),
            (1, 5, 1, &[0]),
            (2, 4, 1, &[0]),
            (3, 1, 1, &[1, 2]),
            (4, 3, 2, &[]),
            (5, 6, 1, &[4]),
        ])
    }

    fn linearize_with_cap(cluster: &DependencyGraph, work_cap: WorkCap) -> ClusterLinearization {
        let by_position = FallbackOrder::by_position();
        Linearizer::with_work_cap(work_cap)
            .linearize(cluster, &by_position)
            .unwrap()
    }

    #[test]
    fn breaking_cluster_past_the_work_cap_gets_the_ancestor_set_order_post_linearized() {
        let cluster = diamond();
        let result = linearize_with_cap(&cluster, WorkCap::NodesVisited(0));
        let ancestor_order = ancestor_set_order(&cluster, &FallbackOrder::by_position());
        let post_linearized = post_linearize(&cluster, &ancestor_order).unwrap();
        let chunks = chunk_valid_linearization(&cluster, &post_linearized);
        assert_eq!(result.quality, LinearizationQuality::WorkCapFallback);
        assert_eq!(result.linearize_order, ancestor_order);
        assert_eq!(result.mempool_order, post_linearized);
        assert_eq!(result.chunks, chunks);
        assert_eq!(check_linearization(&cluster, &result.mempool_order), Ok(()));
    }

    #[test]
    fn neutral_cluster_within_the_cap_gets_the_uncapped_optimum() {
        let cluster = diamond();
        let uncapped = linearize_with_cap(&cluster, WorkCap::Unlimited);
        let capped_at_need = WorkCap::NodesVisited(uncapped.work.nodes_visited);
        assert_eq!(uncapped.quality, LinearizationQuality::Optimal);
        assert_eq!(linearize_with_cap(&cluster, capped_at_need), uncapped);
        assert_eq!(linearize_with_cap(&cluster, WorkCap::DEFAULT), uncapped);
    }

    #[test]
    fn neutral_cluster_without_cuts_never_falls_back() {
        // Lone transactions and chains need no cut, so they visit no node.
        let chain_and_loner = graph(&[(0, 1, 1, &[]), (1, 9, 1, &[0]), (2, 4, 1, &[])]);
        let result = linearize_with_cap(&chain_and_loner, WorkCap::NodesVisited(0));
        assert_eq!(result.quality, LinearizationQuality::Optimal);
    }

    #[test]
    fn inverse_fallback_diagram_is_never_better_than_the_optimum() {
        let cluster = diamond();
        let optimum = linearize_with_cap(&cluster, WorkCap::Unlimited);
        let fallback = linearize_with_cap(&cluster, WorkCap::NodesVisited(0));
        let optimal_diagram = FeeRateDiagram::of_linearization(&cluster, &optimum.mempool_order);
        let fallback_diagram = FeeRateDiagram::of_linearization(&cluster, &fallback.mempool_order);
        let comparison = optimal_diagram.unwrap().compare(&fallback_diagram.unwrap());
        assert!(matches!(
            comparison,
            DiagramComparison::Better | DiagramComparison::Equal
        ));
    }

    #[test]
    fn derived_work_past_the_cap_stays_within_its_written_bound() {
        assert_eq!(MAX_NODES_VISITED_PAST_THE_CAP, 161 + 64);
        let cluster = diamond();
        let needed = linearize_with_cap(&cluster, WorkCap::Unlimited)
            .work
            .nodes_visited;
        for cap in 0..needed {
            let result = linearize_with_cap(&cluster, WorkCap::NodesVisited(cap));
            assert_eq!(result.quality, LinearizationQuality::WorkCapFallback);
            assert!(result.work.nodes_visited <= cap + MAX_NODES_VISITED_PAST_THE_CAP);
        }
    }

    #[test]
    fn derived_written_work_bound_is_the_product_of_its_parts() {
        assert_eq!(
            WORST_CASE_NODES_VISITED,
            63 * 64 * (64 + (64 + 32 * 32) * 33 + 64)
        );
        assert_eq!(WORST_CASE_NODES_VISITED, 145_281_024);
    }

    #[test]
    fn derived_minimum_cut_count_stays_within_the_bound() {
        let cluster = graph(&[
            (0, 5, 1, &[]),
            (1, 4, 1, &[]),
            (2, 3, 1, &[]),
            (3, 2, 1, &[]),
            (4, 1, 1, &[]),
        ]);
        let result = linearize(&cluster, &FallbackOrder::by_position()).unwrap();
        assert_eq!(result.chunks.len(), 5);
        assert!(result.work.minimum_cuts < u64::try_from(cluster.transaction_count()).unwrap());
    }
}
