//! Markdown rendering for spreadsheet text cells.
//!
//! The model owns parsing and produces a frontend-neutral styled document. Frontends map spans to
//! their native text styling systems. This keeps Markdown semantics shared and persistence
//! unchanged: stored values remain plain `ColumnKind::Text` strings.

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InlineStyle(u8);

impl InlineStyle {
    pub const PLAIN: Self = Self(0);
    pub const BOLD: Self = Self(1 << 0);
    pub const ITALIC: Self = Self(1 << 1);
    pub const CODE: Self = Self(1 << 2);
    pub const LINK: Self = Self(1 << 3);
    pub const STRIKETHROUGH: Self = Self(1 << 4);
    pub const IMAGE: Self = Self(1 << 5);
    /// A cross-surface table reference (`![[table:X]]`, `[X](sheetah:table/...)`).
    pub const TABLE_REF: Self = Self(1 << 6);

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MarkdownSpan {
    pub text: String,
    pub style: InlineStyle,
    /// Destination of a Markdown image span (`![alt](destination)`), if the span came from one.
    pub image: Option<String>,
    /// Link destination of a link span (`[label](destination)`, after wiki-link
    /// expansion), if the span came from one. Lets shells make pretty-rendered
    /// links clickable without re-parsing the source line.
    pub link: Option<String>,
}

impl MarkdownSpan {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: InlineStyle::PLAIN,
            image: None,
            link: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MarkdownLineKind {
    #[default]
    Paragraph,
    Heading(u8),
    ListItem,
    BlockQuote,
    CodeBlock,
    /// One row of a GFM table. Cells are padded to the widest column and aligned per the
    /// divider, so monospace frontends show true columns.
    TableRow,
    /// A compact summary of a `sheetah-table` embed block.
    TableEmbed,
}

/// State of a GFM/extended task-list marker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskState {
    Todo,
    Done,
    Cancelled,
    InProgress,
    Warning,
}

impl TaskState {
    pub fn is_done(self) -> bool {
        matches!(self, Self::Done)
    }

    pub fn marker_char(self) -> char {
        match self {
            Self::Todo => ' ',
            Self::Done => 'x',
            Self::Cancelled => '~',
            Self::InProgress => '/',
            Self::Warning => '!',
        }
    }

    fn from_marker_char(ch: char) -> Option<Self> {
        match ch {
            ' ' => Some(Self::Todo),
            'x' | 'X' => Some(Self::Done),
            '~' | '-' => Some(Self::Cancelled),
            '/' => Some(Self::InProgress),
            '!' => Some(Self::Warning),
            _ => None,
        }
    }
}

/// A GFM task-list marker on a rendered line.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TaskMarker {
    /// Zero-based ordinal among the document's task items, in source order.
    pub index: usize,
    pub state: TaskState,
}

impl TaskMarker {
    pub fn checked(self) -> bool {
        self.state.is_done()
    }
}

/// The indentation of a task line: the leading spaces of its source prefix,
/// preserved so nested tasks stay indented once the marker is handled.
pub fn task_indent(prefix: &str) -> String {
    " ".repeat(prefix.chars().take_while(|ch| *ch == ' ').count())
}

/// Remove the leading task marker (or a bare marker) from a line's first span,
/// for frontends that render a real checkbox instead of the textual marker.
pub fn strip_task_marker(line: &mut MarkdownLine) {
    let Some(first) = line.spans.first_mut() else {
        return;
    };
    let markers = ["[ ] ", "[x] ", "[X] ", "[~] ", "[-] ", "[/] ", "[!] "];
    for marker in markers {
        if let Some(rest) = first.text.strip_prefix(marker) {
            first.text = rest.to_owned();
            return;
        }
    }
    if matches!(
        first.text.as_str(),
        "[ ]" | "[x]" | "[X]" | "[~]" | "[-]" | "[/]" | "[!]"
    ) {
        first.text.clear();
    }
}

/// Horizontal alignment of a GFM table column.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ColumnAlignment {
    #[default]
    None,
    Left,
    Center,
    Right,
}

