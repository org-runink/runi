// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Values, subtree sums and subtree maxima.

use crate::{Error, ErrorKind, MAX_VALUE, Node, Result, Tree};
use std::borrow::Borrow;
use std::hash::Hash;

impl<K> Node<K> {
    /// Folds `x` into the node's compensated sum (Neumaier): the rounding
    /// error of `sum + x` is recovered exactly by the branch on magnitudes,
    /// and kept in `comp`.
    fn add(&mut self, x: f64) {
        let s = self.sum + x;
        if self.sum.abs() >= x.abs() {
            self.comp += (self.sum - s) + x;
        } else {
            self.comp += (x - s) + self.sum;
        }
        self.sum = s;
    }
}

impl<K: Ord + Hash + Eq + Clone + core::fmt::Debug> Tree<K> {
    /// Sets `id`'s own value and updates every ancestor's subtree sum and
    /// maximum.
    ///
    /// Subtree sums use compensated summation (Neumaier), so the error of a
    /// sum does not grow with the number of updates the way a naive running
    /// total's does. [`Tree::rebuild`] recomputes every sum from the own
    /// values and drops whatever drift remains.
    ///
    /// `v` must be finite with `|v| <=` [`MAX_VALUE`], or this fails with
    /// [`ErrorKind::Value`] and changes nothing. A NaN, once added, would
    /// make every sum above it NaN and no later set could subtract it out
    /// again; an infinity does the same through inf - inf. Rejecting lets the
    /// caller decide what a missing reading means: often 0, sometimes the
    /// last good value.
    ///
    /// Cost: O(depth . log b) for branching b, stopping as soon as an
    /// ancestor's maximum is unchanged.
    pub fn set<Q>(&mut self, id: &Q, v: f64) -> Result<()>
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + core::fmt::Debug + ?Sized,
    {
        let i = self.slot(id)?;
        if !v.is_finite() || v.abs() > MAX_VALUE {
            return Err(Error::new(
                ErrorKind::Value,
                format!("value {v} for {id:?}"),
            ));
        }
        let v = v + 0.0; // -0 becomes +0, so equal values compare equal
        let old = self.nodes[i].own;
        self.nodes[i].own = v;
        self.add_up(i as isize, v, -old);
        self.fix_max(i);
        Ok(())
    }

    /// `id`'s own value, 0 if never set, NaN if `id` is not in the tree.
    /// O(1).
    pub fn own<Q>(&self, id: &Q) -> f64
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + ?Sized,
    {
        match self.index.get(id) {
            Some(&i) => self.nodes[i].own,
            None => f64::NAN,
        }
    }

    /// The total of the own values in `id`'s subtree, `id` included; NaN if
    /// `id` is not in the tree. O(1).
    pub fn sum<Q>(&self, id: &Q) -> f64
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + ?Sized,
    {
        match self.index.get(id) {
            Some(&i) => self.nodes[i].sum + self.nodes[i].comp,
            None => f64::NAN,
        }
    }

    /// The largest own value in `id`'s subtree, `id` included, and the node
    /// that holds it; on a tie, the smaller key. `None` when `id` is not in
    /// the tree. O(1).
    ///
    /// Each node keeps its subtree maximum, and its children in a binary
    /// max-heap ordered by their subtree maxima, so a node's maximum is the
    /// larger of its own value and the top of its heap. Rescanning the
    /// children instead costs O(b) whenever the maximum decreases; with the
    /// heap a change costs O(log b) at each level and stops at the first
    /// level where the maximum does not change.
    pub fn max<Q>(&self, id: &Q) -> Option<(f64, K)>
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + ?Sized,
    {
        let &i = self.index.get(id)?;
        let n = &self.nodes[i];
        Some((n.mx, self.nodes[n.mx_at].id.clone()))
    }

