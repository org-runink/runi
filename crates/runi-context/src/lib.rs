// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Cancellation and deadlines for blocking waits, using only the standard
//! library: the part of Go's `context.Context` that `runi-memo` and
//! `runi-lazy` need.
//!
//! A [`Context`] is a cheap, clonable handle. [`Context::background`] never
//! ends. [`Context::with_cancel`] and [`Context::with_deadline`] derive a child
//! that ends when its [`Canceler`] is called, when its deadline passes, or when
//! any ancestor ends, whichever is first.
//!
//! What a context cancels is a WAIT, never the work being waited on: a thread
//! blocked in [`Context::wait`] returns [`Error`] as soon as the context ends,
//! and the computation it was waiting for carries on for whoever else wants it.
//!
//! ```
//! use std::sync::{Arc, Condvar, Mutex, Weak};
//! use runi_context::{Context, Error, Wake};
//!
//! struct Slot { v: Mutex<Option<u32>>, cv: Condvar }
//! impl Wake for Slot {
//!     fn wake(&self) {
//!         let _g = self.v.lock().unwrap();
//!         self.cv.notify_all();
//!     }
//! }
//!
//! let slot = Arc::new(Slot { v: Mutex::new(None), cv: Condvar::new() });
//! let (ctx, cancel) = Context::background().with_cancel();
//! cancel.cancel();
//! let w = Arc::downgrade(&slot);
//! let got = ctx.wait(|| w as Weak<dyn Wake>, &slot.v, &slot.cv, |v| v.is_some());
//! assert_eq!(got.err(), Some(Error::Canceled));
//! ```
#![forbid(unsafe_code)]

use std::fmt;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

/// Why a context ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Error {
    /// A [`Canceler`] was called, on this context or an ancestor.
    Canceled,
    /// The deadline of this context or an ancestor passed.
    DeadlineExceeded,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Error::Canceled => "context canceled",
            Error::DeadlineExceeded => "context deadline exceeded",
        })
    }
}

impl std::error::Error for Error {}

/// Something a cancelled context must wake. `wake` must take the mutex the
/// waiter waits under before notifying its condition variable, or a wake-up
/// that lands between the waiter's check and its wait is lost.
pub trait Wake: Send + Sync {
    /// Wakes every thread waiting on this object.
    fn wake(&self);
}

/// A cancellation scope. Clone it freely: clones share the scope.
#[derive(Clone, Default)]
pub struct Context {
    node: Option<Arc<Node>>,
}

struct Node {
    parent: Option<Arc<Node>>,
    deadline: Option<Instant>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    err: Option<Error>,
    next_id: u64,
    wakers: Vec<(u64, Weak<dyn Wake>)>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ends the context it was made with. Dropping it does NOT cancel.
#[derive(Clone)]
pub struct Canceler {
    node: Arc<Node>,
}

impl Canceler {
    /// Ends the context and every context derived from it, waking their
    /// waiters. Calling it again does nothing.
    pub fn cancel(&self) {
        let wakers = {
            let mut s = lock(&self.node.state);
            if s.err.is_some() {
                return;
            }
            s.err = Some(Error::Canceled);
            std::mem::take(&mut s.wakers)
        };
        // Outside the node lock: a waker takes the waiter's lock, and the
        // waiter holds that lock while it registers here.
        for (_, w) in wakers {
            if let Some(w) = w.upgrade() {
                w.wake();
            }
        }
    }
}

impl fmt::Debug for Context {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Context")
            .field("err", &self.err())
            .field("deadline", &self.deadline())
            .finish()
    }
}

impl Context {
    /// The context that never ends. Waiting under it costs nothing extra.
    pub const fn background() -> Self {
        Context { node: None }
    }

    /// A child that also ends when the returned [`Canceler`] is called.
    pub fn with_cancel(&self) -> (Context, Canceler) {
        self.child(None)
    }

    /// A child that also ends at `deadline`.
    pub fn with_deadline(&self, deadline: Instant) -> (Context, Canceler) {
        self.child(Some(deadline))
    }

