// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Flat data files: a [`Batch`] to and from Parquet, plus the Delta `stats`
//! JSON of a file (numRecords, minValues, maxValues, nullCount).

use serde_json::{Map, Value as Json};

use crate::parquet::{self, Leaf, Logical, Physical, Repetition, SchemaElement, Stats};
use crate::schema::{Column, DataType, Field};
use crate::{Error, time};

/// Delta truncates string statistics; longer values keep only a prefix
/// minimum and no maximum (the prefix is a valid lower bound).
const STRING_STATS_PREFIX: usize = 32;

fn element(f: &Field) -> SchemaElement {
    let rep = if f.nullable {
        Repetition::Optional
    } else {
        Repetition::Required
    };
    let (p, l) = match f.data_type {
        DataType::Long => (Physical::Int64, Logical::None),
        DataType::Double => (Physical::Double, Logical::None),
        DataType::Boolean => (Physical::Boolean, Logical::None),
        DataType::String => (Physical::ByteArray, Logical::String),
        DataType::Timestamp => (Physical::Int64, Logical::TimestampMicrosUtc),
    };
    SchemaElement::leaf(&f.name, p, rep, l)
}

fn encode_leaf(f: &Field, c: &Column) -> Leaf {
    let n = c.len();
    let mut leaf = Leaf {
        num_values: n,
        max_def: u8::from(f.nullable),
        ..Leaf::default()
    };
    if f.nullable {
        leaf.def.reserve(n);
    }
    let mut nulls = 0i64;
    let (min, max): (Option<Vec<u8>>, Option<Vec<u8>>);
    macro_rules! defs {
        ($v:expr) => {
            if f.nullable {
                leaf.def.extend($v.iter().map(|x| u8::from(x.is_some())));
            }
        };
    }
    match c {
        Column::Long(v) | Column::Timestamp(v) => {
            defs!(v);
            leaf.plain.reserve(8 * n);
            let (mut lo, mut hi) = (i64::MAX, i64::MIN);
            for x in v {
                match x {
                    Some(x) => {
                        leaf.plain.extend_from_slice(&x.to_le_bytes());
                        lo = lo.min(*x);
                        hi = hi.max(*x);
                    }
                    None => nulls += 1,
                }
            }
            let any = (n as i64) > nulls;
            min = any.then(|| lo.to_le_bytes().to_vec());
            max = any.then(|| hi.to_le_bytes().to_vec());
        }
        Column::Double(v) => {
            defs!(v);
            leaf.plain.reserve(8 * n);
            let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
            let mut any = false;
            for x in v {
                match x {
                    Some(x) => {
                        leaf.plain.extend_from_slice(&x.to_le_bytes());
                        if !x.is_nan() {
                            any = true;
                            lo = lo.min(*x);
                            hi = hi.max(*x);
                        }
                    }
                    None => nulls += 1,
                }
            }
            // Parquet: a zero minimum is written as -0.0, a zero maximum as +0.0.
            if lo == 0.0 {
                lo = -0.0;
            }
            if hi == 0.0 {
                hi = 0.0;
            }
            min = any.then(|| lo.to_le_bytes().to_vec());
            max = any.then(|| hi.to_le_bytes().to_vec());
        }
        Column::Boolean(v) => {
            defs!(v);
            let mut bits = 0usize;
            let (mut lo, mut hi) = (true, false);
            for x in v {
                match x {
                    Some(b) => {
                        if bits.is_multiple_of(8) {
                            leaf.plain.push(0);
                        }
                        if *b && let Some(last) = leaf.plain.last_mut() {
                            *last |= 1 << (bits % 8);
                        }
                        bits += 1;
                        lo &= *b;
                        hi |= *b;
                    }
                    None => nulls += 1,
                }
            }
            min = (bits > 0).then(|| vec![u8::from(lo)]);
            max = (bits > 0).then(|| vec![u8::from(hi)]);
        }
        Column::String(v) => {
            defs!(v);
            let (mut lo, mut hi): (Option<&str>, Option<&str>) = (None, None);
            for x in v {
                match x {
                    Some(s) => {
                        parquet::push_byte_array(&mut leaf.plain, s.as_bytes());
                        if lo.is_none_or(|l| s.as_str() < l) {
                            lo = Some(s);
                        }
                        if hi.is_none_or(|h| s.as_str() > h) {
                            hi = Some(s);
                        }
                    }
                    None => nulls += 1,
                }
            }
            min = lo.map(|s| s.as_bytes().to_vec());
            max = hi.map(|s| s.as_bytes().to_vec());
        }
    }
    leaf.num_defined = n - nulls as usize;
    leaf.stats = Some(Stats {
        null_count: nulls,
        min,
        max,
    });
    leaf
}

