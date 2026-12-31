// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The orders of this crate against those of the reference implementation, on fixed data kept
//! in `tests/data`:
//!
//! - a sample of the clusters of its fuzzing corpora: for each fuzz target, the largest
//!   clusters, those it leaves non-optimal within its budget, the slowest for each side, and
//!   those whose order post-linearization changes;
//! - generated clusters outside the corpora.
//!
//! Every cluster is ordered with the default work cap, as a mempool would: none reaches it, so
//! all of them get the exact optimum.

mod support;

use bitcoin2050_mempool_cluster::check_linearization;
use bitcoin2050_mempool_cluster::{
    ClusterLinearization, DiagramComparison, FallbackOrder, FeeRateDiagram, linearize,
};
use bitcoin2050_mempool_cluster::{DEFAULT_WORK_CAP_NODES, LinearizationQuality, LinearizeError};
use support::cluster_files::parse_labelled_clusters;
use support::reference_records::{
    ReferenceCluster, ReferenceRecords, parse_reference_orders, parse_reference_records,
};

const CLUSTERLIN_SAMPLE: &str = include_str!("data/clusterlin-sample.txt");
const TXGRAPH_SAMPLE: &str = include_str!("data/txgraph-sample.txt");
const FRESH_CLUSTERS: &str = include_str!("data/fresh-clusters.txt");
const FRESH_CLUSTERS_REFERENCE: &str = include_str!("data/fresh-clusters-reference.txt");

fn samples() -> Result<[ReferenceRecords; 2], String> {
    Ok([
        parse_reference_records(CLUSTERLIN_SAMPLE)?,
        parse_reference_records(TXGRAPH_SAMPLE)?,
    ])
}

fn every_cluster() -> Result<Vec<ReferenceCluster>, String> {
    let mut clusters = Vec::new();
    for records in samples()? {
        clusters.extend(records.clusters);
    }
    Ok(clusters)
}

fn label(cluster: &ReferenceCluster) -> String {
    format!("{} id {}", cluster.source, cluster.cluster_id)
}

fn ours(cluster: &ReferenceCluster) -> Result<ClusterLinearization, LinearizeError> {
    linearize(&cluster.graph, &cluster.fallback_order)
}

#[test]
fn passing_every_sampled_cluster_gets_the_exact_order_of_the_reference() {
    let clusters = every_cluster().unwrap();
    assert!(
        clusters.len() > 100,
        "the sample holds {} clusters",
        clusters.len()
    );
    for cluster in &clusters {
        assert!(
            cluster.seeds_agree,
            "{}: the two seeds of the reference disagree",
            label(cluster)
        );
        assert_eq!(
            ours(cluster).unwrap().linearize_order,
            cluster.optimal_order,
            "{}",
            label(cluster)
        );
    }
}

/// A mempool keeps the order once post-linearized.
#[test]
fn derived_order_equals_the_reference_after_post_linearization() {
    let mut changed_by_post_linearization = 0;
    for cluster in every_cluster().unwrap() {
        let result = ours(&cluster).unwrap();
        assert_eq!(
            result.mempool_order,
            cluster.post_linearized_order,
            "{}",
            label(&cluster)
        );
        changed_by_post_linearization +=
            usize::from(cluster.post_linearized_order != cluster.optimal_order);
    }
    let fresh_clusters = parse_labelled_clusters(FRESH_CLUSTERS).unwrap();
    let reference_orders = parse_reference_orders(FRESH_CLUSTERS_REFERENCE).unwrap();
    assert_eq!(fresh_clusters.len(), reference_orders.len());
    for (fresh, reference) in fresh_clusters.iter().zip(&reference_orders) {
        assert_eq!(fresh.label, reference.label);
        assert!(
            reference.is_optimal,
            "{}: the reference did not reach the optimum",
            fresh.label
        );
        let result = linearize(&fresh.graph, &FallbackOrder::by_position()).unwrap();
        assert_eq!(
            result.linearize_order, reference.linearize_order,
            "{}",
            fresh.label
        );
        assert_eq!(
            result.mempool_order, reference.post_linearized_order,
            "{}",
            fresh.label
        );
        changed_by_post_linearization +=
            usize::from(reference.post_linearized_order != reference.linearize_order);
    }
    assert!(
        changed_by_post_linearization > 100,
        "the data must hold clusters whose order post-linearization changes: {changed_by_post_linearization}"
    );
}

