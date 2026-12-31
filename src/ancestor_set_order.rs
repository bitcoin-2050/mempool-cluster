// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The fallback order past the work cap: the ancestor-set order.
//!
//! The order of a mempool before clusters: repeatedly, among the transactions left, the one
//! whose remaining ancestors (itself included) have the highest fee rate goes out with all
//! of them. Ties go to the smaller ancestor set, then to the lowest transaction by the
//! fallback order. Inside a set, transactions go out by their number of ancestors in it,
//! then by the fallback order: a topological order.
//!
//! Deterministic and cheap: each transaction keeps the fee and weight of its remaining
//! ancestors, and loses what a set takes out of them, so the whole costs `O(n²)` mask
//! operations and additions, far under the work cap it backs up. The caller post-linearizes the result, as every order.

use std::cmp::Ordering;

use crate::fee_rate::{FeeAndWeight, compare_fee_rate_then_smaller_weight};
use crate::graph::DependencyGraph;
use crate::output_order::FallbackOrder;
use crate::transaction_set::{PerTransaction, TransactionPosition, TransactionSet};

/// The ancestor-set order of `graph`.
pub(crate) fn ancestor_set_order(
    graph: &DependencyGraph,
    fallback_order: &FallbackOrder,
) -> Vec<TransactionPosition> {
    let mut remaining_ancestry = PerTransaction::filled(FeeAndWeight::EMPTY);
    for position in graph.positions() {
        remaining_ancestry[position] = graph.fee_and_weight_of(graph.ancestors(position));
    }
    let mut order = Vec::with_capacity(graph.transaction_count());
    let mut remaining = graph.positions();
    while let Some(best) = best_ancestor_set(remaining, &remaining_ancestry, fallback_order) {
        let taken = graph.ancestors(best).intersection(remaining);
        append_topologically(graph, taken, fallback_order, &mut order);
        remaining = remaining.difference(taken);
        take_out_of_ancestries(graph, taken, remaining, &mut remaining_ancestry);
    }
    order
}

/// The transaction of `remaining` whose remaining ancestors go out next.
fn best_ancestor_set(
    remaining: TransactionSet,
    remaining_ancestry: &PerTransaction<FeeAndWeight>,
    fallback_order: &FallbackOrder,
) -> Option<TransactionPosition> {
    let mut best = remaining.first()?;
    for candidate in remaining {
        let by_rate_then_weight = compare_fee_rate_then_smaller_weight(
            remaining_ancestry[candidate],
            remaining_ancestry[best],
        );
        let by_fallback_order = fallback_order.compare(best, candidate);
        if by_rate_then_weight.then(by_fallback_order) == Ordering::Greater {
            best = candidate;
        }
    }
    Some(best)
}

/// Subtracts the fee and weight of `taken` from the ancestry of each transaction of
/// `remaining` that descends from it.
fn take_out_of_ancestries(
    graph: &DependencyGraph,
    taken: TransactionSet,
    remaining: TransactionSet,
    remaining_ancestry: &mut PerTransaction<FeeAndWeight>,
) {
    for position in remaining {
        let lost_ancestors = graph.ancestors(position).intersection(taken);
        if lost_ancestors.is_empty() {
            continue;
        }
        let lost = graph.fee_and_weight_of(lost_ancestors);
        remaining_ancestry[position] = remaining_ancestry[position].minus(lost);
    }
}

/// Appends `taken` to `order` in a topological order: fewer ancestors inside `taken` first,
/// then the fallback order.
fn append_topologically(
    graph: &DependencyGraph,
    taken: TransactionSet,
    fallback_order: &FallbackOrder,
    order: &mut Vec<TransactionPosition>,
) {
    let mut members: Vec<TransactionPosition> = taken.iter().collect();
    members.sort_by(|left, right| compare_inside_set(graph, taken, fallback_order, *left, *right));
    order.extend(members);
}

/// Orders two members of `taken`: the one with fewer ancestors inside `taken` first, then by
/// the fallback order. An ancestor always has fewer ancestors than its descendant.
fn compare_inside_set(
    graph: &DependencyGraph,
    taken: TransactionSet,
    fallback_order: &FallbackOrder,
    left: TransactionPosition,
    right: TransactionPosition,
) -> Ordering {
    let left_depth = graph.ancestors(left).intersection(taken).count();
    let right_depth = graph.ancestors(right).intersection(taken).count();
    let by_depth = left_depth.cmp(&right_depth);
    by_depth.then_with(|| fallback_order.compare(left, right))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunking::check_linearization;
    use crate::test_graphs::{graph, indices, order};

    #[test]
    fn passing_best_ancestor_set_goes_out_first_with_its_ancestors() {
        // 0 (fee 1) <- 1 (fee 9): ancestor set {0, 1} at rate 5; 2 (fee 4) alone at rate 4.
        let cluster = graph(&[(0, 1, 1, &[]), (1, 9, 1, &[0]), (2, 4, 1, &[])]);
        let ancestor_order = ancestor_set_order(&cluster, &FallbackOrder::by_position());
        assert_eq!(indices(&ancestor_order), vec![0, 1, 2]);
    }

    #[test]
    fn breaking_child_never_goes_out_before_its_poor_parent() {
        // The child alone is the richest, but its ancestor set {0, 1} (rate 25) carries the
        // parent at a loss, and loses to 2 (rate 30).
        let cluster = graph(&[(0, -50, 1, &[]), (1, 100, 1, &[0]), (2, 30, 1, &[])]);
        let ancestor_order = ancestor_set_order(&cluster, &FallbackOrder::by_position());
        assert_eq!(check_linearization(&cluster, &ancestor_order), Ok(()));
        assert_eq!(indices(&ancestor_order), vec![2, 0, 1]);
    }

    #[test]
    fn neutral_fallback_order_only_breaks_exact_ties() {
        let cluster = graph(&[(0, 2, 1, &[]), (1, 6, 1, &[]), (2, 2, 1, &[])]);
        let reversed = FallbackOrder::from_lowest_first(&cluster, &order(&[2, 1, 0])).unwrap();
        let by_position = ancestor_set_order(&cluster, &FallbackOrder::by_position());
        let by_reversed = ancestor_set_order(&cluster, &reversed);
        assert_eq!(indices(&by_position), vec![1, 0, 2]);
        assert_eq!(indices(&by_reversed), vec![1, 2, 0]);
    }

    #[test]
    fn inverse_taking_a_set_out_lowers_the_ancestry_of_its_descendants() {
        // 0 (fee 10) <- 1 (fee 0) <- 2 (fee 0), and 3 (fee 3) alone. {0} goes first at
        // rate 10; then 1 has lost 0 from its ancestry: 3 (rate 3) beats {1} (rate 0).
        let cluster = graph(&[
            (0, 10, 1, &[]),
            (1, 0, 1, &[0]),
            (2, 0, 1, &[1]),
            (3, 3, 1, &[]),
        ]);
        let ancestor_order = ancestor_set_order(&cluster, &FallbackOrder::by_position());
        assert_eq!(indices(&ancestor_order), vec![0, 3, 1, 2]);
    }

    #[test]
    fn derived_every_transaction_goes_out_once_in_a_topological_order() {
        let cluster = graph(&[
            (0, 3, 2, &[]),
            (1, 1, 1, &[0]),
            (2, 10, 3, &[0]),
            (3, 7, 1, &[1, 2]),
            (4, -2, 1, &[]),
            (5, 6, 1, &[4]),
        ]);
        let ancestor_order = ancestor_set_order(&cluster, &FallbackOrder::by_position());
        assert_eq!(check_linearization(&cluster, &ancestor_order), Ok(()));
    }
}
