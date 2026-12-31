// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Fee and weight of a transaction or of a set of transactions, and exact fee-rate comparison.
//!
//! A fee rate is the ratio of two integers. It is never divided: two rates compare by cross
//! multiplication in 128 bits, which is exact for every value this crate accepts.
//!
//! The bounds hold every real transaction, and keep the sums of a whole cluster exact. A
//! mempool can hand more: a fee raised by hand without limit (`prioritisetransaction`), or a
//! weight adjusted for signature operations. Such a transaction is refused here with
//! [`FeeRateError`]: the caller clamps it, or keeps it out of clusters.

use std::cmp::Ordering;
use std::fmt;

#[cfg(test)]
use crate::transaction_set::MAX_CLUSTER_TRANSACTIONS;

/// [`crate::transaction_set::MAX_CLUSTER_TRANSACTIONS`] as a signed count, for the bounds of
/// set totals (test `derived_largest_set_matches_the_cluster_limit`).
const LARGEST_SET_TRANSACTIONS: i64 = 64;

/// Lowest fee a transaction may carry, in satoshis (negative fees come from fee deltas). 52
/// bits with the sign, more than the 21 million bitcoin.
pub const MIN_TRANSACTION_FEE_SATS: i64 = -(1_i64 << 51);

/// Highest fee a transaction may carry, in satoshis (as many bits as the lowest).
pub const MAX_TRANSACTION_FEE_SATS: i64 = (1_i64 << 51) - 1;

/// Highest weight of one transaction: 22 bits, more than the weight limit of a block.
pub const MAX_TRANSACTION_WEIGHT_UNITS: i64 = 0x3F_FFFF;

/// Highest weight of all the transactions of a cluster together.
const MAX_SET_WEIGHT_UNITS: i64 = LARGEST_SET_TRANSACTIONS * MAX_TRANSACTION_WEIGHT_UNITS;

/// Lowest fee that all the transactions of a cluster may carry together, in satoshis.
const MIN_SET_FEE_SATS: i64 = LARGEST_SET_TRANSACTIONS * MIN_TRANSACTION_FEE_SATS;

/// Highest fee that all the transactions of a cluster may carry together, in satoshis.
const MAX_SET_FEE_SATS: i64 = LARGEST_SET_TRANSACTIONS * MAX_TRANSACTION_FEE_SATS;

/// Why a fee and weight cannot describe a transaction, nor all those of a cluster together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeRateError {
    /// A transaction weighs at least one unit, and at most [`MAX_TRANSACTION_WEIGHT_UNITS`]; a set, 64 times
    /// as much. Whoever fills a block refuses with the same words one that no block holds, a little below.
    WeightOutOfRange {
        /// The weight given.
        weight_units: i64,
    },
    /// The fee is outside [`MIN_TRANSACTION_FEE_SATS`] to [`MAX_TRANSACTION_FEE_SATS`]; that of a set, outside
    /// 64 times these.
    FeeOutOfRange {
        /// The fee given.
        fee_sats: i64,
    },
}

impl fmt::Display for FeeRateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WeightOutOfRange { weight_units }
                if (1..=MAX_TRANSACTION_WEIGHT_UNITS).contains(weight_units) =>
            {
                write!(
                    formatter,
                    "weight {weight_units} is more than a block holds"
                )
            }
            Self::WeightOutOfRange { weight_units } => write!(
                formatter,
                "weight {weight_units} is outside 1 to {MAX_TRANSACTION_WEIGHT_UNITS} units for a transaction, \
                 1 to {MAX_SET_WEIGHT_UNITS} for a cluster"
            ),
            Self::FeeOutOfRange { fee_sats } => write!(
                formatter,
                "fee {fee_sats} is outside {MIN_TRANSACTION_FEE_SATS} to {MAX_TRANSACTION_FEE_SATS} sats for a \
                 transaction, {MIN_SET_FEE_SATS} to {MAX_SET_FEE_SATS} for a cluster"
            ),
        }
    }
}

