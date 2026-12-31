// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Shared forms of the caps, for one limit that many threads ask at once.
//!
//! The plain types take `&mut self` and are the reference: they hold the Go
//! package's semantics exactly and are what the model tests check. The
//! shared types take `&self`, are `Send + Sync`, and keep contention low:
//!
//! - [`SharedBucket`] is lock-free: GCRA's theoretical arrival time is one
//!   atomic word moved by compare-and-swap, and the latest time seen another
//!   moved by `fetch_max`.
//! - [`SharedBreaker`] answers the closed state (failure count included) and
//!   the open period without a lock, and takes a lock only for the
//!   transitions and the half-open probes.
//! - [`SharedQuota`] is a lock per quota; [`SharedCooldown`] shards its keys
//!   over independent locks, with the key cap kept as one atomic count.
//!
//! Instants are held as `i64` nanoseconds since the Unix epoch, so times
//! outside the years 1678 to 2262 are clamped to that range. On one thread
//! every shared type makes the same decisions as its plain twin (the tests
//! hold them to it). Under races each call is judged at an effective time no
//! later than the latest time any thread has offered, so a race can only
//! make a cap refuse more, never allow more than its bound.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicI64, Ordering::*};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::{Breaker, Bucket, Cooldown, Duration, Invalid, Quota, State, Time};

const UNSTARTED: i64 = i64::MIN;

