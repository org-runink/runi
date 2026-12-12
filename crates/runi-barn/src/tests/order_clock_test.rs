// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::log::{FileEntry, LogEntry, State};

/// frozenClock — the same instant forever.
fn frozen() -> Options {
    let at = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    Options::default().clock(move || at)
}

#[test]
fn merge_keeps_commit_order_when_every_file_shares_a_timestamp() {
    let (tb, _) = new_table(frozen());
    for i in 0..20 {
        let rows: Vec<Row> = (0..5)
            .map(|j| row(&format!("k{:03}", i * 5 + j), b"v"))
            .collect();
        tb.put(&ctx(), &rows).unwrap();
    }
    let snap = tb.latest(&ctx()).unwrap();
    let files = snap.s.sorted_files();
    assert_eq!(files.len(), 20);
    assert!(files.windows(2).all(|w| w[0].version <= w[1].version));
    let refs: Vec<&FileEntry> = files.iter().collect();
    let winners = tb.merge(&ctx(), &refs, |_| true).unwrap();
    assert_eq!(winners.len(), 100);
    assert!(winners.windows(2).all(|w| w[0].key <= w[1].key));
}

#[test]
fn newest_row_wins_when_timestamps_collide() {
    let (tb, _) = new_table(frozen());
    for i in 0..10 {
        put1(&tb, "same", format!("write-{i:02}").as_bytes());
    }
    let (got, ok) = tb.get(&ctx(), "same").unwrap();
    assert!(ok);
    assert_eq!(got.payload, b"write-09");
}

#[test]
fn files_added_by_one_commit_are_ordered_by_path() {
    let mut s = State::empty();
    let f = |p: &str| FileEntry {
        path: p.into(),
        rows: 1,
        ..FileEntry::default()
    };
    let e = LogEntry {
        version: 1,
        parent: 0,
        add: vec![f("data/cccc"), f("data/aaaa"), f("data/bbbb")],
        ..LogEntry::default()
    };
    s.apply_here(&e).unwrap();
    let got: Vec<&str> = s
        .sorted_files()
        .iter()
        .map(|f| {
            assert_eq!(f.version, 1);
            f.path.as_str()
        })
        .collect();
    assert_eq!(got, ["data/aaaa", "data/bbbb", "data/cccc"]);
}
