// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Reads the results of the reference implementation kept in `tests/data`: each cluster it
//! ordered, and the orders it gave.

use std::collections::BTreeMap;

use bitcoin2050_mempool_cluster::{
    DependencyGraph, FallbackOrder, FeeAndWeight, TransactionPosition,
};

use super::cluster_files::{parse_graph, parse_positions};

/// One cluster and the reference's results on it.
#[derive(Debug, Clone)]
pub(crate) struct ReferenceCluster {
    pub(crate) cluster_id: u64,
    pub(crate) source: String,
    pub(crate) graph: DependencyGraph,
    pub(crate) fallback_order: FallbackOrder,
    pub(crate) optimal_order: Vec<TransactionPosition>,
    /// Whether two runs with different random seeds gave the same order.
    pub(crate) seeds_agree: bool,
    /// The order within the budget a mempool gives a new transaction.
    pub(crate) budgeted_order: Vec<TransactionPosition>,
    pub(crate) is_budgeted_order_optimal: bool,
    /// The optimal order once post-linearized: the order a mempool keeps.
    pub(crate) post_linearized_order: Vec<TransactionPosition>,
}

/// Everything one file holds.
#[derive(Debug, Default)]
pub(crate) struct ReferenceRecords {
    pub(crate) clusters: Vec<ReferenceCluster>,
    /// The chunks of orders the reference could not prove optimal, by cluster.
    pub(crate) unproven_chunk_rates_by_id: BTreeMap<u64, Vec<Vec<FeeAndWeight>>>,
}

/// Parses a whole file.
pub(crate) fn parse_reference_records(text: &str) -> Result<ReferenceRecords, String> {
    let mut records = ReferenceRecords::default();
    for (line_index, line) in text.lines().enumerate() {
        let fields = parse_fields(line);
        let parsed = match line.split(' ').next() {
            Some("cluster") => parse_cluster(&fields).map(|cluster| records.clusters.push(cluster)),
            Some("actual") => parse_unproven(&fields).map(|(cluster_id, chunk_rates)| {
                records
                    .unproven_chunk_rates_by_id
                    .insert(cluster_id, chunk_rates);
            }),
            _ => Err("unknown line kind".to_owned()),
        };
        parsed.map_err(|message| format!("line {}: {message}", line_index + 1))?;
    }
    Ok(records)
}

fn parse_fields(line: &str) -> BTreeMap<&str, &str> {
    line.split(' ')
        .filter_map(|field| field.split_once('='))
        .collect()
}

fn field<'line>(fields: &BTreeMap<&str, &'line str>, name: &str) -> Result<&'line str, String> {
    fields
        .get(name)
        .copied()
        .ok_or_else(|| format!("missing field {name}"))
}

fn cluster_id(fields: &BTreeMap<&str, &str>) -> Result<u64, String> {
    let text = field(fields, "id")?;
    text.parse().map_err(|_| format!("id {text}"))
}

fn flag(fields: &BTreeMap<&str, &str>, name: &str) -> Result<bool, String> {
    parse_flag(field(fields, name)?)
}

fn parse_flag(text: &str) -> Result<bool, String> {
    match text {
        "0" => Ok(false),
        "1" => Ok(true),
        other => Err(format!("{other} is not 0 or 1")),
    }
}

fn parse_cluster(fields: &BTreeMap<&str, &str>) -> Result<ReferenceCluster, String> {
    let graph = parse_graph(field(fields, "transactions")?)?;
    let fallback = parse_positions(field(fields, "fallback")?)?;
    let fallback_order =
        FallbackOrder::from_lowest_first(&graph, &fallback).map_err(|error| error.to_string())?;
    Ok(ReferenceCluster {
        cluster_id: cluster_id(fields)?,
        source: field(fields, "source")?.to_owned(),
        graph,
        fallback_order,
        optimal_order: parse_positions(field(fields, "optimal")?)?,
        seeds_agree: flag(fields, "seeds_agree")?,
        budgeted_order: parse_positions(field(fields, "acceptable")?)?,
        is_budgeted_order_optimal: flag(fields, "acceptable_optimal")?,
        post_linearized_order: parse_positions(field(fields, "post_linearized")?)?,
    })
}

/// The cluster of the line, and the chunks of each order not proven optimal: lists separated
/// by bars, of `fee/weight` separated by commas.
fn parse_unproven(fields: &BTreeMap<&str, &str>) -> Result<(u64, Vec<Vec<FeeAndWeight>>), String> {
    let mut chunk_lists = Vec::new();
    let listed = field(fields, "suboptimal")?;
    if listed != "-" {
        for chunk_list in listed.split('|') {
            let chunk_rates: Result<Vec<_>, _> = chunk_list.split(',').map(parse_chunk).collect();
            chunk_lists.push(chunk_rates?);
        }
    }
    Ok((cluster_id(fields)?, chunk_lists))
}

/// A chunk's total, which may exceed one transaction's bounds.
fn parse_chunk(text: &str) -> Result<FeeAndWeight, String> {
    let (fee, weight) = text
        .split_once('/')
        .ok_or_else(|| format!("chunk {text}"))?;
    let fee_sats = fee.parse().map_err(|_| format!("chunk fee {fee}"))?;
    let weight_units = weight
        .parse()
        .map_err(|_| format!("chunk weight {weight}"))?;
    FeeAndWeight::set_total(fee_sats, weight_units).map_err(|error| error.to_string())
}

/// The orders the reference gives a labelled cluster.
#[derive(Debug, Clone)]
pub(crate) struct ReferenceOrders {
    pub(crate) label: String,
    pub(crate) is_optimal: bool,
    pub(crate) linearize_order: Vec<TransactionPosition>,
    pub(crate) post_linearized_order: Vec<TransactionPosition>,
}

/// Parses `fresh-clusters-reference.txt`: a label, a flag and two orders per line.
pub(crate) fn parse_reference_orders(text: &str) -> Result<Vec<ReferenceOrders>, String> {
    let mut orders = Vec::new();
    for line in text.lines().filter(|line| !line.starts_with('#')) {
        let parts: Vec<&str> = line.split(' ').collect();
        let [label, is_optimal, linearized, post_linearized] = parts.as_slice() else {
            return Err(format!("line without four fields: {line}"));
        };
        orders.push(ReferenceOrders {
            label: (*label).to_owned(),
            is_optimal: parse_flag(is_optimal)?,
            linearize_order: parse_positions(linearized)?,
            post_linearized_order: parse_positions(post_linearized)?,
        });
    }
    Ok(orders)
}
