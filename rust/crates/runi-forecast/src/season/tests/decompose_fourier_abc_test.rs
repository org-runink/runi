// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::f64::consts::PI;

use super::super::{
    Decomposition, Error, Fourier, HAMPEL_HALF, HAMPEL_MADS, Options, all_nan, changepoints,
    decompose, eval_lines, fill, fit_fourier, fit_lines, hampel, lag_sigma, median_in, noise_sigma,
    period, phase_hampel, phase_line, season_cycle, select_kth, sort_float64s, sub,
};
use super::{GoRand, SplitMix, opts, wave};

/// atRefABC: Fourier.At with the angle formed from t itself.
fn at_ref(f: &Fourier, t: i64) -> f64 {
    if f.period < 2 {
        return 0.0;
    }
    let mut v = 0.0;
    for k in 0..f.a.len() {
        let a = 2.0 * PI * (k + 1) as f64 * t as f64 / f.period as f64;
        v += f.a[k] * a.cos() + f.b[k] * a.sin();
    }
    v
}

/// decomposeRefABC: Decompose evaluating the season through at_ref per point.
fn decompose_ref(x: &[f64], opt: Options) -> Result<Decomposition, Error> {
    if x.len() < 4 {
        return Err(Error::TooShort);
    }
    if all_nan(x) {
        return Err(Error::NoValues);
    }
    let y = fill(x);
    let n = y.len();
    let harmonics = if opt.harmonics <= 0 {
        3
    } else {
        opt.harmonics as usize
    };
    let max_cp = if opt.max_changepoints == 0 {
        3
    } else {
        opt.max_changepoints
    };
    let mut per = opt.period as i64;
    if per == 0 {
        per = period(&y, 0) as i64;
    }
    let per = if per < 2 || 2 * per > n as i64 {
        0
    } else {
        per as usize
    };
    let mut d = Decomposition {
        n,
        trend: vec![0.0; n],
        seasonal: vec![0.0; n],
        residual: vec![0.0; n],
        ..Decomposition::default()
    };
    let mut four = Fourier::default();
    if per > 0 {
        let (one, sigma) = phase_line(&y, per);
        four = fit_fourier(
            &phase_hampel(&sub(&y, &eval_lines(&one, n)), per, sigma),
            per,
            harmonics,
        )
        .unwrap_or_default();
    }
    let deseason: Vec<f64> = (0..n).map(|t| y[t] - at_ref(&four, t as i64)).collect();
    if max_cp > 0 {
        d.changepoints = changepoints(&deseason, max_cp as usize);
    }
    d.lines = fit_lines(&deseason, &d.changepoints);
    let trend = eval_lines(&d.lines, n);
    if per > 0 {
        let left = sub(&y, &trend);
        if let Ok(f) = fit_fourier(
            &phase_hampel(&left, per, lag_sigma(&left, per)),
            per,
            harmonics,
        ) {
            four = f;
        }
    }
    for t in 0..n {
        d.trend[t] = trend[t] + four.mean;
        d.seasonal[t] = at_ref(&four, t as i64);
        d.residual[t] = y[t] - d.trend[t] - d.seasonal[t];
    }
    d.period = per;
    d.season = four;
    Ok(d)
}

/// hampelRefABC: the filter ordering every window.
fn hampel_ref(v: &[f64]) -> Vec<f64> {
    let n = v.len();
    let width = 2 * HAMPEL_HALF + 1;
    if n < width + 1 {
        return v.to_vec();
    }
    let sigma = noise_sigma(v);
    if sigma.is_nan() || sigma <= 0.0 {
        return v.to_vec();
    }
    let limit = HAMPEL_MADS * sigma;
    let mut out = vec![0.0; n];
    let mut win = [0.0; 2 * HAMPEL_HALF + 1];
    for i in 0..n {
        let lo = i.saturating_sub(HAMPEL_HALF).min(n - width);
        win.copy_from_slice(&v[lo..lo + width]);
        for a in 1..width {
            let (x, mut b) = (win[a], a);
            while b > 0 && x < win[b - 1] {
                win[b] = win[b - 1];
                b -= 1;
            }
            win[b] = x;
        }
        let med = win[width / 2];
        out[i] = if (v[i] - med).abs() > limit {
            med
        } else {
            v[i]
        };
    }
    out
}

