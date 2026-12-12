// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! A cancellation context: Go's `context.Context`, reduced to what a phase
//! needs — a deadline that never outlives its parent, explicit cancellation,
//! and the reason it ended.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Why a [`Ctx`] is done.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CtxError {
    /// It was cancelled, or its parent was, before its deadline.
    Canceled,
    /// Its deadline, or its parent's, passed.
    DeadlineExceeded,
}

impl fmt::Display for CtxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CtxError::Canceled => "context canceled",
            CtxError::DeadlineExceeded => "context deadline exceeded",
        })
    }
}

impl std::error::Error for CtxError {}

#[derive(Debug)]
struct Inner {
    deadline: Option<Instant>,
    cancelled: AtomicBool,
    cancelled_at: OnceLock<Instant>,
    parent: Option<Ctx>,
}

/// A deadline and a cancellation flag, shared by its clones and inherited
/// by its children. Cooperative: work reads [`err`](Ctx::err) or
/// [`deadline`](Ctx::deadline) and stops itself; nothing is interrupted.
/// `Send + Sync`; cloning is a reference count.
#[derive(Clone, Debug)]
pub struct Ctx(Arc<Inner>);

impl Ctx {
    /// A context with no deadline that is never cancelled unless asked.
    pub fn background() -> Ctx {
        Ctx(Arc::new(Inner {
            deadline: None,
            cancelled: AtomicBool::new(false),
            cancelled_at: OnceLock::new(),
            parent: None,
        }))
    }

    /// A child that is done at `at` or when `self` is, whichever is first.
    pub fn with_deadline(&self, at: Instant) -> Ctx {
        let deadline = Some(self.deadline().map_or(at, |p| p.min(at)));
        Ctx(Arc::new(Inner {
            deadline,
            cancelled: AtomicBool::new(false),
            cancelled_at: OnceLock::new(),
            parent: Some(self.clone()),
        }))
    }

    /// A child that is done `d` from now or when `self` is.
    pub fn with_timeout(&self, d: Duration) -> Ctx {
        match Instant::now().checked_add(d) {
            Some(at) => self.with_deadline(at),
            // Past the end of the clock: no deadline of its own.
            None => self.child(),
        }
    }

    /// A child that is done when cancelled or when `self` is.
    pub fn child(&self) -> Ctx {
        Ctx(Arc::new(Inner {
            deadline: self.deadline(),
            cancelled: AtomicBool::new(false),
            cancelled_at: OnceLock::new(),
            parent: Some(self.clone()),
        }))
    }

    /// Cancels this context and every child of it. Idempotent.
    pub fn cancel(&self) {
        let _ = self.0.cancelled_at.set(Instant::now());
        self.0.cancelled.store(true, Ordering::Release);
    }

    /// The instant it is done by, inherited from its parent when earlier.
    pub fn deadline(&self) -> Option<Instant> {
        self.0.deadline
    }

    /// `None` while live; otherwise why it is done.
    pub fn err(&self) -> Option<CtxError> {
        let now = Instant::now();
        let expired = self.0.deadline.filter(|d| now >= *d);
        if self.0.cancelled.load(Ordering::Acquire) {
            // Whichever came first, as Go reports it.
            return match (expired, self.0.cancelled_at.get()) {
                (Some(d), Some(c)) if d <= *c => Some(CtxError::DeadlineExceeded),
                _ => Some(CtxError::Canceled),
            };
        }
        if expired.is_some() {
            return Some(CtxError::DeadlineExceeded);
        }
        self.0.parent.as_ref().and_then(Ctx::err)
    }

    /// Whether it is done.
    pub fn is_done(&self) -> bool {
        self.err().is_some()
    }
}
