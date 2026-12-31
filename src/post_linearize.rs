// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Post-linearization: the pass mempools run on every linearization they keep.
//!
//! On an optimal linearization it leaves the chunks and the diagram as they are, and may change
//! the order inside chunks; matching the order nodes keep therefore needs the same pass.
//!
//! Written from the description of the algorithm: groups sit in a vector, and the transactions
//! of a group in a list linked forward.
//!
//! Two passes, the first from back to front, the second from front to back. A forward pass
//! walks the order and, for each transaction, appends a group holding it alone; then, while
//! the group just before it has a strictly lower fee rate, the two are merged (the earlier
//! group first) if the later one depends on the earlier, and swapped otherwise. The output
//! is the groups' transactions, group after group. A backward pass is the mirror image: it
//! walks the order from the back, a group depends on another when it has a descendant in it,
//! "lower fee rate" becomes "higher fee rate", and the output is read from the back.

use std::cmp::Ordering;

use crate::chunking::{LinearizationError, check_linearization};
use crate::fee_rate::{FeeAndWeight, compare_fee_rates};
use crate::graph::DependencyGraph;
use crate::transaction_set::{PerTransaction, TransactionPosition, TransactionSet};

/// The way a pass walks the order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PassDirection {
    /// From the last transaction to the first: dependencies are descendants.
    BackToFront,
    /// From the first transaction to the last: dependencies are ancestors.
    FrontToBack,
}

/// A run of transactions that the pass keeps together.
#[derive(Debug, Clone, Copy)]
struct Group {
    transactions: TransactionSet,
    /// Transactions any member depends on, in the pass's sense (ancestors or descendants).
    dependencies: TransactionSet,
    fee_and_weight: FeeAndWeight,
    /// The first and last members, in the pass's internal order.
    first: TransactionPosition,
    last: TransactionPosition,
}

/// `order` post-linearized.
///
/// # Errors
///
/// The [`LinearizationError`] of [`check_linearization`]: the order is checked first.
pub fn post_linearize(
    graph: &DependencyGraph,
    order: &[TransactionPosition],
) -> Result<Vec<TransactionPosition>, LinearizationError> {
    check_linearization(graph, order)?;
    Ok(post_linearize_valid(graph, order))
}

/// `order`, which must be a linearization of `graph`, post-linearized.
pub(crate) fn post_linearize_valid(
    graph: &DependencyGraph,
    order: &[TransactionPosition],
) -> Vec<TransactionPosition> {
    let after_backward_pass = run_pass(graph, order, PassDirection::BackToFront);
    run_pass(graph, &after_backward_pass, PassDirection::FrontToBack)
}

/// One pass over `order`, in `direction`.
fn run_pass(
    graph: &DependencyGraph,
    order: &[TransactionPosition],
    direction: PassDirection,
) -> Vec<TransactionPosition> {
    let mut groups: Vec<Group> = Vec::with_capacity(order.len());
    let mut next_in_group: PerTransaction<Option<TransactionPosition>> =
        PerTransaction::filled(None);
    let walk: Vec<TransactionPosition> = match direction {
        PassDirection::FrontToBack => order.to_vec(),
        PassDirection::BackToFront => order.iter().rev().copied().collect(),
    };
    for position in walk {
        groups.push(single_group(graph, position, direction));
        settle_last_group(&mut groups, &mut next_in_group, direction);
    }
    let mut internal_order = Vec::with_capacity(order.len());
    for group in &groups {
        let mut member = Some(group.first);
        while let Some(current) = member {
            internal_order.push(current);
            member = next_in_group[current];
        }
    }
    if direction == PassDirection::BackToFront {
        internal_order.reverse();
    }
    internal_order
}

fn single_group(
    graph: &DependencyGraph,
    position: TransactionPosition,
    direction: PassDirection,
) -> Group {
    let dependencies = match direction {
        PassDirection::FrontToBack => graph.ancestors(position),
        PassDirection::BackToFront => graph.descendants(position),
    };
    Group {
        transactions: TransactionSet::singleton(position),
        dependencies,
        fee_and_weight: graph.fee_and_weight(position),
        first: position,
        last: position,
    }
}

