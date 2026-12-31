// Copyright 2026 Mounir R'Quiba
// SPDX-License-Identifier: Apache-2.0

//! Positions of transactions in a cluster, sets of them, and tables indexed by them.
//!
//! A cluster holds at most 64 transactions (the network's limit), so a set of transactions is
//! one 64-bit mask and a position is a number below 64 by construction: no table indexed by a
//! position can be read out of bounds.

use std::fmt;
use std::ops::{Index, IndexMut};

/// Most transactions one cluster holds.
pub const MAX_CLUSTER_TRANSACTIONS: usize = 64;

/// The position of a transaction in its cluster, always below [`MAX_CLUSTER_TRANSACTIONS`].
///
/// Positions may leave holes: a cluster of three transactions can use positions 0, 5 and 9.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TransactionPosition(u8);

impl TransactionPosition {
    /// The position `index`, or `None` when it is not below [`MAX_CLUSTER_TRANSACTIONS`].
    #[must_use]
    pub fn new(index: usize) -> Option<Self> {
        if index >= MAX_CLUSTER_TRANSACTIONS {
            return None;
        }
        u8::try_from(index).ok().map(Self)
    }

    /// The position as a table index, below [`MAX_CLUSTER_TRANSACTIONS`].
    #[must_use]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }

    /// Every position, from 0 to 63.
    pub fn all() -> impl Iterator<Item = Self> {
        (0..MAX_CLUSTER_TRANSACTIONS).filter_map(Self::new)
    }
}

impl fmt::Display for TransactionPosition {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

/// A set of transaction positions of one cluster.
#[derive(Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct TransactionSet(u64);

/// The positions it holds: `{1, 2}`.
impl fmt::Display for TransactionSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("{")?;
        for (rank, position) in self.iter().enumerate() {
            let separator = if rank == 0 { "" } else { ", " };
            write!(formatter, "{separator}{position}")?;
        }
        formatter.write_str("}")
    }
}

impl fmt::Debug for TransactionSet {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "TransactionSet{self}")
    }
}

impl TransactionSet {
    /// The empty set.
    pub const EMPTY: Self = Self(0);

    /// The set holding only `position`.
    #[must_use]
    pub fn singleton(position: TransactionPosition) -> Self {
        Self(1_u64 << position.0)
    }

    /// The set of the given positions.
    pub fn from_positions(positions: impl IntoIterator<Item = TransactionPosition>) -> Self {
        let mut set = Self::EMPTY;
        for position in positions {
            set.insert(position);
        }
        set
    }

    /// Whether `position` belongs to the set.
    #[must_use]
    pub fn contains(self, position: TransactionPosition) -> bool {
        self.0 & (1_u64 << position.0) != 0
    }

    /// Adds `position` to the set.
    pub fn insert(&mut self, position: TransactionPosition) {
        self.0 |= 1_u64 << position.0;
    }

    /// Removes `position` from the set.
    pub fn remove(&mut self, position: TransactionPosition) {
        self.0 &= !(1_u64 << position.0);
    }

