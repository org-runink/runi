// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use runi_avro::{Decoder, Encoder};

use super::*;
use crate::data::{DataRow, data_file_created, marshal_row, micros, unmarshal_row};
use crate::log::{FileEntry, marshal_cp, unmarshal_cp};

fn dr(ver: i64, ord: i64) -> DataRow {
    DataRow {
        ver,
        ord,
        ..DataRow::default()
    }
}

#[test]
fn unmarshal_row_truncated_at_every_field() {
    let mut e = Encoder::new();
    marshal_row(
        &mut e,
        &DataRow {
            key: "customer-42".into(),
            ts: 1_700_000_000_000_000,
            payload: b"hello".to_vec(),
            ver: 7,
            ord: 3,
            ..DataRow::default()
        },
    );
    let b = e.bytes();
    for n in 0..b.len() {
        assert!(
            unmarshal_row(&mut Decoder::from_slice(&b[..n])).is_err(),
            "row truncated to {n} of {} bytes decoded without error",
            b.len()
        );
    }
    let got = unmarshal_row(&mut Decoder::from_slice(b)).unwrap();
    assert_eq!(got.key, "customer-42");
    assert_eq!((got.ver, got.ord), (7, 3));
    assert_eq!(got.payload, b"hello");
    assert!(!got.del);
}

#[test]
fn unmarshal_row_tombstone_and_bad_op() {
    let mut e = Encoder::new();
    marshal_row(
        &mut e,
        &DataRow {
            key: "k".into(),
            del: true,
            ts: 1,
            ver: 2,
            ..DataRow::default()
        },
    );
    assert!(
        unmarshal_row(&mut Decoder::from_slice(e.bytes()))
            .unwrap()
            .del
    );
    e.reset();
    e.string("k");
    e.long(99);
    e.long(1);
    e.blob(&[]);
    e.long(1);
    e.long(0);
    assert!(unmarshal_row(&mut Decoder::from_slice(e.bytes())).is_err());
}

#[test]
fn unmarshal_checkpoint_truncated_at_every_field() {
    let mut e = Encoder::new();
    marshal_cp(
        &mut e,
        &FileEntry {
            path: "data/x.avro".into(),
            rows: 10,
            min_key: "a".into(),
            max_key: "z".into(),
            bytes: 2048,
            dels: 1,
            version: 4,
        },
    );
    let b = e.bytes();
    for n in 0..b.len() {
        assert!(unmarshal_cp(&mut Decoder::from_slice(&b[..n])).is_err());
    }
    let got = unmarshal_cp(&mut Decoder::from_slice(b)).unwrap();
    assert_eq!(got.path, "data/x.avro");
    assert_eq!((got.rows, got.version, got.dels), (10, 4, 1));
}

#[test]
fn data_file_created_rejects_foreign_names() {
    let good = format!(
        "data/{:016x}{:032x}.avro",
        micros(std::time::SystemTime::now()),
        0
    );
    assert!(data_file_created(&good).is_some());
    for bad in [
        format!("notdata/{}", &good[5..]),
        format!("data/{}.json", &good[5..good.len() - 5]),
        "data/tooshort.avro".to_owned(),
        format!("data/{:>48}.avro", "zz"),
        format!("data/{:016x}{:>32}.avro", 1, "not-hex-here!"),
        "data/.avro".to_owned(),
        String::new(),
    ] {
        assert!(data_file_created(&bad).is_none(), "accepted {bad:?}");
    }
}

#[test]
fn row_newer() {
    for (a, b, want) in [
        (dr(2, 0), dr(1, 9), true),
        (dr(1, 9), dr(2, 0), false),
        (dr(3, 5), dr(3, 4), true),
        (dr(3, 4), dr(3, 5), false),
        (dr(3, 4), dr(3, 4), false),
    ] {
        assert_eq!(a.newer(&b), want, "{a:?} newer than {b:?}");
    }
}

// A
// SystemTime has no zone, so this checks it is the same instant, to the µs.
#[test]
fn row_record() {
    let r = DataRow {
        key: "k".into(),
        payload: b"v".to_vec(),
        ver: 3,
        ts: 1_700_000_000_000_000,
        ..DataRow::default()
    };
    let rec = r.into_record();
    assert_eq!(
        (rec.key.as_str(), rec.payload.as_slice(), rec.version),
        ("k", &b"v"[..], 3)
    );
    assert_eq!(micros(rec.ts), 1_700_000_000_000_000);
}

#[test]
fn backoff_honours_context_and_clamps() {
    let tb = orders(&mem(), Options::default());
    tb.backoff(&ctx(), 0).unwrap();
    let (cancelled, cancel) = ctx().with_cancel();
    cancel.cancel();
    for attempt in [0, 17, 1000] {
        let err = tb.backoff(&cancelled, attempt).unwrap_err();
        assert!(err.is(ErrorKind::Canceled), "attempt {attempt}: {err:?}");
    }
    // A live context with a huge attempt waits at most the clamp, not forever.
    let t = std::time::Instant::now();
    tb.backoff(&ctx().with_cancel().0, 1000).unwrap();
    assert!(t.elapsed() < Duration::from_secs(5));
}
