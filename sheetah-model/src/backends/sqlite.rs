use crate::backend::{Backend, BackendFeature, BackendKind, BackendOptions, TableSummary};
use crate::backends::in_memory::InMemoryBackend;
use crate::editor::{Index, Pos, View};
use crate::error::{Result, SheetahError};
use crate::executor::{ComputeHandle, shared_compute_handle};
use crate::schema::{ColumnKind, ColumnSchema, SchemaSource, is_blank, parse_for};
use crate::shape::{Dimension, FieldId, FieldInfo, SortOrder};
use crate::table::{Table, TableId, TableName};
use crate::value::{Value, ValueInfo, Values, Values2D, Values2DRef};
use crate::view::{ViewDefinition, ViewId, ViewSpec};
use async_trait::async_trait;
use rusqlite::{Connection, OptionalExtension, params, types::ValueRef};
use std::any::Any;
use std::collections::HashSet;
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::{Mutex, RwLock};

const FORMAT_VERSION: &str = "typed-wide-v1";

/// Relational metadata. Cell values are never stored here: each spreadsheet table gets its own
/// wide table with native SQLite column affinities.
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sheetah_meta_tables (
    id BLOB PRIMARY KEY,
    name TEXT,
    clash INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS sheetah_meta_dependencies (
    table_id BLOB NOT NULL,
    dependency_name TEXT NOT NULL,
    dependency_clash INTEGER NOT NULL,
    dependency_id BLOB NOT NULL,
    PRIMARY KEY (table_id, dependency_name)
);
CREATE TABLE IF NOT EXISTS sheetah_meta_derivations (
    table_id BLOB NOT NULL,
    ordinal INTEGER NOT NULL,
    optic_id TEXT NOT NULL,
    PRIMARY KEY (table_id, ordinal)
);
CREATE TABLE IF NOT EXISTS sheetah_meta_fields (
    table_id BLOB NOT NULL,
    field_id INTEGER NOT NULL,
    name TEXT,
    kind_name TEXT,
    kind_type_id TEXT NOT NULL,
    kind_format TEXT,
    source TEXT NOT NULL,
    column_kind TEXT NOT NULL,
    number_kind TEXT,
    PRIMARY KEY (table_id, field_id)
);
CREATE TABLE IF NOT EXISTS sheetah_meta_dimensions (
    table_id BLOB NOT NULL,
    axis TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    field_id INTEGER NOT NULL,
    PRIMARY KEY (table_id, axis, ordinal)
);
CREATE TABLE IF NOT EXISTS sheetah_meta_sorts (
    table_id BLOB NOT NULL,
    axis TEXT NOT NULL,
    field_id INTEGER NOT NULL,
    ordinal INTEGER NOT NULL,
    direction TEXT NOT NULL,
    PRIMARY KEY (table_id, axis, field_id)
);
CREATE TABLE IF NOT EXISTS sheetah_meta_tags (
    owner_kind TEXT NOT NULL,
    owner_id TEXT NOT NULL,
    tag TEXT NOT NULL,
    PRIMARY KEY (owner_kind, owner_id, tag)
);
CREATE INDEX IF NOT EXISTS sheetah_meta_tags_by_tag
    ON sheetah_meta_tags(tag, owner_kind, owner_id);
CREATE TABLE IF NOT EXISTS sheetah_meta_views (
    view_id INTEGER NOT NULL,
    table_id BLOB NOT NULL,
    name TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    definition TEXT NOT NULL,
    PRIMARY KEY (table_id, view_id)
);
CREATE TABLE IF NOT EXISTS sheetah_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
";

const ACTIVE_TABLE_KEY: &str = "active_table";
/// Per-table active view rows in `sheetah_meta`, mirroring `active_table`: one key per stored table id.
const ACTIVE_VIEW_KEY_PREFIX: &str = "active_view_";
const FORMAT_KEY: &str = "schema_format";

fn active_view_key(table_id: TableId) -> String {
    format!("{ACTIVE_VIEW_KEY_PREFIX}{}", table_id.raw())
}

fn table_id_bytes(id: TableId) -> [u8; 16] {
    id.raw().to_be_bytes()
}

fn table_id_from_bytes(bytes: &[u8]) -> Result<TableId> {
    let bytes: [u8; 16] = bytes
        .try_into()
        .map_err(|_| backend_error("read sqlite table id", "expected a 16-byte id"))?;
    Ok(TableId::new(u128::from_be_bytes(bytes)))
}

fn data_table_name(id: TableId) -> String {
    use std::fmt::Write as _;

    let mut name = String::with_capacity(44);
    name.push_str("sheetah_data_");
    for byte in table_id_bytes(id) {
        let _ = write!(name, "{byte:02x}");
    }
    name
}

fn field_column_name(field_id: FieldId) -> String {
    format!("col_{field_id}")
}

fn quoted(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

fn as_any(value: &dyn Value) -> &dyn Any {
    value as &dyn Any
}

fn has_legacy_format(sqlite: &Connection) -> Result<bool> {
    let count: i64 = sqlite
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('tables', 'cells')",
            [],
            |row| row.get(0),
        )
        .map_err(|error| backend_error("detect sqlite format", error))?;
    Ok(count > 0)
}

fn ensure_tags_schema(sqlite: &Connection) -> Result<()> {
    let table: Option<String> = sqlite
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'sheetah_meta_tags'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| backend_error("detect sqlite tag table", error))?;
    if table.is_none() {
        return Ok(());
    }

    let mut statement = sqlite
        .prepare("PRAGMA table_info(sheetah_meta_tags)")
        .map_err(|error| backend_error("read sqlite tag schema", error))?;
    let columns = statement
        .query_map([], |row| {
            let notnull: i64 = row.get(3)?;
            Ok((
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                notnull != 0,
            ))
        })
        .map_err(|error| backend_error("read sqlite tag schema", error))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|error| backend_error("read sqlite tag schema", error))?;

    let expected = [
        ("owner_kind", "TEXT", true),
        ("owner_id", "TEXT", true),
        ("tag", "TEXT", true),
    ];
    if columns.len() != expected.len()
        || !columns.iter().zip(expected).all(|(column, want)| {
            column.0 == want.0 && column.1.eq_ignore_ascii_case(want.1) && column.2 == want.2
        })
    {
        return Err(SheetahError::BackendError(
            "unsupported sqlite tag schema".to_string(),
        ));
    }
    Ok(())
}

fn check_format(sqlite: &mut Connection) -> Result<()> {
    let stored: Option<String> = sqlite
        .query_row(
            "SELECT value FROM sheetah_meta WHERE key = ?",
            params![FORMAT_KEY],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| backend_error("read sqlite format", error))?;
    match stored {
        None => {
            sqlite
                .execute(
                    "INSERT INTO sheetah_meta (key, value) VALUES (?, ?)",
                    params![FORMAT_KEY, FORMAT_VERSION],
                )
                .map_err(|error| backend_error("store sqlite format", error))?;
            Ok(())
        }
        Some(value) if value == FORMAT_VERSION => Ok(()),
        Some(value) => Err(SheetahError::BackendError(format!(
            "unsupported sqlite schema format: {value}"
        ))),
    }
}

