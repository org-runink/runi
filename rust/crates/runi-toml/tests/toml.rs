// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use runi_toml::{Value, parse};

fn err_at(src: &str) -> (usize, usize) {
    let e = parse(src).expect_err("this document should be refused");
    (e.line(), e.column())
}

#[test]
fn reads_the_basic_types() {
    let d = parse(
        r#"
        s = "text"
        i = 42
        f = 3.5
        b = true
        a = [1, 2, 3]
        "#,
    )
    .unwrap();
    assert_eq!(d.get("s").unwrap().as_str(), Some("text"));
    assert_eq!(d.get("i").unwrap().as_integer(), Some(42));
    assert_eq!(d.get("f").unwrap().as_float(), Some(3.5));
    assert_eq!(d.get("b").unwrap().as_bool(), Some(true));
    assert_eq!(d.get("a").unwrap().as_array().unwrap().len(), 3);
}

#[test]
fn an_integer_is_not_a_float() {
    let d = parse("n = 1").unwrap();
    assert_eq!(d.get("n").unwrap().as_integer(), Some(1));
    assert_eq!(
        d.get("n").unwrap().as_float(),
        None,
        "TOML distinguishes 1 from 1.0 and so must we"
    );
}

#[test]
fn keys_keep_the_order_the_document_wrote_them() {
    let d = parse("z = 1\na = 2\nm = 3").unwrap();
    assert_eq!(d.keys().collect::<Vec<_>>(), vec!["z", "a", "m"]);
}

#[test]
fn tables_nest_and_dotted_keys_reach_them() {
    let d = parse(
        r#"
        [server.http]
        port = 8080
        [server.tls]
        on = true
        "#,
    )
    .unwrap();
    assert_eq!(
        d.get_path("server.http.port").unwrap().as_integer(),
        Some(8080)
    );
    assert_eq!(d.get_path("server.tls.on").unwrap().as_bool(), Some(true));
    assert!(d.get_path("server.nope").is_none());
}

#[test]
fn arrays_of_tables_become_arrays_of_tables() {
    let d = parse(
        r#"
        [[model]]
        name = "a"
        [[model]]
        name = "b"
        "#,
    )
    .unwrap();
    let m = d.get("model").unwrap().as_array().unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(
        m[0].as_table().unwrap().get("name").unwrap().as_str(),
        Some("a")
    );
    assert_eq!(
        m[1].as_table().unwrap().get("name").unwrap().as_str(),
        Some("b")
    );
}

#[test]
fn a_key_defined_twice_is_refused_and_points_at_the_first() {
    let (l, _) = err_at("a = 1\na = 2");
    assert_eq!(l, 2);
    let e = parse("a = 1\na = 2").unwrap_err();
    assert!(
        e.message().contains("already defined"),
        "the message should say what went wrong: {}",
        e.message()
    );
    assert!(e.to_string().contains("line 2"), "and where: {e}");
}

#[test]
fn an_inline_table_is_closed_once_written() {
    assert!(parse("a = {b = 1}\n[a.c]\nd = 2").is_err());
    assert!(parse("a = {b = 1}\na.c = 2").is_err());
}

#[test]
fn an_inline_table_stays_on_one_line_and_takes_no_trailing_comma() {
    assert!(parse("a = {b = 1,}").is_err());
    assert!(parse("a = {\n b = 1 }").is_err());
    assert!(parse("a = {b = 1, c = 2}").is_ok());
    assert!(parse("a = {}").is_ok());
}

#[test]
fn appending_with_double_brackets_to_a_plain_table_is_refused() {
    assert!(parse("[a]\nb = 1\n[[a]]\nc = 2").is_err());
}

#[test]
fn strings_in_every_form() {
    let d = parse(
        "basic = \"a\\tb\\u00E9\"\n\
         literal = 'c:\\path\\no\\escape'\n\
         multi = \"\"\"\nline one\nline two\"\"\"\n\
         multil = '''\nraw\n'''\n",
    )
    .unwrap();
    assert_eq!(d.get("basic").unwrap().as_str(), Some("a\tbé"));
    assert_eq!(
        d.get("literal").unwrap().as_str(),
        Some(r"c:\path\no\escape")
    );
    assert_eq!(d.get("multi").unwrap().as_str(), Some("line one\nline two"));
    assert_eq!(d.get("multil").unwrap().as_str(), Some("raw\n"));
}

