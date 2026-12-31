// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! A block filled from a whole mempool, not from one cluster.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    reason = "a failure is the test failure, with its location"
)]

use bitcoin2050_mempool_cluster::{
    ClusterTransaction, DependencyGraph, FallbackOrder, FeeAndWeight, FeeRateError, FillBlockError,
    GraphError, MAX_CLUSTER_TRANSACTIONS, MAX_TRANSACTION_FEE_SATS, MAX_TRANSACTION_WEIGHT_UNITS,
    TransactionPosition, TransactionSet, compare_fee_rates, fill_block, linearize,
};

fn paying(fee_sats: i64, weight_units: i64) -> FeeAndWeight {
    FeeAndWeight::transaction(fee_sats, weight_units).unwrap()
}

/// A child that pays for its parent goes with it, before a transaction that pays less than the two together.
#[test]
fn passing_a_child_brings_its_parent_into_the_block() {
    let transactions = [
        (paying(1_000, 800), &[][..]),
        (paying(0, 800), &[]),
        (paying(5_000, 800), &[1]),
        (paying(3_000, 800), &[]),
    ];
    let block = fill_block(&transactions, 4_000).unwrap();
    assert_eq!(block.transactions, [3, 1, 2, 0]);
    assert_eq!((block.fee_sats, block.weight_units), (9_000, 3_200));
}

/// The first chunk of a cluster does not fit: its second one, alone, would spend what is not in the block.
#[test]
fn breaking_what_depends_on_a_transaction_left_out_is_left_too() {
    let transactions = [
        (paying(9_000, 3_000), &[][..]),
        (paying(100, 400), &[0]),
        (paying(200, 1_000), &[]),
    ];
    let block = fill_block(&transactions, 2_000).unwrap();
    assert_eq!(block.transactions, [2]);
}

#[test]
fn breaking_a_list_that_no_mempool_holds_is_refused() {
    let unknown = [(paying(1, 400), &[7][..])];
    let error = fill_block(&unknown, 4_000).unwrap_err();
    assert_eq!(
        error,
        FillBlockError::UnknownParent {
            child: 0,
            parent: 7
        }
    );
    assert_eq!(
        error.to_string(),
        "transaction 0 depends on transaction 7, which is not in the list"
    );

    let parents: Vec<Vec<usize>> = (0..=MAX_CLUSTER_TRANSACTIONS)
        .map(|place| place.checked_sub(1).into_iter().collect())
        .collect();
    let chain: Vec<_> = parents
        .iter()
        .map(|parents| (paying(1, 400), parents.as_slice()))
        .collect();
    let too_large = FillBlockError::ClusterTooLarge {
        transaction_count: 65,
        member: 0,
    };
    assert_eq!(fill_block(&chain, 400_000), Err(too_large.clone()));
    assert_eq!(
        too_large.to_string(),
        "65 transactions depend on one another, transaction 0 among them: 64 at most"
    );
    let longest = &chain[..MAX_CLUSTER_TRANSACTIONS];
    assert_eq!(fill_block(longest, 400_000).unwrap().transactions.len(), 64);
}

/// A room worked out by a subtraction may be below zero: an empty block would hide it. None at all is an empty block.
#[test]
fn breaking_a_room_below_zero_is_refused() {
    let waiting = [(paying(1, 400), &[][..])];
    let error = fill_block(&waiting, -5).unwrap_err();
    assert_eq!(
        error,
        FillBlockError::NegativeRoom {
            most_weight_units: -5
        }
    );
    assert_eq!(
        error.to_string(),
        "a room of -5 weight units: it cannot be below zero"
    );
    assert_eq!(fill_block(&waiting, 0).unwrap().transactions.len(), 0);
}

/// The places are those of the list, and not of the cluster that the crate made for itself.
#[test]
fn breaking_a_circle_is_said_with_its_places_in_the_list() {
    let alone = (paying(1, 400), &[][..]);
    let mut transactions = vec![alone; 200];
    transactions[150].1 = &[150];
    let error = fill_block(&transactions, 4_000).unwrap_err();
    assert_eq!(error, FillBlockError::DependsOnItself { transaction: 150 });
    assert_eq!(
        error.to_string(),
        "transaction 150 lists itself as a parent"
    );

    transactions[150].1 = &[151];
    transactions[151].1 = &[150];
    transactions[170].1 = &[151];
    let circle = fill_block(&transactions, 4_000).unwrap_err();
    let expected = FillBlockError::DependencyCycle {
        transactions: vec![150, 151, 170],
    };
    assert_eq!(circle, expected);
    assert_eq!(
        circle.to_string(),
        "transactions [150, 151, 170] depend on one another in a circle: none can come first"
    );
}

