// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The reader. Tables live in an arena and refer to each other by index, so
//! the parser can hold the root and the current table at once without the
//! aliasing a tree of pointers would need.

use crate::datetime::{Date, DateTime, OffsetDateTime, Time, days_in};
use crate::error::{Error, Result, position};
use crate::value::{Table, Value};
use std::collections::HashMap;

/// How a table came to exist, which decides whether a later header or dotted
/// key may define it or add to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TKind {
    /// Created as the parent of a `[header]`; a later `[header]` may define it.
    Implicit,
    /// Defined by its own `[header]` or `[[header]]`.
    Header,
    /// Created by a dotted key; more dotted keys may add to it.
    Dotted,
    /// An inline table, or a table inside one: closed once written.
    Inline,
}

#[derive(Debug)]
enum Raw {
    Scalar(Value),
    Table(usize),
    /// A static array, written `[ ... ]`.
    Array(Vec<Raw>),
    /// An array of tables, written `[[ ... ]]`.
    Tables(Vec<usize>),
}

impl Raw {
    fn shape(&self) -> &'static str {
        match self {
            Raw::Scalar(v) => v.type_name(),
            Raw::Table(_) => "a table",
            Raw::Array(_) => "an array",
            Raw::Tables(_) => "an array of tables",
        }
    }
}

#[derive(Debug)]
struct Entry {
    key: String,
    pos: usize,
    raw: Raw,
}

#[derive(Debug)]
struct RawTable {
    pos: usize,
    kind: TKind,
    entries: Vec<Entry>,
    index: Option<HashMap<String, usize>>,
}

const INDEX_AT: usize = 12;

impl RawTable {
    fn new(pos: usize, kind: TKind) -> Self {
        RawTable {
            pos,
            kind,
            entries: Vec::new(),
            index: None,
        }
    }
    fn lookup(&self, k: &str) -> Option<usize> {
        match &self.index {
            Some(m) => m.get(k).copied(),
            None => self.entries.iter().position(|e| e.key == k),
        }
    }
    fn add(&mut self, key: String, pos: usize, raw: Raw) {
        self.entries.push(Entry {
            key: key.clone(),
            pos,
            raw,
        });
        let n = self.entries.len();
        if n == INDEX_AT {
            let mut m = HashMap::with_capacity(2 * INDEX_AT);
            for (i, e) in self.entries.iter().enumerate() {
                m.insert(e.key.clone(), i);
            }
            self.index = Some(m);
        } else if n > INDEX_AT
            && let Some(m) = &mut self.index
        {
            m.insert(key, n - 1);
        }
    }
}

pub(crate) struct Parser<'a> {
    data: &'a [u8],
    i: usize,
    arena: Vec<RawTable>,
    root: usize,
    cur: usize,
}

fn is_bare(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'-'
}
fn is_token_char(c: u8) -> bool {
    is_bare(c) || c == b'+' || c == b'.' || c == b':'
}
fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}
fn is_control(c: u8) -> bool {
    (c < 0x20 && c != b'\t') || c == 0x7f
}

/// Reads a document into its root table.
pub(crate) fn parse(data: &[u8]) -> Result<Table> {
    if let Some(off) = invalid_utf8(data) {
        let (l, c) = position(data, off);
        return Err(Error::new("the document is not valid UTF-8", l, c));
    }
    let mut p = Parser {
        data,
        i: 0,
        arena: vec![RawTable::new(0, TKind::Header)],
        root: 0,
        cur: 0,
    };
    // A byte order mark is not part of the document.
    if p.data.starts_with(&[0xEF, 0xBB, 0xBF]) {
        p.i = 3;
    }
    loop {
        p.skip_blank()?;
        if p.eof() {
            break;
        }
        if p.data[p.i] == b'[' {
            p.header()?;
        } else {
            let cur = p.cur;
            p.keyval(cur)?;
        }
        p.end_line()?;
    }
    Ok(p.freeze(p.root))
}

/// The offset of the first byte that is not valid UTF-8, if any.
fn invalid_utf8(data: &[u8]) -> Option<usize> {
    match std::str::from_utf8(data) {
        Ok(_) => None,
        Err(e) => Some(e.valid_up_to()),
    }
}

impl<'a> Parser<'a> {
    fn eof(&self) -> bool {
        self.i >= self.data.len()
    }

    fn err<T>(&self, off: usize, msg: impl Into<String>) -> Result<T> {
        let (l, c) = position(self.data, off);
        Err(Error::new(msg, l, c))
    }

    fn where_at(&self, off: usize) -> String {
        let (l, c) = position(self.data, off);
        format!("line {l}:{c}")
    }

