//! Column type inference and validation.
//!
//! This module is the single place where text input becomes a typed [`Value`] and where a column's
//! effective type is inferred from the values it already holds. Manual overrides are represented
//! explicitly so inference can never overwrite them.

use crate::error::{Result, SheetahError};
use crate::value::{Blank, Value};
use serde::{Deserialize, Serialize};
use smol_str::SmolStr;
use std::any::Any;
use time::Date;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum NumberKind {
    I8,
    I16,
    I32,
    I64,
    I128,
    F32,
    F64,
}

impl NumberKind {
    /// Stable storage name used by the SQLite metadata tables.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::I128 => "i128",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }

    pub fn from_storage(value: &str) -> Option<Self> {
        match value {
            "i8" => Some(Self::I8),
            "i16" => Some(Self::I16),
            "i32" => Some(Self::I32),
            "i64" => Some(Self::I64),
            "i128" => Some(Self::I128),
            "f32" => Some(Self::F32),
            "f64" => Some(Self::F64),
            _ => None,
        }
    }

    fn parse(self, text: &str) -> Result<Box<dyn Value>> {
        let invalid = || invalid_value(self.as_str(), text);
        let value: Box<dyn Value> = match self {
            Self::I8 => Box::new(
                i8::try_from(text.trim().parse::<i128>().map_err(|_| invalid())?)
                    .map_err(|_| invalid())?,
            ),
            Self::I16 => Box::new(
                i16::try_from(text.trim().parse::<i128>().map_err(|_| invalid())?)
                    .map_err(|_| invalid())?,
            ),
            Self::I32 => Box::new(
                i32::try_from(text.trim().parse::<i128>().map_err(|_| invalid())?)
                    .map_err(|_| invalid())?,
            ),
            Self::I64 => Box::new(
                i64::try_from(text.trim().parse::<i128>().map_err(|_| invalid())?)
                    .map_err(|_| invalid())?,
            ),
            Self::I128 => {
                let number = text.trim().parse::<i128>().map_err(|_| invalid())?;
                // SQLite INTEGER storage is signed 64-bit; reject larger values before they can
                // enter a session that would later fail to flush.
                i64::try_from(number).map_err(|_| invalid())?;
                Box::new(number)
            }
            Self::F32 => {
                let number = text.trim().parse::<f32>().map_err(|_| invalid())?;
                if !number.is_finite() {
                    return Err(invalid());
                }
                Box::new(number)
            }
            Self::F64 => {
                let number = text.trim().parse::<f64>().map_err(|_| invalid())?;
                if !number.is_finite() {
                    return Err(invalid());
                }
                Box::new(number)
            }
        };
        Ok(value)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum ColumnKind {
    Text,
    Bool,
    Number(NumberKind),
    Date,
    /// A reference to a note, stored as its stable `NoteUid`.
    Note,
}

impl ColumnKind {
    /// Every kind offered by the manual column-type dropdown.
    pub const OPTIONS: [Self; 11] = [
        Self::Text,
        Self::Bool,
        Self::Number(NumberKind::I8),
        Self::Number(NumberKind::I16),
        Self::Number(NumberKind::I32),
        Self::Number(NumberKind::I64),
        Self::Number(NumberKind::I128),
        Self::Number(NumberKind::F32),
        Self::Number(NumberKind::F64),
        Self::Date,
        Self::Note,
    ];

    /// Short label for dropdowns and column headings.
    pub fn label(self) -> String {
        match self {
            Self::Text => "Text".to_string(),
            Self::Bool => "Bool".to_string(),
            Self::Number(kind) => format!("Number ({})", kind.as_str().to_uppercase()),
            Self::Date => "Date".to_string(),
            Self::Note => "Note".to_string(),
        }
    }

    /// The top-level name stored in SQLite metadata.
    pub fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Bool => "bool",
            Self::Number(_) => "number",
            Self::Date => "date",
            Self::Note => "note",
        }
    }

    pub fn number_kind(self) -> Option<NumberKind> {
        match self {
            Self::Number(kind) => Some(kind),
            _ => None,
        }
    }

    pub fn from_parts(name: &str, number_kind: Option<&str>) -> Option<Self> {
        match name {
            "text" => Some(Self::Text),
            "bool" => Some(Self::Bool),
            "date" => Some(Self::Date),
            "note" => Some(Self::Note),
            "number" => number_kind
                .and_then(NumberKind::from_storage)
                .map(Self::Number),
            _ => None,
        }
    }

