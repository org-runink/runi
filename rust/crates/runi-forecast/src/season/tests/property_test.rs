// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::f64::consts::PI;

use super::super::{Options, changepoints, classical, decompose, fit_fourier, hampel, period};
use super::{GoRand, wave};

// ports property_test.go: TestPropertyDecompositionIsExact
#[test]
fn property_decomposition_is_exact() {
    let mut r = GoRand::new(81, 82);
    for _ in 0..1000 {
        let n = 4 + r.int_n(300);
        let mut x = vec![0.0; n];
        for (j, v) in x.iter_mut().enumerate() {
            let p = (3 + r.int_n(20)) as f64;
            *v = 10.0 * (j as f64 * 2.0 * PI / p).sin() + 0.05 * j as f64 + r.norm_float64();
        }
        let d = decompose(&x, Options::default()).expect("decompose");
        assert!(d.trend.len() == n && d.seasonal.len() == n && d.residual.len() == n);
        for j in 0..n {
            let sum = d.trend[j] + d.seasonal[j] + d.residual[j];
            assert!(
                (sum - x[j]).abs() <= 1e-9 * (1.0 + x[j].abs()),
                "n={n} point {j}"
            );
        }
    }
}

// ports property_test.go: TestPropertyNoComponentIsEverNaN
#[test]
fn property_no_component_is_ever_nan() {
    let mut r = GoRand::new(83, 84);
    for i in 0..2000 {
        let n = 4 + r.int_n(120);
        let mut x = vec![0.0; n];
        match r.int_n(4) {
            0 => {
                let c = r.norm_float64();
                x.fill(c);
            }
            1 => x.iter_mut().enumerate().for_each(|(j, v)| *v = j as f64),
            2 => x.iter_mut().skip(n / 2 + 1).for_each(|v| *v = 100.0),
            _ => x.iter_mut().for_each(|v| *v = r.norm_float64()),
        }
        let Ok(d) = decompose(&x, Options::default()) else {
            continue;
        };
        for j in 0..n {
            assert!(
                !d.trend[j].is_nan() && !d.seasonal[j].is_nan() && !d.residual[j].is_nan(),
                "case {} n={n}: NaN at {j}",
                i % 4
            );
        }
        for (h, v) in d.forecast(5).iter().enumerate() {
            assert!(v.is_finite(), "case {} n={n}: forecast[{h}] = {v}", i % 4);
        }
    }
}

// ports property_test.go: TestPropertyHampelStaysInsideTheData
#[test]
fn property_hampel_stays_inside_the_data() {
    let mut r = GoRand::new(85, 86);
    for _ in 0..3000 {
        let n = 1 + r.int_n(200);
        let x: Vec<f64> = (0..n).map(|_| r.norm_float64() * 100.0).collect();
        let lo = x.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = x.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        for (j, v) in hampel(&x).iter().enumerate() {
            assert!(*v >= lo - 1e-9 && *v <= hi + 1e-9, "n={n}: {v} at {j}");
        }
    }
}

// ports property_test.go: TestPropertyHampelBarelyTouchesCleanNoise
#[test]
fn property_hampel_barely_touches_clean_noise() {
    let mut r = GoRand::new(87, 88);
    let (mut points, mut changed) = (0, 0);
    for _ in 0..400 {
        let x: Vec<f64> = (0..150).map(|_| r.norm_float64()).collect();
        let out = hampel(&x);
        points += x.len();
        changed += out.iter().zip(&x).filter(|(a, b)| a != b).count();
    }
    let rate = changed as f64 / points as f64;
    assert!(rate <= 0.002, "hampel changed {changed} of {points}");
}

// ports property_test.go: TestPropertyPeriodRecoversEveryPlantedCycle
#[test]
fn property_period_recovers_every_planted_cycle() {
    let mut r = GoRand::new(89, 90);
    for p in 3..=40usize {
        let n = (12 * p).max(64);
        let amp = 1.0 + r.float64() * 50.0;
        let phase = r.float64() * 2.0 * PI;
        let x: Vec<f64> = (0..n)
            .map(|j| amp * (2.0 * PI * j as f64 / p as f64 + phase).sin())
            .collect();
        assert_eq!(period(&x, 0), p, "planted {p} (n={n}, amp={amp:.1})");
    }
}

