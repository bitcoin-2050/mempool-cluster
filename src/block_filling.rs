// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! From all the transactions that wait, however many, to those of a block in their order: the clusters are
//! found, each is ordered on its own, and their chunks are taken from the best paid down.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;

use crate::chunking::Chunk;
use crate::fee_rate::{FeeAndWeight, FeeRateError, compare_fee_rates};
use crate::graph::{DependencyGraph, GraphError};
use crate::optimal::{ClusterLinearization, LinearizationQuality, LinearizeError, Linearizer};
use crate::output_order::FallbackOrder;
use crate::transaction_set::{MAX_CLUSTER_TRANSACTIONS, TransactionPosition};

/// The transactions of a block, chosen by [`fill_block`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FilledBlock {
    /// Their places in the list given, in the order of the block: parents before children.
    pub transactions: Vec<usize>,
    /// What they pay together, in satoshis: wide enough for any number of transactions, whatever each pays.
    pub fee_sats: i128,
    /// What they weigh together, in weight units.
    pub weight_units: i64,
    /// Whether every cluster of the list was put in its best order, or one of them at least was so costly to
    /// order that it got a simpler one: the block may then pay less than the best.
    pub quality: LinearizationQuality,
}

/// Why a block cannot be filled from a list of transactions.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FillBlockError {
    /// A transaction names a parent that is not in the list.
    UnknownParent {
        /// Its place in the list.
        child: usize,
        /// The place it names.
        parent: usize,
    },
    /// More transactions depend on one another than a node lets in its mempool.
    ClusterTooLarge {
        /// How many: more than [`MAX_CLUSTER_TRANSACTIONS`].
        transaction_count: usize,
        /// The place of one of them.
        member: usize,
    },
    /// A transaction names itself as a parent.
    DependsOnItself {
        /// Its place in the list.
        transaction: usize,
    },
    /// Dependencies turn in a circle: none of these transactions can come first.
    DependencyCycle {
        /// The places of those on the circle or behind it, in increasing order.
        transactions: Vec<usize>,
    },
    /// The fee and the weight are not those of one transaction, but a total, for instance.
    NotOneTransaction {
        /// Its place in the list.
        transaction: usize,
        /// What is out of bounds.
        error: FeeRateError,
    },
    /// The room is below zero: a subtraction went wrong before the call.
    NegativeRoom {
        /// What was given.
        most_weight_units: i64,
    },
    /// A cluster could not be ordered: a fault of this crate.
    Linearize(LinearizeError),
}

impl fmt::Display for FillBlockError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FillBlockError::UnknownParent { child, parent } => write!(
                formatter,
                "transaction {child} depends on transaction {parent}, which is not in the list"
            ),
            FillBlockError::ClusterTooLarge {
                transaction_count,
                member,
            } => write!(
                formatter,
                "{transaction_count} transactions depend on one another, transaction {member} among them: \
                 {MAX_CLUSTER_TRANSACTIONS} at most"
            ),
            FillBlockError::DependsOnItself { transaction } => {
                write!(
                    formatter,
                    "transaction {transaction} lists itself as a parent"
                )
            }
            FillBlockError::DependencyCycle { transactions } => write!(
                formatter,
                "transactions {transactions:?} depend on one another in a circle: none can come first"
            ),
            FillBlockError::NotOneTransaction { transaction, error } => {
                write!(formatter, "transaction {transaction}: {error}")
            }
            FillBlockError::NegativeRoom { most_weight_units } => {
                write!(
                    formatter,
                    "a room of {most_weight_units} weight units: it cannot be below zero"
                )
            }
            FillBlockError::Linearize(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for FillBlockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FillBlockError::Linearize(error) => Some(error),
            FillBlockError::NotOneTransaction { error, .. } => Some(error),
            FillBlockError::UnknownParent { .. }
            | FillBlockError::ClusterTooLarge { .. }
            | FillBlockError::DependsOnItself { .. }
            | FillBlockError::DependencyCycle { .. }
            | FillBlockError::NegativeRoom { .. } => None,
        }
    }
}

