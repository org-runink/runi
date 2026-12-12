// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::fmt;

use crate::{Duration, Invalid};

/// A source of uniformly random 64-bit words, seeded by the caller.
pub trait Source {
    /// The next uniformly random word.
    fn uint64(&mut self) -> u64;
}

impl<S: Source + ?Sized> Source for &mut S {
    fn uint64(&mut self) -> u64 {
        (**self).uint64()
    }
}

impl<S: Source + ?Sized> Source for Box<S> {
    fn uint64(&mut self) -> u64 {
        (**self).uint64()
    }
}

/// A permuted congruential generator with 128-bit state and the DXSM output
/// function (M. E. O'Neill, "PCG: A Family of Simple Fast Space-Efficient
/// Statistically Good Algorithms for Random Number Generation", 2014; DXSM
/// as in NumPy and Go's `math/rand/v2`). It is bit-for-bit the stream of
/// Go's `rand.NewPCG(seed1, seed2)`, so a seeded [`Backoff`] draws the same
/// delays in either language. Not cryptographic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pcg {
    hi: u64,
    lo: u64,
}

impl Pcg {
    /// A generator seeded with the 128-bit state seed1:seed2.
    pub const fn new(seed1: u64, seed2: u64) -> Pcg {
        Pcg {
            hi: seed1,
            lo: seed2,
        }
    }
}

impl Source for Pcg {
    fn uint64(&mut self) -> u64 {
        const MUL: u128 = (2_549_297_995_355_413_924u128 << 64) | 4_865_540_595_714_422_341;
        const INC: u128 = (6_364_136_223_846_793_005u128 << 64) | 1_442_695_040_888_963_407;
        let state = ((u128::from(self.hi) << 64) | u128::from(self.lo))
            .wrapping_mul(MUL)
            .wrapping_add(INC);
        self.hi = (state >> 64) as u64;
        self.lo = state as u64;
        const CHEAP_MUL: u64 = 0xda94_2042_e4dd_58b5;
        let mut hi = self.hi;
        hi ^= hi >> 32;
        hi = hi.wrapping_mul(CHEAP_MUL);
        hi ^= hi >> 48;
        hi.wrapping_mul(self.lo | 1)
    }
}

/// How a [`Backoff`] randomises its delays. The discriminants are fixed:
/// `Full` = 0, `Decorrelated` = 1, `None` = 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Jitter {
    /// Each delay uniform on [0, min(cap, base·2ⁿ)], n being the number of
    /// delays drawn before it.
    Full = 0,
    /// Each delay min(cap, uniform[base, 3·prev]), prev being the previous
    /// delay (base before the first), so each delay lies in [base, cap].
    Decorrelated = 1,
    /// The exponential delay itself, min(cap, base·2ⁿ), with no randomness.
    ///
    /// Jitter is the right default: it stops a fleet that failed together
    /// from retrying together. But a caller that is one client talking to one
    /// endpoint has no herd to spread, and may have documented its retry
    /// schedule ("retrying in 30s"); for it randomness is a behaviour change
    /// with nothing bought. It needs no random source.
    None = 2,
}

impl TryFrom<u8> for Jitter {
    type Error = Invalid;
    /// The jitter of a discriminant; a value past the last mode is refused.
    fn try_from(v: u8) -> Result<Jitter, Invalid> {
        match v {
            0 => Ok(Jitter::Full),
            1 => Ok(Jitter::Decorrelated),
            2 => Ok(Jitter::None),
            _ => Err(Invalid::new("jitter", v, "Full, Decorrelated or None")),
        }
    }
}

/// "full", "decorrelated" or "none".
impl fmt::Display for Jitter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Jitter::Full => "full",
            Jitter::Decorrelated => "decorrelated",
            Jitter::None => "none",
        })
    }
}

/// Draws the delays to wait between retries of a failed action: growing,
/// capped, and random, so that many callers that failed together do not
/// retry together.
///
/// Of the schemes compared in M. Brooker, "Exponential Backoff And Jitter",
/// AWS Architecture Blog, 2015, this provides the two the article
/// recommends ([`Jitter::Full`] and [`Jitter::Decorrelated`]), and plain
/// capped exponential backoff ([`Jitter::None`]). Exponential backoff itself
/// is that of R. M. Metcalfe and D. R. Boggs, "Ethernet", CACM 19(7), 1976.
/// It stops at `cap` and never gives up: how many retries to make is the
/// caller's decision.
///
/// Randomness comes only from the source given to [`new`](Backoff::new),
/// seeded by the caller ([`Pcg`] reproduces Go's `rand.PCG`), so a seeded
/// backoff draws the same delays on every run. Integers in a range are drawn
/// without bias by the multiply-and-reject method of D. Lemire, "Fast Random
/// Integer Generation in an Interval", ACM TOMACS 29(1), 2019. Delays are
/// whole nanoseconds; every value of the range, both ends included, is
/// equally likely before the cap is applied.
///
/// It computes delays and does nothing else: it does not sleep. The caller
/// waits, retries, and calls [`reset`](Backoff::reset) after a success.
#[derive(Clone, Debug)]
pub struct Backoff<S> {
    jitter: Jitter,
    base: Duration,
    cap: Duration,
    src: Option<S>,
    pub(crate) attempt: i64,
    pub(crate) prev: Duration, // the previous delay; base before the first
}

