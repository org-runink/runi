// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! A minimal Parquet file writer and reader (format 2.x structures, file
//! version 1): PLAIN values, RLE/bit-packed hybrid levels, UNCOMPRESSED
//! data pages (v1), one row group per file written, any number read.
//!
//! The layer works on leaf column chunks: the caller supplies the flattened
//! schema (depth-first [`SchemaElement`]s, as in the footer) and, per leaf,
//! the PLAIN-encoded non-null values plus repetition/definition levels. The
//! flat table files and the nested checkpoint files are both built on it.
//!
//! ```text
//! "PAR1" | per leaf: PageHeader (thrift) + [rep levels][def levels] values
//!        | FileMetaData (thrift compact) | u32 LE footer length | "PAR1"
//! ```

use crate::Error;
use crate::thrift::{self, T_BINARY, T_I32, T_STRUCT, TStruct, TValue};

pub(crate) const MAGIC: &[u8; 4] = b"PAR1";

/// Parquet physical types (the `Type` enum of parquet.thrift).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Physical {
    Boolean = 0,
    Int32 = 1,
    Int64 = 2,
    Double = 5,
    ByteArray = 6,
}

impl Physical {
    fn from_i32(v: i32) -> Result<Self, Error> {
        Ok(match v {
            0 => Physical::Boolean,
            1 => Physical::Int32,
            2 => Physical::Int64,
            5 => Physical::Double,
            6 => Physical::ByteArray,
            _ => return Err(fmt_err(format!("unsupported physical type {v}"))),
        })
    }
}

/// `FieldRepetitionType`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Repetition {
    Required = 0,
    Optional = 1,
    Repeated = 2,
}

/// The annotations this crate writes or understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Logical {
    None,
    /// UTF-8 string: logicalType STRING, converted type UTF8.
    String,
    /// Timestamp, microseconds, adjusted to UTC; converted TIMESTAMP_MICROS.
    TimestampMicrosUtc,
    /// MAP group (converted MAP).
    Map,
    /// LIST group (converted LIST).
    List,
}

/// One entry of the footer schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SchemaElement {
    pub(crate) name: String,
    /// `None` for groups.
    pub(crate) physical: Option<Physical>,
    /// `None` only for the root.
    pub(crate) repetition: Option<Repetition>,
    pub(crate) num_children: usize,
    pub(crate) logical: Logical,
}

impl SchemaElement {
    pub(crate) fn root(num_children: usize) -> Self {
        SchemaElement {
            name: "schema".into(),
            physical: None,
            repetition: None,
            num_children,
            logical: Logical::None,
        }
    }

    pub(crate) fn leaf(name: &str, p: Physical, r: Repetition, l: Logical) -> Self {
        SchemaElement {
            name: name.into(),
            physical: Some(p),
            repetition: Some(r),
            num_children: 0,
            logical: l,
        }
    }

    pub(crate) fn group(name: &str, r: Repetition, n: usize, l: Logical) -> Self {
        SchemaElement {
            name: name.into(),
            physical: None,
            repetition: Some(r),
            num_children: n,
            logical: l,
        }
    }
}

/// Column chunk statistics (min/max as PLAIN-encoded single values).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Stats {
    pub(crate) null_count: i64,
    pub(crate) min: Option<Vec<u8>>,
    pub(crate) max: Option<Vec<u8>>,
}

/// One leaf column's data: levels plus PLAIN values for the defined slots.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Leaf {
    /// Number of level entries (rows for a flat column, including nulls).
    pub(crate) num_values: usize,
    /// Number of non-null values in `plain`.
    pub(crate) num_defined: usize,
    pub(crate) max_rep: u8,
    pub(crate) max_def: u8,
    /// Empty when `max_rep == 0`.
    pub(crate) rep: Vec<u8>,
    /// Empty when `max_def == 0`.
    pub(crate) def: Vec<u8>,
    pub(crate) plain: Vec<u8>,
    pub(crate) stats: Option<Stats>,
}

fn fmt_err(msg: String) -> Error {
    Error::Format(format!("parquet: {msg}"))
}

/// Bits needed to store levels up to `max`.
pub(crate) fn bit_width(max: u8) -> u8 {
    (8 - max.leading_zeros()) as u8
}

