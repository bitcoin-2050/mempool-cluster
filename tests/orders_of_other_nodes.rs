// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! The clusters whose best order is written in the tests that nodes check themselves with: this crate gives the same one, transaction by
//! transaction, ties included. Where they come from is in `tests/data/README.md`.

mod support;

use bitcoin2050_mempool_cluster::{
    DiagramComparison, FallbackOrder, FeeAndWeight, FeeRateDiagram, LinearizationQuality,
    check_linearization, linearize,
};
use support::cluster_files::{parse_graph, parse_positions};

const KNOWN_ORDERS: &str = include_str!("data/known-orders.json");
const CLUSTER_COUNT: usize = 227;

/// Each cluster and its order, one pair on each line.
fn known_orders() -> Vec<(&'static str, &'static str)> {
    let mut known = Vec::new();
    for line in KNOWN_ORDERS.lines() {
        let row = line.trim_end_matches(',').strip_prefix("[\"");
        let row = row.and_then(|row| row.strip_suffix("\"]"));
        if let Some(pair) = row.and_then(|row| row.split_once("\", \"")) {
            known.push(pair);
        }
    }
    assert_eq!(known.len(), CLUSTER_COUNT);
    known
}

#[test]
fn passing_every_known_cluster_gets_its_known_order() {
    for (listed, order) in known_orders() {
        let graph = parse_graph(listed).unwrap();
        let result = linearize(&graph, &FallbackOrder::by_position()).unwrap();
        assert_eq!(result.quality, LinearizationQuality::Optimal, "{listed}");
        assert_eq!(
            result.linearize_order,
            parse_positions(order).unwrap(),
            "{listed}"
        );
    }
}

/// What a mempool keeps may be in another order, never one that brings its fees later.
#[test]
fn derived_the_order_kept_brings_the_fees_as_soon_as_the_known_one() {
    for (listed, order) in known_orders() {
        let graph = parse_graph(listed).unwrap();
        let kept = linearize(&graph, &FallbackOrder::by_position())
            .unwrap()
            .mempool_order;
        check_linearization(&graph, &kept).unwrap();
        let known = parse_positions(order).unwrap();
        assert_eq!(
            FeeRateDiagram::of_linearization(&graph, &kept).unwrap(),
            FeeRateDiagram::of_linearization(&graph, &known).unwrap(),
            "{listed}"
        );
    }
}

/// The fee and the weight of each chunk, the best first.
type Chunks = [(i64, i64)];

fn diagram_of(chunks: &Chunks) -> FeeRateDiagram {
    let fee_rates: Vec<FeeAndWeight> = chunks
        .iter()
        .map(|(fee_sats, weight_units)| FeeAndWeight::set_total(*fee_sats, *weight_units).unwrap())
        .collect();
    FeeRateDiagram::from_chunk_fee_rates(&fee_rates).unwrap()
}

/// The fees of what a replacement leaves in the mempool, against those before it: nodes take the replacement that is better everywhere.
#[test]
fn inverse_each_known_pair_of_diagrams_compares_the_same_from_both_sides() {
    use DiagramComparison::{Better, Equal, Incomparable, Worse};
    let before = [(950, 300), (100, 100)];
    let known: [(&Chunks, &Chunks, DiagramComparison); 10] = [
        (&before, &[(1_000, 300), (50, 100)], Better),
        (&before, &[(1_000, 300), (0, 100)], Incomparable),
        (&before, &[(1_100, 300)], Better),
        (&before, &[(1_100, 100), (0, 100)], Better),
        (&before, &[(750, 100), (249, 250), (151, 650)], Incomparable),
        (&before, &[(750, 100), (250, 250), (150, 150)], Better),
        (&before, &before, Equal),
        // As much in all, for more weight.
        (&[(950, 300), (100, 99)], &before, Worse),
        (
            &[(950, 300), (100, 99)],
            &[(950, 300), (100, 100), (0, 1), (0, 1)],
            Worse,
        ),
        (
            &[(950, 300), (100, 99)],
            &[(950, 300), (100, 100), (0, 1), (0, 1), (1, 1)],
            Incomparable,
        ),
    ];
    for (old_chunks, new_chunks, expected) in known {
        let [old, new] = [old_chunks, new_chunks].map(diagram_of);
        assert_eq!(new.compare(&old), expected, "{new_chunks:?}");
        let from_the_other_side = match expected {
            Better => Worse,
            Worse => Better,
            Equal | Incomparable => expected,
        };
        assert_eq!(old.compare(&new), from_the_other_side, "{new_chunks:?}");
    }
}
