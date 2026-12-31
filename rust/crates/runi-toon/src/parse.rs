// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The reader: a single pass over the lines, holding a stack of open
//! containers. Ports runi/toon's toon.go and value.go.

use std::borrow::Cow;

use crate::num::{could_be_number, int_literal, parse_float};
use crate::{Key, Map, SyntaxError, Value};

const INDENT_WIDTH: usize = 2;

#[derive(Clone, Copy)]
struct Line<'a> {
    n: usize,      // 1-based, in the original text
    indent: usize, // levels, not spaces
    text: &'a str,
}

fn err(n: usize, msg: impl Into<String>) -> SyntaxError {
    SyntaxError {
        line: n,
        msg: msg.into(),
    }
}

/// Parses text. `float_nums` makes a whole number come back as Float rather
/// than Int, which is what encoding/json gives an `any` destination; the
/// conversion still goes through the integer parse first, so the value is
/// bit-for-bit what converting the Int afterwards gives. `toongo` reads as
/// toon-go's Decode does (see [`crate::decode_toongo`]): a repeated key keeps
/// its last value, keys and values are trimmed of white space, and a key with
/// nothing after it and nothing nested under it is an empty object.
pub(crate) fn parse(
    text: &str,
    strict: bool,
    float_nums: bool,
    toongo: bool,
) -> Result<Value, SyntaxError> {
    let text: Cow<'_, str> = if text.contains("\r\n") {
        Cow::Owned(text.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(text)
    };
    let lines = scan(&text)?;
    if lines.is_empty() {
        return Ok(Value::Object(Map::new()));
    }
    let mut p = Parser {
        lines,
        i: 0,
        strict,
        float_nums,
        toongo,
        cells: Vec::new(),
    };
    let first = p.lines[0];
    let root = if first.indent == 0 && first.text.starts_with('[') {
        // A keyless header, "[3]: a,b,c" or "[2]{id,name}:", is the spec's
        // root array. Encode still writes a top-level list under "items".
        let (k, rest) = parse_key(first)?;
        p.i += 1;
        p.array(&k, rest, 0, first)?
    } else {
        p.block(0)?
    };
    if p.i < p.lines.len() {
        return Err(err(p.lines[p.i].n, "unexpected indentation"));
    }
    Ok(root)
}

/// Strips a surrounding code fence, drops blank lines, and converts each
/// remaining line's leading spaces into an indentation level.
///
/// A document's indentation unit is its own: the first step it makes. Every
/// later indent must be a multiple of it, so a document that steps 4 and then
/// 6 is refused. The shallowest line sets the zero, so a block indented as a
/// whole reads as the unshifted text would.
fn scan(text: &str) -> Result<Vec<Line<'_>>, SyntaxError> {
    let raw: Vec<&str> = text.split('\n').collect();
    let (mut start, mut end) = (0, raw.len());
    while start < end && raw[start].trim().is_empty() {
        start += 1;
    }
    // A fence is only a fence if it opens the content.
    if start < end && raw[start].trim().starts_with("```") {
        start += 1;
        for e in (start..end).rev() {
            if raw[e].trim().starts_with("```") {
                end = e;
                break;
            }
        }
    }

    struct Scanned<'a> {
        n: usize,
        spaces: usize,
        text: &'a str,
    }
    let mut got: Vec<Scanned<'_>> = Vec::with_capacity(end - start);
    for (i, s) in raw.iter().enumerate().take(end).skip(start) {
        if s.trim().is_empty() {
            continue;
        }
        // The whole leading run of whitespace, not just the spaces: a line
        // indented with a tab has no leading spaces at all.
        let lead = s.len() - s.trim_start_matches([' ', '\t', '\u{b}', '\u{c}']).len();
        if s[..lead].bytes().any(|c| c != b' ') {
            return Err(err(
                i + 1,
                "tab in indentation; TOON indents with spaces, not tabs",
            ));
        }
        let spaces = s.len() - s.trim_start_matches(' ').len();
        got.push(Scanned {
            n: i + 1,
            spaces,
            text: s[spaces..].trim_end_matches(' '),
        });
    }

    let base = got.iter().map(|g| g.spaces).min().unwrap_or(0);
    let unit = got
        .iter()
        .map(|g| g.spaces - base)
        .find(|&d| d > 0)
        .unwrap_or(INDENT_WIDTH);

    let mut out = Vec::with_capacity(got.len());
    for g in got {
        let d = g.spaces - base;
        if d % unit != 0 {
            return Err(err(
                g.n,
                format!("indent of {d} spaces is not a multiple of this document's {unit}"),
            ));
        }
        out.push(Line {
            n: g.n,
            indent: d / unit,
            text: g.text,
        });
    }
    Ok(out)
}

