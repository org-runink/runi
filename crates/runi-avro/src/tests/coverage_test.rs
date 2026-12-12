// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::ocf::write_ocf_with;
use crate::{CODEC_NULL, MIN_WINDOW, read_ocf, write_ocf};

#[derive(Debug, Clone, PartialEq)]
struct Rec {
    name: String,
    vals: Vec<f64>,
    mat: Vec<Vec<f64>>,
    raw: Vec<u8>,
}

fn marshal_rec(e: &mut Encoder, v: &Rec) {
    e.string(&v.name);
    e.float64_array(&v.vals);
    e.float64_matrix(&v.mat);
    e.blob(&v.raw);
}

fn unmarshal_rec(d: &mut Decoder<'_>) -> Result<Rec, Error> {
    Ok(Rec {
        name: d.string()?,
        vals: d.float64_array()?,
        mat: d.float64_matrix()?,
        raw: d.blob()?,
    })
}

fn sample() -> Vec<Rec> {
    vec![
        Rec {
            name: "alpha".into(),
            vals: vec![1.0, 2.0, 3.0],
            mat: vec![vec![1.0, 2.0], vec![3.0, 4.0]],
            raw: b"xyz".to_vec(),
        },
        Rec {
            name: "beta".into(),
            vals: vec![4.5],
            mat: vec![vec![9.0]],
            raw: vec![0, 1, 2],
        },
    ]
}

const SCHEMA: &str = r#"{"type":"record","name":"R","fields":[]}"#;

#[test]
fn write_ocf_propagates_every_write_error() {
    let mut full = Vec::new();
    write_ocf(&mut full, SCHEMA, "null", &sample(), marshal_rec).unwrap();
    let total = full.len();
    assert!(total >= 16);
    let mut failed = 0;
    for n in 0..total {
        assert!(
            write_ocf(
                &mut FailWriter { left: n },
                SCHEMA,
                "null",
                &sample(),
                marshal_rec
            )
            .is_err(),
            "writer failed after {n} of {total} bytes but write_ocf succeeded"
        );
        failed += 1;
    }
    assert_eq!(failed, total);
    write_ocf(
        &mut FailWriter { left: total },
        SCHEMA,
        "null",
        &sample(),
        marshal_rec,
    )
    .unwrap();
}

#[test]
fn read_ocf_rejects_every_truncation() {
    let mut full = Vec::new();
    write_ocf(&mut full, SCHEMA, "null", &sample(), marshal_rec).unwrap();
    for n in 0..full.len() {
        if let Ok((_, got)) = read_ocf(&full[..n], unmarshal_rec) {
            assert_ne!(got.len(), 2, "truncated to {n} but returned a full result");
        }
    }
    let (hdr, got) = read_ocf(&full[..], unmarshal_rec).unwrap();
    assert_eq!(got.len(), 2);
    assert_eq!(hdr.codec, "null");
}

#[test]
fn write_ocf_deflate_propagates_write_errors() {
    let mut full = Vec::new();
    write_ocf(&mut full, SCHEMA, "deflate", &sample(), marshal_rec).unwrap();
    for n in 0..full.len() {
        assert!(
            write_ocf(
                &mut FailWriter { left: n },
                SCHEMA,
                "deflate",
                &sample(),
                marshal_rec
            )
            .is_err()
        );
    }
}

#[test]
fn decoder_truncated_values() {
    let mut e = Encoder::new();
    e.blob(&[b'q'; 40]);
    let blob = e.bytes().to_vec();
    for n in 0..blob.len() {
        let mut r = &blob[..n];
        assert!(Decoder::new(&mut r).blob().is_err(), "blob cut to {n}");
    }
    e.reset();
    e.float64_array(&[1.0, 2.0, 3.0, 4.0, 5.0]);
    let arr = e.bytes().to_vec();
    for n in 0..arr.len() {
        let mut r = &arr[..n];
        assert!(
            Decoder::new(&mut r).float64_array().is_err(),
            "array cut to {n}"
        );
    }
    e.reset();
    e.float64_matrix(&[vec![1.0, 2.0], vec![3.0, 4.0], vec![5.0, 6.0]]);
    let mat = e.bytes().to_vec();
    for n in 0..mat.len() {
        let mut r = &mat[..n];
        assert!(
            Decoder::new(&mut r).float64_matrix().is_err(),
            "matrix cut to {n}"
        );
    }
}

#[test]
fn decoder_negative_length() {
    let mut e = Encoder::new();
    e.long(-8);
    let mut r = e.bytes();
    assert!(Decoder::new(&mut r).blob().is_err());
}

