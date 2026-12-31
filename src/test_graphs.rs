// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Small clusters written by hand, for the unit tests of every module (one copy instead of
//! one per module).

use crate::fee_rate::FeeAndWeight;
use crate::graph::{ClusterTransaction, DependencyGraph};
use crate::transaction_set::{TransactionPosition, TransactionSet};

/// One transaction as the tests write it: position, fee in satoshis, weight units, parents.
pub(crate) type HandWrittenTransaction<'parents> = (usize, i64, i64, &'parents [usize]);

pub(crate) fn position(index: usize) -> TransactionPosition {
    TransactionPosition::new(index).unwrap()
}

pub(crate) fn set(indices: &[usize]) -> TransactionSet {
    indices.iter().map(|index| position(*index)).collect()
}

pub(crate) fn order(indices: &[usize]) -> Vec<TransactionPosition> {
    indices.iter().map(|index| position(*index)).collect()
}

pub(crate) fn indices(order: &[TransactionPosition]) -> Vec<usize> {
    order.iter().map(|position| position.index()).collect()
}

fn cluster_transaction(transaction: &HandWrittenTransaction<'_>) -> ClusterTransaction {
    let (index, fee_sats, weight_units, parents) = *transaction;
    ClusterTransaction {
        position: position(index),
        fee_and_weight: FeeAndWeight::transaction(fee_sats, weight_units).unwrap(),
        parents: set(parents),
    }
}

pub(crate) fn graph(transactions: &[HandWrittenTransaction<'_>]) -> DependencyGraph {
    let listed: Vec<ClusterTransaction> = transactions.iter().map(cluster_transaction).collect();
    DependencyGraph::new(&listed).unwrap()
}