/// Whoever runs a mempool may count against a transaction, down to fees below zero.
#[test]
fn breaking_what_costs_more_than_it_brings_is_left_out() {
    let transactions = [
        (paying(100, 400), &[][..]),
        (paying(-900, 400), &[]),
        // Worth it with its parent, which costs: both go in.
        (paying(-50, 400), &[]),
        (paying(200, 400), &[2]),
        // Not worth it: neither does.
        (paying(-500, 400), &[]),
        (paying(200, 400), &[4]),
        (paying(0, 400), &[]),
    ];
    let block = fill_block(&transactions, 4_000).unwrap();
    assert_eq!(block.transactions, [0, 2, 3, 6]);
    assert_eq!(block.fee_sats, 250);
}

/// Five thousand transactions of the highest fee pay more than an `i64` holds.
#[test]
fn breaking_the_highest_fees_are_added_without_a_limit() {
    const COUNT: usize = 5_000;
    let dearest = paying(MAX_TRANSACTION_FEE_SATS, 400);
    let transactions = vec![(dearest, &[][..]); COUNT];

    let block = fill_block(&transactions, 4_000_000).unwrap();

    assert_eq!(block.transactions.len(), COUNT);
    let total_sats = i128::from(MAX_TRANSACTION_FEE_SATS) * 5_000;
    assert!(total_sats > i128::from(i64::MAX));
    assert_eq!(block.fee_sats, total_sats);
}

#[test]
fn neutral_nothing_waits_or_nothing_fits_makes_an_empty_block() {
    let nothing = fill_block(&[], 4_000_000).unwrap();
    assert_eq!(nothing.transactions, Vec::<usize>::new());
    let too_heavy = fill_block(&[(paying(1, 400), &[][..])], 399).unwrap();
    assert_eq!(too_heavy, nothing);
}

/// The fees of the best paid chunks, one after the other, until one does not fit. The clusters are twenty places of the
/// list each.
fn fees_until_the_first_that_does_not_fit(
    transactions: &[(FeeAndWeight, &[usize])],
    most_weight_units: i64,
) -> i128 {
    let mut chunks = Vec::new();
    for (index, cluster) in transactions.chunks(20).enumerate() {
        let within: Vec<Vec<usize>> = cluster
            .iter()
            .map(|(_, parents)| parents.iter().map(|parent| parent - index * 20).collect())
            .collect();
        let list: Vec<(FeeAndWeight, &[usize])> = cluster
            .iter()
            .zip(&within)
            .map(|((paid, _), parents)| (*paid, parents.as_slice()))
            .collect();
        let graph = DependencyGraph::of_list(&list).unwrap();
        let ordered = linearize(&graph, &FallbackOrder::by_position()).unwrap();
        chunks.extend(ordered.chunks.iter().map(|chunk| chunk.fee_and_weight));
    }
    chunks.sort_by(|left, right| compare_fee_rates(*right, *left));
    let (mut fee_sats, mut weight_units) = (0, 0);
    for chunk in chunks {
        weight_units += chunk.weight_units();
        if weight_units > most_weight_units {
            break;
        }
        fee_sats += i128::from(chunk.fee_sats());
    }
    fee_sats
}

/// Hundreds of transactions drawn from a seed: whatever the room, a parent comes before its child, nothing is
/// there twice, the total is right, and the block never earns less than one that stops at the first chunk that
/// does not fit.
#[test]
fn derived_a_block_of_any_size_can_be_mined_as_it_is() {
    let mut state = 0x2050_u64;
    let mut draw = |bound: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        usize::try_from(state % bound).unwrap()
    };
    let mut parents: Vec<Vec<usize>> = Vec::new();
    for place in 0..600_usize {
        // Clusters of twenty at most.
        let first = place - place % 20;
        let count = draw(3).min(place - first);
        parents.push(
            (0..count)
                .map(|_| first + draw((place - first) as u64))
                .collect(),
        );
    }
    let transactions: Vec<_> = parents
        .iter()
        .map(|parents| {
            let fee_sats = i64::try_from(draw(20_000)).unwrap();
            let weight_units = i64::try_from(400 + draw(4_000)).unwrap();
            (paying(fee_sats, weight_units), parents.as_slice())
        })
        .collect();
    for most_weight_units in [1_000, 40_000, 400_000, 4_000_000] {
        let block = fill_block(&transactions, most_weight_units).unwrap();
        let mut is_mined = vec![false; transactions.len()];
        let (mut fee_sats, mut weight_units) = (0, 0);
        for &place in &block.transactions {
            assert!(!is_mined[place]);
            assert!(transactions[place].1.iter().all(|parent| is_mined[*parent]));
            is_mined[place] = true;
            fee_sats += i128::from(transactions[place].0.fee_sats());
            weight_units += transactions[place].0.weight_units();
        }
        assert!(weight_units <= most_weight_units);
        assert!(
            fee_sats >= fees_until_the_first_that_does_not_fit(&transactions, most_weight_units)
        );
        assert_eq!(
            (block.fee_sats, block.weight_units),
            (fee_sats, weight_units)
        );
    }
    let everything = fill_block(&transactions, 4_000_000).unwrap();
    assert_eq!(everything.transactions.len(), transactions.len());
}

