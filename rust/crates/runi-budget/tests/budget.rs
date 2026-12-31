// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Go's budget_test.go.

mod common;

use std::fmt;
use std::time::{Duration, Instant};

use common::*;
use runi_budget::*;

// ports budget_test.go: TestAllowanceIsTheCapWhileTimeIsPlentiful
#[test]
fn allowance_is_the_cap_while_time_is_plentiful() {
    let b = must_new(plan(), &FakeClock::new());
    for (name, want) in [
        ("lookup", s(25)),
        ("prep", s(8)),
        ("health", s(40)),
        ("answer", s(45)),
    ] {
        assert_eq!(b.allowance(name), want, "{name}");
    }
}

// ports budget_test.go: TestAllowanceKeepsTheLaterFloors
#[test]
fn allowance_keeps_the_later_floors() {
    let c = FakeClock::new();
    let b = must_new(plan(), &c);
    c.advance(s(120)); // 50 s left
    assert_eq!(b.allowance("health"), s(10));
    assert_eq!(b.allowance("answer"), s(45));
    c.advance(s(30)); // 20 s left
    assert_eq!(b.allowance("health"), s(0));
    assert_eq!(b.allowance("answer"), s(15));
}

// ports budget_test.go: TestPhasesInTheSameStageDoNotHoldTimeForEachOther
#[test]
fn phases_in_the_same_stage_do_not_hold_time_for_each_other() {
    let mut p = plan();
    p.phases[3].floor = s(20); // rules, stage 2, same as health
    let c = FakeClock::new();
    let b = must_new(p, &c);
    c.advance(s(105)); // 65 s left
    assert_eq!(
        b.allowance("health"),
        s(25),
        "a same-stage floor must not count"
    );
    assert_eq!(b.allowance("prep"), s(5));
}

// ports budget_test.go: TestZeroCapMeansWhatIsLeft
#[test]
fn zero_cap_means_what_is_left() {
    let p = Plan {
        total: s(60),
        margin: s(2),
        min_slice: s(0),
        phases: vec![Phase::new("all", 0, s(0), s(0))],
    };
    let b = must_new(p, &FakeClock::new());
    assert_eq!(b.allowance("all"), s(58));
}

// ports budget_test.go: TestUnknownPhaseHasNoAllowanceAndIsSkipped
#[test]
fn unknown_phase_has_no_allowance_and_is_skipped() {
    let b = must_new(plan(), &FakeClock::new());
    assert_eq!(b.allowance("nope"), s(0));
    let (ctx, ok) = b.begin(&bg(), "nope");
    assert!(!ok && ctx.err().is_some(), "an unknown phase was started");
    assert_eq!(b.status("nope"), Some(Status::Skipped));
}

// ports budget_test.go: TestBeginSkipsASliceBelowTheMinimum
#[test]
fn begin_skips_a_slice_below_the_minimum() {
    let c = FakeClock::new();
    let b = must_new(plan(), &c);
    c.advance(s(128)); // 42 s left: health gets 42-5-35 = 2 s, under 3
    let (ctx, ok) = b.begin(&bg(), "health");
    assert!(!ok, "a 2 s slice was started");
    assert!(ctx.err().is_some(), "a skipped phase's context is live");
    let recs = b.records();
    assert!(
        recs.len() == 1 && recs[0].status == Status::Skipped && recs[0].slice == s(2),
        "{recs:?}"
    );
}

// ports budget_test.go: TestBeginSkipsAZeroSliceEvenWithNoMinimum
#[test]
fn begin_skips_a_zero_slice_even_with_no_minimum() {
    let mut p = plan();
    p.min_slice = s(0);
    let c = FakeClock::new();
    let b = must_new(p, &c);
    c.advance(s(170));
    assert!(
        !b.begin(&bg(), "answer").1,
        "a phase was started with no time left"
    );
}

// ports budget_test.go: TestPhaseContextNeverOutlivesItsSliceOrItsParent
#[test]
fn phase_context_never_outlives_its_slice_or_its_parent() {
    let b = Budget::new(plan()).expect("plan");
    let (ctx, ok) = b.begin(&bg(), "prep");
    let dl = ctx.deadline().expect("a deadline");
    assert!(ok && dl.saturating_duration_since(Instant::now()) <= s(8));
    let parent = bg().with_timeout(Duration::from_secs(1));
    let (ctx2, ok) = b.begin(&parent, "lookup");
    assert!(
        ok && ctx2.deadline() <= parent.deadline(),
        "the phase context outlives its parent"
    );
}

#[derive(Debug)]
struct Wrapped(&'static str, CtxError);
impl fmt::Display for Wrapped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.0, self.1)
    }
}
impl std::error::Error for Wrapped {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.1)
    }
}

