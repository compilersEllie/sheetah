//! `=`-leading cell formulas: parsing, evaluation, and the stored-text convention.
//!
//! A formula draft is parsed with a small recursive-descent parser:
//!
//! ```text
//! formula  := '=' expr
//! expr     := term (('+' | '-') term)*
//! term     := factor (('*' | '/') factor)*
//! factor   := number | reference | aggregate | '(' expr ')'
//! aggregate:= NAME '(' reference ':' reference ')'
//! number   := digits ['.' digits]
//! reference:= letters digits          (A1, BC12; case-insensitive)
//! ```
//!
//! Evaluation resolves `A1`-style references against the *stored* grid (stored row order, never
//! the display sort) and works in `f64`. Blank referenced cells act as `0` in arithmetic; the
//! aggregate functions treat blanks per-function: `SUM` adds `0`, `COUNT` counts non-blank cells,
//! and `AVG`/`MIN`/`MAX` ignore blanks. Referencing a non-blank, non-numeric cell directly is an
//! eval error, as is division by zero; inside a range, non-numeric cells are ignored like blanks
//! (except that `COUNT` still counts them). Cycle detection is not part of evaluation: the session
//! orders formula cells over their dependency graph before evaluating, and marks every cell it
//! could not order with [`CIRCULAR_REFERENCE`].

use crate::schema::is_blank;
use crate::value::Value;
use std::any::Any;

/// A stored-grid cell, 0-based: `(column, row)`.
pub type CellRef = (u32, u32);

/// Detail used for cells in (or depending on) a reference cycle.
pub const CIRCULAR_REFERENCE: &str = "circular reference";

/// Cell marker and status text for an evaluation failure detail, e.g. `error: division by zero`.
pub fn error_marker(detail: &str) -> String {
    format!("error: {detail}")
}

/// The aggregate functions supported over `<ref>:<ref>` ranges.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Function {
    Sum,
    Avg,
    Min,
    Max,
    Count,
}

