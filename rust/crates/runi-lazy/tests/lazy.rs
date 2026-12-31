// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use runi_context::Context;
use runi_lazy::{Error, Value, all, try_all};

fn bg() -> Context {
    Context::background()
}

/// A one-shot gate, Go's `close(ch)`, shareable into 'static closures.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, Condvar)>);
impl Gate {
    fn open(&self) {
        *self.0.0.lock().unwrap() = true;
        self.0.1.notify_all();
    }
    fn wait(&self) {
        let mut g = self.0.0.lock().unwrap();
        while !*g {
            g = self.0.1.wait(g).unwrap();
        }
    }
}

fn counter() -> Arc<AtomicI32> {
    Arc::new(AtomicI32::new(0))
}

// ports lazy_test.go: TestEvaluatesAtMostOnce
#[test]
fn evaluates_at_most_once() {
    let n = counter();
    let c = n.clone();
    let v: Value<i32, ()> = Value::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        Ok(7)
    });
    for _ in 0..5 {
        assert_eq!(v.get(&bg()), Ok(7));
    }
    assert_eq!(n.load(Ordering::SeqCst), 1);
}

// ports lazy_test.go: TestNotEvaluatedUntilForced
#[test]
fn not_evaluated_until_forced() {
    let n = counter();
    let c = n.clone();
    let v: Value<i32, ()> = Value::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        Ok(1)
    });
    let _ = v.map(|i| i * 2);
    thread::sleep(Duration::from_millis(20));
    assert_eq!(
        n.load(Ordering::SeqCst),
        0,
        "evaluated without being forced"
    );
    assert!(!v.resolved());
}

// ports lazy_test.go: TestStartLowersLatency
#[test]
fn start_lowers_latency() {
    const WORK: Duration = Duration::from_millis(120);
    let mk = || -> Value<i32, ()> {
        Value::new(|_| {
            thread::sleep(WORK);
            Ok(1)
        })
    };
    let cold = mk();
    let t0 = Instant::now();
    let _ = cold.get(&bg());
    let cold_wait = t0.elapsed();

    let warm = mk();
    warm.start(&bg());
    thread::sleep(WORK + Duration::from_millis(30));
    let t1 = Instant::now();
    let _ = warm.get(&bg());
    let warm_wait = t1.elapsed();

    eprintln!("Get latency: cold {cold_wait:?}, pre-started {warm_wait:?}");
    assert!(warm_wait <= WORK / 4, "pre-started get took {warm_wait:?}");
    assert!(cold_wait >= WORK, "cold get took {cold_wait:?}");
}

// ports lazy_test.go: TestConcurrentGettersShareOneEvaluation
#[test]
fn concurrent_getters_share_one_evaluation() {
    let n = counter();
    let release = Gate::default();
    let (c, r) = (n.clone(), release.clone());
    let v: Value<i32, ()> = Value::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        r.wait();
        Ok(3)
    });
    thread::scope(|sc| {
        for _ in 0..32 {
            sc.spawn(|| assert_eq!(v.get(&bg()), Ok(3)));
        }
        thread::sleep(Duration::from_millis(30));
        release.open();
    });
    assert_eq!(n.load(Ordering::SeqCst), 1);
}

// ports lazy_test.go: TestCancelledGetDoesNotPoisonTheValue
#[test]
fn cancelled_get_does_not_poison_the_value() {
    let release = Gate::default();
    let r = release.clone();
    let v: Value<i32, ()> = Value::new(move |_| {
        r.wait();
        Ok(9)
    });
    let (ctx, cancel) = bg().with_cancel();
    let canceller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        cancel.cancel();
    });
    assert_eq!(
        v.get(&ctx),
        Err(Error::Canceled(runi_context::Error::Canceled))
    );
    canceller.join().unwrap();
    release.open();
    assert_eq!(v.get(&bg()), Ok(9));
}

