// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The linearizer against the exhaustive reference and against every other order, on
//! seeded random clusters.

mod support;

use std::collections::BTreeSet;

use bitcoin2050_mempool_cluster::DependencyGraph;
use bitcoin2050_mempool_cluster::FallbackOrder;
use bitcoin2050_mempool_cluster::FeeAndWeight;
use bitcoin2050_mempool_cluster::exhaustive::exhaustive_minimal_chunks;
use bitcoin2050_mempool_cluster::{
    DiagramComparison, FeeRateDiagram, LinearizationError, check_linearization, chunk_linearization,
};
use bitcoin2050_mempool_cluster::{LinearizeError, Linearizer, linearize};
use bitcoin2050_mempool_cluster::{TransactionPosition, TransactionSet};
use support::pairwise_rules::{PairwiseRuleViolation, check_pairwise_rules};
use support::{ClusterShape, SeededGenerator, random_cluster, random_topological_order, relabel};

/// Small enough for the exhaustive reference, which tries every subset.
const SMALL_CLUSTER_LIMIT: usize = 10;

fn chunk_sets(chunks: &[bitcoin2050_mempool_cluster::Chunk]) -> BTreeSet<u64> {
    chunks
        .iter()
        .map(|chunk| set_bits(chunk.transactions))
        .collect()
}

fn set_bits(set: TransactionSet) -> u64 {
    set.iter()
        .fold(0, |bits, position| bits | (1 << position.index()))
}

fn diagram_of_chunks(
    chunks: &[bitcoin2050_mempool_cluster::Chunk],
) -> Result<FeeRateDiagram, bitcoin2050_mempool_cluster::FeeRateError> {
    let rates: Vec<FeeAndWeight> = chunks.iter().map(|chunk| chunk.fee_and_weight).collect();
    FeeRateDiagram::from_chunk_fee_rates(&rates)
}

fn small_clusters(seed: u64, count: usize) -> Vec<DependencyGraph> {
    let mut generator = SeededGenerator::new(seed);
    let mut clusters = Vec::with_capacity(count);
    for case in 0..count {
        let transaction_count = 1 + case % SMALL_CLUSTER_LIMIT;
        let dependency_percent = match case % 3 {
            0 => 10,
            1 => 30,
            _ => 60,
        };
        let shape = if case % 2 == 0 {
            ClusterShape::with_ties(transaction_count, dependency_percent)
        } else {
            ClusterShape::realistic(transaction_count, dependency_percent)
        };
        clusters.push(random_cluster(&mut generator, shape));
    }
    clusters
}

#[test]
fn passing_small_clusters_reach_the_exhaustive_optimum_with_its_minimal_chunks() {
    let mut linearizer = Linearizer::new();
    for (case, graph) in small_clusters(16, 3_000).iter().enumerate() {
        let result = linearizer
            .linearize(graph, &FallbackOrder::by_position())
            .unwrap();
        let reference = exhaustive_minimal_chunks(graph).unwrap();
        let ours = FeeRateDiagram::of_linearization(graph, &result.mempool_order).unwrap();
        assert_eq!(
            ours.compare(&diagram_of_chunks(&reference).unwrap()),
            DiagramComparison::Equal,
            "case {case}: diagram differs from the exhaustive optimum"
        );
        assert_eq!(
            chunk_sets(&result.chunks),
            chunk_sets(&reference),
            "case {case}: minimal chunks differ from the exhaustive reference"
        );
    }
}

#[test]
fn breaking_order_with_a_child_moved_before_its_parent_is_refused() {
    let mut generator = SeededGenerator::new(7);
    let graph = random_cluster(&mut generator, ClusterShape::with_ties(12, 40));
    let result = linearize(&graph, &FallbackOrder::by_position()).unwrap();
    let child_index = result
        .mempool_order
        .iter()
        .position(|position| graph.ancestors(*position).count() > 1)
        .unwrap();
    let child = result.mempool_order[child_index];
    let mut broken = result.mempool_order.clone();
    broken.remove(child_index);
    broken.insert(0, child);
    assert!(matches!(
        check_linearization(&graph, &broken),
        Err(LinearizationError::AncestorAfterDescendant { descendant, .. }) if descendant == child
    ));
}

#[test]
fn neutral_renaming_positions_renames_the_chunks_and_nothing_else() {
    let mut generator = SeededGenerator::new(99);
    for _ in 0..300 {
        let graph = random_cluster(&mut generator, ClusterShape::with_ties(14, 30));
        let renaming = generator.shuffled_positions();
        let renamed = relabel(&graph, &renaming);
        let original = linearize(&graph, &FallbackOrder::by_position()).unwrap();
        let after = linearize(&renamed, &FallbackOrder::by_position()).unwrap();
        let renamed_chunks: BTreeSet<u64> = original
            .chunks
            .iter()
            .map(|chunk| {
                set_bits(
                    chunk
                        .transactions
                        .iter()
                        .map(|position| renaming[position.index()])
                        .collect(),
                )
            })
            .collect();
        assert_eq!(chunk_sets(&after.chunks), renamed_chunks);
    }
}

#[test]
fn inverse_chunks_of_the_output_are_the_minimal_chunks_found() {
    let mut generator = SeededGenerator::new(1234);
    for _ in 0..500 {
        let graph = random_cluster(&mut generator, ClusterShape::with_ties(24, 15));
        let result = linearize(&graph, &FallbackOrder::by_position()).unwrap();
        assert_eq!(
            chunk_linearization(&graph, &result.mempool_order).unwrap(),
            result.chunks
        );
    }
}