fn sql_value(value: &dyn Value, kind: ColumnKind) -> Result<rusqlite::types::Value> {
    if is_blank(value) {
        return Ok(rusqlite::types::Value::Null);
    }
    // Formula cells persist their text, not the cached result: the session recalculates the cache
    // on load, and the text keeps the formula queryable in the wide column.
    if let Some(formula) = as_any(value).downcast_ref::<crate::value::FormulaValue>() {
        return Ok(rusqlite::types::Value::Text(formula.text.clone()));
    }
    // Canonicalize through the effective column schema before binding, so a schema change or a
    // widening inference cannot leave a value whose concrete Rust type disagrees with the column.
    let typed = parse_for(kind, &value.to_text())?;
    let any = as_any(typed.as_ref());
    match kind {
        ColumnKind::Bool => {
            let boolean = any
                .downcast_ref::<bool>()
                .ok_or_else(|| backend_error("store native bool", "expected bool"))?;
            Ok(rusqlite::types::Value::Integer(*boolean as i64))
        }
        ColumnKind::Text | ColumnKind::Date | ColumnKind::Note => {
            Ok(rusqlite::types::Value::Text(typed.to_text()))
        }
        ColumnKind::Number(number) => {
            use crate::schema::NumberKind;
            let integer = |number: i128| -> Result<rusqlite::types::Value> {
                let value = i64::try_from(number).map_err(|_| {
                    backend_error(
                        "store native integer",
                        "value is outside SQLite INTEGER range",
                    )
                })?;
                Ok(rusqlite::types::Value::Integer(value))
            };
            match number {
                NumberKind::I8 => integer(
                    *any.downcast_ref::<i8>()
                        .ok_or_else(|| backend_error("store native integer", "expected i8"))?
                        as i128,
                ),
                NumberKind::I16 => integer(
                    *any.downcast_ref::<i16>()
                        .ok_or_else(|| backend_error("store native integer", "expected i16"))?
                        as i128,
                ),
                NumberKind::I32 => integer(
                    *any.downcast_ref::<i32>()
                        .ok_or_else(|| backend_error("store native integer", "expected i32"))?
                        as i128,
                ),
                NumberKind::I64 => integer(
                    *any.downcast_ref::<i64>()
                        .ok_or_else(|| backend_error("store native integer", "expected i64"))?
                        as i128,
                ),
                NumberKind::I128 => integer(
                    *any.downcast_ref::<i128>()
                        .ok_or_else(|| backend_error("store native integer", "expected i128"))?,
                ),
                NumberKind::F32 => {
                    let decimal = *any
                        .downcast_ref::<f32>()
                        .ok_or_else(|| backend_error("store native real", "expected f32"))?;
                    Ok(rusqlite::types::Value::Real(decimal as f64))
                }
                NumberKind::F64 => {
                    let decimal = *any
                        .downcast_ref::<f64>()
                        .ok_or_else(|| backend_error("store native real", "expected f64"))?;
                    Ok(rusqlite::types::Value::Real(decimal))
                }
            }
        }
    }
}

fn value_from_sql(
    row: &rusqlite::Row<'_>,
    index: usize,
    kind: ColumnKind,
) -> Result<Box<dyn Value>> {
    let value = row
        .get_ref(index)
        .map_err(|error| backend_error("read native value", error))?;
    match value {
        ValueRef::Null => Ok(Box::new(crate::value::Blank)),
        ValueRef::Integer(number) => match kind {
            ColumnKind::Bool => Ok(Box::new(number != 0)),
            ColumnKind::Text | ColumnKind::Date | ColumnKind::Note => {
                parse_for(kind, &number.to_string())
            }
            ColumnKind::Number(crate::schema::NumberKind::F32) => Ok(Box::new(number as f32)),
            ColumnKind::Number(crate::schema::NumberKind::F64) => Ok(Box::new(number as f64)),
            ColumnKind::Number(crate::schema::NumberKind::I8) => {
                Ok(Box::new(i8::try_from(number).map_err(|error| {
                    backend_error("read native integer", error)
                })?))
            }
            ColumnKind::Number(crate::schema::NumberKind::I16) => {
                Ok(Box::new(i16::try_from(number).map_err(|error| {
                    backend_error("read native integer", error)
                })?))
            }
            ColumnKind::Number(crate::schema::NumberKind::I32) => {
                Ok(Box::new(i32::try_from(number).map_err(|error| {
                    backend_error("read native integer", error)
                })?))
            }
            ColumnKind::Number(crate::schema::NumberKind::I64) => Ok(Box::new(number)),
            ColumnKind::Number(crate::schema::NumberKind::I128) => Ok(Box::new(number as i128)),
        },
        ValueRef::Real(number) => match kind {
            ColumnKind::Number(crate::schema::NumberKind::F32) => Ok(Box::new(number as f32)),
            ColumnKind::Number(crate::schema::NumberKind::F64) => Ok(Box::new(number)),
            ColumnKind::Text | ColumnKind::Date | ColumnKind::Note => {
                parse_for(kind, &number.to_string())
            }
            _ => Err(backend_error(
                "read native value",
                "expected REAL, INTEGER or TEXT for this kind",
            )),
        },
        ValueRef::Text(text) | ValueRef::Blob(text) => {
            let text = std::str::from_utf8(text)
                .map_err(|error| backend_error("read native text", error))?;
            // Stored formula text (any leading-`=` cell the app can produce) reloads as a formula
            // cell with an empty cache; the session recalculates it right after loading.
            if crate::formula::is_stored_formula(text) {
                return Ok(Box::new(crate::value::FormulaValue {
                    text: text.to_string(),
                    cached: None,
                }));
            }
            parse_for(kind, text)
        }
    }
}

fn load_dimension(sqlite: &Connection, id: &[u8], axis: &str) -> Result<Dimension> {
    let mut dimension = Dimension::default();
    let mut statement = sqlite
        .prepare(
            "SELECT field_id FROM sheetah_meta_dimensions
             WHERE table_id = ? AND axis = ? ORDER BY ordinal",
        )
        .map_err(|error| backend_error("prepare sqlite dimensions", error))?;
    let fields = statement
        .query_map(params![id, axis], |row| row.get::<_, i64>(0))
        .map_err(|error| backend_error("read sqlite dimensions", error))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| backend_error("collect sqlite dimensions", error))?;
    for field in fields {
        dimension.add(None, field as FieldId)?;
    }
    Ok(dimension)
}

fn load_sorts(sqlite: &Connection, id: &[u8], axis: &str, dimension: &mut Dimension) -> Result<()> {
    let mut statement = sqlite
        .prepare(
            "SELECT field_id, ordinal, direction FROM sheetah_meta_sorts
             WHERE table_id = ? AND axis = ? ORDER BY ordinal",
        )
        .map_err(|error| backend_error("prepare sqlite sorts", error))?;
    let sorts = statement
        .query_map(params![id, axis], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|error| backend_error("read sqlite sorts", error))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| backend_error("collect sqlite sorts", error))?;
    for (field_id, ordinal, direction) in sorts {
        let order = match direction.as_str() {
            "ascending" => SortOrder::Ascending,
            "descending" => SortOrder::Descending,
            other => {
                return Err(backend_error(
                    "read sqlite sort",
                    format!("unknown direction {other}"),
                ));
            }
        };
        let _ = ordinal;
        dimension.add_sort(field_id as FieldId, order);
    }
    Ok(())
}

