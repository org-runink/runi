// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

// ports backoff_test.go: TestNewBackoffInvalid
// Go's `NoJitter + 1` row cannot be written: Jitter is an enum. Its Rust form,
// a discriminant past the last mode, is refused by `Jitter::try_from`
// (nojitter.rs).
#[test]
fn new_backoff_invalid() {
    let src = || Some(Pcg::new(1, 2));
    let ns = Duration::from_nanos;
    for (j, base, cap, s) in [
        (Jitter::Full, ns(0), ns(1), src()),
        (Jitter::Full, ns(-1), ns(1), src()),
        (Jitter::Decorrelated, ns(2), ns(1), src()),
        (Jitter::Full, ns(1), ns(1), None),
    ] {
        assert!(
            Backoff::new(j, base, cap, s).is_err(),
            "Backoff::new({j}, {base}, {cap}) accepted"
        );
    }
}

// ports backoff_test.go: TestJitterString
#[test]
fn jitter_string() {
    for (j, want) in [
        (Jitter::Full, "full"),
        (Jitter::Decorrelated, "decorrelated"),
        (Jitter::None, "none"),
    ] {
        assert_eq!(j.to_string(), want);
    }
    assert!(Jitter::try_from(9u8).is_err(), "Jitter(9) exists");
}

/// Lemire's method written out in 128-bit integers: x·n split into its high
/// and low words, rejecting x when the low word is below 2⁶⁴ mod n.
fn ref_below(src: &mut Pcg, n: u64) -> u64 {
    let n = u128::from(n);
    let thresh = (1u128 << 64) % n;
    loop {
        let p = u128::from(src.uint64()) * n;
        if p % (1u128 << 64) >= thresh {
            return (p >> 64) as u64;
        }
    }
}

/// min(cap, base·2ⁿ) without overflow.
pub(crate) fn ref_ceiling(base: i64, cap: i64, n: usize) -> i64 {
    if n >= 64 {
        return cap;
    }
    let c = (base as u128) << n;
    if c > cap as u128 { cap } else { c as i64 }
}

/// Brooker's two formulas, literally, drawing from a second source seeded the
/// same.
pub(crate) fn ref_backoff(j: Jitter, base: i64, cap: i64, mut src: Pcg, n: usize) -> Vec<i64> {
    let mut out = Vec::with_capacity(n);
    let mut sleep = base;
    for i in 0..n {
        if j == Jitter::Full {
            let hi = ref_ceiling(base, cap, i);
            out.push(ref_below(&mut src, hi as u64 + 1) as i64);
        } else {
            let hi = (i128::from(sleep) * 3).min(i128::from(i64::MAX)) as i64;
            let d = base + ref_below(&mut src, (hi - base) as u64 + 1) as i64;
            sleep = cap.min(d);
            out.push(sleep);
        }
    }
    out
}

// ports backoff_test.go: TestBackoffMatchesReference
#[test]
fn backoff_matches_reference() {
    for (base, cap) in [
        (1_000_000, 1_000_000_000),
        (100_000_000, 100_000_000),
        (1, i64::MAX),
        (3, 1 << 40),
        (i64::MAX / 2, i64::MAX),
    ] {
        for j in [Jitter::Full, Jitter::Decorrelated] {
            for seed in 0..5u64 {
                let mut b = must_backoff(
                    j,
                    Duration::from_nanos(base),
                    Duration::from_nanos(cap),
                    seed,
                );
                let want = ref_backoff(
                    j,
                    base,
                    cap,
                    Pcg::new(seed, seed ^ 0x9e37_79b9_7f4a_7c15),
                    100,
                );
                for (n, &w) in want.iter().enumerate() {
                    let ceil = b.ceiling().as_nanos();
                    let d = b.next().as_nanos();
                    assert_eq!(d, w, "{j} base {base} cap {cap} seed {seed} attempt {n}");
                    let (lo, hi) = if j == Jitter::Decorrelated {
                        (base, cap)
                    } else {
                        (0, ref_ceiling(base, cap, n))
                    };
                    assert!(
                        d >= lo && d <= hi && d <= ceil,
                        "{j} attempt {n}: {d} outside [{lo}, {hi}] or above {ceil}"
                    );
                    assert_eq!(b.attempt(), n as i64 + 1);
                }
            }
        }
    }
}