impl<S: Source> Backoff<S> {
    /// A backoff of the given jitter with 0 < base ≤ cap, drawing from `src`,
    /// which may be `None` only for [`Jitter::None`].
    pub fn new(j: Jitter, base: Duration, cap: Duration, src: Option<S>) -> Result<Self, Invalid> {
        if base <= Duration::ZERO {
            return Err(Invalid::new("base", base, "> 0"));
        }
        if cap < base {
            return Err(Invalid::new("cap", cap, ">= base"));
        }
        if src.is_none() && j != Jitter::None {
            return Err(Invalid::new("src", "None", "a random source"));
        }
        Ok(Backoff {
            jitter: j,
            base,
            cap,
            src,
            attempt: 0,
            prev: base,
        })
    }

    /// Draws the delay before the next retry and counts the attempt. It does
    /// not allocate.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Duration {
        let ceiling = self.ceiling();
        let d = match (self.jitter, self.src.as_mut()) {
            (Jitter::Decorrelated, Some(src)) => {
                let hi = if self.prev.as_nanos() <= i64::MAX / 3 {
                    self.prev.as_nanos() * 3
                } else {
                    i64::MAX
                };
                self.cap.min(uniform(src, self.base.as_nanos(), hi))
            }
            (Jitter::Full, Some(src)) => uniform(src, 0, ceiling.as_nanos()),
            // Jitter::None; a jittered backoff always has a source.
            _ => ceiling,
        };
        self.prev = d;
        self.attempt = self.attempt.saturating_add(1);
        d
    }

    /// The largest delay the next call to [`next`](Backoff::next) can return:
    /// min(cap, base·2ⁿ) for full jitter and none, n being the attempt, and
    /// min(cap, 3·prev) for decorrelated jitter. It changes nothing.
    pub fn ceiling(&self) -> Duration {
        if self.jitter == Jitter::Decorrelated {
            if self.prev > self.cap / 3 {
                return self.cap;
            }
            return self.prev * 3;
        }
        let n = self.attempt;
        if n >= 63 || self.base.as_nanos() > self.cap.as_nanos() >> n {
            return self.cap;
        }
        Duration::from_nanos(self.base.as_nanos() << n)
    }

    /// The number of delays drawn since construction or
    /// [`reset`](Backoff::reset); it stops at `i64::MAX`.
    pub fn attempt(&self) -> i64 {
        self.attempt
    }

    /// The smallest scale of delay: the first full-jitter ceiling, and the
    /// decorrelated floor.
    pub fn base(&self) -> Duration {
        self.base
    }

    /// The largest delay `next` returns.
    pub fn cap(&self) -> Duration {
        self.cap
    }

    /// The jitter mode.
    pub fn jitter(&self) -> Jitter {
        self.jitter
    }

    /// Starts again from the first attempt, keeping the parameters and the
    /// source; the source is not rewound.
    pub fn reset(&mut self) {
        self.attempt = 0;
        self.prev = self.base;
    }
}

/// A uniform draw from [lo, hi], 0 ≤ lo ≤ hi, in nanoseconds.
fn uniform<S: Source + ?Sized>(src: &mut S, lo: i64, hi: i64) -> Duration {
    Duration::from_nanos(lo + below(src, (hi - lo) as u64 + 1) as i64)
}

/// A uniform draw from [0, n), n > 0: the high word of x·n for a uniform
/// 64-bit x, rejecting the x whose low word falls below 2⁶⁴ mod n, which
/// would otherwise make some results more likely than others (Lemire, 2019).
pub(crate) fn below<S: Source + ?Sized>(src: &mut S, n: u64) -> u64 {
    let mul = |x: u64| {
        let p = u128::from(x) * u128::from(n);
        ((p >> 64) as u64, p as u64)
    };
    let (mut hi, mut lo) = mul(src.uint64());
    if lo < n {
        let thresh = n.wrapping_neg() % n;
        while lo < thresh {
            (hi, lo) = mul(src.uint64());
        }
    }
    hi
}
