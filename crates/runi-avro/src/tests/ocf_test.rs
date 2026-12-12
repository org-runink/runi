// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::inflate::Inflater;
use crate::{CODEC_DEFLATE, CODEC_NULL, read_ocf, read_ocf_partial, write_ocf};

fn write(codec: &str, recs: &[Ev]) -> Vec<u8> {
    let mut buf = Vec::new();
    write_ocf(&mut buf, TEST_SCHEMA, codec, recs, marshal_ev).unwrap();
    buf
}

/// The magic, a two-entry header (schema + codec), and a sync marker.
fn header(codec: &[u8], sync: &[u8; 16]) -> Vec<u8> {
    let mut h = Encoder::new();
    h.long(2);
    h.string("avro.schema");
    h.blob(TEST_SCHEMA.as_bytes());
    h.string("avro.codec");
    h.blob(codec);
    h.long(0);
    let mut c = vec![b'O', b'b', b'j', 1];
    c.extend_from_slice(h.bytes());
    c.extend_from_slice(sync);
    c
}

#[test]
fn ocf_round_trips_every_codec() {
    for codec in [CODEC_NULL, CODEC_DEFLATE] {
        let want = sample_events();
        let buf = write(codec, &want);
        let (hdr, got) = read_ocf(&buf[..], unmarshal_ev).unwrap();
        assert_eq!(hdr.schema, TEST_SCHEMA, "{codec}: schema not preserved");
        assert_eq!(hdr.codec, codec);
        assert_eq!(got.len(), want.len());
        for (g, w) in got.iter().zip(&want) {
            assert!(equal_ev(g, w), "{codec}: {g:?} != {w:?}");
        }
    }
}

//
// The decoder in this crate is exercised here against this crate's own encoder;
// see deflate_test.rs for the compressor and decompressor tests on their own.
#[test]
fn ocf_deflate_block_is_raw_deflate_not_zlib_or_gzip() {
    let recs = sample_events();
    let buf = write(CODEC_DEFLATE, &recs);
    let block = block_payload(&buf);
    assert!(block.len() >= 2);
    assert!(
        !(block[0] == 0x78 && matches!(block[1], 0x01 | 0x5e | 0x9c | 0xda)),
        "zlib header; the Avro spec requires raw DEFLATE"
    );
    assert!(!(block[0] == 0x1f && block[1] == 0x8b), "gzip header");
    let mut inflated = Vec::new();
    Inflater::new()
        .inflate(&block, &mut inflated)
        .expect("raw DEFLATE");
    let mut e = Encoder::new();
    for r in &recs {
        marshal_ev(&mut e, r);
    }
    assert_eq!(inflated, e.bytes());
}

#[test]
fn ocf_empty_container_is_valid_and_reads_back_empty() {
    let buf = write(CODEC_DEFLATE, &[]);
    let (hdr, got) = read_ocf(&buf[..], unmarshal_ev).unwrap();
    assert!(got.is_empty());
    assert_eq!(hdr.schema, TEST_SCHEMA);
}

#[test]
fn ocf_reads_spec_conformant_multi_block_container() {
    let recs = sample_events();
    let sync = [9, 8, 7, 6, 5, 4, 3, 2, 1, 0, 1, 2, 3, 4, 5, 6];
    let mut buf = header(CODEC_NULL.as_bytes(), &sync);
    for r in &recs {
        let mut body = Encoder::new();
        marshal_ev(&mut body, r);
        let mut blk = Encoder::new();
        blk.long(1);
        blk.long(body.len() as i64);
        buf.extend_from_slice(blk.bytes());
        buf.extend_from_slice(body.bytes());
        buf.extend_from_slice(&sync);
    }
    let (_, got) = read_ocf(&buf[..], unmarshal_ev).unwrap();
    assert_eq!(got, recs, "the reader stopped after the first block");
}

#[test]
fn ocf_rejects_bad_magic() {
    let b = write(CODEC_NULL, &sample_events());
    for (name, idx, val) in [("wrong text", 0, b'X'), ("wrong version", 3, 2)] {
        let mut c = b.clone();
        c[idx] = val;
        let err = read_ocf(&c[..], unmarshal_ev).unwrap_err();
        assert!(err.to_string().contains("magic"), "{name}: {err}");
    }
}

#[test]
fn ocf_detects_sync_marker_corruption() {
    let mut b = write(CODEC_NULL, &sample_events());
    let n = b.len();
    b[n - 1] ^= 0xff;
    let err = read_ocf(&b[..], unmarshal_ev).unwrap_err();
    assert!(err.to_string().contains("sync"), "{err}");
}

#[test]
fn ocf_detects_block_framing_corruption() {
    let recs = sample_events();
    let orig = write(CODEC_NULL, &recs);
    let payload_len = block_payload(&orig).len();
    let payload_start = orig.len() - 16 - payload_len;
    let mut sz = Encoder::new();
    sz.long(payload_len as i64);
    let size_start = payload_start - sz.len();
    for i in size_start..payload_start {
        let mut c = orig.clone();
        c[i] ^= 0x02;
        assert!(
            read_ocf(&c[..], unmarshal_ev).is_err(),
            "flipping block size byte {} produced no error",
            i - size_start
        );
    }
}

#[test]
fn ocf_rejects_understated_block_count() {
    let recs = sample_events();
    let orig = write(CODEC_NULL, &recs);
    let payload_len = block_payload(&orig).len();
    let payload_start = orig.len() - 16 - payload_len;
    let mut sz = Encoder::new();
    sz.long(payload_len as i64);
    let count_byte = payload_start - sz.len() - 1;
    let mut c = orig.clone();
    assert_eq!(c[count_byte], 0x06, "zigzag(3)");
    c[count_byte] = 0x04;
    let err = read_ocf(&c[..], unmarshal_ev).unwrap_err();
    assert!(err.to_string().contains("understated"), "{err}");
    // The partial reader still returns the records that decoded before the error.
    let (_, got, e) = read_ocf_partial(&c[..], unmarshal_ev);
    assert_eq!(got.len(), 2);
    assert!(e.is_some());
}