impl Function {
    fn parse(name: &str) -> Option<Self> {
        match name.to_ascii_uppercase().as_str() {
            "SUM" => Some(Self::Sum),
            "AVG" => Some(Self::Avg),
            "MIN" => Some(Self::Min),
            "MAX" => Some(Self::Max),
            "COUNT" => Some(Self::Count),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Add,
    Subtract,
    Multiply,
    Divide,
}

/// A parsed formula. References are 0-based stored-grid indices; range corners are normalized so
/// `start` is the top-left and `end` the bottom-right of the range.
#[derive(Clone, Debug, PartialEq)]
pub enum Formula {
    Number(f64),
    Reference(CellRef),
    Aggregate {
        function: Function,
        start: CellRef,
        end: CellRef,
    },
    Binary {
        operation: Operation,
        left: Box<Formula>,
        right: Box<Formula>,
    },
}

/// A stored cell a formula can read: one cell or an inclusive range.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FormulaReference {
    Cell(CellRef),
    Range(CellRef, CellRef),
}

/// What a stored cell contributes to evaluation. Formula cells resolve through their freshly
/// computed outcome, so [`CellValue::Error`] carries the detail of a failed dependent formula.
#[derive(Clone, Debug, PartialEq)]
pub enum CellValue {
    Number(f64),
    Blank,
    NonNumeric,
    Error(String),
}

/// The number a stored cell value holds, if it is one of the numeric `Value` kinds.
pub fn numeric_value(value: &dyn Value) -> Option<f64> {
    let any = value as &dyn Any;
    if let Some(number) = any.downcast_ref::<i8>() {
        Some(*number as f64)
    } else if let Some(number) = any.downcast_ref::<i16>() {
        Some(*number as f64)
    } else if let Some(number) = any.downcast_ref::<i32>() {
        Some(*number as f64)
    } else if let Some(number) = any.downcast_ref::<i64>() {
        Some(*number as f64)
    } else if let Some(number) = any.downcast_ref::<i128>() {
        Some(*number as f64)
    } else if let Some(number) = any.downcast_ref::<f32>() {
        Some(*number as f64)
    } else {
        any.downcast_ref::<f64>().copied()
    }
}

/// The text a formula result is shown and validated as. `f64` display never emits a trailing
/// `.0`, so whole results re-parse as integers under integer column kinds.
pub fn number_text(value: f64) -> String {
    format!("{value}")
}

/// True for the text of a stored formula cell: a leading `=` followed by a parseable formula.
/// The SQLite backend uses this to restore formula cells from their stored TEXT.
pub fn is_stored_formula(text: &str) -> bool {
    text.starts_with('=') && parse_formula(text).is_ok()
}

/// Parse a `=`-leading formula draft. The detail of a failure is a user-facing message fragment
/// suitable for [`error_marker`].
pub fn parse_formula(text: &str) -> std::result::Result<Formula, String> {
    let mut parser = Parser {
        text: text.as_bytes(),
        position: 0,
    };
    if parser.bump_if(b'=') {
        let formula = parser.parse_expr()?;
        parser.skip_whitespace();
        if parser.position < parser.text.len() {
            return Err("invalid formula: unexpected trailing text".to_string());
        }
        Ok(formula)
    } else {
        Err("invalid formula: must start with '='".to_string())
    }
}

/// Every stored cell a formula can read. Range corners are already normalized.
pub fn references(formula: &Formula) -> Vec<FormulaReference> {
    fn collect(formula: &Formula, out: &mut Vec<FormulaReference>) {
        match formula {
            Formula::Number(_) => {}
            Formula::Reference(cell) => out.push(FormulaReference::Cell(*cell)),
            Formula::Aggregate { start, end, .. } => {
                out.push(FormulaReference::Range(*start, *end));
            }
            Formula::Binary { left, right, .. } => {
                collect(left, out);
                collect(right, out);
            }
        }
    }
    let mut out = Vec::new();
    collect(formula, &mut out);
    out
}

/// A stored formula cell: its 0-based position in the grid and its parsed formula.
#[derive(Clone, Debug, PartialEq)]
pub struct FormulaCell {
    pub pos: CellRef,
    pub formula: Formula,
}

/// True if a reference reads the stored cell `pos` in a grid of extent `bounds`. Range corners
/// clamp the same way evaluation clamps them, so a fully out-of-bounds reference reads nothing.
fn covers(reference: FormulaReference, pos: CellRef, bounds: (u32, u32)) -> bool {
    if bounds.0 == 0 || bounds.1 == 0 {
        return false;
    }
    match reference {
        FormulaReference::Cell(cell) => cell == pos,
        FormulaReference::Range(start, end) => {
            let last_column = end.0.min(bounds.0 - 1);
            let last_row = end.1.min(bounds.1 - 1);
            pos.0 >= start.0 && pos.0 <= last_column && pos.1 >= start.1 && pos.1 <= last_row
        }
    }
}

/// Order formula cells for evaluation with Kahn's algorithm over formula-to-formula edges: a
/// range contributes an edge for every formula cell its clamped rectangle covers, and a
/// self-reference is a cycle of one. Returns the ordered positions followed by the cells left
/// out, which are in — or downstream of — a reference cycle and must be marked
/// [`CIRCULAR_REFERENCE`] instead of evaluated. Both lists keep the input (stored) order, so
/// recalculation is deterministic.
pub fn dependency_order(cells: &[FormulaCell], bounds: (u32, u32)) -> (Vec<CellRef>, Vec<CellRef>) {
    // outstanding[i] holds the indices of formula cells cell i still waits on; dependents[i]
    // holds the cells waiting on cell i. Edges are deduplicated per cell.
    let mut outstanding: Vec<Vec<usize>> = cells
        .iter()
        .map(|cell| {
            // Hoisted out of the inner scan: this used to allocate a fresh
            // reference list for every (cell, other) pair.
            let cell_references = references(&cell.formula);
            let mut deps: Vec<usize> = cells
                .iter()
                .enumerate()
                .filter(|(_, other)| {
                    cell_references
                        .iter()
                        .any(|reference| covers(*reference, other.pos, bounds))
                })
                .map(|(index, _)| index)
                .collect();
            deps.sort_unstable();
            deps.dedup();
            deps
        })
        .collect();
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); cells.len()];
    for (index, deps) in outstanding.iter().enumerate() {
        for &dep in deps {
            dependents[dep].push(index);
        }
    }

    let mut queue: std::collections::VecDeque<usize> = outstanding
        .iter()
        .enumerate()
        .filter(|(_, deps)| deps.is_empty())
        .map(|(index, _)| index)
        .collect();
    let mut resolved = vec![false; cells.len()];
    let mut ordered = Vec::new();
    while let Some(index) = queue.pop_front() {
        if resolved[index] {
            continue;
        }
        resolved[index] = true;
        ordered.push(cells[index].pos);
        for &dependent in &dependents[index] {
            outstanding[dependent].retain(|&dep| dep != index);
            if outstanding[dependent].is_empty() && !resolved[dependent] {
                queue.push_back(dependent);
            }
        }
    }
    let unordered = cells
        .iter()
        .enumerate()
        .filter(|(index, _)| !resolved[*index])
        .map(|(_, cell)| cell.pos)
        .collect();
    (ordered, unordered)
}

