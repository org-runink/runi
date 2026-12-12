// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Go's property_test.go: the guarantees, over generated plans.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::bg;
use runi_budget::*;

/// splitmix64.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn int_n(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn rand_plan(r: &mut Rng) -> Plan {
    let n = 1 + r.int_n(6);
    let phases = (0..n)
        .map(|i| {
            Phase::new(
                ((b'a' + i as u8) as char).to_string(),
                r.int_n(3) as i64,
                ms(r.int_n(400)),
                ms(r.int_n(120)),
            )
        })
        .collect();
    Plan {
        total: ms(500 + r.int_n(4000)),
        margin: ms(r.int_n(200)),
        min_slice: ms(r.int_n(50)),
        phases,
    }
}

/// A frozen clock the test moves by hand.
fn frozen() -> (Arc<Mutex<Instant>>, Clock) {
    let at = Arc::new(Mutex::new(Instant::now()));
    let c = Arc::clone(&at);
    (at, Arc::new(move || *c.lock().unwrap()))
}

// ports property_test.go: TestPropertyAllowanceNeverExceedsWhatIsLeft
#[test]
fn property_allowance_never_exceeds_what_is_left() {
    let mut r = Rng(101);
    for _ in 0..3000 {
        let plan = rand_plan(&mut r);
        let (now, clock) = frozen();
        let Ok(b) = Budget::with_clock(plan.clone(), Some(clock)) else {
            continue;
        };
        for _ in 0..12 {
            for ph in &plan.phases {
                let got = b.allowance(&ph.name);
                assert!(
                    got <= b.remaining(),
                    "{:?} was allowed {got:?} with {:?} left",
                    ph.name,
                    b.remaining()
                );
                assert!(
                    ph.cap.is_zero() || got <= ph.cap,
                    "{:?} has cap {:?} but was allowed {got:?}",
                    ph.name,
                    ph.cap
                );
            }
            *now.lock().unwrap() += plan.total / 8;
        }
    }
}

// ports property_test.go: TestPropertyTheDeadlineNeverMoves
#[test]
fn property_the_deadline_never_moves() {
    let mut r = Rng(103);
    for _ in 0..2000 {
        let plan = rand_plan(&mut r);
        let (now, clock) = frozen();
        let Ok(b) = Budget::with_clock(plan.clone(), Some(clock)) else {
            continue;
        };
        let want = b.deadline();
        for ph in &plan.phases {
            let (ctx, ok) = b.begin(&bg(), &ph.name);
            if ok {
                b.end(Some(&ctx), &ph.name, None);
            }
            ctx.cancel();
            *now.lock().unwrap() += ms(37);
            assert_eq!(b.deadline(), want, "deadline moved");
        }
        b.finalize();
        assert_eq!(b.deadline(), want, "finalize moved the deadline");
    }
}

// ports property_test.go: TestPropertyAPhaseContextNeverOutlivesTheBudget
// On the real clock, as in Go.
#[test]
fn property_a_phase_context_never_outlives_the_budget() {
    let mut r = Rng(105);
    for _ in 0..3000 {
        let plan = rand_plan(&mut r);
        let Ok(b) = Budget::new(plan.clone()) else {
            continue;
        };
        for ph in &plan.phases {
            let (ctx, ok) = b.begin(&bg(), &ph.name);
            if !ok {
                ctx.cancel();
                continue;
            }
            let dl = ctx
                .deadline()
                .unwrap_or_else(|| panic!("{:?} got a context with no deadline", ph.name));
            assert!(dl <= b.deadline(), "{:?} may run past the budget", ph.name);
            b.end(Some(&ctx), &ph.name, None);
            ctx.cancel();
        }
    }
}

// ports property_test.go: TestPropertyFinalizeIsIdempotentAndReportsOnlyUnfinishedPhases
#[test]
fn property_finalize_is_idempotent_and_reports_only_unfinished_phases() {
    let mut r = Rng(107);
    for _ in 0..2000 {
        let plan = rand_plan(&mut r);
        let (now, clock) = frozen();
        let Ok(b) = Budget::with_clock(plan.clone(), Some(clock)) else {
            continue;
        };
        for ph in &plan.phases {
            if r.int_n(2) == 0 {
                continue;
            }
            let (ctx, ok) = b.begin(&bg(), &ph.name);
            if ok {
                *now.lock().unwrap() += ms(r.int_n(50));
                b.end(Some(&ctx), &ph.name, None);
            }
            ctx.cancel();
        }
        let first = b.finalize();
        let mut seen: HashMap<String, u32> = HashMap::new();
        for rec in &first {
            let n = seen.entry(rec.phase.name.clone()).or_default();
            *n += 1;
            assert_eq!(*n, 1, "phase {:?} appears twice", rec.phase.name);
            assert!(
                matches!(rec.status, Status::Overrun | Status::Skipped),
                "phase {:?} unfinished with {}",
                rec.phase.name,
                rec.status
            );
        }
        assert_eq!(b.finalize(), first, "a record changed after finalize");
    }
}

// ports property_test.go: TestPropertyScaledStaysValid
#[test]
fn property_scaled_stays_valid() {
    let mut r = Rng(109);
    for _ in 0..3000 {
        let plan = rand_plan(&mut r);
        if plan.validate().is_err() {
            continue;
        }
        let total = ms(100 + r.int_n(20000));
        let got = plan.scaled(total);
        got.validate()
            .unwrap_or_else(|e| panic!("scaling a valid plan to {total:?} made it invalid: {e}"));
        assert_eq!(got.total, total);
        assert_eq!(got.phases.len(), plan.phases.len());
        for (a, b) in got.phases.iter().zip(&plan.phases) {
            assert!(
                a.name == b.name && a.stage == b.stage,
                "scaled changed {b:?} -> {a:?}"
            );
        }
    }
}

// No Go counterpart: many threads beginning and ending distinct phases of one
// budget, with a finalize racing them, leave a consistent ledger.
#[test]
fn property_concurrent_phases_and_finalize_are_consistent() {
    let names: Vec<String> = (0..64).map(|i| format!("p{i}")).collect();
    let plan = Plan {
        total: Duration::from_secs(60),
        phases: names
            .iter()
            .map(|n| Phase::new(n.clone(), 0, Duration::ZERO, Duration::ZERO))
            .collect(),
        ..Plan::default()
    };
    for _ in 0..20 {
        let b = Budget::new(plan.clone()).expect("plan");
        let fin = std::thread::scope(|sc| {
            for chunk in names.chunks(8) {
                let b = &b;
                sc.spawn(move || {
                    for n in chunk {
                        let (ctx, ok) = b.begin(&bg(), n);
                        if ok {
                            b.end(Some(&ctx), n, None);
                        }
                    }
                });
            }
            sc.spawn(|| b.finalize()).join().expect("finalize")
        });
        // Whatever the interleaving: nothing running, the unfinished list is
        // what a second finalize says, and every record is done or overrun.
        assert_eq!(b.finalize(), fin);
        for rec in b.records() {
            assert!(
                matches!(rec.status, Status::Done | Status::Overrun),
                "{rec:?}"
            );
            assert_eq!(rec.status == Status::Overrun, rec.cut);
        }
    }
}