/// A parsed left-hand side: the name, and the array shape if the key declared
/// one.
struct KeySpec<'a> {
    name: &'a str,
    is_array: bool,
    count: i64,
    fields: Option<Vec<Key>>, // tabular field names
    delim: u8,                // ',', '\t' or '|'
}

/// Reads "name", "name[3]" or "name[2]{a,b}" followed by a colon.
fn split_key(l: Line<'_>) -> Result<(KeySpec<'_>, &str), SyntaxError> {
    let (k, rest) = parse_key(l)?;
    if k.name.is_empty() {
        return Err(err(l.n, "empty key"));
    }
    Ok((k, rest))
}

/// split_key without insisting on a name, so the root array's keyless header
/// can share it. The bracket may end in a delimiter, "[3|]" or "[3<TAB>]";
/// absent means comma. Each header declares its own.
fn parse_key(l: Line<'_>) -> Result<(KeySpec<'_>, &str), SyntaxError> {
    let t = l.text;
    let colon = top_level_colon(t).ok_or_else(|| err(l.n, "expected a key followed by ':'"))?;
    let lhs = &t[..colon];
    let rest = &t[colon + 1..];
    let rest = rest.strip_prefix(' ').unwrap_or(rest);
    let mut k = KeySpec {
        name: lhs,
        is_array: false,
        count: 0,
        fields: None,
        delim: b',',
    };
    if let Some(open) = lhs.find('[') {
        let close = lhs[open..]
            .find(']')
            .ok_or_else(|| err(l.n, "array declaration is missing ']'"))?
            + open;
        let declared = &lhs[open + 1..close];
        let mut count = declared;
        if let Some(&c @ (b'\t' | b'|')) = count.as_bytes().last() {
            k.delim = c;
            count = &count[..count.len() - 1];
        }
        let n = count
            .parse::<i64>()
            .ok()
            .filter(|&n| n >= 0)
            .ok_or_else(|| err(l.n, format!("array length {declared:?} is not a count")))?;
        k.name = &lhs[..open];
        k.is_array = true;
        k.count = n;
        let tail = &lhs[close + 1..];
        if !tail.is_empty() {
            if !tail.starts_with('{') || !tail.ends_with('}') {
                return Err(err(
                    l.n,
                    "expected field names in {…} after the array length",
                ));
            }
            let mut fields = Vec::new();
            for f in tail[1..tail.len() - 1].split(char::from(k.delim)) {
                let name = f.trim();
                if name.is_empty() {
                    return Err(err(l.n, "tabular array has an empty field name"));
                }
                fields.push(Key::from(name));
            }
            k.fields = Some(fields);
        }
    }
    Ok((k, rest))
}

/// Finds the ':' that ends the key, ignoring any inside quotes and inside a
/// {…} field list.
fn top_level_colon(s: &str) -> Option<usize> {
    let (mut in_quote, mut esc, mut brace) = (false, false, 0usize);
    for (i, c) in s.bytes().enumerate() {
        if esc {
            esc = false;
        } else if c == b'\\' && in_quote {
            esc = true;
        } else if c == b'"' {
            in_quote = !in_quote;
        } else if in_quote {
        } else if c == b'{' {
            brace += 1;
        } else if c == b'}' {
            brace = brace.saturating_sub(1);
        } else if c == b':' && brace == 0 {
            return Some(i);
        }
    }
    None
}

