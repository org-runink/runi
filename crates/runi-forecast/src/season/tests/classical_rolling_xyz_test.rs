// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::super::{Decomposition, Error, all_nan, classical, fill};
use super::{GoRand, SplitMix, wave};

/// classicalRefXYZ: the straightforward implementation the rolling one must
/// match bit for bit.
pub(super) fn classical_ref(x: &[f64], period: usize) -> Result<Decomposition, Error> {
    if period < 2 {
        return Err(Error::PeriodTooSmall);
    }
    if x.len() < 2 * period {
        return Err(Error::TooShort);
    }
    if all_nan(x) {
        return Err(Error::NoValues);
    }
    let y = fill(x);
    let n = y.len();
    let h = period / 2;
    let even = period.is_multiple_of(2);
    let mut trend = vec![0.0; n];
    let mut w = 0.0;
    for &v in &y[..period] {
        w += v;
    }
    for t in h..=n - 1 - h {
        let s = t - h;
        if s > 0 {
            if s.is_multiple_of(period) {
                w = 0.0;
                for &v in &y[s..s + period] {
                    w += v;
                }
            } else {
                w += y[s + period - 1] - y[s - 1];
            }
        }
        let mut v = w;
        if even {
            v += 0.5 * (y[t + h] - y[t - h]);
        }
        trend[t] = v / period as f64;
    }
    let mut sum = vec![0.0; period];
    let mut cnt = vec![0usize; period];
    for t in h..=n - 1 - h {
        let ph = t % period;
        sum[ph] += y[t] - trend[t];
        cnt[ph] += 1;
    }
    let mut mean = 0.0;
    for i in 0..period {
        sum[i] /= cnt[i] as f64;
        mean += sum[i];
    }
    mean /= period as f64;
    for s in sum.iter_mut() {
        *s -= mean;
    }
    for t in 0..h {
        trend[t] = trend[h];
    }
    for t in n - h..n {
        trend[t] = trend[n - 1 - h];
    }
    let mut d = Decomposition {
        period,
        seasonal: vec![0.0; n],
        residual: vec![0.0; n],
        n,
        ..Decomposition::default()
    };
    for t in 0..n {
        let se = sum[t % period];
        d.seasonal[t] = se;
        d.residual[t] = y[t] - trend[t] - se;
    }
    d.trend = trend;
    Ok(d)
}

/// sameBitsXYZ: the first index whose bits differ, `Some(usize::MAX)` on a
/// length mismatch, `None` when identical.
pub(super) fn diff_bits(a: &[f64], b: &[f64]) -> Option<usize> {
    if a.len() != b.len() {
        return Some(usize::MAX);
    }
    (0..a.len()).find(|&i| a[i].to_bits() != b[i].to_bits())
}

/// checkSameXYZ.
#[track_caller]
fn check_same(name: &str, x: &[f64], period: usize) {
    let got = classical(x, period);
    let want = classical_ref(x, period);
    match (got, want) {
        (Err(g), Err(w)) => assert_eq!(g.to_string(), w.to_string(), "{name}"),
        (Ok(g), Ok(w)) => {
            assert!(g.period == w.period && g.n == w.n, "{name}: period/n");
            for (what, a, b) in [
                ("trend", &g.trend, &w.trend),
                ("seasonal", &g.seasonal, &w.seasonal),
                ("residual", &g.residual, &w.residual),
            ] {
                assert_eq!(
                    diff_bits(a, b),
                    None,
                    "{name} n={} p={period}: {what}",
                    x.len()
                );
            }
        }
        (g, w) => panic!("{name}: Classical {:?}, reference {:?}", g.err(), w.err()),
    }
}

fn wavy(n: usize, period: usize, r: &mut GoRand) -> Vec<f64> {
    (0..n)
        .map(|i| 100.0 + 0.05 * i as f64 + 10.0 * wave(i, period) + r.norm_float64())
        .collect()
}

// ports classical_rolling_xyz_test.go: TestClassicalRollingAgreesXYZ
// (testing/quick's 2000 random (seed, rawN, rawP) draws come from SplitMix)
#[test]
fn classical_rolling_agrees() {
    let mut q = SplitMix(0x9e3779b9);
    for _ in 0..2000 {
        let (seed, raw_n, raw_p) = (q.next_u64(), q.next_u64() as u16, q.next_u64() as u8);
        let period = 2 + raw_p as usize % 40;
        let n = 2 * period + raw_n as usize % 300;
        let x = wavy(n, period, &mut GoRand::new(seed | 1, 0x9e3779b9));
        check_same("random", &x, period);
    }
}

// ports classical_rolling_xyz_test.go: TestClassicalRollingShapesXYZ
#[test]
fn classical_rolling_shapes() {
    type Shape = fn(usize, usize, &mut GoRand) -> f64;
    let shapes: [(&str, Shape); 10] = [
        ("noise", |_, _, r| r.norm_float64()),
        ("constant", |_, _, _| 300.0),
        ("ramp", |i, _, _| 1e6 + 1e-3 * i as f64),
        ("steep ramp", |i, _, _| i as f64 * 1e9),
        ("alternating", |i, _, _| {
            (1 - 2 * (i % 2) as i64) as f64 * 1e8
        }),
        ("step", |i, n, _| if i < n / 2 { 10.0 } else { 1e7 }),
        ("tiny", |i, _, _| 1e-300 * (1 + i % 7) as f64),
        ("huge", |i, _, _| 1e300 * (1 + i % 7) as f64),
        ("zeros", |_, _, _| 0.0),
        (
            "signed zeros",
            |i, _, _| if i % 2 == 0 { -0.0 } else { 0.0 },
        ),
    ];
    for (name, mk) in shapes {
        for period in [2usize, 3, 4, 5, 7, 12, 24, 25, 48] {
            for extra in [0, 1, 2, period - 1, period, 3 * period + 1] {
                let n = 2 * period + extra;
                let mut r = GoRand::new(n as u64, period as u64);
                let x: Vec<f64> = (0..n).map(|i| mk(i, n, &mut r)).collect();
                check_same(name, &x, period);
            }
        }
    }
}