/// Below the work cap nothing changes. No cluster of the corpora or the fresh set reaches the
/// default cap, so every one gets the exact optimum.
#[test]
fn neutral_default_work_cap_never_falls_back_on_sampled_or_fresh_clusters() {
    let mut most_nodes_visited = 0;
    for cluster in every_cluster().unwrap() {
        let result = ours(&cluster).unwrap();
        assert_eq!(
            result.quality,
            LinearizationQuality::Optimal,
            "{}",
            label(&cluster)
        );
        most_nodes_visited = most_nodes_visited.max(result.work.nodes_visited);
    }
    for fresh in parse_labelled_clusters(FRESH_CLUSTERS).unwrap() {
        let result = linearize(&fresh.graph, &FallbackOrder::by_position()).unwrap();
        assert_eq!(
            result.quality,
            LinearizationQuality::Optimal,
            "{}",
            fresh.label
        );
        most_nodes_visited = most_nodes_visited.max(result.work.nodes_visited);
    }
    assert!(
        most_nodes_visited < DEFAULT_WORK_CAP_NODES,
        "{most_nodes_visited} nodes"
    );
}

#[test]
fn derived_an_order_the_reference_left_non_optimal_is_matched_or_beaten() {
    let mut left_non_optimal = 0;
    let mut strictly_better = 0;
    for cluster in every_cluster().unwrap() {
        if cluster.is_budgeted_order_optimal {
            continue;
        }
        left_non_optimal += 1;
        let our_diagram = FeeRateDiagram::of_linearization(
            &cluster.graph,
            &ours(&cluster).unwrap().mempool_order,
        )
        .unwrap();
        let budgeted_diagram =
            FeeRateDiagram::of_linearization(&cluster.graph, &cluster.budgeted_order).unwrap();
        let comparison = our_diagram.compare(&budgeted_diagram);
        assert!(
            matches!(
                comparison,
                DiagramComparison::Better | DiagramComparison::Equal
            ),
            "{}: {comparison:?}",
            label(&cluster)
        );
        strictly_better += usize::from(comparison == DiagramComparison::Better);
    }
    assert!(
        left_non_optimal > 0,
        "the sample must keep non-optimal cases"
    );
    assert!(
        strictly_better > 0,
        "the sample must keep a case where the budget costs fees"
    );
}

#[test]
fn neutral_orders_not_proven_optimal_never_beat_ours() {
    for records in samples().unwrap() {
        for cluster in &records.clusters {
            let Some(unproven) = records.unproven_chunk_rates_by_id.get(&cluster.cluster_id) else {
                continue;
            };
            let our_diagram = FeeRateDiagram::of_linearization(
                &cluster.graph,
                &ours(cluster).unwrap().mempool_order,
            )
            .unwrap();
            for chunk_rates in unproven {
                let theirs = FeeRateDiagram::from_chunk_fee_rates(chunk_rates).unwrap();
                let comparison = our_diagram.compare(&theirs);
                assert!(
                    matches!(
                        comparison,
                        DiagramComparison::Better | DiagramComparison::Equal
                    ),
                    "{}: {comparison:?}",
                    label(cluster)
                );
            }
        }
    }
}

#[test]
fn derived_our_diagram_is_the_optimum_and_our_orders_are_topological() {
    for cluster in every_cluster().unwrap() {
        let result = ours(&cluster).unwrap();
        check_linearization(&cluster.graph, &result.linearize_order).unwrap();
        check_linearization(&cluster.graph, &result.mempool_order).unwrap();
        let optimum =
            FeeRateDiagram::of_linearization(&cluster.graph, &cluster.optimal_order).unwrap();
        for order in [&result.linearize_order, &result.mempool_order] {
            let diagram = FeeRateDiagram::of_linearization(&cluster.graph, order).unwrap();
            assert_eq!(
                diagram.compare(&optimum),
                DiagramComparison::Equal,
                "{}",
                label(&cluster)
            );
        }
        let transaction_count = u64::try_from(cluster.graph.transaction_count()).unwrap();
        assert!(result.work.minimum_cuts < transaction_count.max(1));
    }
}
