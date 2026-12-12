// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The Thrift compact protocol, as far as Parquet's footer and page headers
//! need it.
//!
//! Writing is a small builder that tracks the field-id delta per struct.
//! Reading parses any compact-encoded struct into a [`TValue`] tree, so
//! fields this crate does not know (written by other Parquet writers) are
//! skipped for free. Depth and lengths are bounded by the input.

use crate::Error;

// Compact type ids.
pub(crate) const T_BOOL_TRUE: u8 = 1;
pub(crate) const T_BOOL_FALSE: u8 = 2;
pub(crate) const T_BYTE: u8 = 3;
pub(crate) const T_I16: u8 = 4;
pub(crate) const T_I32: u8 = 5;
pub(crate) const T_I64: u8 = 6;
pub(crate) const T_DOUBLE: u8 = 7;
pub(crate) const T_BINARY: u8 = 8;
pub(crate) const T_LIST: u8 = 9;
pub(crate) const T_SET: u8 = 10;
pub(crate) const T_MAP: u8 = 11;
pub(crate) const T_STRUCT: u8 = 12;

const MAX_DEPTH: usize = 32;

fn zigzag32(v: i32) -> u32 {
    ((v << 1) ^ (v >> 31)) as u32
}

fn zigzag64(v: i64) -> u64 {
    ((v << 1) ^ (v >> 63)) as u64
}

pub(crate) fn write_uvarint(buf: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        buf.push((v as u8) | 0x80);
        v >>= 7;
    }
    buf.push(v as u8);
}

/// Builds one compact-encoded struct (and any nested ones).
pub(crate) struct Writer {
    pub(crate) buf: Vec<u8>,
    last: Vec<i16>,
    cur: i16,
}

impl Writer {
    pub(crate) fn new() -> Self {
        Writer {
            buf: Vec::with_capacity(256),
            last: Vec::new(),
            cur: 0,
        }
    }

    fn header(&mut self, id: i16, ty: u8) {
        let delta = id - self.cur;
        if delta > 0 && delta <= 15 {
            self.buf.push(((delta as u8) << 4) | ty);
        } else {
            self.buf.push(ty);
            write_uvarint(&mut self.buf, u64::from(zigzag32(i32::from(id))));
        }
        self.cur = id;
    }

    pub(crate) fn i32(&mut self, id: i16, v: i32) {
        self.header(id, T_I32);
        write_uvarint(&mut self.buf, u64::from(zigzag32(v)));
    }

    pub(crate) fn i64(&mut self, id: i16, v: i64) {
        self.header(id, T_I64);
        write_uvarint(&mut self.buf, zigzag64(v));
    }

    pub(crate) fn bool(&mut self, id: i16, v: bool) {
        self.header(id, if v { T_BOOL_TRUE } else { T_BOOL_FALSE });
    }

    pub(crate) fn binary(&mut self, id: i16, v: &[u8]) {
        self.header(id, T_BINARY);
        write_uvarint(&mut self.buf, v.len() as u64);
        self.buf.extend_from_slice(v);
    }

    /// Opens a struct-typed field; close it with [`Writer::end`].
    pub(crate) fn begin(&mut self, id: i16) {
        self.header(id, T_STRUCT);
        self.push_scope();
    }

    fn push_scope(&mut self) {
        self.last.push(self.cur);
        self.cur = 0;
    }

    /// Writes the stop byte of the current struct and returns to its parent.
    pub(crate) fn end(&mut self) {
        self.buf.push(0);
        self.cur = self.last.pop().unwrap_or(0);
    }

    /// Opens a list-typed field of `len` elements of compact type `elem`.
    pub(crate) fn list(&mut self, id: i16, elem: u8, len: usize) {
        self.header(id, T_LIST);
        if len < 15 {
            self.buf.push(((len as u8) << 4) | elem);
        } else {
            self.buf.push(0xF0 | elem);
            write_uvarint(&mut self.buf, len as u64);
        }
    }

    /// A list element of type i32.
    pub(crate) fn elem_i32(&mut self, v: i32) {
        write_uvarint(&mut self.buf, u64::from(zigzag32(v)));
    }

    /// A list element of type binary.
    pub(crate) fn elem_binary(&mut self, v: &[u8]) {
        write_uvarint(&mut self.buf, v.len() as u64);
        self.buf.extend_from_slice(v);
    }

    /// Opens a struct list element; close it with [`Writer::end`].
    pub(crate) fn elem_begin(&mut self) {
        self.push_scope();
    }

    /// Ends the outermost struct.
    pub(crate) fn finish(mut self) -> Vec<u8> {
        self.buf.push(0);
        self.buf
    }
}

/// A parsed compact value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TValue {
    Bool(bool),
    I8(i8),
    I16(i16),
    I32(i32),
    I64(i64),
    Double(f64),
    Binary(Vec<u8>),
    List(Vec<TValue>),
    Map(Vec<(TValue, TValue)>),
    Struct(TStruct),
}