fn load_table_metadata(sqlite: &Connection, id: &[u8]) -> Result<Table> {
    let (name, clash): (Option<String>, i64) = sqlite
        .query_row(
            "SELECT name, clash FROM sheetah_meta_tables WHERE id = ?",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|error| backend_error("read sqlite table metadata", error))?;
    let mut table = match name {
        Some(name) => Table::named(TableName {
            name: Some(name),
            clash: clash as u32,
        }),
        None => Table::unnamed(),
    };

    let mut dependencies = sqlite
        .prepare(
            "SELECT dependency_name, dependency_clash, dependency_id FROM sheetah_meta_dependencies
             WHERE table_id = ? ORDER BY dependency_name",
        )
        .map_err(|error| backend_error("prepare sqlite dependencies", error))?;
    let dependencies = dependencies
        .query_map(params![id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })
        .map_err(|error| backend_error("read sqlite dependencies", error))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| backend_error("collect sqlite dependencies", error))?;
    for (name, clash, id_bytes) in dependencies {
        table.dependencies.insert(
            TableName {
                name: Some(name),
                clash: clash as u32,
            },
            table_id_from_bytes(&id_bytes)?,
        );
    }

    let mut derivations = sqlite
        .prepare(
            "SELECT optic_id FROM sheetah_meta_derivations WHERE table_id = ? ORDER BY ordinal",
        )
        .map_err(|error| backend_error("prepare sqlite derivations", error))?;
    let derivations = derivations
        .query_map(params![id], |row| row.get::<_, String>(0))
        .map_err(|error| backend_error("read sqlite derivations", error))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| backend_error("collect sqlite derivations", error))?;
    for optic in derivations {
        let id = optic
            .parse::<u128>()
            .map_err(|error| backend_error("read sqlite derivation", error))?;
        table.derivation.push(crate::optic::OpticId::new(id));
    }

    let mut fields = sqlite
        .prepare(
            "SELECT field_id, name, kind_name, kind_type_id, kind_format,
                    source, column_kind, number_kind
             FROM sheetah_meta_fields WHERE table_id = ? ORDER BY field_id",
        )
        .map_err(|error| backend_error("prepare sqlite fields", error))?;
    let fields = fields
        .query_map(params![id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, Option<String>>(7)?,
            ))
        })
        .map_err(|error| backend_error("read sqlite fields", error))?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|error| backend_error("collect sqlite fields", error))?;
    for (field_id, name, kind_name, kind_type_id, kind_format, source, column_kind, number_kind) in
        fields
    {
        let kind =
            ColumnKind::from_parts(&column_kind, number_kind.as_deref()).ok_or_else(|| {
                backend_error("read sqlite field", format!("unknown kind {column_kind}"))
            })?;
        let source = SchemaSource::from_storage(&source).ok_or_else(|| {
            backend_error(
                "read sqlite field",
                format!("unknown schema source {source}"),
            )
        })?;
        let type_id_hash = kind_type_id
            .parse::<u128>()
            .map_err(|error| backend_error("read sqlite field", error))?;
        let mut value_info = ValueInfo::new(kind_name.unwrap_or_default(), type_id_hash);
        if let Some(format) = kind_format {
            let optic = format
                .parse::<u128>()
                .map_err(|error| backend_error("read sqlite field format", error))?;
            value_info.set_format(crate::optic::OpticId::new(optic));
        }
        let mut info = FieldInfo::new(field_id as FieldId, name, value_info);
        info.set_schema(ColumnSchema { kind, source });
        table.shape.add_field(info)?;
    }

    table.shape.columns = load_dimension(sqlite, id, "columns")?;
    table.shape.rows = load_dimension(sqlite, id, "rows")?;
    load_sorts(sqlite, id, "columns", &mut table.shape.columns)?;
    load_sorts(sqlite, id, "rows", &mut table.shape.rows)?;
    Ok(table)
}

fn load_tags(
    sqlite: &Connection,
) -> Result<std::collections::HashMap<crate::tags::TaggedItem, std::collections::BTreeSet<String>>>
{
    let mut statement = sqlite
        .prepare("SELECT owner_kind, owner_id, tag FROM sheetah_meta_tags")
        .map_err(|error| backend_error("prepare sqlite tags", error))?;
    let mut tags = std::collections::HashMap::<
        crate::tags::TaggedItem,
        std::collections::BTreeSet<String>,
    >::new();
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .map_err(|error| backend_error("load sqlite tags", error))?;
    for row in rows {
        let (owner_kind, owner_id, tag) =
            row.map_err(|error| backend_error("read sqlite tag", error))?;
        let Some(normalized) = crate::tags::normalize_tag(&tag) else {
            continue;
        };
        if owner_kind != "table" {
            continue;
        }
        let raw = u128::from_str_radix(&owner_id, 16)
            .map_err(|error| backend_error("read sqlite tag owner", error))?;
        tags.entry(crate::tags::TaggedItem::Table(TableId::new(raw)))
            .or_default()
            .insert(normalized);
    }
    Ok(tags)
}

/// Load every stored view definition, ordered by (ordinal, view id). The `definition` column is
/// the serialized `ViewSpec`; rows with unparsable definitions are hard errors, not skipped,
/// because silently dropping a view would change what the user sees on load.
fn load_views(sqlite: &Connection) -> Result<Vec<ViewDefinition>> {
    let mut statement = sqlite
        .prepare(
            "SELECT view_id, table_id, name, ordinal, definition
             FROM sheetah_meta_views
             ORDER BY ordinal, view_id",
        )
        .map_err(|error| backend_error("prepare sqlite views", error))?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(|error| backend_error("load sqlite views", error))?;
    let mut views = Vec::new();
    for row in rows {
        let (view_id, table_id, name, ordinal, definition) =
            row.map_err(|error| backend_error("read sqlite view", error))?;
        let table_id = table_id_from_bytes(&table_id)?;
        let spec: ViewSpec = serde_json::from_str(&definition)
            .map_err(|error| backend_error("read sqlite view definition", error))?;
        views.push(ViewDefinition {
            id: crate::view::ViewId::new(view_id.max(0) as u32),
            table_id,
            name,
            ordinal: ordinal.max(0) as u32,
            spec,
        });
    }
    Ok(views)
}