/// RLE / bit-packed hybrid encoding of `values` at `width` bits (no length
/// prefix). Runs of 8+ equal values starting on a group boundary become RLE
/// runs; everything else is bit-packed in groups of 8, padded at the end.
pub(crate) fn rle_encode(values: &[u8], width: u8, out: &mut Vec<u8>) {
    let bytes_per = usize::from(width).div_ceil(8);
    let mut i = 0;
    let mut packed_start: Option<usize> = None;
    let flush_packed = |out: &mut Vec<u8>, from: usize, to: usize| {
        // values[from..to], to - from a multiple of 8 unless it is the tail.
        let groups = (to - from).div_ceil(8);
        thrift::write_uvarint(out, ((groups as u64) << 1) | 1);
        let mut acc: u32 = 0;
        let mut nbits = 0u32;
        for g in 0..groups * 8 {
            let v = values
                .get(from + g)
                .copied()
                .filter(|_| from + g < to)
                .unwrap_or(0);
            acc |= u32::from(v) << nbits;
            nbits += u32::from(width);
            while nbits >= 8 {
                out.push(acc as u8);
                acc >>= 8;
                nbits -= 8;
            }
        }
        if nbits > 0 {
            out.push(acc as u8);
        }
    };
    while i < values.len() {
        let v = values[i];
        let mut run = 1;
        while i + run < values.len() && values[i + run] == v {
            run += 1;
        }
        if run >= 8 {
            if let Some(s) = packed_start.take() {
                flush_packed(out, s, i);
            }
            thrift::write_uvarint(out, (run as u64) << 1);
            for b in 0..bytes_per {
                out.push(((u32::from(v)) >> (8 * b)) as u8);
            }
            i += run;
        } else {
            if packed_start.is_none() {
                packed_start = Some(i);
            }
            // Take a whole group of 8 into the bit-packed run.
            i = (i + 8).min(values.len());
        }
    }
    if let Some(s) = packed_start {
        flush_packed(out, s, values.len());
    }
}

/// Decodes `n` values of the hybrid encoding from `buf`; returns them and
/// the bytes consumed.
pub(crate) fn rle_decode(buf: &[u8], width: u8, n: usize) -> Result<(Vec<u8>, usize), Error> {
    let mut out = Vec::with_capacity(n);
    let bytes_per = usize::from(width).div_ceil(8);
    let mut pos = 0usize;
    let truncated = || fmt_err("level data truncated".into());
    while out.len() < n {
        let mut h = 0u64;
        let mut shift = 0;
        loop {
            let b = *buf.get(pos).ok_or_else(truncated)?;
            pos += 1;
            h |= u64::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                break;
            }
            shift += 7;
            if shift > 63 {
                return Err(fmt_err("level header overflow".into()));
            }
        }
        if h & 1 == 1 {
            let groups = usize::try_from(h >> 1).map_err(|_| truncated())?;
            let nbytes = groups
                .checked_mul(usize::from(width))
                .ok_or_else(truncated)?;
            let data = buf.get(pos..pos + nbytes).ok_or_else(truncated)?;
            pos += nbytes;
            let mask = if width == 8 {
                0xFF
            } else {
                (1u32 << width) - 1
            };
            let mut acc: u32 = 0;
            let mut nbits = 0u32;
            let mut it = data.iter();
            for _ in 0..groups * 8 {
                while nbits < u32::from(width) {
                    acc |= u32::from(*it.next().ok_or_else(truncated)?) << nbits;
                    nbits += 8;
                }
                if out.len() < n {
                    out.push((acc & mask) as u8);
                }
                acc >>= width;
                nbits -= u32::from(width);
            }
        } else {
            let run = usize::try_from(h >> 1).map_err(|_| truncated())?;
            let mut v = 0u32;
            for b in 0..bytes_per {
                v |= u32::from(*buf.get(pos + b).ok_or_else(truncated)?) << (8 * b);
            }
            pos += bytes_per;
            let v = u8::try_from(v).map_err(|_| fmt_err("level out of range".into()))?;
            let take = run.min(n - out.len());
            out.extend(std::iter::repeat_n(v, take));
        }
    }
    Ok((out, pos))
}

fn levels_block(levels: &[u8], max: u8, out: &mut Vec<u8>) {
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    rle_encode(levels, bit_width(max), out);
    let len = (out.len() - start - 4) as u32;
    out[start..start + 4].copy_from_slice(&len.to_le_bytes());
}