/// A parsed struct: its fields in wire order.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct TStruct {
    pub(crate) fields: Vec<(i16, TValue)>,
}

fn bad(what: &str) -> Error {
    Error::Format(format!("thrift: {what}"))
}

impl TStruct {
    pub(crate) fn get(&self, id: i16) -> Option<&TValue> {
        self.fields.iter().find(|(f, _)| *f == id).map(|(_, v)| v)
    }

    pub(crate) fn i32(&self, id: i16) -> Result<i32, Error> {
        match self.get(id) {
            Some(TValue::I32(v)) => Ok(*v),
            _ => Err(bad(&format!("missing i32 field {id}"))),
        }
    }

    pub(crate) fn opt_i32(&self, id: i16) -> Option<i32> {
        match self.get(id) {
            Some(TValue::I32(v)) => Some(*v),
            _ => None,
        }
    }

    pub(crate) fn i64(&self, id: i16) -> Result<i64, Error> {
        match self.get(id) {
            Some(TValue::I64(v)) => Ok(*v),
            _ => Err(bad(&format!("missing i64 field {id}"))),
        }
    }

    pub(crate) fn opt_i64(&self, id: i16) -> Option<i64> {
        match self.get(id) {
            Some(TValue::I64(v)) => Some(*v),
            _ => None,
        }
    }

    pub(crate) fn binary(&self, id: i16) -> Option<&[u8]> {
        match self.get(id) {
            Some(TValue::Binary(v)) => Some(v),
            _ => None,
        }
    }

    pub(crate) fn opt_struct(&self, id: i16) -> Option<&TStruct> {
        match self.get(id) {
            Some(TValue::Struct(s)) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn list(&self, id: i16) -> Result<&[TValue], Error> {
        match self.get(id) {
            Some(TValue::List(v)) => Ok(v),
            _ => Err(bad(&format!("missing list field {id}"))),
        }
    }
}

/// Reads compact values from a byte slice.
pub(crate) struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Reader { buf, pos: 0 }
    }

    /// Bytes consumed so far.
    pub(crate) fn position(&self) -> usize {
        self.pos
    }

    fn byte(&mut self) -> Result<u8, Error> {
        let b = *self.buf.get(self.pos).ok_or_else(|| bad("truncated"))?;
        self.pos += 1;
        Ok(b)
    }