// ports backoff_test.go: TestBackoffCeiling
#[test]
fn backoff_ceiling() {
    let ns = Duration::from_nanos;
    let mut b = must_backoff(Jitter::Full, ns(10), ns(1000), 1);
    for (n, want) in [10, 20, 40, 80, 160, 320, 640, 1000, 1000]
        .into_iter()
        .enumerate()
    {
        assert_eq!(b.ceiling(), ns(want), "attempt {n}");
        b.next();
    }
    b.attempt = i64::MAX;
    assert_eq!(b.ceiling(), ns(1000), "ceiling at the last attempt");
    b.next();
    assert_eq!(
        b.attempt(),
        i64::MAX,
        "attempt does not stop at the maximum"
    );
    let mut d = must_backoff(Jitter::Decorrelated, ns(10), ns(1000), 1);
    assert_eq!(d.ceiling(), ns(30));
    d.prev = ns(333);
    assert_eq!(d.ceiling(), ns(999), "ceiling below the cap");
    d.prev = ns(334);
    assert_eq!(d.ceiling(), ns(1000), "ceiling at the cap");
    assert!(d.base() == ns(10) && d.cap() == ns(1000));
}

// ports backoff_test.go: TestBackoffUniform
// A chi-squared test on [0, 7] ns over 80 000 draws, at the 0.1% level for 7
// degrees of freedom (24.32).
#[test]
fn backoff_uniform() {
    let mut b = must_backoff(
        Jitter::Full,
        Duration::from_nanos(7),
        Duration::from_nanos(7),
        42,
    );
    let mut count = [0u32; 8];
    const DRAWS: u32 = 80_000;
    for _ in 0..DRAWS {
        count[b.next().as_nanos() as usize] += 1;
    }
    let e = f64::from(DRAWS) / 8.0;
    let chi: f64 = count.iter().map(|&c| (f64::from(c) - e).powi(2) / e).sum();
    assert!(
        chi <= 24.32,
        "chi-squared {chi:.1} over 7 degrees of freedom: {count:?}"
    );
}

// ports backoff_test.go: TestBackoffDeterministic
#[test]
fn backoff_deterministic() {
    let mut a = must_backoff(
        Jitter::Decorrelated,
        Duration::MILLISECOND,
        Duration::MINUTE,
        7,
    );
    let mut b = must_backoff(
        Jitter::Decorrelated,
        Duration::MILLISECOND,
        Duration::MINUTE,
        7,
    );
    let mut first = Vec::new();
    for _ in 0..20 {
        let (x, y) = (a.next(), b.next());
        assert_eq!(x, y, "same seed, different delays");
        first.push(x);
    }
    a.reset();
    assert!(a.attempt() == 0 && a.prev == Duration::MILLISECOND, "reset");
    let same = first.iter().filter(|&&f| a.next() == f).count();
    assert_ne!(same, 20, "reset rewound the source");
}

/// Returns its values in order, then repeats the last.
struct Fixed {
    v: Vec<u64>,
    i: usize,
}

impl Source for Fixed {
    fn uint64(&mut self) -> u64 {
        let x = self.v[self.i.min(self.v.len() - 1)];
        self.i += 1;
        x
    }
}

// ports backoff_test.go: TestBelowRejects
#[test]
fn below_rejects() {
    // For n = 3, 2⁶⁴ mod 3 = 1, so x = 0 (low word 0) is rejected.
    let mut src = Fixed {
        v: vec![0, u64::MAX],
        i: 0,
    };
    assert_eq!((below(&mut src, 3), src.i), (2, 2));
    // A low word of n or more is kept at once.
    let mut src = Fixed {
        v: vec![u64::MAX / 3 * 2],
        i: 0,
    }; // low word 2⁶⁴−2
    assert_eq!((below(&mut src, 3), src.i), (1, 1));
    // A low word in [1, 3) is below n but not below the threshold: kept.
    let mut src = Fixed {
        v: vec![u64::MAX / 3 + 1],
        i: 0,
    }; // x·3 = 2⁶⁴ + 2
    assert_eq!((below(&mut src, 3), src.i), (1, 1));
    // A power of two never rejects: 2⁶⁴ mod n = 0.
    for _ in 0..100 {
        let mut src = Pcg::new(1, 1);
        assert!(below(&mut src, 1 << 10) < 1 << 10, "out of range");
    }
    // Go: a *rand.Rand is a source too. Rust: a &mut source is a source.
    let mut p = Pcg::new(1, 2);
    Backoff::new(
        Jitter::Full,
        Duration::from_nanos(1),
        Duration::from_nanos(2),
        Some(&mut p),
    )
    .expect("&mut Pcg is a source");
}