    /// Recomputes every subtree sum from the own values, bottom-up, each as a
    /// fresh compensated sum, discarding whatever error the incremental
    /// updates accumulated. O(n). Never needed for correctness. Maxima are
    /// exact comparisons, never drift, and are left as they are.
    pub fn rebuild(&mut self) {
        let mut order: Vec<usize> = Vec::with_capacity(self.index.len());
        for r in 0..self.nodes.len() {
            if self.nodes[r].parent != crate::NO_PARENT {
                continue;
            }
            let mut u = r as isize;
            while u >= 0 {
                order.push(u as usize);
                u = self.next(u as usize, r);
            }
        }
        // In reverse preorder every node comes after all its descendants.
        for &i in order.iter().rev() {
            let own = self.nodes[i].own;
            self.nodes[i].sum = own;
            self.nodes[i].comp = 0.0;
            let kids = self.nodes[i].kids.clone();
            for k in kids {
                let (ks, kc) = (self.nodes[k].sum, self.nodes[k].comp);
                self.nodes[i].add(ks);
                self.nodes[i].add(kc);
            }
        }
    }

    // ---- internals -------------------------------------------------------

    /// Adds `x` and then `y` to the sum of slot `i` and of every ancestor.
    pub(crate) fn add_up(&mut self, i: isize, x: f64, y: f64) {
        let mut i = i;
        while i >= 0 {
            let u = i as usize;
            self.nodes[u].add(x);
            self.nodes[u].add(y);
            i = self.nodes[u].parent;
        }
    }

    /// Whether value `v` at slot `a` ranks above value `w` at slot `b`:
    /// larger value, then smaller key.
    fn ranks(&self, v: f64, a: usize, w: f64, b: usize) -> bool {
        if v != w {
            return v > w;
        }
        self.nodes[a].id < self.nodes[b].id
    }

    /// Orders slots in a heap by subtree maximum, as `ranks` does.
    fn above(&self, a: usize, b: usize) -> bool {
        let (na, nb) = (&self.nodes[a], &self.nodes[b]);
        self.ranks(na.mx, na.mx_at, nb.mx, nb.mx_at)
    }

    /// Recomputes the maximum of slot `u` from its own value and the top of
    /// its heap, then repairs `u`'s place in its parent's heap and carries on
    /// up, until a maximum comes out unchanged or the root is passed.
    pub(crate) fn fix_max(&mut self, u: usize) {
        let mut u = u;
        loop {
            let (mut v, mut at) = (self.nodes[u].own, u);
            if let Some(&top) = self.nodes[u].heap.first() {
                let (cmx, cat) = (self.nodes[top].mx, self.nodes[top].mx_at);
                if self.ranks(cmx, cat, v, at) {
                    v = cmx;
                    at = cat;
                }
            }
            if v == self.nodes[u].mx && at == self.nodes[u].mx_at {
                return;
            }
            self.nodes[u].mx = v;
            self.nodes[u].mx_at = at;
            let p = self.nodes[u].parent;
            if p < 0 {
                return;
            }
            let p = p as usize;
            let h = self.nodes[u].hpos;
            self.fix_heap(p, h);
            u = p;
        }
    }

    /// Restores the heap of slot `p` after the entry at index `h` changed.
    pub(crate) fn fix_heap(&mut self, p: usize, h: usize) {
        if !self.sift_up(p, h) {
            self.sift_down(p, h);
        }
    }

    pub(crate) fn sift_up(&mut self, p: usize, h: usize) -> bool {
        let mut h = h;
        let mut moved = false;
        while h > 0 {
            let up = (h - 1) / 2;
            let (a, b) = (self.nodes[p].heap[h], self.nodes[p].heap[up]);
            if !self.above(a, b) {
                break;
            }
            self.nodes[p].heap.swap(h, up);
            let (x, y) = (self.nodes[p].heap[h], self.nodes[p].heap[up]);
            self.nodes[x].hpos = h;
            self.nodes[y].hpos = up;
            h = up;
            moved = true;
        }
        moved
    }

    pub(crate) fn sift_down(&mut self, p: usize, h: usize) {
        let mut h = h;
        loop {
            let n = self.nodes[p].heap.len();
            let mut c = 2 * h + 1;
            if c >= n {
                return;
            }
            let r = c + 1;
            if r < n {
                let (cl, cr) = (self.nodes[p].heap[c], self.nodes[p].heap[r]);
                if self.above(cr, cl) {
                    c = r;
                }
            }
            let (hc, cc) = (self.nodes[p].heap[h], self.nodes[p].heap[c]);
            if !self.above(cc, hc) {
                return;
            }
            self.nodes[p].heap.swap(h, c);
            let (x, y) = (self.nodes[p].heap[h], self.nodes[p].heap[c]);
            self.nodes[x].hpos = h;
            self.nodes[y].hpos = c;
            h = c;
        }
    }
}
