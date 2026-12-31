// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The work cap and its fallback: past [`DEFAULT_WORK_CAP_NODES`] nodes visited, a cluster gets
//! the ancestor-set order, post-linearized, instead of the exact optimum. Checked on the
//! clusters of `data/worst-case`, the only ones known to reach the cap: the sampled ones never
//! do (`tests/reference_corpus.rs`).

mod support;

use bitcoin2050_mempool_cluster::FallbackOrder;
use bitcoin2050_mempool_cluster::post_linearize;
use bitcoin2050_mempool_cluster::{
    ClusterLinearization, DEFAULT_WORK_CAP_NODES, FeeAndWeight, LinearizationQuality,
    LinearizeError, Linearizer, MAX_NODES_VISITED_PAST_THE_CAP, WorkCap, fill_block,
};
use bitcoin2050_mempool_cluster::{
    DiagramComparison, FeeRateDiagram, check_linearization, chunk_linearization,
};
use support::cluster_files::{LabelledCluster, parse_labelled_clusters};

const FIRST_SEARCH: &str = include_str!("data/worst-case/first-search.txt");
const SECOND_SEARCH: &str = include_str!("data/worst-case/second-search.txt");
const WORST_CASE_CLUSTERS: &str = include_str!("data/worst-case/clusters.txt");

/// The costliest cluster known for the exact algorithm.
const COSTLIEST_KNOWN_CLUSTER: &str = "searched-free-2";

/// The 66 clusters of the guided searches, then the worst-case set.
fn adversarial_clusters() -> Result<Vec<LabelledCluster>, String> {
    let mut clusters = Vec::new();
    for text in [FIRST_SEARCH, SECOND_SEARCH, WORST_CASE_CLUSTERS] {
        clusters.extend(parse_labelled_clusters(text)?);
    }
    Ok(clusters)
}

fn linearize_with(
    work_cap: WorkCap,
    cluster: &LabelledCluster,
) -> Result<ClusterLinearization, LinearizeError> {
    Linearizer::with_work_cap(work_cap).linearize(&cluster.graph, &FallbackOrder::by_position())
}

/// What a fallback must be: a linearization, post-linearized, chunked as reported.
fn assert_valid_fallback(cluster: &LabelledCluster, result: &ClusterLinearization) {
    let label = &cluster.label;
    assert_eq!(
        result.quality,
        LinearizationQuality::WorkCapFallback,
        "{label}"
    );
    assert_eq!(
        check_linearization(&cluster.graph, &result.mempool_order),
        Ok(()),
        "{label}"
    );
    assert_eq!(
        post_linearize(&cluster.graph, &result.linearize_order),
        Ok(result.mempool_order.clone()),
        "{label}"
    );
    assert_eq!(
        chunk_linearization(&cluster.graph, &result.mempool_order),
        Ok(result.chunks.clone()),
        "{label}"
    );
}

#[test]
fn breaking_costliest_known_cluster_falls_back_at_the_default_cap_with_a_valid_order() {
    let clusters = adversarial_clusters().unwrap();
    let costliest = clusters
        .iter()
        .find(|cluster| cluster.label == COSTLIEST_KNOWN_CLUSTER)
        .unwrap();
    let uncapped = linearize_with(WorkCap::Unlimited, costliest).unwrap();
    assert!(uncapped.work.nodes_visited > DEFAULT_WORK_CAP_NODES);
    let capped = linearize_with(WorkCap::DEFAULT, costliest).unwrap();
    assert_valid_fallback(costliest, &capped);
    assert!(capped.work.nodes_visited <= DEFAULT_WORK_CAP_NODES + MAX_NODES_VISITED_PAST_THE_CAP);
}

#[test]
fn derived_default_cap_holds_on_every_versioned_adversarial_cluster() {
    let clusters = adversarial_clusters().unwrap();
    let searched_count = parse_labelled_clusters(FIRST_SEARCH).unwrap().len()
        + parse_labelled_clusters(SECOND_SEARCH).unwrap().len();
    assert_eq!(searched_count, 66, "the searched clusters are versioned");
    let mut fallback_count = 0;
    for cluster in &clusters {
        let result = linearize_with(WorkCap::DEFAULT, cluster).unwrap();
        assert!(
            result.work.nodes_visited <= DEFAULT_WORK_CAP_NODES + MAX_NODES_VISITED_PAST_THE_CAP,
            "{}: {} nodes",
            cluster.label,
            result.work.nodes_visited
        );
        match result.quality {
            LinearizationQuality::Optimal => {
                assert!(result.work.nodes_visited <= DEFAULT_WORK_CAP_NODES);
            }
            LinearizationQuality::WorkCapFallback => {
                assert_valid_fallback(cluster, &result);
                fallback_count += 1;
            }
        }
    }
    assert!(
        fallback_count > 0,
        "the adversarial clusters must reach the cap"
    );
}

/// Whatever the cap, the work stops within its written bound past it, and a result called optimal
/// took no more than the cap.
#[test]
fn breaking_no_cap_is_passed_by_more_than_the_written_bound() {
    const CAPS_TRIED: u64 = 40;
    for cluster in &adversarial_clusters().unwrap() {
        let needed = linearize_with(WorkCap::Unlimited, cluster)
            .unwrap()
            .work
            .nodes_visited;
        let last_caps = needed.saturating_sub(CAPS_TRIED)..=needed;
        let spread_caps = (0..CAPS_TRIED).map(|part| needed * part / CAPS_TRIED);
        for cap in spread_caps.chain(last_caps) {
            let result = linearize_with(WorkCap::NodesVisited(cap), cluster).unwrap();
            let largest_work = match result.quality {
                LinearizationQuality::Optimal => cap,
                LinearizationQuality::WorkCapFallback => cap + MAX_NODES_VISITED_PAST_THE_CAP,
            };
            assert!(
                result.work.nodes_visited <= largest_work,
                "{}: {} nodes with a cap of {cap}",
                cluster.label,
                result.work.nodes_visited
            );
        }
    }
}