// ports property_test.go: TestPropertyChangepointsAreUsableIndices
#[test]
fn property_changepoints_are_usable_indices() {
    let mut r = GoRand::new(91, 92);
    for _ in 0..2000 {
        let n = 4 + r.int_n(300);
        let x: Vec<f64> = (0..n)
            .map(|j| r.norm_float64() + j as f64 * r.float64())
            .collect();
        let max_k = r.int_n(6);
        let got = changepoints(&x, max_k);
        assert!(max_k == 0 || got.len() <= max_k);
        for (j, &cp) in got.iter().enumerate() {
            assert!(cp > 0 && cp < n, "n={n}: break at {cp}");
            assert!(j == 0 || cp > got[j - 1], "not increasing: {got:?}");
        }
    }
}

// ports property_test.go: TestPropertyFourierReproducesItsOwnHarmonics
#[test]
fn property_fourier_reproduces_its_own_harmonics() {
    let mut r = GoRand::new(93, 94);
    for _ in 0..500 {
        let p = 6 + r.int_n(30);
        let h = 1 + r.int_n(3);
        if 2 * h + 1 > p {
            continue;
        }
        let n = p * (6 + r.int_n(6));
        let mut a = vec![0.0; h + 1];
        let mut b = vec![0.0; h + 1];
        for k in 1..=h {
            a[k] = r.norm_float64() * 10.0;
            b[k] = r.norm_float64() * 10.0;
        }
        let mean = r.norm_float64() * 5.0;
        let x: Vec<f64> = (0..n)
            .map(|j| {
                let mut v = mean;
                for k in 1..=h {
                    let ang = 2.0 * PI * k as f64 * j as f64 / p as f64;
                    v += a[k] * ang.cos() + b[k] * ang.sin();
                }
                v
            })
            .collect();
        let f = fit_fourier(&x, p, h).expect("fit");
        for (j, xv) in x.iter().enumerate() {
            let got = f.mean + f.at(j as i64);
            assert!(
                (got - xv).abs() <= 1e-6 * (1.0 + xv.abs()),
                "p={p} h={h} at {j}"
            );
        }
    }
}

// ports property_test.go: TestPropertyFourierIsPeriodic
#[test]
fn property_fourier_is_periodic() {
    let mut r = GoRand::new(95, 96);
    for _ in 0..1000 {
        let p = 4 + r.int_n(30);
        let n = p * (5 + r.int_n(5));
        let x: Vec<f64> = (0..n)
            .map(|j| wave(j, p) + 0.1 * r.norm_float64())
            .collect();
        let Ok(f) = fit_fourier(&x, p, 2) else {
            continue;
        };
        for _ in 0..20 {
            let t0 = r.int_n(10000) as i64 - 5000;
            let (got, want) = (f.at(t0), f.at(t0 + p as i64));
            assert!((got - want).abs() <= 1e-9, "p={p}: At({t0})");
        }
    }
}

// ports property_test.go: TestPropertyClassicalIsExact
#[test]
fn property_classical_is_exact() {
    let mut r = GoRand::new(97, 98);
    for _ in 0..1000 {
        let p = 2 + r.int_n(29);
        let n = 2 * p + r.int_n(300);
        let x: Vec<f64> = (0..n)
            .map(|j| {
                100.0
                    + 10.0 * (j as f64 * 2.0 * PI / p as f64).sin()
                    + 0.05 * j as f64
                    + r.norm_float64()
            })
            .collect();
        let d = classical(&x, p).expect("classical");
        assert!(
            d.period == p && d.trend.len() == n && d.seasonal.len() == n && d.residual.len() == n
        );
        assert!(d.changepoints.is_empty());
        assert!(d.forecast(3).is_empty());
        for j in 0..n {
            let sum = d.trend[j] + d.seasonal[j] + d.residual[j];
            assert!(
                (sum - x[j]).abs() <= 1e-9 * (1.0 + x[j].abs()),
                "p={p} n={n} at {j}"
            );
        }
        let mean: f64 = d.seasonal[..p].iter().sum();
        assert!((mean / p as f64).abs() <= 1e-9, "p={p}: season mean");
    }
}

