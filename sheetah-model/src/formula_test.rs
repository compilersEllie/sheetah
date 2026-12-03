//! Unit tests for formula parsing and evaluation. The session tests in `session.rs` cover
//! recalculation, cycles, and persistence; everything pure lives here.

#[cfg(test)]
mod tests {
    use crate::formula::numeric_value;
    use crate::formula::{
        CIRCULAR_REFERENCE, CellRef, CellValue, Formula, FormulaReference, dependency_order,
        error_marker, evaluate, is_stored_formula, number_text, parse_formula, references,
    };
    use smol_str::SmolStr;
    use std::collections::HashMap;

    const BOUNDS: (u32, u32) = (3, 3);

    fn resolver(cells: &HashMap<CellRef, CellValue>) -> impl Fn(CellRef) -> CellValue + '_ {
        move |cell| cells.get(&cell).cloned().unwrap_or(CellValue::Blank)
    }

    fn eval_with(
        text: &str,
        bounds: (u32, u32),
        cells: &HashMap<CellRef, CellValue>,
    ) -> std::result::Result<f64, String> {
        evaluate(
            &parse_formula(text).expect("parseable formula"),
            bounds,
            &resolver(cells),
        )
    }

    fn eval(text: &str, cells: &HashMap<CellRef, CellValue>) -> std::result::Result<f64, String> {
        eval_with(text, BOUNDS, cells)
    }

    fn numbers(cells: &[(u32, u32, f64)]) -> HashMap<CellRef, CellValue> {
        cells
            .iter()
            .map(|&(column, row, value)| ((column, row), CellValue::Number(value)))
            .collect()
    }

    #[test]
    fn parse_formula_requires_a_leading_equals() {
        assert!(parse_formula("1+2").is_err());
        assert!(parse_formula("").is_err());
        assert!(parse_formula("=1+2").is_ok());
    }

    #[test]
    fn multiplication_and_division_bind_before_addition_and_subtraction() {
        let blank = HashMap::new();
        assert_eq!(eval("=2+3*4", &blank), Ok(14.0));
        assert_eq!(eval("=2*3+4", &blank), Ok(10.0));
        assert_eq!(eval("=2*3-4/2", &blank), Ok(4.0));
        // Left association within one precedence level.
        assert_eq!(eval("=10-2-3", &blank), Ok(5.0));
        assert_eq!(eval("=8/4/2", &blank), Ok(1.0));
    }

    #[test]
    fn parentheses_override_precedence() {
        let blank = HashMap::new();
        assert_eq!(eval("=(2+3)*4", &blank), Ok(20.0));
        assert_eq!(eval("=((1+2)*(3+4))", &blank), Ok(21.0));
        assert_eq!(eval("=2*(3+4)", &blank), Ok(14.0));
    }

    #[test]
    fn decimals_and_whitespace_are_supported() {
        let blank = HashMap::new();
        assert_eq!(eval("=2.5*2", &blank), Ok(5.0));
        assert_eq!(eval("= 1 + 2 ", &blank), Ok(3.0));
        assert_eq!(eval("=( 1+2 )*2", &blank), Ok(6.0));
    }

    #[test]
    fn parse_failures_report_the_reason() {
        for text in [
            "=1+",
            "=(1",
            "=1 2",
            "=-1",
            "=A",
            "=A0",
            "=A1:",
            "=FOO(A1:A2)",
            "=SUM(A1)",
            "=SUM(A:B2)",
            "=1..2",
            "=1.",
            "=)",
            "==1",
        ] {
            let error = parse_formula(text).unwrap_err();
            assert!(
                error.starts_with("invalid formula:"),
                "{text} produced {error:?}"
            );
        }
    }

    #[test]
    fn division_by_zero_is_an_eval_error() {
        let blank = HashMap::new();
        assert_eq!(eval("=1/0", &blank), Err("division by zero".to_string()));
        assert_eq!(
            eval("=5/(2-2)", &blank),
            Err("division by zero".to_string())
        );
    }

    #[test]
    fn arithmetic_that_overflows_errors_instead_of_producing_infinity() {
        let blank = HashMap::new();
        let huge = "9".repeat(160);
        assert_eq!(
            eval(&format!("={huge}*{huge}"), &blank),
            Err("number is too large".to_string())
        );
        // The literal itself is parseable because f64 can hold it.
        assert!(parse_formula(&format!("={huge}")).is_ok());
    }

    #[test]
    fn blank_and_out_of_bounds_references_evaluate_as_zero() {
        let blank = HashMap::new();
        assert_eq!(eval("=A1+1", &blank), Ok(1.0));
        // Z9 is outside the 3x3 bounds.
        assert_eq!(eval("=Z9+1", &blank), Ok(1.0));
    }

    #[test]
    fn references_read_numbers_and_reject_other_values() {
        let mut cells = numbers(&[(0, 0, 2.5)]);
        assert_eq!(eval("=A1*2", &cells), Ok(5.0));

        cells.insert((0, 1), CellValue::NonNumeric);
        assert_eq!(
            eval("=A2+1", &cells),
            Err("reference to non-number cell".to_string())
        );

        cells.insert((0, 2), CellValue::Error("division by zero".to_string()));
        assert_eq!(eval("=A3+1", &cells), Err("division by zero".to_string()));
    }

    #[test]
    fn aggregates_sum_count_average_min_and_max_over_ranges() {
        // A1=1, A2=2, A3 blank, B1=4, B2 text, B3 blank.
        let mut cells = numbers(&[(0, 0, 1.0), (0, 1, 2.0), (1, 0, 4.0)]);
        cells.insert((1, 1), CellValue::NonNumeric);
        assert_eq!(eval("=SUM(A1:B3)", &cells), Ok(7.0));
        assert_eq!(eval("=COUNT(A1:B3)", &cells), Ok(4.0));
        assert_eq!(eval("=AVG(A1:B3)", &cells), Ok(7.0 / 3.0));
        assert_eq!(eval("=MIN(A1:B3)", &cells), Ok(1.0));
        assert_eq!(eval("=MAX(A1:B3)", &cells), Ok(4.0));
    }

    #[test]
    fn aggregates_handle_blank_only_and_error_ranges() {
        let mut cells: HashMap<CellRef, CellValue> = HashMap::new();
        assert_eq!(eval("=SUM(A1:B2)", &cells), Ok(0.0));
        assert_eq!(eval("=COUNT(A1:B2)", &cells), Ok(0.0));
        for text in ["=AVG(A1:B2)", "=MIN(A1:B2)", "=MAX(A1:B2)"] {
            assert_eq!(eval(text, &cells), Err("no numbers in range".to_string()));
        }

        cells.insert((0, 0), CellValue::Error("circular reference".to_string()));
        for text in ["=SUM(A1:B2)", "=COUNT(A1:B2)", "=AVG(A1:B2)"] {
            assert_eq!(eval(text, &cells), Err("circular reference".to_string()));
        }
    }

    #[test]
    fn ranges_clamp_to_the_grid_bounds() {
        // Only A1 (0,0) and B2 (1,1) are inside a 2x2 grid; C3 and beyond are blank.
        let cells = numbers(&[(0, 0, 1.0), (1, 1, 2.0), (2, 2, 100.0)]);
        assert_eq!(eval_with("=SUM(A1:C3)", (2, 2), &cells), Ok(3.0));
        assert_eq!(eval_with("=COUNT(A1:C3)", (2, 2), &cells), Ok(2.0));
        // An entirely out-of-bounds range reads as blank.
        assert_eq!(eval_with("=SUM(D4:D9)", (2, 2), &cells), Ok(0.0));
        // Empty grids never resolve anything.
        assert_eq!(eval_with("=SUM(A1:C3)", (0, 0), &cells), Ok(0.0));
    }

    #[test]
    fn functions_and_references_are_case_insensitive() {
        let cells = numbers(&[(0, 0, 1.0), (0, 1, 2.0)]);
        assert_eq!(eval("=sum(a1:a2)", &cells), Ok(3.0));
        assert_eq!(eval("=a1+b1", &cells), Ok(1.0));
        assert_eq!(eval("=Avg(A1:A2)", &cells), Ok(1.5));
    }

    #[test]
    fn range_corners_are_normalized_at_parse_time() {
        let cells = numbers(&[(0, 0, 1.0), (1, 1, 2.0)]);
        assert_eq!(eval("=SUM(A1:B2)", &cells), eval("=SUM(B2:A1)", &cells));
        assert_eq!(eval("=SUM(B2:A1)", &cells), Ok(3.0));
    }

    #[test]
    fn references_lists_every_cell_and_range_a_formula_reads() {
        let formula = parse_formula("=A1+SUM(B1:B2)*C3").expect("parseable formula");
        assert_eq!(
            references(&formula),
            vec![
                FormulaReference::Cell((0, 0)),
                FormulaReference::Range((1, 0), (1, 1)),
                FormulaReference::Cell((2, 2)),
            ]
        );
        assert_eq!(
            references(&Formula::Number(1.0)),
            Vec::<FormulaReference>::new()
        );
    }

    #[test]
    fn number_text_renders_whole_numbers_without_a_decimal_point() {
        assert_eq!(number_text(2.0), "2");
        assert_eq!(number_text(2.5), "2.5");
        assert_eq!(number_text(0.0), "0");
    }

    #[test]
    fn is_stored_formula_matches_leading_equals_and_parsability() {
        assert!(is_stored_formula("=1+2"));
        assert!(is_stored_formula("=SUM(A1:A2)"));
        assert!(!is_stored_formula("1+2"));
        assert!(!is_stored_formula("=1+"));
        assert!(!is_stored_formula(""));
    }

    #[test]
    fn numeric_value_extracts_every_number_kind_and_rejects_the_rest() {
        assert_eq!(numeric_value(&3i8), Some(3.0));
        assert_eq!(numeric_value(&3i16), Some(3.0));
        assert_eq!(numeric_value(&3i32), Some(3.0));
        assert_eq!(numeric_value(&3i64), Some(3.0));
        assert_eq!(numeric_value(&3i128), Some(3.0));
        assert_eq!(numeric_value(&1.5f32), Some(1.5));
        assert_eq!(numeric_value(&1.5f64), Some(1.5));
        assert_eq!(numeric_value(&true), None);
        assert_eq!(numeric_value(&SmolStr::new("3")), None);
        assert_eq!(numeric_value(&crate::value::Blank), None);
    }

    #[test]
    fn error_markers_prefix_the_detail_for_cells_and_status_lines() {
        assert_eq!(
            error_marker(CIRCULAR_REFERENCE),
            "error: circular reference"
        );
        assert_eq!(error_marker("division by zero"), "error: division by zero");
    }

    #[test]
    fn dependency_order_puts_read_cells_first_and_cycles_last() {
        use crate::formula::FormulaCell;

        fn cell(column: u32, row: u32, text: &str) -> FormulaCell {
            FormulaCell {
                pos: (column, row),
                formula: parse_formula(text).expect("parseable formula"),
            }
        }

        // B1 reads A1; C1 reads B1. A1 comes first, then B1, then C1.
        let chain = [cell(2, 0, "=B1+1"), cell(1, 0, "=A1*2"), cell(0, 0, "=1")];
        let (ordered, unordered) = dependency_order(&chain, BOUNDS);
        assert_eq!(ordered, vec![(0, 0), (1, 0), (2, 0)]);
        assert!(unordered.is_empty());

        // A range covering a formula cell creates the edge: D1's SUM(A1:C1) reads B1.
        let ranged = [
            cell(0, 0, "=1"),
            cell(1, 0, "=2"),
            cell(3, 0, "=SUM(A1:C1)"),
        ];
        let (ordered, unordered) = dependency_order(&ranged, BOUNDS);
        assert_eq!(ordered, vec![(0, 0), (1, 0), (3, 0)]);
        assert!(unordered.is_empty());

        // A mutual cycle and its downstream dependent are all left unordered.
        let cycle = [
            cell(0, 0, "=1"),
            cell(1, 0, "=C1"),
            cell(2, 0, "=B1"),
            cell(3, 0, "=B1+C1"),
        ];
        let (ordered, unordered) = dependency_order(&cycle, BOUNDS);
        assert_eq!(ordered, vec![(0, 0)]);
        assert_eq!(unordered, vec![(1, 0), (2, 0), (3, 0)]);

        // A self-reference is a cycle of one.
        let self_cycle = [cell(0, 0, "=A1")];
        let (ordered, unordered) = dependency_order(&self_cycle, BOUNDS);
        assert!(ordered.is_empty());
        assert_eq!(unordered, vec![(0, 0)]);

        // References outside the grid read nothing, so they never create edges.
        let outside = [cell(0, 0, "=Z9"), cell(1, 0, "=A1")];
        let (ordered, unordered) = dependency_order(&outside, BOUNDS);
        assert_eq!(ordered.len(), 2);
        assert!(unordered.is_empty());
    }

    #[test]
    fn stored_cell_value_reads_numbers_blanks_text_and_formula_caches() {
        use crate::formula::stored_cell_value;
        use crate::value::{Blank, FormulaValue};

        assert_eq!(stored_cell_value(&3i32), CellValue::Number(3.0));
        assert_eq!(stored_cell_value(&2.5f64), CellValue::Number(2.5));
        assert_eq!(stored_cell_value(&Blank), CellValue::Blank);
        assert_eq!(stored_cell_value(&SmolStr::new("x")), CellValue::NonNumeric);

        // Formula cells resolve through their cached result.
        let cached = FormulaValue {
            text: "=A1".to_string(),
            cached: Some(Box::new(7i32)),
        };
        assert_eq!(stored_cell_value(&cached), CellValue::Number(7.0));

        // An error-marker cache propagates its detail; an empty cache reads as blank.
        let errored = FormulaValue {
            text: "=1/0".to_string(),
            cached: Some(Box::new("error: division by zero".to_string())),
        };
        assert_eq!(
            stored_cell_value(&errored),
            CellValue::Error("division by zero".to_string())
        );
        let unloaded = FormulaValue {
            text: "=1/0".to_string(),
            cached: None,
        };
        assert_eq!(stored_cell_value(&unloaded), CellValue::Blank);
    }
}