// ports lazy_test.go: TestErrorIsMemoised
#[test]
fn error_is_memoised() {
    let n = counter();
    let c = n.clone();
    let v: Value<i32, String> = Value::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        Err("boom".into())
    });
    for _ in 0..3 {
        assert_eq!(v.get(&bg()), Err(Error::Failed("boom".into())));
    }
    assert_eq!(n.load(Ordering::SeqCst), 1, "one evaluation, not a retry");
}

// ports lazy_test.go: TestPanicBecomesAnError
#[test]
fn panic_becomes_an_error() {
    let v: Value<i32, ()> = Value::new(|_| panic!("kaboom"));
    let e = v.get(&bg());
    assert_eq!(e, Err(Error::Panicked("kaboom".into())));
    assert_eq!(v.get(&bg()), e, "every caller sees it");
    // The same through a started (threaded) evaluation.
    let w: Value<i32, ()> = Value::new(|_| panic!("{}", String::from("on a thread")));
    w.start(&bg());
    assert_eq!(w.get(&bg()), Err(Error::Panicked("on a thread".into())));
}

// ports lazy_test.go: TestMapSharesOneSourceEvaluation
#[test]
fn map_shares_one_source_evaluation() {
    let n = counter();
    let c = n.clone();
    let src: Value<i32, ()> = Value::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        Ok(10)
    });
    let a = src.map(|i| i + 1);
    let b = src.map(|i| i * 2);
    assert_eq!((a.get(&bg()), b.get(&bg())), (Ok(11), Ok(20)));
    assert_eq!(n.load(Ordering::SeqCst), 1);
}

// ports lazy_test.go: TestThenPropagatesError
#[test]
fn then_propagates_error() {
    let src: Value<i32, String> = Value::new(|_| Err("boom".into()));
    let ran = counter();
    let r = ran.clone();
    let chained = src.then(move |_, _| {
        r.fetch_add(1, Ordering::SeqCst);
        Ok(String::new())
    });
    assert_eq!(chained.get(&bg()), Err(Error::Failed("boom".into())));
    assert_eq!(
        ran.load(Ordering::SeqCst),
        0,
        "downstream ran despite an upstream error"
    );
}

// ports lazy_test.go: TestAllRunsConcurrently. Each value blocks until all
// n have started, so a sequential All deadlocks instead of running slowly;
// the timeouts are backstops, not the assertion.
#[test]
fn all_runs_concurrently() {
    const N: usize = 5;
    let state = Arc::new(Mutex::new((0usize, 0usize))); // in flight, peak
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let release = Gate::default();
    let vs: Vec<Value<i32, ()>> = (0..N)
        .map(|_| {
            let (st, tx, rel) = (state.clone(), started_tx.clone(), release.clone());
            Value::new(move |_| {
                {
                    let mut s = st.lock().unwrap();
                    s.0 += 1;
                    s.1 = s.1.max(s.0);
                }
                tx.send(()).unwrap();
                rel.wait();
                st.lock().unwrap().0 -= 1;
                Ok(1)
            })
        })
        .collect();
    let (done_tx, done_rx) = mpsc::channel();
    let runner = {
        let vs = vs.clone();
        thread::spawn(move || done_tx.send(try_all(&bg(), &vs)).unwrap())
    };
    for i in 0..N {
        if started_rx.recv_timeout(Duration::from_secs(10)).is_err() {
            let peak = state.lock().unwrap().1;
            release.open();
            panic!("only {i} of {N} values started (peak {peak}): All is sequential");
        }
    }
    release.open();
    let out = done_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("All did not return after every value was released")
        .expect("All failed");
    runner.join().unwrap();
    assert_eq!(out.len(), N);
    assert_eq!(state.lock().unwrap().1, N, "peak concurrency");
}

// ports lazy_test.go: TestOfIsAlreadyResolved
#[test]
fn of_is_already_resolved() {
    let v: Value<i32, ()> = Value::of(42);
    assert!(v.resolved());
    assert_eq!(v.get(&bg()), Ok(42));
}

