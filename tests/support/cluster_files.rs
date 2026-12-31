// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Reads the clusters of `tests/data`: one per line, a label, then
//! `position:fee:weight:ancestors` for each transaction, separated by semicolons. The
//! ancestors are a hexadecimal mask of positions, the transaction itself left out.

use bitcoin2050_mempool_cluster::{
    ClusterTransaction, DependencyGraph, FeeAndWeight, TransactionPosition, TransactionSet,
};

/// What stands for an empty list.
const EMPTY_LIST: &str = "-";

/// One labelled cluster.
pub(crate) struct LabelledCluster {
    pub(crate) label: String,
    pub(crate) graph: DependencyGraph,
}

/// Every cluster of the file's text, in file order.
pub(crate) fn parse_labelled_clusters(text: &str) -> Result<Vec<LabelledCluster>, String> {
    let mut clusters = Vec::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let (label, listed) = line
            .split_once(' ')
            .ok_or_else(|| format!("line without a cluster: {line}"))?;
        clusters.push(LabelledCluster {
            label: label.to_owned(),
            graph: parse_graph(listed)?,
        });
    }
    Ok(clusters)
}

pub(crate) fn parse_graph(listed: &str) -> Result<DependencyGraph, String> {
    let mut transactions = Vec::new();
    if listed != EMPTY_LIST {
        for entry in listed.split(';') {
            transactions.push(parse_transaction(entry)?);
        }
    }
    DependencyGraph::new(&transactions).map_err(|error| error.to_string())
}

fn parse_transaction(entry: &str) -> Result<ClusterTransaction, String> {
    let parts: Vec<&str> = entry.split(':').collect();
    let [position, fee, weight, ancestors] = parts.as_slice() else {
        return Err(format!("transaction entry {entry} has not four parts"));
    };
    let fee_sats = fee.parse().map_err(|_| format!("fee {fee}"))?;
    let weight_units = weight.parse().map_err(|_| format!("weight {weight}"))?;
    let ancestor_mask =
        u64::from_str_radix(ancestors, 16).map_err(|_| format!("mask {ancestors}"))?;
    Ok(ClusterTransaction {
        position: parse_position(position)?,
        fee_and_weight: FeeAndWeight::transaction(fee_sats, weight_units)
            .map_err(|error| error.to_string())?,
        parents: set_of_mask(ancestor_mask),
    })
}

fn set_of_mask(mask: u64) -> TransactionSet {
    TransactionPosition::all()
        .filter(|position| mask & (1_u64 << position.index()) != 0)
        .collect()
}

fn parse_position(text: &str) -> Result<TransactionPosition, String> {
    let index = text.parse().map_err(|_| format!("position {text}"))?;
    TransactionPosition::new(index).ok_or_else(|| format!("position {index} is not below 64"))
}

/// An order: positions separated by commas.
#[allow(
    dead_code,
    reason = "the benchmark includes this file too, and reads no order"
)]
pub(crate) fn parse_positions(listed: &str) -> Result<Vec<TransactionPosition>, String> {
    if listed == EMPTY_LIST {
        return Ok(Vec::new());
    }
    listed.split(',').map(parse_position).collect()
}
