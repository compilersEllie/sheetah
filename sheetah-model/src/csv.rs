//! Minimal RFC 4180 CSV codec.
//!
//! Hand-rolled instead of depending on the `csv` crate (which is not available in the offline
//! registry cache): quoted fields, doubled quotes, embedded commas/newlines, CRLF and LF record
//! separators, and a trailing record terminator on write.

use crate::error::{Result, SheetahError};
use std::str::Chars;

/// Parse `text` into rectangular records of field strings.
///
/// The reader accepts both CRLF and LF record separators and tolerates a missing terminator on the
/// final record. A lone `\r` that is not part of CRLF is field data, matching RFC 4180's rule that
/// only CRLF separates records. Every record must have the same field count as the first.
pub fn parse(text: &str) -> Result<Vec<Vec<String>>> {
    let mut parser = Parser {
        chars: text.chars().peekable(),
        records: Vec::new(),
        record: Vec::new(),
        field: String::new(),
        state: FieldState::Start,
    };
    parser.run()?;
    let expected = parser.records.first().map(Vec::len);
    for (index, record) in parser.records.iter().enumerate() {
        if Some(record.len()) != expected {
            return Err(csv_error(format!(
                "record {} has {} {}; expected {}",
                index + 1,
                record.len(),
                if record.len() == 1 { "field" } else { "fields" },
                expected.unwrap_or(0)
            )));
        }
    }
    Ok(parser.records)
}

/// Serialize records as RFC 4180 text: CRLF separators, a trailing terminator, and quotes only
/// where a field contains a comma, quote, or carriage return/line feed.
pub fn write(records: &[Vec<String>]) -> String {
    let mut out = String::new();
    for record in records {
        for (index, field) in record.iter().enumerate() {
            if index > 0 {
                out.push(',');
            }
            if needs_quotes(field) {
                out.push('"');
                for character in field.chars() {
                    if character == '"' {
                        out.push('"');
                    }
                    out.push(character);
                }
                out.push('"');
            } else {
                out.push_str(field);
            }
        }
        out.push_str("\r\n");
    }
    out
}

/// A field must be quoted when it contains a separator, a quote, or a record terminator.
fn needs_quotes(field: &str) -> bool {
    field.contains(',') || field.contains('"') || field.contains('\r') || field.contains('\n')
}

/// CSV failures carry a human-readable message, surfaced as `error: CSV error: ...`. The session
/// shares this constructor so every CSV failure reports through the same variant.
pub(crate) fn csv_error(message: impl Into<String>) -> SheetahError {
    SheetahError::Csv(message.into())
}

/// Where the parser is inside the current field.
#[derive(Clone, Copy, Eq, PartialEq)]
enum FieldState {
    /// At a field boundary; a quote opens a quoted field.
    Start,
    /// Inside an unquoted field; a quote is malformed here.
    Unquoted,
    /// Inside a quoted field; doubled quotes are escapes.
    Quoted,
    /// A quoted field just closed; only a separator or end of record may follow.
    Closed,
}

struct Parser<'a> {
    chars: std::iter::Peekable<Chars<'a>>,
    records: Vec<Vec<String>>,
    record: Vec<String>,
    field: String,
    state: FieldState,
}

impl Parser<'_> {
    fn run(&mut self) -> Result<()> {
        loop {
            match self.state {
                FieldState::Quoted => self.step_quoted()?,
                FieldState::Closed => match self.chars.peek().copied() {
                    None => {
                        self.finish_record();
                        return Ok(());
                    }
                    Some(',') => {
                        self.chars.next();
                        self.end_field();
                    }
                    Some('\n') => {
                        self.chars.next();
                        self.end_record();
                    }
                    Some('\r') => {
                        self.chars.next();
                        if self.chars.peek() == Some(&'\n') {
                            self.chars.next();
                            self.end_record();
                        } else {
                            // RFC 4180 separates records with CRLF; a lone CR is field data, and
                            // field data cannot follow a closing quote.
                            return Err(csv_error(format!(
                                "record {} has data after a closing quote",
                                self.record_number()
                            )));
                        }
                    }
                    Some(_) => {
                        return Err(csv_error(format!(
                            "record {} has data after a closing quote",
                            self.record_number()
                        )));
                    }
                },
                FieldState::Start | FieldState::Unquoted => match self.chars.peek().copied() {
                    None => {
                        self.finish_record();
                        return Ok(());
                    }
                    Some('"') => {
                        self.chars.next();
                        if self.state == FieldState::Start {
                            self.state = FieldState::Quoted;
                        } else {
                            return Err(csv_error(format!(
                                "record {} contains a quote in an unquoted field",
                                self.record_number()
                            )));
                        }
                    }
                    Some(',') => {
                        self.chars.next();
                        self.end_field();
                    }
                    Some('\n') => {
                        self.chars.next();
                        self.end_record();
                    }
                    Some('\r') => {
                        self.chars.next();
                        if self.chars.peek() == Some(&'\n') {
                            self.chars.next();
                            self.end_record();
                        } else {
                            // RFC 4180 separates records with CRLF; a lone CR is field data.
                            self.field.push('\r');
                            self.state = FieldState::Unquoted;
                        }
                    }
                    Some(character) => {
                        self.chars.next();
                        self.field.push(character);
                        self.state = FieldState::Unquoted;
                    }
                },
            }
        }
    }

    /// Consume one character inside a quoted field. Returns the parser's result so the caller's
    /// `match` stays in tail position.
    fn step_quoted(&mut self) -> Result<()> {
        match self.chars.next() {
            None => Err(csv_error(format!(
                "unterminated quoted field in record {}",
                self.record_number()
            ))),
            Some('"') => {
                if self.chars.peek() == Some(&'"') {
                    self.chars.next();
                    self.field.push('"');
                } else {
                    self.state = FieldState::Closed;
                }
                Ok(())
            }
            Some(character) => {
                self.field.push(character);
                Ok(())
            }
        }
    }

    fn end_field(&mut self) {
        let field = std::mem::take(&mut self.field);
        self.record.push(field);
        self.state = FieldState::Start;
    }

    fn end_record(&mut self) {
        self.end_field();
        let record = std::mem::take(&mut self.record);
        self.records.push(record);
    }

    /// Emit the final record unless nothing is pending: a trailing record terminator must not add
    /// an empty record after it, but a just-closed quoted field is pending even when it is empty.
    fn finish_record(&mut self) {
        if self.state == FieldState::Closed || !self.field.is_empty() || !self.record.is_empty() {
            self.end_record();
        }
    }

    fn record_number(&self) -> usize {
        self.records.len() + 1
    }
}
