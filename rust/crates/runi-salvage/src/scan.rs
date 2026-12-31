// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The scanner: every top-level balanced value in a text, in one pass.

/// One balanced candidate and where it was found, so a caller can report a
/// position or slice the surrounding text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Value<'a> {
    /// The candidate, `text[start..end]`.
    pub json: &'a str,
    /// Byte offset of the opening bracket.
    pub start: usize,
    /// Byte offset just past the closing bracket.
    pub end: usize,
}

/// The offset of the next `c` at or after `i`, or `s.len()` if there is none
/// — a "nothing left" that stays greater than every index.
pub(crate) fn index_from(s: &str, c: u8, i: usize) -> usize {
    // str::find on an ASCII char is a memchr; i is always just past an
    // ASCII byte (or 0), so it is a char boundary.
    match s.get(i..).and_then(|t| t.find(char::from(c))) {
        Some(k) => i + k,
        None => s.len(),
    }
}

/// The offset just past the quote that closes the string whose contents
/// begin at `i`, or `None` if it is never closed. A quote closes the string
/// when an even number of backslashes immediately precedes it.
pub(crate) fn end_of_string(text: &str, mut i: usize) -> Option<usize> {
    let s = text.as_bytes();
    while i < s.len() {
        let q = index_from(text, b'"', i);
        if q == s.len() {
            return None;
        }
        let mut b = q;
        while b > i && s[b - 1] == b'\\' {
            b -= 1;
        }
        if (q - b).is_multiple_of(2) {
            return Some(q + 1);
        }
        i = q + 1;
    }
    None
}

/// [`scan`](crate::scan), reporting each value to `yield_` as it is found
/// instead of building a vector. `yield_` returning false ends the walk;
/// the truncation flag is then only what was seen so far.
///
/// Outside every value the only byte that changes anything is an opening
/// bracket, so it jumps to the next one rather than looking at each byte of
/// the prose, and inside a string literal it jumps to the closing quote the
/// same way. Quotes in the prose around values are counted, not entered:
/// their parity reports a reply that stops inside a quotation.
pub(crate) fn scan_values<'a>(text: &'a str, mut yield_: impl FnMut(Value<'a>) -> bool) -> bool {
    let s = text.as_bytes();
    let mut stack = Stack::default();
    let mut truncated = false;

    let mut start = 0usize;
    let mut loose_quotes = 0usize;
    let (mut next_obj, mut next_arr) = (index_from(text, b'{', 0), index_from(text, b'[', 0));

    let mut i = 0;
    while i < s.len() {
        if stack.len == 0 {
            if next_obj < i {
                next_obj = index_from(text, b'{', i);
            }
            if next_arr < i {
                next_arr = index_from(text, b'[', i);
            }
            let j = next_obj.min(next_arr);
            loose_quotes += text[i..j].matches('"').count();
            if j == s.len() {
                break;
            }
            start = j;
            stack.push(s[j]);
            i = j + 1;
            continue;
        }
        match s[i] {
            b'"' => match end_of_string(text, i + 1) {
                Some(e) => i = e,
                // The string never closes, so nothing further can close the
                // value that is still open; the open stack reports it.
                None => i = s.len(),
            },
            c @ (b'{' | b'[') => {
                stack.push(c);
                i += 1;
            }
            c @ (b'}' | b']') => {
                let want = if stack.top() == b'[' { b']' } else { b'}' };
                if c != want {
                    // Mismatched nesting, as in {"a": [}]}: abandon the
                    // whole region rather than guess which bracket was meant.
                    stack.clear();
                    truncated = true;
                    i += 1;
                    continue;
                }
                stack.pop();
                i += 1;
                if stack.len == 0 {
                    let v = Value {
                        json: &text[start..i],
                        start,
                        end: i,
                    };
                    if !yield_(v) {
                        return truncated;
                    }
                }
            }
            _ => i += 1,
        }
    }
    // Anything still open was never closed; its contents are not emitted.
    if stack.len > 0 || loose_quotes % 2 == 1 {
        truncated = true;
    }
    truncated
}

/// The open brackets, outermost first. Replies nest a handful deep, so the
/// stack lives in the caller's frame until it is deeper than that.
#[derive(Default)]
struct Stack {
    inline: [u8; 16],
    spill: Vec<u8>,
    len: usize,
}

impl Stack {
    fn push(&mut self, c: u8) {
        if self.len < self.inline.len() {
            self.inline[self.len] = c;
        } else {
            self.spill.push(c);
        }
        self.len += 1;
    }
    fn top(&self) -> u8 {
        if self.len <= self.inline.len() {
            self.inline[self.len - 1]
        } else {
            self.spill[self.len - 1 - self.inline.len()]
        }
    }
    fn pop(&mut self) {
        self.len -= 1;
        if self.len >= self.inline.len() {
            self.spill.pop();
        }
    }
    fn clear(&mut self) {
        self.len = 0;
        self.spill.clear();
    }
}
