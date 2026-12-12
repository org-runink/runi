// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Attributes a quantity measured per node of a hierarchy to the subtrees
//! that cause it, and keeps that attribution current as single nodes change.
//!
//! Many quantities are measured per node but asked about per subtree:
//! resource use per group in a hierarchy of process groups, bytes per
//! directory, cost per team. "How much does this group use, all of it
//! included?" is a subtree sum; "which part of it is responsible?" is the
//! largest values below it. Recomputing either from scratch is O(n) per
//! question. A [`Tree`] keeps every node's subtree sum and subtree maximum up
//! to date as values and structure change, at a cost of the node's depth per
//! change, so the questions become O(1) ([`Tree::sum`], [`Tree::max`]) or
//! O(subtree) ([`Tree::top_k`]). Every answer is deterministic: children are
//! kept in key order and every tie goes to the smaller key.
//!
//! Bytes per directory, and the directories that hold most of them:
//!
//! ```
//! use runi_tree::{Tree, Metric};
//! let mut t: Tree<String> = Tree::new();
//! t.add_root("/".into()).unwrap();
//! t.add("/var".into(), "/".into()).unwrap();
//! t.add("/var/log".into(), "/var".into()).unwrap();
//! t.set("/var/log", 7e9).unwrap();
//! assert_eq!(t.sum("/"), 7e9);
//! let top = t.top_k("/", 3, Metric::BySum);
//! assert_eq!(top[0].id, "/var");
//! ```
//!
//! # A forest, and a root is its own parent
//!
//! A tree may have several roots. A root is its own parent wherever a parent
//! is named, the convention of Cormen, Leiserson, Rivest and Stein,
//! *Introduction to Algorithms*, 3rd ed., section 21.3: [`Tree::parent`] of a
//! root returns the root, `add(id, id)` adds a root, `move_to(id, id)` makes
//! `id` a root, and a [`Snapshot`] records a root's parent as the node
//! itself. A loop that walks up by `parent` stops when the parent equals the
//! node; [`Tree::path`] does that walk for you.
//!
//! # Differences from the Go package this is ported from
//!
//! `K` is `Ord + Hash + Eq + Clone` rather than Go's `cmp.Ordered`, so a key
//! is never a float and a NaN key is unrepresentable: the Go package's
//! `ErrInvalid` for a NaN key has no counterpart here, because the type
//! system has already ruled it out.
//!
//! [`Tree::top_k`] returns a `Vec` rather than appending to a caller's
//! buffer; use [`Tree::top_k_into`] to reuse one.

mod error;
mod snapshot;
mod topk;
mod values;

pub use error::{Error, ErrorKind, MAX_VALUE, Result};
pub use snapshot::{Changes, Move, Snapshot, diff};
pub use topk::{Entry, Metric};

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;

pub(crate) const NO_PARENT: isize = -1;
pub(crate) const FREE_SLOT: isize = -2;

#[derive(Clone)]
pub(crate) struct Node<K> {
    pub(crate) id: K,
    /// Slot of the parent; [`NO_PARENT`] for a root, [`FREE_SLOT`] when free.
    pub(crate) parent: isize,
    /// Index of this node in its parent's `kids`.
    pub(crate) pos: usize,
    /// Index of this node in its parent's `heap`.
    pub(crate) hpos: usize,
    /// Children, in key order.
    pub(crate) kids: Vec<usize>,
    /// The same children, a max-heap by subtree maximum.
    pub(crate) heap: Vec<usize>,

    pub(crate) own: f64,
    /// Subtree sum is `sum + comp` (Neumaier).
    pub(crate) sum: f64,
    pub(crate) comp: f64,
    /// Largest own value in the subtree, held by slot `mx_at`; ties to the
    /// smaller key.
    pub(crate) mx: f64,
    pub(crate) mx_at: usize,
}

/// A hierarchy with a value per node, keeping every subtree sum and maximum
/// current.
///
/// Indices, not pointers, link the nodes, and removed slots are reused, so a
/// long-lived tree that adds and removes nodes at a steady rate does not
/// grow. Not safe for concurrent use; `&mut` is required to change it.
#[derive(Clone)]
pub struct Tree<K> {
    pub(crate) index: HashMap<K, usize>,
    pub(crate) nodes: Vec<Node<K>>,
    /// Slots of removed nodes, reused by `add`.
    pub(crate) free: Vec<usize>,
}