fn load_cells(sqlite: &Connection, id: TableId, table: &Table) -> Result<Values2D> {
    let columns = table.shape.columns.order();
    let rows = table.shape.rows.order().len();
    if columns.is_empty() || rows == 0 {
        return Values2D::new(
            Index::new(columns.len() as u32),
            Index::new(rows as u32),
            Vec::new(),
        );
    }
    let kinds: Vec<ColumnKind> = columns
        .iter()
        .map(|field_id| {
            table
                .shape
                .field(*field_id)
                .map_or(ColumnSchema::default(), |field| field.schema())
                .kind
        })
        .collect();
    let select_list = columns
        .iter()
        .map(|field_id| quoted(&field_column_name(*field_id)))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT _row, {select_list} FROM {} ORDER BY _row",
        quoted(&data_table_name(id))
    );
    let mut statement = sqlite
        .prepare(&sql)
        .map_err(|error| backend_error("prepare sqlite cell table", error))?;
    let mut rows_iter = statement
        .query([])
        .map_err(|error| backend_error("read sqlite cell table", error))?;
    let mut values = Vec::with_capacity(rows * columns.len());
    let mut loaded_rows = 0usize;
    while let Some(row) = rows_iter
        .next()
        .map_err(|error| backend_error("read sqlite cell row", error))?
    {
        for (index, kind) in kinds.iter().enumerate() {
            values.push(value_from_sql(row, index + 1, *kind)?);
        }
        loaded_rows += 1;
    }
    if loaded_rows != rows {
        return Err(backend_error(
            "read sqlite cell table",
            format!("expected {rows} rows, found {loaded_rows}"),
        ));
    }
    Values2D::new(
        Index::new(columns.len() as u32),
        Index::new(rows as u32),
        values,
    )
}

/// Rename the pre-namespace metadata and data tables in place.
///
/// Older databases used `sheetah_*` metadata tables and `table_<id>` data tables.
/// The content format is unchanged, so this is a name migration in one
/// transaction; it is a no-op on new or already-migrated databases.
fn migrate_namespace(sqlite: &mut Connection) -> Result<()> {
    let old_meta: i64 = sqlite
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'meta'",
            [],
            |row| row.get(0),
        )
        .map_err(|error| backend_error("detect sqlite namespace", error))?;
    if old_meta == 0 {
        return Ok(());
    }
    let transaction = sqlite
        .transaction()
        .map_err(|error| backend_error("begin sqlite namespace migration", error))?;
    for (old, new) in [
        ("sheetah_tables", "sheetah_meta_tables"),
        ("sheetah_dependencies", "sheetah_meta_dependencies"),
        ("sheetah_derivations", "sheetah_meta_derivations"),
        ("sheetah_fields", "sheetah_meta_fields"),
        ("sheetah_dimensions", "sheetah_meta_dimensions"),
        ("sheetah_sorts", "sheetah_meta_sorts"),
        ("sheetah_tags", "sheetah_meta_tags"),
        ("sheetah_views", "sheetah_meta_views"),
        ("meta", "sheetah_meta"),
    ] {
        let exists: i64 = transaction
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
                params![old],
                |row| row.get(0),
            )
            .map_err(|error| backend_error("detect sqlite namespace table", error))?;
        if exists > 0 {
            transaction
                .execute(
                    &format!("ALTER TABLE {} RENAME TO {}", quoted(old), quoted(new)),
                    [],
                )
                .map_err(|error| backend_error("rename sqlite namespace table", error))?;
        }
    }
    // The tag index follows its table; the new schema recreates it under the new name.
    transaction
        .execute("DROP INDEX IF EXISTS sheetah_tags_by_tag", [])
        .map_err(|error| backend_error("drop sqlite tag index", error))?;
    let data_tables: Vec<String> = {
        let mut statement = transaction
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'table\\_%' ESCAPE '\\'",
            )
            .map_err(|error| backend_error("prepare sqlite data tables", error))?;
        statement
            .query_map([], |row| row.get(0))
            .map_err(|error| backend_error("read sqlite data tables", error))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|error| backend_error("collect sqlite data tables", error))?
    };
    for name in data_tables {
        let suffix = name
            .strip_prefix("table_")
            .expect("matched the data prefix");
        transaction
            .execute(
                &format!(
                    "ALTER TABLE {} RENAME TO {}",
                    quoted(&name),
                    quoted(&format!("sheetah_data_{suffix}"))
                ),
                [],
            )
            .map_err(|error| backend_error("rename sqlite data table", error))?;
    }
    transaction
        .commit()
        .map_err(|error| backend_error("commit sqlite namespace migration", error))
}

#[derive(Debug)]
pub struct SqliteBackend {
    options: BackendOptions,
    memory: InMemoryBackend,
    connection: Mutex<Option<Connection>>,
    /// Offloads the synchronous rusqlite work so async callers never block an executor thread.
    compute: ComputeHandle,
    /// Tables whose in-memory mirror diverges from the database (perf slice 3).
    /// `flush` rewrites only these; a removed table stays in the set until the
    /// flush that drops its data table and metadata rows.
    dirty_tables: HashSet<TableId>,
    /// The tags/views sections diverge from the database; `flush` rewrites
    /// them wholesale (they are small next to cell data).
    dirty_meta: bool,
    /// True until a setup load (or a successful full flush) makes the mirror
    /// equal the database, so a clean flush can be a no-op.
    needs_full_flush: bool,
}

impl SqliteBackend {
    pub fn new(options: BackendOptions) -> Self {
        Self {
            memory: InMemoryBackend::new(options.clone()),
            options,
            connection: Mutex::new(None),
            compute: shared_compute_handle(),
            dirty_tables: HashSet::new(),
            dirty_meta: false,
            needs_full_flush: true,
        }
    }

    /// Record that `table`'s mirror state diverges from the database. Marked
    /// *before* delegating to the mirror: a failed delegate leaves a spurious
    /// mark (the next flush rewrites an unchanged table), while a missed mark
    /// would silently lose the change on reopen.
    fn mark_dirty(&mut self, table: TableId) {
        self.dirty_tables.insert(table);
    }

    fn mark_meta_dirty(&mut self) {
        self.dirty_meta = true;
    }

