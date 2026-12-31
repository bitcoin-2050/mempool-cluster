// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Every error says what went wrong, where and why, with its values.

use bitcoin2050_mempool_cluster::FallbackOrderError;
use bitcoin2050_mempool_cluster::GraphError;
use bitcoin2050_mempool_cluster::LinearizationError;
use bitcoin2050_mempool_cluster::exhaustive::ExhaustiveError;
use bitcoin2050_mempool_cluster::{
    FeeAndWeight, FeeRateError, MAX_TRANSACTION_WEIGHT_UNITS, MIN_TRANSACTION_FEE_SATS,
};
use bitcoin2050_mempool_cluster::{InternalFault, LinearizeError};
use bitcoin2050_mempool_cluster::{TransactionPosition, TransactionSet};

/// Checks the text of an error, and that it is a standard one, which `Box<dyn Error>` takes.
fn assert_message(error: &dyn std::error::Error, expected_parts: &[&str]) {
    let message = error.to_string();
    for part in expected_parts {
        assert!(message.contains(part), "{message:?} lacks {part:?}");
    }
}

#[test]
fn derived_graph_and_fee_errors_say_what_where_and_why() {
    let position = |index: usize| TransactionPosition::new(index).unwrap();
    let pair = TransactionSet::from_positions([position(3), position(9)]);
    assert_message(
        &FeeRateError::WeightOutOfRange { weight_units: 0 },
        &["weight 0", "outside"],
    );
    assert_message(
        &FeeRateError::FeeOutOfRange { fee_sats: -5 },
        &["fee -5", "outside"],
    );
    assert_message(
        &GraphError::PositionOutOfRange { index: 64 },
        &["transaction 64", "holds 64 at most"],
    );
    assert_message(
        &GraphError::DuplicatePosition {
            position: position(7),
        },
        &["position 7", "two"],
    );
    assert_message(
        &GraphError::UnknownParent {
            child: position(2),
            parent: position(8),
        },
        &["transaction 2", "position 8", "no transaction"],
    );
    assert_message(
        &GraphError::SelfDependency {
            position: position(4),
        },
        &["transaction 4", "itself"],
    );
    assert_message(
        &GraphError::DependencyCycle { unplaceable: pair },
        &["cycle", "2 transactions"],
    );
}

#[test]
fn derived_order_errors_say_what_where_and_why() {
    let position = |index: usize| TransactionPosition::new(index).unwrap();
    let pair = TransactionSet::from_positions([position(3), position(9)]);
    assert_message(
        &LinearizationError::UnknownTransaction {
            position: position(5),
        },
        &["position 5"],
    );
    assert_message(
        &LinearizationError::DuplicateTransaction {
            position: position(5),
        },
        &["5", "twice"],
    );
    assert_message(
        &LinearizationError::AncestorAfterDescendant {
            descendant: position(6),
            ancestor: position(1),
        },
        &["transaction 6", "ancestor 1"],
    );
    assert_message(
        &LinearizationError::MissingTransactions { missing: pair },
        &["2 transactions", "missing"],
    );
    assert_message(
        &FallbackOrderError::UnknownTransaction {
            position: position(5),
        },
        &["position 5"],
    );
    assert_message(
        &FallbackOrderError::DuplicateTransaction {
            position: position(5),
        },
        &["5", "twice"],
    );
    assert_message(
        &FallbackOrderError::MissingTransactions { missing: pair },
        &["2 transactions", "unranked"],
    );
}

#[test]
fn derived_linearizer_faults_say_what_where_and_why() {
    let position = |index: usize| TransactionPosition::new(index).unwrap();
    let pair = TransactionSet::from_positions([position(3), position(9)]);
    assert_message(
        &LinearizeError::FallbackOrderMismatch {
            unranked: pair,
            foreign: TransactionSet::EMPTY,
        },
        &["another cluster", "2 transactions unranked", "0 foreign"],
    );
    assert_message(
        &LinearizeError::Internal(InternalFault::CutWithoutProgress {
            component: pair,
            top: pair,
        }),
        &["internal fault", "2 transactions", "no progress"],
    );
    assert_message(
        &InternalFault::AugmentationLimitExceeded { limit: 69_632 },
        &["69632", "bound"],
    );
    assert_message(
        &InternalFault::BrokenAugmentingPath { end: position(11) },
        &["transaction 11"],
    );
    assert_message(
        &InternalFault::NoReadyChunk { unwritten: pair },
        &["2 transactions", "outside ancestors"],
    );
    assert_message(
        &InternalFault::NoReadyTransaction { remaining: pair },
        &["2 transactions", "ancestors placed"],
    );
}

#[test]
fn derived_test_support_errors_say_what_where_and_why() {
    assert_message(
        &ExhaustiveError::TooManyTransactions {
            transaction_count: 20,
        },
        &["20 transactions", "limit of 16"],
    );
}

/// The same errors refuse a total: the limits of one transaction alone would be the wrong ones.
#[test]
fn derived_a_refused_total_gives_the_limits_of_a_cluster() {
    let heaviest: i64 = 64 * MAX_TRANSACTION_WEIGHT_UNITS;
    let too_heavy = FeeAndWeight::set_total(0, heaviest + 1).unwrap_err();
    assert_eq!(
        too_heavy.to_string(),
        "weight 268435393 is outside 1 to 4194303 units for a transaction, 1 to 268435392 for a cluster"
    );
    let too_poor = FeeAndWeight::set_total(64 * MIN_TRANSACTION_FEE_SATS - 1, 1).unwrap_err();
    assert_eq!(
        too_poor.to_string(),
        "fee -144115188075855873 is outside -2251799813685248 to 2251799813685247 sats for a transaction, \
         -144115188075855872 to 144115188075855808 for a cluster"
    );
}
