use crate::error::Result;
use crate::schema::ColumnSchema;
use crate::{
    editor::{Index, Pos},
    error::SheetahError,
    value::ValueInfo,
};
use stable_hash::{FieldAddress, StableHash, StableHasher, impl_stable_hash};

pub type FieldId = u32;

#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum SortOrder {
    Ascending,
    Descending,
}

impl StableHash for SortOrder {
    fn stable_hash<H: StableHasher>(&self, field_address: H::Addr, state: &mut H) {
        match self {
            SortOrder::Ascending => {
                1.stable_hash(field_address.child(0), state);
                state.write(field_address, &[]);
            }
            SortOrder::Descending => { /* no effect */ }
        }
    }
}

#[derive(Default, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Shape {
    fields: Vec<FieldInfo>,
    pub columns: Dimension,
    pub rows: Dimension,
}

impl_stable_hash!(Shape {
    fields,
    columns,
    rows
});

// Schema metadata is intentionally excluded from `TableId`; stored ids must survive inference and
// manual overrides.
impl StableHash for ColumnSchema {
    fn stable_hash<H: StableHasher>(&self, _field_address: H::Addr, _state: &mut H) {}
}

impl Shape {
    #[inline]
    pub fn fields(&self) -> &[FieldInfo] {
        &self.fields
    }

    #[inline]
    pub fn dims(&self) -> Pos {
        Pos {
            column: self.columns.len(),
            row: self.rows.len(),
        }
    }

    pub fn add_field(&mut self, info: FieldInfo) -> Result<()> {
        self.fields.push(info);
        Ok(())
    }

    #[inline]
    pub fn field(&self, id: FieldId) -> Option<&FieldInfo> {
        self.fields.iter().find(|field| *field.id() == id)
    }

    #[inline]
    pub fn field_mut(&mut self, id: FieldId) -> Option<&mut FieldInfo> {
        self.fields.iter_mut().find(|field| *field.id() == id)
    }

    pub fn upsert_field(&mut self, info: FieldInfo) {
        match self.field_mut(*info.id()) {
            Some(existing) => *existing = info,
            None => self.fields.push(info),
        }
    }

    /// Remove a field's metadata. Dimensions are untouched: removing a field from an order is a
    /// separate decision. Returns whether the field existed.
    pub fn remove_field(&mut self, id: FieldId) -> bool {
        let before = self.fields.len();
        self.fields.retain(|field| *field.id() != id);
        before != self.fields.len()
    }
    // TODO(feat): Calculate the remainder, fields and their types, after taking out columns and rows, for each cell. #2
}

#[derive(Default, Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Dimension {
    order: Vec<FieldId>,
    sort: Vec<(FieldId, SortOrder)>,
}

impl_stable_hash!(Dimension { order, sort });

impl Dimension {
    #[inline]
    pub fn order(&self) -> &[FieldId] {
        &self.order
    }

    #[inline]
    pub fn sort(&self) -> &[(FieldId, SortOrder)] {
        &self.sort
    }

    #[inline]
    pub fn len(&self) -> Index {
        (self.order.len() as u32).into()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn add(&mut self, index: Option<usize>, id: FieldId) -> Result<()> {
        // TODO(bug): Check for duplicate fieldIds. #3
        if let Some(index) = index
            && index < self.order.len()
        {
            self.order.insert(index, id);
        } else {
            self.order.push(id);
        }
        Ok(())
    }

    /// Remove a field from this dimension, together with any sort entries for it. Returns
    /// whether the field was part of the order.
    pub fn remove(&mut self, id: FieldId) -> bool {
        let before = self.order.len();
        self.order.retain(|existing| *existing != id);
        self.sort.retain(|(existing, _)| *existing != id);
        before != self.order.len()
    }

    /// Move the field at `from` to `to`, shifting the fields in between. Storage ids are never
    /// rekeyed: only the position changes.
    pub fn move_field(&mut self, from: usize, to: usize) -> Result<()> {
        if from >= self.order.len() || to >= self.order.len() {
            return Err(SheetahError::InternalError(format!(
                "Field position {} or {} out of range 0..{}",
                from,
                to,
                self.order.len()
            )));
        }
        if from == to {
            return Ok(());
        }
        let id = self.order.remove(from);
        self.order.insert(to, id);
        Ok(())
    }

    pub fn add_sort(&mut self, id: FieldId, order: SortOrder) {
        // Avoid duplicates.
        self.sort.retain(|(o_id, _o_order)| *o_id != id);
        self.sort.push((id, order));
    }

    pub fn reset_sort(&mut self) {
        self.sort.clear();
    }

    // TODO(feat): Calculate the remainder (fields and types) for each cell.
}

#[derive(Clone, Debug, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FieldInfo {
    id: FieldId, // Unique ID per table.
    name: Option<String>,
    kind: ValueInfo, // Including type and format.
    /// Effective column type and whether it was inferred or chosen explicitly.
    #[serde(default)]
    schema: ColumnSchema,
}

impl_stable_hash!(FieldInfo {
    id,
    name,
    kind,
    schema
});

impl FieldInfo {
    pub fn new(id: FieldId, name: Option<String>, kind: ValueInfo) -> Self {
        Self {
            id,
            name,
            kind,
            schema: ColumnSchema::default(),
        }
    }

    pub fn id(&self) -> &FieldId {
        &self.id
    }

    pub fn set_id(&mut self, id: FieldId) -> Result<()> {
        if self.id != 0 {
            return Err(SheetahError::InternalError(format!(
                "Field already has id {}",
                self.id
            )));
        }
        self.id = id;
        Ok(())
    }

    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or("unnamed")
    }

    /// The persisted name, if one has been set.
    pub fn stored_name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Validate and canonicalize a user-facing column name. Every caller that writes a stored name
    /// crosses this seam so trimming and control-character rejection cannot drift.
    pub fn validate_name(name: &str) -> Result<String> {
        let name = name.trim().to_string();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(SheetahError::InvalidColumnName(name));
        }
        Ok(name)
    }

    pub fn set_name(&mut self, name: String) -> Result<()> {
        self.name = Some(Self::validate_name(&name)?);
        Ok(())
    }

    pub fn kind(&self) -> &ValueInfo {
        &self.kind
    }

    pub fn kind_mut(&mut self) -> &mut ValueInfo {
        &mut self.kind
    }

    pub fn set_kind(&mut self, kind: ValueInfo) {
        self.kind = kind;
    }

    #[inline]
    pub fn schema(&self) -> ColumnSchema {
        self.schema
    }

    #[inline]
    pub fn set_schema(&mut self, schema: ColumnSchema) {
        self.schema = schema;
    }
}
