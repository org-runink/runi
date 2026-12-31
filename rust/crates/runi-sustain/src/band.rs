// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::time::Duration;

use crate::{Clock, Error, Time, invalid};

/// One boundary between two adjacent levels of a [`Band`], with its own
/// deadband: a reading at or above `up` carries the level up past the edge,
/// and only a reading at or below `down` carries it back. down < up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edge {
    /// The level at or above which the edge is crossed upward.
    pub up: f64,
    /// The level at or below which the edge is crossed downward.
    pub down: f64,
}

/// Classifies each reading into one of an ordered set of levels — below,
/// inside and above a band; normal, warning and critical — with hysteresis at
/// every boundary.
///
/// Levels are numbered 0 to `edges.len()`, lowest values first; edge k
/// separates level k from level k+1. Each edge is a Schmitt trigger, so a
/// reading near a boundary does not flip between the levels on either side.
/// With the edges in order (both up and down strictly increasing) the level
/// is always the number of edges whose trigger is on.
///
/// Dwell is an optional minimum time at a level after a change, as for
/// [`crate::Hysteresis`]; held readings are counted in [`Band::held`].
///
/// Method: the multi-level alarm with a deadband on each setpoint of
/// ANSI/ISA-18.2-2016; each edge is Schmitt's trigger.
///
/// [`Band::new`] copies the edges. The default value has no edges and is
/// always at level 0.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Band {
    edges: Box<[Edge]>,
    dwell: Duration,
    level: usize,
    held: i64,
    pub(crate) c: Clock,
}

impl Band {
    /// A band at level 0 with the given edges, at least one, every value
    /// finite, down < up within each edge and both strictly increasing from
    /// edge to edge. `dwell` is the minimum time at a level after a change;
    /// zero means none.
    pub fn new(dwell: Duration, edges: &[Edge]) -> Result<Band, Error> {
        if edges.is_empty() {
            return Err(invalid("len(edges)", 0, ">= 1"));
        }
        for (i, e) in edges.iter().enumerate() {
            let name = || format!("edges[{i}]");
            if !e.up.is_finite() || !e.down.is_finite() {
                return Err(invalid(name(), e, "finite Up and Down"));
            }
            if e.down >= e.up {
                return Err(invalid(name(), e, "Down < Up"));
            }
            if i > 0 && !(edges[i - 1].up < e.up && edges[i - 1].down < e.down) {
                return Err(invalid(name(), e, "Up and Down above the previous edge's"));
            }
        }
        Ok(Band {
            edges: edges.into(),
            dwell,
            level: 0,
            held: 0,
            c: Clock::default(),
        })
    }

    /// Judges reading `x` taken at `at` and returns the level after it. It
    /// does not allocate.
    pub fn update(&mut self, x: f64, at: Time) -> usize {
        if !x.is_finite() {
            self.c.skipped += 1;
            return self.level;
        }
        if !self.c.accept(at) {
            return self.level;
        }
        let mut k = self.level;
        while k < self.edges.len() && x >= self.edges[k].up {
            k += 1;
        }
        while k > 0 && x <= self.edges[k - 1].down {
            k -= 1;
        }
        if k == self.level {
            return k;
        }
        if !self.c.settled(at, self.dwell) {
            self.held += 1;
            return self.level;
        }
        self.level = k;
        self.c.change(at);
        k
    }

    /// The current level, 0 to `levels() − 1`.
    pub fn level(&self) -> usize {
        self.level
    }

    /// The number of levels: one more than the number of edges.
    pub fn levels(&self) -> usize {
        self.edges.len() + 1
    }

    /// The time of the reading that entered the current level.
    pub fn since(&self) -> Time {
        self.c.since
    }

    /// How long the current level has lasted as of `at`.
    pub fn in_state(&self, at: Time) -> Duration {
        self.c.in_state(at)
    }

    /// The number of changes of level; a move of several levels in one
    /// reading counts once.
    pub fn transitions(&self) -> i64 {
        self.c.changes
    }

    /// The number of readings that would have changed the level but came
    /// within the dwell.
    pub fn held(&self) -> i64 {
        self.held
    }

    /// The number of readings refused.
    pub fn skipped(&self) -> i64 {
        self.c.skipped
    }

    /// Returns to level 0 before any reading and zeroes every count, keeping
    /// the edges and the dwell. It does not allocate.
    pub fn reset(&mut self) {
        (self.level, self.held, self.c) = (0, 0, Clock::default());
    }
}