    fn uvarint(&mut self) -> Result<u64, Error> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= u64::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(bad("varint overflow"))
    }

    fn i64v(&mut self) -> Result<i64, Error> {
        let u = self.uvarint()?;
        Ok(((u >> 1) as i64) ^ -((u & 1) as i64))
    }

    fn i32v(&mut self) -> Result<i32, Error> {
        let v = self.i64v()?;
        i32::try_from(v).map_err(|_| bad("i32 out of range"))
    }

    fn len(&mut self) -> Result<usize, Error> {
        let n = self.uvarint()?;
        let n = usize::try_from(n).map_err(|_| bad("length overflow"))?;
        if n > self.buf.len() - self.pos {
            return Err(bad("length past end"));
        }
        Ok(n)
    }

    /// Parses one struct starting at the current position.
    pub(crate) fn read_struct(&mut self) -> Result<TStruct, Error> {
        self.structure(0)
    }

    fn structure(&mut self, depth: usize) -> Result<TStruct, Error> {
        if depth > MAX_DEPTH {
            return Err(bad("nesting too deep"));
        }
        let mut out = TStruct::default();
        let mut last: i16 = 0;
        loop {
            let h = self.byte()?;
            if h == 0 {
                return Ok(out);
            }
            let ty = h & 0x0F;
            let delta = h >> 4;
            let id = if delta == 0 {
                i16::try_from(self.i32v()?).map_err(|_| bad("field id"))?
            } else {
                last.checked_add(i16::from(delta))
                    .ok_or_else(|| bad("field id"))?
            };
            last = id;
            let v = match ty {
                T_BOOL_TRUE => TValue::Bool(true),
                T_BOOL_FALSE => TValue::Bool(false),
                _ => self.value(ty, depth + 1)?,
            };
            out.fields.push((id, v));
        }
    }

    fn value(&mut self, ty: u8, depth: usize) -> Result<TValue, Error> {
        if depth > MAX_DEPTH {
            return Err(bad("nesting too deep"));
        }
        Ok(match ty {
            T_BOOL_TRUE | T_BOOL_FALSE => TValue::Bool(self.byte()? == T_BOOL_TRUE),
            T_BYTE => TValue::I8(self.byte()? as i8),
            T_I16 => TValue::I16(i16::try_from(self.i32v()?).map_err(|_| bad("i16 range"))?),
            T_I32 => TValue::I32(self.i32v()?),
            T_I64 => TValue::I64(self.i64v()?),
            T_DOUBLE => {
                let end = self.pos + 8;
                let b = self
                    .buf
                    .get(self.pos..end)
                    .ok_or_else(|| bad("truncated"))?;
                self.pos = end;
                let mut a = [0u8; 8];
                a.copy_from_slice(b);
                TValue::Double(f64::from_le_bytes(a))
            }
            T_BINARY => {
                let n = self.len()?;
                let v = self.buf[self.pos..self.pos + n].to_vec();
                self.pos += n;
                TValue::Binary(v)
            }
            T_LIST | T_SET => {
                let h = self.byte()?;
                let elem = h & 0x0F;
                let mut n = usize::from(h >> 4);
                if n == 15 {
                    n = self.len()?;
                }
                if n > self.buf.len() - self.pos {
                    return Err(bad("list past end"));
                }
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    items.push(self.value(elem, depth + 1)?);
                }
                TValue::List(items)
            }
            T_MAP => {
                let n = self.len()?;
                let mut items = Vec::with_capacity(n);
                if n > 0 {
                    let kv = self.byte()?;
                    for _ in 0..n {
                        let k = self.value(kv >> 4, depth + 1)?;
                        let v = self.value(kv & 0x0F, depth + 1)?;
                        items.push((k, v));
                    }
                }
                TValue::Map(items)
            }
            T_STRUCT => TValue::Struct(self.structure(depth + 1)?),
            _ => return Err(bad(&format!("unknown type {ty}"))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Byte-level checks against the compact protocol specification
    // (thrift/doc/specs/thrift-compact-protocol.md).
    #[test]
    fn field_header_short_form_and_zigzag() {
        let mut w = Writer::new();
        w.i32(1, 1); // delta 1, type i32 (5) -> 0x15; zigzag(1) = 2
        w.i64(3, -1); // delta 2, type i64 (6) -> 0x26; zigzag(-1) = 1
        w.binary(4, b"ab"); // delta 1, binary (8) -> 0x18, len 2
        let b = w.finish();
        assert_eq!(b, [0x15, 0x02, 0x26, 0x01, 0x18, 0x02, b'a', b'b', 0x00]);
    }

    #[test]
    fn field_header_long_form_and_bools() {
        let mut w = Writer::new();
        w.bool(1, true); // 0x11
        w.bool(20, false); // delta 19 > 15: type byte 0x02 then zigzag(20)=40
        let b = w.finish();
        assert_eq!(b, [0x11, 0x02, 40, 0x00]);
    }

    #[test]
    fn nested_struct_resets_delta_and_list_header() {
        let mut w = Writer::new();
        w.begin(2); // 0x2C
        w.i32(1, 0); // 0x15 0x00 (delta from 0 inside the nested struct)
        w.end(); // 0x00
        w.list(3, T_I32, 2); // delta 1 -> 0x19; list header 0x25
        w.elem_i32(0);
        w.elem_i32(3);
        let b = w.finish();
        assert_eq!(b, [0x2C, 0x15, 0x00, 0x00, 0x19, 0x25, 0x00, 0x06, 0x00]);
        let s = Reader::new(&b).read_struct().unwrap();
        assert_eq!(s.opt_struct(2).unwrap().i32(1).unwrap(), 0);
        assert_eq!(s.list(3).unwrap(), &[TValue::I32(0), TValue::I32(3)][..]);
    }

    #[test]
    fn long_list_header() {
        let mut w = Writer::new();
        w.list(1, T_BINARY, 20);
        for _ in 0..20 {
            w.elem_binary(b"x");
        }
        let b = w.finish();
        assert_eq!(&b[..3], &[0x19, 0xF8, 20]);
        let s = Reader::new(&b).read_struct().unwrap();
        assert_eq!(s.list(1).unwrap().len(), 20);
    }

    #[test]
    fn round_trip_large_values() {
        let mut w = Writer::new();
        w.i64(1, i64::MIN);
        w.i64(2, i64::MAX);
        w.i32(300, i32::MIN);
        let b = w.finish();
        let s = Reader::new(&b).read_struct().unwrap();
        assert_eq!(s.i64(1).unwrap(), i64::MIN);
        assert_eq!(s.i64(2).unwrap(), i64::MAX);
        assert_eq!(s.i32(300).unwrap(), i32::MIN);
    }

    #[test]
    fn truncated_and_hostile_inputs_fail() {
        assert!(Reader::new(&[0x15]).read_struct().is_err());
        // A binary claiming more bytes than remain.
        assert!(Reader::new(&[0x18, 0x7F, 0x00]).read_struct().is_err());
        // Unknown type nibble.
        assert!(Reader::new(&[0x1E, 0x00]).read_struct().is_err());
        // Deep nesting.
        let deep = vec![0x1C; 100];
        assert!(Reader::new(&deep).read_struct().is_err());
    }
}