    /// Run `job` on the compute pool while holding the SQLite connection, then restore it.
    /// The connection mutex is held across the round trip, so concurrent `&self` callers queue
    /// instead of racing for the connection.
    async fn run_on_connection<T, F>(&self, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let mut guard = self.connection.lock().await;
        let connection = guard
            .take()
            .ok_or_else(|| backend_error("run sqlite operation", "backend is not set up"))?;
        let compute = self.compute.clone();
        let outcome = compute
            .run(move || {
                let mut connection = connection;
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&mut connection)))
                        .unwrap_or_else(|_| {
                            Err(SheetahError::InternalError(
                                "sqlite operation panicked".to_string(),
                            ))
                        });
                (connection, result)
            })
            .await;
        match outcome {
            Ok((connection, result)) => {
                *guard = Some(connection);
                result
            }
            Err(error) => Err(backend_error("run sqlite operation", error)),
        }
    }

    pub async fn snapshot(&self, table_id: &TableId) -> Result<Vec<Vec<String>>> {
        let data = self
            .memory
            .table_data()
            .get(table_id)
            .ok_or(SheetahError::TableNotFound(*table_id))?;

        if data.columns().raw() == 0 || data.rows().raw() == 0 {
            return Ok(Vec::new());
        }

        let mut rows = Vec::with_capacity(data.rows().raw() as usize);
        for row in 0..data.rows().raw() {
            let mut cells = Vec::with_capacity(data.columns().raw() as usize);
            for column in 0..data.columns().raw() {
                cells.push(data.get(Index::new(column), Index::new(row))?.to_text());
            }
            rows.push(cells);
        }
        Ok(rows)
    }

    pub async fn active_table(&self) -> Result<Option<TableId>> {
        self.run_on_connection(|sqlite| {
            let value: Option<String> = sqlite
                .query_row(
                    "SELECT value FROM sheetah_meta WHERE key = ?",
                    params![ACTIVE_TABLE_KEY],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| backend_error("read active table", error))?;
            match value {
                Some(value) => {
                    Ok(Some(TableId::new(value.parse().map_err(|error| {
                        backend_error("parse active table id", error)
                    })?)))
                }
                None => Ok(None),
            }
        })
        .await
    }

    pub async fn set_active_table(&mut self, table_id: Option<TableId>) -> Result<()> {
        self.run_on_connection(move |sqlite| {
            match table_id {
                Some(id) => {
                    sqlite
                        .execute(
                            "INSERT INTO sheetah_meta (key, value) VALUES (?, ?)
                             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                            params![ACTIVE_TABLE_KEY, id.raw().to_string()],
                        )
                        .map_err(|error| backend_error("store active table", error))?;
                }
                None => {
                    sqlite
                        .execute(
                            "DELETE FROM sheetah_meta WHERE key = ?",
                            params![ACTIVE_TABLE_KEY],
                        )
                        .map_err(|error| backend_error("clear active table", error))?;
                }
            }
            Ok(())
        })
        .await?;
        // Keep the in-memory mirror in sync with the persistent sheetah_meta row so both backends behave
        // identically for callers that inspect their cached state.
        self.memory.set_active_table(table_id).await?;
        Ok(())
    }

    pub async fn active_view(&self, table_id: TableId) -> Result<Option<ViewId>> {
        self.run_on_connection(move |sqlite| {
            let value: Option<String> = sqlite
                .query_row(
                    "SELECT value FROM sheetah_meta WHERE key = ?",
                    params![active_view_key(table_id)],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|error| backend_error("read active view", error))?;
            // A malformed row falls back to the first listed view instead of failing the load:
            // restoring a view must never fail, like a stored sort for a missing column.
            Ok(value.and_then(|value| value.parse().ok()).map(ViewId::new))
        })
        .await
    }

    pub async fn set_active_view(
        &mut self,
        table_id: TableId,
        view_id: Option<ViewId>,
    ) -> Result<()> {
        self.run_on_connection(move |sqlite| {
            match view_id {
                Some(view_id) => {
                    sqlite
                        .execute(
                            "INSERT INTO sheetah_meta (key, value) VALUES (?, ?)
                             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                            params![active_view_key(table_id), view_id.raw().to_string()],
                        )
                        .map_err(|error| backend_error("store active view", error))?;
                }
                None => {
                    sqlite
                        .execute(
                            "DELETE FROM sheetah_meta WHERE key = ?",
                            params![active_view_key(table_id)],
                        )
                        .map_err(|error| backend_error("clear active view", error))?;
                }
            }
            Ok(())
        })
        .await?;
        // Keep the in-memory mirror in sync with the persistent sheetah_meta row so both backends behave
        // identically for callers that inspect their cached state.
        self.memory.set_active_view(table_id, view_id).await?;
        Ok(())
    }
}

inventory::submit!(BackendKind {
    id: "sqlite",
    name: "SQLite",
    create: &|options| Arc::new(RwLock::new(SqliteBackend::new(options))),
});

#[async_trait]
impl Backend for SqliteBackend {
    fn name(&self) -> &str {
        &self.options.name
    }

    fn kind(&self) -> &str {
        "SQLite"
    }

