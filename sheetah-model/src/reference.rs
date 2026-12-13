//! Table references embedded in Markdown notes.
//!
//! A note can point at a spreadsheet table three ways:
//!
//! - a wiki embed: `![[table:Budget]]`
//! - a `sheetah:` link: `[Budget](sheetah:table/1)`
//! - a fenced `sheetah-table` block with display options
//!
//! This parser is independent of the note link parser: table references are a
//! cross-surface concern and never resolve to notes. See
//! `docs/cross_surface_notes_tables.md`.

use crate::error::{Result, SheetahError};
use crate::note::NoteUid;
use crate::shape::SortOrder;
use crate::value::Value;

/// Display options for one embedded table. They never mutate the stored table.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TableEmbedOptions {
    /// Table id or display name.
    pub table: String,
    /// Stored view to use, when named.
    pub view: Option<String>,
    /// Display sort overrides for this embed only.
    pub sort: Vec<(String, SortOrder)>,
    /// Column subset; `None` shows every column.
    pub columns: Option<Vec<String>>,
    /// Display filters for this embed only.
    pub filter: Vec<String>,
    /// Maximum rows to render.
    pub limit: Option<usize>,
    /// Reserved: parsed and displayed, never evaluated here.
    pub formulas: Vec<String>,
}

/// One table reference found in a note.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TableReference {
    /// Table id or display name exactly as written.
    pub target: String,
    pub label: Option<String>,
    /// Whether the reference asks for an inline embed.
    pub embed: bool,
    /// The source fragment, kept for rendering and diagnostics.
    pub raw: String,
    /// Parsed options for a `sheetah-table` block.
    pub options: Option<TableEmbedOptions>,
    /// Why a `sheetah-table` block could not be parsed, if it could not.
    pub error: Option<String>,
}

/// Find every table reference in `source`, in document order.
///
/// Fenced code blocks other than `sheetah-table` and inline code spans are
/// ignored, matching the note link parser.
pub fn parse_table_references(source: &str) -> Vec<TableReference> {
    let mut references = Vec::new();
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let Some(fence) = fence_marker(trimmed) else {
            scan_line(line, &mut references);
            continue;
        };
        let info = trimmed[fence.len()..].trim();
        let mut block = String::new();
        for body in lines.by_ref() {
            if body.trim_start().starts_with(&fence) {
                break;
            }
            block.push_str(body);
            block.push('\n');
        }
        if info.split_whitespace().next() == Some("sheetah-table") {
            push_block(&mut references, info, &block);
        }
    }
    references
}

/// Parse the body of a `sheetah-table` block.
pub fn parse_table_embed_options(text: &str) -> Result<TableEmbedOptions> {
    let mut options = TableEmbedOptions::default();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            return Err(invalid(format!(
                "line {}: expected 'key: value', got {line:?}",
                index + 1
            )));
        };
        let key = key.trim();
        // A " #" comment may trail a value; hashes inside values (ids, URLs) stay.
        let value = value.split(" #").next().unwrap_or(value).trim();
        match key {
            "table" => options.table = value.to_string(),
            "view" => options.view = Some(value.to_string()),
            "sort" => {
                for item in split_list(value) {
                    options.sort.push(parse_sort(&item)?);
                }
            }
            "columns" => options.columns = Some(split_list(value)),
            "filter" => options.filter.push(value.to_string()),
            "limit" => {
                options.limit = Some(
                    value
                        .parse()
                        .map_err(|_| invalid(format!("invalid limit {value:?}")))?,
                );
            }
            "formula" => options.formulas.push(value.to_string()),
            other => return Err(invalid(format!("unknown key {other:?}"))),
        }
    }
    if options.table.is_empty() {
        return Err(invalid("table: is required"));
    }
    Ok(options)
}

fn push_block(out: &mut Vec<TableReference>, info: &str, block: &str) {
    let raw = format!("```{info}\n{block}```");
    match parse_table_embed_options(block) {
        Ok(options) => out.push(TableReference {
            target: options.table.clone(),
            label: None,
            embed: true,
            raw,
            options: Some(options),
            error: None,
        }),
        Err(error) => out.push(TableReference {
            target: String::new(),
            label: None,
            embed: true,
            raw,
            options: None,
            error: Some(error.to_string()),
        }),
    }
}

fn scan_line(line: &str, out: &mut Vec<TableReference>) {
    let line = mask_inline_code(line);
    scan_wiki(&line, out);
    scan_sheetah_links(&line, out);
}