/// Chooses the transactions of a block of `most_weight_units`, and their order. Each of `transactions` is
/// its fee and weight, and the places in the list of those it spends from.
///
/// The chunks of all the clusters are taken from the best paid down, as nodes do. When one does not fit,
/// the rest of its cluster is left too, which may depend on it, and the others are still tried. Chunks that
/// pay the same rate are taken in the order of the list, that of the first transaction of each, and a parent
/// before its child all the same. One whose fees are below zero is left out: it would cost more than it
/// brings.
///
/// Ordering a cluster never takes long, even one made on purpose to be costly: past a limit it gets a simpler
/// order, and [`FilledBlock::quality`] says so.
///
/// A transaction is small beside a block, and nothing earns more there but by the last places. With a few
/// large items and little room, a truck to load for example, another choice may earn more: this one does
/// not try them all.
///
/// # Errors
///
/// [`FillBlockError`]: the list is not one of transactions that a node keeps together, or the room is below zero.
pub fn fill_block(
    transactions: &[(FeeAndWeight, &[usize])],
    most_weight_units: i64,
) -> Result<FilledBlock, FillBlockError> {
    if most_weight_units < 0 {
        return Err(FillBlockError::NegativeRoom { most_weight_units });
    }
    let mut linearizer = Linearizer::new();
    let mut packages = Vec::new();
    let mut quality = LinearizationQuality::Optimal;
    for (cluster, members) in clusters_of(transactions)?.into_iter().enumerate() {
        let ordered = order_cluster(&members, transactions, &mut linearizer)?;
        if ordered.quality == LinearizationQuality::WorkCapFallback {
            quality = LinearizationQuality::WorkCapFallback;
        }
        packages.extend(packages_of(cluster, &members, &ordered));
    }
    // Stable: the packages of one cluster stay in their order, parents first.
    packages.sort_by(|left, right| {
        compare_fee_rates(right.fee_and_weight, left.fee_and_weight)
            .then(left.place_among_equals.cmp(&right.place_among_equals))
    });
    Ok(take_what_fits(packages, most_weight_units, quality))
}

/// A chunk of a cluster, to take whole or to leave whole.
struct Package {
    cluster: usize,
    /// Places in the list, in the order of the block.
    transactions: Vec<usize>,
    fee_and_weight: FeeAndWeight,
    /// Where it goes among those that pay the same rate: the place of its first transaction in the list, or
    /// that of the package of the same cluster and rate before it, when that one is later.
    place_among_equals: usize,
}

fn take_what_fits(
    packages: Vec<Package>,
    most_weight_units: i64,
    quality: LinearizationQuality,
) -> FilledBlock {
    let mut left_clusters = HashSet::new();
    let mut block = FilledBlock {
        transactions: Vec::new(),
        fee_sats: 0,
        weight_units: 0,
        quality,
    };
    for package in packages {
        let of_package = package.fee_and_weight;
        if of_package.fee_sats() < 0 {
            // From the best paid down: all that is left costs too.
            break;
        }
        if left_clusters.contains(&package.cluster) {
            continue;
        }
        let with_it = block.weight_units.saturating_add(of_package.weight_units());
        if with_it > most_weight_units {
            left_clusters.insert(package.cluster);
            continue;
        }
        block.weight_units = with_it;
        block.fee_sats = block
            .fee_sats
            .saturating_add(i128::from(of_package.fee_sats()));
        block.transactions.extend(package.transactions);
    }
    block
}

/// The groups of transactions that a parent links, directly or not: the places of each.
fn clusters_of(
    transactions: &[(FeeAndWeight, &[usize])],
) -> Result<Vec<Vec<usize>>, FillBlockError> {
    let mut neighbours = vec![Vec::new(); transactions.len()];
    for (child, (_, parents)) in transactions.iter().enumerate() {
        for &parent in *parents {
            let children = neighbours
                .get_mut(parent)
                .ok_or(FillBlockError::UnknownParent { child, parent })?;
            children.push(child);
            if let Some(of_child) = neighbours.get_mut(child) {
                of_child.push(parent);
            }
        }
    }
    let mut is_placed = vec![false; transactions.len()];
    let mut clusters = Vec::new();
    for first in 0..transactions.len() {
        let members = linked_to(first, &neighbours, &mut is_placed);
        if members.len() > MAX_CLUSTER_TRANSACTIONS {
            return Err(FillBlockError::ClusterTooLarge {
                transaction_count: members.len(),
                member: first,
            });
        }
        if !members.is_empty() {
            clusters.push(members);
        }
    }
    Ok(clusters)
}