fn write_stats(w: &mut thrift::Writer, id: i16, s: &Stats) {
    w.begin(id);
    w.i64(3, s.null_count);
    if let Some(max) = &s.max {
        w.binary(5, max);
    }
    if let Some(min) = &s.min {
        w.binary(6, min);
    }
    w.end();
}

fn write_logical(w: &mut thrift::Writer, l: Logical) {
    // converted_type (6), then logicalType union (10).
    match l {
        Logical::None => {}
        Logical::String => {
            w.i32(6, 0); // UTF8
            w.begin(10);
            w.begin(1); // STRING: StringType {}
            w.end();
            w.end();
        }
        Logical::TimestampMicrosUtc => {
            w.i32(6, 10); // TIMESTAMP_MICROS
            w.begin(10);
            w.begin(8); // TIMESTAMP
            w.bool(1, true); // isAdjustedToUTC
            w.begin(2); // unit: TimeUnit
            w.begin(2); // MICROS: MicroSeconds {}
            w.end();
            w.end();
            w.end();
            w.end();
        }
        Logical::Map => {
            w.i32(6, 1); // MAP
            w.begin(10);
            w.begin(2); // MAP: MapType {}
            w.end();
            w.end();
        }
        Logical::List => {
            w.i32(6, 3); // LIST
            w.begin(10);
            w.begin(3); // LIST: ListType {}
            w.end();
            w.end();
        }
    }
}

/// Paths (names from below the root) of every leaf, depth first.
pub(crate) fn leaf_paths(schema: &[SchemaElement]) -> Result<Vec<Vec<String>>, Error> {
    fn walk(
        schema: &[SchemaElement],
        i: &mut usize,
        path: &mut Vec<String>,
        out: &mut Vec<Vec<String>>,
    ) -> Result<(), Error> {
        let e = schema
            .get(*i)
            .ok_or_else(|| fmt_err("schema truncated".into()))?;
        *i += 1;
        path.push(e.name.clone());
        if e.num_children == 0 {
            out.push(path.clone());
        } else {
            for _ in 0..e.num_children {
                walk(schema, i, path, out)?;
            }
        }
        path.pop();
        Ok(())
    }
    let root = schema
        .first()
        .ok_or_else(|| fmt_err("empty schema".into()))?;
    let mut out = Vec::new();
    let mut i = 1;
    let mut path = Vec::new();
    for _ in 0..root.num_children {
        walk(schema, &mut i, &mut path, &mut out)?;
    }
    if i != schema.len() {
        return Err(fmt_err("schema has trailing elements".into()));
    }
    Ok(out)
}

