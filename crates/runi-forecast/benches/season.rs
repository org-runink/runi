// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports season classical_perf_xyz_test.go on the same series (Go's PCG
//! stream, seed 7/11), plus all-core rows decomposing independent series on
//! one scoped thread per core. ns/op for all-core rows is aggregate throughput.

#[allow(unused_imports)] // its #[cfg(test)] module is not run without the harness
#[path = "../src/gorand.rs"]
mod gorand;

use std::hint::black_box;
use std::thread;
use std::time::Instant;

use gorand::GoRand;
use runi_forecast::season::{Options, classical, decompose};

fn bench_series(seed: u64, n: usize, period: usize) -> Vec<f64> {
    let mut r = GoRand::new(seed, 11);
    (0..n)
        .map(|i| {
            100.0
                + 0.05 * i as f64
                + 10.0 * (2.0 * std::f64::consts::PI * i as f64 / period as f64).sin()
                + r.norm_float64()
        })
        .collect()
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

fn all_core(name: &str, per: usize, f: impl Fn(&[f64]) + Sync) {
    let cores = thread::available_parallelism().map_or(1, |c| c.get());
    let data: Vec<Vec<f64>> = (0..cores * per)
        .map(|s| bench_series(100 + s as u64, 4000, 24))
        .collect();
    let t = Instant::now();
    thread::scope(|s| {
        for part in data.chunks(per) {
            let f = &f;
            s.spawn(move || part.iter().for_each(|x| f(x)));
        }
    });
    let ns = t.elapsed().as_nanos() as f64 / data.len() as f64;
    println!(
        "{:<44} {ns:>14.0} ns/op",
        format!("{name} all-core ({cores} threads)")
    );
}

fn main() {
    let x = bench_series(7, 4000, 24);
    let nb = Options {
        period: 24,
        max_changepoints: -1,
        ..Options::default()
    };
    let br = Options {
        period: 24,
        ..Options::default()
    };
    bench("ClassicalXYZ", 20000, || {
        black_box(classical(black_box(&x), 24).expect("classical"));
    });
    bench("DecomposeNoBreaksXYZ", 5000, || {
        black_box(decompose(black_box(&x), nb).expect("decompose"));
    });
    bench("DecomposeBreaksXYZ", 100, || {
        black_box(decompose(black_box(&x), br).expect("decompose"));
    });
    bench("DecomposeAutoXYZ", 40, || {
        black_box(decompose(black_box(&x), Options::default()).expect("decompose"));
    });
    all_core("ClassicalXYZ", 2000, |x| {
        black_box(classical(x, 24).expect("classical"));
    });
    all_core("DecomposeBreaksXYZ", 8, |x| {
        black_box(decompose(x, br).expect("decompose"));
    });
}
