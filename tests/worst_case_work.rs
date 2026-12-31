// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The work of the linearizer on the costliest clusters known, counted without a clock and
//! without a work cap. The cap and its fallback are checked by `tests/work_cap.rs`.

mod support;

use bitcoin2050_mempool_cluster::FallbackOrder;
use bitcoin2050_mempool_cluster::{Linearizer, WORST_CASE_NODES_VISITED, WorkCap};
use support::cluster_files::{LabelledCluster, parse_labelled_clusters};

const WORST_CASE_CLUSTERS: &str = include_str!("data/worst-case/clusters.txt");
const FIRST_SEARCH: &str = include_str!("data/worst-case/first-search.txt");
const SECOND_SEARCH: &str = include_str!("data/worst-case/second-search.txt");

/// The costliest cluster found, and its work: what the documentation of
/// `WORST_CASE_NODES_VISITED` says.
const COSTLIEST_CLUSTER: (&str, u64) = ("searched-free-2", 13_952);

fn nodes_visited(linearizer: &mut Linearizer, cluster: &LabelledCluster) -> Result<u64, String> {
    let result = linearizer
        .linearize(&cluster.graph, &FallbackOrder::by_position())
        .map_err(|error| error.to_string())?;
    Ok(result.work.nodes_visited)
}

#[test]
fn derived_searched_adversarial_clusters_stay_within_the_written_work_bound() {
    let mut linearizer = Linearizer::with_work_cap(WorkCap::Unlimited);
    let first_count = parse_labelled_clusters(FIRST_SEARCH).unwrap().len();
    let second_count = parse_labelled_clusters(SECOND_SEARCH).unwrap().len();
    assert_eq!(
        (first_count, second_count),
        (25, 41),
        "the searched clusters are versioned"
    );
    for text in [FIRST_SEARCH, SECOND_SEARCH, WORST_CASE_CLUSTERS] {
        for cluster in parse_labelled_clusters(text).unwrap() {
            let work = linearizer
                .linearize(&cluster.graph, &FallbackOrder::by_position())
                .unwrap()
                .work;
            let transaction_count = u64::try_from(cluster.graph.transaction_count()).unwrap();
            assert!(
                work.nodes_visited <= WORST_CASE_NODES_VISITED,
                "{}",
                cluster.label
            );
            assert!(
                work.minimum_cuts < transaction_count.max(1),
                "{}: {} cuts",
                cluster.label,
                work.minimum_cuts
            );
            assert!(work.phases <= 64 * work.minimum_cuts, "{}", cluster.label);
        }
    }
}

#[test]
fn derived_documented_worst_case_is_the_worst_of_the_versioned_set() {
    let mut linearizer = Linearizer::with_work_cap(WorkCap::Unlimited);
    let mut worst: Option<(u64, String)> = None;
    // Those of the searches have a second label there: the first file gives the one documented.
    for text in [WORST_CASE_CLUSTERS, FIRST_SEARCH, SECOND_SEARCH] {
        for cluster in parse_labelled_clusters(text).unwrap() {
            let work = nodes_visited(&mut linearizer, &cluster).unwrap();
            if worst.as_ref().is_none_or(|(most, _)| work > *most) {
                worst = Some((work, cluster.label.clone()));
            }
        }
    }
    let (most_nodes, worst_label) = worst.unwrap();
    assert_eq!((worst_label.as_str(), most_nodes), COSTLIEST_CLUSTER);
}