fn nanos(t: Time) -> i64 {
    t.unix_nanos()
        .clamp(i128::from(i64::MIN + 1), i128::from(i64::MAX)) as i64
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing here panics while holding a lock; a poisoned lock still holds
    // a consistent value, so recover it rather than propagate.
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The latest time offered by any thread, and how many calls came earlier.
#[derive(Debug)]
struct SharedSteps {
    last: AtomicI64,
    late: AtomicI64,
}

impl SharedSteps {
    const fn new() -> SharedSteps {
        SharedSteps {
            last: AtomicI64::new(UNSTARTED),
            late: AtomicI64::new(0),
        }
    }
    /// Moves the latest time to `t` if it is later, and returns the call's
    /// effective time, max(t, latest).
    fn step(&self, t: i64) -> i64 {
        let cur = self.last.load(Relaxed);
        if cur != UNSTARTED && t < cur {
            self.late.fetch_add(1, Relaxed);
            return cur;
        }
        if t == cur {
            return t;
        }
        let prev = self.last.fetch_max(t, AcqRel);
        if prev != UNSTARTED && t < prev {
            self.late.fetch_add(1, Relaxed);
            return prev;
        }
        t
    }
    fn now(&self, t: i64) -> i64 {
        let cur = self.last.load(Acquire);
        if cur != UNSTARTED && t < cur { cur } else { t }
    }
    fn reset(&self) {
        self.last.store(UNSTARTED, Release);
        self.late.store(0, Relaxed);
    }
}

/// A [`Bucket`] many threads can ask at once, lock-free.
#[derive(Debug)]
pub struct SharedBucket {
    interval: i64,
    burst: i64,
    limit: i64,
    tat: AtomicI64, // theoretical arrival time, ns since the Unix epoch
    c: SharedSteps,
    allowed: AtomicI64,
    denied: AtomicI64,
}

impl SharedBucket {
    /// As [`Bucket::new`].
    pub fn new(rate: f64, burst: i64) -> Result<SharedBucket, Invalid> {
        let b = Bucket::new(rate, burst)?;
        let interval = b.interval().as_nanos();
        Ok(SharedBucket {
            interval,
            burst,
            limit: burst * interval,
            tat: AtomicI64::new(UNSTARTED),
            c: SharedSteps::new(),
            allowed: AtomicI64::new(0),
            denied: AtomicI64::new(0),
        })
    }

    /// As [`Bucket::allow`].
    pub fn allow(&self, at: Time) -> bool {
        self.allow_n(at, 1)
    }

    /// As [`Bucket::allow_n`]: all or none, lock-free, no allocation.
    pub fn allow_n(&self, at: Time, n: i64) -> bool {
        let now = self.c.step(nanos(at));
        if n <= 0 {
            return true;
        }
        if n > self.burst {
            self.denied.fetch_add(1, Relaxed);
            return false;
        }
        let cost = n * self.interval;
        let mut cur = self.tat.load(Acquire);
        loop {
            let base = cur.max(now);
            // The debt after taking n: within the limit or refused.
            if base - now > self.limit - cost {
                self.denied.fetch_add(1, Relaxed);
                return false;
            }
            match self
                .tat
                .compare_exchange_weak(cur, base.saturating_add(cost), AcqRel, Acquire)
            {
                Ok(_) => {
                    self.allowed.fetch_add(1, Relaxed);
                    return true;
                }
                Err(v) => cur = v,
            }
        }
    }

    fn debt_at(&self, now: i64) -> i64 {
        (self.tat.load(Acquire).max(now) - now).min(self.limit)
    }

    /// As [`Bucket::tokens`].
    pub fn tokens(&self, at: Time) -> i64 {
        let now = self.c.now(nanos(at));
        (self.limit - self.debt_at(now)) / self.interval
    }

    /// As [`Bucket::next_n`].
    pub fn next_n(&self, at: Time, n: i64) -> Option<Time> {
        let now = self.c.now(nanos(at));
        if n <= 0 {
            return Some(Time::from_unix_nanos(i128::from(now)));
        }
        if n > self.burst {
            return None;
        }
        let wait = self
            .debt_at(now)
            .wrapping_add(n * self.interval)
            .wrapping_sub(self.limit)
            .max(0);
        Some(Time::from_unix_nanos(i128::from(now) + i128::from(wait)))
    }

    /// As [`Bucket::interval`].
    pub fn interval(&self) -> Duration {
        Duration::from_nanos(self.interval)
    }

    /// As [`Bucket::burst`].
    pub fn burst(&self) -> i64 {
        self.burst
    }

    /// As [`Bucket::allowed`].
    pub fn allowed(&self) -> i64 {
        self.allowed.load(Relaxed)
    }

    /// As [`Bucket::denied`].
    pub fn denied(&self) -> i64 {
        self.denied.load(Relaxed)
    }

    /// As [`Bucket::late`].
    pub fn late(&self) -> i64 {
        self.c.late.load(Relaxed)
    }

    /// As [`Bucket::reset`]. Calls racing with it see the old or the new
    /// state.
    pub fn reset(&self) {
        self.tat.store(UNSTARTED, Release);
        self.c.reset();
        self.allowed.store(0, Relaxed);
        self.denied.store(0, Relaxed);
    }
}

const NOT_CLOSED: i64 = -1; // `fast`: every call takes the lock
const NOT_OPEN: i64 = i64::MIN; // `open_until`: no lock-free refusals

/// A [`Breaker`] many threads can ask at once. While the breaker is closed —
/// a healthy or a mostly healthy dependency — `allow`, `state` and `record`
/// take no lock: the consecutive-failure count is one atomic word moved by
/// compare-and-swap, and only the failure that reaches the threshold takes
/// the lock. While it is open, calls before the end of the open period are
/// refused without a lock too. Every other call (half-open, the end of an
/// open period, the transitions) takes the breaker's lock.
#[derive(Debug)]
pub struct SharedBreaker {
    inner: Mutex<Breaker>,
    threshold: i64,
    open_for: i64,
    /// Zero or more: closed with this many consecutive failures, kept here and not in
    /// `inner`; `NOT_CLOSED`: the lock holder owns the state.
    fast: AtomicI64,
    /// While open, the first instant (ns) at which the period has passed;
    /// `NOT_OPEN` otherwise, and when that instant is out of range.
    open_until: AtomicI64,
    c: SharedSteps,
}

impl SharedBreaker {
    /// As [`Breaker::new`].
    pub fn new(threshold: i64, open_for: Duration, probes: i64) -> Result<SharedBreaker, Invalid> {
        Ok(SharedBreaker {
            inner: Mutex::new(Breaker::new(threshold, open_for, probes)?),
            threshold,
            open_for: open_for.as_nanos(),
            fast: AtomicI64::new(0),
            open_until: AtomicI64::new(NOT_OPEN),
            c: SharedSteps::new(),
        })
    }

    /// Runs `f` on the breaker under its lock. A closed breaker's failure
    /// count lives outside the lock, so it is taken in first (making every
    /// lock-free caller retry through the lock) and handed back after.
    fn locked<R>(&self, now: i64, f: impl FnOnce(&mut Breaker, Time) -> R) -> R {
        let mut b = lock(&self.inner);
        let v = self.fast.swap(NOT_CLOSED, AcqRel);
        if v >= 0 {
            b.set_failures(v);
        }
        let r = f(&mut b, Time::from_unix_nanos(i128::from(now)));
        self.publish(&b);
        r
    }

    /// Makes the lock-free paths see the state the lock holder ended on.
    fn publish(&self, b: &Breaker) {
        let until = if b.state == State::Open {
            let end = b.since().unix_nanos() + i128::from(self.open_for);
            i64::try_from(end).unwrap_or(NOT_OPEN)
        } else {
            NOT_OPEN
        };
        self.open_until.store(until, Release);
        // Last: a closed breaker is open for lock-free business again.
        self.fast.store(
            if b.state == State::Closed {
                b.failures()
            } else {
                NOT_CLOSED
            },
            Release,
        );
    }

    /// As [`Breaker::allow`].
    pub fn allow(&self, at: Time) -> bool {
        let now = self.c.step(nanos(at));
        if self.fast.load(Acquire) >= 0 {
            return true;
        }
        if now < self.open_until.load(Acquire) {
            return false;
        }
        self.locked(now, |b, t| b.allow(t))
    }

    /// As [`Breaker::record`].
    pub fn record(&self, ok: bool, at: Time) {
        let now = self.c.step(nanos(at));
        let mut v = self.fast.load(Acquire);
        while v >= 0 {
            let next = if ok {
                if v == 0 {
                    return;
                }
                0
            } else if v + 1 < self.threshold {
                v + 1
            } else {
                break; // this failure opens the breaker: the lock decides
            };
            match self.fast.compare_exchange_weak(v, next, AcqRel, Acquire) {
                Ok(_) => return,
                Err(cur) => v = cur,
            }
        }
        if v < 0 && now < self.open_until.load(Acquire) {
            return; // open: a result is ignored
        }
        self.locked(now, |b, t| b.record(ok, t));
    }

    /// As [`Breaker::state`].
    pub fn state(&self, at: Time) -> State {
        let now = self.c.step(nanos(at));
        if self.fast.load(Acquire) >= 0 {
            return State::Closed;
        }
        if now < self.open_until.load(Acquire) {
            return State::Open;
        }
        self.locked(now, |b, t| b.state(t))
    }

    /// As [`Breaker::transitions`].
    pub fn transitions(&self) -> i64 {
        lock(&self.inner).transitions()
    }

    /// As [`Breaker::since`].
    pub fn since(&self) -> Time {
        lock(&self.inner).since()
    }

    /// As [`Breaker::open_until`].
    pub fn open_until(&self) -> Time {
        lock(&self.inner).open_until()
    }

    /// As [`Breaker::failures`].
    pub fn failures(&self) -> i64 {
        let v = self.fast.load(Acquire);
        if v >= 0 {
            return v;
        }
        lock(&self.inner).failures()
    }

    /// As [`Breaker::late`].
    pub fn late(&self) -> i64 {
        self.c.late.load(Relaxed)
    }

    /// As [`Breaker::reset`].
    pub fn reset(&self) {
        let mut b = lock(&self.inner);
        self.fast.store(NOT_CLOSED, Release);
        b.reset();
        self.c.reset();
        self.publish(&b);
    }
}

/// A [`Quota`] many threads can ask at once, behind its own lock.
#[derive(Debug)]
pub struct SharedQuota {
    inner: Mutex<Quota>,
}

impl SharedQuota {
    /// As [`Quota::new`].
    pub fn new(limit: i64, window: Duration, origin: Time) -> Result<SharedQuota, Invalid> {
        Ok(SharedQuota {
            inner: Mutex::new(Quota::new(limit, window, origin)?),
        })
    }
    /// As [`Quota::allow`].
    pub fn allow(&self, at: Time) -> bool {
        lock(&self.inner).allow(at)
    }
    /// As [`Quota::allow_n`].
    pub fn allow_n(&self, at: Time, n: i64) -> bool {
        lock(&self.inner).allow_n(at, n)
    }
    /// As [`Quota::remaining`].
    pub fn remaining(&self, at: Time) -> i64 {
        lock(&self.inner).remaining(at)
    }
    /// As [`Quota::window_end`].
    pub fn window_end(&self, at: Time) -> Time {
        lock(&self.inner).window_end(at)
    }
    /// A copy of the quota as it stands, for its counters.
    pub fn snapshot(&self) -> Quota {
        *lock(&self.inner)
    }
}

/// A [`Cooldown`] many threads can ask at once: keys are spread by hash over
/// independent shards, each behind its own lock, so actions for different
/// keys rarely wait for each other. The key cap is one atomic count across
/// the shards. A shard forgets its expired keys when it is next touched, so
/// with a cap a new key can be refused while another shard still counts a
/// key whose period has ended — a refusal the plain [`Cooldown`] would not
/// make. Without a cap the decisions are exactly the plain type's.
#[derive(Debug)]
pub struct SharedCooldown<K> {
    shards: Box<[Mutex<Cooldown<K>>]>,
    max_keys: i64,
    tracked: AtomicI64,
    full: AtomicI64,
    c: SharedSteps,
}

impl<K: Eq + Hash + Clone> SharedCooldown<K> {
    /// As [`Cooldown::new`], with `shards` ≥ 1 independent locks.
    pub fn new(
        period: Duration,
        max_keys: i64,
        shards: usize,
    ) -> Result<SharedCooldown<K>, Invalid> {
        Cooldown::<K>::new(period, max_keys)?;
        if shards < 1 {
            return Err(Invalid::new("shards", shards, ">= 1"));
        }
        let shards = (0..shards)
            .map(|_| Cooldown::new(period, 0).map(Mutex::new))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(SharedCooldown {
            shards: shards.into_boxed_slice(),
            max_keys,
            tracked: AtomicI64::new(0),
            full: AtomicI64::new(0),
            c: SharedSteps::new(),
        })
    }

    fn shard(&self, key: &K) -> MutexGuard<'_, Cooldown<K>> {
        let mut h = DefaultHasher::new();
        key.hash(&mut h);
        lock(&self.shards[(h.finish() % self.shards.len() as u64) as usize])
    }

    /// As [`Cooldown::allow`].
    pub fn allow(&self, key: K, at: Time) -> bool {
        // One clock for every shard, so a time late for the table is late
        // for the shard that holds the key.
        let at = Time::from_unix_nanos(i128::from(self.c.step(nanos(at))));
        let mut cd = self.shard(&key);
        let freed = cd.sweep(at);
        if freed > 0 {
            self.tracked.fetch_sub(freed as i64, AcqRel);
        }
        if cd.tracks(&key) {
            cd.allowed_or_denied(false);
            return false;
        }
        if self.max_keys > 0 {
            let reserved = self
                .tracked
                .fetch_update(AcqRel, Acquire, |n| (n < self.max_keys).then_some(n + 1));
            if reserved.is_err() {
                self.full.fetch_add(1, Relaxed);
                cd.allowed_or_denied(false);
                return false;
            }
        } else {
            self.tracked.fetch_add(1, AcqRel);
        }
        cd.allow(key, at)
    }

    /// As [`Cooldown::sweep`], over every shard.
    pub fn sweep(&self, at: Time) -> usize {
        let at = Time::from_unix_nanos(i128::from(self.c.step(nanos(at))));
        let mut n = 0;
        for s in self.shards.iter() {
            n += lock(s).sweep(at);
        }
        self.tracked.fetch_sub(n as i64, AcqRel);
        n
    }

    /// As [`Cooldown::len`].
    pub fn len(&self) -> usize {
        self.tracked.load(Acquire).max(0) as usize
    }

    /// Whether no key is tracked.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// As [`Cooldown::allowed`].
    pub fn allowed(&self) -> i64 {
        self.shards.iter().map(|s| lock(s).allowed()).sum()
    }

    /// As [`Cooldown::denied`].
    pub fn denied(&self) -> i64 {
        self.shards.iter().map(|s| lock(s).denied()).sum()
    }

    /// As [`Cooldown::late`].
    pub fn late(&self) -> i64 {
        self.c.late.load(Relaxed)
    }

    /// As [`Cooldown::full`].
    pub fn full(&self) -> i64 {
        self.full.load(Relaxed)
    }
}
