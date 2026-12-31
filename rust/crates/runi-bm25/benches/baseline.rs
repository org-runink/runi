// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Baseline harness: a 10 000 document index build and single-query latency, reported as the median and the
//! p99 of per-operation times over at least five runs. `cargo bench -p runi-bm25 --bench baseline`.

use std::hint::black_box;
use std::time::Instant;

use runi_bm25::{Document, Index, Options};

struct Rng(u64);

impl Rng {
    fn n(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
}

fn corpus(n: usize, words: usize, vocab: usize) -> (Vec<Document>, Vec<String>) {
    let mut r = Rng(11);
    let v: Vec<String> = (0..vocab).map(|i| format!("term{i:04}")).collect();
    let docs = (0..n)
        .map(|i| {
            let ws: Vec<&str> = (0..words).map(|_| v[r.n(vocab)].as_str()).collect();
            Document::new(format!("doc{i}"), ws.join(" "))
        })
        .collect();
    let queries = (0..200)
        .map(|_| {
            format!(
                "term{:04} term{:04} term{:04}",
                r.n(vocab),
                r.n(vocab),
                r.n(vocab)
            )
        })
        .collect();
    (docs, queries)
}

fn report(name: &str, mut samples: Vec<f64>) {
    samples.sort_by(f64::total_cmp);
    let med = samples[samples.len() / 2];
    let p99 = samples[(samples.len() * 99 / 100).min(samples.len() - 1)];
    println!(
        "{name:<34} median {med:>12.0} ns  p99 {p99:>12.0} ns  (n={})",
        samples.len()
    );
}

/// Median of the per-run medians is what we quote: each run times every operation once.
fn runs(name: &str, reps: usize, mut op: impl FnMut(usize)) {
    op(0);
    let mut all = Vec::new();
    for _ in 0..reps {
        let t = Instant::now();
        op(0);
        all.push(t.elapsed().as_nanos() as f64);
    }
    report(name, all);
}

fn main() {
    let (docs, queries) = corpus(10_000, 100, 3000);
    let bytes: usize = docs.iter().map(|d| d.text.len()).sum();
    runs("build 10k docs (1 MB text)", 9, |_| {
        black_box(Index::new(black_box(&docs), Options::default()));
    });
    let ix = Index::new(&docs, Options::default());
    for (label, k) in [
        ("k=10", 10usize),
        ("k=1", 1),
        ("k=100", 100),
        ("k=0 (all hits)", 0),
    ] {
        let mut s = Vec::new();
        for _ in 0..9 {
            for q in &queries {
                let t = Instant::now();
                black_box(ix.search(black_box(q), k));
                s.push(t.elapsed().as_nanos() as f64);
            }
        }
        report(&format!("query {label}"), s);
    }
    println!("corpus bytes {bytes}");
}
