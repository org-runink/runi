// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::{
    CODEC_DEFLATE, CODEC_NULL, compressors_built, decompressors_built, read_ocf, read_ocf_bytes,
    write_ocf,
};

#[test]
fn read_ocf_bytes_matches_read_ocf() {
    let want = sample_events();
    for codec in [CODEC_NULL, CODEC_DEFLATE] {
        let mut buf = Vec::new();
        write_ocf(&mut buf, TEST_SCHEMA, codec, &want, marshal_ev).unwrap();
        let (hr, via_reader) = read_ocf(&buf[..], unmarshal_ev).unwrap();
        let (hb, via_bytes) = read_ocf_bytes(&buf, unmarshal_ev).unwrap();
        assert_eq!(hb.schema, hr.schema);
        assert_eq!(hb.codec, hr.codec);
        assert_eq!(via_bytes, via_reader);
        assert_eq!(via_bytes, want, "{codec}");
    }
}

#[test]
fn read_ocf_bytes_does_not_alias_its_input() {
    let want = sample_events();
    let mut buf = Vec::new();
    write_ocf(&mut buf, TEST_SCHEMA, CODEC_NULL, &want, marshal_ev).unwrap();
    let (_, got) = read_ocf_bytes(&buf, unmarshal_ev).unwrap();
    buf.iter_mut().for_each(|b| *b = 0xff);
    assert_eq!(got, want);
}

#[test]
fn read_ocf_bytes_rejects_a_truncated_container() {
    let mut full = Vec::new();
    write_ocf(
        &mut full,
        TEST_SCHEMA,
        CODEC_DEFLATE,
        &sample_events(),
        marshal_ev,
    )
    .unwrap();
    let mut empty = Vec::new();
    write_ocf(
        &mut empty,
        TEST_SCHEMA,
        CODEC_DEFLATE,
        &[] as &[Ev],
        marshal_ev,
    )
    .unwrap();
    for n in empty.len() + 1..full.len() {
        assert!(
            read_ocf_bytes(&full[..n], unmarshal_ev).is_err(),
            "accepted a container truncated to {n} of {} bytes",
            full.len()
        );
    }
    assert!(read_ocf_bytes(&[], unmarshal_ev).is_err());
}

//
// The counters are process-wide and other tests run on other threads, each
// of which may build its own (per-thread) state; the bound n/2 absorbs that.
#[test]
fn write_ocf_does_not_build_a_compressor_per_call() {
    let recs = sample_events();
    let n = 500u64;
    let before = compressors_built();
    for _ in 0..n {
        write_ocf(
            &mut io::sink(),
            TEST_SCHEMA,
            CODEC_DEFLATE,
            &recs,
            marshal_ev,
        )
        .unwrap();
    }
    let built = compressors_built() - before;
    assert!(built <= n / 2, "{n} containers built {built} compressors");
}

#[test]
fn read_ocf_does_not_build_a_decompressor_per_call() {
    let mut buf = Vec::new();
    write_ocf(
        &mut buf,
        TEST_SCHEMA,
        CODEC_DEFLATE,
        &sample_events(),
        marshal_ev,
    )
    .unwrap();
    let n = 500u64;
    let before = decompressors_built();
    for _ in 0..n {
        read_ocf_bytes(&buf, unmarshal_ev).unwrap();
    }
    let built = decompressors_built() - before;
    assert!(built <= n / 2, "{n} containers built {built} decompressors");
}

// The pools are per thread, so fan-out across
// cores builds at most one state per thread, never one per call.
#[test]
fn pools_scale_across_threads() {
    let recs = sample_events();
    let threads = 4u64;
    let per = 100u64;
    let before = compressors_built();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                for _ in 0..per {
                    let mut buf = Vec::new();
                    write_ocf(&mut buf, TEST_SCHEMA, CODEC_DEFLATE, &recs, marshal_ev).unwrap();
                    assert_eq!(read_ocf_bytes(&buf, unmarshal_ev).unwrap().1, recs);
                }
            });
        }
    });
    let built = compressors_built() - before;
    assert!(
        built < threads * per / 2,
        "{built} compressors for {} writes",
        threads * per
    );
}
