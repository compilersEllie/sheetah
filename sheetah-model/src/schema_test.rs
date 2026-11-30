use crate::error::SheetahError;
use crate::schema::{
    ColumnKind, ColumnSchema, NumberKind, SchemaSource, infer_column, is_blank, parse_for,
    parse_value,
};
use crate::value::{Blank, Value};
use chrono::NaiveDate;
use proptest::prelude::*;
use smol_str::SmolStr;

fn borrow(values: &[Box<dyn Value>]) -> Vec<&dyn Value> {
    values.iter().map(|value| value.as_ref()).collect()
}

#[test]
fn infer_column_chooses_the_narrowest_integer_kind() {
    let values: Vec<Box<dyn Value>> = vec![Box::new(1i8), Box::new(127i8)];
    assert_eq!(
        infer_column(&borrow(&values)),
        ColumnKind::Number(NumberKind::I8)
    );
}

#[test]
fn infer_column_widens_integers_that_do_not_fit() {
    let values: Vec<Box<dyn Value>> = vec![Box::new(127i8), Box::new(128i16)];
    assert_eq!(
        infer_column(&borrow(&values)),
        ColumnKind::Number(NumberKind::I16)
    );
}

#[test]
fn infer_column_keeps_f32_columns_narrow() {
    let values: Vec<Box<dyn Value>> = vec![Box::new(1.5f32), Box::new(2.5f32)];
    assert_eq!(
        infer_column(&borrow(&values)),
        ColumnKind::Number(NumberKind::F32)
    );
}

#[test]
fn infer_column_widens_mixed_integers_and_floats_to_f64() {
    let values: Vec<Box<dyn Value>> = vec![Box::new(1i32), Box::new(2.5f64)];
    assert_eq!(
        infer_column(&borrow(&values)),
        ColumnKind::Number(NumberKind::F64)
    );
}

#[test]
fn infer_column_returns_text_for_empty_or_mixed_families() {
    assert_eq!(infer_column(&[]), ColumnKind::Text);
    let values: Vec<Box<dyn Value>> = vec![Box::new(1i32), Box::new("hello".to_string())];
    assert_eq!(infer_column(&borrow(&values)), ColumnKind::Text);
}

#[test]
fn infer_column_recognises_bools_dates_and_smol_text() {
    let bools: Vec<Box<dyn Value>> = vec![Box::new(true), Box::new(false)];
    assert_eq!(infer_column(&borrow(&bools)), ColumnKind::Bool);

    let date = NaiveDate::from_ymd_opt(2026, 1, 2).expect("valid date");
    let dates: Vec<Box<dyn Value>> = vec![Box::new(date)];
    assert_eq!(infer_column(&borrow(&dates)), ColumnKind::Date);

    let text: Vec<Box<dyn Value>> = vec![Box::new(SmolStr::new("hello"))];
    assert_eq!(infer_column(&borrow(&text)), ColumnKind::Text);
}

#[test]
fn infer_column_falls_back_to_text_when_bool_and_number_are_mixed() {
    let values: Vec<Box<dyn Value>> = vec![Box::new(true), Box::new(1i32)];
    assert_eq!(infer_column(&borrow(&values)), ColumnKind::Text);
}

#[test]
fn infer_column_ignores_blank_values_and_keeps_concrete_width() {
    let values: Vec<Box<dyn Value>> = vec![Box::new(Blank), Box::new(7i32), Box::new(Blank)];
    assert_eq!(
        infer_column(&borrow(&values)),
        ColumnKind::Number(NumberKind::I32)
    );
}

#[test]
fn parse_for_uses_the_requested_number_width() {
    let small = parse_for(ColumnKind::Number(NumberKind::I8), "127").expect("i8 value");
    assert_eq!(small.name(), "integer (i8)");
    assert!(matches!(
        parse_for(ColumnKind::Number(NumberKind::I8), "128"),
        Err(SheetahError::InvalidCellValue { .. })
    ));

    let decimal = parse_for(ColumnKind::Number(NumberKind::F64), "1.5").expect("f64 value");
    assert_eq!(decimal.name(), "decimal (f64)");
}

#[test]
fn parse_for_rejects_integers_outside_sqlite_range() {
    assert!(parse_for(ColumnKind::Number(NumberKind::I128), "9223372036854775807").is_ok());
    assert!(matches!(
        parse_for(ColumnKind::Number(NumberKind::I128), "9223372036854775808"),
        Err(SheetahError::InvalidCellValue { .. })
    ));
}