// ports property_test.go: TestPropertyClassicalNeverNaN
#[test]
fn property_classical_never_nan() {
    let mut r = GoRand::new(99, 100);
    for i in 0..2000 {
        let p = 2 + r.int_n(20);
        let n = 2 * p + r.int_n(60);
        let mut x = vec![0.0; n];
        match r.int_n(5) {
            0 => {
                let c = r.norm_float64();
                x.fill(c);
            }
            1 => x.iter_mut().enumerate().for_each(|(j, v)| *v = j as f64),
            2 => x.iter_mut().skip(n / 2 + 1).for_each(|v| *v = 100.0),
            3 => {
                for v in x.iter_mut() {
                    *v = r.norm_float64();
                    if r.int_n(4) == 0 {
                        *v = f64::NAN;
                    }
                }
            }
            _ => x.iter_mut().for_each(|v| *v = r.norm_float64() * 1e6),
        }
        let Ok(d) = classical(&x, p) else {
            continue;
        };
        for j in 0..n {
            assert!(
                d.trend[j].is_finite() && d.seasonal[j].is_finite() && d.residual[j].is_finite(),
                "case {} p={p} n={n}: at {j}",
                i % 5
            );
        }
    }
}

// ports property_test.go: TestPropertyClassicalRecoversAPlantedSine
#[test]
fn property_classical_recovers_a_planted_sine() {
    let mut r = GoRand::new(101, 102);
    for p in 3..=40usize {
        let n = 8 * p;
        let amp = 1.0 + r.float64() * 50.0;
        let (level, slope) = (r.norm_float64() * 100.0, r.norm_float64());
        let x: Vec<f64> = (0..n)
            .map(|j| level + slope * j as f64 + amp * wave(j, p))
            .collect();
        let d = classical(&x, p).expect("classical");
        let h = p / 2;
        let scale = 1.0 + level.abs() + slope.abs() * n as f64 + amp;
        for j in 0..n {
            assert!(
                (d.seasonal[j] - amp * wave(j, p)).abs() <= 1e-9 * scale,
                "p={p}: season[{j}]"
            );
        }
        for j in h..n - h {
            assert!(
                (d.trend[j] - (level + slope * j as f64)).abs() <= 1e-9 * scale,
                "p={p}: trend[{j}]"
            );
            assert!(d.residual[j].abs() <= 1e-9 * scale, "p={p}: residual[{j}]");
        }
    }
}

// ports property_test.go: TestPropertyClassicalRecoversAmplitudeUnderNoise
#[test]
fn property_classical_recovers_amplitude_under_noise() {
    let mut r = GoRand::new(103, 104);
    for _ in 0..200 {
        let p = 6 + r.int_n(20);
        let cycles = 40 + r.int_n(40);
        let n = cycles * p;
        let amp = 5.0 + r.float64() * 20.0;
        let x: Vec<f64> = (0..n)
            .map(|j| 20.0 + 0.01 * j as f64 + amp * wave(j, p) + r.norm_float64())
            .collect();
        let d = classical(&x, p).expect("classical");
        let peak = d.seasonal[..p].iter().fold(0.0_f64, |m, v| m.max(v.abs()));
        let slack = 6.0 / (cycles as f64).sqrt();
        let (lo, hi) = (amp * (PI / p as f64).cos() - slack, amp + slack);
        assert!(
            peak >= lo && peak <= hi,
            "p={p} cycles={cycles}: peak {peak:.3}"
        );
    }
}
