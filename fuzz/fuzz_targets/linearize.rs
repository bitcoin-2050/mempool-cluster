// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The linearizer on any cluster of up to 64 transactions. The input is the graph, then bytes
//! that drive a fallback order, a renaming of positions and a competing order. For every input:
//!
//! - both orders, before and after post-linearization, are linearizations of the graph with the
//!   chunks reported, at most `n − 1` minimum cuts were made, and the work stays within its
//!   written bound;
//! - no topological order read from the input beats it;
//! - up to 12 transactions, its diagram and its minimal chunks are those of the
//!   exhaustive reference;
//! - renaming the positions (and the fallback order with them) renames the output and
//!   changes nothing else;
//! - under a work cap drawn from the input: below the cap, the result is the uncapped
//!   optimum; past it, the ancestor-set order, post-linearized, a linearization whose
//!   diagram never beats the optimum, after at most `cap + MAX_NODES_VISITED_PAST_THE_CAP`
//!   nodes visited.
//!
//! The checks of the optimum run without a work cap.

#![no_main]

use std::collections::BTreeSet;

use bitcoin2050_mempool_cluster::FallbackOrder;
use bitcoin2050_mempool_cluster::FeeAndWeight;
use bitcoin2050_mempool_cluster::exhaustive::exhaustive_minimal_chunks;
use bitcoin2050_mempool_cluster::post_linearize;
use bitcoin2050_mempool_cluster::{Chunk, DiagramComparison, FeeRateDiagram, chunk_linearization};
use bitcoin2050_mempool_cluster::{
    ClusterLinearization, LinearizationQuality, LinearizeError, Linearizer,
    MAX_NODES_VISITED_PAST_THE_CAP, WORST_CASE_NODES_VISITED, WorkCap,
};
use bitcoin2050_mempool_cluster::{ClusterTransaction, DependencyGraph};
use bitcoin2050_mempool_cluster::{TransactionPosition, TransactionSet};
use libfuzzer_sys::fuzz_target;

/// Largest cluster checked against the exhaustive reference, which tries every subset.
const EXHAUSTIVE_CHECK_LIMIT: usize = 12;

/// Nodes visited per unit of the work-cap choice: one byte reaches caps up to
/// 255 × 64 = 16 320 nodes, past the costliest cluster known (13 952 nodes).
const WORK_CAP_NODES_PER_CHOICE: u64 = 64;

/// Two bytes of weight, three of fee, eight of parents.
const ENCODED_TRANSACTION_BYTES: usize = 13;

/// The largest choice of one byte.
const LARGEST_BYTE_CHOICE: usize = 256;

/// Bytes of the input after the graph, read as choices; zero once they run out.
struct Choices<'input> {
    bytes: &'input [u8],
}

impl Choices<'_> {
    /// A choice in `0..bound`, `bound` above zero.
    fn below(&mut self, bound: usize) -> usize {
        let Some((&byte, rest)) = self.bytes.split_first() else {
            return 0;
        };
        self.bytes = rest;
        usize::from(byte) % bound.max(1)
    }

    /// The positions of `set` in an order drawn from the choices.
    fn shuffle(&mut self, set: TransactionSet) -> Vec<TransactionPosition> {
        let mut positions: Vec<TransactionPosition> = set.iter().collect();
        for index in (1..positions.len()).rev() {
            let other = self.below(index + 1);
            positions.swap(index, other);
        }
        positions
    }

    /// A topological order of `graph` drawn from the choices.
    fn topological_order(&mut self, graph: &DependencyGraph) -> Vec<TransactionPosition> {
        let mut order = Vec::with_capacity(graph.transaction_count());
        let mut placed = TransactionSet::EMPTY;
        while order.len() < graph.transaction_count() {
            let ready: Vec<TransactionPosition> = graph
                .positions()
                .difference(placed)
                .iter()
                .filter(|position| is_ready(graph, *position, placed))
                .collect();
            let Some(&chosen) = ready.get(self.below(ready.len())) else {
                break;
            };
            order.push(chosen);
            placed.insert(chosen);
        }
        order
    }
}

fn is_ready(
    graph: &DependencyGraph,
    position: TransactionPosition,
    placed: TransactionSet,
) -> bool {
    let strict_ancestors = graph
        .ancestors(position)
        .difference(TransactionSet::singleton(position));
    strict_ancestors.is_subset_of(placed)
}

