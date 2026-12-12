// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Go's bench_test.go: 2 000 model replies, each prose around a fenced JSON
//! object, decoded one at a time; plus the same fanned out over every core.

use std::hint::black_box;
use std::time::Instant;

use runi_salvage::{Object, Slot, decode, decode_general, scan};

#[derive(Default)]
struct Verdict {
    id: i64,
    verdict: String,
    score: f64,
    notes: String,
}

impl Object for Verdict {
    const FIELDS: &'static [&'static str] = &["id", "verdict", "score", "notes"];
    fn field(&mut self, i: usize) -> Slot<'_> {
        match i {
            0 => Slot::I64(&mut self.id),
            1 => Slot::Str(&mut self.verdict),
            2 => Slot::F64(&mut self.score),
            _ => Slot::Str(&mut self.notes),
        }
    }
}

fn replies(n: usize) -> Vec<String> {
    (0..n)
        .map(|i| {
            format!(
                "Sure — here is the result you asked for.\n\n```json\n{{\"id\":{i},\"verdict\":\"pass\",\"score\":{:.3},\"notes\":\"line {i} of the reply\"}}\n```\n\nLet me know if you need anything else.",
                i as f64 * 0.37
            )
        })
        .collect()
}

fn run(name: &str, n: usize, mut f: impl FnMut(usize)) {
    let t = Instant::now();
    for i in 0..n {
        f(i);
    }
    println!(
        "{name:<36} {:>9.1} ns/op",
        t.elapsed().as_nanos() as f64 / n as f64
    );
}

fn main() {
    let texts = replies(2000);
    const N: usize = 400_000;
    run("DecodeReply", N, |i| {
        let mut v = Verdict::default();
        decode(black_box(&texts[i % texts.len()]), &mut v).expect("decodes");
        black_box(&v);
    });
    run("DecodeReplyGeneralPath", N / 4, |i| {
        let mut v = Verdict::default();
        decode_general(black_box(&texts[i % texts.len()]), &mut v).expect("decodes");
        black_box(&v);
    });
    run("ScanReply", N, |i| {
        black_box(scan(black_box(&texts[i % texts.len()])));
    });
    const PROSE: &str = "I could not produce a card for this request, because the input did not name a lane, a depot or a window. Ask again with one.";
    run("DecodeProse", N, |_| {
        let mut v = Verdict::default();
        let _ = decode(black_box(PROSE), &mut v);
    });

    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let per = N / 4;
    let t = Instant::now();
    std::thread::scope(|s| {
        for k in 0..threads {
            let texts = &texts;
            s.spawn(move || {
                for i in 0..per {
                    let mut v = Verdict::default();
                    decode(black_box(&texts[(i + k) % texts.len()]), &mut v).expect("decodes");
                    black_box(&v);
                }
            });
        }
    });
    let ops = (per * threads) as f64;
    let el = t.elapsed().as_nanos() as f64;
    println!(
        "{:<36} {:>9.1} ns/op  ({:.1} Mops/s)",
        format!("DecodeReply all cores ({threads})"),
        el / ops,
        ops / el * 1e3
    );
}