#[test]
fn parse_for_text_bool_and_date_round_trip() {
    let text = parse_for(ColumnKind::Text, "hello").expect("text value");
    assert_eq!(text.name(), "text");
    assert_eq!(text.to_text(), "hello");

    let boolean = parse_for(ColumnKind::Bool, "true").expect("bool value");
    assert_eq!(boolean.name(), "boolean");
    assert_eq!(boolean.to_text(), "true");
    assert!(parse_for(ColumnKind::Bool, "yes").is_err());

    let date = parse_for(ColumnKind::Date, "2026-01-02").expect("date value");
    assert_eq!(date.name(), "date");
    assert_eq!(date.to_text(), "2026-01-02");
    assert!(parse_for(ColumnKind::Date, "02/01/2026").is_err());
}

#[test]
fn parse_for_blank_is_a_blank_value_for_every_kind() {
    for kind in [
        ColumnKind::Text,
        ColumnKind::Bool,
        ColumnKind::Number(NumberKind::I32),
        ColumnKind::Date,
    ] {
        let value = parse_for(kind, "").expect("blank value");
        assert!(is_blank(value.as_ref()));
        assert_eq!(value.to_text(), "");
    }
}

#[test]
fn parse_value_infers_the_narrowest_candidate_type() {
    assert_eq!(parse_value("true").name(), "boolean");
    assert_eq!(parse_value("42").name(), "integer (i128)");
    assert_eq!(parse_value("1.5").name(), "decimal (f64)");
    assert_eq!(parse_value("2026-01-02").name(), "date");
    assert_eq!(parse_value("hello").name(), "text");
}

#[test]
fn manual_schema_is_never_refined_by_inference() {
    let schema = ColumnSchema::manual(ColumnKind::Text);
    assert_eq!(schema.source, SchemaSource::Manual);
    assert_eq!(
        schema.refined(ColumnKind::Number(NumberKind::I8)),
        ColumnSchema::manual(ColumnKind::Text)
    );
}

#[test]
fn inferred_schema_can_be_refined() {
    let schema = ColumnSchema::default();
    assert_eq!(schema.source, SchemaSource::Inferred);
    assert_eq!(schema.kind, ColumnKind::Text);
    assert_eq!(
        schema.refined(ColumnKind::Number(NumberKind::I8)),
        ColumnSchema {
            kind: ColumnKind::Number(NumberKind::I8),
            source: SchemaSource::Inferred,
        }
    );
}

#[test]
fn column_kind_options_cover_every_supported_type() {
    let labels: Vec<_> = ColumnKind::OPTIONS
        .iter()
        .map(|kind| kind.label())
        .collect();
    assert_eq!(labels[0], "Text");
    assert_eq!(labels[1], "Bool");
    assert_eq!(labels[2], "Number (I8)");
    assert_eq!(labels[9], "Date");
}

#[test]
fn column_schema_compact_label_marks_only_manual_overrides() {
    assert_eq!(
        ColumnSchema {
            kind: ColumnKind::Number(NumberKind::I32),
            source: SchemaSource::Inferred,
        }
        .compact_label(),
        "i32"
    );
    assert_eq!(
        ColumnSchema::manual(ColumnKind::Number(NumberKind::F64)).compact_label(),
        "f64 (manual)"
    );
}

#[test]
fn column_schema_label_describes_kind_and_source() {
    assert_eq!(ColumnSchema::default().label(), "text (inferred)");
    assert_eq!(
        ColumnSchema::manual(ColumnKind::Number(NumberKind::I64)).label(),
        "number(i64, manual)"
    );
}

proptest! {
    #[test]
    fn inferred_integer_kind_can_hold_every_source_value(
        values in prop::collection::vec(-128i64..=127i64, 1..12)
    ) {
        let boxed: Vec<Box<dyn Value>> = values
            .iter()
            .map(|value| Box::new(*value as i64) as Box<dyn Value>)
            .collect();
        prop_assert!(matches!(
            infer_column(&borrow(&boxed)),
            ColumnKind::Number(NumberKind::I8 | NumberKind::I16 | NumberKind::I32 | NumberKind::I64)
        ));
    }
}