impl<K: Ord + Hash + Eq + Clone> Default for Tree<K> {
    fn default() -> Self {
        Tree {
            index: HashMap::new(),
            nodes: Vec::new(),
            free: Vec::new(),
        }
    }
}

impl<K: Ord + Hash + Eq + Clone + core::fmt::Debug> Tree<K> {
    /// An empty tree.
    pub fn new() -> Self {
        Self::default()
    }

    /// The number of nodes.
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Whether the tree holds no nodes.
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// Whether `id` is in the tree.
    pub fn contains<Q>(&self, id: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + ?Sized,
    {
        self.index.contains_key(id)
    }

    /// Adds `id` as a new root.
    ///
    /// Fails with [`ErrorKind::Exists`] if `id` is already in the tree. A new
    /// node's own value is 0.
    pub fn add_root(&mut self, id: K) -> Result<()> {
        let same = id.clone();
        self.add(id, same)
    }

    /// Adds `id` as a new leaf under `parent`, or as a root when
    /// `parent == id`.
    ///
    /// Fails with [`ErrorKind::Exists`] if `id` is already in the tree and
    /// [`ErrorKind::Unknown`] if `parent` is not. A new node's own value is
    /// 0, so the sums do not change; the maxima can, since a 0 can beat
    /// negative values, or tie a 0 and win on key.
    ///
    /// Cost: O(b) to insert into the parent's key-ordered child list, b the
    /// number of siblings, plus O(depth . log b) to update the maxima above.
    pub fn add(&mut self, id: K, parent: K) -> Result<()> {
        if self.index.contains_key(&id) {
            return Err(Error::new(ErrorKind::Exists, format!("{id:?}")));
        }
        let p = if parent == id {
            NO_PARENT
        } else {
            match self.index.get(&parent) {
                Some(&p) => p as isize,
                None => {
                    return Err(Error::new(
                        ErrorKind::Unknown,
                        format!("parent {parent:?} of {id:?}"),
                    ));
                }
            }
        };
        let i = self.alloc(id);
        self.attach(i, p);
        Ok(())
    }

    /// Makes `new_parent` the parent of `id`, carrying `id`'s whole subtree
    /// with it; `move_to(id, id)` makes `id` a root. Moving a node to the
    /// parent it already has does nothing.
    ///
    /// A move under `id` itself or under any of its descendants would cut the
    /// subtree off from every root into a cycle, and fails with
    /// [`ErrorKind::Cycle`]. The check walks up from `new_parent` towards its
    /// root looking for `id`: O(depth of new_parent), no extra memory, and
    /// nothing else in the tree is touched. An unknown `id` or `new_parent`
    /// fails with [`ErrorKind::Unknown`].
    pub fn move_to<Q>(&mut self, id: &Q, new_parent: &Q) -> Result<()>
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + core::fmt::Debug + ?Sized,
    {
        let i = self.slot(id)?;
        let p = if new_parent == id {
            NO_PARENT
        } else {
            match self.index.get(new_parent) {
                Some(&p) => p as isize,
                None => {
                    return Err(Error::new(
                        ErrorKind::Unknown,
                        format!("new parent {new_parent:?} of {id:?}"),
                    ));
                }
            }
        };
        if self.nodes[i].parent == p {
            return Ok(());
        }
        // A move under id itself or one of its descendants is a cycle.
        if p >= 0 {
            let mut u = p as usize;
            loop {
                if u == i {
                    return Err(Error::new(
                        ErrorKind::Cycle,
                        format!("{id:?} under {new_parent:?}"),
                    ));
                }
                let up = self.nodes[u].parent;
                if up < 0 {
                    break;
                }
                u = up as usize;
            }
        }
        let sum = self.nodes[i].sum;
        let comp = self.nodes[i].comp;
        let old = self.nodes[i].parent;
        if old >= 0 {
            // Take the subtree's weight off the old ancestors.
            self.add_up(old, -sum, -comp);
        }
        if old >= 0 {
            self.detach(i);
        } else {
            self.nodes[i].parent = NO_PARENT;
        }
        self.attach(i, p);
        if p >= 0 {
            self.add_up(p, sum, comp);
            let pu = p as usize;
            self.fix_max(pu);
        }
        Ok(())
    }

    /// Removes a leaf.
    ///
    /// Fails with [`ErrorKind::HasChildren`] if `id` has children, and
    /// [`ErrorKind::Unknown`] if it is not in the tree. Its own value leaves
    /// the sums of its ancestors.
    pub fn remove<Q>(&mut self, id: &Q) -> Result<()>
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + core::fmt::Debug + ?Sized,
    {
        let i = self.slot(id)?;
        if !self.nodes[i].kids.is_empty() {
            return Err(Error::new(ErrorKind::HasChildren, format!("{id:?}")));
        }
        let own = self.nodes[i].own;
        let p = self.nodes[i].parent;
        if p >= 0 {
            self.add_up(p, -own, 0.0);
            self.detach(i);
        }
        self.release(i);
        Ok(())
    }

    /// Removes `id` and everything below it, and reports how many nodes went.
    ///
    /// Fails with [`ErrorKind::Unknown`] if `id` is not in the tree.
    pub fn remove_subtree<Q>(&mut self, id: &Q) -> Result<usize>
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + core::fmt::Debug + ?Sized,
    {
        let r = self.slot(id)?;
        let sum = self.nodes[r].sum;
        let comp = self.nodes[r].comp;
        let p = self.nodes[r].parent;
        if p >= 0 {
            self.add_up(p, -sum, -comp);
            self.detach(r);
        }
        // Collect the subtree in preorder, then release every slot.
        let mut doomed = Vec::new();
        let mut u = r as isize;
        while u >= 0 {
            doomed.push(u as usize);
            u = self.next(u as usize, r);
        }
        let n = doomed.len();
        for s in doomed {
            self.release(s);
        }
        Ok(n)
    }

    /// `id`'s parent, or `id` itself when `id` is a root. `None` when `id` is
    /// not in the tree.
    pub fn parent<Q>(&self, id: &Q) -> Option<K>
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + ?Sized,
    {
        let i = *self.index.get(id)?;
        let p = self.nodes[i].parent;
        Some(if p < 0 {
            self.nodes[i].id.clone()
        } else {
            self.nodes[p as usize].id.clone()
        })
    }

    /// How many edges lie between `id` and its root; 0 for a root. `None`
    /// when `id` is not in the tree.
    pub fn depth<Q>(&self, id: &Q) -> Option<usize>
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + ?Sized,
    {
        let mut i = *self.index.get(id)?;
        let mut d = 0;
        while self.nodes[i].parent >= 0 {
            i = self.nodes[i].parent as usize;
            d += 1;
        }
        Some(d)
    }

    /// `id`'s children, in key order. Empty when `id` is a leaf or is not in
    /// the tree.
    pub fn children<Q>(&self, id: &Q) -> Vec<K>
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + ?Sized,
    {
        let Some(&i) = self.index.get(id) else {
            return Vec::new();
        };
        self.nodes[i]
            .kids
            .iter()
            .map(|&k| self.nodes[k].id.clone())
            .collect()
    }

    /// The path from `id`'s root down to `id`, `id` last. Empty when `id` is
    /// not in the tree.
    pub fn path<Q>(&self, id: &Q) -> Vec<K>
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + ?Sized,
    {
        let Some(&i) = self.index.get(id) else {
            return Vec::new();
        };
        let mut up = Vec::new();
        let mut u = i;
        loop {
            up.push(self.nodes[u].id.clone());
            let p = self.nodes[u].parent;
            if p < 0 {
                break;
            }
            u = p as usize;
        }
        up.reverse();
        up
    }

    /// The roots, in key order.
    pub fn roots(&self) -> Vec<K> {
        let mut r: Vec<K> = self
            .nodes
            .iter()
            .filter(|n| n.parent == NO_PARENT)
            .map(|n| n.id.clone())
            .collect();
        r.sort();
        r
    }

    // ---- internals -------------------------------------------------------

    pub(crate) fn slot<Q>(&self, id: &Q) -> Result<usize>
    where
        K: Borrow<Q>,
        Q: Ord + Hash + Eq + core::fmt::Debug + ?Sized,
    {
        self.index
            .get(id)
            .copied()
            .ok_or_else(|| Error::new(ErrorKind::Unknown, format!("{id:?}")))
    }

    fn alloc(&mut self, id: K) -> usize {
        let i = if let Some(i) = self.free.pop() {
            let kids = std::mem::take(&mut self.nodes[i].kids);
            let heap = std::mem::take(&mut self.nodes[i].heap);
            let mut kids = kids;
            let mut heap = heap;
            kids.clear();
            heap.clear();
            self.nodes[i] = Node {
                id: id.clone(),
                parent: NO_PARENT,
                pos: 0,
                hpos: 0,
                kids,
                heap,
                own: 0.0,
                sum: 0.0,
                comp: 0.0,
                mx: 0.0,
                mx_at: i,
            };
            i
        } else {
            let i = self.nodes.len();
            self.nodes.push(Node {
                id: id.clone(),
                parent: NO_PARENT,
                pos: 0,
                hpos: 0,
                kids: Vec::new(),
                heap: Vec::new(),
                own: 0.0,
                sum: 0.0,
                comp: 0.0,
                mx: 0.0,
                mx_at: i,
            });
            i
        };
        self.index.insert(id, i);
        i
    }

    fn release(&mut self, i: usize) {
        let id = self.nodes[i].id.clone();
        self.index.remove(&id);
        self.nodes[i].parent = FREE_SLOT;
        self.nodes[i].kids.clear();
        self.nodes[i].heap.clear();
        self.nodes[i].own = 0.0;
        self.nodes[i].sum = 0.0;
        self.nodes[i].comp = 0.0;
        self.nodes[i].mx = 0.0;
        self.nodes[i].mx_at = i;
        self.free.push(i);
    }

    fn attach(&mut self, i: usize, p: isize) {
        self.nodes[i].parent = p;
        if p < 0 {
            return;
        }
        let p = p as usize;
        let id = self.nodes[i].id.clone();
        let at = self.nodes[p]
            .kids
            .partition_point(|&k| self.nodes[k].id < id);
        self.nodes[p].kids.insert(at, i);
        for j in at..self.nodes[p].kids.len() {
            let k = self.nodes[p].kids[j];
            self.nodes[k].pos = j;
        }
        let h = self.nodes[p].heap.len();
        self.nodes[i].hpos = h;
        self.nodes[p].heap.push(i);
        self.sift_up(p, h);
        self.fix_max(p);
    }

    fn detach(&mut self, i: usize) {
        let p = self.nodes[i].parent;
        debug_assert!(p >= 0);
        let p = p as usize;
        let pos = self.nodes[i].pos;
        self.nodes[p].kids.remove(pos);
        for j in pos..self.nodes[p].kids.len() {
            let k = self.nodes[p].kids[j];
            self.nodes[k].pos = j;
        }
        let last = self.nodes[p].heap.len() - 1;
        let h = self.nodes[i].hpos;
        let moved = self.nodes[p].heap[last];
        self.nodes[p].heap[h] = moved;
        self.nodes[moved].hpos = h;
        self.nodes[p].heap.pop();
        if h < last {
            self.fix_heap(p, h);
        }
        self.nodes[i].parent = NO_PARENT;
        self.fix_max(p);
    }

    /// The next slot in a preorder walk of `root`'s subtree, or -1 at the end.
    pub(crate) fn next(&self, u: usize, root: usize) -> isize {
        if let Some(&first) = self.nodes[u].kids.first() {
            return first as isize;
        }
        let mut u = u;
        while u != root {
            let pos = self.nodes[u].pos;
            let p = self.nodes[u].parent;
            if p < 0 {
                return -1;
            }
            let p = p as usize;
            if pos + 1 < self.nodes[p].kids.len() {
                return self.nodes[p].kids[pos + 1] as isize;
            }
            u = p;
        }
        -1
    }
}
