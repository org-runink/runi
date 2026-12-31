// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use runi_avro::CODEC_DEFLATE;

use super::*;
use crate::data::{ROW_SCHEMA, marshal_row, unmarshal_row};
use crate::log::{CHECKPOINT_SCHEMA, marshal_cp, unmarshal_cp};

// Every Avro
// object is rewritten with the pre-rename schema namespace (and re-sealed, as
// the table would have sealed it) and must still open, read and time-travel.
#[test]
fn tables_written_as_legacy_still_open() {
    let ms = mem();
    let tb = open_on(
        ms.clone(),
        "events",
        Options::default().checkpoint_interval(2),
    )
    .unwrap();
    for (k, v) in [("a", "one"), ("b", "two"), ("a", "three")] {
        put1(&tb, k, v.as_bytes());
    }
    let old_row = ROW_SCHEMA.replacen("org.runink.store.barn", "org.runink.store.legacy", 1);
    let old_cp = CHECKPOINT_SCHEMA.replacen("org.runink.store.barn", "org.runink.store.legacy", 1);
    let (mut data, mut cps) = (0, 0);
    for k in ms.list(&ctx(), "tables/acme/events/").unwrap() {
        let body = tb.read_object(&ctx(), &k).unwrap();
        if !body.starts_with(b"Obj\x01") {
            continue; // the log entries and the hint are not Avro
        }
        let mut buf = Vec::new();
        let schema = if k.contains("_checkpoint/") {
            let (_, files) = runi_avro::read_ocf_bytes(&body, unmarshal_cp).unwrap();
            runi_avro::write_ocf(&mut buf, &old_cp, CODEC_DEFLATE, &files, marshal_cp).unwrap();
            cps += 1;
            runi_avro::read_ocf_bytes(&buf, unmarshal_cp)
                .unwrap()
                .0
                .schema
        } else {
            let (_, rows) = runi_avro::read_ocf_bytes(&body, unmarshal_row).unwrap();
            runi_avro::write_ocf(&mut buf, &old_row, CODEC_DEFLATE, &rows, marshal_row).unwrap();
            data += 1;
            runi_avro::read_ocf_bytes(&buf, unmarshal_row)
                .unwrap()
                .0
                .schema
        };
        assert!(
            schema.contains("org.runink.store.legacy"),
            "{k} not rewritten"
        );
        ms.put(&ctx(), &k, &sealed(&k, &buf)).unwrap();
    }
    assert!(
        data > 0 && cps > 0,
        "rewrote {data} data files and {cps} checkpoints"
    );

    let again = open_on(
        ms.clone(),
        "events",
        Options::default().checkpoint_interval(2),
    )
    .unwrap();
    let (rec, ok) = again.get(&ctx(), "a").unwrap();
    assert!(ok && rec.payload == b"three");
    let (rec, ok) = again.snapshot(&ctx(), 1).unwrap().get(&ctx(), "a").unwrap();
    assert!(ok && rec.payload == b"one");
    put1(&again, "c", b"four");
}