#[derive(Debug)]
struct Boom;
impl fmt::Display for Boom {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("boom")
    }
}
impl std::error::Error for Boom {}

// ports budget_test.go: TestEndClassifiesTheOutcome
#[test]
fn end_classifies_the_outcome() {
    let expired = bg().with_deadline(Instant::now() - Duration::from_secs(1));
    let live = bg();
    let wrapped = Wrapped("query", CtxError::DeadlineExceeded);
    type Err<'a> = Option<&'a (dyn std::error::Error + 'static)>;
    type Case<'a> = (&'a str, Option<&'a Ctx>, Err<'a>, Status);
    let cases: [Case<'_>; 7] = [
        ("done", Some(&live), None, Status::Done),
        ("failed", Some(&live), Some(&Boom), Status::Failed),
        (
            "cancelled is a failure, not an overrun",
            Some(&live),
            Some(&CtxError::Canceled),
            Status::Failed,
        ),
        (
            "deadline",
            Some(&live),
            Some(&CtxError::DeadlineExceeded),
            Status::Overrun,
        ),
        (
            "wrapped deadline",
            Some(&live),
            Some(&wrapped),
            Status::Overrun,
        ),
        (
            "returned nil after its slice ran out",
            Some(&expired),
            None,
            Status::Overrun,
        ),
        ("nil context", None, None, Status::Done),
    ];
    for (name, ctx, err, want) in cases {
        let b = must_new(plan(), &FakeClock::new());
        let (c, _) = b.begin(&bg(), "lookup");
        assert_eq!(b.end(ctx, "lookup", err), Some(want), "{name}");
        c.cancel();
    }
}

// ports budget_test.go: TestEndRecordsElapsedAndOnlyOnce
#[test]
fn end_records_elapsed_and_only_once() {
    let c = FakeClock::new();
    let b = must_new(plan(), &c);
    b.begin(&bg(), "lookup");
    c.advance(s(7));
    b.end(Some(&bg()), "lookup", None);
    c.advance(s(7));
    assert_eq!(
        b.end_with("lookup", Status::Failed),
        Some(Status::Done),
        "second end changed the record"
    );
    let r = &b.records()[0];
    assert!(r.elapsed == s(7) && r.status == Status::Done, "{r:?}");
    assert_eq!(b.end_with("never-began", Status::Done), None);
}

// ports budget_test.go: TestBeginLeavesARunningPhaseAloneAndRestartsAnEndedOne
#[test]
fn begin_leaves_a_running_phase_alone_and_restarts_an_ended_one() {
    let c = FakeClock::new();
    let b = must_new(plan(), &c);
    b.begin(&bg(), "lookup");
    c.advance(s(4));
    assert!(
        !b.begin(&bg(), "lookup").1,
        "a running phase was started twice"
    );
    let r = &b.records()[0];
    assert!(
        r.status == Status::Running && r.started == c.now() - s(4),
        "the running record was touched: {r:?}"
    );
    b.end(Some(&bg()), "lookup", Some(&Boom));
    let (_, ok) = b.begin(&bg(), "lookup");
    assert!(ok && b.status("lookup") == Some(Status::Running) && b.records().len() == 1);
}

// ports budget_test.go: TestFinalizeReportsUnfinishedPhasesAndFreezes
#[test]
fn finalize_reports_unfinished_phases_and_freezes() {
    let c = FakeClock::new();
    let b = must_new(plan(), &c);
    b.begin(&bg(), "lookup");
    b.end(Some(&bg()), "lookup", None);
    b.begin(&bg(), "health");
    c.advance(s(130)); // rules now gets 40-5-35 = 0
    b.begin(&bg(), "rules");

    let got = b.finalize();
    assert!(
        got.len() == 2 && got[0].phase.name == "health" && got[1].phase.name == "rules",
        "{got:?}"
    );
    assert!(
        got[0].status == Status::Overrun && got[0].cut && got[0].elapsed == s(130),
        "{:?}",
        got[0]
    );
    assert!(
        got[1].status == Status::Skipped && !got[1].cut,
        "{:?}",
        got[1]
    );

    // Frozen: late ends, late begins and a second finalize change nothing.
    assert_eq!(b.end(Some(&bg()), "health", None), Some(Status::Overrun));
    assert!(
        !b.begin(&bg(), "answer").1,
        "a phase started after finalize"
    );
    assert!(
        b.status("answer").is_none() && b.records().len() == 3,
        "begin after finalize was recorded"
    );
    assert_eq!(b.finalize().len(), 2);
}