#[test]
fn a_line_ending_backslash_eats_the_whitespace_after_it() {
    let d = parse("s = \"\"\"a \\\n    b\"\"\"").unwrap();
    assert_eq!(d.get("s").unwrap().as_str(), Some("a b"));
}

#[test]
fn a_multi_line_string_may_hold_up_to_two_quotes() {
    assert_eq!(
        parse("s = \"\"\"a\"\"\"\"\"")
            .unwrap()
            .get("s")
            .unwrap()
            .as_str(),
        Some("a\"\"")
    );
    assert!(
        parse("s = \"\"\"a\"\"\"\"\"\"").is_err(),
        "six quotes in a row is too many"
    );
}

#[test]
fn a_single_line_string_cannot_span_lines() {
    assert!(parse("a = \"b\nc\"").is_err());
    assert!(parse("a = 'b\nc'").is_err());
}

#[test]
fn numbers_in_every_base_and_their_limits() {
    let d = parse(
        r#"
        hex = 0xDEAD_beef
        oct = 0o755
        bin = 0b1010
        big = 9223372036854775807
        neg = -17
        flt = 6.022e23
        "#,
    )
    .unwrap();
    assert_eq!(d.get("hex").unwrap().as_integer(), Some(0xDEAD_BEEF));
    assert_eq!(d.get("oct").unwrap().as_integer(), Some(0o755));
    assert_eq!(d.get("bin").unwrap().as_integer(), Some(0b1010));
    assert_eq!(d.get("big").unwrap().as_integer(), Some(i64::MAX));
    assert_eq!(d.get("neg").unwrap().as_integer(), Some(-17));
    assert_eq!(d.get("flt").unwrap().as_float(), Some(6.022e23));
}

#[test]
fn a_number_that_does_not_fit_is_an_error_not_a_wrap() {
    assert!(parse("n = 9223372036854775808").is_err());
    assert!(
        parse("f = 1e400").is_err(),
        "an overflow must not become infinity"
    );
    assert!(parse("n = 0x10000000000000000").is_err());
    assert!(
        parse("n = +0xff").is_err(),
        "a hex integer cannot carry a sign"
    );
    assert!(parse("n = 01").is_err(), "no leading zeros");
    assert!(parse("n = 1__0").is_err(), "one underscore at a time");
    assert!(
        parse("n = 1.").is_err(),
        "digits on both sides of the point"
    );
}

#[test]
fn the_float_spellings_toml_defines() {
    let d = parse("a = inf\nb = -inf\nc = nan\nd = +1.0").unwrap();
    assert_eq!(d.get("a").unwrap().as_float(), Some(f64::INFINITY));
    assert_eq!(d.get("b").unwrap().as_float(), Some(f64::NEG_INFINITY));
    assert!(d.get("c").unwrap().as_float().unwrap().is_nan());
    assert_eq!(d.get("d").unwrap().as_float(), Some(1.0));
}

#[test]
fn the_four_date_and_time_shapes() {
    let d = parse(
        r#"
        odt = 1979-05-27T07:32:00Z
        odt2 = 1979-05-27T00:32:00-07:00
        ldt = 1979-05-27T07:32:00
        ld = 1979-05-27
        lt = 07:32:00.999999
        "#,
    )
    .unwrap();
    match d.get("odt").unwrap() {
        Value::OffsetDateTime(o) => {
            assert_eq!(o.date.year, 1979);
            assert_eq!(o.offset_minutes, 0);
        }
        other => panic!("expected an offset date-time, got {}", other.type_name()),
    }
    match d.get("odt2").unwrap() {
        Value::OffsetDateTime(o) => assert_eq!(o.offset_minutes, -7 * 60),
        other => panic!("expected an offset date-time, got {}", other.type_name()),
    }
    assert!(matches!(d.get("ldt").unwrap(), Value::DateTime(_)));
    assert!(matches!(d.get("ld").unwrap(), Value::Date(_)));
    match d.get("lt").unwrap() {
        Value::Time(t) => assert_eq!(t.nanosecond, 999_999_000),
        other => panic!("expected a local time, got {}", other.type_name()),
    }
}