/// A set shows its members: `TransactionSet(6)` would read as six transactions.
#[test]
fn derived_a_set_shows_the_positions_it_holds() {
    use bitcoin2050_mempool_cluster::TransactionSet;

    let positions = [1, 2].map(|index| TransactionPosition::new(index).unwrap());
    let set = TransactionSet::from_positions(positions);
    assert_eq!(set.to_string(), "{1, 2}");
    assert_eq!(format!("{set:?}"), "TransactionSet{1, 2}");
    assert_eq!(TransactionSet::EMPTY.to_string(), "{}");
}

/// What weighs nothing has no rate: compared, it is equal to everything, and one of them in a list was enough to give the
/// others back in a wrong order, or to stop the program. A sum of no transaction is such a value, and a graph gives one
/// for a place where there is none.
#[test]
fn breaking_what_weighs_nothing_is_refused_by_its_place() {
    let alone = DependencyGraph::of_list(&[(paying(1, 1), &[])]).unwrap();
    let nothing = alone.fee_and_weight(TransactionPosition::new(1).unwrap());
    assert!(nothing.is_empty());
    let mut list: Vec<(FeeAndWeight, &[usize])> = vec![(paying(5, 3), &[]); 100];
    list[70] = (nothing, &[]);
    let error = FeeRateError::WeightOutOfRange { weight_units: 0 };

    let refusal = fill_block(&list, 1_000).unwrap_err();

    let transaction = 70;
    assert_eq!(
        refusal,
        FillBlockError::NotOneTransaction { transaction, error }
    );
    assert_eq!(
        refusal.to_string(),
        "transaction 70: weight 0 is outside 1 to 4194303 units for a transaction, 1 to 268435392 for a cluster"
    );
    let source = std::error::Error::source(&refusal).unwrap();
    assert_eq!(source.to_string(), error.to_string());
    let position = TransactionPosition::new(1).unwrap();
    let graph = DependencyGraph::of_list(&list[69..72]);
    assert_eq!(
        graph,
        Err(GraphError::NotOneTransaction { position, error })
    );
}

/// The total of a cluster has the type of a transaction, and up to sixty-four times its bounds. Sixty-four of them would
/// make sums that nothing here can compare: the graph is refused, and the largest transactions still make one.
#[test]
fn breaking_a_total_is_no_transaction_of_a_cluster() {
    let cluster_of = |one: FeeAndWeight| {
        let transactions: Vec<ClusterTransaction> = TransactionPosition::all()
            .map(|position| ClusterTransaction {
                position,
                fee_and_weight: one,
                parents: TransactionSet::EMPTY,
            })
            .collect();
        DependencyGraph::new(&transactions)
    };
    let largest = paying(MAX_TRANSACTION_FEE_SATS, MAX_TRANSACTION_WEIGHT_UNITS);
    let weight_units = MAX_TRANSACTION_WEIGHT_UNITS + 1;
    let fee_sats = MAX_TRANSACTION_FEE_SATS + 1;
    let position = TransactionPosition::new(0).unwrap();

    assert_eq!(cluster_of(largest).unwrap().transaction_count(), 64);
    for (total, error) in [
        (
            FeeAndWeight::set_total(1, weight_units).unwrap(),
            FeeRateError::WeightOutOfRange { weight_units },
        ),
        (
            FeeAndWeight::set_total(fee_sats, 1).unwrap(),
            FeeRateError::FeeOutOfRange { fee_sats },
        ),
    ] {
        let refusal = GraphError::NotOneTransaction { position, error };
        assert_eq!(cluster_of(total), Err(refusal));
    }
}

/// Things that depend on nothing and pay the same rate, whatever they weigh.
#[test]
fn neutral_equal_items_keep_the_order_of_the_list() {
    let list = [3, 1, 2, 5, 4].map(|times| (paying(7 * times, 10 * times), &[][..]));

    let block = fill_block(&list, 1_000).unwrap();

    assert_eq!(block.transactions, [0, 1, 2, 3, 4]);
}

/// At the same rate too, whatever the clusters: the list decides, and a child that comes before its parent in it still
/// waits for that parent.
#[test]
fn derived_chunks_of_the_same_rate_are_in_the_order_of_the_list() {
    let dear = paying(200, 100);
    let plain = paying(100, 100);

    let child_last = fill_block(&[(dear, &[]), (plain, &[]), (plain, &[0])], 1_000);
    let child_first = fill_block(
        &[(plain, &[2]), (plain, &[]), (plain, &[]), (plain, &[])],
        1_000,
    );

    assert_eq!(child_last.unwrap().transactions, [0, 1, 2]);
    assert_eq!(child_first.unwrap().transactions, [1, 2, 0, 3]);
}
