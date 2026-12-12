// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;

// Example
#[test]
fn example() {
    let now = UNIX_EPOCH + Duration::from_secs(1_767_225_600);
    let t = Table::open(
        MemStore::new(),
        kek(),
        "shop",
        "orders",
        Options::default().clock(move || now),
    )
    .unwrap();
    let v1 = t
        .put(
            &ctx(),
            &[
                row("order/1", br#"{"status":"open"}"#),
                row("order/2", br#"{"status":"open"}"#),
            ],
        )
        .unwrap();
    let v2 = put1(&t, "order/1", br#"{"status":"shipped"}"#);
    let v3 = t.delete(&ctx(), &["order/2"]).unwrap();
    let mut out = format!("versions: {v1} {v2} {v3}\n");
    for r in t.scan(&ctx(), "order/").unwrap() {
        out += &format!(
            "{} v{} {}\n",
            r.key,
            r.version,
            String::from_utf8_lossy(&r.payload)
        );
    }
    assert_eq!(
        out,
        "versions: 1 2 3\norder/1 v2 {\"status\":\"shipped\"}\n"
    );
}

// ExampleTable_Snapshot
#[test]
fn example_table_snapshot() {
    let t = Table::open(
        MemStore::new(),
        kek(),
        "shop",
        "sensors",
        Options::default(),
    )
    .unwrap();
    put1(&t, "sensor/a", b"21.5");
    put1(&t, "sensor/a", b"23.0");
    let (r, _) = t
        .snapshot(&ctx(), 1)
        .unwrap()
        .get(&ctx(), "sensor/a")
        .unwrap();
    let (cur, _) = t.get(&ctx(), "sensor/a").unwrap();
    let out = format!(
        "v1: {}, head: {}",
        String::from_utf8_lossy(&r.payload),
        String::from_utf8_lossy(&cur.payload)
    );
    assert_eq!(out, "v1: 21.5, head: 23.0");
}