    /// A short description of what is at `off`, for a message.
    fn describe(&self, off: usize) -> String {
        if off >= self.data.len() {
            return "the end of the document".into();
        }
        let c = self.data[off];
        match c {
            b'\n' => "the end of the line".into(),
            b'\r' if off + 1 < self.data.len() && self.data[off + 1] == b'\n' => {
                "the end of the line".into()
            }
            _ if is_control(c) => format!("the control character {c:#04x}"),
            _ => {
                let s = &self.data[off..];
                let n = s.len().min(16);
                let text = String::from_utf8_lossy(&s[..n]);
                let word: String = text
                    .chars()
                    .take_while(|ch| !ch.is_whitespace())
                    .take(12)
                    .collect();
                if word.is_empty() {
                    "whitespace".into()
                } else {
                    format!("{word:?}")
                }
            }
        }
    }

    fn skip_ws(&mut self) {
        while !self.eof() && (self.data[self.i] == b' ' || self.data[self.i] == b'\t') {
            self.i += 1;
        }
    }

    /// Consumes a comment, refusing a control character inside it.
    fn comment(&mut self) -> Result<()> {
        self.i += 1; // '#'
        while !self.eof() && self.data[self.i] != b'\n' {
            let c = self.data[self.i];
            if c == b'\r' && self.i + 1 < self.data.len() && self.data[self.i + 1] == b'\n' {
                break;
            }
            if is_control(c) {
                return self.err(
                    self.i,
                    format!("a comment cannot hold the control character {c:#04x}"),
                );
            }
            self.i += 1;
        }
        Ok(())
    }

    /// Consumes one newline.
    fn newline(&mut self) -> Result<()> {
        if self.eof() {
            return Ok(());
        }
        if self.data[self.i] == b'\n' {
            self.i += 1;
            return Ok(());
        }
        if self.data[self.i] == b'\r' {
            if self.i + 1 < self.data.len() && self.data[self.i + 1] == b'\n' {
                self.i += 2;
                return Ok(());
            }
            return self.err(self.i, "a carriage return must be followed by a newline");
        }
        let d = self.describe(self.i);
        self.err(self.i, format!("expected the end of the line, found {d}"))
    }

    /// After a key/value or a header: optional space, optional comment, then
    /// the end of the line.
    fn end_line(&mut self) -> Result<()> {
        self.skip_ws();
        if self.eof() {
            return Ok(());
        }
        if self.data[self.i] == b'#' {
            self.comment()?;
        }
        self.newline()
    }