impl From<Alignment> for ColumnAlignment {
    fn from(alignment: Alignment) -> Self {
        match alignment {
            Alignment::Left => Self::Left,
            Alignment::Center => Self::Center,
            Alignment::Right => Self::Right,
            Alignment::None => Self::None,
        }
    }
}

/// One GFM table row, structured so frontends can lay out real cells.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MarkdownTableRow {
    /// The header row, i.e. the first row of the table.
    pub header: bool,
    /// The divider under the header; frontends with real cells skip it.
    pub divider: bool,
    pub cells: Vec<Vec<MarkdownSpan>>,
    /// Display width of each column in characters.
    pub widths: Vec<usize>,
    pub alignment: Vec<ColumnAlignment>,
}

impl MarkdownTableRow {
    /// The monospace text form: `| cell | cell |`, padded and aligned to the column widths.
    pub fn plain_text(&self) -> String {
        let mut out = String::from("| ");
        for (column, width) in self.widths.iter().enumerate() {
            if column > 0 {
                out.push_str(" | ");
            }
            let alignment = self.alignment.get(column).copied().unwrap_or_default();
            if self.divider {
                out.push_str(&divider_cell(*width, alignment));
                continue;
            }
            let cell = self.cells.get(column);
            let text_width: usize = cell
                .map(|spans| spans.iter().map(|span| span.text.chars().count()).sum())
                .unwrap_or(0);
            let pad = width.saturating_sub(text_width);
            let (left, right) = match alignment {
                ColumnAlignment::Right => (pad, 0),
                ColumnAlignment::Center => (pad / 2, pad - pad / 2),
                ColumnAlignment::Left | ColumnAlignment::None => (0, pad),
            };
            if left > 0 {
                out.push_str(&" ".repeat(left));
            }
            if let Some(cell) = cell {
                for span in cell {
                    out.push_str(&span.text);
                }
            }
            if right > 0 {
                out.push_str(&" ".repeat(right));
            }
        }
        out.push_str(" |");
        out
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MarkdownLine {
    pub kind: MarkdownLineKind,
    pub prefix: String,
    pub spans: Vec<MarkdownSpan>,
    /// The task-list marker this line starts with, if any.
    pub task: Option<TaskMarker>,
    /// Structured cells when this line is one row of a GFM table.
    pub table: Option<MarkdownTableRow>,
    /// Zero-based source line this rendered line came from (wiki-link
    /// expansion preserves line breaks, so indices match the pre-expansion
    /// source). Blank separator lines map to the line after the preceding
    /// block. Lets live-preview shells render pretty lines everywhere
    /// except the cursor's source lines.
    pub source_line: usize,
}

impl MarkdownLine {
    pub fn plain_text(&self) -> String {
        self.spans.iter().map(|span| span.text.as_str()).collect()
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MarkdownDocument {
    pub lines: Vec<MarkdownLine>,
}

impl MarkdownDocument {
    pub fn plain(source: &str) -> Self {
        let lines = if source.is_empty() {
            vec![MarkdownLine::default()]
        } else {
            source
                .split('\n')
                .enumerate()
                .map(|(index, line)| MarkdownLine {
                    kind: MarkdownLineKind::Paragraph,
                    prefix: String::new(),
                    spans: vec![MarkdownSpan::plain(line)],
                    task: None,
                    table: None,
                    source_line: index,
                })
                .collect()
        };
        Self { lines }
    }

    pub fn plain_text(&self) -> String {
        self.lines
            .iter()
            .map(MarkdownLine::plain_text)
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub fn looks_like_markdown(source: &str) -> bool {
    let trimmed = source.trim();
    if trimmed.is_empty() {
        return false;
    }
    [
        "# ", "## ", "### ", "- ", "* ", "> ", "```", "`", "**", "__", "*", "_", "[",
    ]
    .iter()
    .any(|marker| trimmed.contains(marker))
}

/// Render Markdown source into styled lines, caching immutable results by source. Bounded
/// (256 entries, oldest-inserted evicted first); a hit returns an `Arc` clone — a refcount
/// bump, never a deep copy of the document. Frontend rendering still rebuilds native
/// elements from this shared document.
pub fn render_markdown_cached(source: &str) -> Arc<MarkdownDocument> {
    const CACHE_LIMIT: usize = 256;
    struct MarkdownCache {
        docs: HashMap<String, Arc<MarkdownDocument>>,
        /// Insertion order of keys, for FIFO eviction.
        order: VecDeque<String>,
    }
    static CACHE: OnceLock<Mutex<MarkdownCache>> = OnceLock::new();

    let cache = CACHE.get_or_init(|| {
        Mutex::new(MarkdownCache {
            docs: HashMap::new(),
            order: VecDeque::new(),
        })
    });
    if let Some(document) = cache.lock().expect("markdown cache lock").docs.get(source) {
        return Arc::clone(document);
    }

    let rendered = Arc::new(render_markdown(source));
    let mut cache = cache.lock().expect("markdown cache lock");
    if !cache.docs.contains_key(source) {
        cache.order.push_back(source.to_owned());
        cache.docs.insert(source.to_owned(), Arc::clone(&rendered));
        while cache.docs.len() > CACHE_LIMIT {
            match cache.order.pop_front() {
                Some(oldest) => {
                    cache.docs.remove(&oldest);
                }
                None => break,
            }
        }
    }
    rendered
}

/// Map each rendered line of `body` to the source line index it came from, for
/// live-preview rendering (pretty lines everywhere except the cursor's source
/// lines). Lines carry their source index from the parser's byte offsets (see
/// [`MarkdownLine::source_line`]); indices are clamped to the last source line.
pub fn rendered_source_lines(body: &str) -> Vec<usize> {
    let document = render_markdown_cached(body);
    let last_valid = body.split('\n').count().saturating_sub(1);
    document
        .lines
        .iter()
        .map(|line| line.source_line.min(last_valid))
        .collect()
}

/// Byte range of the checkbox character and its state for one task-list line.
fn task_marker(line: &str) -> Option<(std::ops::Range<usize>, TaskState)> {
    let mut offset = line.len() - line.trim_start().len();
    let mut rest = &line[offset..];
    while let Some(after) = rest.strip_prefix("> ") {
        offset += 2;
        rest = after;
    }
    let marker = if rest.starts_with("- ") || rest.starts_with("* ") || rest.starts_with("+ ") {
        2
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let after = &rest[digits..];
        if after.starts_with(". ") || after.starts_with(") ") {
            digits + 2
        } else {
            return None;
        }
    };
    let mut chars = rest[marker..].chars();
    if chars.next()? != '[' {
        return None;
    }
    let state = TaskState::from_marker_char(chars.next()?)?;
    if chars.next()? != ']' {
        return None;
    }
    let start = offset + marker + 1;
    Some((start..start + 1, state))
}

/// Cycle the checkbox state of the `index`-th task item in `source`, leaving fenced code
/// blocks untouched. Cycle: todo -> done -> in-progress -> cancelled -> warning -> todo.
/// Returns `None` when the source has fewer task items.
pub fn toggle_task_marker(source: &str, index: usize) -> Option<String> {
    let mut seen = 0usize;
    let mut toggled = false;
    let mut in_fence = false;
    let mut out = String::with_capacity(source.len());
    for (line_index, line) in source.split('\n').enumerate() {
        if line_index > 0 {
            out.push('\n');
        }
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            out.push_str(line);
            continue;
        }
        if !in_fence && let Some((range, state)) = task_marker(line) {
            if seen == index {
                let next = match state {
                    TaskState::Todo => TaskState::Done,
                    TaskState::Done => TaskState::InProgress,
                    TaskState::InProgress => TaskState::Cancelled,
                    TaskState::Cancelled => TaskState::Warning,
                    TaskState::Warning => TaskState::Todo,
                };
                out.push_str(&line[..range.start]);
                out.push(next.marker_char());
                out.push_str(&line[range.end..]);
                toggled = true;
                seen += 1;
                continue;
            }
            seen += 1;
        }
        out.push_str(line);
    }
    toggled.then_some(out)
}

/// Render Markdown source into styled lines. The renderer is intentionally conservative: it keeps
/// source-readable prefixes for headings/lists/quotes and treats unsupported constructs as text.
/// Wiki links (`[[Note|Label]]`) are expanded to standard links first so they render styled like
/// any other link, images keep their alt text as an image-styled span, and GFM tables buffer their
/// rows so columns can be padded and aligned per the divider.
pub fn render_markdown(source: &str) -> MarkdownDocument {
    let source = &expand_wikilinks(source);
    let mut options = Options::empty();
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_TASKLISTS);
    // Byte offset where each source line starts, to translate pulldown event
    // ranges into source line indices for `MarkdownLine::source_line`.
    let mut line_starts: Vec<usize> = vec![0];
    for (offset, byte) in source.bytes().enumerate() {
        if byte == b'\n' {
            line_starts.push(offset + 1);
        }
    }
    let line_at = |byte_offset: usize| {
        line_starts
            .partition_point(|start| *start <= byte_offset)
            .saturating_sub(1)
    };
    let parser = Parser::new_ext(source, options).into_offset_iter();

    let mut lines = vec![MarkdownLine::default()];
    let mut style = InlineStyle::PLAIN;
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut _pending_list_prefix: Option<String> = None;
    let mut blockquote_depth = 0usize;
    let mut in_code_block = false;
    let mut image_destination: Option<String> = None;
    let mut link_destination: Option<String> = None;
    let mut table_alignment: Vec<Alignment> = Vec::new();
    let mut table_rows: Vec<Vec<Vec<MarkdownSpan>>> = Vec::new();
    let mut table_row: Vec<Vec<MarkdownSpan>> = Vec::new();
    let mut table_cell: Vec<MarkdownSpan> = Vec::new();
    let mut in_table = false;
    let mut task_index = 0usize;
    // Body of a `sheetah-table` fenced block, rendered as one summary line.
    let mut table_embed: Option<String> = None;

    let mut table_header_line = 0usize;

    for (event, range) in parser {
        let current_line = line_at(range.start);
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => ensure_line(&mut lines, current_line),
                Tag::Heading { level, .. } => {
                    start_block(&mut lines, current_line);
                    let line = lines.last_mut().expect("line");
                    line.kind = MarkdownLineKind::Heading(heading_level(level));
                }
                Tag::BlockQuote(_) => {
                    blockquote_depth += 1;
                    start_block(&mut lines, current_line);
                    let line = lines.last_mut().expect("line");
                    line.kind = MarkdownLineKind::BlockQuote;
                    line.prefix = "> ".repeat(blockquote_depth);
                }
                Tag::List(start) => list_stack.push(start),
                Tag::Item => {
                    start_block(&mut lines, current_line);
                    let line = lines.last_mut().expect("line");
                    line.kind = MarkdownLineKind::ListItem;
                    let depth = list_stack.len().saturating_sub(1);
                    let marker = match list_stack.last().copied().flatten() {
                        Some(n) => {
                            if let Some(last) = list_stack.last_mut() {
                                *last = Some(n + 1);
                            }
                            format!("{}. ", n)
                        }
                        None => "• ".to_string(),
                    };
                    line.prefix = format!("{}{}", "  ".repeat(depth), marker);
                    _pending_list_prefix = None;
                }
                Tag::Emphasis => style.insert(InlineStyle::ITALIC),
                Tag::Strong => style.insert(InlineStyle::BOLD),
                Tag::Strikethrough => style.insert(InlineStyle::STRIKETHROUGH),
                Tag::Link { dest_url, .. } => {
                    style.insert(InlineStyle::LINK);
                    if is_table_reference(&dest_url) {
                        style.insert(InlineStyle::TABLE_REF);
                    }
                    link_destination = Some(dest_url.into_string());
                }
                Tag::Image { dest_url, .. } => {
                    style.insert(InlineStyle::IMAGE);
                    image_destination = Some(dest_url.into_string());
                }
                Tag::Table(alignment) => {
                    in_table = true;
                    table_alignment = alignment;
                    table_row = Vec::new();
                    table_cell = Vec::new();
                    start_block(&mut lines, current_line);
                }
                Tag::TableHead => {
                    table_header_line = current_line;
                    table_row = Vec::new();
                    table_cell = Vec::new();
                }
                Tag::TableRow => {
                    table_row = Vec::new();
                    table_cell = Vec::new();
                }
                Tag::CodeBlock(kind) => {
                    start_block(&mut lines, current_line);
                    let line = lines.last_mut().expect("line");
                    // Fence line; content lines correct this on their first
                    // text event, embed summaries keep the fence line.
                    line.source_line = current_line;
                    let is_table_embed = match &kind {
                        CodeBlockKind::Fenced(info) => {
                            info.split_whitespace().next() == Some("sheetah-table")
                        }
                        CodeBlockKind::Indented => false,
                    };
                    if is_table_embed {
                        line.kind = MarkdownLineKind::TableEmbed;
                        table_embed = Some(String::new());
                    } else {
                        line.kind = MarkdownLineKind::CodeBlock;
                        in_code_block = true;
                    }
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph | TagEnd::Heading(_) => push_blank_line(&mut lines),
                TagEnd::BlockQuote(_) => {
                    blockquote_depth = blockquote_depth.saturating_sub(1);
                    push_blank_line(&mut lines);
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                    push_blank_line(&mut lines);
                }
                TagEnd::Item => {}
                TagEnd::Emphasis => style.remove(InlineStyle::ITALIC),
                TagEnd::Strong => style.remove(InlineStyle::BOLD),
                TagEnd::Strikethrough => style.remove(InlineStyle::STRIKETHROUGH),
                TagEnd::Link => {
                    style.remove(InlineStyle::LINK);
                    style.remove(InlineStyle::TABLE_REF);
                    link_destination = None;
                }
                TagEnd::Image => {
                    style.remove(InlineStyle::IMAGE);
                    image_destination = None;
                }
                TagEnd::TableCell => {
                    table_row.push(std::mem::take(&mut table_cell));
                }
                TagEnd::TableHead | TagEnd::TableRow => {
                    table_rows.push(std::mem::take(&mut table_row));
                }
                TagEnd::Table => {
                    in_table = false;
                    flush_table(&mut lines, &table_rows, &table_alignment, table_header_line);
                    table_alignment.clear();
                    table_rows.clear();
                }
                TagEnd::CodeBlock => {
                    if let Some(body) = table_embed.take() {
                        let line = lines.last_mut().expect("line");
                        let (text, style) = table_embed_summary(&body);
                        line.spans.push(MarkdownSpan {
                            text,
                            style,
                            image: None,
                            link: None,
                        });
                        // Separate the summary from whatever follows, like
                        // the plain code-block branch does via its blank line.
                        push_blank_line(&mut lines);
                    } else {
                        in_code_block = false;
                        push_blank_line(&mut lines);
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if let Some(body) = &mut table_embed {
                    body.push_str(&text);
                } else if in_table {
                    push_span(
                        &mut table_cell,
                        &text,
                        style,
                        image_destination.as_deref(),
                        link_destination.as_deref(),
                    );
                } else {
                    push_text(
                        &mut lines,
                        &text,
                        style,
                        in_code_block,
                        image_destination.as_deref(),
                        link_destination.as_deref(),
                        current_line,
                    );
                }
            }
            Event::Code(text) => {
                let mut code_style = style;
                code_style.insert(InlineStyle::CODE);
                if in_table {
                    push_span(
                        &mut table_cell,
                        &text,
                        code_style,
                        None,
                        link_destination.as_deref(),
                    );
                } else {
                    push_text(
                        &mut lines,
                        &text,
                        code_style,
                        false,
                        None,
                        link_destination.as_deref(),
                        current_line,
                    );
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some(body) = &mut table_embed {
                    body.push('\n');
                } else if in_table {
                    push_span(&mut table_cell, " ", style, None, None);
                } else {
                    push_text(
                        &mut lines,
                        "\n",
                        style,
                        in_code_block,
                        None,
                        None,
                        current_line,
                    )
                }
            }
            Event::Rule => {
                start_block(&mut lines, current_line);
                push_text(&mut lines, "---", style, false, None, None, current_line);
                push_blank_line(&mut lines);
            }
            Event::TaskListMarker(checked) => {
                if let Some(line) = lines.last_mut() {
                    line.task = Some(TaskMarker {
                        index: task_index,
                        state: if checked {
                            TaskState::Done
                        } else {
                            TaskState::Todo
                        },
                    });
                }
                task_index += 1;
                let prefix = if checked { "[x] " } else { "[ ] " };
                push_text(
                    &mut lines,
                    prefix,
                    InlineStyle::PLAIN,
                    false,
                    None,
                    None,
                    current_line,
                );
            }
            _ => {}
        }
    }

    // pulldown-cmark only recognizes [ ]/[x] task markers. Detect extended
    // markers (~, -, /, !) from rendered list-item text so they render as tasks.
    let mut task_index = 0usize;
    for line in &mut lines {
        if line.kind != MarkdownLineKind::ListItem {
            continue;
        }
        if line.task.is_none() {
            if let Some(state) = detect_extended_task(line) {
                // Avoid turning plain "[link]" text into a task: only accept known states.
                line.task = Some(TaskMarker { index: 0, state });
            }
        }
        if let Some(task) = line.task.as_mut() {
            task.index = task_index;
            task_index += 1;
        }
    }

    trim_trailing_blank_lines(&mut lines);
    if lines.is_empty() {
        lines.push(MarkdownLine::default());
    }
    MarkdownDocument { lines }
}

fn detect_extended_task(line: &MarkdownLine) -> Option<TaskState> {
    let first = line.spans.first()?;
    let text = first.text.as_str();
    let inner = text.strip_prefix('[')?;
    let mut chars = inner.chars();
    let ch = chars.next()?;
    if chars.next()? != ']' {
        return None;
    }
    let rest = chars.as_str();
    if !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    TaskState::from_marker_char(ch)
}

fn heading_level(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Emit buffered table rows as structured rows plus their monospace text form. The text form pads
/// every column to its widest cell and aligns per the divider, so frontends that cannot lay out
/// cells still show true columns; frontends with real cells read [`MarkdownTableRow`].
fn flush_table(
    lines: &mut Vec<MarkdownLine>,
    rows: &[Vec<Vec<MarkdownSpan>>],
    alignment: &[Alignment],
    header_line: usize,
) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return;
    }
    let alignment: Vec<ColumnAlignment> = (0..columns)
        .map(|column| {
            alignment
                .get(column)
                .copied()
                .map(ColumnAlignment::from)
                .unwrap_or_default()
        })
        .collect();
    let mut widths = vec![0usize; columns];
    for row in rows {
        for (column, cell) in row.iter().enumerate() {
            let width = cell
                .iter()
                .map(|span| span.text.chars().count())
                .sum::<usize>();
            widths[column] = widths[column].max(width);
        }
    }
    for (index, row) in rows.iter().enumerate() {
        let cells: Vec<Vec<MarkdownSpan>> = (0..columns)
            .map(|column| row.get(column).cloned().unwrap_or_default())
            .collect();
        let table = MarkdownTableRow {
            header: index == 0,
            divider: false,
            cells,
            widths: widths.clone(),
            alignment: alignment.clone(),
        };
        lines.push(MarkdownLine {
            kind: MarkdownLineKind::TableRow,
            prefix: String::new(),
            spans: vec![MarkdownSpan::plain(table.plain_text())],
            task: None,
            table: Some(table),
            source_line: header_line + if index == 0 { 0 } else { index + 1 },
        });
        if index == 0 {
            let divider = MarkdownTableRow {
                header: false,
                divider: true,
                cells: Vec::new(),
                widths: widths.clone(),
                alignment: alignment.clone(),
            };
            lines.push(MarkdownLine {
                kind: MarkdownLineKind::TableRow,
                prefix: String::new(),
                spans: vec![MarkdownSpan::plain(divider.plain_text())],
                task: None,
                table: Some(divider),
                source_line: header_line + 1,
            });
        }
    }
    push_blank_line(lines);
}

/// One divider cell, GFM-style, matching the column width.
fn divider_cell(width: usize, alignment: ColumnAlignment) -> String {
    match alignment {
        ColumnAlignment::Left => format!(":{}", "-".repeat(width.saturating_sub(1))),
        ColumnAlignment::Right => format!("{}:", "-".repeat(width.saturating_sub(1))),
        ColumnAlignment::Center => {
            let dashes = width.saturating_sub(2);
            let left = dashes / 2 + dashes % 2;
            format!(":{}{}:", "-".repeat(left), "-".repeat(dashes / 2))
        }
        ColumnAlignment::None => "-".repeat(width),
    }
}

/// Append text to a span list, merging into the last span when the style, image
/// destination, and link destination match.
fn push_span(
    spans: &mut Vec<MarkdownSpan>,
    text: &str,
    style: InlineStyle,
    image: Option<&str>,
    link: Option<&str>,
) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.style == style
        && last.image.as_deref() == image
        && last.link.as_deref() == link
    {
        last.text.push_str(text);
    } else {
        spans.push(MarkdownSpan {
            text: text.to_string(),
            style,
            image: image.map(str::to_owned),
            link: link.map(str::to_owned),
        });
    }
}

/// Expand `[[Target|Label]]`, `[[Target]]`, and `![[asset.png]]` wiki links into standard Markdown
/// links so the parser styles them like any other link. Fenced code blocks keep their raw text.
fn expand_wikilinks(source: &str) -> String {
    if !source.contains("[[") {
        return source.to_owned();
    }
    let mut expanded = String::with_capacity(source.len());
    let mut in_fence = false;
    for line in source.split('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            expanded.push_str(line);
        } else if in_fence {
            expanded.push_str(line);
        } else {
            expanded.push_str(&expand_line_wikilinks(line));
        }
        expanded.push('\n');
    }
    expanded.pop();
    expanded
}

fn expand_line_wikilinks(line: &str) -> String {
    let mut expanded = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find("[[") {
        let before = &rest[..open];
        let embed = before.ends_with('!');
        let content_start = open + 2;
        let Some(end) = rest[content_start..].find("]]") else {
            break;
        };
        expanded.push_str(if embed {
            &before[..before.len() - 1]
        } else {
            before
        });
        let content_end = content_start + end;
        let inner = &rest[content_start..content_end];
        let (target, label) = inner
            .split_once('|')
            .map(|(target, label)| (target, Some(label.trim())))
            .unwrap_or((inner, None));
        let target = target.trim();
        let explicit_label = label;
        let label = explicit_label.unwrap_or(target);
        if target.is_empty() || label.is_empty() {
            expanded.push_str(&rest[open..content_end + 2]);
            rest = &rest[content_end + 2..];
            continue;
        }
        if let Some(table) = target.strip_prefix("table:") {
            // Table references are links, never images: the label is the display name and the
            // destination keeps the cross-surface scheme so renderers can style it.
            let table = table.trim();
            let label = explicit_label.unwrap_or(table);
            expanded.push_str(&format!("[▦ {label}](<sheetah:table/{table}>)"));
        } else if embed {
            expanded.push_str(&format!("![{label}](<{target}>)"));
        } else {
            expanded.push_str(&format!("[{label}](<{target}>)"));
        }
        rest = &rest[content_end + 2..];
    }
    expanded.push_str(rest);
    expanded
}

/// Whether a link destination points at a spreadsheet table from a note.
fn is_table_reference(destination: &str) -> bool {
    destination.starts_with("sheetah:table/") || destination.starts_with("table:")
}

/// One-line summary for a `sheetah-table` block. Parse errors stay visible in the embed instead
/// of failing the whole note render.
fn table_embed_summary(body: &str) -> (String, InlineStyle) {
    use crate::shape::SortOrder;

    match crate::reference::parse_table_embed_options(body) {
        Ok(options) => {
            let mut text = format!("▦ {}", options.table);
            if let Some(view) = &options.view {
                text.push_str(&format!(" · view {view}"));
            }
            if !options.sort.is_empty() {
                let sorts = options
                    .sort
                    .iter()
                    .map(|(column, order)| {
                        let order = match order {
                            SortOrder::Ascending => "asc",
                            SortOrder::Descending => "desc",
                        };
                        format!("{column} {order}")
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                text.push_str(&format!(" · sort {sorts}"));
            }
            if !options.filter.is_empty() {
                text.push_str(&format!(" · {} filter(s)", options.filter.len()));
            }
            if let Some(limit) = options.limit {
                text.push_str(&format!(" · limit {limit}"));
            }
            if !options.formulas.is_empty() {
                text.push_str(&format!(" · {} formula(s)", options.formulas.len()));
            }
            (text, InlineStyle::TABLE_REF)
        }
        Err(error) => (
            format!("▦ table embed error: {error}"),
            InlineStyle::TABLE_REF,
        ),
    }
}

fn ensure_line(lines: &mut Vec<MarkdownLine>, source_line: usize) {
    if lines.is_empty() {
        lines.push(MarkdownLine {
            source_line,
            ..MarkdownLine::default()
        });
    }
}

fn start_block(lines: &mut Vec<MarkdownLine>, source_line: usize) {
    if lines.len() == 1 && lines[0].plain_text().is_empty() && lines[0].prefix.is_empty() {
        lines[0].source_line = source_line;
        return;
    }
    if lines
        .last()
        .is_some_and(|line| !line.plain_text().is_empty() || !line.prefix.is_empty())
    {
        lines.push(MarkdownLine {
            source_line,
            ..MarkdownLine::default()
        });
    }
}

fn push_blank_line(lines: &mut Vec<MarkdownLine>) {
    if lines
        .last()
        .is_some_and(|line| !line.plain_text().is_empty() || !line.prefix.is_empty())
    {
        let source_line = lines
            .last()
            .map(|line| line.source_line + 1)
            .unwrap_or_default();
        lines.push(MarkdownLine {
            source_line,
            ..MarkdownLine::default()
        });
    }
}

fn trim_trailing_blank_lines(lines: &mut Vec<MarkdownLine>) {
    while lines
        .last()
        .is_some_and(|line| line.plain_text().is_empty() && line.prefix.is_empty())
    {
        lines.pop();
    }
}

fn push_text(
    lines: &mut Vec<MarkdownLine>,
    text: &str,
    style: InlineStyle,
    in_code_block: bool,
    image: Option<&str>,
    link: Option<&str>,
    event_source_line: usize,
) {
    ensure_line(lines, event_source_line);
    for (index, part) in text.split('\n').enumerate() {
        if index > 0 {
            let kind = lines.last().map(|line| line.kind).unwrap_or_default();
            let prefix = if in_code_block || kind == MarkdownLineKind::CodeBlock {
                String::new()
            } else {
                lines
                    .last()
                    .map(|line| line.prefix.clone())
                    .unwrap_or_default()
            };
            lines.push(MarkdownLine {
                kind,
                prefix,
                spans: Vec::new(),
                task: None,
                table: None,
                source_line: event_source_line + index,
            });
        }
        if part.is_empty() {
            continue;
        }
        let line = lines.last_mut().expect("line");
        // The first text on a line fixes its source line (block-start events
        // like a code fence sit on the preceding source line).
        if line.spans.is_empty() {
            line.source_line = event_source_line + index;
        }
        push_span(&mut line.spans, part, style, image, link);
    }
}
