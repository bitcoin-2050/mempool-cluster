// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The best ancestor-closed subset at a reference fee rate, by minimum cut.
//!
//! Given a set `X` of a cluster, closed under ancestors once the transactions placed
//! before it are counted, and the fee rate `λ = fee(X) / weight(X)`, every transaction `i`
//! gets the exact integer weight `fee(i) × weight(X) − fee(X) × weight(i)`, which is
//! `weight(X)` times `fee(i) − λ × weight(i)`. A subset `Y` of `X`, closed under ancestors
//! within `X`, that maximizes the sum of these weights is read off a minimum cut (Picard,
//! *Management Science* 22(11), 1976): an arc from the source to each transaction of
//! positive weight, an arc from each transaction of negative weight to the sink, and an
//! arc of unbounded capacity from each transaction to each of its ancestors.
//!
//! # The network used here
//!
//! Unbounded arcs never saturate, so a unit of flow only goes from a positive transaction
//! to one of its negative ancestors: the problem is a transportation problem on two layers
//! (positive transactions, negative transactions), with an arc from `i` to `j` whenever `j`
//! is an ancestor of `i` in `X`, and, in the residual network, an arc back from `j` to every
//! positive transaction that sends it flow. Every arc set is a 64-bit mask.
//!
//! The maximum flow is Dinic's (1970), on these masks: a breadth-first search lays the
//! residual network out in layers, positive and negative in turn, until a layer holds a
//! negative transaction whose demand is not met; depth-first walks along the layers then
//! push flow until no path is left in them (a blocking flow), and a new phase starts. One
//! breadth-first search thus serves many augmenting paths. An augmentation only changes
//! the supply of its first transaction, the demand of its last, and the flows along it:
//! the transactions in between keep what they had.
//!
//! # Bounds, and what happens past them
//!
//! Every phase lengthens the shortest augmenting path, and each layer holds a positive
//! transaction not seen before, so a cut takes at most 64 phases. Every augmentation of a
//! phase exhausts a supply, a demand, or a flow on one of the at most `32 × 32` arcs
//! between the layers: at most `64 + 32 × 32` augmentations per phase, hence at most
//! [`MAX_AUGMENTATIONS_PER_CUT`] per cut. Going past it can only be a fault of this code;
//! it is reported ([`InternalFault::AugmentationLimitExceeded`]) instead of looping.
//!
//! Separately, the caller's work cap (`WorkCap`, module `optimal`) is checked after each
//! phase's search and each augmentation; between two checks run at most the last walk of a
//! phase (a path and the transactions set aside) and the next search (each of the 64
//! transactions once).
//!
//! # What the cut says
//!
//! - The positive transactions the source still reaches, with their ancestors in `X`, form
//!   the **smallest** maximizing closure. If it is empty, the maximum is zero: no closed
//!   subset beats `λ`, and `X` is one straight segment of the optimal diagram.
//! - The closures of value zero are then exactly the subsets of `X` closed under two arc
//!   kinds: each transaction to its ancestors, and each negative transaction to the
//!   positive ones sending it flow (every supply and demand is saturated, so a closure that
//!   leaves out a sender loses exactly that flow). The minimal chunks of the segment are
//!   the strongly connected components of these arcs (Picard and Queyranne, *Mathematical
//!   Programming Study* 13, 1980).

use crate::fee_rate::FeeAndWeight;
use crate::graph::DependencyGraph;
use crate::optimal::{InternalFault, LinearizationWork};
use crate::transaction_set::{
    MAX_CLUSTER_TRANSACTIONS, PerTransaction, TransactionPosition, TransactionSet,
};

/// Most transactions on one layer of the network: the two layers share 64 transactions.
const LARGEST_LAYER: u64 = (MAX_CLUSTER_TRANSACTIONS / 2) as u64;