// ports budget_test.go: TestClockAccessors
#[test]
fn clock_accessors() {
    let c = FakeClock::new();
    let start = c.now();
    let b = must_new(plan(), &c);
    c.advance(s(200));
    assert_eq!(b.remaining(), s(0), "remaining past the deadline");
    assert!(b.elapsed() == s(200) && b.deadline() == start + s(170));
}

// ports budget_test.go: TestValidate
// Go's "not be negative" and "negative cap" rows set a negative margin and a
// negative floor; std::time::Duration cannot be negative, so the type system
// refuses those plans before validate sees them. The rows that remain keep
// Go's message fragments.
#[test]
fn validate() {
    type Mutation = (&'static str, fn(&mut Plan));
    let bad: [Mutation; 4] = [
        ("not positive", |p| p.total = s(0)),
        ("has no name", |p| p.phases[0].name.clear()),
        ("appears twice", |p| p.phases[1].name = "lookup".into()),
        ("more than", |p| p.phases[5].floor = s(166)),
    ];
    for (want, mutate) in bad {
        let mut p = plan();
        mutate(&mut p);
        let err = p.validate().expect_err(want);
        assert!(err.to_string().contains(want), "{want}: {err}");
        assert!(Budget::new(p).is_err(), "{want}: new accepted it");
    }
    plan().validate().expect("plan() is valid");
}

// ports budget_test.go: TestScaled
#[test]
fn scaled() {
    let p = plan();
    let q = p.scaled(s(340));
    assert!(q.total == s(340) && q.margin == p.margin && q.min_slice == p.min_slice);
    assert!(q.phases[5].cap == s(90) && q.phases[5].floor == s(70) && q.phases[0].cap == s(50));
    assert_eq!(p.phases[5].cap, s(45), "scaled changed the original plan");
    let z = Plan {
        phases: vec![Phase::new("a", 0, s(1), s(0))],
        ..Plan::default()
    }
    .scaled(s(1));
    assert_eq!(z.phases[0].cap, s(0), "scaling a zero-total plan");
}

// ports budget_test.go: TestCriticalPath
#[test]
fn critical_path() {
    assert_eq!(plan().critical_path(), s(123));
    let p = Plan {
        margin: s(1),
        phases: vec![
            Phase::new("a", 0, s(0), s(4)),
            Phase::new("b", 1, s(2), s(0)),
        ],
        ..Plan::default()
    };
    assert_eq!(p.critical_path(), s(7));
}

// ports budget_test.go: TestConcurrentUse
// Threads in place of goroutines; the budget is shared by reference.
#[test]
fn concurrent_use() {
    let b = Budget::new(Plan {
        total: Duration::from_secs(60),
        phases: ["a", "b", "c", "d"]
            .map(|n| Phase::new(n, 0, s(0), s(0)))
            .to_vec(),
        ..Plan::default()
    })
    .expect("plan");
    std::thread::scope(|sc| {
        for n in ["a", "b", "c", "d"] {
            let b = &b;
            sc.spawn(move || {
                let (ctx, ok) = b.begin(&bg(), n);
                if ok {
                    let _ = b.allowance(n);
                    let _ = b.status(n);
                    let _ = b.records();
                    b.end(Some(&ctx), n, None);
                }
                ctx.cancel();
            });
        }
    });
    assert!(b.finalize().is_empty());
}

// ports budget_test.go: TestScaledClampsMarginAndMinSlice
#[test]
fn scaled_clamps_margin_and_min_slice() {
    let ms = Duration::from_millis;
    let over = Plan {
        total: s(1),
        margin: ms(100),
        min_slice: s(0),
        phases: vec![
            Phase::new("a", 0, s(0), ms(800)),
            Phase::new("b", 0, s(0), ms(800)),
        ],
    };
    assert_eq!(
        over.scaled(s(1)).margin,
        s(0),
        "margin when the floors alone exceed the total"
    );
    let small = Plan {
        total: s(1),
        min_slice: ms(500),
        phases: vec![Phase::new("a", 0, ms(400), s(0))],
        ..Plan::default()
    };
    small.validate().expect("the starting plan is valid");
    let scaled = small.scaled(ms(100));
    assert!(scaled.min_slice <= scaled.total);
    scaled
        .validate()
        .expect("scaling a valid plan made it invalid");
}

// ports budget_test.go: TestWithNilClockMeansTimeNow
#[test]
fn with_nil_clock_means_time_now() {
    let before = Instant::now();
    let b = Budget::with_clock(plan(), None).expect("plan");
    let d = b.deadline();
    assert!(d >= before + plan().total && d <= Instant::now() + plan().total);
}

// No Go counterpart: the Budget is shared across threads (owner rule).
#[test]
fn budget_is_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<Budget>();
    check::<Ctx>();
}
