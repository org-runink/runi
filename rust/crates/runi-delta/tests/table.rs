// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Table behaviour end to end: round trips, replay, time travel, races,
//! janitor operations, at-rest crypto controls and the standard format of
//! the decrypted export.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier};
use std::time::Duration;

use runi_delta::{
    Batch, Column, CompactOptions, DataType, Error, Field, Schema, Table, VacuumOptions, Value,
};
use runi_seal::{Kek, KeyRing};
use serde_json::Value as Json;

const MARKER: &str = "MARKER-plaintext-7f3a";

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Self {
        let mut r = [0u8; 8];
        runi_seal::random(&mut r).unwrap();
        let hex: String = r.iter().map(|b| format!("{b:02x}")).collect();
        let p = std::env::temp_dir().join(format!("runi-delta-{tag}-{hex}"));
        Dir(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ring() -> KeyRing {
    KeyRing::new(Kek::from_bytes([42; 32], "kek-test").unwrap())
}

fn schema() -> Schema {
    Schema::new(vec![
        Field::new("ts", DataType::Timestamp, false),
        Field::new("host", DataType::String, true),
        Field::new("free", DataType::Long, true),
        Field::new("load", DataType::Double, true),
        Field::new("ok", DataType::Boolean, true),
    ])
    .unwrap()
}

fn batch(start: i64, n: usize) -> Batch {
    let mut ts = Vec::new();
    let mut host = Vec::new();
    let mut free = Vec::new();
    let mut load = Vec::new();
    let mut ok = Vec::new();
    for i in 0..n {
        let k = start + i as i64;
        ts.push(Some(1_795_860_000_000_000 + k * 1_000_000));
        host.push(if k % 5 == 0 {
            None
        } else {
            Some(format!("{MARKER}-{}", k % 3))
        });
        free.push(if k % 7 == 0 {
            None
        } else {
            Some(1_000_000 - k)
        });
        load.push(if k % 11 == 0 {
            None
        } else {
            Some(k as f64 / 8.0)
        });
        ok.push(if k % 13 == 0 { None } else { Some(k % 2 == 0) });
    }
    Batch::new(vec![
        Column::Timestamp(ts),
        Column::String(host),
        Column::Long(free),
        Column::Double(load),
        Column::Boolean(ok),
    ])
    .unwrap()
}

fn sorted_rows(b: &Batch) -> Vec<String> {
    let mut v: Vec<String> = (0..b.num_rows())
        .map(|i| format!("{:?}", b.row(i).unwrap()))
        .collect();
    v.sort();
    v
}

fn all_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(d).unwrap() {
            let e = e.unwrap();
            if e.file_type().unwrap().is_dir() {
                stack.push(e.path());
            } else {
                out.push(e.path());
            }
        }
    }
    out.sort();
    out
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn round_trip_all_types_with_nulls() {
    let d = Dir::new("rt");
    let t = Table::create(d.path(), ring(), schema(), vec![], Some("health")).unwrap();
    let b = batch(0, 100);
    assert_eq!(t.append(&b).unwrap(), 1);
    let snap = t.snapshot().unwrap();
    assert_eq!(snap.version(), 1);
    assert_eq!(snap.files().len(), 1);
    assert_eq!(snap.num_records(), 100);
    assert_eq!(t.scan(&snap).unwrap(), b);
    let stats = snap.files()[0].stats_json().unwrap();
    assert_eq!(stats["numRecords"], 100);
    assert_eq!(stats["nullCount"]["host"], 20);
    assert_eq!(stats["minValues"]["ts"], "2026-11-28T10:00:00.000Z");
    assert_eq!(stats["maxValues"]["ts"], "2026-11-28T10:01:39.000Z");
}

#[test]
fn schema_violations_are_refused() {
    let d = Dir::new("schema");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    let mut cols = batch(0, 3).into_columns();
    cols[0] = Column::Timestamp(vec![Some(1), None, Some(3)]);
    assert!(matches!(
        t.append(&Batch::new(cols).unwrap()),
        Err(Error::Schema(_))
    ));
    let wrong = Batch::new(vec![Column::Long(vec![Some(1)])]).unwrap();
    assert!(matches!(t.append(&wrong), Err(Error::Schema(_))));
    assert!(matches!(
        Table::create(d.path(), ring(), schema(), vec![], None),
        Err(Error::AlreadyExists)
    ));
}

#[test]
fn reopen_replays_the_log() {
    let d = Dir::new("reopen");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    for i in 0..5 {
        t.append(&batch(i * 10, 10)).unwrap();
    }
    drop(t);
    let t = Table::open(d.path(), ring()).unwrap();
    let snap = t.snapshot().unwrap();
    assert_eq!(snap.version(), 5);
    assert_eq!(snap.files().len(), 5);
    let mut want = batch(0, 10);
    for i in 1..5 {
        want.append(batch(i * 10, 10)).unwrap();
    }
    assert_eq!(t.scan(&snap).unwrap(), want);
    assert_eq!(t.scan_parallel(&snap, 0).unwrap(), want);
    assert!(matches!(
        Table::open(d.path().join("nope"), ring()),
        Err(Error::NotATable)
    ));
}

#[test]
fn time_travel_by_version() {
    let d = Dir::new("tt");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    for i in 0..4 {
        t.append(&batch(i * 10, 10)).unwrap();
    }
    for v in 0..=4u64 {
        let s = t.snapshot_at(v).unwrap();
        assert_eq!(s.version(), v);
        assert_eq!(s.files().len() as u64, v);
        assert_eq!(t.scan(&s).unwrap().num_rows() as u64, v * 10);
    }
    assert!(matches!(t.snapshot_at(5), Err(Error::VersionNotFound(5))));
}

#[test]
fn concurrent_writers_race_for_the_same_version() {
    let d = Dir::new("race");
    Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    // Two writers both built on version 0: exactly one gets version 1,
    // the other loses the create-new race, retries and gets version 2.
    let a = Table::open(d.path(), ring()).unwrap();
    let b = Table::open(d.path(), ring()).unwrap();
    let barrier = Barrier::new(2);
    let (va, vb) = std::thread::scope(|s| {
        let ha = s.spawn(|| {
            barrier.wait();
            a.append(&batch(0, 10)).unwrap()
        });
        let hb = s.spawn(|| {
            barrier.wait();
            b.append(&batch(10, 10)).unwrap()
        });
        (ha.join().unwrap(), hb.join().unwrap())
    });
    let mut vs = [va, vb];
    vs.sort();
    assert_eq!(vs, [1, 2]);
    assert_eq!(
        a.commit_retries() + b.commit_retries(),
        1,
        "exactly one loser retried"
    );
    let snap = Table::open(d.path(), ring()).unwrap().snapshot().unwrap();
    assert_eq!(snap.version(), 2);
    assert_eq!(snap.num_records(), 20);
}

#[test]
fn many_writers_get_distinct_contiguous_versions() {
    let d = Dir::new("many");
    Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    let threads = 6;
    let per = 8;
    let barrier = Arc::new(Barrier::new(threads));
    let mut versions: Vec<u64> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads)
            .map(|w| {
                let barrier = barrier.clone();
                let root = d.path().to_path_buf();
                s.spawn(move || {
                    let t = Table::open(&root, ring()).unwrap();
                    barrier.wait();
                    (0..per)
                        .map(|i| t.append(&batch((w * per + i) as i64 * 3, 3)).unwrap())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    versions.sort();
    assert_eq!(versions, (1..=(threads * per) as u64).collect::<Vec<_>>());
    let t = Table::open(d.path(), ring()).unwrap();
    let snap = t.snapshot().unwrap();
    assert_eq!(t.scan(&snap).unwrap().num_rows(), threads * per * 3);
}

#[test]
fn compaction_keeps_rows_and_vacuum_keeps_referenced() {
    let d = Dir::new("compact");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    for i in 0..6 {
        t.append(&batch(i * 7, 7)).unwrap();
    }
    let before = t.snapshot().unwrap();
    let rows_before = sorted_rows(&t.scan(&before).unwrap());
    let rep = t.compact(CompactOptions::default()).unwrap().unwrap();
    assert_eq!(
        (rep.version, rep.removed, rep.added, rep.rows),
        (7, 6, 1, 42)
    );
    let after = t.snapshot().unwrap();
    assert_eq!(after.files().len(), 1);
    assert!(!after.files()[0].data_change);
    assert_eq!(sorted_rows(&t.scan(&after).unwrap()), rows_before);
    assert_eq!(after.tombstones().count(), 6);
    // Nothing more to compact.
    assert!(t.compact(CompactOptions::default()).unwrap().is_none());

    // An orphan from a crashed writer, and the six tombstoned files.
    let orphan = d.path().join("part-orphan.parquet");
    std::fs::write(&orphan, b"x").unwrap();
    let now = 4_102_444_800_000; // 2100-01-01: everything is old.
    // Inside the retention nothing goes.
    let r = t
        .vacuum_at(
            VacuumOptions {
                retention: Duration::from_secs(u64::MAX / 4_000),
                keep_versions: 1,
            },
            now,
        )
        .unwrap();
    assert!(r.deleted.is_empty());
    assert_eq!(r.retained, 7);
    // keep_versions = 2 protects the files version 6 referenced.
    let r = t
        .vacuum_at(
            VacuumOptions {
                retention: Duration::ZERO,
                keep_versions: 2,
            },
            now,
        )
        .unwrap();
    assert_eq!(r.deleted, vec!["part-orphan.parquet".to_string()]);
    assert_eq!(t.scan(&t.snapshot_at(6).unwrap()).unwrap().num_rows(), 42);
    // keep_versions = 1 deletes the tombstoned files; the live one stays.
    let r = t
        .vacuum_at(
            VacuumOptions {
                retention: Duration::ZERO,
                keep_versions: 1,
            },
            now,
        )
        .unwrap();
    assert_eq!(r.deleted.len(), 6);
    let live = after.files()[0].path.clone();
    assert!(!r.deleted.contains(&live));
    assert_eq!(
        sorted_rows(&t.scan(&t.snapshot().unwrap()).unwrap()),
        rows_before
    );
    // Time travel to before the compaction now fails on the data files.
    assert!(t.scan(&t.snapshot_at(6).unwrap()).is_err());
}

#[test]
fn compaction_conflicts_when_inputs_vanish() {
    let d = Dir::new("cconf");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    for i in 0..3 {
        t.append(&batch(i * 5, 5)).unwrap();
    }
    // A second writer compacts first; this writer's cached snapshot still
    // lists the old files, so its compaction must not commit.
    let other = Table::open(d.path(), ring()).unwrap();
    let stale = Table::open(d.path(), ring()).unwrap();
    other.compact(CompactOptions::default()).unwrap().unwrap();
    let on_disk = all_files(d.path()).len();
    assert!(matches!(
        stale.compact(CompactOptions::default()),
        Err(Error::Conflict(_))
    ));
    assert_eq!(stale.commit_retries(), 1);
    // The loser removed the file it had written.
    assert_eq!(all_files(d.path()).len(), on_disk);
    assert_eq!(t.snapshot().unwrap().files().len(), 1);
    assert_eq!(t.snapshot().unwrap().version(), 4);
}

#[test]
fn partitioned_tables_round_trip() {
    let d = Dir::new("part");
    let s = Schema::new(vec![
        Field::new("day", DataType::String, true),
        Field::new("node", DataType::Long, true),
        Field::new("ts", DataType::Timestamp, true),
        Field::new("v", DataType::Double, true),
    ])
    .unwrap();
    let t = Table::create(
        d.path(),
        ring(),
        s.clone(),
        vec!["day".into(), "ts".into()],
        None,
    )
    .unwrap();
    let rows = vec![
        vec![
            Value::String("2026-11-27".into()),
            Value::Long(1),
            Value::Timestamp(5),
            Value::Double(1.0),
        ],
        vec![
            Value::String("2026-11-28".into()),
            Value::Long(2),
            Value::Timestamp(5),
            Value::Double(2.0),
        ],
        vec![Value::Null, Value::Long(3), Value::Null, Value::Double(3.0)],
        vec![
            Value::String("a/b=c".into()),
            Value::Long(4),
            Value::Timestamp(-7),
            Value::Null,
        ],
        vec![
            Value::String("2026-11-27".into()),
            Value::Long(5),
            Value::Timestamp(5),
            Value::Double(5.0),
        ],
    ];
    t.append(&Batch::from_rows(&s, &rows).unwrap()).unwrap();
    let snap = t.snapshot().unwrap();
    assert_eq!(snap.files().len(), 4);
    for f in snap.files() {
        assert!(f.path.starts_with("day="), "{}", f.path);
        assert!(f.partition_values.contains_key("ts"));
    }
    let nulls = snap
        .files()
        .iter()
        .find(|f| f.partition_values["day"].is_none())
        .unwrap();
    assert!(
        nulls
            .path
            .starts_with("day=__HIVE_DEFAULT_PARTITION__/ts=__HIVE_DEFAULT_PARTITION__/")
    );
    let esc = snap
        .files()
        .iter()
        .find(|f| f.partition_values["day"].as_deref() == Some("a/b=c"))
        .unwrap();
    assert!(esc.path.starts_with("day=a%252Fb%253Dc/"), "{}", esc.path);
    assert_eq!(
        esc.partition_values["ts"].as_deref(),
        Some("1969-12-31 23:59:59.999993")
    );
    let back = t.scan(&snap).unwrap();
    let mut got: Vec<String> = (0..back.num_rows())
        .map(|i| format!("{:?}", back.row(i).unwrap()))
        .collect();
    let mut want: Vec<String> = rows.iter().map(|r| format!("{r:?}")).collect();
    got.sort();
    want.sort();
    assert_eq!(got, want);
    // Compaction stays inside a partition.
    t.append(&Batch::from_rows(&s, &rows[..1]).unwrap())
        .unwrap();
    let rep = t.compact(CompactOptions::default()).unwrap().unwrap();
    // Only (2026-11-27, ts 5) has two files now.
    assert_eq!((rep.removed, rep.added), (2, 1));
    assert_eq!(t.scan(&t.snapshot().unwrap()).unwrap().num_rows(), 6);
}

#[test]
fn checkpoints_and_log_expiry() {
    let d = Dir::new("cp");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    for i in 0..5 {
        t.append(&batch(i * 4, 4)).unwrap();
    }
    t.compact(CompactOptions::default()).unwrap().unwrap(); // v6
    assert_eq!(t.checkpoint().unwrap(), 6);
    t.append(&batch(100, 4)).unwrap(); // v7
    t.append(&batch(104, 4)).unwrap(); // v8
    // Keep 3 versions (6, 7, 8): the checkpoint at 6 lets 0..=5 go.
    let rep = t.expire_log(3).unwrap();
    assert_eq!(rep.checkpoint, Some(6));
    assert_eq!(rep.deleted.len(), 6);
    let r2 = Table::open(d.path(), ring()).unwrap();
    let snap = r2.snapshot().unwrap();
    assert_eq!(snap.version(), 8);
    assert_eq!(r2.scan(&snap).unwrap().num_rows(), 28);
    assert_eq!(snap.tombstones().count(), 5);
    assert_eq!(r2.snapshot_at(6).unwrap().files().len(), 1);
    assert_eq!(r2.snapshot_at(7).unwrap().num_records(), 24);
    assert!(matches!(r2.snapshot_at(5), Err(Error::VersionNotFound(_))));
    // Without a checkpoint at or below the oldest kept version nothing goes.
    let rep = t.expire_log(1).unwrap();
    assert_eq!(rep.checkpoint, Some(6));
    assert!(rep.deleted.is_empty());
}

#[test]
fn every_file_is_sealed_and_no_plaintext_marker_is_on_disk() {
    let d = Dir::new("seal");
    let t = Table::create(d.path(), ring(), schema(), vec![], Some(MARKER)).unwrap();
    t.append(&batch(0, 50)).unwrap();
    t.append(&batch(50, 50)).unwrap();
    t.checkpoint().unwrap();
    let files = all_files(d.path());
    assert!(files.len() >= 6);
    for f in &files {
        let bytes = std::fs::read(f).unwrap();
        assert!(
            bytes.starts_with(&runi_seal::MAGIC),
            "{} is not sealed",
            f.display()
        );
        for needle in [
            MARKER.as_bytes(),
            b"PAR1",
            b"schemaString",
            b"\"add\"",
            b"numRecords",
        ] {
            assert!(
                !contains(&bytes, needle),
                "{} leaks {:?}",
                f.display(),
                String::from_utf8_lossy(needle)
            );
        }
    }
    // The control: the same marker IS in the decrypted export, so the scan
    // above would have caught plaintext.
    let out = Dir::new("seal-export");
    t.export_decrypted(None, out.path()).unwrap();
    let leaked = all_files(out.path())
        .iter()
        .any(|f| contains(&std::fs::read(f).unwrap(), MARKER.as_bytes()));
    assert!(leaked);
}

#[test]
fn tampered_files_fail_to_open() {
    let d = Dir::new("tamper");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    t.append(&batch(0, 20)).unwrap();
    let snap = t.snapshot().unwrap();
    let data = d.path().join(&snap.files()[0].path);
    let mut bytes = std::fs::read(&data).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0x01;
    std::fs::write(&data, &bytes).unwrap();
    assert!(matches!(
        t.scan(&snap),
        Err(Error::Seal(runi_seal::Error::Authentication))
    ));
    // A tampered commit stops replay.
    let commit = d.path().join("_delta_log/00000000000000000001.json");
    let mut c = std::fs::read(&commit).unwrap();
    let last = c.len() - 1;
    c[last] ^= 0x80;
    std::fs::write(&commit, &c).unwrap();
    assert!(matches!(
        Table::open(d.path(), ring()),
        Err(Error::Seal(runi_seal::Error::Authentication))
    ));
}

#[test]
fn swapped_file_names_fail_to_open() {
    let d = Dir::new("swap");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    t.append(&batch(0, 5)).unwrap();
    t.append(&batch(5, 5)).unwrap();
    let snap = t.snapshot().unwrap();
    let a = d.path().join(&snap.files()[0].path);
    let b = d.path().join(&snap.files()[1].path);
    std::fs::copy(&a, &b).unwrap();
    // The AAD is the table-relative path: a's bytes do not open as b.
    assert!(matches!(
        t.scan(&snap),
        Err(Error::Seal(runi_seal::Error::Authentication))
    ));
}

#[test]
fn wrong_kek_fails() {
    let d = Dir::new("kek");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    t.append(&batch(0, 5)).unwrap();
    let same_id = KeyRing::new(Kek::from_bytes([43; 32], "kek-test").unwrap());
    assert!(matches!(
        Table::open(d.path(), same_id),
        Err(Error::Seal(runi_seal::Error::Authentication))
    ));
    let other_id = KeyRing::new(Kek::from_bytes([42; 32], "kek-other").unwrap());
    assert!(matches!(
        Table::open(d.path(), other_id),
        Err(Error::Seal(runi_seal::Error::UnknownKey(_)))
    ));
}

#[test]
fn plaintext_files_are_refused() {
    let d = Dir::new("plain");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    t.append(&batch(0, 5)).unwrap();
    // A planted plaintext commit (a valid Delta line) is not read.
    let planted = d.path().join("_delta_log/00000000000000000002.json");
    std::fs::write(
        &planted,
        br#"{"remove":{"path":"x.parquet","dataChange":true}}"#,
    )
    .unwrap();
    assert!(matches!(
        t.snapshot(),
        Err(Error::Seal(runi_seal::Error::NotSealed))
    ));
    std::fs::remove_file(&planted).unwrap();
    // A plaintext Parquet file put in place of a data file is refused too.
    let snap = t.snapshot().unwrap();
    let out = Dir::new("plain-export");
    t.export_decrypted(None, out.path()).unwrap();
    let rel = &snap.files()[0].path;
    std::fs::copy(out.path().join(rel), d.path().join(rel)).unwrap();
    assert!(matches!(
        t.scan(&snap),
        Err(Error::Seal(runi_seal::Error::NotSealed))
    ));
}

#[test]
fn unsupported_reader_versions_are_refused() {
    let d = Dir::new("proto");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    drop(t);
    // Re-seal a commit 1 that raises the reader version, the way a newer
    // writer would.
    let line = br#"{"protocol":{"minReaderVersion":3,"minWriterVersion":7}}"#;
    let sealed =
        runi_seal::Sealer::seal(&ring(), b"_delta_log/00000000000000000001.json", line).unwrap();
    std::fs::write(
        d.path().join("_delta_log/00000000000000000001.json"),
        sealed,
    )
    .unwrap();
    assert!(matches!(
        Table::open(d.path(), ring()),
        Err(Error::Unsupported(_))
    ));
}

/// The decrypted export is a standard Delta table: plain newline-delimited
/// JSON commits with the protocol's actions, and Parquet files whose bytes
/// follow the format specification (checked structurally, independently of
/// the crate's reader).
#[test]
fn export_is_a_standard_delta_table() {
    let d = Dir::new("export");
    let t = Table::create(d.path(), ring(), schema(), vec![], Some("health")).unwrap();
    t.append(&batch(0, 30)).unwrap();
    t.append(&batch(30, 30)).unwrap();
    let out = Dir::new("export-out");
    let rep = t.export_decrypted(Some(1), out.path()).unwrap();
    assert_eq!(rep.version, 1);
    assert_eq!(rep.files.len(), 3);
    // Refuses a non-empty destination.
    assert!(matches!(
        t.export_decrypted(None, out.path()),
        Err(Error::AlreadyExists)
    ));

    let c0 =
        std::fs::read_to_string(out.path().join("_delta_log/00000000000000000000.json")).unwrap();
    let lines: Vec<Json> = c0
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let proto = lines.iter().find_map(|l| l.get("protocol")).unwrap();
    assert_eq!(proto["minReaderVersion"], 1);
    assert_eq!(proto["minWriterVersion"], 2);
    let meta = lines.iter().find_map(|l| l.get("metaData")).unwrap();
    assert_eq!(meta["format"]["provider"], "parquet");
    assert_eq!(meta["name"], "health");
    assert_eq!(meta["partitionColumns"], serde_json::json!([]));
    let schema_string: Json = serde_json::from_str(meta["schemaString"].as_str().unwrap()).unwrap();
    assert_eq!(schema_string["type"], "struct");
    assert_eq!(schema_string["fields"][0]["name"], "ts");
    assert_eq!(schema_string["fields"][0]["type"], "timestamp");
    assert_eq!(schema_string["fields"][0]["nullable"], false);
    assert!(lines.iter().any(|l| l.get("commitInfo").is_some()));

    let c1 =
        std::fs::read_to_string(out.path().join("_delta_log/00000000000000000001.json")).unwrap();
    let add = c1
        .lines()
        .map(|l| serde_json::from_str::<Json>(l).unwrap())
        .find_map(|l| l.get("add").cloned())
        .unwrap();
    assert_eq!(add["dataChange"], true);
    let path = add["path"].as_str().unwrap();
    let pq = std::fs::read(out.path().join(path)).unwrap();
    assert_eq!(
        add["size"].as_u64().unwrap(),
        pq.len() as u64,
        "size is the Parquet file size"
    );
    let stats: Json = serde_json::from_str(add["stats"].as_str().unwrap()).unwrap();
    assert_eq!(stats["numRecords"], 30);

    // Parquet structure: PAR1 | pages | footer | len | PAR1, footer starts
    // with FileMetaData.version = 1 (compact field 1 i32 -> 0x15 0x02), the
    // first page header with PageType DATA_PAGE (0x15 0x00).
    assert_eq!(&pq[..4], b"PAR1");
    assert_eq!(&pq[pq.len() - 4..], b"PAR1");
    let flen = u32::from_le_bytes(pq[pq.len() - 8..pq.len() - 4].try_into().unwrap()) as usize;
    let footer = &pq[pq.len() - 8 - flen..pq.len() - 8];
    assert_eq!(&footer[..2], &[0x15, 0x02]);
    assert_eq!(&pq[4..6], &[0x15, 0x00]);
    for col in ["ts", "host", "free", "load", "ok"] {
        assert!(
            contains(footer, col.as_bytes()),
            "footer names column {col}"
        );
    }
    assert!(
        contains(&pq, format!("{MARKER}-1").as_bytes()),
        "PLAIN strings are readable bytes"
    );

    // And the exported table opens again (via a sealing round: re-import is
    // not a feature, so read the files through the crate's format layer by
    // comparing a re-sealed copy).
    let reimport = Dir::new("export-reseal");
    for f in all_files(out.path()) {
        let rel = f
            .strip_prefix(out.path())
            .unwrap()
            .to_str()
            .unwrap()
            .replace('\\', "/");
        let sealed =
            runi_seal::Sealer::seal(&ring(), rel.as_bytes(), &std::fs::read(&f).unwrap()).unwrap();
        let dst = reimport.path().join(&rel);
        std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
        std::fs::write(dst, sealed).unwrap();
    }
    let back = Table::open(reimport.path(), ring()).unwrap();
    let s = back.snapshot().unwrap();
    assert_eq!(s.version(), 1);
    assert_eq!(back.scan(&s).unwrap(), batch(0, 30));
}

#[test]
fn export_after_checkpoint_writes_last_checkpoint() {
    let d = Dir::new("export-cp");
    let t = Table::create(d.path(), ring(), schema(), vec![], None).unwrap();
    t.append(&batch(0, 3)).unwrap();
    t.checkpoint().unwrap();
    t.append(&batch(3, 3)).unwrap();
    let out = Dir::new("export-cp-out");
    let rep = t.export_decrypted(None, out.path()).unwrap();
    assert!(
        rep.files
            .contains(&"_delta_log/00000000000000000001.checkpoint.parquet".to_string())
    );
    assert!(
        !rep.files
            .contains(&"_delta_log/00000000000000000000.json".to_string())
    );
    let hint: Json = serde_json::from_str(
        &std::fs::read_to_string(out.path().join("_delta_log/_last_checkpoint")).unwrap(),
    )
    .unwrap();
    assert_eq!(hint["version"], 1);
    assert_eq!(hint["size"], 3); // protocol, metaData, one add
    let cp = std::fs::read(
        out.path()
            .join("_delta_log/00000000000000000001.checkpoint.parquet"),
    )
    .unwrap();
    assert_eq!(&cp[..4], b"PAR1");
}

/// Interop fixture: with RUNI_DELTA_EXPORT_TO set, writes a decrypted
/// export (partitioned data files, a checkpoint and later commits) there so
/// an independent Delta/Parquet reader can be pointed at it. Ignored by
/// default; it checks nothing on its own.
#[test]
#[ignore]
fn interop_fixture_export() {
    let Some(dest) = std::env::var_os("RUNI_DELTA_EXPORT_TO") else {
        return;
    };
    let d = Dir::new("fixture");
    let s = Schema::new(vec![
        Field::new("day", DataType::String, true),
        Field::new("ts", DataType::Timestamp, false),
        Field::new("host", DataType::String, true),
        Field::new("free", DataType::Long, true),
        Field::new("load", DataType::Double, true),
        Field::new("ok", DataType::Boolean, true),
    ])
    .unwrap();
    let t = Table::create(
        d.path(),
        ring(),
        s.clone(),
        vec!["day".into()],
        Some("fixture"),
    )
    .unwrap();
    let row = |day: Option<&str>, k: i64| {
        vec![
            day.map_or(Value::Null, |d| Value::String(d.into())),
            Value::Timestamp(1_795_860_000_000_000 + k),
            if k % 3 == 0 {
                Value::Null
            } else {
                Value::String(format!("h{k}"))
            },
            if k % 4 == 0 {
                Value::Null
            } else {
                Value::Long(-k)
            },
            Value::Double(k as f64 * 0.5),
            if k % 5 == 0 {
                Value::Null
            } else {
                Value::Boolean(k % 2 == 0)
            },
        ]
    };
    let rows: Vec<Vec<Value>> = (0..10)
        .map(|k| row(if k < 6 { Some("2026-11-28") } else { None }, k))
        .collect();
    t.append(&Batch::from_rows(&s, &rows).unwrap()).unwrap();
    t.checkpoint().unwrap();
    let more: Vec<Vec<Value>> = (10..13).map(|k| row(Some("2026-11-29"), k)).collect();
    t.append(&Batch::from_rows(&s, &more).unwrap()).unwrap();
    t.export_decrypted(None, &dest).unwrap();
}
