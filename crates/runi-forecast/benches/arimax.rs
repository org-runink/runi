// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports arimax bench_test.go, plus an all-core fit row (independent series
//! fitted on one scoped thread per core). ns/op is wall time per operation;
//! for the all-core row it is aggregate throughput.

use std::hint::black_box;
use std::thread;
use std::time::Instant;

use runi_forecast::arimax::{Order, acf, fit, least_squares};

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

fn synth(seed: u64, n: usize, phi: f64, beta: f64) -> (Vec<f64>, Vec<f64>) {
    let mut g = Lcg(seed);
    let (mut y, mut x) = (vec![0.0; n], vec![0.0; n]);
    let mut e = 0.0;
    for i in 0..n {
        x[i] = (i as f64 / 11.0).sin() * 10.0 + i as f64 * 0.01;
        e = phi * e + g.next();
        y[i] = 5.0 + beta * x[i] + e;
    }
    (y, x)
}

fn bench(name: &str, iters: u64, mut f: impl FnMut()) {
    for _ in 0..iters.div_ceil(10) {
        f();
    }
    let t = Instant::now();
    for _ in 0..iters {
        f();
    }
    let ns = t.elapsed().as_nanos() as f64 / iters as f64;
    println!("{name:<44} {ns:>14.0} ns/op");
}

const ORD: Order = Order { p: 1, d: 0, q: 1 };

fn main() {
    for (n, iters) in [(100, 2000), (500, 400), (2000, 100), (10000, 20)] {
        let (y, x) = synth(1, n, 0.6, 2.5);
        bench(&format!("Fit/n={n}/ARIMAX(1,0,1)+1x"), iters, || {
            black_box(fit(black_box(&y), &x, 1, ORD).expect("fit"));
        });
    }
    let (y, x) = synth(2, 2000, 0.6, 2.5);
    let m = fit(&y, &x, 1, ORD).expect("fit");
    let xf = [0.0; 24];
    bench("Forecast", 20000, || {
        black_box(m.forecast(24, black_box(&xf), 0.05).expect("forecast"));
    });
    let (y, _) = synth(3, 5000, 0.7, 1.0);
    bench("ACF", 2000, || {
        black_box(acf(black_box(&y), 40));
    });
    const N: usize = 5000;
    const K: usize = 8;
    let cols = K + 1;
    let mut base = vec![0.0; N * cols];
    let mut yq = vec![0.0; N];
    let mut g = Lcg(9);
    for i in 0..N {
        base[i * cols] = 1.0;
        for j in 0..K {
            base[i * cols + 1 + j] = g.next();
        }
        yq[i] = g.next();
    }
    let mut design = vec![0.0; base.len()];
    bench("OLSQR", 500, || {
        design.copy_from_slice(&base);
        black_box(least_squares(&mut design, &yq, N, cols).expect("ols"));
    });

    // All-core: 8 fits per core of independent n=500 series.
    let cores = thread::available_parallelism().map_or(1, |c| c.get());
    let per = 8;
    let data: Vec<(Vec<f64>, Vec<f64>)> = (0..cores * per)
        .map(|s| synth(100 + s as u64, 500, 0.6, 2.5))
        .collect();
    let t = Instant::now();
    thread::scope(|s| {
        for part in data.chunks(per) {
            s.spawn(move || {
                for (y, x) in part {
                    black_box(fit(y, x, 1, ORD).expect("fit"));
                }
            });
        }
    });
    let ns = t.elapsed().as_nanos() as f64 / data.len() as f64;
    println!(
        "{:<44} {ns:>14.0} ns/op",
        format!("Fit/n=500 all-core ({cores} threads)")
    );
}