/// Most augmentations one cut can need (module documentation): 64 phases of at most
/// `64 + 32 × 32` augmentations each.
pub(crate) const MAX_AUGMENTATIONS_PER_CUT: u64 = (MAX_CLUSTER_TRANSACTIONS as u64)
    * ((MAX_CLUSTER_TRANSACTIONS as u64) + LARGEST_LAYER * LARGEST_LAYER);

/// What the minimum cut says about a set at its own fee rate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClosureOutcome {
    /// A non-empty closed subset beats the set's fee rate: it is the smallest such subset
    /// that maximizes the weight, and it comes first in the optimal order.
    Split {
        /// The smallest maximizing closure.
        top: TransactionSet,
    },
    /// Nothing beats the set's fee rate: it is one segment of the optimal diagram, made
    /// of these minimal chunks (all of the set's fee rate).
    Segment {
        /// The minimal chunks, in no particular order.
        minimal_chunks: Vec<TransactionSet>,
    },
}

/// What a cut gave within the work cap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CutResult {
    /// The cut finished.
    Finished(ClosureOutcome),
    /// The work count passed the cap before the cut finished: the caller falls back.
    WorkCapReached,
}

/// Where the breadth-first search of a phase ended.
enum LayeredSearch {
    /// The last negative layer holds transactions whose demand is not met.
    ReachedUnmetDemand,
    /// No augmenting path is left: the positive transactions the source still reaches.
    Blocked { reached_positives: TransactionSet },
}

/// The limits a cut runs under, and the augmentations it made so far.
struct WorkLimits {
    nodes_visited_cap: u64,
    augmentations_this_cut: u64,
}

/// Whether the work cap was passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CapStatus {
    Within,
    Reached,
}

/// The flows and scratch space of one cut, reused from one cut to the next.
#[derive(Debug)]
pub(crate) struct ClosureSolver {
    /// For each transaction of the current set, its ancestors in the set, itself excluded.
    ancestors_within: PerTransaction<TransactionSet>,
    /// For each transaction of the current set, its negative ancestors in the set.
    negative_ancestors: PerTransaction<TransactionSet>,
    positives: TransactionSet,
    negatives: TransactionSet,
    /// Remaining capacity of the source arc of each positive transaction.
    supply: PerTransaction<i128>,
    /// Remaining capacity of the sink arc of each negative transaction.
    demand: PerTransaction<i128>,
    /// Negative transactions whose demand is not yet met.
    unmet: TransactionSet,
    /// `flow[negative][positive]`: what a positive transaction sends to a negative ancestor.
    flow: Box<PerTransaction<PerTransaction<i128>>>,
    /// For each negative transaction, the positive ones sending it flow.
    senders: PerTransaction<TransactionSet>,
    /// The positive layers of the current phase, the first holding the transactions with
    /// supply left.
    positive_layers: Vec<TransactionSet>,
    /// The negative layers of the current phase: layer `k` is reached from positive layer `k`.
    negative_layers: Vec<TransactionSet>,
    /// The augmenting path being walked: `(positive, negative)` pairs, one per layer.
    path: Vec<(TransactionPosition, TransactionPosition)>,
}

impl Default for ClosureSolver {
    fn default() -> Self {
        Self::new()
    }
}

impl ClosureSolver {
    /// An empty solver, sized for the largest cluster.
    pub(crate) fn new() -> Self {
        Self {
            ancestors_within: PerTransaction::filled(TransactionSet::EMPTY),
            negative_ancestors: PerTransaction::filled(TransactionSet::EMPTY),
            positives: TransactionSet::EMPTY,
            negatives: TransactionSet::EMPTY,
            supply: PerTransaction::filled(0),
            demand: PerTransaction::filled(0),
            unmet: TransactionSet::EMPTY,
            flow: Box::new(PerTransaction::filled(PerTransaction::filled(0))),
            senders: PerTransaction::filled(TransactionSet::EMPTY),
            positive_layers: Vec::with_capacity(MAX_CLUSTER_TRANSACTIONS),
            negative_layers: Vec::with_capacity(MAX_CLUSTER_TRANSACTIONS),
            path: Vec::with_capacity(MAX_CLUSTER_TRANSACTIONS),
        }
    }