fn scan_wiki(line: &str, out: &mut Vec<TableReference>) {
    let mut rest = line;
    while let Some(open) = rest.find("[[") {
        let embed = open > 0 && rest[..open].ends_with('!');
        let start = open + 2;
        let Some(end) = rest[start..].find("]]") else {
            break;
        };
        let inner = &rest[start..start + end];
        let (target, label) = inner
            .split_once('|')
            .map(|(target, label)| (target, Some(label.trim().to_string())))
            .unwrap_or((inner, None));
        if let Some(table) = target.trim().strip_prefix("table:") {
            let table = table.trim();
            if !table.is_empty() {
                out.push(TableReference {
                    target: table.to_string(),
                    label,
                    embed,
                    raw: format_raw_wiki(inner, embed),
                    options: None,
                    error: None,
                });
            }
        }
        rest = &rest[start + end + 2..];
    }
}

fn scan_sheetah_links(line: &str, out: &mut Vec<TableReference>) {
    let mut rest = line;
    while let Some(close) = rest.find("](") {
        let Some(open) = rest[..close].rfind('[') else {
            rest = &rest[close + 2..];
            continue;
        };
        let Some(end) = rest[close + 2..].find(')') else {
            break;
        };
        let label = &rest[open + 1..close];
        let destination = rest[close + 2..close + 2 + end].trim();
        if let Some(target) = destination.strip_prefix("sheetah:table/") {
            let target = target.trim();
            if !target.is_empty() {
                out.push(TableReference {
                    target: target.to_string(),
                    label: Some(label.to_string()),
                    embed: false,
                    raw: format!("[{label}]({destination})"),
                    options: None,
                    error: None,
                });
            }
        }
        rest = &rest[close + 2 + end + 1..];
    }
}

/// Replace inline code spans with spaces so `[[table:X]]` in backticks is not a reference.
fn mask_inline_code(line: &str) -> String {
    let mut masked = String::with_capacity(line.len());
    let mut in_code = false;
    for character in line.chars() {
        if character == '`' {
            in_code = !in_code;
            masked.push(' ');
        } else if in_code {
            masked.push(' ');
        } else {
            masked.push(character);
        }
    }
    masked
}

fn fence_marker(line: &str) -> Option<String> {
    let marker = line.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let count = line
        .chars()
        .take_while(|character| *character == marker)
        .count();
    (count >= 3).then(|| marker.to_string().repeat(count))
}

fn format_raw_wiki(inner: &str, embed: bool) -> String {
    if embed {
        format!("![[{inner}]]")
    } else {
        format!("[[{inner}]]")
    }
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_sort(item: &str) -> Result<(String, SortOrder)> {
    let mut parts = item.split_whitespace();
    let Some(column) = parts.next() else {
        return Err(invalid("empty sort entry"));
    };
    let order = match parts.next().map(str::to_ascii_lowercase).as_deref() {
        None | Some("asc" | "ascending") => SortOrder::Ascending,
        Some("desc" | "descending") => SortOrder::Descending,
        Some(other) => return Err(invalid(format!("unknown sort order {other:?}"))),
    };
    if parts.next().is_some() {
        return Err(invalid(format!("sort entry has extra words: {item:?}")));
    }
    Ok((column.to_string(), order))
}

fn invalid(message: impl Into<String>) -> SheetahError {
    SheetahError::InvalidReference(message.into())
}

/// A note reference stored in a `ColumnKind::Note` cell.
///
/// The value is the stable [`NoteUid`]; the note's name is resolved lazily by
/// the note store so a rename never invalidates the cell.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NoteRef {
    pub uid: NoteUid,
}

impl NoteRef {
    pub fn new(uid: NoteUid) -> Self {
        Self { uid }
    }

    pub fn parse(text: &str) -> Result<Self> {
        Ok(Self {
            uid: NoteUid::parse(text)?,
        })
    }
}

#[typetag::serde]
impl Value for NoteRef {
    fn name(&self) -> String {
        "note reference".to_string()
    }

    fn cloned(&self) -> Box<dyn Value> {
        Box::new(*self)
    }

    fn bytes(&self) -> Vec<u8> {
        let mut bytes = vec![b'r'];
        bytes.extend_from_slice(self.uid.as_uuid().as_bytes());
        bytes
    }

    fn to_text(&self) -> String {
        self.uid.to_string()
    }
}
