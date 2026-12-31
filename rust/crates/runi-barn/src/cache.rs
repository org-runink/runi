// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Decoded data files, kept per table handle.
//!
//! A data file is immutable: its name carries 128 random bits and no commit
//! ever rewrites it, so its decoded rows can be kept and shared. A file enters
//! the cache only after the sealed object has been read, opened and decoded
//! exactly as an uncached read does, and it is only ever looked up through a
//! live [`FileEntry`] of a state the log named, so the cache cannot make a
//! file visible that the log does not reference.
//!
//! Each entry also keeps its rows' order by key (built the first time a point
//! read or a scan needs it), so a point get is a binary search and a scan is a
//! walk over sorted runs, with no per-read hash map of every row.

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use crate::data::DataRow;

/// Default budget for the decoded rows one table handle keeps (bytes).
pub(crate) const DEFAULT_CACHE_BYTES: usize = 64 << 20;

const SHARDS: usize = 16;

/// One decoded data file: its rows in file order and, lazily, their order by
/// key. The order is stable, so rows with equal keys stay in file order.
#[derive(Debug)]
pub(crate) struct DataFile {
    /// Rows as decoded, with `ver` already resolved to the commit version.
    pub(crate) rows: Vec<DataRow>,
    /// The version of the commit that added the file when it was decoded.
    version: i64,
    /// The sealed object the rows were decoded from.
    pub(crate) sealed: Vec<u8>,
    bytes: usize,
    order: OnceLock<Vec<u32>>,
    dups: OnceLock<bool>,
}

impl DataFile {
    pub(crate) fn new(rows: Vec<DataRow>, version: i64, sealed: Vec<u8>) -> Self {
        let bytes = sealed.len()
            + rows
                .iter()
                .map(|r| r.key.len() + r.payload.len() + 96)
                .sum::<usize>()
            + 4 * rows.len();
        DataFile {
            rows,
            version,
            sealed,
            bytes,
            order: OnceLock::new(),
            dups: OnceLock::new(),
        }
    }

    /// Row indices ordered by key; equal keys keep their file order.
    pub(crate) fn order(&self) -> &[u32] {
        self.order.get_or_init(|| {
            let mut o: Vec<u32> = (0..self.rows.len() as u32).collect();
            o.sort_by(|&a, &b| self.rows[a as usize].key.cmp(&self.rows[b as usize].key));
            o
        })
    }

    /// Whether any key occurs more than once in the file.
    pub(crate) fn has_dups(&self) -> bool {
        *self.dups.get_or_init(|| {
            self.order()
                .windows(2)
                .any(|w| self.rows[w[0] as usize].key == self.rows[w[1] as usize].key)
        })
    }

    /// The rows whose key is exactly `key`, in file order.
    pub(crate) fn eq_range(&self, key: &str) -> &[u32] {
        let o = self.order();
        let lo = o.partition_point(|&i| self.rows[i as usize].key.as_str() < key);
        let hi = lo + o[lo..].partition_point(|&i| self.rows[i as usize].key.as_str() == key);
        &o[lo..hi]
    }

    /// The rows whose key starts with `prefix`, ordered by key.
    pub(crate) fn prefix_range(&self, prefix: &str) -> &[u32] {
        let o = self.order();
        let lo = o.partition_point(|&i| self.rows[i as usize].key.as_str() < prefix);
        let hi = lo + o[lo..].partition_point(|&i| self.rows[i as usize].key.starts_with(prefix));
        &o[lo..hi]
    }
}

/// FNV-1a over the path bytes: the shard pick and the map hash in one cheap
/// pass. Paths are 53 random-looking bytes the table itself wrote.
#[derive(Default)]
struct Fnv(u64);

impl Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        let mut h = if self.0 == 0 {
            0xcbf2_9ce4_8422_2325
        } else {
            self.0
        };
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        self.0 = h;
    }
}

type Map = HashMap<String, Arc<DataFile>, BuildHasherDefault<Fnv>>;

#[derive(Default)]
struct Shard {
    map: Map,
    /// Insertion order, oldest first: the eviction order.
    fifo: VecDeque<String>,
    bytes: usize,
}

/// A bounded, sharded cache of [`DataFile`]s keyed by data path.
pub(crate) struct DataCache {
    shards: Vec<RwLock<Shard>>,
    cap_per_shard: usize,
}

impl DataCache {
    /// A cache of about `bytes` in total; 0 caches nothing.
    pub(crate) fn new(bytes: usize) -> Self {
        DataCache {
            shards: (0..SHARDS).map(|_| RwLock::new(Shard::default())).collect(),
            cap_per_shard: bytes / SHARDS,
        }
    }

