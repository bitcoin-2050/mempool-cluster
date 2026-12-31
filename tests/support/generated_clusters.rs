// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Seeded clusters of random shapes. No clock and no system randomness: the same graphs on
//! every run.

use bitcoin2050_mempool_cluster::FeeAndWeight;
use bitcoin2050_mempool_cluster::{ClusterTransaction, DependencyGraph};
use bitcoin2050_mempool_cluster::{MAX_CLUSTER_TRANSACTIONS, TransactionPosition, TransactionSet};

/// A small deterministic generator (xorshift64*, Marsaglia 2003, Vigna 2016).
pub(crate) struct SeededGenerator {
    state: u64,
}

/// Odd multiplier spreading the seed (the 64-bit golden ratio).
const SEED_SPREAD: u64 = 0x9E37_79B9_7F4A_7C15;
/// Output multiplier of xorshift64*.
const XORSHIFT_STAR_MULTIPLIER: u64 = 0x2545_F491_4F6C_DD1D;

impl SeededGenerator {
    pub(crate) fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_mul(SEED_SPREAD) | 1,
        }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        self.state.wrapping_mul(XORSHIFT_STAR_MULTIPLIER)
    }

    /// A value in `low..=high`.
    pub(crate) fn in_range(&mut self, low: i64, high: i64) -> i64 {
        let span = high.abs_diff(low).saturating_add(1);
        low.saturating_add_unsigned(self.next_u64() % span)
    }

    /// A value in `0..bound`, `bound` above zero.
    pub(crate) fn below(&mut self, bound: usize) -> usize {
        let bound_u64 = u64::try_from(bound).unwrap_or(u64::MAX).max(1);
        usize::try_from(self.next_u64() % bound_u64).unwrap_or(0)
    }

    /// True with probability `numerator / denominator`.
    pub(crate) fn chance(&mut self, numerator: u64, denominator: u64) -> bool {
        self.next_u64() % denominator.max(1) < numerator
    }

    /// The positions 0 to 63 in a shuffled order.
    pub(crate) fn shuffled_positions(&mut self) -> Vec<TransactionPosition> {
        let mut positions: Vec<TransactionPosition> = TransactionPosition::all().collect();
        for index in (1..positions.len()).rev() {
            let other = self.below(index + 1);
            positions.swap(index, other);
        }
        positions
    }
}

/// How a random cluster looks.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ClusterShape {
    pub(crate) transaction_count: usize,
    /// Chance, in percent, that a transaction spends from a given earlier one.
    pub(crate) dependency_percent: u64,
    pub(crate) lowest_fee_sats: i64,
    pub(crate) highest_fee_sats: i64,
    pub(crate) highest_weight_units: i64,
}

impl ClusterShape {
    /// Small fee and weight ranges: many equal fee rates, so ties and minimal chunks.
    pub(crate) fn with_ties(transaction_count: usize, dependency_percent: u64) -> Self {
        Self {
            transaction_count,
            dependency_percent,
            lowest_fee_sats: -2,
            highest_fee_sats: 12,
            highest_weight_units: 4,
        }
    }

    /// Wide ranges, close to real mempool values.
    pub(crate) fn realistic(transaction_count: usize, dependency_percent: u64) -> Self {
        Self {
            transaction_count,
            dependency_percent,
            lowest_fee_sats: 0,
            highest_fee_sats: 2_000_000,
            highest_weight_units: 400_000,
        }
    }
}

/// One transaction to be placed, before positions are drawn.
struct Planned {
    fee_sats: i64,
    weight_units: i64,
    /// Indices, in creation order, of the transactions it spends from.
    parent_indices: Vec<usize>,
}

/// Builds the planned transactions at shuffled positions (holes included).
fn place(generator: &mut SeededGenerator, planned: &[Planned]) -> Result<DependencyGraph, String> {
    if planned.len() > MAX_CLUSTER_TRANSACTIONS {
        return Err(format!("{} transactions exceed a cluster", planned.len()));
    }
    let positions = generator.shuffled_positions();
    let mut transactions = Vec::with_capacity(planned.len());
    for (creation_index, plan) in planned.iter().enumerate() {
        let position = *positions.get(creation_index).ok_or("position")?;
        let mut parents = TransactionSet::EMPTY;
        for parent_index in &plan.parent_indices {
            parents.insert(*positions.get(*parent_index).ok_or("parent position")?);
        }
        let fee_and_weight = FeeAndWeight::transaction(plan.fee_sats, plan.weight_units)
            .map_err(|error| error.to_string())?;
        transactions.push(ClusterTransaction {
            position,
            fee_and_weight,
            parents,
        });
    }
    DependencyGraph::new(&transactions).map_err(|error| error.to_string())
}

/// A random acyclic cluster of the given shape.
pub(crate) fn random_cluster(
    generator: &mut SeededGenerator,
    shape: ClusterShape,
) -> Result<DependencyGraph, String> {
    let mut planned = Vec::with_capacity(shape.transaction_count);
    for creation_index in 0..shape.transaction_count {
        let parent_indices = (0..creation_index)
            .filter(|_| generator.chance(shape.dependency_percent, 100))
            .collect();
        planned.push(Planned {
            fee_sats: generator.in_range(shape.lowest_fee_sats, shape.highest_fee_sats),
            weight_units: generator.in_range(1, shape.highest_weight_units),
            parent_indices,
        });
    }
    place(generator, &planned)
}
