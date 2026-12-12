// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Deferred values that can be started early.
//!
//! A lazy value computes at most once, on demand. Nothing is computed until
//! something forces it, and then the forcing caller waits the full cost. This
//! crate adds the missing half: [`Value::start`] begins the computation in the
//! background without forcing it, so by the time a caller needs the value the
//! work may already be done.
//!
//! ```
//! use runi_context::Context;
//! use runi_lazy::Value;
//!
//! let ctx = Context::background();
//! let v: Value<String, ()> = Value::new(|_ctx| Ok("report".to_string()));
//! v.start(&ctx); // returns immediately; work proceeds on its own thread
//! // ... do other things ...
//! assert_eq!(v.get(&ctx).as_deref(), Ok("report"));
//! ```
//!
//! Laziness decides WHETHER work happens. Starting decides WHEN. A value that
//! is never needed is never computed, while the values you know you will need
//! are already in flight.
//!
//! # Why not `std::sync::OnceLock` / `LazyLock`
//!
//! They cover compute-once well; use them if that is all you need. This crate
//! adds three things: a [`Context`] on [`Value::get`], so a caller can stop
//! waiting without stopping the computation others also wait on; speculative
//! start; and composition with [`Value::map`] and [`Value::then`], so an
//! expensive dependency is computed once and shared by everything downstream.
//!
//! # Errors and panics
//!
//! A function returning an error is still memoised: the error is the value,
//! and every caller sees it. A panic in the function is caught and returned to
//! every caller as [`Error::Panicked`], rather than taking down whichever thread
//! happened to force the value.
//!
//! # Threads and parallelism
//!
//! [`Value::start`] runs the function on a new thread. [`Value::get`] on a
//! value nobody has started runs it on the calling thread when the context
//! can never end ([`Context::background`]), and on a new thread otherwise, so
//! a cancellable caller can always stop waiting. Reading a resolved value is a
//! single atomic load and a clone, with no lock: any number of threads can
//! read one value at once without contending.
#![forbid(unsafe_code)]

use std::any::Any;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use runi_context::{Context, Wake};

/// Why a value has no result for this caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error<E> {
    /// The function (or one upstream of a [`Value::map`] or [`Value::then`])
    /// returned this error.
    Failed(E),
    /// The caller's context ended while it waited. The evaluation carries on,
    /// and a later [`Value::get`] can still see its result. Inside a
    /// composition the context of the evaluation ended, and that IS memoised,
    /// as in Go.
    Canceled(runi_context::Error),
    /// The function panicked with this message (Go: `ErrPanic`).
    Panicked(String),
}

impl<E: fmt::Display> fmt::Display for Error<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Failed(e) => e.fmt(f),
            Error::Canceled(e) => e.fmt(f),
            Error::Panicked(m) => write!(f, "lazy: function panicked: {m}"),
        }
    }
}

impl<E: fmt::Debug + fmt::Display> std::error::Error for Error<E> {}

type Task<T, E> = Box<dyn FnOnce(&Context) -> Result<T, Error<E>> + Send>;

struct Inner<T, E> {
    result: OnceLock<Result<T, Error<E>>>,
    /// The function, until something starts it.
    task: Mutex<Option<Task<T, E>>>,
    cv: Condvar,
}

