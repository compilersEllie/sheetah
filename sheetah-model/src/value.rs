//! Cell value types and the 2D value grid used by tables.
//!
//! [`Value`] is the dyn-compatible cell trait; [`Values`] and [`Values2D`] store typed cells.

use crate::editor::{Index, Pos};
use crate::error::{Result, SheetahError};
use crate::optic::OpticId;
use smol_str::SmolStr;
use stable_hash::{StableHash, StableHasher, impl_stable_hash};
use std::any::Any;
use std::fmt::Debug;
use time::Date;

#[typetag::serde(tag = "type")]
pub trait Value: Debug + Sync + Send + Any + 'static {
    // TODO: Add localisation support #4
    // TODO(feat): Use garde for validstion #3
    // https://docs.rs/garde/latest/garde/#basic-usage-example
    fn name(&self) -> String;

    fn cloned(&self) -> Box<dyn Value>;

    fn bytes(&self) -> Vec<u8>;

    fn to_text(&self) -> String {
        format!("{:?}", self)
    }

    fn make_info(&self) -> ValueInfo {
        ValueInfo {
            name: self.name(),
            type_id_hash: type_id_hash::<Self>(),
            chosen_format: None,
        }
    }
}

impl StableHash for &dyn Value {
    fn stable_hash<H: StableHasher>(&self, field_address: H::Addr, state: &mut H) {
        let bytes = self.bytes();
        state.write(field_address, &bytes);
    }
}

#[typetag::serde]
impl Value for i8 {
    fn name(&self) -> String {
        "integer (i8)".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        [b'i', 8].into_iter().chain(self.to_be_bytes()).collect()
    }
}

#[typetag::serde]
impl Value for i16 {
    fn name(&self) -> String {
        "integer (i16)".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        [b'i', 16].into_iter().chain(self.to_be_bytes()).collect()
    }
}

#[typetag::serde]
impl Value for i32 {
    fn name(&self) -> String {
        "integer (i32)".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        [b'i', 32].into_iter().chain(self.to_be_bytes()).collect()
    }
}

#[typetag::serde]
impl Value for Option<i32> {
    fn name(&self) -> String {
        match self {
            Some(v) => format!("some {}", v.name()),
            None => "none".to_string(),
        }
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        match self {
            Some(v) => b"a".iter().chain(&v.to_be_bytes()).cloned().collect(),
            None => b"n".to_vec(),
        }
    }
}

#[typetag::serde]
impl Value for i64 {
    fn name(&self) -> String {
        "integer (i64)".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        [b'i', 64].into_iter().chain(self.to_be_bytes()).collect()
    }
}

#[typetag::serde]
impl Value for i128 {
    fn name(&self) -> String {
        "integer (i128)".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        [b'i', 128].into_iter().chain(self.to_be_bytes()).collect()
    }
}

#[typetag::serde]
impl Value for f32 {
    fn name(&self) -> String {
        "decimal (f32)".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        [b'f', 32].into_iter().chain(self.to_be_bytes()).collect()
    }
}

#[typetag::serde]
impl Value for f64 {
    fn name(&self) -> String {
        "decimal (f64)".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        [b'f', 64].into_iter().chain(self.to_be_bytes()).collect()
    }
}

/// Internal marker for an empty cell. Blanks are stored as SQL `NULL` and do not affect schema
/// inference.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Blank;

#[typetag::serde]
impl Value for Blank {
    fn name(&self) -> String {
        "blank".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        b"n".to_vec()
    }

    fn to_text(&self) -> String {
        String::new()
    }
}

#[typetag::serde]
impl Value for bool {
    fn name(&self) -> String {
        "boolean".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        vec![b'b', *self as u8]
    }

    fn to_text(&self) -> String {
        self.to_string()
    }
}

#[typetag::serde]
impl Value for SmolStr {
    fn name(&self) -> String {
        "text".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(self.clone())
    }

    fn to_text(&self) -> String {
        self.to_string()
    }

    fn bytes(&self) -> Vec<u8> {
        b"S".iter()
            .chain(&self.len().to_be_bytes())
            .chain(self.as_bytes())
            .cloned()
            .collect()
    }
}

// TODO(feat): Support larger documents with a rope-backed text value.
#[typetag::serde]
impl Value for Date {
    fn name(&self) -> String {
        "date".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        b"d".iter()
            .chain(&self.to_string().into_bytes())
            .cloned()
            .collect()
    }

    fn to_text(&self) -> String {
        self.to_string()
    }
}

#[typetag::serde]
impl Value for String {
    fn name(&self) -> String {
        "text".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(self.clone())
    }

    fn to_text(&self) -> String {
        self.clone()
    }

