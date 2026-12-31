// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Numbers as Go reads and writes them. Whether a bare cell is a number is
//! decided by what Go's strconv.ParseFloat accepts -- hex floats, underscores,
//! the Inf and NaN spellings, and an out-of-range value counting as NOT a
//! number -- and a float is written with encoding/json's digits. Both differ
//! from Rust's own parse and Display at the edges, and the edges are where a
//! cell either round-trips or silently changes type.

/// What Go's `strconv.ParseFloat(s, 64)` returns when its error is nil.
pub(crate) fn parse_float(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    if let Some((v, n)) = special(b) {
        return (n == b.len()).then_some(v);
    }
    let r = read_float(b)?;
    if r.end != b.len() {
        return None;
    }
    if r.hex {
        return atof_hex(r.mantissa, r.exp, r.neg, r.trunc);
    }
    // The syntax is Go's; the conversion is Rust's correctly rounded one, over
    // the same digits with the separators taken out. Go reports a value that
    // rounds to infinity as a range error, and so does this.
    let f = if r.underscores {
        let clean: String = s.chars().filter(|&c| c != '_').collect();
        clean.parse::<f64>().ok()?
    } else {
        s.parse::<f64>().ok()?
    };
    f.is_finite().then_some(f)
}

/// `strconv.ParseFloat(s, 32)` for the decimal text encoding/json and
/// strconv.FormatInt produce: correctly rounded to float32, and a value beyond
/// float32's range is an error, as Go's ErrRange is.
pub(crate) fn parse_float32_decimal(s: &str) -> Option<f32> {
    let f = s.parse::<f32>().ok()?;
    f.is_finite().then_some(f)
}

/// Go's `special`: the Inf and NaN spellings. NaN takes no sign.
fn special(s: &[u8]) -> Option<(f64, usize)> {
    let first = *s.first()?;
    let (sign, nsign, rest) = match first {
        b'+' => (1.0, 1, &s[1..]),
        b'-' => (-1.0, 1, &s[1..]),
        b'i' | b'I' => (1.0, 0, s),
        b'n' | b'N' => {
            return (prefix_len_ignore_case(s, b"nan") == 3).then_some((f64::NAN, 3));
        }
        _ => return None,
    };
    let mut n = prefix_len_ignore_case(rest, b"infinity");
    if 3 < n && n < 8 {
        n = 3;
    }
    (n == 3 || n == 8).then_some((sign * f64::INFINITY, nsign + n))
}

fn prefix_len_ignore_case(s: &[u8], prefix: &[u8]) -> usize {
    s.iter()
        .zip(prefix)
        .take_while(|(a, b)| a.to_ascii_lowercase() == **b)
        .count()
}

struct Read {
    mantissa: u64,
    exp: i64,
    neg: bool,
    trunc: bool,
    hex: bool,
    underscores: bool,
    end: usize,
}

