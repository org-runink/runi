// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashMap;
use std::hash::Hash;

use crate::{Duration, Invalid, Steps, Time};

/// Lets each key act at most once per period: an action for a key is allowed
/// when the key has not been allowed one in the last period, and is then the
/// start of the key's next period. "Restart any one service at most once
/// every ten minutes."
///
/// The rule is exact. An action at t for a key last allowed at s is allowed
/// if and only if t − s ≥ period; a refused action does not move s. It is
/// the same rule as a [`Bucket`](crate::Bucket) of burst 1 and one token per
/// period kept for each key, and a test holds the two to the same decisions.
///
/// A key is forgotten once its period has passed, since from then on it
/// would be allowed anyway. Keys are kept in a queue in the order they were
/// allowed, which is also the order their periods end, because times never
/// run backwards here; so expired keys are always at the front. Every
/// [`allow`](Cooldown::allow) first drops the expired keys at the front, which
/// costs O(1) amortised per key ever allowed. [`sweep`](Cooldown::sweep) does
/// the same dropping at a time of the caller's choosing.
///
/// `max_keys`, when positive, caps the keys tracked at once. When the table
/// is full of keys still within their period, an action for a new key is
/// refused and counted in [`full`](Cooldown::full): no tracked key is evicted
/// to make room, because an evicted key could then act again before its
/// period ended, and a cap on corrective actions should fail by acting less,
/// not more.
///
/// `allow` on a key already tracked does not allocate, nor does `allow` on a
/// key whose period has ended once the table has reached its working size
/// (for a key type whose `clone` does not allocate): the slots expired keys
/// leave are reused. Growing the table allocates.
///
/// A time before the latest one the cooldown has seen is taken as the latest
/// (and counted in [`late`](Cooldown::late)), so a clock stepped back cannot
/// end a period early.
#[derive(Clone, Debug)]
pub struct Cooldown<K> {
    period: Duration,
    max_keys: i64,
    last: HashMap<K, Time>, // key → time it was last allowed
    // Ring of the same, in the order allowed. An expired slot is emptied, so
    // the table does not keep keys (and what they own) alive.
    pub(crate) queue: Vec<Option<(K, Time)>>,
    head: usize,
    n: usize,
    pub(crate) c: Steps,
    pub(crate) allowed: i64,
    pub(crate) denied: i64,
    full: i64,
}

impl<K: Eq + Hash + Clone> Cooldown<K> {
    /// A cooldown of `period` > 0 per key, tracking at most `max_keys` ≥ 0
    /// keys at once; 0 is no cap.
    pub fn new(period: Duration, max_keys: i64) -> Result<Cooldown<K>, Invalid> {
        if period <= Duration::ZERO {
            return Err(Invalid::new("period", period, "> 0"));
        }
        if max_keys < 0 {
            return Err(Invalid::new("max_keys", max_keys, ">= 0"));
        }
        Ok(Cooldown {
            period,
            max_keys,
            last: HashMap::new(),
            queue: Vec::new(),
            head: 0,
            n: 0,
            c: Steps::default(),
            allowed: 0,
            denied: 0,
            full: 0,
        })
    }

    fn at_cap(&self) -> bool {
        self.max_keys > 0 && self.n as u64 >= self.max_keys as u64
    }

    /// Reports whether `key` may act at time `at`, and if so starts its
    /// period. It does not allocate unless the table grows.
    pub fn allow(&mut self, key: K, at: Time) -> bool {
        self.c.step(at);
        let now = self.c.last;
        self.expire(now);
        if self.last.contains_key(&key) {
            self.denied += 1;
            return false;
        }
        if self.at_cap() {
            self.full += 1;
            self.denied += 1;
            return false;
        }
        self.push(key.clone(), now);
        self.last.insert(key, now);
        self.allowed += 1;
        true
    }

