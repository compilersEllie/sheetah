//! Shared error and result types for `sheetah-model`.

use crate::editor::Index;
use crate::note::{NoteId, NoteUid};
use crate::table::{TableId, TableName};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum SheetahError {
    #[error("Table not found: {0:?}")]
    TableNotFound(TableId),

    #[error("Table with name '{0:?}' already exists")]
    DuplicateTable(Option<TableName>),

    #[error("Invalid table name: {0:?}")]
    InvalidTableName(String),

    #[error("Invalid column name: {0:?}")]
    InvalidColumnName(String),

    #[error("Invalid {kind} value: {value:?}")]
    InvalidCellValue { kind: String, value: String },

    #[error("{0}")]
    FormulaError(String),

    #[error("SQLite database uses the legacy JSON format; recreate the database")]
    LegacySqliteFormat,

    #[error("Dimension mismatch: expected {expected}, found {found}")]
    DimensionMismatch { expected: Index, found: Index },

    #[error("Invalid index: {0:?}")]
    InvalidIndex(Index),

    #[error("Backend error: Backend kind {0} not found")]
    NoBackendKindError(String),

    #[error("Backend error: Backend {0} not found")]
    NoBackendError(String),

    #[error("Backend error: {0}")]
    BackendError(String),

    #[error("Invalid note id: {0:?}")]
    InvalidNoteId(String),

    #[error("Invalid note uid: {0:?}")]
    InvalidNoteUid(String),

    #[error("Note not found: {0}")]
    NoteNotFound(NoteUid),

    #[error("Invalid frontmatter in note {id}: {reason}")]
    InvalidNoteFrontmatter { id: NoteId, reason: String },

    #[error("Note store error: {0}")]
    NoteStoreError(String),

    #[error("Invalid reference: {0}")]
    InvalidReference(String),

    #[error("Tree node not found: {0}")]
    TreeNodeNotFound(String),

    #[error("Tree node already exists: {0}")]
    TreeNodeExists(String),

    #[error("Invalid tree operation: {0}")]
    InvalidTreeOperation(String),

    #[error("Content not found: {0}")]
    ContentNotFound(String),

    #[error("Unsupported content source: {0}")]
    UnsupportedContent(String),

    #[error("Settings error: {0}")]
    SettingsError(String),

    #[error("Internal error: {0}")]
    InternalError(String),

    #[error("CSV error: {0}")]
    Csv(String),
}

pub type Result<T> = std::result::Result<T, SheetahError>;