impl std::error::Error for FeeRateError {}

/// The fee and the weight of a transaction or of a set of transactions of one cluster.
///
/// The fields are private: a value is either one transaction, checked by
/// [`FeeAndWeight::transaction`], or a sum over transactions of one cluster, which may be none
/// ([`FeeAndWeight::is_empty`]). Both have this type, and a cluster is made of the first kind
/// only: [`DependencyGraph::new`](crate::graph::DependencyGraph::new) looks. A cluster holds
/// at most 64 transactions, so a sum stays within 2^57 satoshis and 2^28 weight units, and a
/// cross product within 2^85: the plain additions here and the 128-bit products in
/// [`compare_fee_rates`] cannot overflow (test `derived_largest_cluster_sums_and_products_fit`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FeeAndWeight {
    fee_sats: i64,
    weight_units: i64,
}

impl FeeAndWeight {
    /// The empty set: no fee, no weight, and so no rate. Nobody makes one from outside.
    pub(crate) const EMPTY: Self = Self {
        fee_sats: 0,
        weight_units: 0,
    };

    /// The fee and weight of one transaction, checked against the bounds of this module.
    ///
    /// # Errors
    ///
    /// [`FeeRateError::WeightOutOfRange`] or [`FeeRateError::FeeOutOfRange`].
    pub fn transaction(fee_sats: i64, weight_units: i64) -> Result<Self, FeeRateError> {
        if !(1..=MAX_TRANSACTION_WEIGHT_UNITS).contains(&weight_units) {
            return Err(FeeRateError::WeightOutOfRange { weight_units });
        }
        if !(MIN_TRANSACTION_FEE_SATS..=MAX_TRANSACTION_FEE_SATS).contains(&fee_sats) {
            return Err(FeeRateError::FeeOutOfRange { fee_sats });
        }
        Ok(Self {
            fee_sats,
            weight_units,
        })
    }

    /// The total of a set of at most 64 transactions, given from outside (a chunk listed by
    /// another implementation), checked against what 64 transactions can sum to.
    ///
    /// # Errors
    ///
    /// [`FeeRateError::WeightOutOfRange`] or [`FeeRateError::FeeOutOfRange`] beyond 64
    /// times the bounds of one transaction.
    pub fn set_total(fee_sats: i64, weight_units: i64) -> Result<Self, FeeRateError> {
        if !(1..=MAX_SET_WEIGHT_UNITS).contains(&weight_units) {
            return Err(FeeRateError::WeightOutOfRange { weight_units });
        }
        if !(MIN_SET_FEE_SATS..=MAX_SET_FEE_SATS).contains(&fee_sats) {
            return Err(FeeRateError::FeeOutOfRange { fee_sats });
        }
        Ok(Self {
            fee_sats,
            weight_units,
        })
    }

    /// The fee, in satoshis.
    #[must_use]
    pub fn fee_sats(self) -> i64 {
        self.fee_sats
    }

    /// The weight, in weight units.
    #[must_use]
    pub fn weight_units(self) -> i64 {
        self.weight_units
    }

    /// Whether this is the sum of no transaction (no fee, no weight), as at the start of a
    /// [`FeeRateDiagram`](crate::chunking::FeeRateDiagram).
    #[must_use]
    pub fn is_empty(self) -> bool {
        self == Self::EMPTY
    }

    /// The sum of two disjoint sets of the same cluster.
    #[must_use]
    pub(crate) fn plus(self, other: Self) -> Self {
        Self {
            fee_sats: self.fee_sats + other.fee_sats,
            weight_units: self.weight_units + other.weight_units,
        }
    }

    /// What remains of `self` without `part`, a subset of it in the same cluster.
    #[must_use]
    pub(crate) fn minus(self, part: Self) -> Self {
        Self {
            fee_sats: self.fee_sats - part.fee_sats,
            weight_units: self.weight_units - part.weight_units,
        }
    }
}

impl fmt::Display for FeeAndWeight {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}/{}", self.fee_sats, self.weight_units)
    }
}