    /// Drops the keys whose period has ended by `now`, from the front of the
    /// queue, and returns how many.
    fn expire(&mut self, now: Time) -> usize {
        let mut removed = 0;
        while self.n > 0 {
            let slot = &mut self.queue[self.head];
            match slot {
                Some((_, at)) if now.sub(*at) >= self.period => {}
                _ => break,
            }
            if let Some((key, _)) = slot.take() {
                self.last.remove(&key);
            }
            self.head += 1;
            if self.head == self.queue.len() {
                self.head = 0;
            }
            self.n -= 1;
            removed += 1;
        }
        removed
    }

    /// Appends a key to the back of the queue, doubling the ring when it is
    /// full (to at most `max_keys`, when there is a cap).
    fn push(&mut self, key: K, at: Time) {
        if self.n == self.queue.len() {
            let mut size = (2 * self.queue.len()).max(8);
            if self.max_keys > 0 {
                size = size.min(usize::try_from(self.max_keys).unwrap_or(usize::MAX));
            }
            let mut q: Vec<Option<(K, Time)>> = Vec::with_capacity(size);
            let len = self.queue.len();
            for i in 0..self.n {
                q.push(self.queue[(self.head + i) % len].take());
            }
            q.resize_with(size, || None);
            self.queue = q;
            self.head = 0;
        }
        let mut i = self.head + self.n;
        if i >= self.queue.len() {
            i -= self.queue.len();
        }
        self.queue[i] = Some((key, at));
        self.n += 1;
    }

    /// The earliest time, not before `at` (nor before the latest time the
    /// cooldown has seen), at which `key` may act, if nothing else acts
    /// first. For a new key refused because the table is full, it is the time
    /// the oldest tracked key's period ends. It changes nothing.
    pub fn next(&self, key: &K, at: Time) -> Time {
        let now = self.c.now(at);
        if let Some(s) = self.last.get(key) {
            let end = s.add(self.period);
            return if end.after(now) { end } else { now };
        }
        if self.at_cap()
            && let Some(Some((_, oldest))) = self.queue.get(self.head)
        {
            let end = oldest.add(self.period);
            if end.after(now) {
                return end;
            }
        }
        now
    }

    /// Forgets every key whose period has ended by `at` and returns how many
    /// it forgot: O(1) per key forgotten. `allow` does the same on every
    /// call, so `sweep` is needed only to release keys while no `allow` is
    /// made.
    pub fn sweep(&mut self, at: Time) -> usize {
        self.c.step(at);
        self.expire(self.c.last)
    }

    /// The number of keys tracked: those allowed within the last period,
    /// plus any whose period has ended since the last `allow` or `sweep`.
    pub fn len(&self) -> usize {
        self.n
    }

    /// Whether no key is tracked.
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// The time a key must wait between actions.
    pub fn period(&self) -> Duration {
        self.period
    }

    /// The number of actions allowed.
    pub fn allowed(&self) -> i64 {
        self.allowed
    }

    /// The number of actions refused, for either reason.
    pub fn denied(&self) -> i64 {
        self.denied
    }

    /// The number of actions refused only because the table was full: the
    /// key itself was free to act.
    pub fn full(&self) -> i64 {
        self.full
    }

    /// The number of calls whose time was before the latest time the
    /// cooldown had seen, and was taken as that time.
    pub fn late(&self) -> i64 {
        self.c.late
    }

    /// Forgets every key and every time and zeroes every count, keeping the
    /// period, the cap and the memory already allocated.
    pub fn reset(&mut self) {
        self.last.clear();
        self.queue.iter_mut().for_each(|s| *s = None);
        self.head = 0;
        self.n = 0;
        self.c = Steps::default();
        self.allowed = 0;
        self.denied = 0;
        self.full = 0;
    }

    #[cfg(test)]
    pub(crate) fn map_len(&self) -> usize {
        self.last.len()
    }
}

impl<K: Eq + Hash + Clone> Cooldown<K> {
    /// Whether `key` is tracked, as of the latest sweep.
    pub(crate) fn tracks(&self, key: &K) -> bool {
        self.last.contains_key(key)
    }

    /// Counts a decision made outside `allow` (by a shared table's cap).
    pub(crate) fn allowed_or_denied(&mut self, ok: bool) {
        if ok {
            self.allowed += 1;
        } else {
            self.denied += 1;
        }
    }
}