    /// A child that also ends `timeout` from now.
    pub fn with_timeout(&self, timeout: Duration) -> (Context, Canceler) {
        self.child(Instant::now().checked_add(timeout))
    }

    fn child(&self, deadline: Option<Instant>) -> (Context, Canceler) {
        let node = Arc::new(Node {
            parent: self.node.clone(),
            deadline,
            state: Mutex::new(State::default()),
        });
        (
            Context {
                node: Some(Arc::clone(&node)),
            },
            Canceler { node },
        )
    }

    /// Whether this context can ever end. False only for [`Context::background`].
    pub fn can_end(&self) -> bool {
        self.node.is_some()
    }

    /// Why the context has ended, or `None` while it is live.
    pub fn err(&self) -> Option<Error> {
        let mut now = None;
        let mut n = self.node.as_deref();
        while let Some(node) = n {
            if let Some(e) = lock(&node.state).err {
                return Some(e);
            }
            if let Some(d) = node.deadline
                && *now.get_or_insert_with(Instant::now) >= d
            {
                return Some(Error::DeadlineExceeded);
            }
            n = node.parent.as_deref();
        }
        None
    }

    /// The earliest deadline on this context's chain.
    pub fn deadline(&self) -> Option<Instant> {
        let mut out: Option<Instant> = None;
        let mut n = self.node.as_deref();
        while let Some(node) = n {
            if let Some(d) = node.deadline {
                out = Some(out.map_or(d, |o| o.min(d)));
            }
            n = node.parent.as_deref();
        }
        out
    }

    /// Blocks on `cv` until `ready` holds for the value under `lock`, or until
    /// the context ends. A value that is ready wins over a context that has
    /// ended at the same moment.
    ///
    /// `waker` names the object whose [`Wake::wake`] notifies `cv` under
    /// `lock`; it is asked for only when the context can end.
    pub fn wait<'a, T>(
        &self,
        waker: impl FnOnce() -> Weak<dyn Wake>,
        lock_: &'a Mutex<T>,
        cv: &Condvar,
        mut ready: impl FnMut(&mut T) -> bool,
    ) -> Result<MutexGuard<'a, T>, Error> {
        let mut g = lock(lock_);
        if ready(&mut g) {
            return Ok(g);
        }
        if self.node.is_none() {
            loop {
                g = cv.wait(g).unwrap_or_else(PoisonError::into_inner);
                if ready(&mut g) {
                    return Ok(g);
                }
            }
        }
        // Register before the first check of err, so a cancel between the
        // check and the wait is seen: it must take `lock_` to wake us, and we
        // hold it until the wait releases it.
        let reg = Registration::new(self, waker());
        let deadline = self.deadline();
        loop {
            if let Some(e) = self.err() {
                drop(g);
                drop(reg);
                return Err(e);
            }
            g = match deadline {
                None => cv.wait(g).unwrap_or_else(PoisonError::into_inner),
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    cv.wait_timeout(g, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
            if ready(&mut g) {
                return Ok(g);
            }
        }
    }
}

/// A waker registered on every node of a chain, removed on drop.
struct Registration<'c> {
    ctx: &'c Context,
    ids: Vec<u64>,
}