    /// The SQLite affinity used for this kind's wide column.
    pub fn sqlite_affinity(self) -> &'static str {
        match self {
            Self::Text | Self::Date | Self::Note => "TEXT",
            Self::Bool => "INTEGER",
            Self::Number(NumberKind::F32 | NumberKind::F64) => "REAL",
            Self::Number(_) => "INTEGER",
        }
    }

    fn parse(self, text: &str) -> Result<Box<dyn Value>> {
        if text.is_empty() {
            return Ok(Box::new(Blank));
        }
        match self {
            Self::Text => Ok(Box::new(SmolStr::new(text))),
            Self::Bool => match text.trim().to_ascii_lowercase().as_str() {
                "true" => Ok(Box::new(true)),
                "false" => Ok(Box::new(false)),
                _ => Err(invalid_value(self.name(), text)),
            },
            Self::Number(kind) => kind.parse(text),
            Self::Date => {
                let date = Date::parse(
                    text.trim(),
                    &time::macros::format_description!("[year]-[month]-[day]"),
                )
                .map_err(|_| invalid_value(self.name(), text))?;
                Ok(Box::new(date))
            }
            Self::Note => Ok(Box::new(crate::reference::NoteRef::parse(text)?)),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub enum SchemaSource {
    Inferred,
    Manual,
}

impl SchemaSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inferred => "inferred",
            Self::Manual => "manual",
        }
    }

    pub fn from_storage(value: &str) -> Option<Self> {
        match value {
            "inferred" => Some(Self::Inferred),
            "manual" => Some(Self::Manual),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub struct ColumnSchema {
    pub kind: ColumnKind,
    pub source: SchemaSource,
}

impl Default for ColumnSchema {
    fn default() -> Self {
        Self {
            kind: ColumnKind::Text,
            source: SchemaSource::Inferred,
        }
    }
}

impl ColumnSchema {
    pub fn manual(kind: ColumnKind) -> Self {
        Self {
            kind,
            source: SchemaSource::Manual,
        }
    }

    /// Compact heading label. Inferred kinds omit the source; manual overrides append `(manual)`.
    pub fn compact_label(self) -> String {
        let suffix = match self.source {
            SchemaSource::Inferred => "",
            SchemaSource::Manual => " (manual)",
        };
        match self.kind {
            ColumnKind::Number(number) => format!("{}{}", number.as_str(), suffix),
            ColumnKind::Text => format!("text{suffix}"),
            ColumnKind::Bool => format!("bool{suffix}"),
            ColumnKind::Date => format!("date{suffix}"),
            ColumnKind::Note => format!("note{suffix}"),
        }
    }

    /// Refine an inferred schema; a manual override is always preserved.
    pub fn refined(self, kind: ColumnKind) -> Self {
        match self.source {
            SchemaSource::Manual => self,
            SchemaSource::Inferred => Self {
                kind,
                source: SchemaSource::Inferred,
            },
        }
    }
}

fn invalid_value(kind: &str, value: &str) -> SheetahError {
    SheetahError::InvalidCellValue {
        kind: kind.to_string(),
        value: value.to_string(),
    }
}

fn downcast<T: Any>(value: &dyn Value) -> Option<&T> {
    (value as &dyn Any).downcast_ref::<T>()
}

/// Integer value plus the width of its concrete representation. Inference never narrows below the
/// stored type, so SQLite can keep writing native values without lossy conversions.
fn integer(value: &dyn Value) -> Option<(i128, usize)> {
    if let Some(number) = downcast::<i8>(value) {
        Some((*number as i128, 0))
    } else if let Some(number) = downcast::<i16>(value) {
        Some((*number as i128, 1))
    } else if let Some(number) = downcast::<i32>(value) {
        Some((*number as i128, 2))
    } else if let Some(number) = downcast::<i64>(value) {
        Some((*number as i128, 3))
    } else {
        downcast::<i128>(value).map(|number| (*number, 4))
    }
}

fn real(value: &dyn Value) -> Option<f64> {
    if let Some(number) = downcast::<f32>(value) {
        Some(*number as f64)
    } else {
        downcast::<f64>(value).copied()
    }
}

fn is_f64(value: &dyn Value) -> bool {
    downcast::<f64>(value).is_some()
}

/// True for the internal no-value marker. Blank cells do not contribute to inference and are
/// stored as SQL `NULL`.
pub fn is_blank(value: &dyn Value) -> bool {
    downcast::<Blank>(value).is_some()
}

/// True for a cell that calculates its display from a formula. Formula cells are derived data:
/// they never contribute to column inference (their cached result is already validated under
/// the column kind when it is committed), so a formula cannot flip a numeric column to text.
pub fn is_formula(value: &dyn Value) -> bool {
    downcast::<crate::value::FormulaValue>(value).is_some()
}

fn integer_bounds(kind: NumberKind) -> (i128, i128) {
    match kind {
        NumberKind::I8 => (i8::MIN as i128, i8::MAX as i128),
        NumberKind::I16 => (i16::MIN as i128, i16::MAX as i128),
        NumberKind::I32 => (i32::MIN as i128, i32::MAX as i128),
        NumberKind::I64 => (i64::MIN as i128, i64::MAX as i128),
        NumberKind::I128 | NumberKind::F32 | NumberKind::F64 => (i128::MIN, i128::MAX),
    }
}

/// Infer a kind that represents every non-blank value in a column. Numeric inference never
/// narrows below the concrete integer type already stored, preserving native SQLite values.
/// Formula cells are skipped like blanks: their cached result is validated under the column
/// kind when committed, so inference reflects the column's input cells only.
pub fn infer_column(values: &[&dyn Value]) -> ColumnKind {
    let mut integers = Vec::new();
    let mut reals = Vec::new();
    let mut has_f64 = false;
    let mut has_bool = false;
    let mut has_date = false;
    let mut has_note = false;
    let mut has_text = false;

    for value in values {
        if is_blank(*value) || is_formula(*value) {
            continue;
        }
        if let Some(number) = integer(*value) {
            integers.push(number);
        } else if let Some(number) = real(*value) {
            reals.push(number);
            has_f64 |= is_f64(*value);
        } else if downcast::<bool>(*value).is_some() {
            has_bool = true;
        } else if downcast::<Date>(*value).is_some() {
            has_date = true;
        } else if downcast::<crate::reference::NoteRef>(*value).is_some() {
            has_note = true;
        } else {
            has_text = true;
        }
    }

    let families = has_text as u8
        + has_bool as u8
        + has_date as u8
        + has_note as u8
        + (!integers.is_empty() || !reals.is_empty()) as u8;
    if has_text || families != 1 {
        return ColumnKind::Text;
    }
    if has_bool {
        return ColumnKind::Bool;
    }
    if has_date {
        return ColumnKind::Date;
    }
    if has_note {
        return ColumnKind::Note;
    }

    if !reals.is_empty() && integers.is_empty() {
        let kind = if has_f64 {
            NumberKind::F64
        } else {
            NumberKind::F32
        };
        return ColumnKind::Number(kind);
    }
    if !reals.is_empty() {
        return ColumnKind::Number(NumberKind::F64);
    }

    let min = integers
        .iter()
        .map(|value| value.0)
        .min()
        .expect("non-empty integers");
    let max = integers
        .iter()
        .map(|value| value.0)
        .max()
        .expect("non-empty integers");
    let concrete_width = integers
        .iter()
        .map(|value| value.1)
        .max()
        .expect("non-empty integers");
    for (width, kind) in [
        (0, NumberKind::I8),
        (1, NumberKind::I16),
        (2, NumberKind::I32),
        (3, NumberKind::I64),
    ] {
        let (low, high) = integer_bounds(kind);
        if width >= concrete_width && min >= low && max <= high {
            return ColumnKind::Number(kind);
        }
    }
    // I128 is the widest integer representation and is already guaranteed to fit.
    ColumnKind::Number(NumberKind::I128)
}

/// Widening merge of two column kinds: the smallest kind that can represent
/// values of both `a` and `b`. Conservative (may widen to Text on mixed families).
pub fn merge_kind(a: ColumnKind, b: ColumnKind) -> ColumnKind {
    if a == b {
        return a;
    }
    match (a, b) {
        (ColumnKind::Text, _) | (_, ColumnKind::Text) => ColumnKind::Text,
        (ColumnKind::Number(x), ColumnKind::Number(y)) => {
            ColumnKind::Number(merge_number_kind(x, y))
        }
        _ => ColumnKind::Text,
    }
}

fn merge_number_kind(a: NumberKind, b: NumberKind) -> NumberKind {
    use NumberKind::*;
    let a_float = matches!(a, F32 | F64);
    let b_float = matches!(b, F32 | F64);
    if a_float || b_float {
        // Any mix of float and integer, or F64 present, requires F64 (matches infer_column).
        if matches!(a, F64) || matches!(b, F64) {
            return F64;
        }
        if a_float && b_float {
            return F32;
        }
        return F64;
    }
    fn rank(k: NumberKind) -> u8 {
        match k {
            I8 => 0,
            I16 => 1,
            I32 => 2,
            I64 => 3,
            I128 => 4,
            F32 => 5,
            F64 => 6,
        }
    }
    if rank(a) >= rank(b) { a } else { b }
}

/// Parse text under an explicit kind. Blank text becomes a blank cell for every kind.
pub fn parse_for(kind: ColumnKind, text: &str) -> Result<Box<dyn Value>> {
    kind.parse(text)
}

/// Parse text using inference, choosing the narrowest supported type that fits.
pub fn parse_value(text: &str) -> Box<dyn Value> {
    if let Ok(value) = parse_for(ColumnKind::Bool, text) {
        return value;
    }
    if let Ok(value) = parse_for(ColumnKind::Date, text) {
        return value;
    }
    if let Ok(value) = parse_for(ColumnKind::Number(NumberKind::I128), text) {
        return value;
    }
    if let Ok(value) = parse_for(ColumnKind::Number(NumberKind::F64), text) {
        return value;
    }
    if let Ok(value) = parse_for(ColumnKind::Note, text) {
        return value;
    }
    parse_for(ColumnKind::Text, text).expect("text parsing cannot fail")
}

#[cfg(test)]
mod bounds_tests {
    use super::*;

    #[test]
    fn integer_bounds_cover_the_widest_kinds() {
        assert_eq!(integer_bounds(NumberKind::I128), (i128::MIN, i128::MAX));
        assert_eq!(integer_bounds(NumberKind::F32), (i128::MIN, i128::MAX));
        assert_eq!(integer_bounds(NumberKind::F64), (i128::MIN, i128::MAX));
    }
}
