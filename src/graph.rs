// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The dependency graph of one cluster: each transaction's fee and weight, and who depends
//! on whom.
//!
//! The graph keeps, for every transaction, its ancestors and descendants (both including
//! itself) and its direct parents once implied dependencies are removed. It is acyclic by
//! construction: [`DependencyGraph::new`] refuses a cycle.

use std::fmt;

use crate::fee_rate::{FeeAndWeight, FeeRateError};
use crate::transaction_set::{
    MAX_CLUSTER_TRANSACTIONS, PerTransaction, TransactionPosition, TransactionSet,
};

/// One transaction of a cluster, as given to [`DependencyGraph::new`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClusterTransaction {
    /// Where the transaction sits in the cluster.
    pub position: TransactionPosition,
    /// Its fee and weight.
    pub fee_and_weight: FeeAndWeight,
    /// The transactions it spends from. Ancestors of parents may be listed too: they are
    /// implied either way.
    pub parents: TransactionSet,
}

/// Why a list of transactions is not a valid cluster graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphError {
    /// Two transactions claim the same position.
    DuplicatePosition {
        /// The position claimed twice.
        position: TransactionPosition,
    },
    /// A transaction depends on a position that holds no transaction.
    UnknownParent {
        /// The dependent transaction.
        child: TransactionPosition,
        /// The missing parent.
        parent: TransactionPosition,
    },
    /// A transaction lists itself as its own parent.
    SelfDependency {
        /// The transaction.
        position: TransactionPosition,
    },
    /// A list names a transaction no cluster can hold: positions go from 0 to 63.
    PositionOutOfRange {
        /// The index named.
        index: usize,
    },
    /// The dependencies form a cycle: no topological order exists.
    DependencyCycle {
        /// The transactions on or behind the cycle, which no order can place.
        unplaceable: TransactionSet,
    },
    /// The fee and the weight are not those of one transaction: a total, or those of no transaction at
    /// all. Without weight there is no rate, and the order of all the others would be lost.
    NotOneTransaction {
        /// The transaction.
        position: TransactionPosition,
        /// What is out of bounds.
        error: FeeRateError,
    },
}

impl fmt::Display for GraphError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicatePosition { position } => {
                write!(formatter, "two transactions claim position {position}")
            }
            Self::UnknownParent { child, parent } => write!(
                formatter,
                "transaction {child} depends on position {parent}, which holds no transaction"
            ),
            Self::SelfDependency { position } => {
                write!(formatter, "transaction {position} lists itself as a parent")
            }
            Self::PositionOutOfRange { index } => write!(
                formatter,
                "transaction {index} is outside a cluster, which holds {MAX_CLUSTER_TRANSACTIONS} at most"
            ),
            Self::DependencyCycle { unplaceable } => write!(
                formatter,
                "the dependencies form a cycle: {} transactions cannot be ordered",
                unplaceable.count()
            ),
            Self::NotOneTransaction { position, error } => {
                write!(formatter, "transaction {position}: {error}")
            }
        }
    }
}

impl std::error::Error for GraphError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NotOneTransaction { error, .. } => Some(error),
            Self::DuplicatePosition { .. }
            | Self::UnknownParent { .. }
            | Self::SelfDependency { .. }
            | Self::PositionOutOfRange { .. }
            | Self::DependencyCycle { .. } => None,
        }
    }
}

/// The dependency graph of one cluster, acyclic by construction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyGraph {
    positions: TransactionSet,
    fee_and_weight: PerTransaction<FeeAndWeight>,
    /// For each transaction, its ancestors, itself included.
    ancestors: PerTransaction<TransactionSet>,
    /// For each transaction, its descendants, itself included.
    descendants: PerTransaction<TransactionSet>,
    /// For each transaction, its parents that no other ancestor already implies.
    reduced_parents: PerTransaction<TransactionSet>,
}