impl<'c> Registration<'c> {
    fn new(ctx: &'c Context, waker: Weak<dyn Wake>) -> Self {
        let mut ids = Vec::new();
        let mut n = ctx.node.as_deref();
        while let Some(node) = n {
            let mut s = lock(&node.state);
            let id = s.next_id;
            s.next_id += 1;
            s.wakers.push((id, waker.clone()));
            ids.push(id);
            n = node.parent.as_deref();
        }
        Registration { ctx, ids }
    }
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        let mut n = self.ctx.node.as_deref();
        let mut ids = self.ids.iter();
        while let (Some(node), Some(id)) = (n, ids.next()) {
            let mut s = lock(&node.state);
            if let Some(i) = s.wakers.iter().position(|(w, _)| w == id) {
                s.wakers.swap_remove(i);
            }
            n = node.parent.as_deref();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    struct Slot {
        v: Mutex<Option<u32>>,
        cv: Condvar,
    }
    impl Wake for Slot {
        fn wake(&self) {
            let _g = lock(&self.v);
            self.cv.notify_all();
        }
    }
    fn slot() -> Arc<Slot> {
        Arc::new(Slot {
            v: Mutex::new(None),
            cv: Condvar::new(),
        })
    }
    fn wait_on(ctx: &Context, s: &Arc<Slot>) -> Result<u32, Error> {
        let w = Arc::downgrade(s);
        ctx.wait(|| w as Weak<dyn Wake>, &s.v, &s.cv, |v| v.is_some())
            .map(|g| g.unwrap_or_default())
    }

    #[test]
    fn background_never_ends() {
        let c = Context::background();
        assert!(!c.can_end());
        assert_eq!(c.err(), None);
        assert_eq!(c.deadline(), None);
    }

    #[test]
    fn cancel_wakes_a_blocked_waiter() {
        let s = slot();
        let (ctx, cancel) = Context::background().with_cancel();
        let h = {
            let (s, ctx) = (Arc::clone(&s), ctx.clone());
            thread::spawn(move || wait_on(&ctx, &s))
        };
        thread::sleep(Duration::from_millis(20));
        cancel.cancel();
        assert_eq!(h.join().unwrap(), Err(Error::Canceled));
        assert_eq!(lock(&ctx.node.as_ref().unwrap().state).wakers.len(), 0);
    }

    #[test]
    fn parent_cancel_ends_children() {
        let (parent, cancel) = Context::background().with_cancel();
        let (child, _keep) = parent.with_timeout(Duration::from_secs(3600));
        let s = slot();
        let h = {
            let s = Arc::clone(&s);
            thread::spawn(move || wait_on(&child, &s))
        };
        thread::sleep(Duration::from_millis(20));
        cancel.cancel();
        assert_eq!(h.join().unwrap(), Err(Error::Canceled));
    }

    #[test]
    fn child_cancel_does_not_end_parent() {
        let (parent, _p) = Context::background().with_cancel();
        let (child, c) = parent.with_cancel();
        c.cancel();
        assert_eq!(child.err(), Some(Error::Canceled));
        assert_eq!(parent.err(), None);
    }

    #[test]
    fn deadline_ends_the_wait() {
        let (ctx, _c) = Context::background().with_timeout(Duration::from_millis(30));
        let t = Instant::now();
        assert_eq!(wait_on(&ctx, &slot()), Err(Error::DeadlineExceeded));
        assert!(t.elapsed() >= Duration::from_millis(30));
        assert_eq!(ctx.err(), Some(Error::DeadlineExceeded));
    }

    #[test]
    fn earliest_deadline_wins() {
        let now = Instant::now();
        let (a, _) = Context::background().with_deadline(now + Duration::from_secs(5));
        let (b, _) = a.with_deadline(now + Duration::from_secs(9));
        assert_eq!(b.deadline(), Some(now + Duration::from_secs(5)));
    }

    #[test]
    fn a_ready_value_wins_over_an_ended_context() {
        let s = slot();
        *lock(&s.v) = Some(5);
        let (ctx, c) = Context::background().with_cancel();
        c.cancel();
        assert_eq!(wait_on(&ctx, &s), Ok(5));
    }

    #[test]
    fn value_arrival_wakes_the_waiter() {
        let s = slot();
        let (ctx, _c) = Context::background().with_cancel();
        let h = {
            let s = Arc::clone(&s);
            thread::spawn(move || wait_on(&ctx, &s))
        };
        thread::sleep(Duration::from_millis(10));
        *lock(&s.v) = Some(9);
        s.cv.notify_all();
        assert_eq!(h.join().unwrap(), Ok(9));
    }

    #[test]
    fn cancel_is_idempotent() {
        let (ctx, c) = Context::background().with_cancel();
        c.cancel();
        c.cancel();
        assert_eq!(ctx.err(), Some(Error::Canceled));
    }
}