/// Serialises a complete Parquet file with one row group.
pub(crate) fn write_file(
    schema: &[SchemaElement],
    leaves: &[Leaf],
    num_rows: usize,
    kv: &[(&str, &str)],
) -> Result<Vec<u8>, Error> {
    let paths = leaf_paths(schema)?;
    let leaf_elems: Vec<&SchemaElement> = schema
        .iter()
        .filter(|e| e.num_children == 0 && e.physical.is_some())
        .collect();
    if paths.len() != leaves.len() || leaf_elems.len() != leaves.len() {
        return Err(Error::Schema("leaf count does not match schema".into()));
    }
    let mut out = Vec::with_capacity(
        64 + leaves
            .iter()
            .map(|l| l.plain.len() + l.def.len() / 4 + l.rep.len() / 4 + 64)
            .sum::<usize>(),
    );
    out.extend_from_slice(MAGIC);
    // (data_page_offset, total size, leaf index)
    let mut chunks = Vec::with_capacity(leaves.len());
    let mut body = Vec::new();
    for (idx, leaf) in leaves.iter().enumerate() {
        body.clear();
        if leaf.max_rep > 0 {
            levels_block(&leaf.rep, leaf.max_rep, &mut body);
        }
        if leaf.max_def > 0 {
            levels_block(&leaf.def, leaf.max_def, &mut body);
        }
        body.extend_from_slice(&leaf.plain);
        let page_len = i32::try_from(body.len()).map_err(|_| fmt_err("page too large".into()))?;
        let num_values =
            i32::try_from(leaf.num_values).map_err(|_| fmt_err("too many values".into()))?;
        let mut h = thrift::Writer::new();
        h.i32(1, 0); // DATA_PAGE
        h.i32(2, page_len);
        h.i32(3, page_len);
        h.begin(5); // DataPageHeader
        h.i32(1, num_values);
        h.i32(2, 0); // PLAIN
        h.i32(3, 3); // definition levels: RLE
        h.i32(4, 3); // repetition levels: RLE
        h.end();
        let header = h.finish();
        let offset = out.len() as i64;
        out.extend_from_slice(&header);
        out.extend_from_slice(&body);
        chunks.push((offset, (header.len() + body.len()) as i64, idx));
    }

    let mut w = thrift::Writer::new();
    w.i32(1, 1); // version
    w.list(2, T_STRUCT, schema.len());
    for e in schema {
        w.elem_begin();
        if let Some(p) = e.physical {
            w.i32(1, p as i32);
        }
        if let Some(r) = e.repetition {
            w.i32(3, r as i32);
        }
        w.binary(4, e.name.as_bytes());
        if e.num_children > 0 {
            w.i32(5, e.num_children as i32);
        }
        write_logical(&mut w, e.logical);
        w.end();
    }
    w.i64(3, num_rows as i64);
    let total: i64 = chunks.iter().map(|c| c.1).sum();
    w.list(4, T_STRUCT, 1);
    w.elem_begin(); // RowGroup
    w.list(1, T_STRUCT, chunks.len());
    for &(offset, size, idx) in &chunks {
        let leaf = &leaves[idx];
        let elem = leaf_elems[idx];
        w.elem_begin(); // ColumnChunk
        w.i64(2, offset); // file_offset
        w.begin(3); // ColumnMetaData
        w.i32(1, elem.physical.map_or(0, |p| p as i32));
        w.list(
            2,
            T_I32,
            if leaf.max_def > 0 || leaf.max_rep > 0 {
                2
            } else {
                1
            },
        );
        w.elem_i32(0); // PLAIN
        if leaf.max_def > 0 || leaf.max_rep > 0 {
            w.elem_i32(3); // RLE (levels)
        }
        w.list(3, T_BINARY, paths[idx].len());
        for p in &paths[idx] {
            w.elem_binary(p.as_bytes());
        }
        w.i32(4, 0); // UNCOMPRESSED
        w.i64(5, leaf.num_values as i64);
        w.i64(6, size);
        w.i64(7, size);
        w.i64(9, offset); // data_page_offset
        if let Some(s) = &leaf.stats {
            write_stats(&mut w, 12, s);
        }
        w.end();
        w.end();
    }
    w.i64(2, total);
    w.i64(3, num_rows as i64);
    w.i64(5, 4); // file_offset of the first column chunk
    w.i64(6, total);
    w.end();
    if !kv.is_empty() {
        w.list(5, T_STRUCT, kv.len());
        for (k, v) in kv {
            w.elem_begin();
            w.binary(1, k.as_bytes());
            w.binary(2, v.as_bytes());
            w.end();
        }
    }
    w.binary(6, b"runi-delta version 0.1.0");
    // column_orders: TypeDefinedOrder for every leaf (min_value/max_value).
    w.list(7, T_STRUCT, leaves.len());
    for _ in leaves {
        w.elem_begin();
        w.begin(1);
        w.end();
        w.end();
    }
    let footer = w.finish();
    out.extend_from_slice(&footer);
    out.extend_from_slice(&(footer.len() as u32).to_le_bytes());
    out.extend_from_slice(MAGIC);
    Ok(out)
}

/// A parsed file: its schema, row count and every leaf (row groups and pages
/// concatenated), in schema order.
#[derive(Debug, Clone)]
pub(crate) struct File {
    pub(crate) schema: Vec<SchemaElement>,
    pub(crate) num_rows: usize,
    pub(crate) leaves: Vec<Leaf>,
}

fn parse_logical(e: &TStruct) -> Logical {
    if let Some(lt) = e.opt_struct(10) {
        if lt.get(1).is_some() {
            return Logical::String;
        }
        if let Some(ts) = lt.opt_struct(8) {
            let utc = matches!(ts.get(1), Some(TValue::Bool(true)));
            let micros = ts.opt_struct(2).is_some_and(|u| u.get(2).is_some());
            if utc && micros {
                return Logical::TimestampMicrosUtc;
            }
        }
        if lt.get(2).is_some() {
            return Logical::Map;
        }
        if lt.get(3).is_some() {
            return Logical::List;
        }
    }
    match e.opt_i32(6) {
        Some(0) => Logical::String,
        Some(10) => Logical::TimestampMicrosUtc,
        Some(1) => Logical::Map,
        Some(3) => Logical::List,
        _ => Logical::None,
    }
}

