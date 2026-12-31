// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Splits one deadline between the phases of a piece of work, and keeps an
//! honest record of how each phase spent its share.
//!
//! A request that must answer in three minutes usually grows a timeout per
//! step, nothing adds them up, and the only real bound on the whole is
//! whatever the client gives up at. This crate replaces that with one
//! deadline and a slice for every phase derived from what is left when the
//! phase starts:
//!
//! ```text
//! slice(phase) = min( cap(phase), remaining − margin − Σ floor(later stages) )
//! ```
//!
//! A floor is time an earlier stage may not take: give the phase that writes
//! the answer a floor, and no amount of slowness earlier on can leave it with
//! nothing. Phases that share a stage run concurrently, so only strictly
//! later stages hold time back. A phase whose slice is below the plan's
//! `min_slice` is not started at all and is recorded as skipped.
//!
//! ```
//! use std::time::Duration;
//! use runi_budget::{Budget, Ctx, Phase, Plan};
//! let s = Duration::from_secs;
//! let plan = Plan {
//!     total: s(180),
//!     margin: s(5),
//!     min_slice: s(3),
//!     phases: vec![Phase::new("search", 0, s(90), s(0)), Phase::new("answer", 1, s(60), s(40))],
//! };
//! let b = Budget::new(plan)?;
//! let (ctx, ok) = b.begin(&Ctx::background(), "search");
//! if ok {
//!     // search(&ctx) ...
//!     b.end(Some(&ctx), "search", None);
//!     ctx.cancel();
//! }
//! for r in b.finalize() {
//!     // r did not finish: say so in the answer
//! #   let _ = r;
//! }
//! # Ok::<(), runi_budget::Invalid>(())
//! ```
//!
//! Every phase ends as done, failed, overrun or skipped. [`Budget::finalize`]
//! freezes that record when the answer is assembled: a phase still running
//! then is overrun, and nothing that happens afterwards changes the record.
//!
//! A [`Budget`] is `Send + Sync` and shared by reference between the threads
//! that run its phases. There is no budget-wide lock: allowances are pure
//! arithmetic on the clock, each phase of the plan has its own lock, and
//! the freeze is one atomic flag, so phases running on different cores do
//! not wait for each other.
//!
//! # What it does not do
//!
//! It does not schedule: it answers "how long may this phase take if it
//! starts now?" and records what happened. It does not stop work: a slice is
//! a [`Ctx`] deadline, and cancellation is cooperative. Its caps are a plan,
//! not a measurement.
//!
//! The ledger reads time through the clock given to [`Budget::with_clock`],
//! so the arithmetic can be tested with a fake clock. Context deadlines are
//! set from durations and expire on the real clock.

#![forbid(unsafe_code)]

mod ctx;

pub use ctx::{Ctx, CtxError};

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// A plan that cannot be honoured: a zero total, a missing or repeated phase
/// name, or floors and margin that exceed the deadline. The message text is
/// not part of the API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invalid(String);

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "budget: invalid plan: {}", self.0)
    }
}

impl std::error::Error for Invalid {}

/// One row of a [`Plan`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Phase {
    /// Identifies the phase in `begin`, `end` and the record. Unique,
    /// non-empty.
    pub name: String,
    /// Orders the phases. Phases sharing a stage run concurrently, so a phase
    /// holds back only the floors of strictly greater stages.
    pub stage: i64,
    /// The most this phase may take even when more time is left. Zero means
    /// no cap beyond what is left.
    pub cap: Duration,
    /// Time every earlier stage must leave for this phase.
    pub floor: Duration,
}

impl Phase {
    /// A phase row.
    pub fn new(name: impl Into<String>, stage: i64, cap: Duration, floor: Duration) -> Phase {
        Phase {
            name: name.into(),
            stage,
            cap,
            floor,
        }
    }
}

/// A deadline and the phases that share it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Plan {
    /// The whole deadline, from `Budget::new` to the answer.
    pub total: Duration,
    /// Kept back after the last phase, for assembling and sending the answer.
    pub margin: Duration,
    /// The smallest slice worth starting a phase in.
    pub min_slice: Duration,
    /// The phases.
    pub phases: Vec<Phase>,
}