    /// Finds the smallest closed subset of `subset` that beats its fee rate, or splits it
    /// into minimal chunks when none does. `subset` must have at least one transaction, and
    /// be closed under ancestors once the transactions outside it that come first are
    /// counted (see the module documentation). The work done is added to `work`; once
    /// `work.nodes_visited` passes `nodes_visited_cap`, checked after each phase's search
    /// and each augmentation, the cut stops ([`CutResult::WorkCapReached`]).
    pub(crate) fn solve(
        &mut self,
        graph: &DependencyGraph,
        subset: TransactionSet,
        work: &mut LinearizationWork,
        nodes_visited_cap: u64,
    ) -> Result<CutResult, InternalFault> {
        self.prepare(graph, subset);
        let Some(reached_positives) = self.saturate(work, nodes_visited_cap)? else {
            return Ok(CutResult::WorkCapReached);
        };
        let mut top = TransactionSet::EMPTY;
        for positive in reached_positives {
            top = top.union(self.ancestors_within[positive]);
            top.insert(positive);
        }
        if top.is_empty() {
            let minimal_chunks = self.zero_closure_components(graph, subset);
            return Ok(CutResult::Finished(ClosureOutcome::Segment {
                minimal_chunks,
            }));
        }
        Ok(CutResult::Finished(ClosureOutcome::Split { top }))
    }

    /// Sets the weights, the two layers and the ancestor masks of `subset`, and clears the
    /// flows of the previous cut.
    fn prepare(&mut self, graph: &DependencyGraph, subset: TransactionSet) {
        for negative in self.negatives {
            for sender in self.senders[negative] {
                self.flow[negative][sender] = 0;
            }
            self.senders[negative] = TransactionSet::EMPTY;
        }
        let reference = graph.fee_and_weight_of(subset);
        self.positives = TransactionSet::EMPTY;
        self.negatives = TransactionSet::EMPTY;
        for position in subset {
            let strict_ancestors = graph
                .ancestors(position)
                .difference(TransactionSet::singleton(position));
            self.ancestors_within[position] = strict_ancestors.intersection(subset);
            let closure_weight = weight_at_reference(graph.fee_and_weight(position), reference);
            if closure_weight > 0 {
                self.positives.insert(position);
                self.supply[position] = closure_weight;
            } else if closure_weight < 0 {
                self.negatives.insert(position);
                self.demand[position] = -closure_weight;
            }
        }
        for positive in self.positives {
            self.negative_ancestors[positive] =
                self.ancestors_within[positive].intersection(self.negatives);
        }
        self.unmet = self.negatives;
    }

    /// Runs phases until no augmenting path is left; returns the positive transactions the
    /// source still reaches, or `None` once the work count passes `nodes_visited_cap`.
    fn saturate(
        &mut self,
        work: &mut LinearizationWork,
        nodes_visited_cap: u64,
    ) -> Result<Option<TransactionSet>, InternalFault> {
        let mut limits = WorkLimits {
            nodes_visited_cap,
            augmentations_this_cut: 0,
        };
        loop {
            work.phases += 1;
            let search = self.lay_out_layers(work);
            if work.nodes_visited > nodes_visited_cap {
                return Ok(None);
            }
            if let LayeredSearch::Blocked { reached_positives } = search {
                return Ok(Some(reached_positives));
            }
            if self.push_blocking_flow(work, &mut limits)? == CapStatus::Reached {
                return Ok(None);
            }
        }
    }