    fn supported_features(&self) -> &'static [BackendFeature] {
        // Tag and view methods delegate to the wrapped in-memory store.
        &[BackendFeature::Tags, BackendFeature::Views]
    }

    async fn get<'a>(&'a self, table_id: &TableId) -> Result<&'a Table> {
        self.memory.get(table_id).await
    }

    async fn get_mut<'a>(&'a mut self, table_id: &TableId) -> Result<&'a mut Table> {
        // Callers mutate through the returned reference, so the mirror may
        // diverge by the time it is dropped back; mark conservatively.
        self.mark_dirty(*table_id);
        self.memory.get_mut(table_id).await
    }

    async fn insert(&mut self, table_id: TableId, table: Table) -> Result<()> {
        self.mark_dirty(table_id);
        self.memory.insert(table_id, table).await
    }

    async fn list_tables(&self) -> Result<Vec<TableSummary>> {
        self.memory.list_tables().await
    }

    async fn rename_table(&mut self, table_id: TableId, name: String) -> Result<()> {
        TableName::validate(&name)?;
        self.mark_dirty(table_id);
        self.memory.rename_table(table_id, name).await
    }

    async fn remove_table(&mut self, table_id: TableId) -> Result<()> {
        self.mark_dirty(table_id);
        self.mark_meta_dirty();
        self.run_on_connection(move |sqlite| {
            // Drop the removed table's active-view row so a later id reuse cannot inherit it.
            sqlite
                .execute(
                    "DELETE FROM sheetah_meta WHERE key = ?",
                    params![active_view_key(table_id)],
                )
                .map_err(|error| backend_error("clear active view", error))?;
            Ok(())
        })
        .await?;
        self.memory.remove_table(table_id).await
    }

    async fn list_tags(&self) -> Result<Vec<crate::tags::TagSummary>> {
        self.memory.list_tags().await
    }

    async fn tags_for(&self, item: crate::tags::TaggedItem) -> Result<Vec<String>> {
        self.memory.tags_for(item).await
    }

    async fn set_tags(&mut self, item: crate::tags::TaggedItem, tags: Vec<String>) -> Result<()> {
        self.mark_meta_dirty();
        self.memory.set_tags(item, tags).await
    }

    async fn items_with_tag(&self, tag: &str) -> Result<Vec<crate::tags::TaggedItem>> {
        self.memory.items_with_tag(tag).await
    }

    async fn list_views(&self, table_id: TableId) -> Result<Vec<ViewDefinition>> {
        self.memory.list_views(table_id).await
    }

    async fn set_view(&mut self, view: &ViewDefinition) -> Result<()> {
        self.mark_meta_dirty();
        self.memory.set_view(view).await
    }

    async fn remove_view(&mut self, table_id: TableId, view_id: ViewId) -> Result<()> {
        self.mark_meta_dirty();
        self.memory.remove_view(table_id, view_id).await
    }

    async fn set_column_schema(
        &mut self,
        table: TableId,
        field_id: FieldId,
        schema: crate::schema::ColumnSchema,
    ) -> Result<()> {
        self.mark_dirty(table);
        self.memory.set_column_schema(table, field_id, schema).await
    }

    async fn rename_field(
        &mut self,
        table: TableId,
        field_id: FieldId,
        name: String,
    ) -> Result<()> {
        self.mark_dirty(table);
        self.memory.rename_field(table, field_id, name).await
    }

    async fn active_table(&self) -> Result<Option<TableId>> {
        SqliteBackend::active_table(self).await
    }

    async fn set_active_table(&mut self, table_id: Option<TableId>) -> Result<()> {
        SqliteBackend::set_active_table(self, table_id).await
    }

    async fn active_view(&self, table_id: TableId) -> Result<Option<ViewId>> {
        SqliteBackend::active_view(self, table_id).await
    }

    async fn set_active_view(&mut self, table_id: TableId, view_id: Option<ViewId>) -> Result<()> {
        SqliteBackend::set_active_view(self, table_id, view_id).await
    }

    async fn snapshot(&self, table_id: &TableId) -> Result<Vec<Vec<String>>> {
        SqliteBackend::snapshot(self, table_id).await
    }

    async fn get_data<'a>(&'a self, view: &View) -> Result<Values2DRef<'a>> {
        self.memory.get_data(view).await
    }

    async fn set_data<'a, 'b>(
        &'a mut self,
        table: TableId,
        pos: &Pos,
        data: Values2D,
    ) -> Result<()> {
        // The mirror may also refine the column schema (inference), so a
        // table-scoped mark covers metadata and cells alike.
        self.mark_dirty(table);
        self.memory.set_data(table, pos, data).await
    }

    async fn set_cell(&mut self, table: TableId, pos: &Pos, value: Box<dyn Value>) -> Result<()> {
        let column = pos.column.raw() as usize;
        let (field_id, old_schema) = {
            let table_info = self.memory.get(&table).await?;
            let field_id = table_info
                .shape
                .columns
                .order()
                .get(column)
                .copied()
                .ok_or_else(|| SheetahError::DimensionMismatch {
                    expected: table_info.dims().column,
                    found: pos.column + Index::new(1),
                })?;
            let field = table_info
                .shape
                .field(field_id)
                .ok_or(SheetahError::TableNotFound(table))?;
            (field_id, field.schema())
        };

        // The mirror write below races ahead of the database. Stay dirty
        // unless the table was already clean and the single-cell UPDATE
        // lands, in which case mirror and database agree again. When the
        // schema changed, the flush below rewrites the table and clears
        // (or, on error, restores) the mark.
        let was_dirty = self.dirty_tables.contains(&table);
        self.mark_dirty(table);
        let data = Values2D::new(Index::new(1), Index::new(1), vec![value])?;
        self.memory.set_data(table, pos, data).await?;

        let new_schema = self
            .memory
            .get(&table)
            .await?
            .shape
            .field(field_id)
            .ok_or(SheetahError::TableNotFound(table))?
            .schema();

        if old_schema != new_schema {
            return self.flush().await;
        }

        let table_data = self
            .memory
            .table_data()
            .get(&table)
            .ok_or(SheetahError::TableNotFound(table))?;
        let row = pos.row.raw();
        let stored = table_data.get(Index::new(pos.column.raw()), Index::new(row))?;
        let bound = sql_value(stored, new_schema.kind)?;

        let statement = format!(
            "UPDATE {} SET {} = ? WHERE _row = ?",
            quoted(&data_table_name(table)),
            quoted(&field_column_name(field_id)),
        );
        let result = self
            .run_on_connection(move |sqlite| {
                let updated = sqlite
                    .execute(&statement, params![bound, row as i64])
                    .map_err(|error| backend_error("store sqlite cell", error))?;
                if updated != 1 {
                    return Err(backend_error(
                        "store sqlite cell",
                        format!("expected one row, updated {updated}"),
                    ));
                }
                Ok(())
            })
            .await;
        if result.is_ok() && !was_dirty {
            self.dirty_tables.remove(&table);
        }
        result
    }

    async fn add_row<'a>(
        &'a mut self,
        table: TableId,
        field_id: FieldId,
        row_index: Index,
        row: Values,
    ) -> Result<()> {
        self.mark_dirty(table);
        self.memory.add_row(table, field_id, row_index, row).await
    }

    async fn add_column<'a>(
        &'a mut self,
        table: TableId,
        field_id: FieldId,
        column_index: Index,
        column: Values,
    ) -> Result<()> {
        self.mark_dirty(table);
        self.memory
            .add_column(table, field_id, column_index, column)
            .await
    }

    async fn remove_row(&mut self, table: TableId, row_index: Index) -> Result<()> {
        self.mark_dirty(table);
        self.memory.remove_row(table, row_index).await
    }

    async fn remove_column(&mut self, table: TableId, field_id: FieldId) -> Result<()> {
        self.mark_dirty(table);
        self.memory.remove_column(table, field_id).await
    }

    async fn move_column(&mut self, table: TableId, from: Index, to: Index) -> Result<()> {
        self.mark_dirty(table);
        self.memory.move_column(table, from, to).await
    }

    async fn setup(&mut self) -> Result<()> {
        let path = database_path(&self.options.relative_path);
        if let Some(parent) = path.parent() {
            // Not tokio::fs: setup also runs on executor threads without a
            // Tokio reactor (e.g. the GPUI scheduler driving attach), where
            // tokio::fs panics. The compute pool is always available.
            let parent = parent.to_path_buf();
            self.compute
                .run(move || std::fs::create_dir_all(&parent))
                .await
                .map_err(|error| backend_error("create backend directory", error))?
                .map_err(|error| backend_error("create backend directory", error))?;
        }

        self.memory = InMemoryBackend::new(self.options.clone());
        {
            let mut guard = self.connection.lock().await;
            if guard.is_none() {
                *guard = Some(
                    Connection::open(&path)
                        .map_err(|error| backend_error("open sqlite database", error))?,
                );
            }
        }
        let loaded = self
            .run_on_connection(|sqlite| {
                migrate_namespace(sqlite)?;
                if has_legacy_format(sqlite)? {
                    return Err(SheetahError::LegacySqliteFormat);
                }
                sqlite
                    .execute_batch(SCHEMA)
                    .map_err(|error| backend_error("create sqlite schema", error))?;
                ensure_tags_schema(sqlite)?;
                check_format(sqlite)?;

                let ids: Vec<Vec<u8>> = {
                    let mut statement = sqlite
                        .prepare("SELECT id FROM sheetah_meta_tables ORDER BY id")
                        .map_err(|error| backend_error("prepare sqlite tables", error))?;
                    statement
                        .query_map([], |row| row.get::<_, Vec<u8>>(0))
                        .map_err(|error| backend_error("load sqlite tables", error))?
                        .collect::<rusqlite::Result<_>>()
                        .map_err(|error| backend_error("read sqlite tables", error))?
                };

                let mut tables = Vec::with_capacity(ids.len());
                for id_bytes in ids {
                    let id = table_id_from_bytes(&id_bytes)?;
                    let table = load_table_metadata(sqlite, &id_bytes)?;
                    let cells = load_cells(sqlite, id, &table)?;
                    tables.push((id, table, cells));
                }
                let tags = load_tags(sqlite)?;
                let views = load_views(sqlite)?;
                Ok((tables, tags, views))
            })
            .await?;

        for (id, table, cells) in loaded.0 {
            self.memory.insert_with_data(id, table, cells)?;
        }
        self.memory.replace_tags(loaded.1);
        self.memory.replace_views(loaded.2);
        // The mirror was just loaded from the database: nothing diverges.
        self.dirty_tables.clear();
        self.dirty_meta = false;
        self.needs_full_flush = false;
        Ok(())
    }

    async fn flush(&mut self) -> Result<()> {
        if !self.needs_full_flush && self.dirty_tables.is_empty() && !self.dirty_meta {
            return Ok(());
        }
        // Snapshot the marks instead of taking them: `&mut self` excludes
        // concurrent mutators for the duration of the flush, so on failure
        // the untouched marks still describe exactly what diverges, and on
        // success they are cleared wholesale. The job carries only the
        // dirty tables (perf slice 3), not a whole-mirror clone.
        let dirty_tables = self.dirty_tables.clone();
        let dirty_meta = self.dirty_meta;
        let full = self.needs_full_flush;
        let memory = if full {
            self.memory.clone()
        } else {
            self.memory.subset(&dirty_tables, dirty_meta)
        };
        let result = self
            .run_on_connection(move |sqlite| {
                flush_connection(sqlite, &memory, &dirty_tables, dirty_meta, full)
            })
            .await;
        if result.is_ok() {
            self.dirty_tables.clear();
            self.dirty_meta = false;
            self.needs_full_flush = false;
        }
        result
    }

    async fn destroy(&mut self) -> Result<()> {
        {
            let mut guard = self.connection.lock().await;
            drop(guard.take());
        }

        let path = database_path(&self.options.relative_path);
        if path.exists() {
            std::fs::remove_file(path)
                .map_err(|error| backend_error("remove sqlite database", error))?;
        }
        self.memory = InMemoryBackend::new(self.options.clone());
        self.dirty_tables.clear();
        self.dirty_meta = false;
        self.needs_full_flush = true;
        Ok(())
    }
}