impl DependencyGraph {
    /// Builds the graph of `transactions`, given in any order.
    ///
    /// # Errors
    ///
    /// [`GraphError`] when two transactions share a position, a parent is missing or is
    /// the transaction itself, the dependencies form a cycle, or a fee and a weight are not
    /// those of one transaction ([`FeeAndWeight::transaction`]).
    pub fn new(transactions: &[ClusterTransaction]) -> Result<Self, GraphError> {
        let positions = collect_positions(transactions)?;
        check_parents(transactions, positions)?;
        check_fees_and_weights(transactions)?;
        let mut direct_parents = PerTransaction::filled(TransactionSet::EMPTY);
        let mut fee_and_weight = PerTransaction::filled(FeeAndWeight::EMPTY);
        for transaction in transactions {
            direct_parents[transaction.position] = transaction.parents;
            fee_and_weight[transaction.position] = transaction.fee_and_weight;
        }
        let ancestors = compute_ancestors(positions, &direct_parents)?;
        let descendants = compute_descendants(positions, &ancestors);
        let reduced_parents = compute_reduced_parents(positions, &ancestors, &descendants);
        Ok(Self {
            positions,
            fee_and_weight,
            ancestors,
            descendants,
            reduced_parents,
        })
    }

    /// Builds the graph of `transactions`, each given with the indices of its parents in the
    /// same list. The first one is at position 0, the next at 1, and so on.
    ///
    /// # Errors
    ///
    /// As [`DependencyGraph::new`], and [`GraphError::PositionOutOfRange`] for the index of a
    /// transaction or of a parent above 63.
    pub fn of_list(transactions: &[(FeeAndWeight, &[usize])]) -> Result<Self, GraphError> {
        let position_of = |index: usize| {
            TransactionPosition::new(index).ok_or(GraphError::PositionOutOfRange { index })
        };
        let mut placed = Vec::with_capacity(transactions.len());
        for (index, (fee_and_weight, parent_indices)) in transactions.iter().enumerate() {
            let mut parents = TransactionSet::EMPTY;
            for parent_index in *parent_indices {
                parents.insert(position_of(*parent_index)?);
            }
            placed.push(ClusterTransaction {
                position: position_of(index)?,
                fee_and_weight: *fee_and_weight,
                parents,
            });
        }
        DependencyGraph::new(&placed)
    }

    /// The positions that hold a transaction.
    #[must_use]
    pub fn positions(&self) -> TransactionSet {
        self.positions
    }

    /// How many transactions the cluster holds.
    #[must_use]
    pub fn transaction_count(&self) -> usize {
        self.positions.count()
    }

    /// The fee and weight of the transaction at `position` (empty if none is there).
    #[must_use]
    pub fn fee_and_weight(&self, position: TransactionPosition) -> FeeAndWeight {
        self.fee_and_weight[position]
    }

    /// The ancestors of the transaction at `position`, itself included.
    #[must_use]
    pub fn ancestors(&self, position: TransactionPosition) -> TransactionSet {
        self.ancestors[position]
    }

    /// The descendants of the transaction at `position`, itself included.
    #[must_use]
    pub fn descendants(&self, position: TransactionPosition) -> TransactionSet {
        self.descendants[position]
    }

    /// The parents of the transaction at `position` that no other ancestor implies.
    #[must_use]
    pub fn reduced_parents(&self, position: TransactionPosition) -> TransactionSet {
        self.reduced_parents[position]
    }

    /// The total fee and weight of `set`.
    #[must_use]
    pub fn fee_and_weight_of(&self, set: TransactionSet) -> FeeAndWeight {
        let mut total = FeeAndWeight::EMPTY;
        for position in set {
            total = total.plus(self.fee_and_weight[position]);
        }
        total
    }

    /// The ancestors of every transaction of `set`, `set` included.
    #[must_use]
    pub fn ancestors_of(&self, set: TransactionSet) -> TransactionSet {
        let mut all_ancestors = TransactionSet::EMPTY;
        for position in set {
            all_ancestors = all_ancestors.union(self.ancestors[position]);
        }
        all_ancestors
    }

    /// The transactions, each with its reduced parents, from the lowest position.
    #[must_use]
    pub fn transactions(&self) -> Vec<ClusterTransaction> {
        let mut transactions = Vec::with_capacity(self.transaction_count());
        for position in self.positions {
            transactions.push(ClusterTransaction {
                position,
                fee_and_weight: self.fee_and_weight[position],
                parents: self.reduced_parents[position],
            });
        }
        transactions
    }
}

/// The set of positions used, refusing a position claimed twice.
fn collect_positions(transactions: &[ClusterTransaction]) -> Result<TransactionSet, GraphError> {
    let mut positions = TransactionSet::EMPTY;
    for transaction in transactions {
        if positions.contains(transaction.position) {
            return Err(GraphError::DuplicatePosition {
                position: transaction.position,
            });
        }
        positions.insert(transaction.position);
    }
    Ok(positions)
}