    /// The breadth-first search of a phase: positive and negative layers in turn, until a
    /// negative layer holds unmet demand or nothing new is reached.
    fn lay_out_layers(&mut self, work: &mut LinearizationWork) -> LayeredSearch {
        self.positive_layers.clear();
        self.negative_layers.clear();
        let mut frontier = TransactionSet::EMPTY;
        for positive in self.positives {
            if self.supply[positive] > 0 {
                frontier.insert(positive);
            }
        }
        let mut reached_positives = frontier;
        let mut reached_negatives = TransactionSet::EMPTY;
        while !frontier.is_empty() {
            self.positive_layers.push(frontier);
            let mut newly_negative = TransactionSet::EMPTY;
            for positive in frontier {
                newly_negative = newly_negative.union(self.negative_ancestors[positive]);
            }
            newly_negative = newly_negative.difference(reached_negatives);
            reached_negatives = reached_negatives.union(newly_negative);
            self.negative_layers.push(newly_negative);
            work.nodes_visited += count_u64(frontier) + count_u64(newly_negative);
            if newly_negative.overlaps(self.unmet) {
                return LayeredSearch::ReachedUnmetDemand;
            }
            let mut next_frontier = TransactionSet::EMPTY;
            for negative in newly_negative {
                next_frontier = next_frontier.union(self.senders[negative]);
            }
            frontier = next_frontier.difference(reached_positives);
            reached_positives = reached_positives.union(frontier);
        }
        LayeredSearch::Blocked { reached_positives }
    }

    /// Pushes flow along the layers until no path is left in them (Dinic's blocking flow):
    /// depth-first walks from the first layer, each step to the next layer; a transaction
    /// from which no path is left is set aside for the rest of the phase.
    fn push_blocking_flow(
        &mut self,
        work: &mut LinearizationWork,
        limits: &mut WorkLimits,
    ) -> Result<CapStatus, InternalFault> {
        let mut dead = TransactionSet::EMPTY;
        while let Some(end) = self.walk_to_unmet_demand(&mut dead, work) {
            limits.augmentations_this_cut += 1;
            work.augmentations += 1;
            if limits.augmentations_this_cut > MAX_AUGMENTATIONS_PER_CUT {
                return Err(InternalFault::AugmentationLimitExceeded {
                    limit: MAX_AUGMENTATIONS_PER_CUT,
                });
            }
            let start = self.augment_along_path(end)?;
            // A start without supply left cannot begin another path in this phase.
            if self.supply[start] == 0 {
                dead.insert(start);
            }
            if work.nodes_visited > limits.nodes_visited_cap {
                return Ok(CapStatus::Reached);
            }
        }
        Ok(CapStatus::Within)
    }

    /// One depth-first walk along the layers, from a positive transaction of the first
    /// layer with supply left to a negative transaction of the last layer with demand left.
    /// Leaves the path in `self.path` and returns its end, or `None` once no path is left.
    fn walk_to_unmet_demand(
        &mut self,
        dead: &mut TransactionSet,
        work: &mut LinearizationWork,
    ) -> Option<TransactionPosition> {
        let last_layer = self.negative_layers.len().checked_sub(1)?;
        self.path.clear();
        let first_layer = self.positive_layers.first().copied()?;
        let mut current = first_layer.difference(*dead).first()?;
        loop {
            work.nodes_visited += 1;
            let layer = self.path.len();
            let negative_layer = self.negative_layers.get(layer).copied().unwrap_or_default();
            let mut candidates = self.negative_ancestors[current]
                .intersection(negative_layer)
                .difference(*dead);
            if layer == last_layer {
                candidates = candidates.intersection(self.unmet);
            }
            let Some(negative) = candidates.first() else {
                dead.insert(current);
                current = self.step_back(first_layer, *dead)?;
                continue;
            };
            if layer == last_layer {
                self.path.push((current, negative));
                return Some(negative);
            }
            let next_positive_layer = self
                .positive_layers
                .get(layer + 1)
                .copied()
                .unwrap_or_default();
            let next = self.senders[negative]
                .intersection(next_positive_layer)
                .difference(*dead)
                .first();
            match next {
                Some(positive) => {
                    self.path.push((current, negative));
                    current = positive;
                }
                None => {
                    dead.insert(negative);
                }
            }
        }
    }

