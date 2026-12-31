// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Linearizations, their chunks, and fee-rate diagrams.
//!
//! A linearization is a topological order of a cluster. Its chunks are found the way nodes find
//! them: walking the order, a new chunk absorbs the previous one while its fee rate is strictly
//! higher. Equal-rate neighbours stay apart.

use std::cmp::Ordering;
use std::fmt;

use crate::fee_rate::{FeeAndWeight, FeeRateError, compare_fee_rates};
use crate::graph::DependencyGraph;
use crate::transaction_set::{TransactionPosition, TransactionSet};

/// One chunk: transactions mined together, and their total fee and weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Chunk {
    /// The transactions of the chunk.
    pub transactions: TransactionSet,
    /// Their total fee and weight.
    pub fee_and_weight: FeeAndWeight,
}

/// Why an order of positions is not a linearization of a graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinearizationError {
    /// A position of the order holds no transaction of the graph.
    UnknownTransaction {
        /// The position.
        position: TransactionPosition,
    },
    /// A position appears twice.
    DuplicateTransaction {
        /// The position.
        position: TransactionPosition,
    },
    /// A transaction comes before one of its ancestors.
    AncestorAfterDescendant {
        /// The transaction placed too early.
        descendant: TransactionPosition,
        /// One of its ancestors not yet placed.
        ancestor: TransactionPosition,
    },
    /// Some transactions of the graph are missing from the order.
    MissingTransactions {
        /// The transactions never placed.
        missing: TransactionSet,
    },
}

impl fmt::Display for LinearizationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownTransaction { position } => {
                write!(formatter, "position {position} holds no transaction")
            }
            Self::DuplicateTransaction { position } => {
                write!(formatter, "transaction {position} appears twice")
            }
            Self::AncestorAfterDescendant {
                descendant,
                ancestor,
            } => write!(
                formatter,
                "transaction {descendant} comes before its ancestor {ancestor}"
            ),
            Self::MissingTransactions { missing } => write!(
                formatter,
                "{} transactions of the cluster are missing",
                missing.count()
            ),
        }
    }
}

impl std::error::Error for LinearizationError {}

/// Checks that `order` places every transaction of `graph` once, after its ancestors.
///
/// # Errors
///
/// The first fault met, as a [`LinearizationError`].
pub fn check_linearization(
    graph: &DependencyGraph,
    order: &[TransactionPosition],
) -> Result<(), LinearizationError> {
    let mut placed = TransactionSet::EMPTY;
    for &position in order {
        if !graph.positions().contains(position) {
            return Err(LinearizationError::UnknownTransaction { position });
        }
        if placed.contains(position) {
            return Err(LinearizationError::DuplicateTransaction { position });
        }
        let strict_ancestors = graph
            .ancestors(position)
            .difference(TransactionSet::singleton(position));
        if let Some(ancestor) = strict_ancestors.difference(placed).first() {
            return Err(LinearizationError::AncestorAfterDescendant {
                descendant: position,
                ancestor,
            });
        }
        placed.insert(position);
    }
    let missing = graph.positions().difference(placed);
    if !missing.is_empty() {
        return Err(LinearizationError::MissingTransactions { missing });
    }
    Ok(())
}

/// The chunks of `order`, from the first mined to the last.
///
/// # Errors
///
/// The [`LinearizationError`] of [`check_linearization`]: the order is checked first, so
/// that every sum covers each transaction of the cluster at most once and stays within the
/// bounds of [`FeeAndWeight`].
pub fn chunk_linearization(
    graph: &DependencyGraph,
    order: &[TransactionPosition],
) -> Result<Vec<Chunk>, LinearizationError> {
    check_linearization(graph, order)?;
    Ok(chunk_valid_linearization(graph, order))
}

/// The chunks of `order`, which must be a linearization of `graph` (as the orders this
/// crate builds itself are).
pub(crate) fn chunk_valid_linearization(
    graph: &DependencyGraph,
    order: &[TransactionPosition],
) -> Vec<Chunk> {
    let mut chunks: Vec<Chunk> = Vec::with_capacity(order.len());
    for &position in order {
        let mut new_chunk = Chunk {
            transactions: TransactionSet::singleton(position),
            fee_and_weight: graph.fee_and_weight(position),
        };
        while let Some(previous) = chunks.last().copied() {
            let is_strictly_better =
                compare_fee_rates(new_chunk.fee_and_weight, previous.fee_and_weight)
                    == Ordering::Greater;
            if !is_strictly_better {
                break;
            }
            new_chunk = merge_chunks(previous, new_chunk);
            chunks.pop();
        }
        chunks.push(new_chunk);
    }
    chunks
}