/// Encodes the data columns (partition columns excluded) as one Parquet
/// file, and returns it with its Delta stats JSON.
pub(crate) fn encode(fields: &[&Field], cols: &[&Column]) -> Result<(Vec<u8>, String), Error> {
    let rows = cols.first().map_or(0, |c| c.len());
    let mut schema = Vec::with_capacity(fields.len() + 1);
    schema.push(SchemaElement::root(fields.len()));
    schema.extend(fields.iter().map(|f| element(f)));
    let leaves: Vec<Leaf> = fields
        .iter()
        .zip(cols)
        .map(|(f, c)| encode_leaf(f, c))
        .collect();
    let stats = stats_json(fields, &leaves, rows);
    let bytes = parquet::write_file(&schema, &leaves, rows, &[])?;
    Ok((bytes, stats))
}

fn stat_value(ty: DataType, b: &[u8], is_max: bool) -> Option<Json> {
    let i = || b.try_into().ok().map(i64::from_le_bytes);
    Some(match ty {
        DataType::Long => Json::from(i()?),
        DataType::Timestamp => {
            let us = i()?;
            // Millisecond precision as Delta writers use; widen outward so
            // the bound stays valid.
            let ms = if is_max {
                us.div_euclid(1000) + i64::from(us.rem_euclid(1000) != 0)
            } else {
                us.div_euclid(1000)
            };
            Json::from(time::iso8601_millis(ms))
        }
        DataType::Double => {
            let f = f64::from_le_bytes(b.try_into().ok()?);
            serde_json::Number::from_f64(f).map(Json::Number)?
        }
        DataType::Boolean => Json::from(*b.first()? != 0),
        DataType::String => {
            let s = std::str::from_utf8(b).ok()?;
            if s.chars().count() > STRING_STATS_PREFIX {
                if is_max {
                    return None;
                }
                Json::from(s.chars().take(STRING_STATS_PREFIX).collect::<String>())
            } else {
                Json::from(s)
            }
        }
    })
}

fn stats_json(fields: &[&Field], leaves: &[Leaf], rows: usize) -> String {
    let mut min = Map::new();
    let mut max = Map::new();
    let mut nulls = Map::new();
    for (f, l) in fields.iter().zip(leaves) {
        let Some(s) = &l.stats else { continue };
        nulls.insert(f.name.clone(), Json::from(s.null_count));
        if let Some(v) = s
            .min
            .as_deref()
            .and_then(|b| stat_value(f.data_type, b, false))
        {
            min.insert(f.name.clone(), v);
        }
        if let Some(v) = s
            .max
            .as_deref()
            .and_then(|b| stat_value(f.data_type, b, true))
        {
            max.insert(f.name.clone(), v);
        }
    }
    let mut o = Map::new();
    o.insert("numRecords".into(), Json::from(rows as u64));
    o.insert("minValues".into(), Json::Object(min));
    o.insert("maxValues".into(), Json::Object(max));
    o.insert("nullCount".into(), Json::Object(nulls));
    Json::Object(o).to_string()
}

fn decode_leaf(f: &Field, leaf: &Leaf, rows: usize) -> Result<Column, Error> {
    let bad = |m: &str| Error::Format(format!("data file column {:?}: {m}", f.name));
    if leaf.max_rep != 0 || leaf.num_values != rows {
        return Err(bad("not a flat column"));
    }
    if !f.nullable && leaf.num_defined != rows {
        return Err(bad("nulls in a non-nullable column"));
    }
    let defined = |i: usize| leaf.max_def == 0 || leaf.def[i] == leaf.max_def;
    macro_rules! fixed {
        ($t:ty, $ctor:path) => {{
            let mut vals = leaf.plain.chunks_exact(8).map(|c| {
                let mut a = [0u8; 8];
                a.copy_from_slice(c);
                <$t>::from_le_bytes(a)
            });
            let mut out = Vec::with_capacity(rows);
            for i in 0..rows {
                out.push(if defined(i) {
                    Some(vals.next().ok_or_else(|| bad("too few values"))?)
                } else {
                    None
                });
            }
            $ctor(out)
        }};
    }
    Ok(match f.data_type {
        DataType::Long => fixed!(i64, Column::Long),
        DataType::Timestamp => fixed!(i64, Column::Timestamp),
        DataType::Double => fixed!(f64, Column::Double),
        DataType::Boolean => {
            let mut k = 0usize;
            let mut out = Vec::with_capacity(rows);
            for i in 0..rows {
                out.push(if defined(i) {
                    let b = leaf.plain.get(k / 8).ok_or_else(|| bad("too few values"))?;
                    let v = b >> (k % 8) & 1 == 1;
                    k += 1;
                    Some(v)
                } else {
                    None
                });
            }
            Column::Boolean(out)
        }
        DataType::String => {
            let mut it = parquet::byte_arrays(&leaf.plain);
            let mut out = Vec::with_capacity(rows);
            for i in 0..rows {
                out.push(if defined(i) {
                    let b = it.next().ok_or_else(|| bad("too few values"))??;
                    Some(
                        std::str::from_utf8(b)
                            .map_err(|_| bad("string is not UTF-8"))?
                            .to_owned(),
                    )
                } else {
                    None
                });
            }
            Column::String(out)
        }
    })
}