fn database_path(relative_path: &Path) -> PathBuf {
    if relative_path.is_absolute() {
        relative_path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(relative_path)
    }
}

fn backend_error(context: &str, error: impl Display) -> SheetahError {
    SheetahError::BackendError(format!("{context}: {error}"))
}

fn flush_connection(
    sqlite: &mut Connection,
    memory: &InMemoryBackend,
    dirty_tables: &HashSet<TableId>,
    dirty_meta: bool,
    full: bool,
) -> Result<()> {
    if full {
        flush_full_connection(sqlite, memory)
    } else {
        flush_dirty_connection(sqlite, memory, dirty_tables, dirty_meta)
    }
}

/// Write one table's metadata rows, create its wide cell table, and insert
/// every cell. The INSERT is prepared once per table (perf slice 3) instead
/// of being re-parsed per row.
fn write_table_meta_and_data(
    transaction: &rusqlite::Transaction<'_>,
    memory: &InMemoryBackend,
    id: &TableId,
    table: &Table,
) -> Result<()> {
    let id_bytes = table_id_bytes(*id);
    let name = table.name.as_ref().map(|name| name.display_name());
    let clash = table.name.as_ref().map_or(0, |name| name.clash as i64);
    transaction
        .execute(
            "INSERT INTO sheetah_meta_tables (id, name, clash) VALUES (?, ?, ?)",
            params![id_bytes, name, clash],
        )
        .map_err(|error| backend_error("store sqlite table", error))?;

    for (dependency, dependency_id) in &table.dependencies {
        transaction
            .execute(
                "INSERT INTO sheetah_meta_dependencies
                     (table_id, dependency_name, dependency_clash, dependency_id)
                     VALUES (?, ?, ?, ?)",
                params![
                    id_bytes,
                    dependency.display_name(),
                    dependency.clash as i64,
                    table_id_bytes(*dependency_id)
                ],
            )
            .map_err(|error| backend_error("store sqlite dependency", error))?;
    }
    for (ordinal, optic) in table.derivation.iter().enumerate() {
        transaction
            .execute(
                "INSERT INTO sheetah_meta_derivations (table_id, ordinal, optic_id)
                     VALUES (?, ?, ?)",
                params![id_bytes, ordinal as i64, optic.id.to_string()],
            )
            .map_err(|error| backend_error("store sqlite derivation", error))?;
    }
    for field in table.shape.fields() {
        let schema = field.schema();
        let column_kind = schema.kind.name();
        let number_kind = schema.kind.number_kind().map(|kind| kind.as_str());
        let kind_format = field.kind().format().map(|optic| optic.id.to_string());
        transaction
            .execute(
                "INSERT INTO sheetah_meta_fields
                     (table_id, field_id, name, kind_name, kind_type_id, kind_format,
                      source, column_kind, number_kind)
                     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    id_bytes,
                    *field.id() as i64,
                    // Unnamed fields persist as NULL so a reload restores them as
                    // unnamed (and their positional spreadsheet labels), not as a
                    // stored name the user never chose.
                    field.stored_name().map(str::to_string),
                    field.kind().name(),
                    field.kind().type_id_hash().to_string(),
                    kind_format,
                    schema.source.as_str(),
                    column_kind,
                    number_kind
                ],
            )
            .map_err(|error| backend_error("store sqlite field", error))?;
    }
    for (axis, dimension) in [
        ("columns", &table.shape.columns),
        ("rows", &table.shape.rows),
    ] {
        for (ordinal, field_id) in dimension.order().iter().enumerate() {
            transaction
                .execute(
                    "INSERT INTO sheetah_meta_dimensions (table_id, axis, ordinal, field_id)
                         VALUES (?, ?, ?, ?)",
                    params![id_bytes, axis, ordinal as i64, *field_id as i64],
                )
                .map_err(|error| backend_error("store sqlite dimension", error))?;
        }
        for (ordinal, (field_id, order)) in dimension.sort().iter().enumerate() {
            let direction = match order {
                SortOrder::Ascending => "ascending",
                SortOrder::Descending => "descending",
            };
            transaction
                .execute(
                    "INSERT INTO sheetah_meta_sorts (table_id, axis, field_id, ordinal, direction)
                         VALUES (?, ?, ?, ?, ?)",
                    params![id_bytes, axis, *field_id as i64, ordinal as i64, direction],
                )
                .map_err(|error| backend_error("store sqlite sort", error))?;
        }
    }

    let fields: Vec<(FieldId, ColumnKind)> = table
        .shape
        .columns
        .order()
        .iter()
        .map(|field_id| {
            let kind = table
                .shape
                .field(*field_id)
                .map_or(ColumnSchema::default(), |field| field.schema())
                .kind;
            (*field_id, kind)
        })
        .collect();
    let mut definitions = vec!["_row INTEGER PRIMARY KEY".to_string()];
    definitions.extend(fields.iter().map(|(field_id, kind)| {
        format!(
            "{} {}",
            quoted(&field_column_name(*field_id)),
            kind.sqlite_affinity()
        )
    }));
    let data_table = data_table_name(*id);
    transaction
        .execute(
            &format!(
                "CREATE TABLE {} ({})",
                quoted(&data_table),
                definitions.join(", ")
            ),
            [],
        )
        .map_err(|error| backend_error("create sqlite cell table", error))?;

    let data = memory
        .table_data()
        .get(id)
        .ok_or(SheetahError::TableNotFound(*id))?;
    let insert_sql = if fields.is_empty() {
        format!("INSERT INTO {} (_row) VALUES (?)", quoted(&data_table))
    } else {
        let columns = fields
            .iter()
            .map(|(field_id, _)| quoted(&field_column_name(*field_id)))
            .collect::<Vec<_>>()
            .join(", ");
        let placeholders = vec!["?"; fields.len() + 1].join(", ");
        format!(
            "INSERT INTO {} (_row, {columns}) VALUES ({placeholders})",
            quoted(&data_table)
        )
    };
    let mut insert_statement = transaction
        .prepare(&insert_sql)
        .map_err(|error| backend_error("prepare sqlite cell insert", error))?;
    for row in 0..data.rows().raw() {
        let mut bound: Vec<rusqlite::types::Value> =
            vec![rusqlite::types::Value::Integer(row as i64)];
        for (column, (_, kind)) in fields.iter().enumerate() {
            bound.push(sql_value(
                data.get(Index::new(column as u32), Index::new(row))?,
                *kind,
            )?);
        }
        insert_statement
            .execute(rusqlite::params_from_iter(bound.iter()))
            .map_err(|error| backend_error("store sqlite cell", error))?;
    }
    Ok(())
}