/// Moves the last group forward while the group before it is worse: merging into it when
/// it depends on it, swapping past it otherwise.
fn settle_last_group(
    groups: &mut Vec<Group>,
    next_in_group: &mut PerTransaction<Option<TransactionPosition>>,
    direction: PassDirection,
) {
    let mut current_index = groups.len().saturating_sub(1);
    while let Some(previous_index) = current_index.checked_sub(1) {
        let (Some(&previous), Some(&current)) =
            (groups.get(previous_index), groups.get(current_index))
        else {
            return;
        };
        if !is_worse_than(previous, current, direction) {
            return;
        }
        if current.dependencies.overlaps(previous.transactions) {
            next_in_group[previous.last] = Some(current.first);
            let merged = Group {
                transactions: previous.transactions.union(current.transactions),
                dependencies: previous.dependencies.union(current.dependencies),
                fee_and_weight: previous.fee_and_weight.plus(current.fee_and_weight),
                first: previous.first,
                last: current.last,
            };
            if let Some(slot) = groups.get_mut(previous_index) {
                *slot = merged;
            }
            groups.remove(current_index);
        } else {
            groups.swap(previous_index, current_index);
        }
        current_index = previous_index;
    }
}

/// Whether `previous` must give way to `current`: a strictly lower fee rate in a forward
/// pass, a strictly higher one in a backward pass.
fn is_worse_than(previous: Group, current: Group, direction: PassDirection) -> bool {
    let comparison = compare_fee_rates(previous.fee_and_weight, current.fee_and_weight);
    match direction {
        PassDirection::FrontToBack => comparison == Ordering::Less,
        PassDirection::BackToFront => comparison == Ordering::Greater,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunking::chunk_linearization;
    use crate::test_graphs::{graph, order, position};

    #[test]
    fn passing_richer_independent_transaction_moves_ahead_of_a_poorer_one() {
        // 0 (fee 1) and 1 (fee 5), independent: the forward pass swaps them.
        let cluster = graph(&[(0, 1, 1, &[]), (1, 5, 1, &[])]);
        assert_eq!(
            post_linearize(&cluster, &order(&[0, 1])),
            Ok(order(&[1, 0]))
        );
    }

    #[test]
    fn breaking_order_that_is_not_a_linearization_is_refused() {
        let cluster = graph(&[(0, 1, 1, &[]), (1, 5, 1, &[0])]);
        assert_eq!(
            post_linearize(&cluster, &order(&[1, 0])),
            Err(LinearizationError::AncestorAfterDescendant {
                descendant: position(1),
                ancestor: position(0)
            })
        );
    }

    #[test]
    fn neutral_child_never_moves_ahead_of_its_parent() {
        // 0 (fee 1) <- 1 (fee 9): the child is richer but depends on its parent.
        let cluster = graph(&[(0, 1, 1, &[]), (1, 9, 1, &[0])]);
        assert_eq!(
            post_linearize(&cluster, &order(&[0, 1])),
            Ok(order(&[0, 1]))
        );
    }

    #[test]
    fn inverse_post_linearizing_twice_changes_nothing_more_on_these_shapes() {
        let cluster = graph(&[
            (0, 3, 2, &[]),
            (1, 1, 1, &[0]),
            (2, 10, 3, &[0]),
            (3, 7, 1, &[1, 2]),
            (4, 6, 1, &[]),
        ]);
        let once = post_linearize(&cluster, &order(&[0, 1, 2, 3, 4])).unwrap();
        assert_eq!(post_linearize(&cluster, &once).unwrap(), once);
    }

    #[test]
    fn derived_result_is_a_linearization_at_least_as_good_as_its_input() {
        let cluster = graph(&[
            (0, 3, 2, &[]),
            (1, 1, 1, &[0]),
            (2, 10, 3, &[0]),
            (3, 7, 1, &[1, 2]),
            (4, 6, 1, &[]),
        ]);
        let input = order(&[0, 1, 2, 3, 4]);
        let output = post_linearize(&cluster, &input).unwrap();
        assert_eq!(check_linearization(&cluster, &output), Ok(()));
        let before = crate::chunking::FeeRateDiagram::of_linearization(&cluster, &input).unwrap();
        let after = crate::chunking::FeeRateDiagram::of_linearization(&cluster, &output).unwrap();
        assert!(matches!(
            after.compare(&before),
            crate::chunking::DiagramComparison::Better | crate::chunking::DiagramComparison::Equal
        ));
        assert!(chunk_linearization(&cluster, &output).is_ok());
    }
}