/// `first` and all that is linked to it, in increasing order; nothing when it is placed already.
fn linked_to(first: usize, neighbours: &[Vec<usize>], is_placed: &mut [bool]) -> Vec<usize> {
    let mut members = Vec::new();
    let mut to_visit = vec![first];
    while let Some(place) = to_visit.pop() {
        match is_placed.get_mut(place) {
            Some(placed) if !*placed => *placed = true,
            _ => continue,
        }
        members.push(place);
        to_visit.extend(neighbours.get(place).into_iter().flatten());
    }
    members.sort_unstable();
    members
}

/// The best order of the transactions of a cluster.
fn order_cluster(
    members: &[usize],
    transactions: &[(FeeAndWeight, &[usize])],
    linearizer: &mut Linearizer,
) -> Result<ClusterLinearization, FillBlockError> {
    let within = |place: &usize| members.binary_search(place).ok();
    let chosen = || members.iter().filter_map(|place| transactions.get(*place));
    let parents: Vec<Vec<usize>> = chosen()
        .map(|(_, parents)| parents.iter().filter_map(within).collect())
        .collect();
    let list: Vec<(FeeAndWeight, &[usize])> = chosen()
        .zip(&parents)
        .map(|((fee_and_weight, _), parents)| (*fee_and_weight, parents.as_slice()))
        .collect();
    let graph = DependencyGraph::of_list(&list).map_err(|error| in_places(&error, members))?;
    linearizer
        .linearize(&graph, &FallbackOrder::by_position())
        .map_err(FillBlockError::Linearize)
}

/// The chunks of an ordered cluster, from its best paid.
fn packages_of(cluster: usize, members: &[usize], ordered: &ClusterLinearization) -> Vec<Package> {
    let in_order = |chunk: &Chunk| {
        let positions = ordered.mempool_order.iter();
        positions
            .filter(|position| chunk.transactions.contains(**position))
            .filter_map(|position| members.get(position.index()).copied())
            .collect()
    };
    let mut packages: Vec<Package> = Vec::with_capacity(ordered.chunks.len());
    for chunk in &ordered.chunks {
        let transactions: Vec<usize> = in_order(chunk);
        let first_place = transactions.iter().min().copied().unwrap_or_default();
        let place_before = packages
            .last()
            .filter(|before| {
                compare_fee_rates(before.fee_and_weight, chunk.fee_and_weight) == Ordering::Equal
            })
            .map_or(0, |before| before.place_among_equals);
        packages.push(Package {
            cluster,
            transactions,
            fee_and_weight: chunk.fee_and_weight,
            place_among_equals: first_place.max(place_before),
        });
    }
    packages
}

/// The refusal of the graph of a cluster, with the places in the list of its `members` instead of the
/// positions in the cluster, which the caller never sees.
fn in_places(error: &GraphError, members: &[usize]) -> FillBlockError {
    let place_of = |position: TransactionPosition| {
        members.get(position.index()).copied().unwrap_or(usize::MAX)
    };
    match error {
        GraphError::SelfDependency { position } | GraphError::DuplicatePosition { position } => {
            FillBlockError::DependsOnItself {
                transaction: place_of(*position),
            }
        }
        GraphError::UnknownParent { child, parent } => FillBlockError::UnknownParent {
            child: place_of(*child),
            parent: place_of(*parent),
        },
        GraphError::PositionOutOfRange { .. } => FillBlockError::ClusterTooLarge {
            transaction_count: members.len(),
            member: members.first().copied().unwrap_or_default(),
        },
        GraphError::DependencyCycle { unplaceable } => FillBlockError::DependencyCycle {
            transactions: unplaceable.iter().map(place_of).collect(),
        },
        GraphError::NotOneTransaction { position, error } => FillBlockError::NotOneTransaction {
            transaction: place_of(*position),
            error: *error,
        },
    }
}