    fn bytes(&self) -> Vec<u8> {
        b"s".iter()
            .chain(&self.len().to_be_bytes())
            .chain(self.as_bytes())
            .cloned()
            .collect()
    }
}

#[typetag::serde]
impl Value for Box<dyn Value> {
    fn name(&self) -> String {
        (&**self as &dyn Value).name()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new((&**self as &dyn Value).cloned())
    }

    fn to_text(&self) -> String {
        (&**self as &dyn Value).to_text()
    }

    fn bytes(&self) -> Vec<u8> {
        (**self).bytes()
    }
}

#[typetag::serde]
impl Value for Option<Box<dyn Value>> {
    fn name(&self) -> String {
        match self {
            Some(v) => format!("some {}", v.name()),
            None => "none".to_string(),
        }
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(self.as_ref().map(|value| value.cloned()))
    }

    fn bytes(&self) -> Vec<u8> {
        match self {
            Some(v) => b"a".iter().chain(&v.bytes()).cloned().collect(),
            None => b"n".to_vec(),
        }
    }
}

// TODO: Add a generic "number" / bignumber #2
// TODO: Add big text using ropey #2
// TODO: Add short string optimisation #3
// TODO: Add images #3
// TODO: Add polynomials #3
// TODO: Add url? or parse #3
// TODO: Add matricies #3

/// A cell that calculates its display from a `=`-leading formula. `text` is the stored draft,
/// including the `=`; `cached` is the last evaluated result, an error-marker text value when
/// evaluation failed, or `None` until the session recalculates a freshly loaded cell.
///
/// Storage keeps only `text`: the SQLite backend writes it as the cell's TEXT and restores a
/// `None` cache on load, so no schema migration is needed and the formula survives restarts.
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct FormulaValue {
    pub text: String,
    pub cached: Option<Box<dyn Value>>,
}

impl Clone for FormulaValue {
    fn clone(&self) -> Self {
        Self {
            text: self.text.clone(),
            // Deref before cloning: calling `cloned` on the `Box` itself would resolve to
            // `impl Value for Box<dyn Value>`, which wraps the copy in another box and breaks
            // every later downcast on the cache.
            cached: self.cached.as_deref().map(|value| value.cloned()),
        }
    }
}

#[typetag::serde]
impl Value for FormulaValue {
    fn name(&self) -> String {
        "formula".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(self.clone())
    }

    fn bytes(&self) -> Vec<u8> {
        let mut bytes: Vec<u8> = b"F"
            .iter()
            .chain(&self.text.len().to_be_bytes())
            .chain(self.text.as_bytes())
            .cloned()
            .collect();
        match &self.cached {
            Some(value) => bytes.extend(value.bytes()),
            None => bytes.push(b'n'),
        }
        bytes
    }

    fn to_text(&self) -> String {
        match &self.cached {
            Some(value) => value.to_text(),
            // Before the session's load-time recalculation there is no result yet; showing the
            // formula text keeps the cell truthful instead of displaying a stale number.
            None => self.text.clone(),
        }
    }
}

