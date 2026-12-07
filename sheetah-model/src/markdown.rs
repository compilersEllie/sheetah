//! Markdown rendering for spreadsheet text cells.
//!
//! The model owns parsing and produces a frontend-neutral styled document. Frontends map spans to
//! their native text styling systems. This keeps Markdown semantics shared and persistence
//! unchanged: stored values remain plain `ColumnKind::Text` strings.

use pulldown_cmark::{Alignment, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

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
}

impl MarkdownSpan {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: InlineStyle::PLAIN,
            image: None,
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
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MarkdownLine {
    pub kind: MarkdownLineKind,
    pub prefix: String,
    pub spans: Vec<MarkdownSpan>,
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
                .map(|line| MarkdownLine {
                    kind: MarkdownLineKind::Paragraph,
                    prefix: String::new(),
                    spans: vec![MarkdownSpan::plain(line)],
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

/// Render Markdown source into styled lines, caching immutable results by source. Bounded; when
/// full, the cache is cleared. Frontend rendering still rebuilds native elements from this shared
/// document.
pub fn render_markdown_cached(source: &str) -> MarkdownDocument {
    const CACHE_LIMIT: usize = 256;
    static CACHE: OnceLock<Mutex<HashMap<String, MarkdownDocument>>> = OnceLock::new();

    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(document) = cache
        .lock()
        .expect("markdown cache lock")
        .get(source)
        .cloned()
    {
        return document;
    }

    let rendered = render_markdown(source);
    let mut cache = cache.lock().expect("markdown cache lock");
    if cache.len() >= CACHE_LIMIT {
        cache.clear();
    }
    cache.insert(source.to_owned(), rendered.clone());
    rendered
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
    let parser = Parser::new_ext(source, options);

    let mut lines = vec![MarkdownLine::default()];
    let mut style = InlineStyle::PLAIN;
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut _pending_list_prefix: Option<String> = None;
    let mut blockquote_depth = 0usize;
    let mut in_code_block = false;
    let mut image_destination: Option<String> = None;
    let mut table_alignment: Vec<Alignment> = Vec::new();
    let mut table_rows: Vec<Vec<Vec<MarkdownSpan>>> = Vec::new();
    let mut table_row: Vec<Vec<MarkdownSpan>> = Vec::new();
    let mut table_cell: Vec<MarkdownSpan> = Vec::new();
    let mut in_table = false;

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Paragraph => ensure_line(&mut lines),
                Tag::Heading { level, .. } => {
                    start_block(&mut lines);
                    let line = lines.last_mut().expect("line");
                    line.kind = MarkdownLineKind::Heading(heading_level(level));
                    line.prefix = format!("{} ", "#".repeat(heading_level(level) as usize));
                }
                Tag::BlockQuote(_) => {
                    blockquote_depth += 1;
                    start_block(&mut lines);
                    let line = lines.last_mut().expect("line");
                    line.kind = MarkdownLineKind::BlockQuote;
                    line.prefix = "> ".repeat(blockquote_depth);
                }
                Tag::List(start) => list_stack.push(start),
                Tag::Item => {
                    start_block(&mut lines);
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
                        None => "- ".to_string(),
                    };
                    line.prefix = format!("{}{}", "  ".repeat(depth), marker);
                    _pending_list_prefix = None;
                }
                Tag::Emphasis => style.insert(InlineStyle::ITALIC),
                Tag::Strong => style.insert(InlineStyle::BOLD),
                Tag::Strikethrough => style.insert(InlineStyle::STRIKETHROUGH),
                Tag::Link { .. } => style.insert(InlineStyle::LINK),
                Tag::Image { dest_url, .. } => {
                    style.insert(InlineStyle::IMAGE);
                    image_destination = Some(dest_url.into_string());
                }
                Tag::Table(alignment) => {
                    in_table = true;
                    table_alignment = alignment;
                    table_row = Vec::new();
                    table_cell = Vec::new();
                    start_block(&mut lines);
                }
                Tag::TableHead | Tag::TableRow => {
                    table_row = Vec::new();
                    table_cell = Vec::new();
                }
                Tag::CodeBlock(_) => {
                    start_block(&mut lines);
                    let line = lines.last_mut().expect("line");
                    line.kind = MarkdownLineKind::CodeBlock;
                    in_code_block = true;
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
                TagEnd::Link => style.remove(InlineStyle::LINK),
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
                    flush_table(&mut lines, &table_rows, &table_alignment);
                    table_alignment.clear();
                    table_rows.clear();
                }
                TagEnd::CodeBlock => {
                    in_code_block = false;
                    push_blank_line(&mut lines);
                }
                _ => {}
            },
            Event::Text(text) => {
                if in_table {
                    push_span(&mut table_cell, &text, style, image_destination.as_deref());
                } else {
                    push_text(
                        &mut lines,
                        &text,
                        style,
                        in_code_block,
                        image_destination.as_deref(),
                    );
                }
            }
            Event::Code(text) => {
                let mut code_style = style;
                code_style.insert(InlineStyle::CODE);
                if in_table {
                    push_span(&mut table_cell, &text, code_style, None);
                } else {
                    push_text(&mut lines, &text, code_style, false, None);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if in_table {
                    push_span(&mut table_cell, " ", style, None);
                } else {
                    push_text(&mut lines, "\n", style, in_code_block, None)
                }
            }
            Event::Rule => {
                start_block(&mut lines);
                push_text(&mut lines, "---", style, false, None);
                push_blank_line(&mut lines);
            }
            Event::TaskListMarker(checked) => {
                let prefix = if checked { "[x] " } else { "[ ] " };
                push_text(&mut lines, prefix, InlineStyle::PLAIN, false, None);
            }
            _ => {}
        }
    }

    trim_trailing_blank_lines(&mut lines);
    if lines.is_empty() {
        lines.push(MarkdownLine::default());
    }
    MarkdownDocument { lines }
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

/// Emit buffered table rows as `| cell |` lines, padding every column to its widest cell and
/// aligning per the divider. The divider is emitted after the head row and encodes the
/// alignment GFM-style (`:---` / `---:` / `:---:`), so monospace frontends show true columns.
fn flush_table(
    lines: &mut Vec<MarkdownLine>,
    rows: &[Vec<Vec<MarkdownSpan>>],
    alignment: &[Alignment],
) {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return;
    }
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
        let mut spans = vec![MarkdownSpan::plain("| ")];
        for (column, cell_width) in widths.iter().enumerate() {
            if column > 0 {
                spans.push(MarkdownSpan::plain(" | "));
            }
            let cell = row.get(column).cloned().unwrap_or_default();
            let width = cell
                .iter()
                .map(|span| span.text.chars().count())
                .sum::<usize>();
            let pad = cell_width.saturating_sub(width);
            let (left, right) = match alignment.get(column).copied() {
                Some(Alignment::Right) => (pad, 0),
                Some(Alignment::Center) => (pad / 2, pad - pad / 2),
                Some(Alignment::Left) | None | Some(Alignment::None) => (0, pad),
            };
            if left > 0 {
                spans.push(MarkdownSpan::plain(" ".repeat(left)));
            }
            spans.extend(cell);
            if right > 0 {
                spans.push(MarkdownSpan::plain(" ".repeat(right)));
            }
        }
        spans.push(MarkdownSpan::plain(" |"));
        lines.push(MarkdownLine {
            kind: MarkdownLineKind::TableRow,
            prefix: String::new(),
            spans,
        });
        if index == 0 {
            let mut divider = String::from("| ");
            for (column, cell_width) in widths.iter().enumerate() {
                if column > 0 {
                    divider.push_str(" | ");
                }
                divider.push_str(&divider_cell(
                    *cell_width,
                    alignment.get(column).copied().unwrap_or(Alignment::None),
                ));
            }
            divider.push_str(" |");
            lines.push(MarkdownLine {
                kind: MarkdownLineKind::TableRow,
                prefix: String::new(),
                spans: vec![MarkdownSpan::plain(divider)],
            });
        }
    }
    push_blank_line(lines);
}

