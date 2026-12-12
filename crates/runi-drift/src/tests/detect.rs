// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports detect_test.go: behaviour every detector promises, on seeded
//! Gaussian noise with σ = 1 and target 0, at the documented defaults. The
//! bands are several standard errors wide, so they are properties of the
//! detectors rather than of one random stream.

use super::Rng;
use crate::{Cusum, EwmaChart, PageHinkley, Signal};

trait Detector {
    fn add(&mut self, x: f64) -> Signal;
}
impl Detector for EwmaChart {
    fn add(&mut self, x: f64) -> Signal {
        EwmaChart::add(self, x)
    }
}
impl Detector for Cusum {
    fn add(&mut self, x: f64) -> Signal {
        Cusum::add(self, x)
    }
}
impl Detector for PageHinkley {
    fn add(&mut self, x: f64) -> Signal {
        PageHinkley::add(self, x)
    }
}

type Make = fn() -> Box<dyn Detector>;

fn chart() -> Box<dyn Detector> {
    Box::new(EwmaChart::with_defaults(0.0, 1.0).unwrap())
}
fn cusum() -> Box<dyn Detector> {
    Box::new(Cusum::with_defaults(0.0, 1.0).unwrap())
}
fn ph() -> Box<dyn Detector> {
    Box::new(PageHinkley::new(0.5, 5.0).unwrap())
}

const DETECTORS: [(&str, Make); 3] = [("EWMAChart", chart), ("CUSUM", cusum), ("PageHinkley", ph)];

// ports detect_test.go: TestInControlNoSignal
// P(no false alarm in 60 samples) is about 0.9 per detector; the fixed seed
// makes the outcome deterministic, as in Go.
#[test]
fn in_control_no_signal() {
    for (name, mk) in DETECTORS {
        let mut r = Rng::new(21, 22);
        let mut det = mk();
        for i in 0..60 {
            let s = det.add(r.norm());
            assert_eq!(s, Signal::None, "{name}: false alarm at sample {}", i + 1);
        }
    }
}

const WARMUP: usize = 100;

fn mirror(s: Signal) -> Signal {
    match s {
        Signal::Up => Signal::Down,
        Signal::Down => Signal::Up,
        Signal::None => Signal::None,
    }
}

/// Detection delays of reps streams of WARMUP in-control samples and a step
/// of `shift`; a mirrored twin must give Down at exactly the same delay.
fn delays(name: &str, mk: Make, shift: f64, seed: u64) -> Vec<usize> {
    let (reps, horizon) = (400, 400);
    let mut r = Rng::new(seed, 23);
    let mut noise = vec![0.0; WARMUP + horizon];
    let mut out = Vec::new();
    for _ in 0..reps {
        for x in noise.iter_mut() {
            *x = r.norm();
        }
        let (mut up, mut down) = (mk(), mk());
        let mut warned = false;
        for &x in &noise[..WARMUP] {
            if up.add(x) != Signal::None {
                warned = true;
            }
            down.add(-x);
        }
        if warned {
            continue;
        }
        let mut got = 0;
        for (i, &x) in noise[WARMUP..].iter().enumerate() {
            let (su, sd) = (up.add(x + shift), down.add(-(x + shift)));
            assert_eq!(
                su,
                mirror(sd),
                "{name} shift {shift}: mirrored streams disagree at {}",
                i + 1
            );
            if su == Signal::Up {
                got = i + 1;
                break;
            }
            assert_ne!(
                su,
                Signal::Down,
                "{name}: upward shift {shift} reported as Down"
            );
        }
        assert!(
            got != 0,
            "{name}: shift of {shift}σ not detected within {horizon} samples"
        );
        out.push(got);
    }
    assert!(
        out.len() >= reps * 3 / 4,
        "{name}: {} of {reps} streams false-alarmed during warm-up",
        reps - out.len()
    );
    out
}

fn mean(xs: &[usize]) -> f64 {
    xs.iter().sum::<usize>() as f64 / xs.len() as f64
}

// ports detect_test.go: TestStepShiftDetected
#[test]
fn step_shift_detected() {
    for (name, mk) in DETECTORS {
        let mut prev = f64::INFINITY;
        for (i, shift) in [1.0, 2.0, 3.0].into_iter().enumerate() {
            let m = mean(&delays(name, mk, shift, 31 + i as u64));
            assert!(
                m < prev,
                "{name}: delay {m:.2} for {shift}σ not shorter than {prev:.2}"
            );
            prev = m;
        }
    }
}

