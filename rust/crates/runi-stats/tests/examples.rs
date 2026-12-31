// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports example_test.go and significance_example_test.go: each Go Example's
// `// Output:` block is asserted as the exact string the example prints.

use std::fmt::Write;

// ports example_test.go: Example
#[test]
fn example_describe_and_fence() {
    let latency_ms = [
        120.0,
        132.0,
        118.0,
        f64::NAN,
        125.0,
        410.0,
        128.0,
        122.0,
        131.0,
        119.0,
    ];
    let mut out = String::new();
    let s = runi_stats::describe(&latency_ms);
    writeln!(
        out,
        "n={} nan={} mean={:.1} median={:.1} max={:.0}",
        s.n, s.nan, s.mean, s.median, s.max
    )
    .unwrap();
    let fence = s.q3 + 1.5 * (s.q3 - s.q1);
    for v in latency_ms {
        if v > fence {
            writeln!(out, "outlier: {v:.0} (fence {fence:.1})").unwrap();
        }
    }
    assert_eq!(
        out,
        "n=9 nan=1 mean=156.1 median=125.0 max=410\noutlier: 410 (fence 147.5)\n"
    );
}

// ports example_test.go: ExampleCorrelate
#[test]
fn example_correlate() {
    let temp: Vec<f64> = (0..24).map(|i| 15.0 + f64::from(i % 12)).collect();
    let sales: Vec<f64> = (0..24)
        .map(|i| 40.0 + 3.0 * temp[i as usize] + f64::from((i * 7) % 5))
        .collect();
    let c = runi_stats::correlate(&temp, &sales);
    let ok = c.is_some();
    let c = c.unwrap_or_default();
    let out = format!(
        "ok={ok} n={} r={:.3} significant={}",
        c.n, c.r, c.significant
    );
    assert_eq!(out, "ok=true n=24 r=0.991 significant=true");
}

// ports significance_example_test.go: ExampleTrend
#[test]
fn example_trend() {
    let weekly = [12.0, 14.0, 13.0, 15.0, 17.0, 16.0, 18.0, 20.0, 19.0, 21.0];
    let t = runi_stats::trend(&weekly);
    let out = format!(
        "slope {:.2} per week, rising: {}",
        t.slope,
        t.rising(runi_stats::DEFAULT_ALPHA)
    );
    assert_eq!(out, "slope 0.96 per week, rising: true");
}

// ports significance_example_test.go: ExampleBenjaminiHochberg
#[test]
fn example_benjamini_hochberg() {
    let p = [0.001, 0.008, 0.039, 0.041, 0.042, 0.06];
    let (_, keep) = runi_stats::benjamini_hochberg(&p, 0.05);
    assert_eq!(keep, [true, true, false, false, false, false]);
}