#[test]
fn impossible_dates_and_times_are_refused() {
    assert!(parse("d = 2026-02-30").is_err(), "February has no 30th");
    assert!(parse("d = 2026-13-01").is_err(), "there is no month 13");
    assert!(parse("t = 25:00:00").is_err());
    assert!(
        parse("t = 07:32:60").is_err(),
        "a leap second is refused, not rolled over"
    );
    assert!(parse("t = 07:32").is_err(), "v1.0.0 requires seconds");
    assert!(parse("d = 2024-02-29").is_ok(), "2024 is a leap year");
    assert!(parse("d = 2026-02-29").is_err(), "2026 is not");
}

#[test]
fn v1_1_additions_are_not_accepted() {
    assert!(parse(r#"s = "\e""#).is_err(), "\\e is v1.1");
    assert!(parse(r#"s = "\x41""#).is_err(), "\\x is v1.1");
}

#[test]
fn errors_carry_the_line_and_the_column() {
    assert_eq!(err_at("a = 1\nb = \n"), (2, 5));
    assert_eq!(
        err_at("[a\n"),
        (1, 3),
        "the header is unclosed where the ] should be"
    );
    let e = parse("a = 1\nb = @").unwrap_err();
    assert_eq!((e.line(), e.column()), (2, 5));
    assert!(e.to_string().starts_with("toml: "), "{e}");
}

#[test]
fn the_column_counts_characters_not_bytes() {
    // The error is after two multi-byte characters, so a byte count would
    // report a larger column than an editor shows.
    let (line, col) = err_at("s = \"éé\" x");
    assert_eq!(line, 1);
    assert_eq!(col, 10, "é is two bytes but one column");
}

#[test]
fn a_byte_order_mark_is_not_content() {
    let d = parse("\u{feff}a = 1").unwrap();
    assert_eq!(d.get("a").unwrap().as_integer(), Some(1));
}

#[test]
fn comments_and_blank_lines_are_skipped() {
    let d = parse("# leading\n\n  # indented\na = 1 # trailing\n\n").unwrap();
    assert_eq!(d.len(), 1);
    assert_eq!(d.get("a").unwrap().as_integer(), Some(1));
}

#[test]
fn an_empty_document_is_an_empty_table() {
    assert!(parse("").unwrap().is_empty());
    assert!(parse("\n\n# just a comment\n").unwrap().is_empty());
}

#[test]
fn quoted_and_dotted_keys() {
    let d = parse("\"a.b\" = 1\nc.d = 2\n'e f' = 3").unwrap();
    assert_eq!(d.get("a.b").unwrap().as_integer(), Some(1));
    assert_eq!(d.get_path("c.d").unwrap().as_integer(), Some(2));
    assert_eq!(d.get("e f").unwrap().as_integer(), Some(3));
}

#[test]
fn arrays_may_span_lines_and_hold_comments() {
    let d = parse("a = [\n 1, # one\n 2,\n]").unwrap();
    assert_eq!(d.get("a").unwrap().as_array().unwrap().len(), 2);
}

#[test]
fn invalid_utf8_is_refused() {
    assert!(runi_toml::parse_bytes(b"a = \"\xff\"").is_err());
}

#[test]
fn iterating_a_table_yields_document_order() {
    let d = parse("b = 1\na = 2").unwrap();
    let pairs: Vec<&str> = d.iter().map(|(k, _)| k).collect();
    assert_eq!(pairs, vec!["b", "a"]);
    let by_ref: Vec<&str> = (&d).into_iter().map(|(k, _)| k).collect();
    assert_eq!(by_ref, vec!["b", "a"]);
}
