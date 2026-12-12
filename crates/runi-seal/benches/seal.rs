// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::hint::black_box;
use std::time::Instant;

use runi_seal::{Kek, Sealer};

fn bench(name: &str, iters: u32, mut f: impl FnMut()) {
    for _ in 0..iters / 10 {
        f();
    }
    let t = Instant::now();
    for _ in 0..iters {
        f();
    }
    let ns = t.elapsed().as_nanos() as f64 / f64::from(iters);
    println!("{name:<24} {ns:>12.1} ns/op");
}

fn main() {
    let kek = Kek::from_bytes([7; 32], "bench").expect("kek");
    for (label, size, iters) in [("1KiB", 1024usize, 20_000u32), ("64KiB", 65536, 1_000)] {
        let data = vec![0x5Au8; size];
        bench(&format!("Seal/{label}"), iters, || {
            black_box(kek.seal(b"bench/ctx", black_box(&data)).expect("seal"));
        });
        let sealed = kek.seal(b"bench/ctx", &data).expect("seal");
        bench(&format!("Open/{label}"), iters, || {
            black_box(kek.open(b"bench/ctx", black_box(&sealed)).expect("open"));
        });
    }
}