    fn shard(&self, path: &str) -> &RwLock<Shard> {
        let mut h = Fnv::default();
        h.write(path.as_bytes());
        &self.shards[(h.finish() >> 32) as usize % SHARDS]
    }

    /// The decoded file for `path`, if kept and decoded for `version`.
    pub(crate) fn get(&self, path: &str, version: i64) -> Option<Arc<DataFile>> {
        if self.cap_per_shard == 0 {
            return None;
        }
        let s = self
            .shard(path)
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        s.map.get(path).filter(|f| f.version == version).cloned()
    }

    /// Keeps `f` for `path`, evicting the oldest entries to stay in budget. A
    /// file larger than a shard's whole budget is not kept.
    pub(crate) fn put(&self, path: &str, f: &Arc<DataFile>) {
        if f.bytes > self.cap_per_shard {
            return;
        }
        let mut s = self
            .shard(path)
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(old) = s.map.insert(path.to_owned(), Arc::clone(f)) {
            s.bytes -= old.bytes;
        } else {
            s.fifo.push_back(path.to_owned());
        }
        s.bytes += f.bytes;
        while s.bytes > self.cap_per_shard {
            let Some(victim) = s.fifo.pop_front() else {
                break;
            };
            if let Some(old) = s.map.remove(&victim) {
                s.bytes -= old.bytes;
            }
        }
    }

    /// How many files are kept (tests).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.shards
            .iter()
            .map(|s| s.read().unwrap_or_else(PoisonError::into_inner).map.len())
            .sum()
    }
}

/// One sorted run: the rows of a file that a read wants, ordered by key.
pub(crate) struct Run<'a> {
    pub(crate) file: &'a DataFile,
    pub(crate) idx: &'a [u32],
}

impl<'a> Run<'a> {
    fn row(&self, p: usize) -> &'a DataRow {
        &self.file.rows[self.idx[p] as usize]
    }
}

/// The newest row of each key across `runs` (given in file order), ordered by
/// key. A key's rows compete exactly as in `Table::merge`: the higher
/// (version, ordinal) wins and the first of equals wins.
pub(crate) fn merge_runs<'a>(runs: &[Run<'a>]) -> Vec<&'a DataRow> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;

    let total: usize = runs.iter().map(|r| r.idx.len()).sum();
    let mut out: Vec<&'a DataRow> = Vec::with_capacity(total);
    let live: Vec<usize> = (0..runs.len())
        .filter(|&j| !runs[j].idx.is_empty())
        .collect();
    let pick = |best: &mut Option<&'a DataRow>, r: &'a DataRow| {
        if best.is_none_or(|b| r.newer(b)) {
            *best = Some(r);
        }
    };

    // Runs whose key ranges do not touch (the usual shape of an append-only
    // table written in key order) concatenate; only equal keys inside one run
    // need a choice.
    let mut by_first = live.clone();
    by_first.sort_by(|&a, &b| runs[a].row(0).key.cmp(&runs[b].row(0).key));
    let disjoint = by_first.windows(2).all(|w| {
        let (a, b) = (&runs[w[0]], &runs[w[1]]);
        a.row(a.idx.len() - 1).key < b.row(0).key
    });
    if disjoint {
        for &j in &by_first {
            let run = &runs[j];
            if !run.file.has_dups() {
                out.extend(run.idx.iter().map(|&i| &run.file.rows[i as usize]));
                continue;
            }
            let mut p = 0;
            while p < run.idx.len() {
                let mut best = Some(run.row(p));
                let mut q = p + 1;
                while q < run.idx.len() && run.row(q).key == run.row(p).key {
                    pick(&mut best, run.row(q));
                    q += 1;
                }
                out.extend(best);
                p = q;
            }
        }
        return out;
    }

    // General case: a k-way merge by (key, file order, position).
    let mut heap: BinaryHeap<Reverse<(&'a str, usize, usize)>> = BinaryHeap::new();
    for &j in &live {
        heap.push(Reverse((runs[j].row(0).key.as_str(), j, 0)));
    }
    let mut cur: Option<(&'a str, Option<&'a DataRow>)> = None;
    while let Some(Reverse((key, j, p))) = heap.pop() {
        let r = runs[j].row(p);
        match &mut cur {
            Some((k, best)) if *k == key => pick(best, r),
            _ => {
                if let Some((_, best)) = cur.take() {
                    out.extend(best);
                }
                cur = Some((key, Some(r)));
            }
        }
        if p + 1 < runs[j].idx.len() {
            heap.push(Reverse((runs[j].row(p + 1).key.as_str(), j, p + 1)));
        }
    }
    if let Some((_, best)) = cur {
        out.extend(best);
    }
    out
}