/// The graph at the start of `bytes`, and what follows it: a byte for the number of
/// transactions, then for each of them two bytes of weight, three of fee with its sign, and
/// eight for a mask of parents, of which only the earlier transactions count.
fn read_graph(bytes: &[u8]) -> (DependencyGraph, &[u8]) {
    let (count, mut rest) = bytes.split_first().unwrap_or((&0, &[]));
    let mut transactions = Vec::new();
    for position in TransactionPosition::all().take(usize::from(*count)) {
        let Some((encoded, after)) = rest.split_first_chunk::<ENCODED_TRANSACTION_BYTES>() else {
            break;
        };
        rest = after;
        transactions.push(read_transaction(position, *encoded));
    }
    let graph = DependencyGraph::new(&transactions);
    assert!(graph.is_ok(), "earlier parents make a graph: {graph:?}");
    (graph.unwrap_or_else(|_| std::process::abort()), rest)
}

fn read_transaction(
    position: TransactionPosition,
    encoded: [u8; ENCODED_TRANSACTION_BYTES],
) -> ClusterTransaction {
    let [
        weight_low,
        weight_high,
        fee_low,
        fee_middle,
        fee_high,
        parents @ ..,
    ] = encoded;
    let weight_units = i64::from(u16::from_le_bytes([weight_low, weight_high])) + 1;
    // The sign bit of the third byte is carried into the fourth.
    let fee_sats = i32::from_le_bytes([0, fee_low, fee_middle, fee_high]) >> 8;
    let parent_mask = u64::from_le_bytes(parents);
    let earlier_parents = TransactionPosition::all()
        .take(position.index())
        .filter(|parent| parent_mask & (1 << parent.index()) != 0);
    let fee_and_weight = FeeAndWeight::transaction(i64::from(fee_sats), weight_units);
    assert!(fee_and_weight.is_ok(), "within the bounds of a transaction");
    ClusterTransaction {
        position,
        fee_and_weight: fee_and_weight.unwrap_or_else(|_| std::process::abort()),
        parents: earlier_parents.collect(),
    }
}

fuzz_target!(|bytes: &[u8]| {
    let (graph, rest) = read_graph(bytes);
    let mut choices = Choices { bytes: rest };
    let fallback_lowest_first = choices.shuffle(graph.positions());
    let Ok(fallback_order) = FallbackOrder::from_lowest_first(&graph, &fallback_lowest_first)
    else {
        return;
    };
    let linearized = linearize_uncapped(&graph, &fallback_order);
    assert!(linearized.is_ok(), "the linearizer failed: {linearized:?}");
    let Ok(result) = linearized else {
        return;
    };
    assert_eq!(result.quality, LinearizationQuality::Optimal);
    check_result(&graph, &result);
    check_against_another_order(&graph, &result.mempool_order, &mut choices);
    check_against_exhaustive(&graph, &result.mempool_order, &result.chunks);
    check_renaming(&graph, &fallback_lowest_first, &result, &mut choices);
    check_work_cap(&graph, &fallback_order, &result, &mut choices);
});

fn linearize_uncapped(
    graph: &DependencyGraph,
    fallback_order: &FallbackOrder,
) -> Result<ClusterLinearization, LinearizeError> {
    Linearizer::with_work_cap(WorkCap::Unlimited).linearize(graph, fallback_order)
}

fn check_result(graph: &DependencyGraph, result: &ClusterLinearization) {
    assert_eq!(
        chunk_linearization(graph, &result.linearize_order),
        Ok(result.chunks.clone())
    );
    // Post-linearizing an optimal order may reorder chunks' insides, never the chunks.
    assert_eq!(
        chunk_linearization(graph, &result.mempool_order),
        Ok(result.chunks.clone())
    );
    let transaction_count = u64::try_from(graph.transaction_count()).unwrap_or(u64::MAX);
    assert!(result.work.minimum_cuts < transaction_count.max(1));
    assert!(result.work.nodes_visited <= WORST_CASE_NODES_VISITED);
}

fn check_against_another_order(
    graph: &DependencyGraph,
    order: &[TransactionPosition],
    choices: &mut Choices<'_>,
) {
    let other_order = choices.topological_order(graph);
    let diagrams = (
        FeeRateDiagram::of_linearization(graph, order),
        FeeRateDiagram::of_linearization(graph, &other_order),
    );
    assert!(
        diagrams.0.is_ok() && diagrams.1.is_ok(),
        "both orders are linearizations"
    );
    let (Ok(ours), Ok(other)) = diagrams else {
        return;
    };
    let comparison = ours.compare(&other);
    assert!(
        matches!(
            comparison,
            DiagramComparison::Better | DiagramComparison::Equal
        ),
        "another order is {comparison:?}"
    );
}

fn check_against_exhaustive(
    graph: &DependencyGraph,
    order: &[TransactionPosition],
    chunks: &[Chunk],
) {
    if graph.transaction_count() > EXHAUSTIVE_CHECK_LIMIT {
        return;
    }
    let Ok(reference) = exhaustive_minimal_chunks(graph) else {
        return;
    };
    let reference_rates: Vec<_> = reference.iter().map(|chunk| chunk.fee_and_weight).collect();
    let diagrams = (
        FeeRateDiagram::of_linearization(graph, order),
        FeeRateDiagram::from_chunk_fee_rates(&reference_rates),
    );
    let (Ok(ours), Ok(optimum)) = diagrams else {
        return;
    };
    assert_eq!(ours.compare(&optimum), DiagramComparison::Equal);
    assert_eq!(chunk_sets(chunks), chunk_sets(&reference));
}