#[test]
fn derived_full_clusters_are_topological_bounded_and_never_beaten_by_another_order() {
    let mut generator = SeededGenerator::new(64);
    let mut linearizer = Linearizer::new();
    for case in 0..200 {
        let dependency_percent = match case % 4 {
            0 => 2,
            1 => 5,
            2 => 10,
            _ => 25,
        };
        let shape = if case % 2 == 0 {
            ClusterShape::with_ties(64, dependency_percent)
        } else {
            ClusterShape::realistic(64, dependency_percent)
        };
        let graph = random_cluster(&mut generator, shape);
        let result = linearizer
            .linearize(&graph, &FallbackOrder::by_position())
            .unwrap();
        check_linearization(&graph, &result.mempool_order).unwrap();
        assert!(result.work.minimum_cuts < u64::try_from(graph.transaction_count()).unwrap());
        let ours = FeeRateDiagram::of_linearization(&graph, &result.mempool_order).unwrap();
        for _ in 0..20 {
            let other_order = random_topological_order(&mut generator, &graph);
            let other = FeeRateDiagram::of_linearization(&graph, &other_order).unwrap();
            let comparison = ours.compare(&other);
            assert!(
                comparison == DiagramComparison::Better || comparison == DiagramComparison::Equal,
                "case {case}: another order is {comparison:?} than ours"
            );
        }
    }
}

#[test]
fn derived_same_cluster_gives_the_same_order_every_time() {
    let mut generator = SeededGenerator::new(5);
    let graph = random_cluster(&mut generator, ClusterShape::with_ties(40, 8));
    let first = linearize(&graph, &FallbackOrder::by_position()).unwrap();
    let mut reused = Linearizer::new();
    let _warm_up = reused
        .linearize(&graph, &FallbackOrder::by_position())
        .unwrap();
    assert_eq!(
        reused
            .linearize(&graph, &FallbackOrder::by_position())
            .unwrap(),
        first
    );
}

#[test]
fn derived_output_follows_the_pairwise_rules_under_any_fallback_order() {
    let mut generator = SeededGenerator::new(31);
    let mut linearizer = Linearizer::new();
    for case in 0..2_000 {
        let transaction_count = 1 + case % 40;
        let shape = if case % 2 == 0 {
            ClusterShape::with_ties(transaction_count, 12)
        } else {
            ClusterShape::realistic(transaction_count, 25)
        };
        let graph = random_cluster(&mut generator, shape);
        let shuffled: Vec<TransactionPosition> = generator
            .shuffled_positions()
            .into_iter()
            .filter(|position| graph.positions().contains(*position))
            .collect();
        let fallback_order = FallbackOrder::from_lowest_first(&graph, &shuffled).unwrap();
        let result = linearizer.linearize(&graph, &fallback_order).unwrap();
        // The rules describe the order before post-linearization.
        assert_eq!(
            check_pairwise_rules(&graph, &fallback_order, &result.linearize_order),
            Ok(())
        );
    }
}

#[test]
fn breaking_order_against_the_rules_reports_the_violated_rule() {
    // Three lone transactions of the same fee and weight: nodes write them by fallback order
    // (0, 1, 2). The reversed order breaks the chunk tie rule, first between the chunks {2} and
    // {1}: the exact rule, not any failed assertion.
    let lone = |index: usize| bitcoin2050_mempool_cluster::ClusterTransaction {
        position: TransactionPosition::new(index).unwrap(),
        fee_and_weight: FeeAndWeight::transaction(5, 2).unwrap(),
        parents: TransactionSet::EMPTY,
    };
    let graph = DependencyGraph::new(&[lone(0), lone(1), lone(2)]).unwrap();
    let position = |index: usize| TransactionPosition::new(index).unwrap();
    let reversed = vec![position(2), position(1), position(0)];
    assert_eq!(
        check_pairwise_rules(&graph, &FallbackOrder::by_position(), &reversed),
        Err(PairwiseRuleViolation::ChunkFallbackOrder {
            earlier_highest: position(2),
            later_highest: position(1)
        })
    );
}

#[test]
fn breaking_fallback_order_of_another_cluster_is_refused() {
    // An order built for a cluster of two, used once a third transaction
    // joined, used to rank the newcomer first, silently.
    let lone = |index: usize, fee_sats: i64| bitcoin2050_mempool_cluster::ClusterTransaction {
        position: TransactionPosition::new(index).unwrap(),
        fee_and_weight: FeeAndWeight::transaction(fee_sats, 1).unwrap(),
        parents: TransactionSet::EMPTY,
    };
    let position = |index: usize| TransactionPosition::new(index).unwrap();
    let small = DependencyGraph::new(&[lone(0, 1), lone(1, 1)]).unwrap();
    let grown = DependencyGraph::new(&[lone(0, 1), lone(1, 1), lone(2, 1)]).unwrap();
    let stale = FallbackOrder::from_lowest_first(&small, &[position(1), position(0)]).unwrap();
    assert_eq!(
        linearize(&grown, &stale),
        Err(LinearizeError::FallbackOrderMismatch {
            unranked: TransactionSet::singleton(position(2)),
            foreign: TransactionSet::EMPTY
        })
    );
}