fn merge_chunks(earlier: Chunk, later: Chunk) -> Chunk {
    Chunk {
        transactions: earlier.transactions.union(later.transactions),
        fee_and_weight: earlier.fee_and_weight.plus(later.fee_and_weight),
    }
}

/// How one fee-rate diagram compares to another, as functions of the weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramComparison {
    /// The same curve.
    Equal,
    /// Never below the other, and above it somewhere.
    Better,
    /// Never above the other, and below it somewhere.
    Worse,
    /// Above the other somewhere and below it elsewhere.
    Incomparable,
}

/// A fee-rate diagram: cumulative weight against cumulative fee at each chunk boundary,
/// starting at the origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeeRateDiagram {
    /// The boundaries, origin first, as cumulative (fee, weight).
    points: Vec<FeeAndWeight>,
}

impl FeeRateDiagram {
    /// The diagram of chunks given from the first mined, as another implementation lists
    /// them.
    ///
    /// # Errors
    ///
    /// [`FeeRateError`] when a running total leaves what 64 transactions can sum to
    /// ([`FeeAndWeight::set_total`]): such chunks are not those of one cluster.
    pub fn from_chunk_fee_rates(chunk_fee_rates: &[FeeAndWeight]) -> Result<Self, FeeRateError> {
        let mut points = Vec::with_capacity(chunk_fee_rates.len() + 1);
        let mut cumulative = FeeAndWeight::EMPTY;
        points.push(cumulative);
        for chunk in chunk_fee_rates {
            let fee_sats = cumulative.fee_sats().saturating_add(chunk.fee_sats());
            let weight_units = cumulative
                .weight_units()
                .saturating_add(chunk.weight_units());
            cumulative = FeeAndWeight::set_total(fee_sats, weight_units)?;
            points.push(cumulative);
        }
        Ok(Self { points })
    }

    /// The diagram of the chunks of `order`.
    ///
    /// # Errors
    ///
    /// The [`LinearizationError`] of [`check_linearization`].
    pub fn of_linearization(
        graph: &DependencyGraph,
        order: &[TransactionPosition],
    ) -> Result<Self, LinearizationError> {
        let chunks = chunk_linearization(graph, order)?;
        Ok(Self::of_chunks(&chunks))
    }

    /// The diagram of chunks this crate computed itself, which are those of one cluster.
    #[must_use]
    pub(crate) fn of_chunks(chunks: &[Chunk]) -> Self {
        let mut points = Vec::with_capacity(chunks.len() + 1);
        let mut cumulative = FeeAndWeight::EMPTY;
        points.push(cumulative);
        for chunk in chunks {
            cumulative = cumulative.plus(chunk.fee_and_weight);
            points.push(cumulative);
        }
        Self { points }
    }

    /// The chunk boundaries, origin first.
    #[must_use]
    pub fn points(&self) -> &[FeeAndWeight] {
        &self.points
    }

    /// Compares two diagrams as curves, at every boundary of either. Past its last point, the
    /// shorter diagram continues flat.
    #[must_use]
    pub fn compare(&self, other: &Self) -> DiagramComparison {
        let mut is_self_above_somewhere = false;
        let mut is_other_above_somewhere = false;
        let boundaries = self.points.iter().chain(other.points.iter());
        for boundary in boundaries {
            let weight_units = boundary.weight_units();
            let self_height = self.height_at(weight_units);
            let other_height = other.height_at(weight_units);
            match self_height.compare(other_height) {
                Ordering::Greater => is_self_above_somewhere = true,
                Ordering::Less => is_other_above_somewhere = true,
                Ordering::Equal => {}
            }
        }
        match (is_self_above_somewhere, is_other_above_somewhere) {
            (false, false) => DiagramComparison::Equal,
            (true, false) => DiagramComparison::Better,
            (false, true) => DiagramComparison::Worse,
            (true, true) => DiagramComparison::Incomparable,
        }
    }