/// One divider cell, GFM-style, matching the column width.
fn divider_cell(width: usize, alignment: Alignment) -> String {
    match alignment {
        Alignment::Left => format!(":{}", "-".repeat(width.saturating_sub(1))),
        Alignment::Right => format!("{}:", "-".repeat(width.saturating_sub(1))),
        Alignment::Center => {
            let dashes = width.saturating_sub(2);
            let left = dashes / 2 + dashes % 2;
            format!(":{}{}:", "-".repeat(left), "-".repeat(dashes / 2))
        }
        Alignment::None => "-".repeat(width),
    }
}

/// Append text to a span list, merging into the last span when the style and image destination
/// match.
fn push_span(spans: &mut Vec<MarkdownSpan>, text: &str, style: InlineStyle, image: Option<&str>) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = spans.last_mut()
        && last.style == style
        && last.image.as_deref() == image
    {
        last.text.push_str(text);
    } else {
        spans.push(MarkdownSpan {
            text: text.to_string(),
            style,
            image: image.map(str::to_owned),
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
        expanded.push_str(if embed {
            &before[..before.len() - 1]
        } else {
            before
        });
        let content_start = open + 2;
        let Some(end) = rest[content_start..].find("]]") else {
            break;
        };
        let content_end = content_start + end;
        let inner = &rest[content_start..content_end];
        let (target, label) = inner
            .split_once('|')
            .map(|(target, label)| (target, Some(label.trim())))
            .unwrap_or((inner, None));
        let target = target.trim();
        let label = label.unwrap_or(target);
        if target.is_empty() || label.is_empty() {
            expanded.push_str(&rest[open..content_end + 2]);
            rest = &rest[content_end + 2..];
            continue;
        }
        if embed {
            expanded.push_str(&format!("![{label}](<{target}>)"));
        } else {
            expanded.push_str(&format!("[{label}](<{target}>)"));
        }
        rest = &rest[content_end + 2..];
    }
    expanded.push_str(rest);
    expanded
}

fn ensure_line(lines: &mut Vec<MarkdownLine>) {
    if lines.is_empty() {
        lines.push(MarkdownLine::default());
    }
}

fn start_block(lines: &mut Vec<MarkdownLine>) {
    if lines.len() == 1 && lines[0].plain_text().is_empty() && lines[0].prefix.is_empty() {
        return;
    }
    if lines
        .last()
        .is_some_and(|line| !line.plain_text().is_empty() || !line.prefix.is_empty())
    {
        lines.push(MarkdownLine::default());
    }
}

fn push_blank_line(lines: &mut Vec<MarkdownLine>) {
    if lines
        .last()
        .is_some_and(|line| !line.plain_text().is_empty() || !line.prefix.is_empty())
    {
        lines.push(MarkdownLine::default());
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
) {
    ensure_line(lines);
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
            });
        }
        if part.is_empty() {
            continue;
        }
        let line = lines.last_mut().expect("line");
        push_span(&mut line.spans, part, style, image);
    }
}