fn parse_schema(list: &[TValue]) -> Result<Vec<SchemaElement>, Error> {
    let mut out = Vec::with_capacity(list.len());
    for (i, v) in list.iter().enumerate() {
        let TValue::Struct(e) = v else {
            return Err(fmt_err("schema element is not a struct".into()));
        };
        let name = String::from_utf8(e.binary(4).unwrap_or_default().to_vec())
            .map_err(|_| fmt_err("schema name not UTF-8".into()))?;
        let num_children = usize::try_from(e.opt_i32(5).unwrap_or(0))
            .map_err(|_| fmt_err("negative num_children".into()))?;
        let physical = match e.opt_i32(1) {
            Some(t) if num_children == 0 => Some(Physical::from_i32(t)?),
            _ => None,
        };
        let repetition = match e.opt_i32(3) {
            None => None,
            Some(0) => Some(Repetition::Required),
            Some(1) => Some(Repetition::Optional),
            Some(2) => Some(Repetition::Repeated),
            Some(r) => return Err(fmt_err(format!("bad repetition {r}"))),
        };
        if i > 0 && repetition.is_none() {
            return Err(fmt_err("non-root element without repetition".into()));
        }
        if i > 0 && num_children == 0 && physical.is_none() {
            return Err(fmt_err("leaf without a physical type".into()));
        }
        out.push(SchemaElement {
            name,
            physical,
            repetition,
            num_children,
            logical: parse_logical(e),
        });
    }
    Ok(out)
}

/// Max repetition and definition level of each leaf, depth first.
pub(crate) fn leaf_levels(schema: &[SchemaElement]) -> Vec<(u8, u8)> {
    fn walk(schema: &[SchemaElement], i: &mut usize, rep: u8, def: u8, out: &mut Vec<(u8, u8)>) {
        let Some(e) = schema.get(*i) else { return };
        *i += 1;
        let (r, d) = match e.repetition {
            Some(Repetition::Repeated) => (rep + 1, def + 1),
            Some(Repetition::Optional) => (rep, def + 1),
            _ => (rep, def),
        };
        if e.num_children == 0 {
            out.push((r, d));
        } else {
            for _ in 0..e.num_children {
                walk(schema, i, r, d, out);
            }
        }
    }
    let mut out = Vec::new();
    let mut i = 1;
    let n = schema.first().map_or(0, |r| r.num_children);
    for _ in 0..n {
        walk(schema, &mut i, 0, 0, &mut out);
    }
    out
}

fn plain_width(p: Physical) -> Option<usize> {
    match p {
        Physical::Int32 => Some(4),
        Physical::Int64 | Physical::Double => Some(8),
        Physical::Boolean | Physical::ByteArray => None,
    }
}

/// Byte length of `n` PLAIN values at the start of `buf`.
fn plain_len(p: Physical, buf: &[u8], n: usize) -> Result<usize, Error> {
    let short = || fmt_err("value data truncated".into());
    match p {
        Physical::Boolean => Ok(n.div_ceil(8)),
        Physical::ByteArray => {
            let mut pos = 0usize;
            for _ in 0..n {
                let l = buf.get(pos..pos + 4).ok_or_else(short)?;
                let l = u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize;
                pos = pos.checked_add(4 + l).ok_or_else(short)?;
            }
            Ok(pos)
        }
        _ => n.checked_mul(plain_width(p).unwrap_or(8)).ok_or_else(short),
    }
}