/// Go's `readFloat`: the syntax ParseFloat accepts, and for a hex float the
/// mantissa and binary exponent. Returns None where Go's ok is false.
fn read_float(s: &[u8]) -> Option<Read> {
    let mut i = 0;
    let mut neg = false;
    let mut underscores = false;
    match s.first()? {
        b'+' => i += 1,
        b'-' => {
            i += 1;
            neg = true;
        }
        _ => {}
    }
    let mut base: u64 = 10;
    let mut max_mant_digits = 19;
    let mut exp_char = b'e';
    let mut hex = false;
    if i + 2 < s.len() && s[i] == b'0' && s[i + 1].eq_ignore_ascii_case(&b'x') {
        base = 16;
        max_mant_digits = 16;
        i += 2;
        exp_char = b'p';
        hex = true;
    }
    let mut sawdot = false;
    let mut sawdigits = false;
    let mut nd: i64 = 0;
    let mut nd_mant: i64 = 0;
    let mut dp: i64 = 0;
    let mut mantissa: u64 = 0;
    let mut trunc = false;
    while i < s.len() {
        let c = s[i];
        let lc = c.to_ascii_lowercase();
        if c == b'_' {
            underscores = true;
        } else if c == b'.' {
            if sawdot {
                break;
            }
            sawdot = true;
            dp = nd;
        } else if c.is_ascii_digit() {
            sawdigits = true;
            if c == b'0' && nd == 0 {
                dp -= 1;
                i += 1;
                continue;
            }
            nd += 1;
            if nd_mant < max_mant_digits {
                mantissa = mantissa * base + u64::from(c - b'0');
                nd_mant += 1;
            } else if c != b'0' {
                trunc = true;
            }
        } else if base == 16 && (b'a'..=b'f').contains(&lc) {
            sawdigits = true;
            nd += 1;
            if nd_mant < max_mant_digits {
                mantissa = mantissa * 16 + u64::from(lc - b'a' + 10);
                nd_mant += 1;
            } else {
                trunc = true;
            }
        } else {
            break;
        }
        i += 1;
    }
    if !sawdigits {
        return None;
    }
    if !sawdot {
        dp = nd;
    }
    if base == 16 {
        dp *= 4;
        nd_mant *= 4;
    }
    if i < s.len() && s[i].to_ascii_lowercase() == exp_char {
        i += 1;
        if i >= s.len() {
            return None;
        }
        let mut esign = 1;
        match s[i] {
            b'+' => i += 1,
            b'-' => {
                i += 1;
                esign = -1;
            }
            _ => {}
        }
        if i >= s.len() || !s[i].is_ascii_digit() {
            return None;
        }
        let mut e: i64 = 0;
        while i < s.len() && (s[i].is_ascii_digit() || s[i] == b'_') {
            if s[i] == b'_' {
                underscores = true;
            } else if e < 10000 {
                e = e * 10 + i64::from(s[i] - b'0');
            }
            i += 1;
        }
        dp += e * esign;
    } else if base == 16 {
        return None; // a hex float must have an exponent
    }
    let exp = if mantissa != 0 { dp - nd_mant } else { 0 };
    if underscores && !underscore_ok(&s[..i]) {
        return None;
    }
    Some(Read {
        mantissa,
        exp,
        neg,
        trunc,
        hex,
        underscores,
        end: i,
    })
}

/// Go's `underscoreOK`: an underscore only between digits (a base prefix
/// counts as a digit).
fn underscore_ok(s: &[u8]) -> bool {
    let mut s = s;
    if let Some(b'-' | b'+') = s.first() {
        s = &s[1..];
    }
    let mut saw = b'^';
    let mut i = 0;
    let mut hex = false;
    if s.len() >= 2 && s[0] == b'0' && matches!(s[1].to_ascii_lowercase(), b'b' | b'o' | b'x') {
        i = 2;
        saw = b'0';
        hex = s[1].eq_ignore_ascii_case(&b'x');
    }
    while i < s.len() {
        let c = s[i];
        if c.is_ascii_digit() || hex && (b'a'..=b'f').contains(&c.to_ascii_lowercase()) {
            saw = b'0';
        } else if c == b'_' {
            if saw != b'0' {
                return false;
            }
            saw = b'_';
        } else {
            if saw == b'_' {
                return false;
            }
            saw = b'!';
        }
        i += 1;
    }
    saw != b'_'
}

/// Go's `atofHex` for float64: round half to even on the two bits below the
/// mantissa, denormalise towards zero, and report overflow as an error.
fn atof_hex(mut mantissa: u64, exp: i64, neg: bool, trunc: bool) -> Option<f64> {
    const MANTBITS: u32 = 52;
    const EXPBITS: u32 = 11;
    const BIAS: i64 = -1023;
    let max_exp = (1i64 << EXPBITS) + BIAS - 2;
    let min_exp = BIAS + 1;
    let mut exp = exp + i64::from(MANTBITS);

    while mantissa != 0 && mantissa >> (MANTBITS + 2) == 0 {
        mantissa <<= 1;
        exp -= 1;
    }
    if trunc {
        mantissa |= 1;
    }
    while mantissa >> (1 + MANTBITS + 2) != 0 {
        mantissa = (mantissa >> 1) | (mantissa & 1);
        exp += 1;
    }
    while mantissa > 1 && exp < min_exp - 2 {
        mantissa = (mantissa >> 1) | (mantissa & 1);
        exp += 1;
    }
    let mut round = mantissa & 3;
    mantissa >>= 2;
    round |= mantissa & 1;
    exp += 2;
    if round == 3 {
        mantissa += 1;
        if mantissa == 1 << (1 + MANTBITS) {
            mantissa >>= 1;
            exp += 1;
        }
    }
    if mantissa >> MANTBITS == 0 {
        exp = BIAS;
    }
    if exp > max_exp {
        return None; // infinity, and Go's range error
    }
    let mut bits = mantissa & ((1 << MANTBITS) - 1);
    bits |= (((exp - BIAS) as u64) & ((1 << EXPBITS) - 1)) << MANTBITS;
    if neg {
        bits |= 1 << 63;
    }
    Some(f64::from_bits(bits))
}