/// What a stored cell contributes to evaluation: numbers pass through, blanks read as nothing,
/// formula cells resolve through their cached result (an error marker propagates its detail),
/// and anything else is a non-number. A formula cell whose cache has not been calculated yet —
/// only possible mid-load, before the load-time recalculation — reads as blank.
pub fn stored_cell_value(value: &dyn Value) -> CellValue {
    if is_blank(value) {
        return CellValue::Blank;
    }
    let any = value as &dyn Any;
    if let Some(formula) = any.downcast_ref::<crate::value::FormulaValue>() {
        let Some(cache) = formula.cached.as_deref() else {
            return CellValue::Blank;
        };
        if let Some(number) = numeric_value(cache) {
            return CellValue::Number(number);
        }
        // Error caches are stored as `error: ...` marker text; evaluation propagates the detail.
        return match cache.to_text().strip_prefix("error: ") {
            Some(detail) => CellValue::Error(detail.to_string()),
            None => CellValue::NonNumeric,
        };
    }
    match numeric_value(value) {
        Some(number) => CellValue::Number(number),
        None => CellValue::NonNumeric,
    }
}

/// Evaluate a formula over the stored grid. `bounds` is the grid's `(columns, rows)` extent:
/// references outside it are blank, and ranges are clamped to it before iterating. `resolve` is
/// only called for in-bounds cells.
pub fn evaluate(
    formula: &Formula,
    bounds: (u32, u32),
    resolve: &dyn Fn(CellRef) -> CellValue,
) -> std::result::Result<f64, String> {
    match formula {
        Formula::Number(number) => Ok(*number),
        Formula::Reference(cell) => {
            // References outside the stored grid are blank, and blanks act as zero.
            if cell.0 < bounds.0 && cell.1 < bounds.1 {
                match resolve(*cell) {
                    CellValue::Number(number) => Ok(number),
                    CellValue::Blank => Ok(0.0),
                    CellValue::NonNumeric => Err("reference to non-number cell".to_string()),
                    CellValue::Error(detail) => Err(detail),
                }
            } else {
                Ok(0.0)
            }
        }
        Formula::Aggregate {
            function,
            start,
            end,
        } => evaluate_aggregate(*function, *start, *end, bounds, resolve),
        Formula::Binary {
            operation,
            left,
            right,
        } => {
            let left = evaluate(left, bounds, resolve)?;
            let right = evaluate(right, bounds, resolve)?;
            let result = match operation {
                Operation::Add => left + right,
                Operation::Subtract => left - right,
                Operation::Multiply => left * right,
                Operation::Divide => {
                    if right == 0.0 {
                        return Err("division by zero".to_string());
                    }
                    left / right
                }
            };
            if result.is_finite() {
                Ok(result)
            } else {
                Err("number is too large".to_string())
            }
        }
    }
}