    /// The positions in either set.
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The positions in both sets.
    #[must_use]
    pub fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// The positions of `self` that are not in `other`.
    #[must_use]
    pub fn difference(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    /// Whether every position of `self` is in `other`.
    #[must_use]
    pub fn is_subset_of(self, other: Self) -> bool {
        self.0 & !other.0 == 0
    }

    /// Whether the two sets share a position.
    #[must_use]
    pub fn overlaps(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Whether the set has no position.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// How many positions the set holds.
    #[must_use]
    pub fn count(self) -> usize {
        // At most 64 ones: the count fits its lowest byte.
        let [count, ..] = self.0.count_ones().to_le_bytes();
        usize::from(count)
    }

    /// The lowest position of the set.
    #[must_use]
    pub fn first(self) -> Option<TransactionPosition> {
        if self.0 == 0 {
            return None;
        }
        // Below 64 for a non-empty mask: it fits its lowest byte.
        let [lowest_index, ..] = self.0.trailing_zeros().to_le_bytes();
        let lowest_index = usize::from(lowest_index);
        TransactionPosition::new(lowest_index)
    }

    /// The positions of the set, from the lowest to the highest.
    #[must_use]
    pub fn iter(self) -> TransactionSetIter {
        TransactionSetIter { remaining: self }
    }
}

impl IntoIterator for TransactionSet {
    type Item = TransactionPosition;
    type IntoIter = TransactionSetIter;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl FromIterator<TransactionPosition> for TransactionSet {
    fn from_iter<Positions: IntoIterator<Item = TransactionPosition>>(
        positions: Positions,
    ) -> Self {
        Self::from_positions(positions)
    }
}

/// Iterator over the positions of a [`TransactionSet`], from the lowest.
#[derive(Debug, Clone)]
pub struct TransactionSetIter {
    remaining: TransactionSet,
}

impl Iterator for TransactionSetIter {
    type Item = TransactionPosition;

    fn next(&mut self) -> Option<Self::Item> {
        let lowest = self.remaining.first()?;
        self.remaining.remove(lowest);
        Some(lowest)
    }
}

/// A value for each of the 64 possible positions of a cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PerTransaction<Value>([Value; MAX_CLUSTER_TRANSACTIONS]);

impl<Value: Copy> PerTransaction<Value> {
    /// The table with `value` at every position.
    #[must_use]
    pub(crate) fn filled(value: Value) -> Self {
        Self([value; MAX_CLUSTER_TRANSACTIONS])
    }
}

impl<Value: Copy + Default> Default for PerTransaction<Value> {
    fn default() -> Self {
        Self::filled(Value::default())
    }
}

impl<Value> Index<TransactionPosition> for PerTransaction<Value> {
    type Output = Value;

    #[expect(
        clippy::indexing_slicing,
        reason = "a TransactionPosition is below MAX_CLUSTER_TRANSACTIONS by construction, the table length"
    )]
    fn index(&self, position: TransactionPosition) -> &Value {
        &self.0[position.index()]
    }
}

impl<Value> IndexMut<TransactionPosition> for PerTransaction<Value> {
    #[expect(
        clippy::indexing_slicing,
        reason = "a TransactionPosition is below MAX_CLUSTER_TRANSACTIONS by construction, the table length"
    )]
    fn index_mut(&mut self, position: TransactionPosition) -> &mut Value {
        &mut self.0[position.index()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn position(index: usize) -> TransactionPosition {
        TransactionPosition::new(index).unwrap()
    }

    #[test]
    fn passing_positions_below_the_cluster_limit_are_accepted() {
        assert_eq!(position(0).index(), 0);
        assert_eq!(position(63).index(), 63);
        assert_eq!(TransactionPosition::all().count(), MAX_CLUSTER_TRANSACTIONS);
    }

    #[test]
    fn breaking_position_at_the_cluster_limit_is_refused() {
        assert_eq!(TransactionPosition::new(MAX_CLUSTER_TRANSACTIONS), None);
        assert_eq!(TransactionPosition::new(usize::MAX), None);
    }

    #[test]
    fn neutral_removing_an_absent_position_changes_nothing() {
        let mut set = TransactionSet::from_positions([position(3), position(40)]);
        let before = set;
        set.remove(position(7));
        assert_eq!(set, before);
    }

    #[test]
    fn inverse_insert_then_remove_gives_back_the_set() {
        let original = TransactionSet::from_positions([position(1), position(63)]);
        let mut set = original;
        set.insert(position(20));
        assert!(set.contains(position(20)));
        set.remove(position(20));
        assert_eq!(set, original);
    }

    #[test]
    fn derived_iteration_is_ascending_and_matches_the_count() {
        let set = TransactionSet::from_positions([position(63), position(0), position(17)]);
        let listed: Vec<usize> = set.iter().map(TransactionPosition::index).collect();
        assert_eq!(listed, vec![0, 17, 63]);
        assert_eq!(set.count(), 3);
        assert_eq!(set.first(), Some(position(0)));
    }

    #[test]
    fn derived_set_algebra_follows_its_laws() {
        let left = TransactionSet::from_positions([position(1), position(2), position(5)]);
        let right = TransactionSet::from_positions([position(2), position(9)]);
        assert_eq!(left.union(right).count(), 4);
        assert_eq!(
            left.intersection(right),
            TransactionSet::singleton(position(2))
        );
        assert!(left.difference(right).is_subset_of(left));
        assert!(!left.difference(right).overlaps(right));
        assert!(TransactionSet::EMPTY.is_subset_of(right));
    }

    #[test]
    fn passing_table_reads_back_what_was_written_at_each_position() {
        let mut table = PerTransaction::filled(0_u32);
        table[position(63)] = 7;
        table[position(0)] = 3;
        assert_eq!(table[position(63)], 7);
        assert_eq!(table[position(0)], 3);
        assert_eq!(table[position(1)], 0);
    }
}