// (characterisation of the format, not a reader defect: Avro OCF has no checksum for the null and deflate codecs; see README "Known limitations")
#[test]
fn ocf_has_no_content_integrity_check() {
    let want = sample_events();
    let orig = write(CODEC_DEFLATE, &want);
    let payload_len = block_payload(&orig).len();
    let start = orig.len() - 16 - payload_len;
    let mut silent = 0;
    for i in start..start + payload_len {
        let mut c = orig.clone();
        c[i] ^= 0xff;
        let Ok((_, got)) = read_ocf(&c[..], unmarshal_ev) else {
            continue;
        };
        if got.len() != want.len() {
            continue;
        }
        if got.iter().zip(&want).any(|(g, w)| !equal_ev(g, w)) {
            silent += 1;
        }
    }
    assert!(
        silent > 0,
        "the missing integrity check appears to be fixed: no flip in the {payload_len}-byte block altered a record"
    );
}

#[test]
fn ocf_rejects_truncated_container() {
    let full = write(CODEC_DEFLATE, &sample_events());
    let header_len = write(CODEC_DEFLATE, &[]).len();
    for n in header_len + 1..full.len() {
        if let Ok((_, got)) = read_ocf(&full[..n], unmarshal_ev) {
            panic!(
                "accepted a container truncated to {n} of {} bytes ({} records)",
                full.len(),
                got.len()
            );
        }
    }
}

#[test]
fn ocf_rejects_unknown_codec() {
    let mut buf = Vec::new();
    let err = write_ocf(
        &mut buf,
        TEST_SCHEMA,
        "snappy",
        &sample_events(),
        marshal_ev,
    )
    .unwrap_err();
    assert!(err.is_invalid(), "{err:?}");
    let c = header(b"snappy", &[0; 16]);
    let err = read_ocf(&c[..], unmarshal_ev).unwrap_err();
    assert!(err.to_string().contains("snappy"), "{err}");
    assert!(
        !err.is_invalid(),
        "the container is bad data, not a bad argument"
    );
}

#[test]
fn ocf_missing_codec_meta_defaults_to_null() {
    let recs = &sample_events()[..1];
    let mut body = Encoder::new();
    marshal_ev(&mut body, &recs[0]);
    let mut h = Encoder::new();
    h.long(1);
    h.string("avro.schema");
    h.blob(TEST_SCHEMA.as_bytes());
    h.long(0);
    let mut sync = [0u8; 16];
    sync[0] = 1;
    let mut c = vec![b'O', b'b', b'j', 1];
    c.extend_from_slice(h.bytes());
    c.extend_from_slice(&sync);
    let mut blk = Encoder::new();
    blk.long(1);
    blk.long(body.len() as i64);
    c.extend_from_slice(blk.bytes());
    c.extend_from_slice(body.bytes());
    c.extend_from_slice(&sync);
    let (hdr, got) = read_ocf(&c[..], unmarshal_ev).unwrap();
    assert_eq!(hdr.codec, CODEC_NULL);
    assert_eq!(got, recs);
}

#[test]
fn ocf_rejects_negative_block_size() {
    let container = |count: i64, size: i64| {
        let mut c = header(CODEC_NULL.as_bytes(), &[0; 16]);
        let mut blk = Encoder::new();
        blk.long(count);
        blk.long(size);
        c.extend_from_slice(blk.bytes());
        c.extend_from_slice(&[1, 2, 3]);
        c
    };
    for (name, count, size) in [
        ("negative size", 1, -1),
        ("most negative size", 1, i64::MIN),
        ("negative count", -1, 3),
        ("size far past the end (no up-front allocation)", 1, 1 << 40),
    ] {
        let r = std::panic::catch_unwind(|| read_ocf(&container(count, size)[..], unmarshal_ev));
        let r = r.unwrap_or_else(|_| panic!("{name}: read_ocf panicked"));
        assert!(r.is_err(), "{name}: accepted a corrupt block");
    }
}

#[test]
fn ocf_each_file_gets_a_fresh_sync_marker() {
    let a = write(CODEC_NULL, &sample_events());
    let b = write(CODEC_NULL, &sample_events());
    let sa = &a[a.len() - 16..];
    let sb = &b[b.len() - 16..];
    assert_ne!(sa, sb, "two containers share a sync marker");
    assert_ne!(sa, &[0u8; 16][..], "sync marker is all zeros");
    assert_eq!(sa, &header_sync(&a)[..], "header and trailer sync differ");
}

// read_ocf_partial hands back the records decoded before an error, with the error:
// alongside an error -- the records decoded before it.
#[test]
fn read_ocf_partial_returns_records_before_the_error() {
    let recs = sample_events();
    let sync = [3u8; 16];
    let mut buf = header(CODEC_NULL.as_bytes(), &sync);
    for (k, r) in recs.iter().enumerate() {
        let mut body = Encoder::new();
        marshal_ev(&mut body, r);
        let mut blk = Encoder::new();
        blk.long(1);
        blk.long(body.len() as i64);
        buf.extend_from_slice(blk.bytes());
        buf.extend_from_slice(body.bytes());
        buf.extend_from_slice(if k == 2 { &[4u8; 16] } else { &sync });
    }
    let (_, got, err) = read_ocf_partial(&buf[..], unmarshal_ev);
    assert_eq!(
        got, recs,
        "the third record decodes before its sync is checked"
    );
    assert!(err.unwrap().to_string().contains("sync marker mismatch"));
}
