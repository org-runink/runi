// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::super::{Order, fit, rmse};

/// loadSeries from example_test.go.
fn load_series() -> (Vec<f64>, Vec<f64>) {
    const N: usize = 100;
    let mut y = vec![0.0; N];
    let mut x = vec![0.0; N];
    let mut seed = 7u64;
    let mut shock = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * 0.5
    };
    let (mut nt, mut prev) = (0.0, 0.0);
    for i in 0..N {
        let e = shock();
        nt = 0.6 * nt + e + 0.3 * prev;
        prev = e;
        x[i] = (i % 7) as f64;
        y[i] = 10.0 + 2.0 * x[i] + nt;
    }
    (y, x)
}

/// stats.SplitIndex from runi/stats (not part of this crate).
fn split_index(n: usize, frac: f64) -> usize {
    if n < 2 || frac <= 0.0 || frac >= 1.0 || frac.is_nan() {
        return 0;
    }
    ((frac * n as f64).round() as usize).clamp(1, n - 1)
}

// ports example_test.go: Example_pipeline. The "Output:" lines are asserted as
// formatted strings; stats.Describe is reduced to the count and mean it prints.
#[test]
fn example_pipeline() {
    let (y, x) = load_series();
    let mean = y.iter().sum::<f64>() / y.len() as f64;
    assert_eq!(format!("n={} mean={:.1}", y.len(), mean), "n=100 mean=15.8");
    let k = split_index(y.len(), 0.8);
    let (y_train, y_test) = y.split_at(k);
    let (x_train, x_test) = x.split_at(k);
    let m = fit(y_train, x_train, 1, Order { p: 1, d: 0, q: 1 }).expect("fit");
    let f = m.forecast(y_test.len(), x_test, 0.05).expect("forecast");
    let inside = (0..y_test.len())
        .filter(|&i| y_test[i] >= f.lo[i] && y_test[i] <= f.hi[i])
        .count();
    assert_eq!(
        format!(
            "rmse<1={} held={}/{}",
            rmse(y_test, &f.point) < 1.0,
            inside,
            y_test.len()
        ),
        "rmse<1=true held=17/20"
    );
}
