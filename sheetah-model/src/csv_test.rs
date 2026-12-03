use crate::csv::{parse, write};
use proptest::prelude::*;

/// The `Display` text of a CSV failure; the session's `error_status` adds the `error: ` prefix.
fn err(message: &str) -> String {
    format!("CSV error: {message}")
}

#[test]
fn parse_reads_plain_records_with_or_without_a_trailing_newline() {
    let expected = vec![
        vec!["a".to_string(), "b".to_string(), "c".to_string()],
        vec!["1".to_string(), "2".to_string(), "3".to_string()],
    ];
    for text in ["a,b,c\r\n1,2,3\r\n", "a,b,c\r\n1,2,3", "a,b,c\n1,2,3\n"] {
        assert_eq!(parse(text).expect("records"), expected, "text {text:?}");
    }
}

#[test]
fn parse_reads_quoted_commas_and_embedded_newlines_as_single_fields() {
    let text = "\"a,b\",\"c\r\nd\",e\n";
    assert_eq!(
        parse(text).expect("records"),
        vec![vec![
            "a,b".to_string(),
            "c\r\nd".to_string(),
            "e".to_string()
        ]]
    );
}

#[test]
fn parse_unescapes_doubled_quotes_inside_quoted_fields() {
    let text = "\"say \"\"hi\"\"\",\"x\"\n";
    assert_eq!(
        parse(text).expect("records"),
        vec![vec!["say \"hi\"".to_string(), "x".to_string()]]
    );
}

#[test]
fn parse_tolerates_quoted_fields_at_every_position() {
    let text = "\"a\",b,\"c,d\",,\"\"\n";
    assert_eq!(
        parse(text).expect("records"),
        vec![vec![
            "a".to_string(),
            "b".to_string(),
            "c,d".to_string(),
            String::new(),
            String::new()
        ]]
    );
}

#[test]
fn parse_treats_a_lone_carriage_return_as_field_data() {
    assert_eq!(
        parse("a\rb").expect("records"),
        vec![vec!["a\rb".to_string()]]
    );
}

#[test]
fn parse_keeps_a_trailing_quoted_empty_field_without_a_terminator() {
    assert_eq!(
        parse("a\r\n\"\"").expect("records"),
        vec![vec!["a".to_string()], vec![String::new()],]
    );
    assert_eq!(
        parse("\"\",\"\"").expect("records"),
        vec![vec![String::new(), String::new()]]
    );
}

#[test]
fn parse_reports_a_lone_carriage_return_after_a_closing_quote() {
    let error = parse("\"a\"\rb").expect_err("data after closing quote");
    assert_eq!(
        error.to_string(),
        err("record 1 has data after a closing quote")
    );
}

#[test]
fn parse_keeps_blank_lines_as_single_empty_fields() {
    assert_eq!(
        parse("a\n\n").expect("records"),
        vec![vec!["a".to_string()], vec![String::new()]]
    );
}

#[test]
fn parse_reads_empty_and_trailing_comma_edge_cases() {
    assert_eq!(parse("").expect("records"), Vec::<Vec<String>>::new());
    assert_eq!(
        parse("a,").expect("records"),
        vec![vec!["a".to_string(), String::new()]]
    );
    assert_eq!(
        parse("a,\n").expect("records"),
        vec![vec!["a".to_string(), String::new()]]
    );
}

#[test]
fn parse_reports_an_unterminated_quoted_field() {
    let error = parse("a,\"unclosed").expect_err("unterminated quote");
    assert_eq!(
        error.to_string(),
        err("unterminated quoted field in record 1")
    );
}

#[test]
fn parse_reports_a_quote_inside_an_unquoted_field() {
    let error = parse("ab\"c").expect_err("quote in unquoted field");
    assert_eq!(
        error.to_string(),
        err("record 1 contains a quote in an unquoted field")
    );
}

#[test]
fn parse_reports_data_after_a_closing_quote() {
    let error = parse("\"a\"b").expect_err("data after closing quote");
    assert_eq!(
        error.to_string(),
        err("record 1 has data after a closing quote")
    );
}

#[test]
fn parse_reports_ragged_records_with_their_row_number() {
    let error = parse("a,b\r\n1\r\n").expect_err("ragged records");
    assert_eq!(error.to_string(), err("record 2 has 1 field; expected 2"));
}

#[test]
fn write_quotes_fields_only_when_required() {
    let records = vec![vec![
        "plain".to_string(),
        "b,c".to_string(),
        "d\"e".to_string(),
        "f\ng".to_string(),
        "h\r\ni".to_string(),
        "j\rk".to_string(),
        String::new(),
    ]];
    let expected = "plain,\"b,c\",\"d\"\"e\",\"f\ng\",\"h\r\ni\",\"j\rk\",\r\n";
    assert_eq!(write(&records), expected);
}

#[test]
fn write_ends_each_record_with_crlf_and_skips_nothing() {
    assert_eq!(write(&[]), "");
    assert_eq!(write(&[vec!["x".to_string()]]), "x\r\n");
    assert_eq!(
        write(&[
            vec!["a".to_string()],
            vec!["b".to_string(), "c".to_string()]
        ]),
        "a\r\nb,c\r\n"
    );
}

#[test]
fn round_trip_reconstructs_nasty_fields_through_write_and_parse() {
    let records = vec![
        vec![
            "a,b".to_string(),
            "say \"hi\"".to_string(),
            "line\nbreak".to_string(),
        ],
        vec![
            "crlf\r\nvalue".to_string(),
            String::new(),
            "  padded  ".to_string(),
        ],
        vec!["true".to_string(), "3".to_string(), "héllo ✨".to_string()],
    ];
    assert_eq!(parse(&write(&records)).expect("records"), records);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn proptest_round_trips_arbitrary_rectangular_records(
        rows in 0usize..5,
        columns in 1usize..5,
        record in proptest::collection::vec(
            proptest::collection::vec(
                proptest::sample::select(vec![
                    String::new(),
                    "a".to_string(),
                    "plain text".to_string(),
                    ",".to_string(),
                    "\"".to_string(),
                    "\n".to_string(),
                    "\r\n".to_string(),
                    "\r".to_string(),
                    "true".to_string(),
                    "3".to_string(),
                    " leading".to_string(),
                ]),
                1..5,
            ),
            0..5,
        ),
    ) {
        // Pad the generated grid into a rectangle; ragged input is a parse error, not a
        // round-trip case.
        let records: Vec<Vec<String>> = (0..rows)
            .map(|row| {
                let mut record = record
                    .get(row)
                    .cloned()
                    .unwrap_or_default();
                record.resize(columns, String::new());
                record
            })
            .collect();
        prop_assert_eq!(parse(&write(&records)).expect("records"), records);
    }
}