    /// Skips blank lines and comments, leaving the cursor on content.
    fn skip_blank(&mut self) -> Result<()> {
        loop {
            self.skip_ws();
            if self.eof() {
                return Ok(());
            }
            match self.data[self.i] {
                b'\n' => self.i += 1,
                b'\r' => self.newline()?,
                b'#' => {
                    self.comment()?;
                    if !self.eof() {
                        self.newline()?;
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    /// Reads a key, dotted or not, returning each part and its offset.
    fn key(&mut self) -> Result<(Vec<String>, Vec<usize>)> {
        let mut parts = Vec::new();
        let mut offs = Vec::new();
        loop {
            self.skip_ws();
            let start = self.i;
            let k = if self.eof() {
                return self.err(self.i, "expected a key, found the end of the document");
            } else if self.data[self.i] == b'"' {
                if self.data[self.i..].starts_with(b"\"\"\"") {
                    return self.err(self.i, "a key cannot be a multi-line string");
                }
                self.basic_string()?
            } else if self.data[self.i] == b'\'' {
                if self.data[self.i..].starts_with(b"'''") {
                    return self.err(self.i, "a key cannot be a multi-line string");
                }
                self.literal_string()?
            } else {
                while !self.eof() && is_bare(self.data[self.i]) {
                    self.i += 1;
                }
                if self.i == start {
                    let d = self.describe(self.i);
                    return self.err(self.i, format!("expected a key, found {d}"));
                }
                String::from_utf8_lossy(&self.data[start..self.i]).into_owned()
            };
            parts.push(k);
            offs.push(start);
            self.skip_ws();
            if self.eof() || self.data[self.i] != b'.' {
                return Ok((parts, offs));
            }
            self.i += 1;
        }
    }

    /// Reads `key = value` into table `t`.
    fn keyval(&mut self, t: usize) -> Result<()> {
        let (parts, offs) = self.key()?;
        if self.eof() || self.data[self.i] != b'=' {
            let d = self.describe(self.i);
            let k = fmt_key(&parts);
            return self.err(self.i, format!("expected '=' after the key {k}, found {d}"));
        }
        self.i += 1;
        self.skip_ws();
        let v = self.value()?;
        let last = parts.len() - 1;
        let mut t = t;
        for j in 0..last {
            let k = &parts[j];
            match self.arena[t].lookup(k) {
                None => {
                    let nt = self.new_table(offs[j], TKind::Dotted);
                    self.arena[t].add(k.clone(), offs[j], Raw::Table(nt));
                    t = nt;
                }
                Some(idx) => {
                    let ok = match &self.arena[t].entries[idx].raw {
                        Raw::Table(ti) => self.arena[*ti].kind == TKind::Dotted,
                        _ => false,
                    };
                    if !ok {
                        let shape = self.arena[t].entries[idx].raw.shape();
                        let pos = self.arena[t].entries[idx].pos;
                        let w = self.where_at(pos);
                        let kk = fmt_key(&parts[..j + 1]);
                        return self.err(
                            offs[j],
                            format!(
                                "cannot add keys to {kk} with a dotted key: it was already defined as {shape} at {w}"
                            ),
                        );
                    }
                    t = match &self.arena[t].entries[idx].raw {
                        Raw::Table(ti) => *ti,
                        _ => unreachable!(),
                    };
                }
            }
        }
        if let Some(idx) = self.arena[t].lookup(&parts[last]) {
            let w = self.where_at(self.arena[t].entries[idx].pos);
            let k = fmt_key(&parts);
            return self.err(offs[last], format!("key {k} is already defined at {w}"));
        }
        if let Raw::Table(ti) = &v {
            let ti = *ti;
            self.arena[ti].pos = offs[last];
        }
        self.arena[t].add(parts[last].clone(), offs[last], v);
        Ok(())
    }

    fn new_table(&mut self, pos: usize, kind: TKind) -> usize {
        self.arena.push(RawTable::new(pos, kind));
        self.arena.len() - 1
    }

    /// Reads `[header]` or `[[header]]` and makes it the current table.
    fn header(&mut self) -> Result<()> {
        let start = self.i;
        self.i += 1;
        let aot = !self.eof() && self.data[self.i] == b'[';
        if aot {
            self.i += 1;
        }
        let (parts, offs) = self.key()?;
        let closer: &[u8] = if aot { b"]]" } else { b"]" };
        if !self.data[self.i..].starts_with(closer) {
            let d = self.describe(self.i);
            let c = String::from_utf8_lossy(closer).into_owned();
            return self.err(
                self.i,
                format!("expected {c:?} to close the table header, found {d}"),
            );
        }
        self.i += closer.len();

        let mut t = self.root;
        let last = parts.len() - 1;
        for j in 0..last {
            let k = &parts[j];
            match self.arena[t].lookup(k) {
                None => {
                    let nt = self.new_table(offs[j], TKind::Implicit);
                    self.arena[t].add(k.clone(), offs[j], Raw::Table(nt));
                    t = nt;
                }
                Some(idx) => {
                    let next = match &self.arena[t].entries[idx].raw {
                        Raw::Tables(v) => {
                            Some(*v.last().expect("an array of tables is never empty"))
                        }
                        Raw::Table(ti) if self.arena[*ti].kind != TKind::Inline => Some(*ti),
                        _ => None,
                    };
                    match next {
                        Some(n) => t = n,
                        None => {
                            let shape = self.arena[t].entries[idx].raw.shape();
                            let w = self.where_at(self.arena[t].entries[idx].pos);
                            let full = fmt_key(&parts);
                            let upto = fmt_key(&parts[..j + 1]);
                            return self.err(
                                offs[j],
                                format!(
                                    "cannot define table {full}: {upto} is already {shape} at {w}"
                                ),
                            );
                        }
                    }
                }
            }
        }
        let k = parts[last].clone();
        let existing = self.arena[t].lookup(&k);
        if aot {
            let nt = self.new_table(offs[last], TKind::Header);
            match existing {
                None => {
                    self.arena[t].add(k, offs[last], Raw::Tables(vec![nt]));
                }
                Some(idx) => {
                    match &mut self.arena[t].entries[idx].raw {
                        Raw::Tables(v) => v.push(nt),
                        other => {
                            let shape = other.shape();
                            let w = self.where_at(self.arena[t].entries[idx].pos);
                            let full = fmt_key(&parts);
                            return self.err(
                            offs[last],
                            format!("cannot append to {full} with [[ ]]: it is already {shape} at {w}"),
                        );
                        }
                    }
                }
            }
            let _ = start;
            self.cur = nt;
            return Ok(());
        }
        match existing {
            None => {
                let nt = self.new_table(offs[last], TKind::Header);
                self.arena[t].add(k, offs[last], Raw::Table(nt));
                self.cur = nt;
                Ok(())
            }
            Some(idx) => {
                let ti = match &self.arena[t].entries[idx].raw {
                    Raw::Table(ti) if self.arena[*ti].kind == TKind::Implicit => *ti,
                    other => {
                        let shape = other.shape();
                        let w = self.where_at(self.arena[t].entries[idx].pos);
                        let full = fmt_key(&parts);
                        return self.err(
                            offs[last],
                            format!("table {full} is already defined as {shape} at {w}"),
                        );
                    }
                };
                self.arena[ti].kind = TKind::Header;
                self.arena[ti].pos = offs[last];
                self.arena[t].entries[idx].pos = offs[last];
                self.cur = ti;
                Ok(())
            }
        }
    }

    /// Reads one value at the cursor.
    fn value(&mut self) -> Result<Raw> {
        if self.eof() {
            return self.err(self.i, "expected a value, found the end of the document");
        }
        match self.data[self.i] {
            b'"' => {
                let s = if self.data[self.i..].starts_with(b"\"\"\"") {
                    self.multi_basic()?
                } else {
                    self.basic_string()?
                };
                Ok(Raw::Scalar(Value::String(s)))
            }
            b'\'' => {
                let s = if self.data[self.i..].starts_with(b"'''") {
                    self.multi_literal()?
                } else {
                    self.literal_string()?
                };
                Ok(Raw::Scalar(Value::String(s)))
            }
            b'[' => self.array(),
            b'{' => self.inline_table(),
            _ => Ok(Raw::Scalar(self.scalar()?)),
        }
    }

    fn scalar(&mut self) -> Result<Value> {
        let start = self.i;
        while !self.eof() && is_token_char(self.data[self.i]) {
            self.i += 1;
        }
        // A date and a time separated by a space are one value.
        if self.i - start == 10
            && self.i + 1 < self.data.len()
            && self.data[self.i] == b' '
            && is_digit(self.data[self.i + 1])
            && looks_date_time(&self.data[start..self.i])
        {
            self.i += 1;
            while !self.eof() && is_token_char(self.data[self.i]) {
                self.i += 1;
            }
        }
        let b = &self.data[start..self.i];
        if let Some(n) = plain_int(b) {
            return Ok(Value::Integer(n));
        }
        let tok = String::from_utf8_lossy(b).into_owned();
        match tok.as_str() {
            "" => {
                let d = self.describe(start);
                return self.err(start, format!("expected a value, found {d}"));
            }
            "true" => return Ok(Value::Boolean(true)),
            "false" => return Ok(Value::Boolean(false)),
            "inf" | "+inf" => return Ok(Value::Float(f64::INFINITY)),
            "-inf" => return Ok(Value::Float(f64::NEG_INFINITY)),
            "nan" | "+nan" => return Ok(Value::Float(f64::NAN)),
            "-nan" => return Ok(Value::Float(-f64::NAN)),
            _ => {}
        }
        if looks_date_time(b) {
            self.date_time(&tok, start)
        } else {
            self.number(&tok, start)
        }
    }

    fn number(&mut self, tok: &str, off: usize) -> Result<Value> {
        let bad = |why: &str| -> String { format!("{tok:?} is not a valid value: {why}") };
        let mut s = tok;
        let signed = s.starts_with('+') || s.starts_with('-');
        if signed {
            s = &s[1..];
        }
        if s.len() > 1 && s.as_bytes()[0] == b'0' {
            let marker = s.as_bytes()[1];
            if marker == b'x' || marker == b'o' || marker == b'b' {
                let (base, ok, name, article): (u32, fn(u8) -> bool, &str, &str) = match marker {
                    b'o' => (8, |c| (b'0'..=b'7').contains(&c), "octal", "an "),
                    b'b' => (2, |c| c == b'0' || c == b'1', "binary", "a "),
                    _ => (16, |c: u8| c.is_ascii_hexdigit(), "hexadecimal", "a "),
                };
                if signed {
                    return self.err(
                        off,
                        bad(&format!("{article}{name} integer cannot have a sign")),
                    );
                }
                if !digit_run(&s[2..], ok) {
                    return self.err(off, bad(&format!("invalid {name} digits")));
                }
                let cleaned: String = s[2..].chars().filter(|c| *c != '_').collect();
                return match u64::from_str_radix(&cleaned, base) {
                    Ok(n) if n <= i64::MAX as u64 => Ok(Value::Integer(n as i64)),
                    _ => self.err(off, bad("it does not fit in a 64-bit signed integer")),
                };
            }
        }
        let upper = s.replace('E', "e");
        let (mant, exp, has_exp) = match upper.split_once('e') {
            Some((m, e)) => (m.to_string(), e.to_string(), true),
            None => (upper.clone(), String::new(), false),
        };
        let (whole, frac, has_frac) = match mant.split_once('.') {
            Some((w, f)) => (w.to_string(), f.to_string(), true),
            None => (mant.clone(), String::new(), false),
        };
        if !digit_run(&whole, is_digit) {
            return self.err(
                off,
                bad("strings must be quoted, and numbers are digits with single underscores between them"),
            );
        }
        if whole.len() > 1 && whole.starts_with('0') {
            return self.err(off, bad("leading zeros are not allowed"));
        }
        let clean: String = tok.chars().filter(|c| *c != '_').collect();
        if !has_frac && !has_exp {
            return match clean.parse::<i64>() {
                Ok(n) => Ok(Value::Integer(n)),
                Err(_) => self.err(off, bad("it does not fit in a 64-bit signed integer")),
            };
        }
        if has_frac && !digit_run(&frac, is_digit) {
            return self.err(off, bad("a decimal point must have digits on both sides"));
        }
        if has_exp {
            let e = exp.strip_prefix(['+', '-']).unwrap_or(&exp);
            if !digit_run(e, is_digit) {
                return self.err(off, bad("an exponent needs digits"));
            }
        }
        match clean.parse::<f64>() {
            // parse accepts what C strtod does, so a value past the range
            // of an f64 comes back as an infinity or a zero rather than an
            // error. TOML has its own spelling for infinity, so reaching one
            // here means the document asked for a number too large to hold.
            Ok(f) if f.is_infinite() => self.err(off, bad("it is out of range for a 64-bit float")),
            Ok(f)
                if f == 0.0
                    && whole
                        .bytes()
                        .chain(frac.bytes())
                        .any(|c| (b'1'..=b'9').contains(&c)) =>
            {
                self.err(off, bad("it is out of range for a 64-bit float"))
            }
            Ok(f) => Ok(Value::Float(f)),
            Err(_) => self.err(off, bad("it is out of range for a 64-bit float")),
        }
    }

    fn date_time(&mut self, tok: &str, off: usize) -> Result<Value> {
        const FORM: &str = "expected a form like 1979-05-27T07:32:00Z, 1979-05-27 or 07:32:00";
        let bad = |why: &str| -> String { format!("{tok:?} is not a valid date or time: {why}") };
        let b = tok.as_bytes();
        if b.len() > 2 && b[2] == b':' {
            let (t, rest, why) = parse_clock(tok);
            let why = if why.is_empty() && !rest.is_empty() {
                FORM.to_string()
            } else {
                why
            };
            if !why.is_empty() {
                return self.err(off, bad(&why));
            }
            return Ok(Value::Time(t));
        }
        let (d, why) = parse_date(tok);
        if !why.is_empty() {
            return self.err(off, bad(&why));
        }
        if tok.len() == 10 {
            return Ok(Value::Date(d));
        }
        let sep = b[10];
        if sep != b'T' && sep != b't' && sep != b' ' {
            return self.err(off, bad(FORM));
        }
        let (t, rest, why) = parse_clock(&tok[11..]);
        if !why.is_empty() {
            return self.err(off, bad(&why));
        }
        if rest.is_empty() {
            return Ok(Value::DateTime(DateTime { date: d, time: t }));
        }
        let rb = rest.as_bytes();
        let offset_minutes: i16 = if rest == "Z" || rest == "z" {
            0
        } else if rest.len() == 6 && (rb[0] == b'+' || rb[0] == b'-') && rb[3] == b':' {
            let h = fixed(&rest[1..], 2);
            let m = fixed(&rest[4..], 2);
            match (h, m) {
                (Some(h), Some(m)) if h <= 23 && m <= 59 => {
                    let mins = (h * 60 + m) as i16;
                    if rb[0] == b'-' { -mins } else { mins }
                }
                _ => {
                    return self.err(
                        off,
                        bad("the offset must be +HH:MM or -HH:MM with HH up to 23 and MM up to 59"),
                    );
                }
            }
        } else {
            return self.err(off, bad("the offset must be Z, +HH:MM or -HH:MM"));
        };
        Ok(Value::OffsetDateTime(OffsetDateTime {
            date: d,
            time: t,
            offset_minutes,
        }))
    }

    // ---- strings ---------------------------------------------------------

    fn basic_string(&mut self) -> Result<String> {
        let start = self.i;
        self.i += 1; // opening quote
        let mut out: Vec<u8> = Vec::new();
        let mut seg = self.i;
        loop {
            if self.eof() {
                return self.err(start, "this string is never closed");
            }
            let c = self.data[self.i];
            match c {
                b'"' => {
                    out.extend_from_slice(&self.data[seg..self.i]);
                    self.i += 1;
                    return Ok(String::from_utf8_lossy(&out).into_owned());
                }
                b'\\' => {
                    out.extend_from_slice(&self.data[seg..self.i]);
                    out = self.escape(out)?;
                    seg = self.i;
                }
                b'\n' | b'\r' => {
                    return self.err(
                        start,
                        "this string is never closed on its line; use \"\"\" for a string that spans lines",
                    );
                }
                _ if is_control(c) => {
                    return self.err(
                        self.i,
                        format!("control character U+{c:04X} must be escaped in a string"),
                    );
                }
                _ => self.i += 1,
            }
        }
    }

    fn escape(&mut self, mut out: Vec<u8>) -> Result<Vec<u8>> {
        let at = self.i;
        self.i += 1;
        if self.eof() {
            return self.err(at, "this string is never closed");
        }
        let c = self.data[self.i];
        self.i += 1;
        let ch = match c {
            b'b' => 0x08,
            b't' => b'\t',
            b'n' => b'\n',
            b'f' => 0x0c,
            b'r' => b'\r',
            b'"' => b'"',
            b'\\' => b'\\',
            b'u' | b'U' => {
                let n = if c == b'u' { 4 } else { 8 };
                if self.i + n > self.data.len() {
                    return self.err(at, format!("\\{} needs {n} hex digits", c as char));
                }
                let hex = &self.data[self.i..self.i + n];
                if !hex.iter().all(|h| h.is_ascii_hexdigit()) {
                    return self.err(at, format!("\\{} needs {n} hex digits", c as char));
                }
                let text = std::str::from_utf8(hex).unwrap_or("");
                let cp = u32::from_str_radix(text, 16).unwrap_or(0x11_0000);
                self.i += n;
                return match char::from_u32(cp) {
                    Some(ch) => {
                        let mut buf = [0u8; 4];
                        out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        Ok(out)
                    }
                    None => self.err(
                        at,
                        format!("\\{}{text} is not a Unicode scalar value", c as char),
                    ),
                };
            }
            _ => {
                let what = if c.is_ascii_graphic() {
                    format!("\\{}", c as char)
                } else {
                    format!("the byte {c:#04x} after a backslash")
                };
                return self.err(
                    at,
                    format!(
                        "{what} is not an escape; TOML v1.0.0 has \\b \\t \\n \\f \\r \\\" \\\\ \\uXXXX and \\UXXXXXXXX"
                    ),
                );
            }
        };
        out.push(ch);
        Ok(out)
    }

    fn literal_string(&mut self) -> Result<String> {
        let start = self.i;
        self.i += 1;
        loop {
            if self.eof() {
                return self.err(start, "this string is never closed");
            }
            let c = self.data[self.i];
            match c {
                b'\'' => {
                    let s = String::from_utf8_lossy(&self.data[start + 1..self.i]).into_owned();
                    self.i += 1;
                    return Ok(s);
                }
                b'\n' | b'\r' => {
                    return self.err(
                        start,
                        "this string is never closed on its line; use ''' for a string that spans lines",
                    );
                }
                _ if is_control(c) => {
                    return self.err(
                        self.i,
                        format!("control character U+{c:04X} is not allowed in a literal string"),
                    );
                }
                _ => self.i += 1,
            }
        }
    }

    /// A newline immediately after the opening delimiter is not content.
    fn skip_first_newline(&mut self) {
        if self.data[self.i..].starts_with(b"\n") {
            self.i += 1;
        } else if self.data[self.i..].starts_with(b"\r\n") {
            self.i += 2;
        }
    }

    /// Counts a run of the delimiter. Fewer than three are content; three
    /// close the string, and up to two before those are content as well.
    fn quote_run(&mut self, q: u8, mut out: Vec<u8>) -> Result<(Vec<u8>, bool)> {
        let mut n = 0;
        while self.i + n < self.data.len() && self.data[self.i + n] == q {
            n += 1;
        }
        if n < 3 {
            out.extend_from_slice(&self.data[self.i..self.i + n]);
            self.i += n;
            return Ok((out, false));
        }
        if n > 5 {
            return self.err(
                self.i + 5,
                "too many quotes: a multi-line string can hold at most two in a row before it closes",
            );
        }
        out.extend_from_slice(&self.data[self.i..self.i + n - 3]);
        self.i += n;
        Ok((out, true))
    }

    fn multi_basic(&mut self) -> Result<String> {
        let start = self.i;
        self.i += 3;
        self.skip_first_newline();
        let mut out: Vec<u8> = Vec::new();
        loop {
            if self.eof() {
                return self.err(start, "this multi-line string is never closed with \"\"\"");
            }
            let c = self.data[self.i];
            match c {
                b'"' => {
                    let (o, done) = self.quote_run(b'"', out)?;
                    out = o;
                    if done {
                        return Ok(String::from_utf8_lossy(&out).into_owned());
                    }
                }
                b'\\' => {
                    // A backslash at the end of a line eats the whitespace
                    // that follows, through to the next content.
                    let mut j = self.i + 1;
                    while j < self.data.len() && (self.data[j] == b' ' || self.data[j] == b'\t') {
                        j += 1;
                    }
                    if j < self.data.len() && (self.data[j] == b'\n' || self.data[j] == b'\r') {
                        self.i = j;
                        while !self.eof()
                            && matches!(self.data[self.i], b' ' | b'\t' | b'\n' | b'\r')
                        {
                            if self.data[self.i] == b'\r' {
                                self.newline()?;
                                continue;
                            }
                            self.i += 1;
                        }
                        continue;
                    }
                    out = self.escape(out)?;
                }
                b'\r' => {
                    let s = self.i;
                    self.newline()?;
                    out.extend_from_slice(&self.data[s..self.i]);
                }
                b'\n' => {
                    out.push(c);
                    self.i += 1;
                }
                _ if is_control(c) => {
                    return self.err(
                        self.i,
                        format!("control character U+{c:04X} must be escaped in a string"),
                    );
                }
                _ => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
    }

    fn multi_literal(&mut self) -> Result<String> {
        let start = self.i;
        self.i += 3;
        self.skip_first_newline();
        let mut out: Vec<u8> = Vec::new();
        loop {
            if self.eof() {
                return self.err(start, "this multi-line string is never closed with '''");
            }
            let c = self.data[self.i];
            match c {
                b'\'' => {
                    let (o, done) = self.quote_run(b'\'', out)?;
                    out = o;
                    if done {
                        return Ok(String::from_utf8_lossy(&out).into_owned());
                    }
                }
                b'\r' => {
                    let s = self.i;
                    self.newline()?;
                    out.extend_from_slice(&self.data[s..self.i]);
                }
                b'\n' => {
                    out.push(c);
                    self.i += 1;
                }
                _ if is_control(c) => {
                    return self.err(
                        self.i,
                        format!("control character U+{c:04X} is not allowed in a literal string"),
                    );
                }
                _ => {
                    out.push(c);
                    self.i += 1;
                }
            }
        }
    }

    // ---- compound values -------------------------------------------------

    fn array(&mut self) -> Result<Raw> {
        let start = self.i;
        self.i += 1;
        let mut items: Vec<Raw> = Vec::new();
        loop {
            // Whitespace, newlines and comments may appear anywhere here.
            loop {
                self.skip_ws();
                if self.eof() {
                    return self.err(
                        start,
                        "the array is not closed before the end of the document",
                    );
                }
                match self.data[self.i] {
                    b'\n' => self.i += 1,
                    b'\r' => self.newline()?,
                    b'#' => {
                        self.comment()?;
                    }
                    _ => break,
                }
            }
            if self.data[self.i] == b']' {
                self.i += 1;
                return Ok(Raw::Array(items));
            }
            let v = self.value()?;
            items.push(v);
            loop {
                self.skip_ws();
                if self.eof() {
                    return self.err(
                        start,
                        "the array is not closed before the end of the document",
                    );
                }
                match self.data[self.i] {
                    b'\n' => self.i += 1,
                    b'\r' => self.newline()?,
                    b'#' => {
                        self.comment()?;
                    }
                    _ => break,
                }
            }
            match self.data[self.i] {
                b',' => self.i += 1,
                b']' => {
                    self.i += 1;
                    return Ok(Raw::Array(items));
                }
                _ => {
                    let d = self.describe(self.i);
                    return self.err(
                        self.i,
                        format!("expected ',' or ']' in the array, found {d}"),
                    );
                }
            }
        }
    }

    fn inline_table(&mut self) -> Result<Raw> {
        let start = self.i;
        let t = self.new_table(start, TKind::Inline);
        self.i += 1;
        self.skip_ws();
        if !self.eof() && self.data[self.i] == b'}' {
            self.i += 1;
            return Ok(Raw::Table(t));
        }
        loop {
            self.keyval(t)?;
            self.skip_ws();
            if self.eof() {
                return self.err(start, "this inline table is never closed with '}'");
            }
            match self.data[self.i] {
                b',' => {
                    let comma = self.i;
                    self.i += 1;
                    self.skip_ws();
                    if !self.eof() && self.data[self.i] == b'}' {
                        return self.err(comma, "an inline table cannot end with a comma");
                    }
                }
                b'}' => {
                    self.i += 1;
                    self.close_inline(t);
                    return Ok(Raw::Table(t));
                }
                b'\n' | b'\r' => {
                    return self.err(
                        self.i,
                        "an inline table must be on a single line; use a [table] header for more keys",
                    );
                }
                _ => {
                    let d = self.describe(self.i);
                    return self.err(
                        self.i,
                        format!("expected ',' or '}}' in the inline table, found {d}"),
                    );
                }
            }
        }
    }

    /// Marks a finished inline table and everything in it as closed.
    fn close_inline(&mut self, t: usize) {
        self.arena[t].kind = TKind::Inline;
        let kids: Vec<usize> = self.arena[t]
            .entries
            .iter()
            .filter_map(|e| match &e.raw {
                Raw::Table(ti) => Some(*ti),
                _ => None,
            })
            .collect();
        for k in kids {
            self.close_inline(k);
        }
    }

    /// Turns the arena into the public value tree.
    fn freeze(&self, t: usize) -> Table {
        let mut out = Table::new();
        for e in &self.arena[t].entries {
            out.push(e.key.clone(), self.freeze_value(&e.raw));
        }
        out
    }

    fn freeze_value(&self, r: &Raw) -> Value {
        match r {
            Raw::Scalar(v) => v.clone(),
            Raw::Table(ti) => Value::Table(self.freeze(*ti)),
            Raw::Array(items) => Value::Array(items.iter().map(|x| self.freeze_value(x)).collect()),
            Raw::Tables(v) => {
                Value::Array(v.iter().map(|ti| Value::Table(self.freeze(*ti))).collect())
            }
        }
    }
}

// ---- free helpers --------------------------------------------------------

fn fmt_key(parts: &[String]) -> String {
    parts
        .iter()
        .map(|p| {
            if !p.is_empty() && p.bytes().all(is_bare) {
                p.clone()
            } else {
                format!("{p:?}")
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// A decimal integer with no sign tricks, no underscores and no leading zero.
fn plain_int(b: &[u8]) -> Option<i64> {
    let (neg, b) = match b.first() {
        Some(b'-') => (true, &b[1..]),
        _ => (false, b),
    };
    if b.is_empty() || b.len() > 18 || (b[0] == b'0' && b.len() > 1) {
        return None;
    }
    let mut n: i64 = 0;
    for &c in b {
        if !is_digit(c) {
            return None;
        }
        n = n * 10 + (c - b'0') as i64;
    }
    Some(if neg { -n } else { n })
}

fn looks_date_time(tok: &[u8]) -> bool {
    if tok.len() >= 5
        && is_digit(tok[0])
        && is_digit(tok[1])
        && is_digit(tok[2])
        && is_digit(tok[3])
        && tok[4] == b'-'
    {
        return true;
    }
    tok.len() >= 3 && is_digit(tok[0]) && is_digit(tok[1]) && tok[2] == b':'
}

/// Digits of the right kind, with single underscores strictly between them.
fn digit_run(s: &str, ok: fn(u8) -> bool) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || !ok(b[0]) || !ok(b[b.len() - 1]) {
        return false;
    }
    for i in 1..b.len() {
        if b[i] == b'_' {
            if i + 1 >= b.len() || !ok(b[i + 1]) || !ok(b[i - 1]) {
                return false;
            }
        } else if !ok(b[i]) {
            return false;
        }
    }
    true
}

/// Exactly `n` digits at the start of `s`.
fn fixed(s: &str, n: usize) -> Option<u32> {
    let b = s.as_bytes();
    if b.len() < n {
        return None;
    }
    let mut v: u32 = 0;
    for &c in &b[..n] {
        if !is_digit(c) {
            return None;
        }
        v = v * 10 + (c - b'0') as u32;
    }
    Some(v)
}

fn parse_date(s: &str) -> (Date, String) {
    let b = s.as_bytes();
    let bad = || (Date::default(), "expected a date as YYYY-MM-DD".to_string());
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return bad();
    }
    let (y, m, d) = match (fixed(s, 4), fixed(&s[5..], 2), fixed(&s[8..], 2)) {
        (Some(y), Some(m), Some(d)) => (y, m, d),
        _ => return bad(),
    };
    if !(1..=12).contains(&m) {
        return (Date::default(), "the month must be 01 to 12".into());
    }
    let y = y as i32;
    if d < 1 || d > days_in(y, m as u8) as u32 {
        return (Date::default(), format!("{y:04}-{m:02} has no day {d:02}"));
    }
    (
        Date {
            year: y,
            month: m as u8,
            day: d as u8,
        },
        String::new(),
    )
}

/// Returns the time, whatever follows it, and why it failed.
fn parse_clock(s: &str) -> (Time, String, String) {
    let b = s.as_bytes();
    let bad = |why: &str| (Time::default(), String::new(), why.to_string());
    if b.len() < 8 || b[2] != b':' || b[5] != b':' {
        return bad("expected a time as HH:MM:SS (seconds are required)");
    }
    let (h, m, sec) = match (fixed(s, 2), fixed(&s[3..], 2), fixed(&s[6..], 2)) {
        (Some(h), Some(m), Some(x)) => (h, m, x),
        _ => return bad("expected a time as HH:MM:SS (seconds are required)"),
    };
    if h > 23 || m > 59 || sec > 59 {
        return bad("the hour must be 00 to 23, and minutes and seconds 00 to 59");
    }
    let mut t = Time {
        hour: h as u8,
        minute: m as u8,
        second: sec as u8,
        nanosecond: 0,
    };
    let mut rest = &s[8..];
    if rest.starts_with('.') {
        let rb = rest.as_bytes();
        let mut n = 1;
        while n < rb.len() && is_digit(rb[n]) {
            n += 1;
        }
        if n == 1 {
            return bad("a decimal point in the seconds must be followed by digits");
        }
        let mut digits = &rest[1..n];
        if digits.len() > 9 {
            digits = &digits[..9]; // finer than a nanosecond is truncated
        }
        let mut ns: u32 = digits.parse().unwrap_or(0);
        for _ in digits.len()..9 {
            ns *= 10;
        }
        t.nanosecond = ns;
        rest = &rest[n..];
    }
    (t, rest.to_string(), String::new())
}
