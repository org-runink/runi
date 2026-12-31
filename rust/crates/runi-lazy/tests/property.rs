// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! lazy's contract is "at most once, whoever asks", stated over many callers
//! and many runs rather than over one hand-written race.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use runi_context::Context;
use runi_lazy::{Error, Value, all};

struct Rng(u64);
impl Rng {
    fn new(a: u64, b: u64) -> Self {
        Rng(a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b)
    }
    fn n(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
}

fn bg() -> Context {
    Context::background()
}

// ports property_test.go: TestPropertyConcurrentGettersEvaluateOnce. 60
// rounds rather than Go's 300: each round spawns up to 65 OS threads.
#[test]
fn property_concurrent_getters_evaluate_once() {
    let mut r = Rng::new(141, 142);
    for _ in 0..60 {
        let callers = 2 + r.n(64);
        let ran = Arc::new(AtomicI64::new(0));
        let c = ran.clone();
        let v: Value<i32, ()> = Value::new(move |_| {
            c.fetch_add(1, Ordering::SeqCst);
            Ok(99)
        });
        let release = Barrier::new(callers);
        let got: Vec<_> = thread::scope(|sc| {
            let hs: Vec<_> = (0..callers)
                .map(|_| {
                    sc.spawn(|| {
                        release.wait();
                        v.get(&bg())
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(ran.load(Ordering::SeqCst), 1, "{callers} callers");
        assert!(got.iter().all(|g| *g == Ok(99)));
    }
}

// ports property_test.go: TestPropertyMapChainsStayUnevaluated
#[test]
fn property_map_chains_stay_unevaluated() {
    let mut r = Rng::new(143, 144);
    for _ in 0..2000 {
        let ran = Arc::new(AtomicI64::new(0));
        let c = ran.clone();
        let v: Value<usize, ()> = Value::new(move |_| {
            c.fetch_add(1, Ordering::SeqCst);
            Ok(1)
        });
        let depth = 1 + r.n(8);
        let mut cur = v;
        for _ in 0..depth {
            cur = cur.map(|x| x + 1);
        }
        assert_eq!(
            ran.load(Ordering::SeqCst),
            0,
            "a chain of {depth} evaluated early"
        );
        assert_eq!(cur.get(&bg()), Ok(1 + depth));
        assert_eq!(ran.load(Ordering::SeqCst), 1);
    }
}

// ports property_test.go: TestPropertyMapComposes
#[test]
fn property_map_composes() {
    let mut r = Rng::new(145, 146);
    for _ in 0..2000 {
        let x = r.n(1000);
        let (a, b) = (r.n(10) + 1, r.n(10) + 1);
        let ran = Arc::new(AtomicI64::new(0));
        let c = ran.clone();
        let src: Value<usize, ()> = Value::new(move |_| {
            c.fetch_add(1, Ordering::SeqCst);
            Ok(x)
        });
        let stepwise = src.map(move |v| v * a).map(move |v| v + b).get(&bg());
        let fused = Value::<usize, ()>::new(move |_| Ok(x))
            .map(move |v| v * a + b)
            .get(&bg());
        assert_eq!(stepwise, fused);
        assert_eq!(ran.load(Ordering::SeqCst), 1);
    }
}

// ports property_test.go: TestPropertyAnErrorIsMemoisedToo
#[test]
fn property_an_error_is_memoised_too() {
    let mut r = Rng::new(147, 148);
    for _ in 0..2000 {
        let ran = Arc::new(AtomicI64::new(0));
        let c = ran.clone();
        let v: Value<i32, &'static str> = Value::new(move |_| {
            c.fetch_add(1, Ordering::SeqCst);
            Err("boom")
        });
        for _ in 0..1 + r.n(5) {
            assert_eq!(v.get(&bg()), Err(Error::Failed("boom")));
        }
        assert_eq!(ran.load(Ordering::SeqCst), 1);
    }
}

// ports property_test.go: TestPropertyAllIsOrderedAndComplete (500 rounds
// rather than 2000: all() starts one thread per value).
#[test]
fn property_all_is_ordered_and_complete() {
    let mut r = Rng::new(149, 150);
    for _ in 0..500 {
        let n = r.n(12);
        let fail_at = if n > 0 && r.n(3) == 0 {
            Some(r.n(n))
        } else {
            None
        };
        let vs: Vec<Value<usize, &'static str>> = (0..n)
            .map(|j| {
                if Some(j) == fail_at {
                    Value::new(|_| Err("boom"))
                } else {
                    Value::new(move |_| Ok(j * 10))
                }
            })
            .collect();
        let got = all(&bg(), &vs);
        assert_eq!(got.len(), n);
        for (j, g) in got.iter().enumerate() {
            if Some(j) == fail_at {
                assert_eq!(*g, Err(Error::Failed("boom")));
            } else {
                assert_eq!(*g, Ok(j * 10));
            }
        }
    }
}