fn chunk_sets(chunks: &[Chunk]) -> BTreeSet<Vec<TransactionPosition>> {
    chunks
        .iter()
        .map(|chunk| chunk.transactions.iter().collect())
        .collect()
}

/// Renames the positions by a permutation drawn from the choices, the fallback order
/// with them, and expects the renamed output.
fn check_renaming(
    graph: &DependencyGraph,
    fallback_lowest_first: &[TransactionPosition],
    result: &ClusterLinearization,
    choices: &mut Choices<'_>,
) {
    let all_positions: TransactionSet = TransactionPosition::all().collect();
    let renaming = choices.shuffle(all_positions);
    let rename =
        |position: TransactionPosition| renaming.get(position.index()).copied().unwrap_or(position);
    let renamed_transactions: Vec<ClusterTransaction> = graph
        .transactions()
        .into_iter()
        .map(|transaction| ClusterTransaction {
            position: rename(transaction.position),
            fee_and_weight: transaction.fee_and_weight,
            parents: transaction.parents.iter().map(rename).collect(),
        })
        .collect();
    let Ok(renamed_graph) = DependencyGraph::new(&renamed_transactions) else {
        return;
    };
    let renamed_fallback: Vec<TransactionPosition> = fallback_lowest_first
        .iter()
        .map(|position| rename(*position))
        .collect();
    let Ok(renamed_fallback_order) =
        FallbackOrder::from_lowest_first(&renamed_graph, &renamed_fallback)
    else {
        return;
    };
    let Ok(renamed_result) = linearize_uncapped(&renamed_graph, &renamed_fallback_order) else {
        return;
    };
    let rename_all = |order: &[TransactionPosition]| -> Vec<TransactionPosition> {
        order.iter().map(|position| rename(*position)).collect()
    };
    assert_eq!(
        renamed_result.linearize_order,
        rename_all(&result.linearize_order)
    );
    assert_eq!(
        renamed_result.mempool_order,
        rename_all(&result.mempool_order)
    );
}

/// Runs the linearizer again under a work cap drawn from the input.
fn check_work_cap(
    graph: &DependencyGraph,
    fallback_order: &FallbackOrder,
    optimum: &ClusterLinearization,
    choices: &mut Choices<'_>,
) {
    let cap_choice = u64::try_from(choices.below(LARGEST_BYTE_CHOICE)).unwrap_or(0);
    let nodes_visited_cap = cap_choice * WORK_CAP_NODES_PER_CHOICE;
    let capped = Linearizer::with_work_cap(WorkCap::NodesVisited(nodes_visited_cap))
        .linearize(graph, fallback_order);
    assert!(capped.is_ok(), "the capped linearizer failed: {capped:?}");
    let Ok(result) = capped else {
        return;
    };
    match result.quality {
        LinearizationQuality::Optimal => {
            assert!(result.work.nodes_visited <= nodes_visited_cap);
            assert_eq!(&result, optimum);
        }
        LinearizationQuality::WorkCapFallback => {
            check_fallback(graph, &result, optimum, nodes_visited_cap);
        }
    }
}

/// The fallback is a post-linearized order, chunked as reported, never better than the
/// optimum, reached within the overshoot bound.
fn check_fallback(
    graph: &DependencyGraph,
    result: &ClusterLinearization,
    optimum: &ClusterLinearization,
    nodes_visited_cap: u64,
) {
    assert!(result.work.nodes_visited > nodes_visited_cap);
    assert!(result.work.nodes_visited <= nodes_visited_cap + MAX_NODES_VISITED_PAST_THE_CAP);
    assert_eq!(
        post_linearize(graph, &result.linearize_order),
        Ok(result.mempool_order.clone())
    );
    assert_eq!(
        chunk_linearization(graph, &result.mempool_order),
        Ok(result.chunks.clone())
    );
    let diagrams = (
        FeeRateDiagram::of_linearization(graph, &optimum.mempool_order),
        FeeRateDiagram::of_linearization(graph, &result.mempool_order),
    );
    let (Ok(optimal_diagram), Ok(fallback_diagram)) = diagrams else {
        return;
    };
    let comparison = optimal_diagram.compare(&fallback_diagram);
    assert!(
        matches!(
            comparison,
            DiagramComparison::Better | DiagramComparison::Equal
        ),
        "the fallback beats the optimum: {comparison:?}"
    );
}