#[test]
fn neutral_clusters_within_the_cap_get_exactly_the_uncapped_result() {
    let mut within_cap_count = 0;
    for cluster in &adversarial_clusters().unwrap() {
        let uncapped = linearize_with(WorkCap::Unlimited, cluster).unwrap();
        if uncapped.work.nodes_visited > DEFAULT_WORK_CAP_NODES {
            continue;
        }
        within_cap_count += 1;
        let capped = linearize_with(WorkCap::DEFAULT, cluster).unwrap();
        assert_eq!(capped, uncapped, "{}", cluster.label);
    }
    assert!(
        within_cap_count > 100,
        "{within_cap_count} clusters within the cap"
    );
}

#[test]
fn inverse_fallback_never_beats_the_uncapped_optimum() {
    for cluster in &adversarial_clusters().unwrap() {
        let capped = linearize_with(WorkCap::DEFAULT, cluster).unwrap();
        if capped.quality == LinearizationQuality::Optimal {
            continue;
        }
        let optimum = linearize_with(WorkCap::Unlimited, cluster).unwrap();
        let optimal_diagram =
            FeeRateDiagram::of_linearization(&cluster.graph, &optimum.mempool_order).unwrap();
        let fallback_diagram =
            FeeRateDiagram::of_linearization(&cluster.graph, &capped.mempool_order).unwrap();
        let comparison = optimal_diagram.compare(&fallback_diagram);
        assert!(
            matches!(
                comparison,
                DiagramComparison::Better | DiagramComparison::Equal
            ),
            "{}: {comparison:?}",
            cluster.label
        );
    }
}

#[test]
fn passing_same_cluster_at_the_same_cap_always_gives_the_same_result() {
    // Deterministic: no clock, no randomness, so a fallback is reproducible everywhere.
    let mut reused = Linearizer::new();
    for cluster in &adversarial_clusters().unwrap() {
        let first = reused
            .linearize(&cluster.graph, &FallbackOrder::by_position())
            .unwrap();
        let fresh = linearize_with(WorkCap::DEFAULT, cluster).unwrap();
        assert_eq!(first, fresh, "{}", cluster.label);
    }
}

/// The transactions of a cluster as `fill_block` takes them: what each pays and weighs, and the places of those it
/// depends on.
fn as_a_list(cluster: &LabelledCluster) -> Vec<(FeeAndWeight, Vec<usize>)> {
    let graph = &cluster.graph;
    let positions: Vec<_> = graph.positions().iter().collect();
    let place_of = |wanted| positions.iter().position(|position| *position == wanted);
    let listed = positions.iter().map(|&position| {
        let ancestors = graph.ancestors(position).iter();
        let parents = ancestors.filter(|&ancestor| ancestor != position);
        (
            graph.fee_and_weight(position),
            parents.filter_map(place_of).collect(),
        )
    });
    listed.collect()
}

/// A block whose cluster did not get its best order pays less than it could: whoever fills it has to know.
#[test]
fn breaking_a_block_says_that_a_cluster_was_too_costly_for_its_best_order() {
    const ROOM_FOR_ALL: i64 = i64::MAX;
    let clusters = adversarial_clusters().unwrap();
    for cluster in &clusters {
        let expected = linearize_with(WorkCap::DEFAULT, cluster).unwrap().quality;
        let owned = as_a_list(cluster);
        let mut waiting: Vec<(FeeAndWeight, &[usize])> = owned
            .iter()
            .map(|(fee_and_weight, parents)| (*fee_and_weight, parents.as_slice()))
            .collect();
        let alone = fill_block(&waiting, ROOM_FOR_ALL).unwrap();
        assert_eq!(alone.quality, expected, "{}", cluster.label);
        // An ordinary transaction after it changes nothing.
        waiting.push((FeeAndWeight::transaction(1_000, 400).unwrap(), &[]));
        let with_another = fill_block(&waiting, ROOM_FOR_ALL).unwrap();
        assert_eq!(with_another.quality, expected, "{}", cluster.label);
    }
}

/// The phase that pushes the most flow, among the clusters kept: 283 nodes from one search to the end of the next. Not
/// looked at in the middle of it, the cap would be passed by more than the bound, for a few caps out of thousands: each
/// one is tried.
#[test]
fn breaking_the_cap_is_looked_at_in_the_middle_of_a_phase() {
    const LONGEST_PHASE_CLUSTER: &str = "first-free-f4-s3-r0";
    let clusters = adversarial_clusters().unwrap();
    let cluster = clusters
        .iter()
        .find(|cluster| cluster.label == LONGEST_PHASE_CLUSTER)
        .unwrap();
    let whole = linearize_with(WorkCap::Unlimited, cluster).unwrap();
    let needed = whole.work.nodes_visited;
    let mut furthest = 0;

    for cap in 0..needed {
        let capped = linearize_with(WorkCap::NodesVisited(cap), cluster).unwrap();
        assert_eq!(capped.quality, LinearizationQuality::WorkCapFallback);
        furthest = furthest.max(capped.work.nodes_visited - cap);
    }

    assert!(furthest <= MAX_NODES_VISITED_PAST_THE_CAP, "{furthest}");
}