fn evaluate_aggregate(
    function: Function,
    start: CellRef,
    end: CellRef,
    bounds: (u32, u32),
    resolve: &dyn Fn(CellRef) -> CellValue,
) -> std::result::Result<f64, String> {
    let last_column = end.0.min(bounds.0.saturating_sub(1));
    let last_row = end.1.min(bounds.1.saturating_sub(1));
    let mut numbers: Vec<f64> = Vec::new();
    let mut non_blank = 0u64;
    if bounds.0 > 0 && bounds.1 > 0 {
        for column in start.0..=last_column {
            for row in start.1..=last_row {
                match resolve((column, row)) {
                    CellValue::Number(number) => {
                        numbers.push(number);
                        non_blank += 1;
                    }
                    // COUNT counts non-blank cells; only blanks are skipped.
                    CellValue::Blank => {}
                    CellValue::NonNumeric => non_blank += 1,
                    CellValue::Error(detail) => return Err(detail),
                }
            }
        }
    }
    match function {
        Function::Sum => {
            let sum = numbers.iter().sum::<f64>();
            if sum.is_finite() {
                Ok(sum)
            } else {
                Err("number is too large".to_string())
            }
        }
        Function::Count => Ok(non_blank as f64),
        Function::Avg => average(&numbers),
        Function::Min => numbers
            .iter()
            .copied()
            .fold(None::<f64>, |best, number| {
                Some(best.map_or(number, |best: f64| best.min(number)))
            })
            .ok_or_else(|| "no numbers in range".to_string()),
        Function::Max => numbers
            .iter()
            .copied()
            .fold(None::<f64>, |best, number| {
                Some(best.map_or(number, |best: f64| best.max(number)))
            })
            .ok_or_else(|| "no numbers in range".to_string()),
    }
}

fn average(numbers: &[f64]) -> std::result::Result<f64, String> {
    if numbers.is_empty() {
        return Err("no numbers in range".to_string());
    }
    let sum = numbers.iter().sum::<f64>();
    let mean = sum / numbers.len() as f64;
    if mean.is_finite() {
        Ok(mean)
    } else {
        Err("number is too large".to_string())
    }
}