    /// The height of the curve at `weight_units`, as an exact fraction.
    fn height_at(&self, weight_units: i64) -> Height {
        let mut previous = FeeAndWeight::EMPTY;
        for point in &self.points {
            if point.weight_units() >= weight_units {
                return interpolate(previous, *point, weight_units);
            }
            previous = *point;
        }
        Height {
            numerator: i128::from(previous.fee_sats()),
            denominator: 1,
        }
    }
}

/// An exact fraction `numerator / denominator`, with a positive denominator.
#[derive(Debug, Clone, Copy)]
struct Height {
    numerator: i128,
    denominator: i128,
}

impl Height {
    fn compare(self, other: Self) -> Ordering {
        let left = self.numerator * other.denominator;
        let right = other.numerator * self.denominator;
        left.cmp(&right)
    }
}

/// The height at `weight_units` on the segment from `start` to `end`, which spans it.
fn interpolate(start: FeeAndWeight, end: FeeAndWeight, weight_units: i64) -> Height {
    let span_weight_units = i128::from(end.weight_units() - start.weight_units());
    if span_weight_units == 0 {
        return Height {
            numerator: i128::from(end.fee_sats()),
            denominator: 1,
        };
    }
    let rise_sats = i128::from(end.fee_sats() - start.fee_sats());
    let run_weight_units = i128::from(weight_units - start.weight_units());
    Height {
        numerator: i128::from(start.fee_sats()) * span_weight_units + rise_sats * run_weight_units,
        denominator: span_weight_units,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::ClusterTransaction;

    fn position(index: usize) -> TransactionPosition {
        TransactionPosition::new(index).unwrap()
    }

    fn fee_and_weight(fee_sats: i64, weight_units: i64) -> FeeAndWeight {
        FeeAndWeight::transaction(fee_sats, weight_units).unwrap()
    }

    /// 0 (fee 1) is the parent of 1 (fee 9); 2 (fee 4) stands alone. Weight 1 each.
    fn parent_pays_for_child() -> DependencyGraph {
        let lone = |index: usize, fee_sats: i64, parents: TransactionSet| ClusterTransaction {
            position: position(index),
            fee_and_weight: fee_and_weight(fee_sats, 1),
            parents,
        };
        DependencyGraph::new(&[
            lone(0, 1, TransactionSet::EMPTY),
            lone(1, 9, TransactionSet::singleton(position(0))),
            lone(2, 4, TransactionSet::EMPTY),
        ])
        .unwrap()
    }

    fn order(indices: &[usize]) -> Vec<TransactionPosition> {
        indices.iter().map(|index| position(*index)).collect()
    }

    #[test]
    fn passing_child_pays_for_parent_merges_them_into_one_chunk() {
        let graph = parent_pays_for_child();
        let chunks = chunk_linearization(&graph, &order(&[0, 1, 2])).unwrap();
        assert_eq!(chunks.len(), 2);
        assert_eq!(
            chunks[0].fee_and_weight,
            graph.fee_and_weight_of(chunks[0].transactions)
        );
        assert_eq!(chunks[0].fee_and_weight.fee_sats(), 10);
        assert_eq!(chunks[1].fee_and_weight.fee_sats(), 4);
    }

    #[test]
    fn breaking_child_before_parent_is_refused() {
        let graph = parent_pays_for_child();
        assert_eq!(
            check_linearization(&graph, &order(&[1, 0, 2])),
            Err(LinearizationError::AncestorAfterDescendant {
                descendant: position(1),
                ancestor: position(0)
            })
        );
    }

    #[test]
    fn breaking_incomplete_duplicate_or_foreign_orders_are_refused() {
        let graph = parent_pays_for_child();
        assert_eq!(
            check_linearization(&graph, &order(&[0, 1])),
            Err(LinearizationError::MissingTransactions {
                missing: TransactionSet::singleton(position(2))
            })
        );
        assert_eq!(
            check_linearization(&graph, &order(&[0, 0, 1, 2])),
            Err(LinearizationError::DuplicateTransaction {
                position: position(0)
            })
        );
        assert_eq!(
            check_linearization(&graph, &order(&[0, 1, 2, 7])),
            Err(LinearizationError::UnknownTransaction {
                position: position(7)
            })
        );
    }

    #[test]
    fn breaking_order_repeating_a_transaction_is_refused_before_any_sum() {
        // A poor transaction then 5 000 copies of a rich one, each merging into the chunk
        // before it, would sum 64-bit fees past their limit at the 4 096th copy. The order is
        // checked first.
        let lone = |index: usize, fee_sats: i64, weight_units: i64| ClusterTransaction {
            position: position(index),
            fee_and_weight: FeeAndWeight::transaction(fee_sats, weight_units).unwrap(),
            parents: TransactionSet::EMPTY,
        };
        let graph = DependencyGraph::new(&[
            lone(0, 0, crate::fee_rate::MAX_TRANSACTION_WEIGHT_UNITS),
            lone(1, crate::fee_rate::MAX_TRANSACTION_FEE_SATS, 1),
        ])
        .unwrap();
        let mut repeated = vec![position(0)];
        repeated.extend(vec![position(1); 5_000]);
        let duplicate = LinearizationError::DuplicateTransaction {
            position: position(1),
        };
        assert_eq!(chunk_linearization(&graph, &repeated), Err(duplicate));
        assert_eq!(
            FeeRateDiagram::of_linearization(&graph, &repeated),
            Err(duplicate)
        );
    }

    #[test]
    fn breaking_chunk_rates_beyond_one_cluster_are_refused() {
        // Chunk totals given from outside would overflow, summed without bound: they stay
        // within what one cluster can hold.
        let heaviest_set_weight = 64 * crate::fee_rate::MAX_TRANSACTION_WEIGHT_UNITS;
        let largest_chunk = FeeAndWeight::set_total(
            64 * crate::fee_rate::MAX_TRANSACTION_FEE_SATS,
            heaviest_set_weight,
        )
        .unwrap();
        let too_many = vec![largest_chunk; 5_000];
        assert_eq!(
            FeeRateDiagram::from_chunk_fee_rates(&too_many),
            Err(FeeRateError::WeightOutOfRange {
                weight_units: 2 * heaviest_set_weight
            })
        );
    }

    #[test]
    fn neutral_equal_rate_neighbours_stay_separate_chunks_with_the_same_curve() {
        let separate =
            FeeRateDiagram::from_chunk_fee_rates(&[fee_and_weight(2, 1), fee_and_weight(4, 2)])
                .unwrap();
        let merged = FeeRateDiagram::from_chunk_fee_rates(&[fee_and_weight(6, 3)]).unwrap();
        assert_eq!(separate.points().len(), 3);
        assert_eq!(separate.compare(&merged), DiagramComparison::Equal);
    }

    #[test]
    fn inverse_better_one_way_is_worse_the_other_way() {
        let graph = parent_pays_for_child();
        let good = FeeRateDiagram::of_linearization(&graph, &order(&[0, 1, 2])).unwrap();
        let poor = FeeRateDiagram::of_linearization(&graph, &order(&[2, 0, 1])).unwrap();
        assert_eq!(good.compare(&poor), DiagramComparison::Better);
        assert_eq!(poor.compare(&good), DiagramComparison::Worse);
    }

    #[test]
    fn derived_crossing_diagrams_are_incomparable() {
        // A starts higher then falls below B: (2/1, then 0/3) against (1/1, then 3/3).
        let first =
            FeeRateDiagram::from_chunk_fee_rates(&[fee_and_weight(2, 1), fee_and_weight(0, 3)])
                .unwrap();
        let second =
            FeeRateDiagram::from_chunk_fee_rates(&[fee_and_weight(1, 1), fee_and_weight(3, 3)])
                .unwrap();
        assert_eq!(first.compare(&second), DiagramComparison::Incomparable);
    }

    #[test]
    fn derived_shorter_diagram_continues_flat() {
        let short = FeeRateDiagram::from_chunk_fee_rates(&[fee_and_weight(4, 2)]).unwrap();
        let longer_with_fee =
            FeeRateDiagram::from_chunk_fee_rates(&[fee_and_weight(4, 2), fee_and_weight(1, 1)])
                .unwrap();
        let longer_without_fee =
            FeeRateDiagram::from_chunk_fee_rates(&[fee_and_weight(4, 2), fee_and_weight(0, 1)])
                .unwrap();
        assert_eq!(longer_with_fee.compare(&short), DiagramComparison::Better);
        assert_eq!(longer_without_fee.compare(&short), DiagramComparison::Equal);
    }
}