/// Compares the fee rates `left.fee / left.weight` and `right.fee / right.weight` exactly.
///
/// Equal rates of different weights compare equal. The sum of no transaction
/// ([`FeeAndWeight::is_empty`]) has no rate, and compares equal to any other: leave it out of
/// what you sort.
#[must_use]
pub fn compare_fee_rates(left: FeeAndWeight, right: FeeAndWeight) -> Ordering {
    let left_cross = i128::from(left.fee_sats) * i128::from(right.weight_units);
    let right_cross = i128::from(right.fee_sats) * i128::from(left.weight_units);
    left_cross.cmp(&right_cross)
}

/// Orders by fee rate, then the smaller weight first. `Greater` means `left` comes first.
#[must_use]
pub fn compare_fee_rate_then_smaller_weight(left: FeeAndWeight, right: FeeAndWeight) -> Ordering {
    compare_fee_rates(left, right).then_with(|| right.weight_units.cmp(&left.weight_units))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn transaction(fee_sats: i64, weight_units: i64) -> FeeAndWeight {
        FeeAndWeight::transaction(fee_sats, weight_units).unwrap()
    }

    #[test]
    fn derived_largest_set_matches_the_cluster_limit() {
        assert_eq!(
            usize::try_from(LARGEST_SET_TRANSACTIONS).unwrap(),
            MAX_CLUSTER_TRANSACTIONS
        );
    }

    #[test]
    fn derived_the_bounds_of_a_transaction_are_52_bits_of_fee_and_22_bits_of_weight() {
        assert_eq!(MIN_TRANSACTION_FEE_SATS, -2_251_799_813_685_248);
        assert_eq!(MAX_TRANSACTION_FEE_SATS, 2_251_799_813_685_247);
        assert_eq!(MAX_TRANSACTION_WEIGHT_UNITS, 4_194_303);
    }

    #[test]
    fn derived_a_fee_and_weight_reads_as_fee_over_weight() {
        assert_eq!(transaction(-250, 561).to_string(), "-250/561");
    }

    #[test]
    fn neutral_only_the_total_without_fee_nor_weight_is_empty() {
        assert!(FeeAndWeight::EMPTY.is_empty());
        assert!(!transaction(0, 1).is_empty());
    }

    #[test]
    fn inverse_taking_a_part_away_leaves_the_other_part() {
        let parent = transaction(-7, 3);
        let child = transaction(11, 5);
        let both = parent.plus(child);
        assert_eq!(both.minus(parent), child);
        assert_eq!(both.minus(child), parent);
    }

    #[test]
    fn passing_higher_fee_per_unit_compares_greater() {
        assert_eq!(
            compare_fee_rates(transaction(3, 2), transaction(1, 1)),
            Ordering::Greater
        );
        assert_eq!(
            compare_fee_rates(transaction(-1, 1), transaction(0, 5)),
            Ordering::Less
        );
    }

    #[test]
    fn breaking_zero_weight_is_refused() {
        assert_eq!(
            FeeAndWeight::transaction(10, 0),
            Err(FeeRateError::WeightOutOfRange { weight_units: 0 })
        );
    }

    #[test]
    fn breaking_weight_above_the_corpus_bound_is_refused() {
        let too_heavy = MAX_TRANSACTION_WEIGHT_UNITS + 1;
        assert_eq!(
            FeeAndWeight::transaction(10, too_heavy),
            Err(FeeRateError::WeightOutOfRange {
                weight_units: too_heavy
            })
        );
    }

    #[test]
    fn breaking_fee_outside_the_corpus_bounds_is_refused() {
        assert_eq!(
            FeeAndWeight::transaction(MAX_TRANSACTION_FEE_SATS + 1, 1),
            Err(FeeRateError::FeeOutOfRange {
                fee_sats: MAX_TRANSACTION_FEE_SATS + 1
            })
        );
        assert_eq!(
            FeeAndWeight::transaction(MIN_TRANSACTION_FEE_SATS - 1, 1),
            Err(FeeRateError::FeeOutOfRange {
                fee_sats: MIN_TRANSACTION_FEE_SATS - 1
            })
        );
    }

    #[test]
    fn breaking_set_total_beyond_sixty_four_transactions_is_refused() {
        let heaviest_set = 64 * MAX_TRANSACTION_WEIGHT_UNITS;
        assert!(FeeAndWeight::set_total(64 * MAX_TRANSACTION_FEE_SATS, heaviest_set).is_ok());
        assert!(FeeAndWeight::set_total(64 * MIN_TRANSACTION_FEE_SATS, 1).is_ok());
        assert_eq!(
            FeeAndWeight::set_total(1, heaviest_set + 1),
            Err(FeeRateError::WeightOutOfRange {
                weight_units: heaviest_set + 1
            })
        );
        assert_eq!(
            FeeAndWeight::set_total(64 * MIN_TRANSACTION_FEE_SATS - 1, 1),
            Err(FeeRateError::FeeOutOfRange {
                fee_sats: 64 * MIN_TRANSACTION_FEE_SATS - 1
            })
        );
    }

    /// A total weighs at least one unit, as a transaction does.
    #[test]
    fn breaking_a_total_without_weight_is_refused() {
        assert_eq!(
            FeeAndWeight::set_total(1, 0),
            Err(FeeRateError::WeightOutOfRange { weight_units: 0 })
        );
        assert!(FeeAndWeight::set_total(1, 1).is_ok());
    }

    /// Refused by whoever fills blocks, and within the bounds of this crate: the bounds would say the opposite.
    #[test]
    fn derived_a_weight_that_no_block_holds_is_said_so() {
        let error = FeeRateError::WeightOutOfRange {
            weight_units: 4_000_001,
        };
        assert_eq!(
            error.to_string(),
            "weight 4000001 is more than a block holds"
        );
    }

    #[test]
    fn neutral_equal_rates_of_different_weights_compare_equal() {
        assert_eq!(
            compare_fee_rates(transaction(1, 2), transaction(2, 4)),
            Ordering::Equal
        );
    }

    #[test]
    fn inverse_swapping_the_rates_reverses_the_comparison() {
        let pairs = [
            (transaction(-7, 3), transaction(11, 5)),
            (transaction(1, 2), transaction(2, 4)),
        ];
        for (left, right) in pairs {
            assert_eq!(
                compare_fee_rates(left, right),
                compare_fee_rates(right, left).reverse()
            );
        }
    }

    #[test]
    fn derived_equal_rates_put_the_smaller_weight_first() {
        assert_eq!(
            compare_fee_rate_then_smaller_weight(transaction(1, 1), transaction(2, 2)),
            Ordering::Greater
        );
        assert_eq!(
            compare_fee_rate_then_smaller_weight(transaction(2, 2), transaction(1, 1)),
            Ordering::Less
        );
    }

    #[test]
    fn derived_largest_cluster_sums_and_products_fit() {
        let heaviest_richest = transaction(MAX_TRANSACTION_FEE_SATS, MAX_TRANSACTION_WEIGHT_UNITS);
        let heaviest_poorest = transaction(MIN_TRANSACTION_FEE_SATS, MAX_TRANSACTION_WEIGHT_UNITS);
        let mut richest_sum = FeeAndWeight::EMPTY;
        let mut poorest_sum = FeeAndWeight::EMPTY;
        for _ in 0..MAX_CLUSTER_TRANSACTIONS {
            richest_sum = richest_sum.plus(heaviest_richest);
            poorest_sum = poorest_sum.plus(heaviest_poorest);
        }
        assert_eq!(richest_sum.fee_sats(), 64 * MAX_TRANSACTION_FEE_SATS);
        assert_eq!(poorest_sum.fee_sats(), 64 * MIN_TRANSACTION_FEE_SATS);
        assert_eq!(
            compare_fee_rates(richest_sum, poorest_sum),
            Ordering::Greater
        );
    }
}