// ports classical_rolling_xyz_test.go: TestClassicalRollingEdgesXYZ
// The negative bad-period rows (-7, -1) have no unsigned form; 0 and 1 remain.
#[test]
fn classical_rolling_edges() {
    for period in [2usize, 3, 4, 7, 24, 25] {
        for n in 0..=2 * period + 2 {
            let x: Vec<f64> = (0..n)
                .map(|i| 100.0 + i as f64 + 10.0 * (i as f64).sin())
                .collect();
            check_same("short", &x, period);
        }
    }
    for period in [0, 1] {
        check_same(
            "bad period",
            &[1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0],
            period,
        );
    }
    for period in [63usize, 64, 65, 100, 257] {
        for extra in [0, 1, period - 1, period + 3] {
            let n = 2 * period + extra;
            let x = wavy(n, period, &mut GoRand::new(n as u64, period as u64));
            check_same("long period", &x, period);
        }
    }
    for period in [2usize, 3] {
        for n in 2 * period..2 * period + 40 {
            let mut r = GoRand::new(n as u64, 3);
            let x: Vec<f64> = (0..n).map(|_| r.norm_float64() * 1000.0).collect();
            check_same("tiny period", &x, period);
        }
    }
}

// ports classical_rolling_xyz_test.go: TestClassicalRollingNonFiniteXYZ
#[test]
fn classical_rolling_non_finite() {
    let (nan, inf) = (f64::NAN, f64::INFINITY);
    const PERIOD: usize = 7;
    let base = |n: usize| {
        let mut r = GoRand::new(n as u64, 11);
        (0..n)
            .map(|i| 100.0 + 0.05 * i as f64 + r.norm_float64())
            .collect::<Vec<f64>>()
    };
    for n in [14usize, 15, 20, 31, 60] {
        let muts: Vec<(&str, Vec<usize>, f64)> = vec![
            ("leading NaN", vec![0], nan),
            ("leading NaNs", (0..8).collect(), nan),
            ("trailing NaN", vec![n - 1], nan),
            ("trailing NaNs", vec![n - 3, n - 2, n - 1], nan),
            ("interior NaN", vec![n / 2], nan),
            ("scattered NaN", vec![1, n / 3, n / 2, n - 2], nan),
            ("+Inf", vec![n / 2], inf),
            ("-Inf", vec![n / 2], -inf),
            ("leading Inf", vec![0], inf),
            ("Inf and NaN", vec![0], inf),
        ];
        for (name, at, v) in muts {
            let mut x = base(n);
            for i in at {
                x[i] = v;
            }
            if name == "Inf and NaN" {
                x[n / 2] = nan;
            }
            check_same(name, &x, PERIOD);
        }
        check_same("all NaN", &vec![nan; n], PERIOD);
    }
}

// ports classical_rolling_xyz_test.go: TestClassicalDoesNotWriteInputXYZ
// (the borrow checker already forbids it: classical takes &[f64])
#[test]
fn classical_does_not_write_input() {
    let mut r = GoRand::new(5, 9);
    let x: Vec<f64> = (0..400)
        .map(|i| 100.0 + 0.05 * i as f64 + 10.0 * (i as f64 / 4.0).sin() + r.norm_float64())
        .collect();
    let keep = x.clone();
    classical(&x, 24).expect("classical");
    assert_eq!(diff_bits(&x, &keep), None);
}

// ports classical_rolling_xyz_test.go: TestClassicalComponentsDoNotAliasXYZ
// Each component is its own Vec, so growing one cannot reach another.
#[test]
fn classical_components_do_not_alias() {
    let mut r = GoRand::new(13, 17);
    let x: Vec<f64> = (0..200).map(|_| 50.0 + r.norm_float64()).collect();
    let mut d = classical(&x, 12).expect("classical");
    let (seas, resid) = (d.seasonal.clone(), d.residual.clone());
    d.trend.push(12345.0);
    d.seasonal.push(12345.0);
    assert_eq!(diff_bits(&d.seasonal[..seas.len()], &seas), None);
    assert_eq!(diff_bits(&d.residual, &resid), None);
}

// ports classical_rolling_xyz_test.go: TestClassicalSumsToSeriesXYZ
#[test]
fn classical_sums_to_series() {
    for period in [2usize, 7, 12, 24, 25, 48] {
        for n in [2 * period, 2 * period + 1, 300, 4000] {
            if n < 2 * period {
                continue;
            }
            let x = wavy(n, period, &mut GoRand::new(n as u64, period as u64));
            let d = classical(&x, period).expect("classical");
            let worst = (0..n)
                .map(|i| (d.trend[i] + d.seasonal[i] + d.residual[i] - x[i]).abs())
                .fold(0.0, f64::max);
            assert!(worst <= 1e-10, "n={n} period={period}: {worst}");
        }
    }
}
