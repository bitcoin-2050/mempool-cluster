// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Finds the order of waiting transactions that earns a miner the most, when some depend on
//! others. Start with [`fill_block`]: the transactions and what each one waits for go in, the best ones come out.
//!
//! A child that pays well cannot be mined before its parent that pays nothing. A cluster is a
//! group of transactions linked that way. [`linearize`] gives its best order, for
//! block templates, evictions and replacements, split into chunks to take or leave whole, of
//! decreasing fee rate; [`fill_block`] fills a block from any number of clusters. The order is, transaction for
//! transaction, the order nodes reach when they search long enough, for clusters of at most 64 transactions.
//!
//! The method is a parametric minimum cut (`src/optimal.rs`), with a polynomial bound on the
//! work. Past a work cap, a cluster gets a cheaper order instead of the best one.
//!
//! No input or output, no clock, no randomness.

#![warn(missing_debug_implementations)]

mod ancestor_set_order;
mod block_filling;
mod chunking;
#[cfg(any(test, feature = "test-support"))]
pub mod exhaustive;
mod fee_rate;
mod graph;
mod max_closure;
mod optimal;
mod output_order;
mod post_linearize;
#[cfg(test)]
mod test_graphs;
mod transaction_set;

pub use block_filling::{FillBlockError, FilledBlock, fill_block};
pub use chunking::{
    Chunk, DiagramComparison, FeeRateDiagram, LinearizationError, check_linearization,
    chunk_linearization,
};
pub use fee_rate::{
    FeeAndWeight, FeeRateError, MAX_TRANSACTION_FEE_SATS, MAX_TRANSACTION_WEIGHT_UNITS,
    MIN_TRANSACTION_FEE_SATS, compare_fee_rate_then_smaller_weight, compare_fee_rates,
};
pub use graph::{ClusterTransaction, DependencyGraph, GraphError};
pub use optimal::{
    ClusterLinearization, DEFAULT_WORK_CAP_NODES, InternalFault, LinearizationQuality,
    LinearizationWork, LinearizeError, Linearizer, MAX_NODES_VISITED_PAST_THE_CAP,
    WORST_CASE_NODES_VISITED, WorkCap, linearize,
};
pub use output_order::{FallbackOrder, FallbackOrderError};
pub use post_linearize::post_linearize;
pub use transaction_set::{
    MAX_CLUSTER_TRANSACTIONS, TransactionPosition, TransactionSet, TransactionSetIter,
};

/// Compiles the examples of the README with the doctests, so that they never go stale.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;
