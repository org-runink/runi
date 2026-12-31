// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports perfbench_sprk_test.go: BenchmarkSpearmanShapesSPRK (every column
// shape, new against the implementation the packed-key ranking replaced).

mod common;

use std::hint::black_box;

fn sortable_bits(v: f64) -> u64 {
    let b = v.to_bits();
    if b & (1 << 63) != 0 {
        !b
    } else {
        b | (1 << 63)
    }
}

/// The eight-pass key+index radix the old ranking used.
fn radix_sort_old(keys: &mut [u64], idx: &mut [i32]) {
    let n = keys.len();
    if n < 2 {
        return;
    }
    let mut tmp_k = vec![0u64; n];
    let mut tmp_i = vec![0i32; n];
    let mut count = [0usize; 256];
    for shift in (0..64).step_by(8) {
        count.fill(0);
        for &k in keys.iter() {
            count[((k >> shift) & 0xff) as usize] += 1;
        }
        if count[((keys[0] >> shift) & 0xff) as usize] == n {
            continue;
        }
        let mut sum = 0;
        for c in count.iter_mut() {
            let v = *c;
            *c = sum;
            sum += v;
        }
        for (i, &k) in keys.iter().enumerate() {
            let d = ((k >> shift) & 0xff) as usize;
            let p = count[d];
            count[d] = p + 1;
            tmp_k[p] = k;
            tmp_i[p] = idx[i];
        }
        keys.copy_from_slice(&tmp_k);
        idx.copy_from_slice(&tmp_i);
    }
}

fn ranks_old(x: &[f64]) -> Vec<f64> {
    let n = x.len();
    let mut keys: Vec<u64> = x.iter().map(|&v| sortable_bits(v)).collect();
    let mut idx: Vec<i32> = (0..n as i32).collect();
    radix_sort_old(&mut keys, &mut idx);
    let mut out = vec![0.0; n];
    let mut i = 0;
    while i < n {
        let mut j = i;
        while j + 1 < n && keys[j + 1] == keys[i] {
            j += 1;
        }
        let avg = ((i + 1) as f64 + (j + 1) as f64) / 2.0;
        for &k in &idx[i..=j] {
            out[k as usize] = avg;
        }
        i = j + 1;
    }
    out
}

fn pearson_old(x: &[f64], y: &[f64]) -> f64 {
    let (mx, my) = (runi_stats::mean(x), runi_stats::mean(y));
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for (&a, &b) in x.iter().zip(y) {
        let (dx, dy) = (a - mx, b - my);
        sxy += dx * dy;
        sxx += dx * dx;
        syy += dy * dy;
    }
    let den = (sxx * syy).sqrt();
    if den == 0.0 { f64::NAN } else { sxy / den }
}

fn spearman_old(x: &[f64], y: &[f64]) -> f64 {
    pearson_old(&ranks_old(x), &ranks_old(y))
}

fn main() {
    const N: usize = 200_000;
    let mut r = common::Rng::new(7);
    let base = 1.0f64.to_bits();
    let names = ["normal", "sorted", "constant", "tied", "one prefix"];
    let shapes: Vec<Vec<f64>> = names
        .iter()
        .map(|&name| {
            (0..N)
                .map(|i| match name {
                    "normal" => r.norm(),
                    "sorted" => i as f64,
                    "constant" => 1.25,
                    "tied" => r.intn(16) as f64,
                    _ => f64::from_bits(base + (N - i) as u64),
                })
                .collect()
        })
        .collect();
    let mut ry = common::Rng::new(11);
    let y: Vec<f64> = (0..N).map(|_| ry.norm()).collect();
    for (name, x) in names.iter().zip(&shapes) {
        common::bench(&format!("SpearmanShapes/{name}/new"), 100, || {
            runi_stats::spearman(black_box(x), black_box(&y))
        });
        common::bench(&format!("SpearmanShapes/{name}/old"), 40, || {
            spearman_old(black_box(x), black_box(&y))
        });
    }
}