fn same_bits(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

// ports decompose_fourier_abc_test.go: TestHampelFastPathMatchesSortABC
#[test]
fn hampel_fast_path_matches_sort() {
    let (nan, inf) = (f64::NAN, f64::INFINITY);
    let check = |name: &str, v: &[f64]| {
        assert!(
            same_bits(&hampel(v), &hampel_ref(v)),
            "{name} (n={})",
            v.len()
        );
    };
    for n in [8usize, 9, 15, 40, 91, 200] {
        let mut r = GoRand::new(n as u64, 61);
        let base: Vec<f64> = (0..n)
            .map(|i| 100.0 + 0.5 * i as f64 + 10.0 * wave(i, 7) + r.norm_float64())
            .collect();
        type Mutate = Box<dyn Fn(&mut Vec<f64>)>;
        let muts: Vec<(&str, Mutate)> = vec![
            ("clean", Box::new(|_| {})),
            ("one spike", Box::new(move |x| x[n / 2] += 500.0)),
            ("spike down", Box::new(move |x| x[n / 3] -= 500.0)),
            ("spike at 0", Box::new(|x| x[0] += 500.0)),
            ("spike at end", Box::new(move |x| x[n - 1] += 500.0)),
            (
                "many spikes",
                Box::new(|x| x.iter_mut().step_by(5).for_each(|v| *v += 300.0)),
            ),
            (
                "every point wild",
                Box::new(|x| {
                    for (i, v) in x.iter_mut().enumerate() {
                        *v = (1 - 2 * (i % 2) as i64) as f64 * 1e6;
                    }
                }),
            ),
            ("one NaN", Box::new(move |x| x[n / 2] = nan)),
            ("NaN at 0", Box::new(move |x| x[0] = nan)),
            ("NaN at end", Box::new(move |x| x[n - 1] = nan)),
            (
                "two NaN",
                Box::new(move |x| {
                    x[n / 3] = nan;
                    x[2 * n / 3] = nan;
                }),
            ),
            (
                "NaN run",
                Box::new(move |x| {
                    for i in n / 4..(n / 4 + 4).min(n) {
                        x[i] = nan;
                    }
                }),
            ),
            ("+Inf", Box::new(move |x| x[n / 2] = inf)),
            ("-Inf", Box::new(move |x| x[n / 2] = -inf)),
            (
                "Inf and NaN",
                Box::new(move |x| {
                    x[n / 3] = inf;
                    x[2 * n / 3] = nan;
                }),
            ),
            ("all NaN", Box::new(move |x| x.fill(nan))),
            ("constant", Box::new(|x| x.fill(5.0))),
        ];
        for (name, f) in muts {
            let mut x = base.clone();
            f(&mut x);
            check(name, &x);
        }
    }
    let mut q = SplitMix(71);
    for _ in 0..2000 {
        let (seed, raw) = (q.next_u64(), q.next_u64() as u8);
        let n = 8 + raw as usize % 120;
        let mut r = GoRand::new(seed | 1, 71);
        let v: Vec<f64> = (0..n)
            .map(|_| match r.int_n(12) {
                0 => nan,
                1 => {
                    if r.int_n(2) == 0 {
                        inf
                    } else {
                        -inf
                    }
                }
                2 => r.norm_float64() * 1e4,
                _ => 100.0 + r.norm_float64(),
            })
            .collect();
        assert!(same_bits(&hampel(&v), &hampel_ref(&v)), "random n={n}");
    }
}

/// medianSortedABC.
fn median_sorted(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    sort_float64s(&mut s);
    let n = s.len();
    if n % 2 == 1 {
        s[n / 2]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2.0
    }
}

fn same_median(name: &str, v: &[f64]) {
    let want = median_sorted(v);
    let got = median_in(&mut v.to_vec());
    assert!(
        got.to_bits() == want.to_bits() || (got == 0.0 && want == 0.0),
        "{name} (n={}): median_in = {got}, sorted = {want}",
        v.len()
    );
}

// ports decompose_fourier_abc_test.go: TestMedianSelectionMatchesSortABC
#[test]
fn median_selection_matches_sort() {
    let nan = f64::NAN;
    for n in 1..=70usize {
        let mut r = GoRand::new(n as u64, 99);
        let mk = |f: &mut dyn FnMut(usize) -> f64| (0..n).map(f).collect::<Vec<f64>>();
        same_median("random", &mk(&mut |_| r.norm_float64()));
        same_median("sorted", &mk(&mut |i| i as f64));
        same_median("reversed", &mk(&mut |i| (n - i) as f64));
        same_median("constant", &mk(&mut |_| 7.0));
        same_median("two values", &mk(&mut |i| (i % 2) as f64));
        same_median("organ pipe", &mk(&mut |i| i.min(n - 1 - i) as f64));
        same_median("huge", &mk(&mut |i| 1e300 * ((i % 5) as f64 - 2.0)));
        same_median("tiny", &mk(&mut |i| 1e-300 * ((i % 5) as f64 - 2.0)));
        same_median(
            "signed zeros",
            &mk(&mut |i| if i % 2 == 0 { -0.0 } else { 0.0 }),
        );
        same_median(
            "infinities",
            &mk(&mut |i| match i % 3 {
                0 => f64::INFINITY,
                1 => f64::NEG_INFINITY,
                _ => i as f64,
            }),
        );
        for every in [1usize, 2, 3, 5] {
            same_median(
                "some NaN",
                &mk(&mut |i| {
                    if i % every == 0 {
                        nan
                    } else {
                        r.norm_float64()
                    }
                }),
            );
        }
        for reals in [0usize, 1, 2, 3] {
            same_median(
                "mostly NaN",
                &mk(&mut |i| if i < reals { i as f64 - 1.0 } else { nan }),
            );
        }
    }
    let mut q = SplitMix(5);
    for _ in 0..3000 {
        let (seed, raw) = (q.next_u64(), q.next_u64() as u8);
        let n = 1 + raw as usize % 200;
        let mut r = GoRand::new(seed | 1, 5);
        let v: Vec<f64> = (0..n)
            .map(|_| match r.int_n(8) {
                0 => nan,
                1 => {
                    if r.int_n(2) == 0 {
                        f64::INFINITY
                    } else {
                        f64::NEG_INFINITY
                    }
                }
                _ => (r.norm_float64() * 3.0).round(),
            })
            .collect();
        same_median("quick", &v);
    }
}

// ports decompose_fourier_abc_test.go: TestSelectKthPartitionsABC
#[test]
fn select_kth_partitions() {
    for n in 1..=60usize {
        for k in [0, n / 3, n / 2, n - 1] {
            let mut r = GoRand::new((n * 100 + k) as u64, 4);
            let mut v: Vec<f64> = (0..n).map(|_| (r.norm_float64() * 2.0).round()).collect();
            let mut want = v.clone();
            sort_float64s(&mut want);
            select_kth(&mut v, k);
            assert_eq!(v[k], want[k], "n={n} k={k}");
            assert!(v[..k].iter().all(|x| *x <= v[k]), "n={n} k={k} left");
            assert!(v[k + 1..].iter().all(|x| *x >= v[k]), "n={n} k={k} right");
        }
    }
}

// ports decompose_fourier_abc_test.go: TestFourierAtIsExactlyPeriodicABC
#[test]
fn fourier_at_is_exactly_periodic() {
    let mut r = GoRand::new(3, 8);
    for period in [2usize, 3, 7, 12, 24, 25, 48, 365] {
        let mut f = Fourier {
            period,
            mean: 5.0,
            ..Fourier::default()
        };
        let mut k = 0;
        while k < 3 && 2 * (k + 1) <= period {
            f.a.push(r.norm_float64() * 10.0);
            f.b.push(r.norm_float64() * 10.0);
            k += 1;
        }
        if f.a.is_empty() {
            continue;
        }
        let p = period as i64;
        for t0 in [0, 1, 5, p - 1] {
            let base = f.at(t0);
            for cycles in [1i64, 2, 17, 1000, 1 << 20] {
                assert_eq!(
                    f.at(t0 + cycles * p),
                    base,
                    "period={period} t={t0} +{cycles}"
                );
            }
            for cycles in [1i64, 3, 500] {
                assert_eq!(
                    f.at(t0 - cycles * p),
                    base,
                    "period={period} t={t0} -{cycles}"
                );
            }
        }
    }
}

fn amp(f: &Fourier) -> f64 {
    f.a.iter().zip(&f.b).map(|(a, b)| a.abs() + b.abs()).sum()
}

// ports decompose_fourier_abc_test.go: TestFourierAtReductionGapABC
#[test]
fn fourier_at_reduction_gap() {
    let mut r = GoRand::new(11, 13);
    let mut f = Fourier {
        period: 24,
        ..Fourier::default()
    };
    for _ in 0..3 {
        f.a.push(r.norm_float64() * 10.0);
        f.b.push(r.norm_float64() * 10.0);
    }
    let worst = (0..4000)
        .map(|t| (f.at(t) - at_ref(&f, t)).abs())
        .fold(0.0, f64::max);
    assert!(worst <= 1e-9, "reduction moves At by {worst}");
}

/// decomposeInvariantsABC.
fn invariants(name: &str, x: &[f64], d: &Decomposition, exact_season: bool) {
    let mut scale = 1.0_f64;
    let mut finite = true;
    for &v in x {
        if v.abs() > scale && !v.is_infinite() {
            scale = v.abs();
        }
        if !v.is_finite() {
            finite = false;
        }
    }
    for i in 0..x.len() {
        let s = d.trend[i] + d.seasonal[i] + d.residual[i];
        if finite {
            assert!((s - x[i]).abs() <= 1e-9 * scale, "{name}: sum at {i}");
            assert!(d.seasonal[i].is_finite(), "{name}: seasonal[{i}]");
        }
    }
    if exact_season && d.period >= 2 {
        for i in 0..x.len().saturating_sub(d.period) {
            assert_eq!(
                d.seasonal[i],
                d.seasonal[i + d.period],
                "{name}: not periodic at {i}"
            );
        }
    }
}

/// decomposeCloseABC: the worst component gap, or 0 when the fits diverge
/// (then both are held to the invariants instead).
fn decompose_close(name: &str, x: &[f64], opt: Options, tol: f64) -> f64 {
    let (got, want) = match (decompose(x, opt), decompose_ref(x, opt)) {
        (Err(g), Err(w)) => {
            assert_eq!(g.to_string(), w.to_string(), "{name}");
            return 0.0;
        }
        (Ok(g), Ok(w)) => (g, w),
        (g, w) => panic!("{name}: Decompose {:?}, reference {:?}", g.err(), w.err()),
    };
    assert_eq!(got.period, want.period, "{name} (n={}): period", x.len());
    let breaks_differ = got.changepoints != want.changepoints;
    let (ga, wa) = (amp(&got.season), amp(&want.season));
    let ill = (ga - wa).abs() > 1e-6 * (1.0 + ga.max(wa));
    if breaks_differ || ill {
        invariants(name, x, &got, true);
        invariants(&format!("{name} (reference)"), x, &want, false);
        return 0.0;
    }
    let mut scale = 1.0_f64;
    for &v in x {
        if v.abs() > scale && !v.is_infinite() {
            scale = v.abs();
        }
    }
    let bound = tol * scale.max(ga);
    let mut worst = 0.0_f64;
    for (what, g, r) in [
        ("trend", &got.trend, &want.trend),
        ("seasonal", &got.seasonal, &want.seasonal),
        ("residual", &got.residual, &want.residual),
    ] {
        for i in 0..g.len() {
            let (a, b) = (g[i], r[i]);
            if a.is_nan() || b.is_nan() {
                assert_eq!(a.is_nan(), b.is_nan(), "{name}: {what}[{i}] {a} vs {b}");
                continue;
            }
            if a.is_infinite() || b.is_infinite() {
                assert_eq!(a, b, "{name}: {what}[{i}]");
                continue;
            }
            let e = (a - b).abs();
            worst = worst.max(e);
            assert!(
                e <= bound,
                "{name} (n={} period={}): {what}[{i}] gap {e} over {bound}",
                x.len(),
                got.period
            );
        }
    }
    worst
}

// ports decompose_fourier_abc_test.go: TestDecomposeFourierAgreesABC
#[test]
fn decompose_fourier_agrees() {
    let mut q = SplitMix(0x5eed);
    for _ in 0..300 {
        let (seed, raw_n, raw_p, raw_h) = (
            q.next_u64(),
            q.next_u64() as u16,
            q.next_u64() as u8,
            q.next_u64() as u8,
        );
        let period = 2 + raw_p as usize % 30;
        let n = 2 * period + raw_n as usize % 400;
        let harmonics = 1 + raw_h as i32 % 4;
        let mut r = GoRand::new(seed | 1, 0x5eed);
        let x: Vec<f64> = (0..n)
            .map(|i| 100.0 + 0.05 * i as f64 + 10.0 * wave(i, period) + r.norm_float64())
            .collect();
        decompose_close("random", &x, opts(period as i32, harmonics, -1), 1e-12);
    }
}

// ports decompose_fourier_abc_test.go: TestDecomposeWithBreaksAgreesABC
#[test]
fn decompose_with_breaks_agrees() {
    for seed in 1..=8u64 {
        for period in [7usize, 12, 24] {
            let n = 300;
            let mut r = GoRand::new(seed, period as u64);
            let x: Vec<f64> = (0..n)
                .map(|i| {
                    let mut v = 100.0 + 0.05 * i as f64 + 10.0 * wave(i, period) + r.norm_float64();
                    if i > n / 2 {
                        v += 30.0;
                    }
                    v
                })
                .collect();
            decompose_close("breaks", &x, opts(period as i32, 0, 0), 1e-12);
            decompose_close("auto", &x, Options::default(), 1e-12);
        }
    }
}

// ports decompose_fourier_abc_test.go: TestDecomposeFourierShapesABC
#[test]
fn decompose_fourier_shapes() {
    type Shape = fn(usize, usize, &mut GoRand) -> f64;
    let shapes: [(&str, Shape); 11] = [
        ("constant", |_, _, _| 42.0),
        ("pure trend", |i, _, _| 10.0 + 0.3 * i as f64),
        ("pure season", |i, _, _| 10.0 * wave(i, 12)),
        ("noise only", |_, _, r| r.norm_float64()),
        ("steep trend", |i, _, _| i as f64 * 1e9),
        ("huge", |i, _, _| 1e300 * (1.0 + 0.1 * (i as f64).sin())),
        ("tiny", |i, _, _| 1e-300 * (1.0 + 0.1 * (i as f64).sin())),
        ("zeros", |_, _, _| 0.0),
        ("alternating", |i, _, _| (1 - 2 * (i % 2) as i64) as f64),
        ("single spike", |i, n, _| if i == n / 2 { 1e6 } else { 1.0 }),
        ("ill cond ramp", |i, _, _| 1e12 + 1e-6 * i as f64),
    ];
    for (name, mk) in shapes {
        for period in [2usize, 3, 7, 12, 24] {
            for n in [
                2 * period,
                4 * period,
                4 * period + 1,
                4 * period + period / 2,
                97,
            ] {
                if n < 2 * period || n < 4 {
                    continue;
                }
                let mut r = GoRand::new(n as u64, period as u64);
                let x: Vec<f64> = (0..n).map(|i| mk(i, n, &mut r)).collect();
                decompose_close(name, &x, opts(period as i32, 0, -1), 1e-12);
                decompose_close(
                    &format!("{name} breaks"),
                    &x,
                    opts(period as i32, 0, 0),
                    1e-12,
                );
            }
        }
    }
    let (nan, inf) = (f64::NAN, f64::INFINITY);
    for n in [24usize, 48, 49, 100] {
        let muts: [(&str, f64, Vec<usize>); 7] = [
            ("leading NaN", nan, vec![0]),
            ("interior NaN", nan, vec![n / 2]),
            ("trailing NaN", nan, vec![n - 1]),
            ("many NaN", nan, vec![0, 1, 2, n / 3, n / 2, n - 2, n - 1]),
            ("+Inf", inf, vec![n / 2]),
            ("-Inf", -inf, vec![n / 3]),
            ("both Inf", inf, vec![0, n - 1]),
        ];
        for (name, v, at) in muts {
            let mut r = GoRand::new(n as u64, 21);
            let mut x: Vec<f64> = (0..n)
                .map(|i| 100.0 + 0.05 * i as f64 + 10.0 * wave(i, 12) + r.norm_float64())
                .collect();
            for i in at {
                x[i] = v;
            }
            decompose_close(name, &x, opts(12, 0, -1), 1e-12);
        }
        decompose_close("all NaN", &vec![nan; n], opts(12, 0, 0), 1e-12);
    }
    for n in 0..30usize {
        let mut r = GoRand::new(n as u64, 77);
        let x: Vec<f64> = (0..n).map(|i| 10.0 + i as f64 + r.norm_float64()).collect();
        for period in [1, 2, 3, 12, 24, 100] {
            decompose_close("short", &x, opts(period, 0, -1), 1e-12);
        }
    }
}

// ports decompose_fourier_abc_test.go: TestDecomposeReconstructsABC
#[test]
fn decompose_reconstructs() {
    for period in [2usize, 7, 12, 24, 25] {
        for n in [2 * period, 4 * period + 1, 300, 4000] {
            if n < 2 * period || n < 4 {
                continue;
            }
            let mut r = GoRand::new(n as u64, period as u64);
            let x: Vec<f64> = (0..n)
                .map(|i| 100.0 + 0.05 * i as f64 + 10.0 * wave(i, period) + r.norm_float64())
                .collect();
            for opt in [
                opts(period as i32, 0, -1),
                opts(period as i32, 0, 0),
                Options::default(),
            ] {
                let d = decompose(&x, opt).expect("decompose");
                let worst = (0..n)
                    .map(|i| (d.trend[i] + d.seasonal[i] + d.residual[i] - x[i]).abs())
                    .fold(0.0, f64::max);
                assert!(worst <= 1e-10, "n={n} period={period} {opt:?}: {worst}");
            }
        }
    }
}

// ports decompose_fourier_abc_test.go: TestDecomposeSeasonIsExactlyPeriodicABC
#[test]
fn decompose_season_is_exactly_periodic() {
    for period in [2usize, 3, 7, 12, 24, 25] {
        for n in [2 * period, 4 * period + 1, 500, 4000] {
            if n < 2 * period || n < 4 {
                continue;
            }
            let mut r = GoRand::new(n as u64, period as u64);
            let x: Vec<f64> = (0..n)
                .map(|i| 100.0 + 0.05 * i as f64 + 10.0 * wave(i, period) + r.norm_float64())
                .collect();
            for opt in [
                opts(period as i32, 0, -1),
                opts(period as i32, 0, 0),
                Options::default(),
            ] {
                let d = decompose(&x, opt).expect("decompose");
                if d.period < 2 {
                    continue;
                }
                for i in 0..n - d.period {
                    assert_eq!(
                        d.seasonal[i],
                        d.seasonal[i + d.period],
                        "n={n} period={period} at {i}"
                    );
                }
            }
        }
    }
}

// ports decompose_fourier_abc_test.go: TestSeasonCycleIsAtABC
#[test]
fn season_cycle_is_at() {
    let mut r = GoRand::new(31, 37);
    for period in [2usize, 3, 7, 12, 24, 25, 48] {
        for harmonics in 1..=4 {
            let mut f = Fourier {
                period,
                mean: r.norm_float64(),
                ..Fourier::default()
            };
            let mut k = 0;
            while k < harmonics && 2 * (k + 1) <= period {
                f.a.push(r.norm_float64() * 10.0);
                f.b.push(r.norm_float64() * 10.0);
                k += 1;
            }
            let c = season_cycle(&f);
            if f.a.is_empty() {
                assert!(c.is_none(), "period={period}");
                continue;
            }
            let c = c.expect("cycle");
            assert_eq!(c.len(), period);
            for t in 0..5 * period + 3 {
                assert_eq!(
                    c[t % period].to_bits(),
                    f.at(t as i64).to_bits(),
                    "period={period} t={t}"
                );
            }
        }
    }
    for f in [
        Fourier::default(),
        Fourier {
            period: 1,
            a: vec![1.0],
            b: vec![1.0],
            ..Fourier::default()
        },
    ] {
        assert!(season_cycle(&f).is_none());
    }
}
