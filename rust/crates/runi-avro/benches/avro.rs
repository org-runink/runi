// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Benchmarks: reading and writing 20,000 records of a string and three doubles
//! (null codec), plus deflate variants and all-core variants. For the all-core
//! rows ns/op is aggregate throughput: wall time divided by the containers every
//! thread processed together.

use std::hint::black_box;
use std::time::Instant;

use runi_avro::{
    CODEC_DEFLATE, CODEC_NULL, Decoder, Encoder, Error, read_ocf, read_ocf_bytes, write_ocf,
};

const SCHEMA: &str = concat!(
    r#"{"type":"record","name":"R","fields":[{"name":"name","type":"string"},"#,
    r#"{"name":"vals","type":{"type":"array","items":"double"}}]}"#
);

struct Row {
    name: String,
    vals: Vec<f64>,
}

fn marshal(e: &mut Encoder, v: &Row) {
    e.string(&v.name);
    e.float64_array(&v.vals);
}

fn unmarshal(d: &mut Decoder<'_>) -> Result<Row, Error> {
    Ok(Row {
        name: d.string()?,
        vals: d.float64_array()?,
    })
}

fn rows(n: usize) -> Vec<Row> {
    let mut s = 7u64;
    let mut f = move || {
        s = s.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = s;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    };
    (0..n)
        .map(|i| Row {
            name: format!("row-{i:06}"),
            vals: vec![f(), f(), f()],
        })
        .collect()
}

fn report(name: &str, ops: u64, ns: u128) {
    println!("{name:<40} {:>12.0} ns/op", ns as f64 / ops as f64);
}

fn single(name: &str, iters: u64, mut f: impl FnMut()) {
    for _ in 0..iters.div_ceil(10) {
        f();
    }
    let t = Instant::now();
    for _ in 0..iters {
        f();
    }
    report(name, iters, t.elapsed().as_nanos());
}

fn all_cores(name: &str, iters_per_thread: u64, f: impl Fn() + Sync) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get()) as u64;
    let t = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                for _ in 0..iters_per_thread {
                    f();
                }
            });
        }
    });
    report(
        &format!("{name} ({threads} threads)"),
        threads * iters_per_thread,
        t.elapsed().as_nanos(),
    );
}

fn main() {
    let rs = rows(20_000);
    let mut null_body = Vec::new();
    write_ocf(&mut null_body, SCHEMA, CODEC_NULL, &rs, marshal).unwrap();
    let mut deflate_body = Vec::new();
    write_ocf(&mut deflate_body, SCHEMA, CODEC_DEFLATE, &rs, marshal).unwrap();
    println!(
        "container: {} bytes null, {} bytes deflate",
        null_body.len(),
        deflate_body.len()
    );

    single("ReadOCF (reader, null)", 200, || {
        black_box(read_ocf(&null_body[..], unmarshal).unwrap());
    });
    single("ReadOCFBytes (null)", 200, || {
        black_box(read_ocf_bytes(&null_body, unmarshal).unwrap());
    });
    let mut buf = Vec::new();
    single("WriteOCF (null)", 200, || {
        buf.clear();
        write_ocf(&mut buf, SCHEMA, CODEC_NULL, &rs, marshal).unwrap();
        black_box(&buf);
    });
    single("ReadOCFBytes (deflate)", 100, || {
        black_box(read_ocf_bytes(&deflate_body, unmarshal).unwrap());
    });
    single("WriteOCF (deflate)", 100, || {
        buf.clear();
        write_ocf(&mut buf, SCHEMA, CODEC_DEFLATE, &rs, marshal).unwrap();
        black_box(&buf);
    });

    all_cores("ReadOCF (reader, null)", 50, || {
        black_box(read_ocf(&null_body[..], unmarshal).unwrap());
    });
    all_cores("WriteOCF (null)", 50, || {
        let mut b = Vec::new();
        write_ocf(&mut b, SCHEMA, CODEC_NULL, &rs, marshal).unwrap();
        black_box(b);
    });
    all_cores("WriteOCF (deflate)", 25, || {
        let mut b = Vec::new();
        write_ocf(&mut b, SCHEMA, CODEC_DEFLATE, &rs, marshal).unwrap();
        black_box(b);
    });
}