/// Appends to dst the pieces of s between delimiters that are not inside a
/// quoted string. The pieces are slices of s, so splitting copies nothing.
fn split_values<'a>(dst: &mut Vec<&'a str>, s: &'a str, delim: u8) {
    let (mut in_quote, mut esc, mut start) = (false, false, 0);
    for (i, c) in s.bytes().enumerate() {
        if esc {
            esc = false;
        } else if c == b'\\' && in_quote {
            esc = true;
        } else if c == b'"' {
            in_quote = !in_quote;
        } else if c == delim && !in_quote {
            dst.push(&s[start..i]);
            start = i + 1;
        }
    }
    dst.push(&s[start..]);
}

fn is_dash(text: &str) -> bool {
    text.starts_with("- ") || text == "-"
}

struct Parser<'a> {
    lines: Vec<Line<'a>>,
    i: usize,
    strict: bool,
    float_nums: bool,
    // toon-go's Decode: the last duplicate wins, keys and values are trimmed, and a bare
    // `key:` is an empty object.
    toongo: bool,
    // Reused by every row and inline array, so splitting a line costs no
    // allocation once the widest row has been seen.
    cells: Vec<&'a str>,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<Line<'a>> {
        self.lines.get(self.i).copied()
    }

    /// split_key, with toon-go's trimming of the key and of what follows the colon.
    fn key(&self, l: Line<'a>) -> Result<(KeySpec<'a>, &'a str), SyntaxError> {
        let (mut k, rest) = split_key(l)?;
        if !self.toongo {
            return Ok((k, rest));
        }
        k.name = k.name.trim();
        if k.name.is_empty() {
            return Err(err(l.n, "empty key"));
        }
        Ok((k, rest.trim()))
    }

    /// Reads every line at exactly depth, as either a mapping or a dash list.
    fn block(&mut self, depth: usize) -> Result<Value, SyntaxError> {
        let Some(l) = self.peek() else {
            return Ok(Value::Object(Map::new()));
        };
        if l.indent != depth {
            return Err(err(l.n, "unexpected indentation"));
        }
        if is_dash(l.text) {
            return self.dash_list(depth);
        }
        self.mapping(depth)
    }

    fn mapping(&mut self, depth: usize) -> Result<Value, SyntaxError> {
        let mut out = Map::new();
        loop {
            let Some(l) = self.peek() else {
                return Ok(Value::Object(out));
            };
            if l.indent < depth {
                return Ok(Value::Object(out));
            }
            if l.indent > depth {
                return Err(err(l.n, "unexpected indentation"));
            }
            if is_dash(l.text) {
                return Err(err(l.n, "list item where a key was expected"));
            }
            let (key, rest) = self.key(l)?;
            if !self.toongo && out.contains_key(key.name) {
                return Err(err(l.n, format!("duplicate key {:?}", key.name)));
            }
            self.i += 1;
            let val = self.value(&key, rest, depth, l)?;
            out.insert(Key::from(key.name), val);
        }
    }

    fn dash_list(&mut self, depth: usize) -> Result<Value, SyntaxError> {
        let mut out = Vec::new();
        loop {
            let Some(l) = self.peek() else {
                return Ok(Value::Array(out));
            };
            if l.indent < depth {
                return Ok(Value::Array(out));
            }
            if l.indent > depth {
                return Err(err(l.n, "unexpected indentation"));
            }
            if !is_dash(l.text) {
                return Ok(Value::Array(out));
            }
            let item = &l.text[1..];
            let item = if self.toongo {
                item.trim()
            } else {
                item.strip_prefix(' ').unwrap_or(item)
            };
            self.i += 1;
            if item.is_empty() {
                out.push(self.block(depth + 1)?);
                continue;
            }
            // "- key: value" opens a mapping whose remaining keys are indented
            // one level in, which is how every TOON writer emits them.
            let as_line = Line {
                n: l.n,
                indent: depth,
                text: item,
            };
            if let Ok((k, rest)) = self.key(as_line) {
                let v = self.value(&k, rest, depth + 1, l)?;
                let mut m = Map::new();
                m.insert(Key::from(k.name), v);
                self.mapping_into(&mut m, depth + 1)?;
                out.push(Value::Object(m));
                continue;
            }
            out.push(scalar(item, l.n, self.float_nums)?);
        }
    }

    /// Continues filling m with the keys indented at depth.
    fn mapping_into(&mut self, m: &mut Map, depth: usize) -> Result<(), SyntaxError> {
        loop {
            let Some(l) = self.peek() else {
                return Ok(());
            };
            if l.indent != depth || l.text.starts_with("- ") {
                return Ok(());
            }
            let (key, rest) = self.key(l)?;
            if !self.toongo && m.contains_key(key.name) {
                return Err(err(l.n, format!("duplicate key {:?}", key.name)));
            }
            self.i += 1;
            let v = self.value(&key, rest, depth, l)?;
            m.insert(Key::from(key.name), v);
        }
    }

    /// Reads whatever follows a key: an inline scalar, an inline array, a
    /// tabular block, a dash list, or a nested mapping.
    fn value(
        &mut self,
        k: &KeySpec<'a>,
        rest: &'a str,
        depth: usize,
        at: Line<'a>,
    ) -> Result<Value, SyntaxError> {
        if k.is_array {
            return self.array(k, rest, depth, at);
        }
        if !rest.is_empty() {
            return scalar(rest, at.n, self.float_nums);
        }
        // Nothing on the line: a nested block, or an explicit empty value (an
        // empty object for toon-go, whose parseObject finds no member).
        let empty = if self.toongo {
            Value::Object(Map::new())
        } else {
            Value::Null
        };
        let Some(nxt) = self.peek() else {
            return Ok(empty);
        };
        if nxt.indent <= depth {
            return Ok(empty);
        }
        if nxt.indent != depth + 1 {
            return Err(err(nxt.n, "unexpected indentation"));
        }
        self.block(depth + 1)
    }

    fn array(
        &mut self,
        k: &KeySpec<'a>,
        rest: &'a str,
        depth: usize,
        at: Line<'a>,
    ) -> Result<Value, SyntaxError> {
        // Inline: "tags[3]: red,green,blue"
        if !rest.is_empty() {
            let mut cells = std::mem::take(&mut self.cells);
            cells.clear();
            split_values(&mut cells, rest, k.delim);
            let mut out = Vec::with_capacity(cells.len());
            let mut bad = None;
            for s in &cells {
                match scalar(s.trim(), at.n, self.float_nums) {
                    Ok(v) => out.push(v),
                    Err(e) => {
                        bad = Some(e);
                        break;
                    }
                }
            }
            self.cells = cells;
            if let Some(e) = bad {
                return Err(e);
            }
            self.check_count(k, out.len(), at)?;
            return Ok(Value::Array(out));
        }
        let nxt = self.peek();
        match nxt {
            None => {
                if k.count != 0 {
                    self.check_count(k, 0, at)?;
                }
                return Ok(Value::Array(Vec::new()));
            }
            Some(n) if n.indent <= depth => {
                if k.count != 0 {
                    self.check_count(k, 0, at)?;
                }
                return Ok(Value::Array(Vec::new()));
            }
            Some(n) if n.indent != depth + 1 => {
                return Err(err(n.n, "unexpected indentation"));
            }
            Some(_) => {}
        }
        if let Some(fields) = &k.fields {
            return self.rows(k, fields, depth + 1, at);
        }
        let body = self.block(depth + 1)?;
        let Value::Array(items) = body else {
            let n = nxt.map_or(at.n, |n| n.n);
            return Err(err(n, "an array's body must be list items"));
        };
        self.check_count(k, items.len(), at)?;
        Ok(Value::Array(items))
    }

    /// Reads the body of a tabular array: one row per line, mapped onto the
    /// declared field names.
    fn rows(
        &mut self,
        k: &KeySpec<'a>,
        fields: &[Key],
        depth: usize,
        at: Line<'a>,
    ) -> Result<Value, SyntaxError> {
        let mut out = Vec::new();
        let mut cells = std::mem::take(&mut self.cells);
        let res = loop {
            let Some(l) = self.peek() else {
                break Ok(());
            };
            if l.indent != depth {
                break Ok(());
            }
            cells.clear();
            split_values(&mut cells, l.text, k.delim);
            if cells.len() != fields.len() {
                break Err(err(
                    l.n,
                    format!(
                        "row has {} values but {} fields were declared",
                        cells.len(),
                        fields.len()
                    ),
                ));
            }
            let mut row = Map::new();
            for (f, s) in fields.iter().zip(&cells) {
                match scalar(s.trim(), l.n, self.float_nums) {
                    Ok(v) => {
                        row.insert(f.clone(), v);
                    }
                    Err(e) => {
                        self.cells = cells;
                        return Err(e);
                    }
                }
            }
            out.push(Value::Object(row));
            self.i += 1;
        };
        self.cells = cells;
        res?;
        self.check_count(k, out.len(), at)?;
        Ok(Value::Array(out))
    }

    /// Models miscount their own output constantly, and the values are the
    /// data while the count restates it -- so only strict mode treats the
    /// disagreement as an error.
    fn check_count(&self, k: &KeySpec<'_>, got: usize, at: Line<'_>) -> Result<(), SyntaxError> {
        if !self.strict || k.count == got as i64 {
            return Ok(());
        }
        Err(err(
            at.n,
            format!("{} declares {} values but has {got}", k.name, k.count),
        ))
    }
}

