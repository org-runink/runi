// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The Go package's benchmarks (indexbench_test.go, crossperf_test.go) over
//! the same corpus shapes, timed with Instant over a fixed iteration count.
//! Search is also run on every core at once against one shared index, which is
//! what the PARALLELISM rule asks of a Send + Sync read path.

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

/// indexbench_test.go: benchCorpus.
fn bench_corpus(n: usize) -> Vec<Document> {
    let mut r = Rng(1);
    let vocab: Vec<String> = (0..400).map(|i| format!("term{i}")).collect();
    (0..n)
        .map(|i| {
            let w = 60 + r.n(60);
            let words: Vec<&str> = (0..w).map(|_| vocab[r.n(vocab.len())].as_str()).collect();
            Document::new(format!("d{i}"), words.join(" "))
        })
        .collect()
}

/// crossperf_test.go: crossCorpusXYZ.
fn cross_corpus(n: usize, words: usize) -> (Vec<Document>, Vec<String>) {
    let mut r = Rng(7);
    let vocab: Vec<String> = (0..2000).map(|i| format!("term{i:04}")).collect();
    let docs = (0..n)
        .map(|i| {
            let ws: Vec<&str> = (0..words)
                .map(|_| vocab[r.n(vocab.len())].as_str())
                .collect();
            Document::new(i.to_string(), ws.join(" "))
        })
        .collect();
    let queries = (0..200)
        .map(|_| {
            format!(
                "term{:04} term{:04} term{:04}",
                r.n(2000),
                r.n(2000),
                r.n(2000)
            )
        })
        .collect();
    (docs, queries)
}

fn bench(name: &str, iters: u32, mut f: impl FnMut()) {
    f(); // warm up
    let t = Instant::now();
    for _ in 0..iters {
        f();
    }
    let ns = t.elapsed().as_nanos() as f64 / f64::from(iters);
    println!("{name:<40} {ns:>14.0} ns/op  ({iters} iters)");
}

/// Every core runs f concurrently; reports wall time divided by the total
/// number of operations, i.e. the throughput per operation.
fn bench_all_cores(name: &str, iters: u32, f: impl Fn() + Sync) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    f();
    let t = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                for _ in 0..iters {
                    f();
                }
            });
        }
    });
    let ns = t.elapsed().as_nanos() as f64 / (f64::from(iters) * threads as f64);
    let label = format!("{name} x{threads}");
    println!("{label:<40} {ns:>14.0} ns/op  ({iters} iters per thread)");
}

fn main() {
    let docs = bench_corpus(5000);
    bench("IndexBuild", 50, || {
        black_box(Index::new(black_box(&docs), Options::default()));
    });

    let (docs, queries) = cross_corpus(5000, 120);
    bench("CrossIndexBuildXYZ", 30, || {
        black_box(Index::new(black_box(&docs), Options::default()));
    });
    let ix = Index::new(&docs, Options::default());
    let run_queries = |k: usize| {
        for q in &queries {
            black_box(ix.search(black_box(q), k));
        }
    };
    bench("CrossQueryXYZ (200 queries, k=10)", 100, || run_queries(10));
    bench_all_cores("CrossQueryXYZ (200 queries, k=10)", 50, || run_queries(10));
    bench("CrossQueryAllXYZ (200 queries, k=0)", 50, || run_queries(0));
    bench_all_cores("CrossQueryAllXYZ (200 queries, k=0)", 25, || run_queries(0));

    let (mut docs, _) = cross_corpus(200_000, 12);
    for (i, d) in docs.iter_mut().enumerate() {
        if i % 20000 == 0 {
            d.text.push_str(" needle");
        }
    }
    let ix = Index::new(&docs, Options::default());
    let selective = || {
        for _ in 0..200 {
            black_box(ix.search(black_box("needle"), 10));
        }
    };
    bench("CrossQuerySelectiveXYZ (200 queries)", 2000, selective);
    bench_all_cores("CrossQuerySelectiveXYZ (200 queries)", 1000, selective);
}