/// Whether s even begins like a number: a cheap filter in front of
/// parse_float. It may say yes to something that is not a number; it must
/// never say no to something that is.
pub(crate) fn could_be_number(s: &str) -> bool {
    let Some(&c) = s.as_bytes().first() else {
        return false;
    };
    if c == b'+' || c == b'-' || c == b'.' || c.is_ascii_digit() {
        return true;
    }
    // Infinity and NaN are numbers to ParseFloat, but only in their exact
    // spellings; a table of paths starting with i or n must not reach the
    // parser.
    match c {
        b'i' | b'I' | b'n' | b'N' => match s.len() {
            3 => s.eq_ignore_ascii_case("inf") || s.eq_ignore_ascii_case("nan"),
            8 => s.eq_ignore_ascii_case("infinity"),
            _ => false,
        },
        _ => false,
    }
}

/// Whether s is an optional sign and then only digits: the complete set of
/// strings Go's ParseInt accepts in base 10.
pub(crate) fn int_literal(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = match b.first() {
        Some(b'+' | b'-') => &b[1..],
        _ => b,
    };
    !digits.is_empty() && digits.iter().all(u8::is_ascii_digit)
}

/// encoding/json's float formatting, byte for byte: the shortest digits that
/// read back to the same value, switching to an exponent below 1e-6 and from
/// 1e21, with a negative exponent's leading zero removed. It keeps json's "-0".
pub(crate) fn push_json_float(out: &mut String, f: f64, bits32: bool) {
    use std::fmt::Write;
    let abs = f.abs();
    let exp_form = abs != 0.0
        && if bits32 {
            (abs as f32) < 1e-6 || (abs as f32) >= 1e21
        } else {
            !(1e-6..1e21).contains(&abs)
        };
    if !exp_form {
        if f == 0.0 && f.is_sign_negative() {
            out.push_str("-0");
        } else if bits32 {
            let _ = write!(out, "{}", f as f32);
        } else {
            let _ = write!(out, "{f}");
        }
        return;
    }
    // Rust writes "1.5e-7" and "1e21"; Go writes "1.5e-07" and "1e+21", and
    // json then trims a single-digit negative exponent's zero: "1.5e-7".
    let mut tmp = String::new();
    if bits32 {
        let _ = write!(tmp, "{:e}", f as f32);
    } else {
        let _ = write!(tmp, "{f:e}");
    }
    let (mant, exp) = tmp.split_once('e').unwrap_or((&tmp, "0"));
    out.push_str(mant);
    out.push('e');
    match exp.strip_prefix('-') {
        Some(d) => {
            out.push('-');
            out.push_str(d);
        }
        None => {
            out.push('+');
            if exp.len() < 2 {
                out.push('0');
            }
            out.push_str(exp);
        }
    }
}

/// The TOON spec's canonical number: encoding/json's digits, except -0 is 0.
pub(crate) fn push_canonical_float(out: &mut String, f: f64, bits32: bool) {
    if f == 0.0 {
        out.push('0');
    } else {
        push_json_float(out, f, bits32);
    }
}

/// strconv.FormatFloat(f, 'g', -1, _) for the values no number spells.
pub(crate) fn non_finite_text(f: f64) -> &'static str {
    if f.is_nan() {
        "NaN"
    } else if f > 0.0 {
        "+Inf"
    } else {
        "-Inf"
    }
}

/// The number as encoding/json would have written it.
pub(crate) fn json_text(f: f64) -> String {
    let mut s = String::new();
    push_json_float(&mut s, f, false);
    s
}

/// Whether s is a JSON number literal (encoding/json's isValidNumber).
pub(crate) fn is_json_number(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    if b.first() == Some(&b'-') {
        i += 1;
    }
    match b.get(i) {
        Some(b'0') => i += 1,
        Some(b'1'..=b'9') => {
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        _ => return false,
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        if !b.get(i).is_some_and(u8::is_ascii_digit) {
            return false;
        }
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    if let Some(b'e' | b'E') = b.get(i) {
        i += 1;
        if let Some(b'+' | b'-') = b.get(i) {
            i += 1;
        }
        if !b.get(i).is_some_and(u8::is_ascii_digit) {
            return false;
        }
        while b.get(i).is_some_and(u8::is_ascii_digit) {
            i += 1;
        }
    }
    i == b.len()
}