/// Reads one value: a quoted string, a number, a bool, null, or a bare string.
pub(crate) fn scalar(s: &str, line: usize, float_nums: bool) -> Result<Value, SyntaxError> {
    match s {
        "" => return Ok(Value::String(String::new())),
        "null" => return Ok(Value::Null),
        "true" => return Ok(Value::Bool(true)),
        "false" => return Ok(Value::Bool(false)),
        _ => {}
    }
    if s.as_bytes()[0] == b'"' {
        return unquote(s).map(Value::String).map_err(|m| err(line, m));
    }
    if !could_be_number(s) {
        return Ok(Value::String(s.to_string()));
    }
    if int_literal(s)
        && let Ok(n) = s.parse::<i64>()
    {
        return Ok(if float_nums {
            Value::Float(n as f64)
        } else {
            Value::Int(n)
        });
    }
    match parse_float(s) {
        Some(f) => Ok(Value::Float(f)),
        None => Ok(Value::String(s.to_string())),
    }
}

/// Reads a double-quoted string with the JSON escapes, and nothing else: no
/// single quotes, no backquotes, no Go syntax.
pub(crate) fn unquote(s: &str) -> Result<String, String> {
    if s.len() < 2 || !s.ends_with('"') {
        return Err("string is not closed".into());
    }
    let body = &s[1..s.len() - 1];
    let b = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    let mut run = 0; // start of the current unescaped run
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' {
            i += 1;
            continue;
        }
        out.push_str(&body[run..i]);
        i += 1;
        let Some(&c) = b.get(i) else {
            return Err("string ends in a backslash".into());
        };
        match c {
            b'"' | b'\\' | b'/' => out.push(char::from(c)),
            b'n' => out.push('\n'),
            b't' => out.push('\t'),
            b'r' => out.push('\r'),
            b'b' => out.push('\u{8}'),
            b'f' => out.push('\u{c}'),
            b'u' => {
                if i + 4 >= b.len() {
                    return Err(r"\u needs four hex digits".into());
                }
                let hex = &b[i + 1..i + 5];
                if !hex.iter().all(u8::is_ascii_hexdigit) {
                    return Err(format!(
                        r"\u{} is not four hex digits",
                        String::from_utf8_lossy(hex)
                    ));
                }
                let n = hex.iter().fold(0u32, |n, &h| {
                    n * 16 + char::from(h).to_digit(16).unwrap_or(0)
                });
                // A lone surrogate is not a character; Go writes U+FFFD.
                out.push(char::from_u32(n).unwrap_or('\u{FFFD}'));
                i += 4;
            }
            _ => {
                let ch = body[i..].chars().next().unwrap_or('?');
                return Err(format!("unknown escape \\{ch}"));
            }
        }
        i += 1;
        run = i;
    }
    out.push_str(&body[run..]);
    Ok(out)
}
