// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports of the Go package's tests, file by file. Go's math/rand/v2 PCG
//! Ports of the Go package's tests, file by file. Go's math/rand/v2 PCG
//! streams are replaced by a local splitmix64 generator. Every Go test here
//! checks properties with tolerances (run lengths, delays, error bounds), not
//! values tied to one random stream, so the checks and their bands are kept
//! as they are; only the draws differ.

mod chart;
mod cusum;
mod decayed;
mod detect;
mod ewma;
mod fuzz;
mod pagehinkley;
mod welford;

use runi_rate::Time;

/// 2026-01-01T00:00:00Z in Unix nanoseconds, the Go tests' t0.
pub(crate) const T0: Time = Time::from_nanos(1_767_225_600_000_000_000);

pub(crate) fn rel_err(got: f64, want: f64) -> f64 {
    if want == 0.0 {
        got.abs()
    } else {
        (got - want).abs() / want.abs()
    }
}
/// A small deterministic generator (splitmix64), standing in for Go's
/// math/rand/v2 in property tests.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(a: u64, b: u64) -> Rng {
        Rng(a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.rotate_left(32) ^ 0xD1B5_4A32_D192_ED03)
    }

    pub(crate) fn u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in [0, n), n > 0 (Lemire's multiply-shift; bias < 2^-64·n).
    pub(crate) fn u64n(&mut self, n: u64) -> u64 {
        ((self.u64() as u128 * n as u128) >> 64) as u64
    }

    pub(crate) fn i64n(&mut self, n: i64) -> i64 {
        self.u64n(n as u64) as i64
    }

    pub(crate) fn intn(&mut self, n: usize) -> usize {
        self.u64n(n as u64) as usize
    }

    /// Uniform in [0, 1).
    pub(crate) fn f64(&mut self) -> f64 {
        (self.u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Standard normal (Marsaglia polar method).
    pub(crate) fn norm(&mut self) -> f64 {
        loop {
            let u = 2.0 * self.f64() - 1.0;
            let v = 2.0 * self.f64() - 1.0;
            let s = u * u + v * v;
            if s > 0.0 && s < 1.0 {
                return u * (-2.0 * s.ln() / s).sqrt();
            }
        }
    }
}