#[test]
fn read_ocf_propagates_read_errors() {
    let mut full = Vec::new();
    write_ocf(&mut full, SCHEMA, "null", &sample(), marshal_rec).unwrap();
    for n in 0..full.len() {
        let r = ErrReader {
            data: full.clone(),
            pos: 0,
            n,
        };
        assert!(
            read_ocf(r, unmarshal_rec).is_err(),
            "reader failed after {n} bytes but read_ocf succeeded"
        );
    }
}

#[test]
fn decoder_propagates_read_errors() {
    let mut e = Encoder::new();
    e.blob(&[b'z'; 30]);
    let b = e.bytes().to_vec();
    for n in 0..b.len() {
        let mut r = ErrReader {
            data: b.clone(),
            pos: 0,
            n,
        };
        let err = Decoder::new(&mut r).blob().unwrap_err();
        assert!(matches!(err, Error::Io(_)), "after {n}: {err:?}");
    }
}

#[test]
fn array_block_with_size_truncated() {
    let mut inner = Encoder::new();
    inner.double(1.5);
    inner.double(2.5);
    let mut e = Encoder::new();
    e.long(-2);
    e.long(inner.len() as i64);
    e.raw(inner.bytes());
    e.long(0);
    let full = e.into_bytes();
    assert_eq!(dec(&full).float64_array().unwrap().len(), 2);
    for n in 0..full.len() {
        let mut r = &full[..n];
        assert!(Decoder::new(&mut r).float64_array().is_err(), "cut to {n}");
    }
}

#[test]
fn matrix_block_with_size_truncated() {
    let mut rows = Encoder::new();
    rows.float64_array(&[1.0, 2.0]);
    rows.float64_array(&[3.0, 4.0]);
    let mut e = Encoder::new();
    e.long(-2);
    e.long(rows.len() as i64);
    e.raw(rows.bytes());
    e.long(0);
    let full = e.into_bytes();
    assert_eq!(dec(&full).float64_matrix().unwrap().len(), 2);
    for n in 0..full.len() {
        let mut r = &full[..n];
        assert!(Decoder::new(&mut r).float64_matrix().is_err(), "cut to {n}");
    }
}

//
// The random source is passed to
// the internal writer instead, so no global is mutated under parallel tests.
#[test]
fn write_ocf_sync_marker_failure() {
    let mut buf = Vec::new();
    let err = write_ocf_with(
        |_| Err(Error::Custom("disk full".into())),
        &mut buf,
        SCHEMA,
        CODEC_NULL,
        &sample(),
        marshal_rec,
    )
    .unwrap_err();
    assert_eq!(err.to_string(), "disk full");
    assert!(
        buf.is_empty(),
        "wrote {} bytes without a sync marker",
        buf.len()
    );
}

/// Never fails and never delivers. A std reader
/// returning Ok(0) means end of input, so the Rust analogue is WouldBlock.
struct StalledReader;

impl Read for StalledReader {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::WouldBlock.into())
    }
}

#[test]
fn decoder_gives_up_on_a_reader_that_makes_no_progress() {
    let mut r = StalledReader;
    let err = Decoder::new(&mut r).double().unwrap_err();
    assert!(matches!(err, Error::NoProgress), "{err:?}");
}

#[test]
fn float64_array_longer_than_the_window() {
    let input: Vec<f64> = (0..4 * MIN_WINDOW / 8).map(|i| i as f64 * 1.5).collect();
    let mut e = Encoder::new();
    e.float64_array(&input);
    let whole: Box<dyn Read> = Box::new(io::Cursor::new(e.bytes().to_vec()));
    let one: Box<dyn Read> = Box::new(OneByteReader(e.bytes().to_vec(), 0));
    for (name, mut r) in [("whole reader", whole), ("one byte a time", one)] {
        assert_eq!(
            Decoder::new(&mut r).float64_array().unwrap(),
            input,
            "{name}"
        );
    }
}

#[test]
fn ocf_overstated_block_count_errors() {
    let recs = sample_events();
    let mut orig = Vec::new();
    write_ocf(&mut orig, TEST_SCHEMA, CODEC_NULL, &recs, marshal_ev).unwrap();
    let payload_len = block_payload(&orig).len();
    let mut sz = Encoder::new();
    sz.long(payload_len as i64);
    let count_byte = orig.len() - 16 - payload_len - sz.len() - 1;
    let mut c = orig.clone();
    assert_eq!(c[count_byte], 0x06);
    c[count_byte] = 0x08;
    assert!(read_ocf(&c[..], unmarshal_ev).is_err());
}