// ports detect_test.go: TestCUSUMSinceLocatesChange
// Deviation: Go draws 400 streams from one seeded PCG stream per shift. With
// the local generator one such 400-stream draw (seed 41, 1σ) lands at p90 = 9
// against the bound 8, while most seeds give 6 or 7, as Go's does (median 1,
// p90 7). To keep the bounds unchanged and not depend on one draw, the errors
// are pooled over eight seeds (3200 streams per shift) and the same median
// and 90th-percentile bounds are applied to the pool.
#[test]
fn cusum_since_locates_change() {
    for (i, shift) in [1.0, 2.0, 3.0].into_iter().enumerate() {
        let mut errs = Vec::new();
        for k in 0..8u64 {
            let mut r = Rng::new(41 + i as u64 + 10 * k, 42);
            for _ in 0..400 {
                let mut c = Cusum::with_defaults(0.0, 1.0).unwrap();
                let mut start = -1i64;
                for j in 1..=WARMUP + 400 {
                    let mut x = r.norm();
                    if j > WARMUP {
                        x += shift;
                    }
                    if c.add(x) != Signal::None {
                        start = c.n() - c.since() + 1;
                        if j <= WARMUP {
                            start = -1; // a false alarm, not a test of since
                        }
                        break;
                    }
                }
                if start < 0 {
                    continue;
                }
                errs.push((start - (WARMUP as i64 + 1)).abs());
            }
        }
        errs.sort_unstable();
        let (med, p90) = (errs[errs.len() / 2], errs[errs.len() * 9 / 10]);
        assert!(
            med <= 2 && p90 <= 8,
            "{shift}σ: since off by a median {med} and p90 {p90}"
        );
    }
}

/// The mean number of samples to the first signal over reps streams of
/// N(shift, 1).
fn arl(mk: Make, shift: f64, reps: usize, seed: u64) -> f64 {
    let mut r = Rng::new(seed, 51);
    let mut total = 0usize;
    for _ in 0..reps {
        let mut d = mk();
        let mut n = 1;
        while d.add(r.norm() + shift) == Signal::None {
            n += 1;
        }
        total += n;
    }
    total as f64 / reps as f64
}

// ports detect_test.go: TestCUSUMARL
#[test]
fn cusum_arl() {
    fn h4() -> Box<dyn Detector> {
        Box::new(Cusum::new(0.0, 0.5, 4.0).unwrap())
    }
    for (name, mk, shift, lo, hi) in [
        ("h=4 in control", h4 as Make, 0.0, 120.0, 230.0),
        ("h=5 in control", cusum as Make, 0.0, 380.0, 560.0),
        ("h=4 1σ", h4 as Make, 1.0, 7.5, 9.5),
        ("h=5 1σ", cusum as Make, 1.0, 9.3, 11.5),
    ] {
        let got = arl(mk, shift, 4000, 61);
        assert!(
            (lo..=hi).contains(&got),
            "CUSUM {name}: ARL {got:.1} outside {lo}..{hi}"
        );
    }
}

// ports detect_test.go: TestEWMAChartARL
#[test]
fn ewma_chart_arl() {
    let got = arl(chart, 0.0, 4000, 62);
    assert!(
        (450.0..=680.0).contains(&got),
        "in-control ARL {got:.1}, documented about 560"
    );
    let got = arl(chart, 1.0, 4000, 63);
    assert!(
        (9.0..=11.5).contains(&got),
        "1σ ARL {got:.2}, documented about 10"
    );
}

// ports detect_test.go: TestPageHinkleyARL
#[test]
fn page_hinkley_arl() {
    let got = arl(ph, 0.0, 4000, 64);
    assert!(
        (390.0..=580.0).contains(&got),
        "in-control ARL {got:.1}, documented about 480"
    );
    let got = mean(&delays("PageHinkley", ph, 1.0, 65));
    assert!(
        (9.0..=13.5).contains(&got),
        "1σ delay after {WARMUP} samples {got:.2}, documented about 11 to 12"
    );
}