fn fmt_go(d: Duration) -> String {
    // Go's Duration.String for the non-negative spans a plan holds.
    let mut u = d.as_nanos().min(u128::from(u64::MAX)) as u64;
    if u == 0 {
        return "0s".into();
    }
    let frac = |v: u64, prec: u32| -> (String, u64) {
        let p = 10u64.pow(prec);
        let f = v % p;
        let s = if f == 0 {
            String::new()
        } else {
            let digits = format!("{f:0w$}", w = prec as usize);
            format!(".{}", digits.trim_end_matches('0'))
        };
        (s, v / p)
    };
    if u < 1_000_000_000 {
        let (unit, prec) = if u < 1_000 {
            ("ns", 0)
        } else if u < 1_000_000 {
            ("µs", 3)
        } else {
            ("ms", 6)
        };
        let (f, i) = frac(u, prec);
        return format!("{i}{f}{unit}");
    }
    let (f, secs) = frac(u, 9);
    u = secs;
    let (s, m, h) = (u % 60, (u / 60) % 60, u / 3600);
    match (h, u / 60) {
        (0, 0) => format!("{s}{f}s"),
        (0, _) => format!("{m}m{s}{f}s"),
        _ => format!("{h}h{m}m{s}{f}s"),
    }
}

impl Plan {
    /// Why the plan cannot be honoured: a zero total, a missing or repeated
    /// name, or a margin and floors that together exceed the deadline.
    pub fn validate(&self) -> Result<(), Invalid> {
        if self.total.is_zero() {
            return Err(Invalid(format!(
                "total {} is not positive",
                fmt_go(self.total)
            )));
        }
        let mut reserved = self.margin;
        let mut seen = std::collections::HashSet::with_capacity(self.phases.len());
        for ph in &self.phases {
            if ph.name.is_empty() {
                return Err(Invalid("a phase has no name".into()));
            }
            if !seen.insert(ph.name.as_str()) {
                return Err(Invalid(format!("phase {:?} appears twice", ph.name)));
            }
            reserved = reserved.saturating_add(ph.floor);
        }
        if reserved > self.total {
            return Err(Invalid(format!(
                "margin and floors need {}, more than the {} total",
                fmt_go(reserved),
                fmt_go(self.total)
            )));
        }
        Ok(())
    }

    /// The plan for a different total deadline, with every cap and floor
    /// scaled in proportion. Margin and min_slice are not scaled. The margin
    /// is cut to whatever the scaled floors leave, and min_slice to the total,
    /// so scaling a valid plan always yields a valid plan.
    pub fn scaled(&self, total: Duration) -> Plan {
        let f = if self.total.is_zero() {
            0.0
        } else {
            total.as_nanos() as f64 / self.total.as_nanos() as f64
        };
        let scale = |d: Duration| Duration::from_nanos((d.as_nanos() as f64 * f) as u64);
        let mut floors = Duration::ZERO;
        let phases: Vec<Phase> = self
            .phases
            .iter()
            .map(|ph| {
                let ph = Phase {
                    cap: scale(ph.cap),
                    floor: scale(ph.floor),
                    ..ph.clone()
                };
                floors = floors.saturating_add(ph.floor);
                ph
            })
            .collect();
        let mut margin = self.margin;
        if margin.saturating_add(floors) > total {
            // Clamped at zero when the floors alone exceed the total: only
            // reachable from a plan that was already invalid, and then
            // validate reports the floors, which are the real problem.
            margin = total.saturating_sub(floors);
        }
        Plan {
            total,
            margin,
            min_slice: self.min_slice.min(total),
            phases,
        }
    }

    /// The time the plan needs when every phase takes its cap: the longest
    /// cap in each stage, summed over the stages, plus the margin. A phase
    /// with no cap counts as its floor.
    pub fn critical_path(&self) -> Duration {
        let mut longest: HashMap<i64, Duration> = HashMap::new();
        for ph in &self.phases {
            let d = if ph.cap.is_zero() { ph.floor } else { ph.cap };
            let e = longest.entry(ph.stage).or_default();
            *e = (*e).max(d);
        }
        longest
            .values()
            .fold(self.margin, |a, &d| a.saturating_add(d))
    }
}

