// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Compaction and vacuum.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use runi_context::Context;

use crate::MIN_RETENTION;
use crate::data::{DataRow, data_file_created, from_micros};
use crate::error::{Error, ErrorKind, Result};
use crate::log::{FileEntry, OP_COMPACT, State};
use crate::table::{Action, Table};

/// What one [`Table::compact`] call did. Version 0 means there was nothing
/// worth compacting and no commit was made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompactResult {
    /// The compaction's commit.
    pub version: i64,
    /// Files merged away.
    pub removed: usize,
    /// Files written (0 when every surviving row was a dropped tombstone).
    pub added: usize,
    /// Rows in the output.
    pub rows: usize,
}

/// What [`Table::vacuum`] deleted and what it left alone.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VacuumResult {
    /// Table-relative paths deleted.
    pub deleted: Vec<String>,
    /// Objects under `data/` with names this package did not write.
    pub skipped: Vec<String>,
}

/// A compaction planned against one state: what to remove and what to write.
pub(crate) struct Plan {
    pub(crate) remove: Vec<String>,
    pub(crate) rows: Vec<DataRow>,
}

impl Table {
    /// Plans a compaction of `s`, or `None` when nothing is worth merging.
    ///
    /// Tombstones are dropped only when the merge covers every live file: then
    /// any file outside it was committed later, so nothing older can be
    /// resurrected. Rows keep their original (version, ordinal).
    pub(crate) fn plan_compaction(&self, ctx: &Context, s: &State) -> Result<Option<Plan>> {
        let mut cands: Vec<&FileEntry> = Vec::new();
        let mut heavy = false;
        for f in s.sorted_files() {
            let tomb_heavy =
                f.rows > 0 && (f.dels as f64) / (f.rows as f64) >= self.cfg.tombstone_ratio;
            if f.bytes < self.cfg.small_file_bytes || tomb_heavy {
                cands.push(f);
                heavy |= tomb_heavy;
            }
        }
        if cands.is_empty() || (cands.len() == 1 && !heavy) {
            return Ok(None);
        }
        let whole = cands.len() == s.files.len();
        let best = self.merge(ctx, &cands, |_| true)?;
        let mut rows: Vec<DataRow> = best.into_iter().filter(|r| !(r.del && whole)).collect();
        rows.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(Some(Plan {
            remove: cands.iter().map(|f| f.path.clone()).collect(),
            rows,
        }))
    }

    /// Merges small and tombstone-heavy files into one file, keeping only the
    /// winning row per key. On a conflict (a concurrent compaction already
    /// removed one of these files) the output is deleted and the compaction
    /// re-plans from the new head, up to [`Options::max_attempts`](crate::Options::max_attempts) plans.
    pub fn compact(&self, ctx: &Context) -> Result<CompactResult> {
        self.ensure_ungrouped(ctx)?;
        let mut last: Option<Error> = None;
        for plan in 0..self.cfg.max_attempts {
            if plan > 0 {
                self.wait_between_plans(ctx, plan)?;
            }
            match self.compact_once(ctx) {
                Err(e) if e.is(ErrorKind::Conflict) => last = Some(e),
                r => return r,
            }
        }
        let e = last.unwrap_or_else(|| Error::new(ErrorKind::Conflict, "barn: commit conflict"));
        Err(e.context(format_args!(
            "barn: compact gave up after {} plans",
            self.cfg.max_attempts
        )))
    }

    fn wait_between_plans(&self, ctx: &Context, plan: u32) -> Result<()> {
        #[cfg(test)]
        if let Some(f) = self
            .hooks
            .wait_between_plans
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
        {
            return f(plan);
        }
        self.backoff(ctx, plan)
    }

    fn compact_once(&self, ctx: &Context) -> Result<CompactResult> {
        let s = self.load_state(ctx, None)?;
        let Some(plan) = self.plan_compaction(ctx, &s)? else {
            return Ok(CompactResult::default());
        };
        let mut a = Action {
            op: OP_COMPACT,
            remove: plan.remove,
            ..Action::default()
        };
        if !plan.rows.is_empty() {
            a.add.push(self.write_data_file(ctx, &plan.rows)?);
        }
        let (res, saw_exists) = self.commit_tracked(ctx, &a);
        match res {
            Ok(v) => Ok(CompactResult {
                version: v,
                removed: a.remove.len(),
                added: a.add.len(),
                rows: plan.rows.len(),
            }),
            Err(e) => {
                if e.is(ErrorKind::Conflict)
                    || e.is(ErrorKind::RetriesExhausted)
                    || e.is(ErrorKind::StaleCommit)
                {
                    // Only deleted when no attempt saw Exists (see delete_unreferenced).
                    self.delete_unreferenced(ctx, &a, saw_exists);
                }
                Err(e)
            }
        }
    }

    /// Deletes data files that no retained version needs:
    ///
    /// - files removed (by compaction) at a commit older than `retention`, and
    /// - orphans — files no commit ever added, left by a writer that crashed or
    ///   lost its commit — created longer ago than `retention`.
    ///
    /// Live files and files still reachable from a version within the window
    /// are kept. Log entries and checkpoints are never deleted; time travel to
    /// a version whose removed files have been vacuumed fails on read.
    /// `retention` must be at least [`MIN_RETENTION`].
    pub fn vacuum(&self, ctx: &Context, retention: Duration) -> Result<VacuumResult> {
        self.ensure_ungrouped(ctx)?;
        self.vacuum_unchecked(ctx, retention)
    }

    /// [`Table::vacuum`] without the group-membership guard (the group runs
    /// it after rolling every committed record forward).
    pub(crate) fn vacuum_unchecked(
        &self,
        ctx: &Context,
        retention: Duration,
    ) -> Result<VacuumResult> {
        let mut res = VacuumResult::default();
        if retention < MIN_RETENTION {
            return Err(Error::new(
                ErrorKind::Invalid,
                format!(
                    "barn: vacuum retention {retention:?} is below the {MIN_RETENTION:?} minimum"
                ),
            ));
        }
        let now = self.now();
        let cutoff = now.checked_sub(retention).unwrap_or(SystemTime::UNIX_EPOCH);

        // Full history: the removal times are only in the log entries.
        let (floor, head) = self.log_extent(ctx)?;
        let mut s = State::at(floor - 1, floor, HashMap::new());
        let mut added: HashSet<String> = HashSet::new();
        let mut removed_at: HashMap<String, SystemTime> = HashMap::new();
        for v in floor..=head {
            let e = self.read_log(ctx, v)?;
            s.apply_here(&e)?;
            for f in &e.add {
                added.insert(f.path.clone());
            }
            for p in &e.remove {
                removed_at.insert(p.clone(), from_micros(e.ts));
            }
        }
        let s = Arc::new(s);

        let keys = self
            .st
            .list(ctx, &format!("{}data/", self.root))
            .map_err(|e| e.context("barn: list data/"))?;
        for k in keys {
            let Some(p) = k.strip_prefix(&self.root) else {
                continue;
            };
            if s.files.contains_key(p) {
                continue;
            }
            let old = if added.contains(p) {
                removed_at.get(p).is_none_or(|t| *t <= cutoff)
            } else {
                match data_file_created(p) {
                    Some(created) => created <= cutoff,
                    None => {
                        res.skipped.push(p.to_owned());
                        continue;
                    }
                }
            };
            if !old {
                continue;
            }
            self.st
                .delete(ctx, &k)
                .map_err(|e| e.context(format_args!("barn: vacuum {p}")))?;
            res.deleted.push(p.to_owned());
        }
        Ok(res)
    }
}