fn delete_table_meta(transaction: &rusqlite::Transaction<'_>, id_bytes: &[u8]) -> Result<()> {
    for statement in [
        "DELETE FROM sheetah_meta_dependencies WHERE table_id = ?",
        "DELETE FROM sheetah_meta_derivations WHERE table_id = ?",
        "DELETE FROM sheetah_meta_sorts WHERE table_id = ?",
        "DELETE FROM sheetah_meta_dimensions WHERE table_id = ?",
        "DELETE FROM sheetah_meta_fields WHERE table_id = ?",
        "DELETE FROM sheetah_meta_tables WHERE id = ?",
    ] {
        transaction
            .execute(statement, rusqlite::params![id_bytes])
            .map_err(|error| backend_error("clear sqlite table metadata", error))?;
    }
    Ok(())
}

fn write_tags_views(
    transaction: &rusqlite::Transaction<'_>,
    memory: &InMemoryBackend,
) -> Result<()> {
    for (item, tags) in memory.tags() {
        let (owner_kind, owner_id) = match item {
            crate::tags::TaggedItem::Table(id) => ("table", format!("{:032x}", id.raw())),
        };
        for tag in tags {
            transaction
                .execute(
                    "INSERT INTO sheetah_meta_tags (owner_kind, owner_id, tag) VALUES (?, ?, ?)",
                    params![owner_kind, owner_id, tag],
                )
                .map_err(|error| backend_error("store sqlite tag", error))?;
        }
    }

    for view in memory.views() {
        let definition = serde_json::to_string(&view.spec)
            .map_err(|error| backend_error("serialize sqlite view definition", error))?;
        transaction
            .execute(
                "INSERT INTO sheetah_meta_views (view_id, table_id, name, ordinal, definition)
                     VALUES (?, ?, ?, ?, ?)",
                params![
                    view.id.raw() as i64,
                    table_id_bytes(view.table_id),
                    view.name,
                    view.ordinal as i64,
                    definition
                ],
            )
            .map_err(|error| backend_error("store sqlite view", error))?;
    }
    Ok(())
}

/// Rewrite only the tables whose mirrors diverged (and, when `dirty_meta`,
/// the tags/views sections). Removed tables are absent from the mirror, so
/// their metadata rows are deleted and their cell tables dropped.
fn flush_dirty_connection(
    sqlite: &mut Connection,
    memory: &InMemoryBackend,
    dirty_tables: &HashSet<TableId>,
    dirty_meta: bool,
) -> Result<()> {
    let transaction = sqlite
        .transaction()
        .map_err(|error| backend_error("begin sqlite transaction", error))?;
    for id in dirty_tables {
        delete_table_meta(&transaction, &table_id_bytes(*id))?;
        transaction
            .execute(
                &format!("DROP TABLE IF EXISTS {}", quoted(&data_table_name(*id))),
                [],
            )
            .map_err(|error| backend_error("drop sqlite cell table", error))?;
        if let Some(table) = memory.tables().get(id) {
            write_table_meta_and_data(&transaction, memory, id, table)?;
        }
    }
    if dirty_meta {
        transaction
            .execute_batch(
                "DELETE FROM sheetah_meta_tags;
                 DELETE FROM sheetah_meta_views;",
            )
            .map_err(|error| backend_error("clear sqlite tags and views", error))?;
        write_tags_views(&transaction, memory)?;
    }
    transaction
        .commit()
        .map_err(|error| backend_error("commit sqlite transaction", error))
}

fn flush_full_connection(sqlite: &mut Connection, memory: &InMemoryBackend) -> Result<()> {
    let transaction = sqlite
        .transaction()
        .map_err(|error| backend_error("begin sqlite transaction", error))?;

    let existing: Vec<String> = {
        let mut statement = transaction
                .prepare(
                    "SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'sheetah\\_data\\_%' ESCAPE '\\'",
                )
                .map_err(|error| backend_error("prepare sqlite table names", error))?;
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|error| backend_error("read sqlite table names", error))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|error| backend_error("collect sqlite table names", error))?
    };
    for name in existing {
        transaction
            .execute(&format!("DROP TABLE {}", quoted(&name)), [])
            .map_err(|error| backend_error("drop sqlite cell table", error))?;
    }
    transaction
        .execute_batch(
            "DELETE FROM sheetah_meta_dependencies;
                 DELETE FROM sheetah_meta_derivations;
                 DELETE FROM sheetah_meta_sorts;
                 DELETE FROM sheetah_meta_dimensions;
                 DELETE FROM sheetah_meta_fields;
                 DELETE FROM sheetah_meta_tags;
                 DELETE FROM sheetah_meta_views;
                 DELETE FROM sheetah_meta_tables;",
        )
        .map_err(|error| backend_error("clear sqlite metadata", error))?;

    for (id, table) in memory.tables() {
        write_table_meta_and_data(&transaction, memory, id, table)?;
    }

    write_tags_views(&transaction, memory)?;

    transaction
        .commit()
        .map_err(|error| backend_error("commit sqlite transaction", error))
}

#[async_trait]
impl crate::sync::ReplicationSync for SqliteBackend {
    async fn export_snapshot(&self) -> Result<crate::sync::BackendSnapshot> {
        crate::sync::export_backend_snapshot(self).await
    }

    async fn import_snapshot(
        &mut self,
        snapshot: crate::sync::BackendSnapshot,
    ) -> Result<crate::sync::SyncReport> {
        crate::cached_remote::apply_snapshot_keep_both(self, snapshot).await
    }
}

#[cfg(test)]
#[path = "sqlite_test.rs"]
mod tests;