/// Parses a whole Parquet file.
pub(crate) fn read_file(bytes: &[u8]) -> Result<File, Error> {
    let n = bytes.len();
    if n < 12 || &bytes[..4] != MAGIC || &bytes[n - 4..] != MAGIC {
        return Err(fmt_err("missing PAR1 magic".into()));
    }
    let flen =
        u32::from_le_bytes([bytes[n - 8], bytes[n - 7], bytes[n - 6], bytes[n - 5]]) as usize;
    if flen > n - 12 {
        return Err(fmt_err("footer length out of range".into()));
    }
    let footer = &bytes[n - 8 - flen..n - 8];
    let meta = thrift::Reader::new(footer).read_struct()?;
    let schema = parse_schema(meta.list(2)?)?;
    let num_rows =
        usize::try_from(meta.i64(3)?).map_err(|_| fmt_err("negative num_rows".into()))?;
    let levels = leaf_levels(&schema);
    let leaf_elems: Vec<&SchemaElement> = schema
        .iter()
        .skip(1)
        .filter(|e| e.num_children == 0)
        .collect();
    let mut leaves: Vec<Leaf> = levels
        .iter()
        .map(|&(r, d)| Leaf {
            max_rep: r,
            max_def: d,
            ..Leaf::default()
        })
        .collect();
    let data_end = n - 8 - flen;
    for rg in meta.list(4)? {
        let TValue::Struct(rg) = rg else {
            return Err(fmt_err("row group is not a struct".into()));
        };
        let cols = rg.list(1)?;
        if cols.len() != leaves.len() {
            return Err(fmt_err("row group column count mismatch".into()));
        }
        for (ci, c) in cols.iter().enumerate() {
            let TValue::Struct(c) = c else {
                return Err(fmt_err("column chunk is not a struct".into()));
            };
            if c.binary(1).is_some() {
                return Err(fmt_err("external column chunks are not supported".into()));
            }
            let md = c
                .opt_struct(3)
                .ok_or_else(|| fmt_err("column chunk without metadata".into()))?;
            if md.i32(4)? != 0 {
                return Err(Error::Unsupported("compressed Parquet column chunk".into()));
            }
            let physical = leaf_elems[ci]
                .physical
                .ok_or_else(|| fmt_err("leaf type".into()))?;
            let chunk_values =
                usize::try_from(md.i64(5)?).map_err(|_| fmt_err("num_values".into()))?;
            let mut pos = usize::try_from(md.opt_i64(11).filter(|&d| d > 0).unwrap_or(md.i64(9)?))
                .map_err(|_| fmt_err("page offset".into()))?;
            let leaf = &mut leaves[ci];
            let mut seen = 0usize;
            while seen < chunk_values {
                if pos >= data_end {
                    return Err(fmt_err("page offset past data".into()));
                }
                let mut r = thrift::Reader::new(&bytes[pos..data_end]);
                let ph = r.read_struct()?;
                pos += r.position();
                let size = usize::try_from(ph.i32(3)?).map_err(|_| fmt_err("page size".into()))?;
                let page = bytes
                    .get(pos..pos + size)
                    .filter(|_| pos + size <= data_end)
                    .ok_or_else(|| fmt_err("page past data".into()))?;
                pos += size;
                match ph.i32(1)? {
                    0 => {}
                    2 => return Err(Error::Unsupported("dictionary page".into())),
                    3 => return Err(Error::Unsupported("data page v2".into())),
                    _ => continue, // index pages carry no values
                }
                let dh = ph
                    .opt_struct(5)
                    .ok_or_else(|| fmt_err("data page without header".into()))?;
                let pv = usize::try_from(dh.i32(1)?).map_err(|_| fmt_err("page values".into()))?;
                if dh.i32(2)? != 0 {
                    return Err(Error::Unsupported("non-PLAIN value encoding".into()));
                }
                let mut p = 0usize;
                let mut block = |max: u8, dst: &mut Vec<u8>| -> Result<(), Error> {
                    let l = page.get(p..p + 4).ok_or_else(|| fmt_err("levels".into()))?;
                    let l = u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize;
                    let data = page
                        .get(p + 4..p + 4 + l)
                        .ok_or_else(|| fmt_err("levels".into()))?;
                    let (lv, _) = rle_decode(data, bit_width(max), pv)?;
                    if lv.iter().any(|&x| x > max) {
                        return Err(fmt_err("level above maximum".into()));
                    }
                    dst.extend_from_slice(&lv);
                    p += 4 + l;
                    Ok(())
                };
                let def_start = leaf.def.len();
                if leaf.max_rep > 0 {
                    block(leaf.max_rep, &mut leaf.rep)?;
                }
                if leaf.max_def > 0 {
                    block(leaf.max_def, &mut leaf.def)?;
                }
                let defined = if leaf.max_def > 0 {
                    leaf.def[def_start..]
                        .iter()
                        .filter(|&&d| d == leaf.max_def)
                        .count()
                } else {
                    pv
                };
                let vals = &page[p..];
                let vlen = plain_len(physical, vals, defined)?;
                let vals = vals.get(..vlen).ok_or_else(|| fmt_err("values".into()))?;
                if physical == Physical::Boolean && !leaf.num_defined.is_multiple_of(8) {
                    // Re-pack booleans so `plain` stays one contiguous bit run.
                    let base = leaf.num_defined;
                    let need = (base + defined).div_ceil(8);
                    leaf.plain.resize(need, 0);
                    for k in 0..defined {
                        if vals[k / 8] >> (k % 8) & 1 == 1 {
                            let j = base + k;
                            leaf.plain[j / 8] |= 1 << (j % 8);
                        }
                    }
                } else {
                    leaf.plain.extend_from_slice(vals);
                    if physical == Physical::Boolean {
                        let total = leaf.num_defined + defined;
                        if !total.is_multiple_of(8)
                            && let Some(last) = leaf.plain.last_mut()
                        {
                            *last &= (1u8 << (total % 8)) - 1;
                        }
                    }
                }
                leaf.num_defined += defined;
                leaf.num_values += pv;
                seen += pv;
            }
        }
    }
    Ok(File {
        schema,
        num_rows,
        leaves,
    })
}