/// Decodes a data file into the given data columns (by name), checking
/// each column's physical type and annotation against the table schema.
pub(crate) fn decode(bytes: &[u8], fields: &[&Field]) -> Result<(usize, Vec<Column>), Error> {
    let file = parquet::read_file(bytes)?;
    let paths = parquet::leaf_paths(&file.schema)?;
    let leaf_elems: Vec<&SchemaElement> = file
        .schema
        .iter()
        .skip(1)
        .filter(|e| e.num_children == 0)
        .collect();
    let mut out = Vec::with_capacity(fields.len());
    for f in fields {
        let idx = paths
            .iter()
            .position(|p| p.len() == 1 && p[0] == f.name)
            .ok_or_else(|| Error::Format(format!("data file lacks column {:?}", f.name)))?;
        let want = element(f);
        let got = leaf_elems[idx];
        if got.physical != want.physical
            || (want.logical != Logical::None && got.logical != want.logical)
        {
            return Err(Error::Format(format!(
                "data file column {:?} has a different type",
                f.name
            )));
        }
        out.push(decode_leaf(f, &file.leaves[idx], file.num_rows)?);
    }
    Ok((file.num_rows, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_are_delta_shaped() {
        let fields = [
            Field::new("n", DataType::Long, true),
            Field::new("t", DataType::Timestamp, true),
            Field::new("s", DataType::String, true),
            Field::new("d", DataType::Double, true),
            Field::new("b", DataType::Boolean, true),
        ];
        let cols = [
            Column::Long(vec![Some(3), None, Some(-2)]),
            Column::Timestamp(vec![Some(1_500), Some(2_000), None]),
            Column::String(vec![Some("b".into()), Some("a".into()), None]),
            Column::Double(vec![Some(f64::NAN), Some(0.0), Some(2.5)]),
            Column::Boolean(vec![None, None, None]),
        ];
        let f: Vec<&Field> = fields.iter().collect();
        let c: Vec<&Column> = cols.iter().collect();
        let (bytes, stats) = encode(&f, &c).unwrap();
        let s: Json = serde_json::from_str(&stats).unwrap();
        assert_eq!(s["numRecords"], 3);
        assert_eq!(s["minValues"]["n"], -2);
        assert_eq!(s["maxValues"]["n"], 3);
        assert_eq!(s["nullCount"]["n"], 1);
        assert_eq!(s["minValues"]["t"], "1970-01-01T00:00:00.001Z");
        assert_eq!(s["maxValues"]["t"], "1970-01-01T00:00:00.002Z");
        assert_eq!(s["minValues"]["s"], "a");
        assert_eq!(s["maxValues"]["s"], "b");
        assert_eq!(s["minValues"]["d"], -0.0);
        assert_eq!(s["maxValues"]["d"], 2.5);
        assert_eq!(s["nullCount"]["b"], 3);
        assert!(s["minValues"].get("b").is_none());
        let (rows, back) = decode(&bytes, &f).unwrap();
        assert_eq!(rows, 3);
        assert_eq!(back[0], cols[0]);
        assert_eq!(back[1], cols[1]);
        assert_eq!(back[2], cols[2]);
        assert_eq!(back[4], cols[4]);
        let Column::Double(d) = &back[3] else {
            panic!()
        };
        assert!(d[0].unwrap().is_nan());
        assert_eq!(&d[1..], &[Some(0.0), Some(2.5)]);
    }

    #[test]
    fn long_strings_keep_a_prefix_minimum_only() {
        let fields = [Field::new("s", DataType::String, false)];
        let long = "x".repeat(40);
        let cols = [Column::String(vec![Some(long.clone())])];
        let (_, stats) = encode(&[&fields[0]], &[&cols[0]]).unwrap();
        let s: Json = serde_json::from_str(&stats).unwrap();
        assert_eq!(s["minValues"]["s"], "x".repeat(32));
        assert!(s["maxValues"].get("s").is_none());
    }

    #[test]
    fn type_mismatch_is_refused() {
        let a = Field::new("a", DataType::Long, true);
        let (bytes, _) = encode(&[&a], &[&Column::Long(vec![Some(1)])]).unwrap();
        let as_string = Field::new("a", DataType::String, true);
        assert!(decode(&bytes, &[&as_string]).is_err());
        let missing = Field::new("b", DataType::Long, true);
        assert!(decode(&bytes, &[&missing]).is_err());
    }
}
