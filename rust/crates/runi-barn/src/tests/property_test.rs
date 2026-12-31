// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Property tests with a splitmix64 stream.

use std::collections::HashMap;

use super::*;

type Model = HashMap<String, String>;

fn apply_op(m: &mut Model, key: &str, payload: &str, del: bool) {
    if del {
        m.remove(key);
    } else {
        m.insert(key.to_owned(), payload.to_owned());
    }
}

#[test]
fn property_the_table_matches_a_model_of_its_commits() {
    let mut r = Rng::new(181 << 32 | 182);
    for _ in 0..200 {
        let (tb, _) = new_table(Options::default());
        let mut want = Model::new();
        for _ in 0..1 + r.intn(30) {
            let batch = 1 + r.intn(4);
            if r.intn(4) == 0 {
                let keys: Vec<String> = (0..batch)
                    .map(|_| {
                        let k = format!("k{}", r.intn(12));
                        apply_op(&mut want, &k, "", true);
                        k
                    })
                    .collect();
                tb.delete(&ctx(), &keys).unwrap();
                continue;
            }
            let rows: Vec<Row> = (0..batch)
                .map(|_| {
                    let k = format!("k{}", r.intn(12));
                    let v = format!("v{}", r.intn(1000));
                    apply_op(&mut want, &k, &v, false);
                    row(&k, v.as_bytes())
                })
                .collect();
            tb.put(&ctx(), &rows).unwrap();
        }
        let got = tb.scan(&ctx(), "").unwrap();
        assert_eq!(got.len(), want.len());
        for rec in &got {
            assert_eq!(rec.payload, want[&rec.key].as_bytes(), "key {}", rec.key);
        }
        for (k, v) in &want {
            let (rec, ok) = tb.get(&ctx(), k).unwrap();
            assert!(ok && rec.payload == v.as_bytes(), "Get({k})");
        }
        assert!(!tb.get(&ctx(), "absent").unwrap().1);
    }
}

#[test]
fn property_old_snapshots_never_change() {
    let mut r = Rng::new(183 << 32 | 184);
    for _ in 0..200 {
        let (tb, _) = new_table(Options::default());
        let mut marks: Vec<(i64, Model)> = Vec::new();
        let mut want = Model::new();
        for _ in 0..1 + r.intn(20) {
            let k = format!("k{}", r.intn(8));
            if r.intn(4) == 0 {
                tb.delete(&ctx(), &[&k]).unwrap();
                apply_op(&mut want, &k, "", true);
            } else {
                let v = format!("v{}", r.intn(1000));
                put1(&tb, &k, v.as_bytes());
                apply_op(&mut want, &k, &v, false);
            }
            marks.push((tb.version(&ctx()).unwrap(), want.clone()));
        }
        for (version, rows) in &marks {
            let got = tb
                .snapshot(&ctx(), *version)
                .unwrap()
                .scan(&ctx(), "")
                .unwrap();
            assert_eq!(got.len(), rows.len(), "snapshot {version}");
            for rec in got {
                assert_eq!(rec.payload, rows[&rec.key].as_bytes(), "snapshot {version}");
            }
        }
    }
}

#[test]
fn property_compaction_preserves_every_visible_row() {
    let mut r = Rng::new(185 << 32 | 186);
    for _ in 0..150 {
        let (tb, _) = new_table(Options::default().compaction(1 << 20, 0.0));
        let mut want = Model::new();
        for _ in 0..1 + r.intn(25) {
            let k = format!("k{}", r.intn(10));
            if r.intn(3) == 0 {
                tb.delete(&ctx(), &[&k]).unwrap();
                apply_op(&mut want, &k, "", true);
            } else {
                let v = format!("v{}", r.intn(1000));
                put1(&tb, &k, v.as_bytes());
                apply_op(&mut want, &k, &v, false);
            }
        }
        let before = tb.scan(&ctx(), "").unwrap();
        tb.compact(&ctx()).unwrap();
        let after = tb.scan(&ctx(), "").unwrap();
        assert_eq!(before.len(), after.len());
        for (b, a) in before.iter().zip(&after) {
            assert_eq!((&b.key, &b.payload), (&a.key, &a.payload));
        }
        for rec in &after {
            assert_eq!(rec.payload, want[&rec.key].as_bytes());
        }
    }
}

#[test]
fn property_prefix_scan_is_exact() {
    let mut r = Rng::new(187 << 32 | 188);
    let alphabet = ["a", "ab", "abc", "b", "ba", "", "a/b", "a/bc"];
    for _ in 0..300 {
        let (tb, _) = new_table(Options::default());
        let mut want = Model::new();
        for _ in 0..1 + r.intn(20) {
            let k = format!(
                "{}{}",
                alphabet[r.intn(alphabet.len() as u64) as usize],
                r.intn(5)
            );
            let v = format!("v{}", r.intn(1000));
            put1(&tb, &k, v.as_bytes());
            want.insert(k, v);
        }
        let snap = tb.latest(&ctx()).unwrap();
        for prefix in alphabet {
            let got = snap.scan(&ctx(), prefix).unwrap();
            let seen: std::collections::HashSet<&str> = got
                .iter()
                .map(|rec| {
                    assert!(
                        rec.key.starts_with(prefix),
                        "scan {prefix:?} returned {:?}",
                        rec.key
                    );
                    rec.key.as_str()
                })
                .collect();
            for k in want.keys() {
                assert!(
                    !k.starts_with(prefix) || seen.contains(k.as_str()),
                    "scan {prefix:?} missed {k:?}"
                );
            }
        }
    }
}

#[test]
fn property_versions_advance_monotonically() {
    let mut r = Rng::new(189 << 32 | 190);
    for _ in 0..300 {
        let (tb, _) = new_table(Options::default());
        let mut prev = tb.version(&ctx()).unwrap();
        for _ in 0..1 + r.intn(20) {
            let empty = r.intn(5) == 0;
            let rows = if empty {
                Vec::new()
            } else {
                vec![row(&format!("k{}", r.intn(6)), b"v")]
            };
            let res = tb.put(&ctx(), &rows);
            assert_eq!(res.is_err(), empty, "empty={empty}: {res:?}");
            let got = tb.version(&ctx()).unwrap();
            assert_eq!(got, if empty { prev } else { prev + 1 });
            prev = got;
        }
    }
}