    /// After `current` died: the transaction to resume from, the previous positive of the
    /// path, or a fresh start in the first layer; `None` once the first layer is exhausted.
    fn step_back(
        &mut self,
        first_layer: TransactionSet,
        dead: TransactionSet,
    ) -> Option<TransactionPosition> {
        match self.path.pop() {
            Some((previous, _)) => Some(previous),
            None => first_layer.difference(dead).first(),
        }
    }

    /// Pushes the bottleneck along `self.path`, which ends at `end`: more flow on each
    /// forward arc, less on each arc taken backward, less supply at the start and less
    /// demand at the end. Returns the start of the path.
    fn augment_along_path(
        &mut self,
        end: TransactionPosition,
    ) -> Result<TransactionPosition, InternalFault> {
        let Some(&(start, _)) = self.path.first() else {
            return Err(InternalFault::BrokenAugmentingPath { end });
        };
        let mut bottleneck = self.supply[start].min(self.demand[end]);
        for pair in self.path.windows(2) {
            if let [(_, rerouted_negative), (rerouted_positive, _)] = pair {
                bottleneck = bottleneck.min(self.flow[*rerouted_negative][*rerouted_positive]);
            }
        }
        if bottleneck <= 0 {
            return Err(InternalFault::BrokenAugmentingPath { end });
        }
        for index in 0..self.path.len() {
            let Some(&(positive, negative)) = self.path.get(index) else {
                continue;
            };
            self.flow[negative][positive] += bottleneck;
            self.senders[negative].insert(positive);
            if let Some(&(next_positive, _)) = self.path.get(index + 1) {
                self.flow[negative][next_positive] -= bottleneck;
                if self.flow[negative][next_positive] == 0 {
                    self.senders[negative].remove(next_positive);
                }
            }
        }
        self.supply[start] -= bottleneck;
        self.demand[end] -= bottleneck;
        if self.demand[end] == 0 {
            self.unmet.remove(end);
        }
        Ok(start)
    }

    /// The strongly connected components of the zero-closure arcs among `subset`: each
    /// transaction to its ancestors, each negative transaction to its senders. A
    /// component is what a representative reaches both forward and backward.
    fn zero_closure_components(
        &self,
        graph: &DependencyGraph,
        subset: TransactionSet,
    ) -> Vec<TransactionSet> {
        let mut successors = PerTransaction::filled(TransactionSet::EMPTY);
        let mut predecessors = PerTransaction::filled(TransactionSet::EMPTY);
        for position in subset {
            successors[position] = self.ancestors_within[position];
            let strict_descendants = graph
                .descendants(position)
                .difference(TransactionSet::singleton(position));
            predecessors[position] = strict_descendants.intersection(subset);
        }
        for negative in self.negatives {
            successors[negative] = successors[negative].union(self.senders[negative]);
            for sender in self.senders[negative] {
                predecessors[sender].insert(negative);
            }
        }
        let mut components = Vec::new();
        let mut unassigned = subset;
        while let Some(representative) = unassigned.first() {
            let forward = reach_within(representative, &successors, unassigned);
            let backward = reach_within(representative, &predecessors, unassigned);
            let component = forward.intersection(backward);
            unassigned = unassigned.difference(component);
            components.push(component);
        }
        components
    }
}

/// The number of transactions of `set`, as a work count.
fn count_u64(set: TransactionSet) -> u64 {
    u64::try_from(set.count()).unwrap_or(u64::MAX)
}

/// The exact closure weight of one transaction at the fee rate of `reference`:
/// `fee × weight(reference) − fee(reference) × weight`. Fees are below 2^51 and set
/// weights below 2^28, fee sums below 2^57 and weights below 2^22: every weight is below
/// 2^80 in magnitude, and any sum of 64 of them below 2^87.
fn weight_at_reference(transaction: FeeAndWeight, reference: FeeAndWeight) -> i128 {
    let scaled_fee = i128::from(transaction.fee_sats()) * i128::from(reference.weight_units());
    let reference_fee_for_weight =
        i128::from(reference.fee_sats()) * i128::from(transaction.weight_units());
    scaled_fee - reference_fee_for_weight
}

