// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Characterisation tests with no dependencies: fixed-seed random series of every awkward kind
//! (seasonal with trend and noise, constants, runs of duplicates, spikes, random walks, short
//! series, NaN and infinities) go through `period` and `decompose` with automatic period detection.
//! Every result (integers exactly, floats to 1e-6) is folded into one 64-bit hash that is compared
//! with the value recorded from the implementation before it was optimised. A faster
//! implementation must produce the same output; a change that does not fails here.
//! If the output is changed on purpose, record the new hash and say why in the commit.

use runi_forecast::season::{Options, decompose, period};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// Roughly normal: the sum of twelve uniforms.
    fn norm(&mut self) -> f64 {
        (0..12).map(|_| self.unit()).sum::<f64>() - 6.0
    }
}

struct Hash(u64);
impl Hash {
    fn new() -> Hash {
        Hash(0xcbf2_9ce4_8422_2325)
    }
    fn word(&mut self, w: u64) {
        for b in w.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn float(&mut self, f: f64) {
        // Quantised: libm differences between machines (sin and cos in the seasonal fit) must not matter.
        self.word((f * 1e6).round() as i64 as u64);
    }
}

fn series(r: &mut Rng) -> Vec<f64> {
    let n = match r.below(10) {
        0 => r.below(14) as usize,
        1 => 14 + r.below(40) as usize,
        _ => 40 + r.below(700) as usize,
    };
    let p = 2 + r.below(40) as usize;
    let amp = r.unit() * 12.0;
    let slope = (r.unit() - 0.5) * 0.2;
    let noise = r.unit() * 2.0;
    let kind = r.below(8);
    let mut walk = 0.0;
    let mut v: Vec<f64> = (0..n)
        .map(|i| match kind {
            0 => 5.0,
            1 => (i / (1 + p % 5)) as f64, // runs of duplicates
            2 => {
                walk += r.norm();
                walk
            }
            3 => 100.0 + slope * i as f64 + noise * r.norm(),
            _ => {
                100.0
                    + slope * i as f64
                    + amp * (4.0 * ((i % p) as f64 / p as f64 - 0.5).abs() - 1.0)
                    + noise * r.norm()
            }
        })
        .collect();
    // spikes and non-finite values now and then
    for _ in 0..r.below(4) {
        if !v.is_empty() {
            let at = r.below(v.len() as u64) as usize;
            v[at] = match r.below(5) {
                0 => f64::NAN,
                1 => f64::INFINITY,
                2 => f64::NEG_INFINITY,
                _ => v[at] + 50.0 * (r.unit() - 0.5),
            };
        }
    }
    v
}

#[test]
fn period_and_automatic_decompose_are_bit_identical_to_the_recorded_output() {
    let mut r = Rng(0x9E37_79B9_7F4A_7C15);
    let mut h = Hash::new();
    let mut seasonal = 0usize;
    for case in 0..260 {
        let x = series(&mut r);
        for max in [0usize, 5, 24, 400] {
            h.word(period(&x, max) as u64);
        }
        if case % 2 == 0 {
            if let Ok(d) = decompose(&x, Options::default()) {
                h.word(d.period as u64);
                if d.period > 0 {
                    seasonal += 1;
                }
                for &c in &d.changepoints {
                    h.word(c as u64);
                }
                for v in d.trend.iter().chain(&d.seasonal).chain(&d.residual) {
                    h.float(*v);
                }
                for f in d.forecast(5) {
                    h.float(f);
                }
            } else {
                h.word(u64::MAX);
            }
        }
    }
    println!("golden = {:#018x}, seasonal results = {seasonal}", h.0);
    assert!(
        seasonal > 10,
        "the stream should exercise real seasons, got {seasonal}"
    );
    assert_eq!(
        h.0, GOLDEN,
        "output changed: recorded {GOLDEN:#018x}, got {:#018x}",
        h.0
    );
}

/// Recorded from the implementation before the optimisation (main a5138af3).
const GOLDEN: u64 = 0xed86_d283_0753_8d99;
