// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use runi_salvage::{Object, Slot, decode};

#[derive(Default)]
struct Forecast {
    region: String,
    units: i64,
}

impl Object for Forecast {
    const FIELDS: &'static [&'static str] = &["region", "units"];
    fn field(&mut self, i: usize) -> Slot<'_> {
        match i {
            0 => Slot::Str(&mut self.region),
            _ => Slot::I64(&mut self.units),
        }
    }
}

// ports example_test.go: ExampleDecode
#[test]
fn example_decode() {
    let reply = "Sure! Here is the forecast you asked for:\n```json\n{\"region\": \"north\", \"units\": 1240}\n```\nLet me know if you want the other regions.";
    let mut f = Forecast::default();
    let out = match decode(reply, &mut f) {
        Ok(()) => format!("{} {}", f.region, f.units),
        Err(_) => "no forecast in the reply".into(),
    };
    assert_eq!(out, "north 1240");
}