/// Refuses a parent that is the transaction itself or holds no transaction.
fn check_parents(
    transactions: &[ClusterTransaction],
    positions: TransactionSet,
) -> Result<(), GraphError> {
    for transaction in transactions {
        if transaction.parents.contains(transaction.position) {
            return Err(GraphError::SelfDependency {
                position: transaction.position,
            });
        }
        let missing_parents = transaction.parents.difference(positions);
        if let Some(parent) = missing_parents.first() {
            return Err(GraphError::UnknownParent {
                child: transaction.position,
                parent,
            });
        }
    }
    Ok(())
}

/// Refuses what is not the fee and the weight of one transaction: the sums of a cluster are exact, and its
/// rates have an order, within these bounds alone.
fn check_fees_and_weights(transactions: &[ClusterTransaction]) -> Result<(), GraphError> {
    for transaction in transactions {
        let given = transaction.fee_and_weight;
        FeeAndWeight::transaction(given.fee_sats(), given.weight_units()).map_err(|error| {
            GraphError::NotOneTransaction {
                position: transaction.position,
                error,
            }
        })?;
    }
    Ok(())
}

/// Ancestor sets, built in topological order: a transaction is placed once all its parents
/// are. What can never be placed is on or behind a cycle.
fn compute_ancestors(
    positions: TransactionSet,
    direct_parents: &PerTransaction<TransactionSet>,
) -> Result<PerTransaction<TransactionSet>, GraphError> {
    let mut ancestors = PerTransaction::filled(TransactionSet::EMPTY);
    let mut placed = TransactionSet::EMPTY;
    loop {
        let unplaced = positions.difference(placed);
        if unplaced.is_empty() {
            return Ok(ancestors);
        }
        let mut placed_this_round = TransactionSet::EMPTY;
        for position in unplaced {
            let parents = direct_parents[position];
            if !parents.is_subset_of(placed) {
                continue;
            }
            let mut own_ancestors = TransactionSet::singleton(position);
            for parent in parents {
                own_ancestors = own_ancestors.union(ancestors[parent]);
            }
            ancestors[position] = own_ancestors;
            placed_this_round.insert(position);
        }
        if placed_this_round.is_empty() {
            return Err(GraphError::DependencyCycle {
                unplaceable: unplaced,
            });
        }
        placed = placed.union(placed_this_round);
    }
}

/// Descendant sets, read off the ancestor sets.
fn compute_descendants(
    positions: TransactionSet,
    ancestors: &PerTransaction<TransactionSet>,
) -> PerTransaction<TransactionSet> {
    let mut descendants = PerTransaction::filled(TransactionSet::EMPTY);
    for child in positions {
        for ancestor in ancestors[child] {
            descendants[ancestor].insert(child);
        }
    }
    descendants
}

