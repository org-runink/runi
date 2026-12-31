// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! A copy of the structure, without values, and the difference between two.

use crate::{FREE_SLOT, NO_PARENT, Tree};
use std::borrow::Borrow;
use std::hash::Hash;

/// A copy of a tree's structure, without its values.
///
/// Edges are held in key order, so [`Snapshot::parent`] is a binary search
/// and [`diff`] is a single merge pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot<K> {
    edges: Vec<(K, K)>,
}

impl<K: Ord + Clone> Snapshot<K> {
    /// How many nodes it holds.
    pub fn len(&self) -> usize {
        self.edges.len()
    }

    /// Whether it holds no nodes.
    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
    }

    /// `id`'s parent as recorded, or `id` itself when `id` was a root.
    /// `None` when `id` was not in the tree.
    pub fn parent<Q>(&self, id: &Q) -> Option<&K>
    where
        K: Borrow<Q>,
        Q: Ord + ?Sized,
    {
        let j = self.edges.binary_search_by(|e| e.0.borrow().cmp(id)).ok()?;
        Some(&self.edges[j].1)
    }

    /// Every `(id, parent)` pair, in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &K)> {
        self.edges.iter().map(|(a, b)| (a, b))
    }
}

/// A node that changed parent between two snapshots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Move<K> {
    pub id: K,
    pub from: K,
    pub to: K,
}

/// What changed between two snapshots. Each list is in key order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changes<K> {
    pub added: Vec<K>,
    pub removed: Vec<K>,
    pub moved: Vec<Move<K>>,
}

impl<K> Default for Changes<K> {
    fn default() -> Self {
        Changes {
            added: Vec::new(),
            removed: Vec::new(),
            moved: Vec::new(),
        }
    }
}

impl<K> Changes<K> {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.moved.is_empty()
    }
}

impl<K: Ord + Hash + Eq + Clone + core::fmt::Debug> Tree<K> {
    /// Copies the structure, without the values.
    ///
    /// A root is recorded as its own parent, the same convention the tree
    /// uses. O(n log n) for the sort.
    pub fn snapshot(&self) -> Snapshot<K> {
        let mut edges: Vec<(K, K)> = Vec::with_capacity(self.index.len());
        for n in &self.nodes {
            match n.parent {
                FREE_SLOT => {}
                NO_PARENT => edges.push((n.id.clone(), n.id.clone())),
                p => edges.push((n.id.clone(), self.nodes[p as usize].id.clone())),
            }
        }
        edges.sort_by(|a, b| a.0.cmp(&b.0));
        Snapshot { edges }
    }
}

/// Compares two snapshots: which nodes appeared, disappeared, or moved to
/// another parent. O(a + b), a single merge of two key-ordered lists.
pub fn diff<K: Ord + Clone>(a: &Snapshot<K>, b: &Snapshot<K>) -> Changes<K> {
    let mut c = Changes::default();
    let (mut i, mut j) = (0, 0);
    while i < a.edges.len() || j < b.edges.len() {
        if j == b.edges.len() || (i < a.edges.len() && a.edges[i].0 < b.edges[j].0) {
            c.removed.push(a.edges[i].0.clone());
            i += 1;
        } else if i == a.edges.len() || b.edges[j].0 < a.edges[i].0 {
            c.added.push(b.edges[j].0.clone());
            j += 1;
        } else {
            let (from, to) = (&a.edges[i].1, &b.edges[j].1);
            if from != to {
                c.moved.push(Move {
                    id: a.edges[i].0.clone(),
                    from: from.clone(),
                    to: to.clone(),
                });
            }
            i += 1;
            j += 1;
        }
    }
    c
}