/// Iterates PLAIN byte-array values.
pub(crate) fn byte_arrays(buf: &[u8]) -> impl Iterator<Item = Result<&[u8], Error>> {
    let mut pos = 0usize;
    std::iter::from_fn(move || {
        if pos >= buf.len() {
            return None;
        }
        let r = (|| {
            let l = buf
                .get(pos..pos + 4)
                .ok_or_else(|| fmt_err("byte array".into()))?;
            let l = u32::from_le_bytes([l[0], l[1], l[2], l[3]]) as usize;
            let v = buf
                .get(pos + 4..pos + 4 + l)
                .ok_or_else(|| fmt_err("byte array".into()))?;
            pos += 4 + l;
            Ok(v)
        })();
        if r.is_err() {
            pos = buf.len();
        }
        Some(r)
    })
}

pub(crate) fn push_byte_array(out: &mut Vec<u8>, v: &[u8]) {
    out.extend_from_slice(&(v.len() as u32).to_le_bytes());
    out.extend_from_slice(v);
}

#[cfg(test)]
mod tests {
    use super::*;

    // RLE/bit-packing hybrid, per Encodings.md: "<run-header> := varint;
    // bit-packed: (number of groups of 8 << 1) | 1; rle: (run length << 1)".
    #[test]
    fn rle_run_bytes() {
        let mut out = Vec::new();
        rle_encode(&[1; 10], 1, &mut out);
        assert_eq!(out, [10 << 1, 1]);
        let (v, used) = rle_decode(&out, 1, 10).unwrap();
        assert_eq!(v, [1; 10]);
        assert_eq!(used, 2);
    }