/// For each transaction, the strict ancestors that are not ancestors of another strict
/// ancestor: the edges of the transitive reduction.
fn compute_reduced_parents(
    positions: TransactionSet,
    ancestors: &PerTransaction<TransactionSet>,
    descendants: &PerTransaction<TransactionSet>,
) -> PerTransaction<TransactionSet> {
    let mut reduced_parents = PerTransaction::filled(TransactionSet::EMPTY);
    for position in positions {
        let strict_ancestors = ancestors[position].difference(TransactionSet::singleton(position));
        for candidate in strict_ancestors {
            let descendants_among_ancestors = descendants[candidate].intersection(strict_ancestors);
            if descendants_among_ancestors == TransactionSet::singleton(candidate) {
                reduced_parents[position].insert(candidate);
            }
        }
    }
    reduced_parents
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(index: usize) -> TransactionPosition {
        TransactionPosition::new(index).unwrap()
    }

    fn set(indices: &[usize]) -> TransactionSet {
        indices.iter().map(|index| position(*index)).collect()
    }

    fn transaction(index: usize, fee_sats: i64, parents: &[usize]) -> ClusterTransaction {
        ClusterTransaction {
            position: position(index),
            fee_and_weight: FeeAndWeight::transaction(fee_sats, 1).unwrap(),
            parents: set(parents),
        }
    }

    fn paying(fee_sats: i64) -> FeeAndWeight {
        FeeAndWeight::transaction(fee_sats, 1).unwrap()
    }

    #[test]
    fn inverse_a_list_gives_the_graph_of_its_transactions() {
        let listed = DependencyGraph::of_list(&[
            (paying(1), &[]),
            (paying(2), &[0]),
            (paying(3), &[0]),
            (paying(4), &[1, 2, 0]),
        ]);
        assert_eq!(listed, Ok(diamond()));
    }

    #[test]
    fn breaking_a_list_that_names_a_transaction_outside_a_cluster_is_refused() {
        let far_parent = DependencyGraph::of_list(&[(paying(1), &[64])]);
        assert_eq!(
            far_parent,
            Err(GraphError::PositionOutOfRange { index: 64 })
        );
        let alone: (FeeAndWeight, &[usize]) = (paying(1), &[]);
        assert!(DependencyGraph::of_list(&[alone; 64]).is_ok());
        assert_eq!(
            DependencyGraph::of_list(&[alone; 65]),
            Err(GraphError::PositionOutOfRange { index: 64 })
        );
    }

    /// 0 <- 1 <- 3, 0 <- 2 <- 3, and 3 also lists 0 (implied): a diamond.
    fn diamond() -> DependencyGraph {
        DependencyGraph::new(&[
            transaction(3, 4, &[1, 2, 0]),
            transaction(0, 1, &[]),
            transaction(1, 2, &[0]),
            transaction(2, 3, &[0]),
        ])
        .unwrap()
    }

    #[test]
    fn passing_diamond_has_its_ancestors_and_descendants() {
        let graph = diamond();
        assert_eq!(graph.ancestors(position(3)), set(&[0, 1, 2, 3]));
        assert_eq!(graph.descendants(position(0)), set(&[0, 1, 2, 3]));
        assert_eq!(graph.descendants(position(1)), set(&[1, 3]));
        assert_eq!(graph.transaction_count(), 4);
    }

    #[test]
    fn breaking_cycle_is_refused_with_the_transactions_it_blocks() {
        let result = DependencyGraph::new(&[
            transaction(0, 1, &[2]),
            transaction(1, 1, &[0]),
            transaction(2, 1, &[1]),
            transaction(3, 1, &[]),
        ]);
        assert_eq!(
            result,
            Err(GraphError::DependencyCycle {
                unplaceable: set(&[0, 1, 2])
            })
        );
    }

    #[test]
    fn breaking_missing_parent_is_refused() {
        let result = DependencyGraph::new(&[transaction(0, 1, &[5])]);
        assert_eq!(
            result,
            Err(GraphError::UnknownParent {
                child: position(0),
                parent: position(5)
            })
        );
    }

    #[test]
    fn breaking_self_dependency_and_duplicate_position_are_refused() {
        assert_eq!(
            DependencyGraph::new(&[transaction(4, 1, &[4])]),
            Err(GraphError::SelfDependency {
                position: position(4)
            })
        );
        assert_eq!(
            DependencyGraph::new(&[transaction(2, 1, &[]), transaction(2, 5, &[])]),
            Err(GraphError::DuplicatePosition {
                position: position(2)
            })
        );
    }

    #[test]
    fn neutral_implied_parent_does_not_change_the_graph() {
        let without_implied = DependencyGraph::new(&[
            transaction(0, 1, &[]),
            transaction(1, 2, &[0]),
            transaction(2, 3, &[0]),
            transaction(3, 4, &[1, 2]),
        ])
        .unwrap();
        assert_eq!(without_implied, diamond());
    }

    #[test]
    fn inverse_transactions_rebuild_the_same_graph() {
        let graph = diamond();
        let rebuilt = DependencyGraph::new(&graph.transactions()).unwrap();
        assert_eq!(rebuilt, graph);
    }

    #[test]
    fn derived_reduced_parents_drop_the_implied_dependency() {
        let graph = diamond();
        assert_eq!(graph.reduced_parents(position(3)), set(&[1, 2]));
        assert_eq!(graph.reduced_parents(position(0)), TransactionSet::EMPTY);
    }

    #[test]
    fn derived_holes_between_positions_are_kept() {
        let graph =
            DependencyGraph::new(&[transaction(9, 1, &[]), transaction(40, 2, &[9])]).unwrap();
        assert_eq!(graph.positions(), set(&[9, 40]));
        assert_eq!(graph.fee_and_weight_of(set(&[9, 40])).fee_sats(), 3);
        assert!(graph.fee_and_weight(position(10)).is_empty());
    }
}
