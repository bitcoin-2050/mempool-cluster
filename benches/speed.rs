// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The time to order a cluster as a mempool does, on one thread: `cargo bench --bench speed`,
//! ten seconds.

#![expect(
    clippy::unwrap_used,
    reason = "a benchmark whose fixed input does not read must stop, not measure nothing"
)]

#[path = "../tests/support/cluster_files.rs"]
mod cluster_files;
#[path = "support/timed.rs"]
mod timed;

use std::hint::black_box;

use bitcoin2050_mempool_cluster::{DependencyGraph, FallbackOrder, Linearizer};
use cluster_files::parse_labelled_clusters;
use timed::{measure, print_table_header};

const WORST_CASE_CLUSTERS: &str = include_str!("../tests/data/worst-case/clusters.txt");
const GENERATED_CLUSTERS: &str = include_str!("../tests/data/fresh-clusters.txt");

/// The costliest cluster known (`tests/worst_case_work.rs`).
const COSTLIEST_CLUSTER: &str = "searched-free-2";
/// The first of the slow clusters of a published benchmark (`tests/data/README.md`).
const SLOW_CLUSTER: &str = "known-historical-00";

fn main() {
    print_table_header();
    measure_clusters("Order 400 generated clusters", &all_of(GENERATED_CLUSTERS));
    measure_clusters(
        "Order a slow cluster seen on the network",
        &[named(SLOW_CLUSTER)],
    );
    measure_clusters(
        "Order the costliest cluster we know",
        &[named(COSTLIEST_CLUSTER)],
    );
}

fn all_of(clusters: &str) -> Vec<DependencyGraph> {
    let labelled_clusters = parse_labelled_clusters(clusters).unwrap();
    labelled_clusters
        .into_iter()
        .map(|cluster| cluster.graph)
        .collect()
}

fn named(label: &str) -> DependencyGraph {
    let clusters = parse_labelled_clusters(WORST_CASE_CLUSTERS).unwrap();
    let named_cluster = clusters.into_iter().find(|cluster| cluster.label == label);
    named_cluster.unwrap().graph
}

fn measure_clusters(operation: &str, graphs: &[DependencyGraph]) {
    let fallback_order = FallbackOrder::by_position();
    let mut linearizer = Linearizer::new();
    measure(operation, || {
        for graph in graphs {
            black_box(
                linearizer
                    .linearize(black_box(graph), &fallback_order)
                    .unwrap(),
            );
        }
    });
}
