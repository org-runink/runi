// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Test and bench support: the exact pseudo-random stream of Go's
//! `math/rand/v2` `PCG` source with `Float64`, `IntN` and `NormFloat64`.
//!
//! The Go tests this crate ports build their series from that stream by seed,
//! and several assert outcomes on particular seeds (a planted period found for
//! seeds 1..=5, no invented break for seeds 1..=40). Reproducing the stream
//! bit for bit means every ported test runs on the very data its Go original
//! ran on, so no expectation had to be re-derived for different data.
//!
//! One known difference: the ziggurat's base-strip tail (about 2 draws in a
//! million) evaluates `ln`, and Go's `math.Log` and the platform libm can
//! differ there by one ulp, so those draws may differ in the last bit. Every
//! other draw, and every `Float64`/`IntN`, is bit-identical.
//!
//! The ziggurat tables are generated at first use by the Marsaglia & Tsang
//! (2000) setup rather than copied; `gorand_matches_go_stream` checks the
//! result against values printed by Go itself.

#![allow(dead_code)]

use std::sync::OnceLock;

/// Go's `rand.New(rand.NewPCG(seed1, seed2))`.
pub struct GoRand {
    hi: u64,
    lo: u64,
}

const RN: f64 = 3.442619855899;

struct Zig {
    kn: [u32; 128],
    wn: [f32; 128],
    fn_: [f32; 128],
}

fn zig() -> &'static Zig {
    static Z: OnceLock<Zig> = OnceLock::new();
    Z.get_or_init(|| {
        let m1 = 2147483648.0_f64;
        let vn = 9.91256303526217e-3_f64;
        let mut dn = RN;
        let mut tn = dn;
        let q = vn / (-0.5 * dn * dn).exp();
        let mut z = Zig {
            kn: [0; 128],
            wn: [0.0; 128],
            fn_: [0.0; 128],
        };
        z.kn[0] = ((dn / q) * m1) as u32;
        z.kn[1] = 0;
        z.wn[0] = (q / m1) as f32;
        z.wn[127] = (dn / m1) as f32;
        z.fn_[0] = 1.0;
        z.fn_[127] = (-0.5 * dn * dn).exp() as f32;
        for i in (1..=126).rev() {
            dn = (-2.0 * (vn / dn + (-0.5 * dn * dn).exp()).ln()).sqrt();
            z.kn[i + 1] = ((dn / tn) * m1) as u32;
            tn = dn;
            z.fn_[i] = (-0.5 * dn * dn).exp() as f32;
            z.wn[i] = (dn / m1) as f32;
        }
        z
    })
}

impl GoRand {
    pub fn new(seed1: u64, seed2: u64) -> Self {
        GoRand {
            hi: seed1,
            lo: seed2,
        }
    }

    fn next(&mut self) -> (u64, u64) {
        const MUL_HI: u64 = 2549297995355413924;
        const MUL_LO: u64 = 4865540595714422341;
        const INC_HI: u64 = 6364136223846793005;
        const INC_LO: u64 = 1442695040888963407;
        let wide = (self.lo as u128) * (MUL_LO as u128);
        let mut hi = (wide >> 64) as u64;
        let lo = wide as u64;
        hi = hi
            .wrapping_add(self.hi.wrapping_mul(MUL_LO))
            .wrapping_add(self.lo.wrapping_mul(MUL_HI));
        let (lo, c) = lo.overflowing_add(INC_LO);
        let hi = hi.wrapping_add(INC_HI).wrapping_add(c as u64);
        self.lo = lo;
        self.hi = hi;
        (hi, lo)
    }

    pub fn uint64(&mut self) -> u64 {
        let (mut hi, lo) = self.next();
        const CHEAP_MUL: u64 = 0xda942042e4dd58b5;
        hi ^= hi >> 32;
        hi = hi.wrapping_mul(CHEAP_MUL);
        hi ^= hi >> 48;
        hi.wrapping_mul(lo | 1)
    }

    pub fn float64(&mut self) -> f64 {
        ((self.uint64() << 11) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Go's `IntN`; panics on `n == 0` as Go does.
    pub fn int_n(&mut self, n: usize) -> usize {
        assert!(n > 0, "invalid argument to IntN");
        let n = n as u64;
        if n & (n - 1) == 0 {
            return (self.uint64() & (n - 1)) as usize;
        }
        let mut wide = (self.uint64() as u128) * (n as u128);
        if (wide as u64) < n {
            let thresh = n.wrapping_neg() % n;
            while (wide as u64) < thresh {
                wide = (self.uint64() as u128) * (n as u128);
            }
        }
        (wide >> 64) as usize
    }

    pub fn norm_float64(&mut self) -> f64 {
        let z = zig();
        loop {
            let u = self.uint64();
            let j = u as u32 as i32;
            let i = ((u >> 32) & 0x7f) as usize;
            let mut x = j as f64 * z.wn[i] as f64;
            if j.unsigned_abs() < z.kn[i] {
                return x;
            }
            if i == 0 {
                loop {
                    x = -self.float64().ln() * (1.0 / RN);
                    let y = -self.float64().ln();
                    if y + y >= x * x {
                        break;
                    }
                }
                if j > 0 {
                    return RN + x;
                }
                return -RN - x;
            }
            if z.fn_[i] + (self.float64() as f32) * (z.fn_[i - 1] - z.fn_[i])
                < (-0.5 * x * x).exp() as f32
            {
                return x;
            }
        }
    }
}

/// splitmix64, for the argument generation Go's `testing/quick` does from its
/// own unseeded source: the arguments are arbitrary there, so any stream does.
pub struct SplitMix(pub u64);

impl SplitMix {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e3779b97f4a7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d049bb133111eb);
        z ^ (z >> 31)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Values printed by Go 1.27 math/rand/v2 for the same seeds: an order-
    // sensitive hash of the first 1e6 NormFloat64 draws with the low 8 bits
    // of each dropped, then from a fresh
    // source the first NormFloat64, IntN(300), IntN(7) and Float64.
    #[test]
    fn gorand_matches_go_stream() {
        let cases: [(u64, u64, u64, u64, usize, usize, u64); 4] = [
            (
                1,
                7,
                0xaea93a68be1a1928,
                0x3ffd028f3da3b19a,
                54,
                3,
                0x3fac2a5cdac7c810,
            ),
            (
                81,
                82,
                0x8ae4d1c24db3dc40,
                0x3fe3bcb77779b9d5,
                140,
                3,
                0x3febd113ddde64e6,
            ),
            (
                4000,
                24,
                0x24c64ae6c6851beb,
                0x3fee9e873e141608,
                112,
                4,
                0x3fe39c42f1b26937,
            ),
            (
                0,
                0,
                0xf33dccdf3f20a27f,
                0x3fe221104171427c,
                202,
                2,
                0x3fdecd1575ad58ae,
            ),
        ];
        for (s1, s2, acc_want, first, i300, i7, f) in cases {
            let mut r = GoRand::new(s1, s2);
            let mut acc = 0u64;
            for _ in 0..1_000_000 {
                acc = acc
                    .wrapping_mul(31)
                    .wrapping_add(r.norm_float64().to_bits() >> 8);
            }
            assert_eq!(acc, acc_want, "seed {s1},{s2}: normal stream");
            let mut r = GoRand::new(s1, s2);
            assert_eq!(r.norm_float64().to_bits(), first);
            assert_eq!(r.int_n(300), i300);
            assert_eq!(r.int_n(7), i7);
            assert_eq!(r.float64().to_bits(), f);
        }
    }
}
