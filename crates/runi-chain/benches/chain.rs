// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! No Go benchmark exists for chain; these time the paths riverd leans on:
//! appending one record and verifying a segment from a checkpoint.

use std::hint::black_box;
use std::time::Instant;

use runi_chain::*;

fn main() {
    const N: u64 = 200_000;
    let body =
        br#"{"event":"restart","unit":"riverd","node":"n1","at":"2026-11-28T00:00:00Z"}"#.to_vec();
    let mut c = Chain::new(bound);
    let start = Instant::now();
    let mut links = Vec::with_capacity(N as usize);
    for _ in 0..N {
        links.push(c.append(black_box(body.clone())));
    }
    println!(
        "Chain.append (76-byte body)              {:>9.1} ns/op",
        start.elapsed().as_nanos() as f64 / N as f64
    );
    let cp = Checkpoint::default();
    let start = Instant::now();
    black_box(cp.verify(bound, black_box(&links)).expect("verifies"));
    println!(
        "Checkpoint.verify per link                {:>9.1} ns/op",
        start.elapsed().as_nanos() as f64 / N as f64
    );
    // Verification fans out: disjoint segments, each from its own checkpoint.
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let per = links.len() / threads;
    let start = Instant::now();
    std::thread::scope(|s| {
        for t in 0..threads {
            let seg = &links[t * per..(t + 1) * per];
            let root = if t == 0 {
                String::new()
            } else {
                links[t * per - 1].hash.clone()
            };
            s.spawn(move || black_box(verify_from(bound, &root, seg).expect("segment")));
        }
    });
    println!(
        "verify_from, {threads} segments in parallel     {:>9.1} ns/link",
        start.elapsed().as_nanos() as f64 / (per * threads) as f64
    );
}
