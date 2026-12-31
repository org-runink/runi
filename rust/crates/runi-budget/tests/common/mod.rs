// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Shared by the test files: Go's fakeClock and plan().

#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use runi_budget::*;

#[derive(Clone)]
pub struct FakeClock(Arc<Mutex<Instant>>);

impl Default for FakeClock {
    fn default() -> Self {
        FakeClock::new()
    }
}

impl FakeClock {
    pub fn new() -> FakeClock {
        FakeClock(Arc::new(Mutex::new(Instant::now())))
    }
    pub fn now(&self) -> Instant {
        *self.0.lock().unwrap()
    }
    pub fn advance(&self, d: Duration) {
        *self.0.lock().unwrap() += d;
    }
    pub fn clock(&self) -> Clock {
        let c = self.clone();
        Arc::new(move || c.now())
    }
}

pub fn s(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Shaped like a real plan: a lookup, a short prep, three concurrent
/// analyses, and an answer that must never be starved.
pub fn plan() -> Plan {
    Plan {
        total: s(170),
        margin: s(5),
        min_slice: s(3),
        phases: vec![
            Phase::new("lookup", 0, s(25), s(0)),
            Phase::new("prep", 1, s(8), s(0)),
            Phase::new("health", 2, s(40), s(0)),
            Phase::new("rules", 2, s(40), s(0)),
            Phase::new("trends", 2, s(40), s(0)),
            Phase::new("answer", 3, s(45), s(35)),
        ],
    }
}

pub fn must_new(p: Plan, c: &FakeClock) -> Budget {
    Budget::with_clock(p, Some(c.clock())).expect("valid plan")
}

pub fn bg() -> Ctx {
    Ctx::background()
}
