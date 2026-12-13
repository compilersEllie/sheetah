use crate::error::SheetahError;
use crate::schema::{
    ColumnKind, ColumnSchema, NumberKind, SchemaSource, infer_column, is_blank, parse_for,
    parse_value,
};
use crate::value::{Blank, Value};
use proptest::prelude::*;
use smol_str::SmolStr;
use time::Date;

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

    let date = Date::from_calendar_date(2026, time::Month::January, 2).expect("valid date");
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
fn infer_column_treats_formula_cells_as_derived_data() {
    use crate::value::FormulaValue;

    // A numeric column stays numeric even when it holds formula cells.
    let values: Vec<Box<dyn Value>> = vec![
        Box::new(1i32),
        Box::new(FormulaValue {
            text: "=A1*2".to_string(),
            cached: Some(Box::new(2i32)),
        }),
        Box::new(3i32),
    ];
    assert_eq!(
        infer_column(&borrow(&values)),
        ColumnKind::Number(NumberKind::I32)
    );

    // A column of only formulas infers like an empty one.
    let formulas: Vec<Box<dyn Value>> = vec![
        Box::new(FormulaValue {
            text: "=1+2".to_string(),
            cached: Some(Box::new(3i32)),
        }),
        Box::new(Blank),
    ];
    assert_eq!(infer_column(&borrow(&formulas)), ColumnKind::Text);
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
fn schema_enum_storage_names_and_labels_cover_all_variants() {
    let numbers = [
        NumberKind::I8,
        NumberKind::I16,
        NumberKind::I32,
        NumberKind::I64,
        NumberKind::I128,
        NumberKind::F32,
        NumberKind::F64,
    ];
    for kind in numbers {
        let name = kind.as_str();
        assert_eq!(NumberKind::from_storage(name), Some(kind));
        assert_eq!(
            ColumnKind::from_parts("number", Some(name)),
            Some(ColumnKind::Number(kind))
        );
    }
    assert_eq!(NumberKind::from_storage("i256"), None);
    assert_eq!(ColumnKind::from_parts("number", None), None);
    assert_eq!(ColumnKind::from_parts("bool", None), Some(ColumnKind::Bool));
    assert_eq!(ColumnKind::from_parts("unknown", None), None);
    assert_eq!(ColumnKind::Text.number_kind(), None);
    assert_eq!(
        ColumnKind::Number(NumberKind::F32).number_kind(),
        Some(NumberKind::F32)
    );
    assert_eq!(ColumnKind::Date.sqlite_affinity(), "TEXT");
    assert_eq!(ColumnKind::Bool.sqlite_affinity(), "INTEGER");
    assert_eq!(
        ColumnKind::Number(NumberKind::F64).sqlite_affinity(),
        "REAL"
    );
    assert_eq!(
        ColumnKind::Number(NumberKind::I8).sqlite_affinity(),
        "INTEGER"
    );

    assert_eq!(SchemaSource::Inferred.as_str(), "inferred");
    assert_eq!(
        SchemaSource::from_storage("manual"),
        Some(SchemaSource::Manual)
    );
    assert_eq!(SchemaSource::from_storage("unknown"), None);

    assert_eq!(ColumnSchema::default().compact_label(), "text");
    assert_eq!(
        ColumnSchema {
            kind: ColumnKind::Bool,
            source: SchemaSource::Inferred,
        }
        .compact_label(),
        "bool"
    );
    assert_eq!(
        ColumnSchema::manual(ColumnKind::Date).compact_label(),
        "date (manual)"
    );
}

#[test]
fn parse_for_handles_width_limits_and_non_finite_numbers() {
    assert_eq!(
        parse_for(ColumnKind::Number(NumberKind::F32), "1.5")
            .expect("f32 value")
            .name(),
        "decimal (f32)"
    );
    for text in ["NaN", "inf", "-inf"] {
        assert!(parse_for(ColumnKind::Number(NumberKind::F32), text).is_err());
        assert!(parse_for(ColumnKind::Number(NumberKind::F64), text).is_err());
    }
    assert!(parse_for(ColumnKind::Number(NumberKind::I16), "32768").is_err());
    assert!(parse_for(ColumnKind::Number(NumberKind::I64), "9223372036854775808").is_err());
}

#[test]
fn infer_column_handles_f64_only_and_i128_columns() {
    let floats: Vec<Box<dyn Value>> = vec![Box::new(1.5f64), Box::new(2.5f64)];
    assert_eq!(
        infer_column(&borrow(&floats)),
        ColumnKind::Number(NumberKind::F64)
    );

    let wide: Vec<Box<dyn Value>> = vec![Box::new(i128::MAX), Box::new(1i128)];
    assert_eq!(
        infer_column(&borrow(&wide)),
        ColumnKind::Number(NumberKind::I128)
    );
}

proptest! {
    #[test]
    fn inferred_integer_kind_can_hold_every_source_value(
        values in prop::collection::vec(-128i64..=127i64, 1..12)
    ) {
        let boxed: Vec<Box<dyn Value>> = values
            .iter()
            .map(|value| Box::new(*value) as Box<dyn Value>)
            .collect();
        prop_assert!(matches!(
            infer_column(&borrow(&boxed)),
            ColumnKind::Number(NumberKind::I8 | NumberKind::I16 | NumberKind::I32 | NumberKind::I64)
        ));
    }
}

#[test]
fn note_references_parse_and_infer_as_a_note_column() {
    use crate::note::NoteUid;
    use crate::reference::NoteRef;
    use crate::value::{Blank, Value};

    let uid = NoteUid::from_u128(11);
    let values: Vec<Box<dyn Value>> = vec![Box::new(NoteRef::new(uid)), Box::new(Blank)];
    let refs: Vec<&dyn Value> = values.iter().map(|value| value.as_ref()).collect();
    assert_eq!(infer_column(&refs), ColumnKind::Note);

    let parsed = parse_value(&uid.to_string());
    assert_eq!(parsed.name(), "note reference");
    assert_eq!(parsed.to_text(), uid.to_string());

    assert_eq!(
        parse_for(ColumnKind::Note, &uid.to_string())
            .expect("parse note ref")
            .to_text(),
        uid.to_string()
    );
    assert!(parse_for(ColumnKind::Note, "not-a-uid").is_err());
}