// ports edgecases_test.go: TestMapPropagatesSourceError
#[test]
fn map_propagates_source_error() {
    let src: Value<i32, String> = Value::new(|_| Err("boom".into()));
    let mapped = src.map(|_| -> String { panic!("the mapping must not run") });
    assert_eq!(mapped.get(&bg()), Err(Error::Failed("boom".into())));
}

// ports edgecases_test.go: TestThenRunsOnSuccessAndCanFailItself
#[test]
fn then_runs_on_success_and_can_fail_itself() {
    let src: Value<i32, String> = Value::new(|_| Ok(21));
    assert_eq!(src.then(|_, v| Ok(v * 2)).get(&bg()), Ok(42));
    let failing = src.then(|_, _| -> Result<i32, String> { Err("second stage failed".into()) });
    assert_eq!(
        failing.get(&bg()),
        Err(Error::Failed("second stage failed".into()))
    );
}

// ports edgecases_test.go: TestAllReturnsTheFirstErrorAndStillFillsTheRest.
// Deviation: every slot carries its own Result rather than a zero value, and
// try_all gives Go's "first error".
#[test]
fn all_returns_the_first_error_and_still_fills_the_rest() {
    let vs: Vec<Value<i32, String>> = vec![
        Value::new(|_| Ok(1)),
        Value::new(|_| Err("boom".into())),
        Value::new(|_| Ok(3)),
    ];
    let out = all(&bg(), &vs);
    assert_eq!(out, vec![Ok(1), Err(Error::Failed("boom".into())), Ok(3)]);
    assert_eq!(try_all(&bg(), &vs), Err(Error::Failed("boom".into())));
}

// ports edgecases_test.go: TestAllOfNothing
#[test]
fn all_of_nothing() {
    let none: Vec<Value<i32, ()>> = vec![];
    assert_eq!(try_all(&bg(), &none), Ok(vec![]));
    assert!(all(&bg(), &none).is_empty());
}

// ports edgecases_test.go: TestMapChainsOntoMap
#[test]
fn map_chains_onto_map() {
    let src: Value<i32, ()> = Value::new(|_| Ok(2));
    assert_eq!(src.map(|v| v * 10).map(|v| v + 1).get(&bg()), Ok(21));
}

// Rust addition: reading one resolved value from every core at once.
#[test]
fn resolved_reads_scale_without_contention() {
    let v: Value<Arc<String>, ()> = Value::of(Arc::new("x".into()));
    let cores = thread::available_parallelism().map_or(2, usize::from);
    thread::scope(|sc| {
        for _ in 0..cores {
            sc.spawn(|| {
                for _ in 0..10_000 {
                    assert_eq!(v.get(&bg()).unwrap().as_str(), "x");
                }
            });
        }
    });
}

#[test]
fn value_is_send_and_sync() {
    fn assert<T: Send + Sync>() {}
    assert::<Value<String, String>>();
}

// ports example_test.go: Example
#[test]
fn example() {
    let calls = counter();
    let c = calls.clone();
    let report: Value<String, ()> = Value::new(move |_| {
        c.fetch_add(1, Ordering::SeqCst);
        Ok("42 orders shipped".into())
    });
    let mut out = format!("resolved: {}\n", report.resolved());
    report.start(&bg());
    let a = report.get(&bg()).unwrap();
    let b = report.get(&bg()).unwrap();
    out += &format!("{a} / {b} / calls: {}", calls.load(Ordering::SeqCst));
    assert_eq!(
        out,
        "resolved: false\n42 orders shipped / 42 orders shipped / calls: 1"
    );
}

// ports example_test.go: ExampleThen
#[test]
fn example_then() {
    let doc: Value<String, ()> = Value::new(|_| Ok("sensor 7 reported a fault".into()));
    let words = doc.map(|s| s.split_whitespace().count());
    let upper = doc.then(|_, s| Ok(s.to_uppercase()));
    let got = try_all(&bg(), &[words, upper.map(|s| s.len())]);
    assert_eq!(format!("{got:?}"), "Ok([5, 25])");
}