/// Stable 128-bit fingerprint for a value type.
///
/// `TypeId` is opaque and its layout is not guaranteed to be a `u128`, so it is
/// never transmuted. The fully qualified type name is hashed with FNV-1a
/// instead: deterministic across runs and builds, and dependency-free. The
/// result is persisted in SQLite field metadata, so the algorithm must not
/// change casually.
pub(crate) fn type_id_hash<T: ?Sized>() -> u128 {
    const OFFSET_BASIS: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;

    let mut hash = OFFSET_BASIS;
    for byte in std::any::type_name::<T>().bytes() {
        hash ^= u128::from(byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

mod u128_as_string {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &u128, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(&value.to_string())
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<u128, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            S(String),
            U(u64),
            I(i64),
        }
        match Repr::deserialize(deserializer)? {
            Repr::S(s) => s.parse::<u128>().map_err(serde::de::Error::custom),
            Repr::U(n) => Ok(n as u128),
            Repr::I(n) => u128::try_from(n).map_err(serde::de::Error::custom),
        }
    }
}

#[derive(Default, Clone, Debug, PartialEq, Hash, serde::Serialize, serde::Deserialize)]
pub struct ValueInfo {
    name: String,
    #[serde(with = "u128_as_string")]
    type_id_hash: u128, // stable type fingerprint, see type_id_hash()
    chosen_format: Option<OpticId>,
}

impl_stable_hash!(ValueInfo {
    name,
    type_id_hash,
    chosen_format
});

impl ValueInfo {
    pub fn new(name: String, type_id_hash: u128) -> Self {
        Self {
            name,
            type_id_hash,
            chosen_format: None,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    #[inline]
    pub fn type_id_hash(&self) -> u128 {
        self.type_id_hash
    }

    pub fn format(&self) -> &Option<OpticId> {
        &self.chosen_format
    }

    pub fn set_format(&mut self, format: OpticId) {
        self.chosen_format = Some(format);
    }

    pub fn reset_format(&mut self) {
        self.chosen_format = None;
    }
}

pub type Values = Vec<Box<dyn Value>>;

#[derive(Default, Debug)]
pub struct Values2D {
    values: Vec<Box<dyn Value>>,
    columns: Index,
}

impl Clone for Values2D {
    fn clone(&self) -> Self {
        Self {
            // Deref the Box first: `Box<dyn Value>` also implements Value, and calling
            // `cloned` on the Box itself would double-box and break every later downcast.
            values: self
                .values
                .iter()
                .map(|value| value.as_ref().cloned())
                .collect(),
            columns: self.columns,
        }
    }
}

impl Values2D {
    pub fn new(columns: Index, rows: Index, values: Vec<Box<dyn Value>>) -> Result<Self> {
        if ((columns * rows) as usize) != values.len() {
            return Err(SheetahError::InternalError(format!(
                "Dimensions of values do not match: {} x {} != {}",
                columns,
                rows,
                values.len()
            )));
        }
        Ok(Self { values, columns })
    }

    #[inline]
    pub fn get(&self, column: Index, row: Index) -> Result<&dyn Value> {
        let ind = self.index(column, row)?.raw() as usize;
        Ok(self.values[ind].as_ref())
    }

    #[inline]
    pub fn set(&mut self, column: Index, row: Index, value: Box<dyn Value>) -> Result<()> {
        let ind = self.index(column, row)?.raw() as usize;
        self.values[ind] = value;
        Ok(())
    }

    pub fn add_row(&mut self, row_index: Index, values: Values) -> Result<()> {
        let cols = self.columns().raw() as usize;
        if values.len() != cols {
            return Err(SheetahError::InternalError(format!(
                "Wrong number of values: Got {} expected {}",
                values.len(),
                cols
            )));
        }
        let target_row = row_index.raw() as usize;
        let old_rows = self.rows().raw() as usize;
        if target_row > old_rows {
            return Err(SheetahError::InternalError(format!(
                "Row index {} out of range 0..{}",
                target_row, old_rows
            )));
        }

        let mut new_values = Vec::with_capacity((old_rows + 1) * cols);
        let mut values_iter = values.into_iter();
        let old_values = std::mem::take(&mut self.values);
        let mut old_values_iter = old_values.into_iter();

        for r in 0..=old_rows {
            if r == target_row {
                for _ in 0..cols {
                    new_values.push(values_iter.next().unwrap());
                }
            } else {
                for _ in 0..cols {
                    new_values.push(old_values_iter.next().unwrap());
                }
            }
        }
        self.values = new_values;
        Ok(())
    }

    pub fn add_column(&mut self, column_index: Index, values: Values) -> Result<()> {
        let rows = self.rows().raw() as usize;
        let cols = self.columns().raw() as usize;
        if values.len() != rows {
            return Err(SheetahError::InternalError(format!(
                "Wrong number of values: Got {} expected {}",
                values.len(),
                rows
            )));
        }
        let target_col = column_index.raw() as usize;
        if target_col > cols {
            return Err(SheetahError::InternalError(format!(
                "Column index {} out of range 0..{}",
                target_col, cols
            )));
        }

        let mut new_values = Vec::with_capacity(rows * (cols + 1));
        let mut new_col_iter = values.into_iter();
        let old_values = std::mem::take(&mut self.values);
        let mut old_values_iter = old_values.into_iter();

        for _r in 0..rows {
            for c in 0..=(cols) {
                if c == target_col {
                    new_values.push(new_col_iter.next().unwrap());
                } else {
                    new_values.push(old_values_iter.next().unwrap());
                }
            }
        }
        self.values = new_values;
        self.columns = Index::new((cols + 1) as u32);
        Ok(())
    }

    /// Remove the row at `row_index`, shifting every later row up.
    pub fn remove_row(&mut self, row_index: Index) -> Result<()> {
        let cols = self.columns().raw() as usize;
        let old_rows = self.rows().raw() as usize;
        let target_row = row_index.raw() as usize;
        if target_row >= old_rows {
            return Err(SheetahError::InternalError(format!(
                "Row index {} out of range 0..{}",
                target_row, old_rows
            )));
        }

        let start = target_row * cols;
        let end = start + cols;
        self.values.drain(start..end);
        Ok(())
    }

    /// Remove the column at `column_index`, shifting every later column left.
    pub fn remove_column(&mut self, column_index: Index) -> Result<()> {
        let rows = self.rows().raw() as usize;
        let cols = self.columns().raw() as usize;
        let target_col = column_index.raw() as usize;
        if target_col >= cols {
            return Err(SheetahError::InternalError(format!(
                "Column index {} out of range 0..{}",
                target_col, cols
            )));
        }

        let mut it = std::mem::take(&mut self.values).into_iter();
        let mut new_values = Vec::with_capacity(rows * (cols - 1));
        for _ in 0..rows {
            for value in it.by_ref().take(target_col) {
                new_values.push(value);
            }
            let _ = it.next(); // removed column
            for value in it.by_ref().take(cols - 1 - target_col) {
                new_values.push(value);
            }
        }
        self.values = new_values;
        self.columns = Index::new((cols - 1) as u32);
        Ok(())
    }

    /// Move the column at `from` to `to`, shifting the columns in between. Field data travels
    /// with the position so the grid stays aligned with the stored column order.
    pub fn move_column(&mut self, from: Index, to: Index) -> Result<()> {
        let cols = self.columns().raw() as usize;
        let from_index = from.raw() as usize;
        let to_index = to.raw() as usize;
        if from_index >= cols || to_index >= cols {
            return Err(SheetahError::InternalError(format!(
                "Column index {} or {} out of range 0..{}",
                from_index, to_index, cols
            )));
        }
        if from_index == to_index {
            return Ok(());
        }

        let mut new_values = Vec::with_capacity(self.values.len());
        let old_values = std::mem::take(&mut self.values);
        let mut row: Vec<Box<dyn Value>> = Vec::with_capacity(cols);
        for value in old_values {
            row.push(value);
            if row.len() == cols {
                let moved = row.remove(from_index);
                row.insert(to_index, moved);
                new_values.append(&mut row);
            }
        }
        self.values = new_values;
        Ok(())
    }

    #[inline]
    pub fn pos(&self, index: Index) -> Result<Pos> {
        if index.raw() as usize >= self.len() {
            return Err(SheetahError::InternalError(format!(
                "Index {} out of range 0..{}",
                index,
                self.len()
            )));
        }
        // TODO(perf): Avoid divide methods
        Ok(Pos {
            column: (index.raw() % self.columns.raw()).into(),
            row: (index.raw() / self.columns.raw()).into(),
        })
    }

    #[inline]
    pub fn index(&self, column: Index, row: Index) -> Result<Index> {
        if row >= self.rows() {
            return Err(SheetahError::InternalError(format!(
                "Row {} out of range 0..{}",
                row,
                self.rows()
            )));
        }
        if column >= self.columns() {
            return Err(SheetahError::InternalError(format!(
                "Column {} out of range 0..{}",
                column,
                self.columns()
            )));
        }
        Ok(Index::new(row * self.columns) + column)
    }

    #[inline]
    pub fn columns(&self) -> Index {
        self.columns
    }

    #[inline]
    pub fn rows(&self) -> Index {
        if self.columns.raw() == 0 {
            return Index::new(0);
        }
        // TODO(perf): Avoid divide methods
        ((self.len() as u32) / self.columns.raw()).into()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    #[inline]
    pub fn dims(&self) -> Pos {
        Pos {
            column: self.columns(),
            row: self.rows(),
        }
    }
}

pub struct Values2DRef<'a> {
    values: Vec<&'a dyn Value>,
    columns: Index,
}

impl<'a> Values2DRef<'a> {
    pub fn new(columns: Index, rows: Index, values: Vec<&'a dyn Value>) -> Result<Self> {
        if ((columns * rows) as usize) != values.len() {
            return Err(SheetahError::InternalError(format!(
                "Dimensions of values do not match: {} x {} != {}",
                columns,
                rows,
                values.len()
            )));
        }
        Ok(Self { values, columns })
    }

    #[inline]
    pub fn get(&self, column: Index, row: Index) -> &dyn Value {
        let ind = self.index(column, row).raw() as usize;
        self.values[ind]
    }

    #[inline]
    pub fn pos(&self, index: Index) -> Pos {
        // TODO(perf): Avoid divide methods
        Pos {
            column: (index.raw() % self.columns.raw()).into(),
            row: (index.raw() / self.columns.raw()).into(),
        }
    }

    #[inline]
    pub fn index(&self, column: Index, row: Index) -> Index {
        Index::new(row * self.columns) + column
    }

    #[inline]
    pub fn columns(&self) -> Index {
        self.columns
    }

    #[inline]
    pub fn rows(&self) -> Index {
        if self.columns.raw() == 0 {
            return Index::new(0);
        }
        // TODO(perf): Avoid divide methods
        ((self.len() as u32) / self.columns.raw()).into()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    #[inline]
    pub fn dims(&self) -> Pos {
        Pos {
            column: self.columns(),
            row: self.rows(),
        }
    }
}