    #[test]
    fn bit_packed_bytes_lsb_first() {
        // The spec's example: values 0..7 at bit width 3 pack to
        // 10001000 11000110 11111010 (0x88 0xC6 0xFA).
        let mut out = Vec::new();
        rle_encode(&[0, 1, 2, 3, 4, 5, 6, 7], 3, &mut out);
        assert_eq!(out, [0x03, 0x88, 0xC6, 0xFA]);
        let (v, _) = rle_decode(&out, 3, 8).unwrap();
        assert_eq!(v, [0, 1, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn hybrid_mixed_round_trip() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        for width in [1u8, 2, 3] {
            for len in [0usize, 1, 7, 8, 9, 63, 64, 100, 1000] {
                let mut v = Vec::with_capacity(len);
                for i in 0..len {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    // Long runs mixed with noise.
                    let x = if (i / 37) % 2 == 0 {
                        1
                    } else {
                        (seed % 4) as u8
                    };
                    v.push(x & ((1 << width) - 1));
                }
                let mut out = Vec::new();
                rle_encode(&v, width, &mut out);
                let (back, used) = rle_decode(&out, width, len).unwrap();
                assert_eq!(back, v, "width {width} len {len}");
                assert_eq!(used, out.len());
            }
        }
    }

    #[test]
    fn bit_width_values() {
        assert_eq!(bit_width(0), 0);
        assert_eq!(bit_width(1), 1);
        assert_eq!(bit_width(2), 2);
        assert_eq!(bit_width(3), 2);
        assert_eq!(bit_width(4), 3);
    }

    fn one_int64_file(values: &[Option<i64>]) -> Vec<u8> {
        let schema = vec![
            SchemaElement::root(1),
            SchemaElement::leaf("a", Physical::Int64, Repetition::Optional, Logical::None),
        ];
        let mut leaf = Leaf {
            num_values: values.len(),
            max_def: 1,
            ..Leaf::default()
        };
        for v in values {
            leaf.def.push(u8::from(v.is_some()));
            if let Some(x) = v {
                leaf.plain.extend_from_slice(&x.to_le_bytes());
                leaf.num_defined += 1;
            }
        }
        write_file(&schema, &[leaf], values.len(), &[]).unwrap()
    }

    // The file layout of the Parquet spec, byte by byte.
    #[test]
    fn file_layout_matches_spec() {
        let f = one_int64_file(&[Some(7), None]);
        assert_eq!(&f[..4], b"PAR1");
        assert_eq!(&f[f.len() - 4..], b"PAR1");
        let flen = u32::from_le_bytes(f[f.len() - 8..f.len() - 4].try_into().unwrap()) as usize;
        // The page header begins right after the leading magic:
        // field 1 (type) i32 = DATA_PAGE (0) -> 0x15 0x00.
        assert_eq!(&f[4..6], &[0x15, 0x00]);
        let mut r = thrift::Reader::new(&f[4..]);
        let ph = r.read_struct().unwrap();
        let body_len = ph.i32(3).unwrap() as usize;
        assert_eq!(
            ph.i32(2).unwrap() as usize,
            body_len,
            "uncompressed == compressed"
        );
        let dh = ph.opt_struct(5).unwrap();
        assert_eq!(dh.i32(1).unwrap(), 2); // num_values incl. the null
        assert_eq!(dh.i32(2).unwrap(), 0); // PLAIN
        assert_eq!(dh.i32(3).unwrap(), 3); // RLE def levels
        let body = &f[4 + r.position()..4 + r.position() + body_len];
        // def levels: 4-byte length, then one bit-packed group: header 0x03,
        // bits 0b01 (row 0 defined, row 1 null).
        assert_eq!(&body[..6], &[2, 0, 0, 0, 0x03, 0x01]);
        // Then the single PLAIN int64.
        assert_eq!(&body[6..], &7i64.to_le_bytes());
        // Footer: FileMetaData version 1 first.
        let footer = &f[f.len() - 8 - flen..f.len() - 8];
        assert_eq!(&footer[..2], &[0x15, 0x02]);
        let meta = thrift::Reader::new(footer).read_struct().unwrap();
        assert_eq!(meta.i64(3).unwrap(), 2);
        let schema = meta.list(2).unwrap();
        assert_eq!(schema.len(), 2);
        let TValue::Struct(leaf) = &schema[1] else {
            panic!()
        };
        assert_eq!(leaf.i32(1).unwrap(), 2); // INT64
        assert_eq!(leaf.i32(3).unwrap(), 1); // OPTIONAL
        assert_eq!(leaf.binary(4).unwrap(), b"a");
        let TValue::Struct(rg) = &meta.list(4).unwrap()[0] else {
            panic!()
        };
        let TValue::Struct(cc) = &rg.list(1).unwrap()[0] else {
            panic!()
        };
        let md = cc.opt_struct(3).unwrap();
        assert_eq!(md.i32(4).unwrap(), 0); // UNCOMPRESSED
        assert_eq!(md.i64(9).unwrap(), 4); // data page right after magic
        assert_eq!(md.list(3).unwrap(), &[TValue::Binary(b"a".to_vec())][..]);
    }

    #[test]
    fn read_back_and_rejections() {
        let f = one_int64_file(&[Some(1), None, Some(-3)]);
        let file = read_file(&f).unwrap();
        assert_eq!(file.num_rows, 3);
        assert_eq!(file.leaves[0].def, [1, 0, 1]);
        assert_eq!(file.leaves[0].num_defined, 2);
        let mut bad = f.clone();
        bad[0] = b'X';
        assert!(read_file(&bad).is_err());
        assert!(read_file(&f[..f.len() - 1]).is_err());
        assert!(read_file(b"PAR1PAR1").is_err());
        // A huge footer length is refused, not trusted.
        let mut bad = f.clone();
        let n = bad.len();
        bad[n - 8..n - 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_file(&bad).is_err());
    }
}