impl<T: Send + Sync, E: Send + Sync> Wake for Inner<T, E> {
    fn wake(&self) {
        let _g = lock(&self.task);
        self.cv.notify_all();
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn panic_message(p: &(dyn Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_owned()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

impl<T, E> Inner<T, E> {
    fn run(&self, task: Task<T, E>, ctx: &Context) {
        let r = catch_unwind(AssertUnwindSafe(|| task(ctx)))
            .unwrap_or_else(|p| Err(Error::Panicked(panic_message(&*p))));
        let _ = self.result.set(r);
        // Under the lock, so a waiter between its check and its wait is woken.
        let _g = lock(&self.task);
        self.cv.notify_all();
    }
}

/// A deferred computation evaluated at most once. Clones share the one
/// evaluation.
pub struct Value<T, E> {
    inner: Arc<Inner<T, E>>,
}

impl<T, E> Clone for Value<T, E> {
    fn clone(&self) -> Self {
        Value {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<T, E> fmt::Debug for Value<T, E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Value")
            .field("resolved", &self.inner.result.get().is_some())
            .finish()
    }
}

impl<T, E> Value<T, E>
where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
{
    /// A value that will call `f` at most once. `f` is not called until
    /// [`Value::start`] or [`Value::get`], and receives the context of
    /// whichever call first triggers evaluation.
    pub fn new(f: impl FnOnce(&Context) -> Result<T, E> + Send + 'static) -> Self {
        Self::from_task(Box::new(move |ctx| f(ctx).map_err(Error::Failed)))
    }

    fn from_task(task: Task<T, E>) -> Self {
        Value {
            inner: Arc::new(Inner {
                result: OnceLock::new(),
                task: Mutex::new(Some(task)),
                cv: Condvar::new(),
            }),
        }
    }

    /// An already-resolved value (Go: `Of`).
    pub fn of(v: T) -> Self {
        let result = OnceLock::new();
        let _ = result.set(Ok(v));
        Value {
            inner: Arc::new(Inner {
                result,
                task: Mutex::new(None),
                cv: Condvar::new(),
            }),
        }
    }

    fn claim(&self) -> Option<Task<T, E>> {
        if self.inner.result.get().is_some() {
            return None;
        }
        lock(&self.inner.task).take()
    }

    fn spawn(&self, task: Task<T, E>, ctx: &Context) {
        let inner = Arc::clone(&self.inner);
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("runi-lazy".into())
            .spawn(move || inner.run(task, &ctx));
        if let Err(e) = spawned {
            let _ = self.inner.result.set(Err(Error::Panicked(format!(
                "could not start a thread: {e}"
            ))));
            let _g = lock(&self.inner.task);
            self.inner.cv.notify_all();
        }
    }

    /// Begins evaluation on a background thread if it has not begun, and
    /// returns immediately. Calling it again is harmless.
    pub fn start(&self, ctx: &Context) {
        if let Some(task) = self.claim() {
            self.spawn(task, ctx);
        }
    }

    /// Returns the result, evaluating it if necessary and waiting if another
    /// caller is already evaluating it.
    ///
    /// If `ctx` ends while waiting, returns [`Error::Canceled`], but the
    /// evaluation continues: a cancelled `get` does not poison the value.
    pub fn get(&self, ctx: &Context) -> Result<T, Error<E>> {
        if let Some(r) = self.inner.result.get() {
            return r.clone();
        }
        if let Some(task) = self.claim() {
            if ctx.can_end() {
                self.spawn(task, ctx);
            } else {
                // Nobody can stop waiting, so a thread would only add latency.
                self.inner.run(task, ctx);
            }
        }
        let inner = &self.inner;
        let w = &self.inner;
        match ctx.wait(
            || Arc::downgrade(w) as Weak<dyn Wake>,
            &inner.task,
            &inner.cv,
            |_| inner.result.get().is_some(),
        ) {
            Ok(_g) => inner
                .result
                .get()
                .cloned()
                .unwrap_or_else(|| Err(Error::Panicked("lazy: woken without a result".into()))),
            Err(e) => Err(Error::Canceled(e)),
        }
    }

    /// Whether the value is ready, without evaluating or waiting.
    pub fn resolved(&self) -> bool {
        self.inner.result.get().is_some()
    }

    /// A value that applies `f` to this one's result, without forcing it.
    ///
    /// The returned value is itself lazy, and several maps over the same
    /// source share ONE evaluation of it.
    pub fn map<B>(&self, f: impl FnOnce(T) -> B + Send + 'static) -> Value<B, E>
    where
        B: Clone + Send + Sync + 'static,
    {
        let src = self.clone();
        Value::from_task(Box::new(move |ctx| src.get(ctx).map(f)))
    }

    /// Chains a second deferred computation onto this one: [`Value::map`] for
    /// functions that can themselves fail.
    pub fn then<B>(
        &self,
        f: impl FnOnce(&Context, T) -> Result<B, E> + Send + 'static,
    ) -> Value<B, E>
    where
        B: Clone + Send + Sync + 'static,
    {
        let src = self.clone();
        Value::from_task(Box::new(move |ctx| {
            let a = src.get(ctx)?;
            f(ctx, a).map_err(Error::Failed)
        }))
    }
}

/// Starts every value, then waits for all of them, returning each result in
/// order. Starting them all first is the point: n values that each take t
/// resolve in about t rather than n·t.
///
/// Go's `All` returns the values with zero values in failed slots plus the
/// first error; here every slot carries its own result. See [`try_all`].
pub fn all<T, E>(ctx: &Context, vs: &[Value<T, E>]) -> Vec<Result<T, Error<E>>>
where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
{
    for v in vs {
        v.start(ctx);
    }
    vs.iter().map(|v| v.get(ctx)).collect()
}

/// [`all`], reduced to the values or the first error in order. Every value is
/// still waited for, as in Go: the others may be shared with other callers.
pub fn try_all<T, E>(ctx: &Context, vs: &[Value<T, E>]) -> Result<Vec<T>, Error<E>>
where
    T: Clone + Send + Sync + 'static,
    E: Clone + Send + Sync + 'static,
{
    all(ctx, vs).into_iter().collect()
}
