// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::{CODEC_DEFLATE, CODEC_NULL, read_ocf, write_ocf};

const SCHEMA: &str = r#"{"type":"record","name":"N","fields":[{"name":"v","type":"long"}]}"#;

fn marshal(e: &mut Encoder, v: &i64) {
    e.long(*v);
}

fn unmarshal(d: &mut Decoder<'_>) -> Result<i64, Error> {
    d.long()
}

#[test]
fn write_ocf_surfaces_writer_errors() {
    let recs = [1i64, 2, 3];
    let mut full = Vec::new();
    write_ocf(&mut full, SCHEMA, CODEC_DEFLATE, &recs, marshal).unwrap();
    let total = full.len();
    let mut failures = 0;
    for limit in [0, 1, 4, 16, 40, total / 2, total - 1] {
        let mut w = FailWriter { left: limit };
        assert!(
            write_ocf(&mut w, SCHEMA, CODEC_DEFLATE, &recs, marshal).is_err(),
            "reported success although the writer failed after {limit} bytes"
        );
        failures += 1;
    }
    assert!(failures > 0);
    for limit in [0, 8, 32] {
        let mut w = FailWriter { left: limit };
        assert!(write_ocf(&mut w, SCHEMA, CODEC_NULL, &recs, marshal).is_err());
    }
}

#[test]
fn read_ocf_on_truncated_files() {
    let mut full = Vec::new();
    write_ocf(&mut full, SCHEMA, CODEC_DEFLATE, &[1i64, 2, 3], marshal).unwrap();
    let b = &full;
    for cut in [1, 2, 4, 8, 16, 32, b.len() / 2, b.len() - 1] {
        if cut == 0 || cut >= b.len() {
            continue;
        }
        if let Ok((_, got)) = read_ocf(&b[..cut], unmarshal) {
            assert_ne!(
                got.len(),
                3,
                "complete result from {cut} of {} bytes",
                b.len()
            );
        }
    }
}

#[test]
fn read_meta_map_rejects_malformed_metadata() {
    let magic = [b'O', b'b', b'j', 1];
    let with = |f: &dyn Fn(&mut Encoder)| {
        let mut e = Encoder::new();
        f(&mut e);
        let mut v = magic.to_vec();
        v.extend_from_slice(e.bytes());
        v
    };
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("count then nothing", with(&|e| e.long(1))),
        (
            "key then nothing",
            with(&|e| {
                e.long(1);
                e.string("avro.schema");
            }),
        ),
        ("negative block, no size", with(&|e| e.long(-1))),
        (
            "no terminator",
            with(&|e| {
                e.long(1);
                e.string("avro.schema");
                e.blob(br#"{"type":"record","name":"N","fields":[]}"#);
            }),
        ),
    ];
    for (name, input) in cases {
        assert!(
            read_ocf(&input[..], unmarshal).is_err(),
            "{name}: accepted malformed header"
        );
    }
}

#[test]
fn read_meta_map_accepts_block_with_size_form() {
    let mut e = Encoder::new();
    e.long(-1);
    e.long(64);
    e.string("avro.schema");
    e.blob(SCHEMA.as_bytes());
    e.long(0);
    let mut header = vec![b'O', b'b', b'j', 1];
    header.extend_from_slice(e.bytes());
    let err = read_ocf(&header[..], unmarshal).unwrap_err();
    // The metadata parsed; the failure is the missing sync marker after it.
    assert!(matches!(err, Error::Eof | Error::UnexpectedEof), "{err:?}");
}
