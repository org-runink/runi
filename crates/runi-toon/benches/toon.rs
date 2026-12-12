// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The Go package's bench_test.go over the same 2,000-row documents, timed
//! with Instant over a fixed iteration count. Encode and decode are pure, so
//! each is also run on every core at once to show they scale.

use std::collections::BTreeMap;
use std::hint::black_box;
use std::time::Instant;

use runi_toon::{Options, Value, decode, encode, encode_with, object, toon_struct};

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Finding {
        id: i64 => json "id",
        severity: String => json "severity",
        file: String => json "file",
        line: i64 => json "line",
        score: f64 => json "score",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Report {
        findings: Vec<Finding> => json "findings",
    }
}

/// bench_test.go: benchStructs.
fn bench_structs(n: usize) -> Report {
    Report {
        findings: (0..n)
            .map(|i| Finding {
                id: i as i64,
                severity: ["low", "high", "medium"][i % 3].into(),
                file: format!("internal/pkg{}/file.go", i % 40),
                line: (i % 900) as i64,
                score: (i % 97) as f64 / 8.0,
            })
            .collect(),
    }
}

/// bench_test.go: benchDoc.
fn bench_doc(n: usize) -> Value {
    let rows = (0..n)
        .map(|i| {
            object([
                ("id", Value::Int(i as i64)),
                ("severity", Value::from(["low", "high", "medium"][i % 3])),
                (
                    "file",
                    Value::from(format!("internal/pkg{}/file.go", i % 40)),
                ),
                ("line", Value::Int((i % 900) as i64)),
            ])
        })
        .collect();
    object([("findings", Value::Array(rows))])
}

fn bench(name: &str, iters: u32, mut f: impl FnMut()) {
    f();
    let t = Instant::now();
    for _ in 0..iters {
        f();
    }
    let ns = t.elapsed().as_nanos() as f64 / f64::from(iters);
    println!("{name:<32} {ns:>12.0} ns/op  ({iters} iters)");
}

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
    println!("{label:<32} {ns:>12.0} ns/op  ({iters} iters per thread)");
}

fn main() {
    let doc = bench_doc(2000);
    let enc = || {
        black_box(encode(black_box(&doc)).unwrap());
    };
    bench("Encode", 500, enc);
    bench_all_cores("Encode", 200, enc);

    let text = encode(&doc).unwrap();
    let dec = || {
        black_box(decode::<BTreeMap<String, Value>>(black_box(&text)).unwrap());
    };
    bench("Decode", 500, dec);
    bench_all_cores("Decode", 200, dec);

    let r = bench_structs(2000);
    let enc_s = || {
        black_box(encode(black_box(&r)).unwrap());
    };
    bench("EncodeStruct", 500, enc_s);
    bench_all_cores("EncodeStruct", 200, enc_s);
    let tab = Options { delimiter: '\t' };
    bench("EncodeStructTab", 500, || {
        black_box(encode_with(black_box(&r), tab).unwrap());
    });

    let stext = encode(&r).unwrap();
    let dec_s = || {
        black_box(decode::<Report>(black_box(&stext)).unwrap());
    };
    bench("DecodeStruct", 500, dec_s);
    bench_all_cores("DecodeStruct", 200, dec_s);
}