struct Parser<'a> {
    text: &'a [u8],
    position: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.position).copied()
    }

    fn bump(&mut self) {
        self.position += 1;
    }

    fn bump_if(&mut self, expected: u8) -> bool {
        if self.peek() == Some(expected) {
            self.position += 1;
            true
        } else {
            false
        }
    }

    fn skip_whitespace(&mut self) {
        while self.peek().is_some_and(|byte| byte.is_ascii_whitespace()) {
            self.bump();
        }
    }

    fn parse_expr(&mut self) -> std::result::Result<Formula, String> {
        let mut left = self.parse_term()?;
        loop {
            self.skip_whitespace();
            let operation = match self.peek() {
                Some(b'+') => Operation::Add,
                Some(b'-') => Operation::Subtract,
                _ => return Ok(left),
            };
            self.bump();
            let right = self.parse_term()?;
            left = Formula::Binary {
                operation,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
    }

    fn parse_term(&mut self) -> std::result::Result<Formula, String> {
        let mut left = self.parse_factor()?;
        loop {
            self.skip_whitespace();
            let operation = match self.peek() {
                Some(b'*') => Operation::Multiply,
                Some(b'/') => Operation::Divide,
                _ => return Ok(left),
            };
            self.bump();
            let right = self.parse_factor()?;
            left = Formula::Binary {
                operation,
                left: Box::new(left),
                right: Box::new(right),
            };
        }
    }

    fn parse_factor(&mut self) -> std::result::Result<Formula, String> {
        self.skip_whitespace();
        match self.peek() {
            Some(b'(') => {
                self.bump();
                let inner = self.parse_expr()?;
                self.skip_whitespace();
                if self.bump_if(b')') {
                    Ok(inner)
                } else {
                    Err("invalid formula: expected ')'".to_string())
                }
            }
            Some(byte) if byte.is_ascii_digit() => self.parse_number(),
            Some(byte) if byte.is_ascii_alphabetic() => self.parse_name(),
            Some(_) => {
                Err("invalid formula: expected a number, reference, function, or '('".to_string())
            }
            None => Err("invalid formula: unexpected end of input".to_string()),
        }
    }

    fn parse_number(&mut self) -> std::result::Result<Formula, String> {
        let start = self.position;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.bump();
        }
        if self.peek() == Some(b'.') {
            self.bump();
            if !self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                return Err("invalid formula: invalid number".to_string());
            }
            while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                self.bump();
            }
        }
        let text = std::str::from_utf8(&self.text[start..self.position])
            .map_err(|_| "invalid formula: invalid number".to_string())?;
        let number: f64 = text
            .parse()
            .map_err(|_| "invalid formula: invalid number".to_string())?;
        if number.is_finite() {
            Ok(Formula::Number(number))
        } else {
            Err("invalid formula: number is too large".to_string())
        }
    }

    /// A factor starting with letters: either an aggregate over a range or a cell reference.
    fn parse_name(&mut self) -> std::result::Result<Formula, String> {
        let start = self.position;
        while self.peek().is_some_and(|byte| byte.is_ascii_alphabetic()) {
            self.bump();
        }
        let name = std::str::from_utf8(&self.text[start..self.position])
            .map_err(|_| "invalid formula: invalid reference".to_string())?;
        self.skip_whitespace();
        match self.peek() {
            Some(b'(') => self.parse_aggregate(name),
            Some(byte) if byte.is_ascii_digit() => {
                Ok(Formula::Reference(self.parse_reference(name)?))
            }
            _ => Err("invalid formula: reference needs a row number".to_string()),
        }
    }

    /// Parse `NAME '(' reference ':' reference ')'`. Called with the opening '(' unread.
    fn parse_aggregate(&mut self, name: &str) -> std::result::Result<Formula, String> {
        let function = Function::parse(name)
            .ok_or_else(|| format!("invalid formula: unknown function {name}"))?;
        self.bump();
        self.skip_whitespace();
        let start_letters = self.take_letters()?;
        let start = self.parse_reference(start_letters)?;
        self.skip_whitespace();
        if !self.bump_if(b':') {
            return Err("invalid formula: expected ':' between range corners".to_string());
        }
        self.skip_whitespace();
        let end_letters = self.take_letters()?;
        let end = self.parse_reference(end_letters)?;
        self.skip_whitespace();
        if !self.bump_if(b')') {
            return Err("invalid formula: expected ')'".to_string());
        }
        Ok(Formula::Aggregate {
            function,
            start: (start.0.min(end.0), start.1.min(end.1)),
            end: (start.0.max(end.0), start.1.max(end.1)),
        })
    }

    /// Consume the letters of a reference label. Aggregates call this before
    /// [`Parser::parse_reference`] because their corner labels only follow a `(` or `:`.
    fn take_letters(&mut self) -> std::result::Result<&'a str, String> {
        self.skip_whitespace();
        let start = self.position;
        while self.peek().is_some_and(|byte| byte.is_ascii_alphabetic()) {
            self.bump();
        }
        std::str::from_utf8(&self.text[start..self.position])
            .map_err(|_| "invalid formula: invalid reference".to_string())
    }

    /// Parse the digits of a reference whose letters were already consumed as `label`.
    fn parse_reference(&mut self, label: &str) -> std::result::Result<CellRef, String> {
        let start = self.position;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.bump();
        }
        let row = std::str::from_utf8(&self.text[start..self.position])
            .ok()
            .and_then(|digits| digits.parse::<u32>().ok())
            .ok_or_else(|| "invalid formula: invalid reference".to_string())?;
        if row == 0 {
            return Err("invalid formula: rows start at 1".to_string());
        }
        let column = column_index(label)?;
        Ok((column, row - 1))
    }
}

/// Spreadsheet letters (`A`, …, `Z`, `AA`, …) to a 0-based column index.
fn column_index(label: &str) -> std::result::Result<u32, String> {
    let mut index = 0u32;
    for byte in label.bytes().map(|byte| byte.to_ascii_uppercase()) {
        if !byte.is_ascii_uppercase() {
            return Err("invalid formula: invalid reference".to_string());
        }
        index = index
            .checked_mul(26)
            .and_then(|index| index.checked_add(u32::from(byte - b'A' + 1)))
            .ok_or_else(|| "invalid formula: invalid reference".to_string())?;
    }
    Ok(index - 1)
}
