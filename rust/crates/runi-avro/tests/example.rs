// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Worked examples through the public API only, checked by comparing their output lines.

use runi_avro::{CODEC_DEFLATE, Decoder, Encoder, Error, read_ocf_bytes, write_ocf};

#[derive(Debug, Clone, PartialEq)]
struct Order {
    id: i64,
    sku: String,
    total: f64,
    note: String, // empty means no note
}

const ORDER_SCHEMA: &str = r#"{"type":"record","name":"Order","fields":[
	{"name":"id","type":"long"},
	{"name":"sku","type":"string"},
	{"name":"total","type":"double"},
	{"name":"note","type":["null","string"]}]}"#;

fn marshal_order(e: &mut Encoder, o: &Order) {
    e.long(o.id);
    e.string(&o.sku);
    e.double(o.total);
    e.optional_string((!o.note.is_empty()).then_some(o.note.as_str()));
}

fn unmarshal_order(d: &mut Decoder<'_>) -> Result<Order, Error> {
    Ok(Order {
        id: d.long()?,
        sku: d.string()?,
        total: d.double()?,
        note: d.optional_string()?.unwrap_or_default(),
    })
}

// Example
#[test]
fn example() {
    let orders = [
        Order {
            id: 1001,
            sku: "A-17".into(),
            total: 42.50,
            note: String::new(),
        },
        Order {
            id: 1002,
            sku: "B-03".into(),
            total: 9.99,
            note: "gift wrap".into(),
        },
    ];
    let mut file = Vec::new();
    write_ocf(
        &mut file,
        ORDER_SCHEMA,
        CODEC_DEFLATE,
        &orders,
        marshal_order,
    )
    .unwrap();
    let (hdr, got) = read_ocf_bytes(&file, unmarshal_order).unwrap();
    let mut lines = vec![format!("codec: {}", hdr.codec)];
    for o in &got {
        lines.push(format!("{} {} {:.2} {:?}", o.id, o.sku, o.total, o.note));
    }
    assert_eq!(
        lines,
        [
            "codec: deflate",
            r#"1001 A-17 42.50 """#,
            r#"1002 B-03 9.99 "gift wrap""#
        ]
    );
}

// ExampleEncoder
#[test]
fn example_encoder() {
    let mut e = Encoder::new();
    e.string("sensor-7");
    e.long(-3);
    e.float64_array(&[20.5, 21.0]);
    let mut src = e.bytes();
    let mut d = Decoder::new(&mut src);
    let name = d.string().unwrap();
    let delta = d.long().unwrap();
    let temps = d.float64_array().unwrap();
    let temps: Vec<String> = temps.iter().map(|t| t.to_string()).collect();
    assert_eq!(
        format!("{name} {delta} [{}]", temps.join(" ")),
        "sensor-7 -3 [20.5 21]"
    );
}