/// Every transaction of `allowed` that `start` reaches along `arcs`, `start` included.
/// Restricting the search to the transactions not yet assigned keeps every component
/// whole: a cycle through `start` only passes through its own component.
fn reach_within(
    start: TransactionPosition,
    arcs: &PerTransaction<TransactionSet>,
    allowed: TransactionSet,
) -> TransactionSet {
    let mut reached = TransactionSet::singleton(start);
    let mut frontier = reached;
    while !frontier.is_empty() {
        let mut next_frontier = TransactionSet::EMPTY;
        for position in frontier {
            next_frontier = next_frontier.union(arcs[position]);
        }
        frontier = next_frontier.intersection(allowed).difference(reached);
        reached = reached.union(frontier);
    }
    reached
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_graphs::{graph, position, set};
    use crate::transaction_set::MAX_CLUSTER_TRANSACTIONS;

    /// Solves the whole cluster without a work cap, where every cut finishes.
    fn solve_whole(solver: &mut ClosureSolver, cluster: &DependencyGraph) -> ClosureOutcome {
        let whole = cluster.positions();
        let mut work = LinearizationWork::default();
        let result = solver.solve(cluster, whole, &mut work, u64::MAX).unwrap();
        let CutResult::Finished(outcome) = result else {
            panic!("a cut without a cap always finishes");
        };
        outcome
    }

    fn sorted(mut chunks: Vec<TransactionSet>) -> Vec<TransactionSet> {
        chunks.sort_by_key(|chunk| chunk.first());
        chunks
    }

    #[test]
    fn passing_child_paying_for_its_parent_is_found_first() {
        // 0 (fee 1) <- 1 (fee 9), and 2 (fee 4) alone; weights 1. {0, 1} has rate 5 > 14/3.
        let cluster = graph(&[(0, 1, 1, &[]), (1, 9, 1, &[0]), (2, 4, 1, &[])]);
        let outcome = solve_whole(&mut ClosureSolver::new(), &cluster);
        assert_eq!(outcome, ClosureOutcome::Split { top: set(&[0, 1]) });
    }

    #[test]
    fn breaking_closure_never_keeps_a_child_without_its_parent() {
        // The child alone would be best (fee 100), but it needs its parent (fee -60).
        let cluster = graph(&[(0, -60, 1, &[]), (1, 100, 1, &[0]), (2, 10, 1, &[])]);
        let outcome = solve_whole(&mut ClosureSolver::new(), &cluster);
        assert_eq!(outcome, ClosureOutcome::Split { top: set(&[0, 1]) });
    }

    #[test]
    fn breaking_greedy_flow_that_blocks_a_better_route_is_rerouted() {
        // Positive 2 can feed 0 or 1; positive 3 can only feed 0. The greedy pass sends 2
        // into 0 first (lowest position), which leaves 3 stuck: only the augmenting path
        // 3 -> 0 <- 2 -> 1 shows that nothing beats the set's rate. Zero closures:
        // {0, 3} and everything, so the minimal chunks are {0, 3} and {1, 2}.
        let cluster = graph(&[
            (0, 0, 1, &[]),
            (1, 0, 1, &[]),
            (2, 2, 1, &[0, 1]),
            (3, 2, 1, &[0]),
        ]);
        let mut solver = ClosureSolver::new();
        let outcome = solve_whole(&mut solver, &cluster);
        let ClosureOutcome::Segment { minimal_chunks } = outcome else {
            panic!("all closures are at the set's rate or below");
        };
        assert_eq!(sorted(minimal_chunks), vec![set(&[0, 3]), set(&[1, 2])]);
        assert_eq!(solver.unmet, TransactionSet::EMPTY);
    }

    #[test]
    fn breaking_an_empty_augmenting_path_is_reported_not_retried() {
        // Passed over in silence, an empty path would be found again, forever.
        let mut solver = ClosureSolver::new();
        solver.path.clear();
        assert_eq!(
            solver.augment_along_path(position(3)),
            Err(InternalFault::BrokenAugmentingPath { end: position(3) })
        );
    }

    #[test]
    fn breaking_a_path_that_carries_nothing_is_reported() {
        // A path whose start has no supply left would push nothing and be found again.
        let mut solver = ClosureSolver::new();
        solver.path.push((position(1), position(0)));
        assert_eq!(
            solver.augment_along_path(position(0)),
            Err(InternalFault::BrokenAugmentingPath { end: position(0) })
        );
    }

    /// The cluster of `breaking_greedy_flow_that_blocks_a_better_route_is_rerouted`: its cut
    /// needs two phases and a rerouting, so the work cap can fall in the middle of it.
    fn rerouting_cluster() -> DependencyGraph {
        graph(&[
            (0, 0, 1, &[]),
            (1, 0, 1, &[]),
            (2, 2, 1, &[0, 1]),
            (3, 2, 1, &[0]),
        ])
    }

    fn nodes_visited_by_uncapped_cut(cluster: &DependencyGraph) -> u64 {
        let mut work = LinearizationWork::default();
        let whole = cluster.positions();
        let _outcome = ClosureSolver::new()
            .solve(cluster, whole, &mut work, u64::MAX)
            .unwrap();
        work.nodes_visited
    }

    #[test]
    fn breaking_cut_stops_once_the_work_passes_the_cap() {
        let cluster = rerouting_cluster();
        let needed = nodes_visited_by_uncapped_cut(&cluster);
        let mut work = LinearizationWork::default();
        let whole = cluster.positions();
        let capped = ClosureSolver::new().solve(&cluster, whole, &mut work, needed - 1);
        assert_eq!(capped, Ok(CutResult::WorkCapReached));
        assert!(work.nodes_visited <= needed);
    }

    #[test]
    fn neutral_cap_at_the_work_needed_changes_nothing() {
        let cluster = rerouting_cluster();
        let needed = nodes_visited_by_uncapped_cut(&cluster);
        let uncapped = solve_whole(&mut ClosureSolver::new(), &cluster);
        let mut work = LinearizationWork::default();
        let whole = cluster.positions();
        let capped = ClosureSolver::new().solve(&cluster, whole, &mut work, needed);
        assert_eq!(capped, Ok(CutResult::Finished(uncapped)));
        assert_eq!(work.nodes_visited, needed);
    }

    #[test]
    fn inverse_a_solver_stopped_at_the_cap_solves_the_next_cut_like_a_fresh_one() {
        let cluster = rerouting_cluster();
        let mut reused = ClosureSolver::new();
        let mut work = LinearizationWork::default();
        let whole = cluster.positions();
        let stopped = reused.solve(&cluster, whole, &mut work, 0);
        assert_eq!(stopped, Ok(CutResult::WorkCapReached));
        let reused_outcome = solve_whole(&mut reused, &cluster);
        let fresh_outcome = solve_whole(&mut ClosureSolver::new(), &cluster);
        assert_eq!(reused_outcome, fresh_outcome);
    }

    #[test]
    fn derived_the_work_counts_every_phase_and_every_augmentation() {
        // 2 -> 0 in the first phase, 3 -> 0 <- 2 -> 1 in the second, nothing in the third.
        let cluster = rerouting_cluster();
        let mut work = LinearizationWork::default();
        let whole = cluster.positions();
        let _outcome = ClosureSolver::new()
            .solve(&cluster, whole, &mut work, u64::MAX)
            .unwrap();
        assert_eq!(work.phases, 3);
        assert_eq!(work.augmentations, 2);
    }

    /// The first phase of the cut of `rerouting_cluster`, which makes one augmentation, in a
    /// cut that has already made `earlier_augmentations`.
    fn first_phase_after(earlier_augmentations: u64) -> Result<CapStatus, InternalFault> {
        let cluster = rerouting_cluster();
        let mut solver = ClosureSolver::new();
        solver.prepare(&cluster, cluster.positions());
        let mut work = LinearizationWork::default();
        let _search = solver.lay_out_layers(&mut work);
        let mut limits = WorkLimits {
            nodes_visited_cap: u64::MAX,
            augmentations_this_cut: earlier_augmentations,
        };
        solver.push_blocking_flow(&mut work, &mut limits)
    }

    #[test]
    fn breaking_one_augmentation_past_the_limit_is_reported() {
        assert_eq!(
            first_phase_after(MAX_AUGMENTATIONS_PER_CUT),
            Err(InternalFault::AugmentationLimitExceeded {
                limit: MAX_AUGMENTATIONS_PER_CUT
            })
        );
    }

    #[test]
    fn neutral_the_last_augmentation_allowed_is_made() {
        assert_eq!(
            first_phase_after(MAX_AUGMENTATIONS_PER_CUT - 1),
            Ok(CapStatus::Within)
        );
    }

    #[test]
    fn derived_augmentation_bound_is_sixty_four_phases_of_sixty_four_plus_thirty_two_squared() {
        assert_eq!(MAX_AUGMENTATIONS_PER_CUT, 64 * (64 + 32 * 32));
    }

    #[test]
    fn neutral_equal_rates_make_one_segment_of_singletons() {
        let cluster = graph(&[(0, 2, 1, &[]), (1, 2, 1, &[0]), (5, 4, 2, &[])]);
        let ClosureOutcome::Segment { minimal_chunks } =
            solve_whole(&mut ClosureSolver::new(), &cluster)
        else {
            panic!("equal rates cannot split");
        };
        assert_eq!(
            sorted(minimal_chunks),
            vec![set(&[0]), set(&[1]), set(&[5])]
        );
    }

    #[test]
    fn inverse_reusing_a_solver_gives_the_answer_of_a_fresh_one() {
        let first = graph(&[(0, 1, 1, &[]), (1, 9, 1, &[0]), (2, 4, 1, &[])]);
        let second = graph(&[(0, 5, 1, &[]), (1, 1, 1, &[0]), (2, 1, 1, &[1])]);
        let mut reused = ClosureSolver::new();
        let _first_outcome = solve_whole(&mut reused, &first);
        let reused_outcome = solve_whole(&mut reused, &second);
        let fresh_outcome = solve_whole(&mut ClosureSolver::new(), &second);
        assert_eq!(reused_outcome, fresh_outcome);
    }

    #[test]
    fn derived_inseparable_segment_stays_one_minimal_chunk() {
        // 0 (fee 0) <- 1 (fee 2): together rate 1, and 1 cannot go without 0.
        // 2 (fee 1) alone has rate 1 too: the segment holds two minimal chunks.
        let cluster = graph(&[(0, 0, 1, &[]), (1, 2, 1, &[0]), (2, 1, 1, &[])]);
        let ClosureOutcome::Segment { minimal_chunks } =
            solve_whole(&mut ClosureSolver::new(), &cluster)
        else {
            panic!("no subset beats rate 1");
        };
        assert_eq!(sorted(minimal_chunks), vec![set(&[0, 1]), set(&[2])]);
    }

    #[test]
    fn derived_weights_at_the_bounds_stay_far_from_overflow() {
        let richest =
            FeeAndWeight::transaction(crate::fee_rate::MAX_TRANSACTION_FEE_SATS, 1).unwrap();
        let heaviest_poorest = FeeAndWeight::transaction(
            crate::fee_rate::MIN_TRANSACTION_FEE_SATS,
            crate::fee_rate::MAX_TRANSACTION_WEIGHT_UNITS,
        )
        .unwrap();
        let mut largest_reference = FeeAndWeight::EMPTY;
        for _ in 0..MAX_CLUSTER_TRANSACTIONS {
            largest_reference = largest_reference.plus(heaviest_poorest);
        }
        let extreme_weight = weight_at_reference(richest, largest_reference).abs();
        let worst_total = extreme_weight * 2 * i128::try_from(MAX_CLUSTER_TRANSACTIONS).unwrap();
        assert!(worst_total < 1 << 87);
    }
}
