//! Markdown rendering for spreadsheet text cells.
//!
//! The model owns parsing and produces a frontend-neutral styled document. Frontends map spans to
//! their native text styling systems. This keeps Markdown semantics shared and persistence
//! unchanged: stored values remain plain `ColumnKind::Text` strings.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InlineStyle(u8);

impl InlineStyle {
    pub const PLAIN: Self = Self(0);
    pub const BOLD: Self = Self(1 << 0);
    pub const ITALIC: Self = Self(1 << 1);
    pub const CODE: Self = Self(1 << 2);
    pub const LINK: Self = Self(1 << 3);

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
}

impl MarkdownSpan {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            style: InlineStyle::PLAIN,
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

/// Render Markdown source into styled lines. The renderer is intentionally conservative: it keeps
/// source-readable prefixes for headings/lists/quotes and treats unsupported constructs as text.
pub fn render_markdown(source: &str) -> MarkdownDocument {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_STRIKETHROUGH);
    let parser = Parser::new_ext(source, options);

    let mut lines = vec![MarkdownLine::default()];
    let mut style = InlineStyle::PLAIN;
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut _pending_list_prefix: Option<String> = None;
    let mut blockquote_depth = 0usize;
    let mut in_code_block = false;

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
                Tag::Link { .. } => style.insert(InlineStyle::LINK),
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
                TagEnd::Link => style.remove(InlineStyle::LINK),
                TagEnd::CodeBlock => {
                    in_code_block = false;
                    push_blank_line(&mut lines);
                }
                _ => {}
            },
            Event::Text(text) => push_text(&mut lines, &text, style, in_code_block),
            Event::Code(text) => {
                let mut code_style = style;
                code_style.insert(InlineStyle::CODE);
                push_text(&mut lines, &text, code_style, false);
            }
            Event::SoftBreak | Event::HardBreak => {
                push_text(&mut lines, "\n", style, in_code_block)
            }
            Event::Rule => {
                start_block(&mut lines);
                push_text(&mut lines, "---", style, false);
                push_blank_line(&mut lines);
            }
            Event::TaskListMarker(checked) => {
                let prefix = if checked { "[x] " } else { "[ ] " };
                push_text(&mut lines, prefix, InlineStyle::PLAIN, false);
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

fn push_text(lines: &mut Vec<MarkdownLine>, text: &str, style: InlineStyle, in_code_block: bool) {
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
        if let Some(last) = line.spans.last_mut()
            && last.style == style
        {
            last.text.push_str(part);
        } else {
            line.spans.push(MarkdownSpan {
                text: part.to_string(),
                style,
            });
        }
    }
}
