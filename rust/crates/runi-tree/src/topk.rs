// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The k heaviest descendants of a node.

use crate::Tree;
use core::fmt;
use std::borrow::Borrow;
use std::hash::Hash;

/// Which quantity [`Tree::top_k`] ranks by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Metric {
    /// The node's own value.
    ByOwn,
    /// The node's subtree sum.
    BySum,
}

impl fmt::Display for Metric {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Metric::ByOwn => "own",
            Metric::BySum => "sum",
        })
    }
}

/// A node and the value it was ranked by.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry<K> {
    pub id: K,
    pub value: f64,
}

/// Whether `a` ranks below `b`: smaller value, then larger key.
fn worse<K: Ord>(a: &Entry<K>, b: &Entry<K>) -> bool {
    if a.value != b.value {
        return a.value < b.value;
    }
    a.id > b.id
}

fn entry_up<K: Ord>(h: &mut [Entry<K>], i: usize) {
    let mut i = i;
    while i > 0 {
        let up = (i - 1) / 2;
        if !worse(&h[i], &h[up]) {
            return;
        }
        h.swap(i, up);
        i = up;
    }
}

fn entry_down<K: Ord>(h: &mut [Entry<K>], i: usize) {
    let mut i = i;
    loop {
        let mut c = 2 * i + 1;
        if c >= h.len() {
            return;
        }
        let r = c + 1;
        if r < h.len() && worse(&h[r], &h[c]) {
            c = r;
        }
        if !worse(&h[c], &h[i]) {
            return;
        }
        h.swap(i, c);
        i = c;
    }
}

impl<K: Ord + Hash + Eq + Clone + fmt::Debug> Tree<K> {
    /// The `k` heaviest nodes strictly below `id`, by `metric`, best first.
    ///
    /// `id` itself is not a candidate. Ties go to the smaller key, so the
    /// result is deterministic. An unknown `id`, or `k == 0`, gives an empty
    /// result.
    ///
    /// Cost: O(subtree . log k), with a heap of k entries.
    pub fn top_k<Q>(&self, id: &Q, k: usize, metric: Metric) -> Vec<Entry<K>>
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + ?Sized,
    {
        let mut out = Vec::new();
        self.top_k_into(id, k, metric, &mut out);
        out
    }

    /// As [`Tree::top_k`], appending to `dst` so its allocation can be
    /// reused. Entries already in `dst` are left alone.
    pub fn top_k_into<Q>(&self, id: &Q, k: usize, metric: Metric, dst: &mut Vec<Entry<K>>)
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + ?Sized,
    {
        let Some(&r) = self.index.get(id) else { return };
        if k == 0 {
            return;
        }
        let base = dst.len();
        let mut u = self.next(r, r);
        while u >= 0 {
            let n = &self.nodes[u as usize];
            let value = match metric {
                Metric::ByOwn => n.own,
                Metric::BySum => n.sum + n.comp,
            };
            let e = Entry {
                id: n.id.clone(),
                value,
            };
            let len = dst.len() - base;
            if len < k {
                dst.push(e);
                entry_up(&mut dst[base..], len);
            } else if worse(&dst[base], &e) {
                dst[base] = e;
                entry_down(&mut dst[base..], 0);
            }
            u = self.next(u as usize, r);
        }
        // Heap-sort the k entries into best-first order.
        let h = &mut dst[base..];
        let mut end = h.len();
        while end > 1 {
            end -= 1;
            h.swap(0, end);
            entry_down(&mut h[..end], 0);
        }
    }
}