/// How a phase ended, or that it has not ended yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Status {
    /// Begun, not ended; never survives `finalize`.
    Running,
    /// Ended without error inside its slice.
    Done,
    /// Ended with an error that was not a deadline.
    Failed,
    /// Did not finish inside its slice.
    Overrun,
    /// Never started: its slice was below `min_slice`.
    Skipped,
}

impl Status {
    /// "running", "done", "failed", "overrun" or "skipped".
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Running => "running",
            Status::Done => "done",
            Status::Failed => "failed",
            Status::Overrun => "overrun",
            Status::Skipped => "skipped",
        }
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the ledger knows about one phase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// The phase's row (for a name the plan does not have, just the name).
    pub phase: Phase,
    /// The allowance it was given at `begin`.
    pub slice: Duration,
    /// When it began, on the budget's clock.
    pub started: Instant,
    /// Time from `begin` to `end`, or to `finalize`.
    pub elapsed: Duration,
    /// How it ended.
    pub status: Status,
    /// True for a phase `finalize` found still running: it never ended, so it
    /// has not reported its own outcome anywhere.
    pub cut: bool,
}

/// The clock a [`Budget`] reads.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// One phase's place in the ledger: the order it first began in, and its
/// record. Each has its own lock.
#[derive(Default)]
struct Slot {
    seq: u64,
    rec: Option<Record>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One deadline and the ledger of how its phases spent it.
pub struct Budget {
    plan: Plan,
    by_name: HashMap<String, usize>,
    clock: Option<Clock>,
    start: Instant,
    deadline: Instant,
    slots: Box<[Mutex<Slot>]>,
    unknown: Mutex<HashMap<String, Slot>>,
    seq: AtomicU64,
    fin: AtomicBool,
}

impl fmt::Debug for Budget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Budget")
            .field("plan", &self.plan)
            .field("deadline", &self.deadline)
            .field("final", &self.fin.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

/// Whether `err` is, or wraps, a deadline: `CtxError::DeadlineExceeded`
/// anywhere in its `source` chain.
fn is_deadline(err: &(dyn std::error::Error + 'static)) -> bool {
    let mut e = Some(err);
    while let Some(x) = e {
        if x.downcast_ref::<CtxError>() == Some(&CtxError::DeadlineExceeded) {
            return true;
        }
        e = x.source();
    }
    false
}

impl Budget {
    /// Starts the deadline now, on the real clock. A plan that fails
    /// [`Plan::validate`] is refused with that error.
    pub fn new(plan: Plan) -> Result<Budget, Invalid> {
        Budget::with_clock(plan, None)
    }

    /// As [`new`](Budget::new), reading the ledger's time from `clock`
    /// (`None` is the real clock).
    pub fn with_clock(plan: Plan, clock: Option<Clock>) -> Result<Budget, Invalid> {
        plan.validate()?;
        let by_name = plan
            .phases
            .iter()
            .enumerate()
            .map(|(i, p)| (p.name.clone(), i))
            .collect();
        let slots = (0..plan.phases.len()).map(|_| Mutex::default()).collect();
        let start = clock.as_ref().map_or_else(Instant::now, |c| c());
        let deadline = start.checked_add(plan.total).ok_or_else(|| {
            Invalid(format!(
                "total {} is past the end of the clock",
                fmt_go(plan.total)
            ))
        })?;
        Ok(Budget {
            plan,
            by_name,
            clock,
            start,
            deadline,
            slots,
            unknown: Mutex::default(),
            seq: AtomicU64::new(0),
            fin: AtomicBool::new(false),
        })
    }

    fn now(&self) -> Instant {
        self.clock.as_ref().map_or_else(Instant::now, |c| c())
    }

    /// The instant the answer is due, on the budget's clock.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// The time since the budget began.
    pub fn elapsed(&self) -> Duration {
        self.now().saturating_duration_since(self.start)
    }

    /// What is left of the deadline, never negative.
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(self.now())
    }

    /// The slice the named phase would get if it started now: zero for a
    /// name the plan does not have.
    pub fn allowance(&self, name: &str) -> Duration {
        match self.by_name.get(name) {
            Some(&i) => self.allowance_at(&self.plan.phases[i], self.now()).0,
            None => Duration::ZERO,
        }
    }

    fn allowance_at(&self, ph: &Phase, now: Instant) -> (Duration, Instant) {
        let mut avail = self.deadline.saturating_duration_since(now).as_nanos() as i128
            - self.plan.margin.as_nanos() as i128;
        for o in &self.plan.phases {
            if o.stage > ph.stage {
                avail -= o.floor.as_nanos() as i128;
            }
        }
        if !ph.cap.is_zero() && (ph.cap.as_nanos() as i128) < avail {
            avail = ph.cap.as_nanos() as i128;
        }
        (
            Duration::from_nanos(avail.clamp(0, i128::from(u64::MAX)) as u64),
            now,
        )
    }

    fn cancelled(parent: &Ctx) -> (Ctx, bool) {
        let c = parent.child();
        c.cancel();
        (c, false)
    }

    /// Starts the named phase. It returns a context that expires when the
    /// phase's slice does (never later than `parent`), and true; the caller
    /// then calls [`end`](Budget::end) or [`end_with`](Budget::end_with) once.
    ///
    /// The flag is false, and the context already cancelled, when the phase
    /// is not started. A phase whose slice is below `min_slice` (or zero), or
    /// a name the plan does not have, is recorded as skipped. A phase already
    /// running is left alone, and after `finalize` nothing is recorded at
    /// all. Beginning a phase that has ended starts it again with a fresh
    /// record.
    pub fn begin(&self, parent: &Ctx, name: &str) -> (Ctx, bool) {
        let (ph, slice, now, mut slot) = match self.by_name.get(name) {
            Some(&i) => {
                let ph = &self.plan.phases[i];
                let (slice, now) = self.allowance_at(ph, self.now());
                (ph.clone(), slice, now, SlotRef::Known(lock(&self.slots[i])))
            }
            None => (
                Phase {
                    name: name.to_owned(),
                    ..Phase::default()
                },
                Duration::ZERO,
                self.now(),
                SlotRef::Unknown(lock(&self.unknown)),
            ),
        };
        if self.fin.load(Ordering::Acquire) {
            return Budget::cancelled(parent);
        }
        let s = slot.get(name);
        if let Some(r) = &s.rec {
            if r.status == Status::Running {
                return Budget::cancelled(parent);
            }
        } else {
            s.seq = self.seq.fetch_add(1, Ordering::AcqRel);
        }
        let skipped = slice.is_zero() || slice < self.plan.min_slice;
        s.rec = Some(Record {
            phase: ph,
            slice,
            started: now,
            elapsed: Duration::ZERO,
            status: if skipped {
                Status::Skipped
            } else {
                Status::Running
            },
            cut: false,
        });
        if skipped {
            return Budget::cancelled(parent);
        }
        // On the real clock the slice is measured from the same instant the
        // allowance was, so the phase can never outlive the budget; on an
        // injected clock it runs on the real clock from now.
        let from = if self.clock.is_none() {
            now
        } else {
            Instant::now()
        };
        match from.checked_add(slice) {
            Some(at) => (parent.with_deadline(at), true),
            None => (parent.child(), true),
        }
    }

    /// Closes the named phase from its outcome. No error is done, unless the
    /// phase's context had already run out of time, which is overrun; an
    /// error that is or wraps [`CtxError::DeadlineExceeded`] is overrun; any
    /// other error is failed. A library's own timeout error is not
    /// recognised: map it to `CtxError::DeadlineExceeded`, or call
    /// [`end_with`](Budget::end_with).
    pub fn end(
        &self,
        ctx: Option<&Ctx>,
        name: &str,
        err: Option<&(dyn std::error::Error + 'static)>,
    ) -> Option<Status> {
        let expired = ctx.is_some_and(|c| c.err() == Some(CtxError::DeadlineExceeded));
        let s = if expired || err.is_some_and(is_deadline) {
            Status::Overrun
        } else if err.is_some() {
            Status::Failed
        } else {
            Status::Done
        };
        self.end_with(name, s)
    }

    /// Closes the named phase with the given status. It returns the status
    /// the record holds (`None` for a phase that never began): only a running
    /// phase is changed, and nothing is changed after `finalize`.
    pub fn end_with(&self, name: &str, s: Status) -> Option<Status> {
        let mut slot = self.slot(name);
        let fin = self.fin.load(Ordering::Acquire);
        let now = self.now();
        let rec = slot.find(name)?.rec.as_mut()?;
        if rec.status != Status::Running || fin {
            return Some(rec.status);
        }
        rec.elapsed = now.saturating_duration_since(rec.started);
        rec.status = s;
        Some(s)
    }

    fn slot(&self, name: &str) -> SlotRef<'_> {
        match self.by_name.get(name) {
            Some(&i) => SlotRef::Known(lock(&self.slots[i])),
            None => SlotRef::Unknown(lock(&self.unknown)),
        }
    }

    /// The named phase's status, or `None` if it never began.
    pub fn status(&self, name: &str) -> Option<Status> {
        let mut slot = self.slot(name);
        slot.find(name)?.rec.as_ref().map(|r| r.status)
    }

    /// Every phase that began, in the order it first began.
    pub fn records(&self) -> Vec<Record> {
        let mut all: Vec<(u64, Record)> = Vec::with_capacity(self.slots.len());
        for s in self.slots.iter() {
            let s = lock(s);
            if let Some(r) = &s.rec {
                all.push((s.seq, r.clone()));
            }
        }
        for s in lock(&self.unknown).values() {
            if let Some(r) = &s.rec {
                all.push((s.seq, r.clone()));
            }
        }
        all.sort_by_key(|(seq, _)| *seq);
        all.into_iter().map(|(_, r)| r).collect()
    }

    /// Freezes the ledger when the answer is assembled. Every phase still
    /// running becomes overrun, with `cut` set and the time it had used. It
    /// returns the phases that did not finish (overrun or skipped) in the
    /// order they began. Afterwards `begin` starts nothing and `end` changes
    /// nothing. Calling it again returns the same phases.
    pub fn finalize(&self) -> Vec<Record> {
        // The flag first: a begin or end that holds a phase's lock and has
        // not seen it happened before this; one that sees it changes nothing.
        self.fin.store(true, Ordering::Release);
        let now = self.now();
        let cut = |r: &mut Record| {
            if r.status == Status::Running {
                r.status = Status::Overrun;
                r.elapsed = now.saturating_duration_since(r.started);
                r.cut = true;
            }
        };
        let mut out: Vec<(u64, Record)> = Vec::new();
        let mut take = |seq: u64, r: &Record| {
            if matches!(r.status, Status::Overrun | Status::Skipped) {
                out.push((seq, r.clone()));
            }
        };
        for s in self.slots.iter() {
            let mut s = lock(s);
            let seq = s.seq;
            if let Some(r) = s.rec.as_mut() {
                cut(r);
                take(seq, r);
            }
        }
        for s in lock(&self.unknown).values_mut() {
            let seq = s.seq;
            if let Some(r) = s.rec.as_mut() {
                cut(r);
                take(seq, r);
            }
        }
        out.sort_by_key(|(seq, _)| *seq);
        out.into_iter().map(|(_, r)| r).collect()
    }
}

/// A locked slot: one of the plan's phases, or the table of names the plan
/// does not have.
enum SlotRef<'a> {
    Known(MutexGuard<'a, Slot>),
    Unknown(MutexGuard<'a, HashMap<String, Slot>>),
}

impl SlotRef<'_> {
    fn get(&mut self, name: &str) -> &mut Slot {
        match self {
            SlotRef::Known(s) => s,
            SlotRef::Unknown(m) => m.entry(name.to_owned()).or_default(),
        }
    }

    fn find(&mut self, name: &str) -> Option<&mut Slot> {
        match self {
            SlotRef::Known(s) => Some(s),
            SlotRef::Unknown(m) => m.get_mut(name),
        }
    }
}
