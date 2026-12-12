//! JSON - Pretty-printed JSON with syntax highlighting.
//!
//! This module provides a JSON renderable for rendering JSON data
//! with syntax highlighting and configurable formatting. It uses semantic
//! coloring to distinguish keys, strings, numbers, booleans, and null values.
//! Parsing preserves the precision of JSON integers and decimals, including
//! numbers beyond the range of Rust's fixed-width integer types.
//!
//! # Feature Flag
//!
//! This module requires the `json` feature to be enabled:
//!
//! ```toml
//! [dependencies]
//! rich_rust = { version = "0.1", features = ["json"] }
//! ```
//!
//! Or enable all optional features with:
//!
//! ```toml
//! rich_rust = { version = "0.1", features = ["full"] }
//! ```
//!
//! # Dependencies
//!
//! Enabling this feature adds the [`serde_json`](https://docs.rs/serde_json) crate
//! as a dependency for JSON parsing and value representation.
//!
//! # Basic Usage
//!
//! ```rust,ignore
//! use rich_rust::renderables::json::Json;
//!
//! // From a JSON string
//! let data = r#"{"name": "Alice", "age": 30, "active": true}"#;
//! let json = Json::from_str(data).unwrap();
//! let segments = json.render();
//!
//! // From a serde_json::Value
//! use serde_json::json;
//! let json = Json::new(json!({"key": "value"}));
//! ```
//!
//! # Indentation Options
//!
//! ```rust,ignore
//! use rich_rust::renderables::json::Json;
//!
//! let json = Json::from_str(r#"{"a": [1, 2, 3]}"#).unwrap()
//!     .indent(4);  // Use 4-space indentation (default is 2)
//! ```
//!
//! # Sorting Keys
//!
//! ```rust,ignore
//! use rich_rust::renderables::json::Json;
//!
//! // Keys will appear in alphabetical order
//! let json = Json::from_str(r#"{"z": 1, "a": 2, "m": 3}"#).unwrap()
//!     .sort_keys(true);
//! ```
//!
//! # Custom Themes
//!
//! The default theme uses semantic colors:
//! - **Keys**: Blue, bold
//! - **Strings**: Green
//! - **Numbers**: Cyan
//! - **Booleans**: Yellow
//! - **Null**: Magenta, italic
//! - **Brackets/braces**: White
//! - **Punctuation**: White
//!
//! You can customize the theme:
//!
//! ```rust,ignore
//! use rich_rust::renderables::json::{Json, JsonTheme};
//! use rich_rust::style::Style;
//!
//! let theme = JsonTheme {
//!     key: Style::new().bold().color_str("red").unwrap(),
//!     string: Style::new().color_str("blue").unwrap(),
//!     number: Style::new().color_str("green").unwrap(),
//!     boolean: Style::new().color_str("yellow").unwrap(),
//!     null: Style::new().color_str("white").unwrap(),
//!     bracket: Style::new().color_str("cyan").unwrap(),
//!     punctuation: Style::new().color_str("magenta").unwrap(),
//! };
//!
//! let json = Json::from_str(r#"{"key": "value"}"#).unwrap()
//!     .theme(theme);
//! ```
//!
//! # Disabling Highlighting
//!
//! ```rust,ignore
//! use rich_rust::renderables::json::Json;
//!
//! // Render without colors (plain text)
//! let json = Json::from_str(r#"{"key": "value"}"#).unwrap()
//!     .highlight(false);
//! ```
//!
//! # Plain Text Output
//!
//! ```rust,ignore
//! use rich_rust::renderables::json::Json;
//!
//! let json = Json::from_str(r#"{"key": "value"}"#).unwrap();
//! let plain = json.to_plain_string();  // Get formatted JSON without ANSI codes
//! ```
//!
//! # Known Limitations
//!
//! - **Large JSON**: Very large JSON documents may be slow to render due to
//!   per-token segment creation
//! - **Streaming**: [`Json::stream`] reads consecutive documents one at a time.
//!   [`Json::stream_array`] processes one element of a top-level array at a time.
//!   Each individual document or element must fit in memory.
//! - **Trailing commas**: Standard JSON only; no trailing comma support
//! - **Python Rich JSON option parity**: `rich_rust` matches Python Rich JSON formatting
//!   for the supported option set (`indent: None|int|str`, `sort_keys`, `ensure_ascii`,
//!   `highlight`). Python-only options such as `check_circular`, `allow_nan`, and `default`
//!   exist in Python's `json.dumps` API but don't map cleanly to Rust's `serde_json`
//!   value model.

use std::cell::Cell;
use std::fmt::Write as _;
use std::io::{self, Read};

use serde::de::{MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer as _, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;

use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::segment::Segment;
use crate::style::Style;

/// Default theme colors for JSON syntax highlighting.
#[derive(Debug, Clone)]
pub struct JsonTheme {
    /// Style for object/array keys.
    pub key: Style,
    /// Style for string values.
    pub string: Style,
    /// Style for number values.
    pub number: Style,
    /// Style for boolean `true`.
    pub bool_true: Style,
    /// Style for boolean `false`.
    pub bool_false: Style,
    /// Style for null values.
    pub null: Style,
    /// Style for brackets and braces.
    pub bracket: Style,
    /// Style for colons and commas.
    pub punctuation: Style,
}

impl Default for JsonTheme {
    fn default() -> Self {
        // These defaults are intended to match Python Rich's theme defaults:
        // - json.key: bold blue
        // - json.str: green
        // - json.number: bold cyan
        // - json.bool_true: bright_green italic
        // - json.bool_false: bright_red italic
        // - json.null: magenta italic
        // - json.brace: bold
        Self {
            key: Style::new().color_str("blue").unwrap_or_default().bold(),
            string: Style::new().color_str("green").unwrap_or_default(),
            number: Style::new().color_str("cyan").unwrap_or_default().bold(),
            null: Style::new()
                .color_str("magenta")
                .unwrap_or_default()
                .italic(),
            bool_true: Style::new()
                .color_str("bright_green")
                .unwrap_or_default()
                .italic(),
            bool_false: Style::new()
                .color_str("bright_red")
                .unwrap_or_default()
                .italic(),
            bracket: Style::new().bold(),
            punctuation: Style::new(),
        }
    }
}

/// JSON indentation configuration (Python Rich compatible).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonIndent {
    /// Compact mode (`indent=None` in Python): no newlines; still uses `": "` and `", "` separators.
    None,
    /// Indent using N spaces (`indent=int` in Python).
    Spaces(usize),
    /// Indent using the given string (`indent=str` in Python).
    ///
    /// Note: Tabs in the indent string are expanded to spaces using the console tab size
    /// when rendering, matching Rich's default `Text.expand_tabs` behavior.
    String(String),
}

impl Default for JsonIndent {
    fn default() -> Self {
        Self::Spaces(2)
    }
}

/// Formatting options for rendering JSON.
///
/// This is intentionally aligned with Python Rich's `rich.json.JSON` constructor options
/// where they map cleanly to Rust.
#[derive(Debug, Clone)]
pub struct JsonOptions {
    pub indent: JsonIndent,
    pub highlight: bool,
    pub sort_keys: bool,
    pub ensure_ascii: bool,
}

impl Default for JsonOptions {
    fn default() -> Self {
        Self {
            indent: JsonIndent::default(),
            highlight: true,
            sort_keys: false,
            ensure_ascii: false,
        }
    }
}

/// A renderable for JSON data with syntax highlighting.
#[derive(Debug, Clone)]
pub struct Json {
    /// The JSON value to render.
    value: Value,
    /// Indentation configuration (pretty vs compact).
    indent: JsonIndent,
    /// Whether to sort object keys alphabetically.
    sort_keys: bool,
    /// Whether to escape non-ASCII characters.
    ensure_ascii: bool,
    /// Whether to apply syntax highlighting.
    highlight: bool,
    /// Theme for syntax highlighting.
    theme: JsonTheme,
    /// An explicitly configured palette takes precedence over Console themes.
    theme_explicit: bool,
}

#[derive(Clone, Copy)]
struct JsonLayout {
    tab_size: usize,
    width: usize,
    max_indent_spaces: usize,
    height: usize,
}

/// Formatting tokens shared by styled rendering and intrinsic measurement.
enum JsonToken<'a> {
    Null,
    Bool(bool),
    Number(&'a serde_json::Number),
    String(&'a str),
    Key(&'a str),
    Bracket(&'static str),
    Punctuation(&'static str),
    Line,
    Indent(usize),
}

/// Widths of formatted words and logical lines, without storing formatted text.
struct JsonMeasurement {
    bounds: Measurement,
    line: usize,
    word: usize,
    width: usize,
    tab_size: usize,
}

impl JsonMeasurement {
    fn saturated(&self) -> bool {
        self.bounds.minimum == self.width && self.bounds.maximum == self.width
    }

    fn spaces(&mut self, count: usize) {
        if count > 0 {
            self.line = self.line.saturating_add(count).min(self.width);
            self.bounds.maximum = self.bounds.maximum.max(self.line);
            self.word = 0;
        }
    }

    fn indent(&mut self, indent: &JsonIndent, depth: usize) {
        match indent {
            JsonIndent::None => {}
            JsonIndent::Spaces(spaces) => self.spaces(spaces.saturating_mul(depth)),
            JsonIndent::String(unit) => {
                if !unit.is_empty() {
                    for _ in 0..depth {
                        if self.write_str(unit).is_err() {
                            break;
                        }
                    }
                }
            }
        }
    }
}

impl std::fmt::Write for JsonMeasurement {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        for ch in text.chars() {
            if ch == '\n' {
                self.line = 0;
                self.word = 0;
            } else if ch == '\t' && self.tab_size > 0 {
                self.spaces(self.tab_size - self.line % self.tab_size);
            } else {
                let cells = crate::cells::get_character_cell_size(ch);
                self.line = self.line.saturating_add(cells).min(self.width);
                self.bounds.maximum = self.bounds.maximum.max(self.line);
                self.word = if ch.is_whitespace() {
                    0
                } else {
                    self.word.saturating_add(cells).min(self.width)
                };
                self.bounds.minimum = self.bounds.minimum.max(self.word);
            }
            if self.saturated() {
                return Err(std::fmt::Error);
            }
        }
        Ok(())
    }
}

/// A physical viewport can contain at most width * height cells and at most
/// height logical lines. Word wrapping may show less. Retain one lookahead
/// character so Text can still choose the same final soft break.
struct ViewportBudget {
    cells: usize,
    lines: usize,
    width: usize,
}

impl ViewportBudget {
    fn new(layout: JsonLayout) -> Self {
        Self {
            cells: layout.width.saturating_mul(layout.height),
            lines: layout.height,
            width: layout.width,
        }
    }

    fn consumed(&mut self, ch: char) -> bool {
        if ch == '\n' {
            self.lines -= 1;
            return self.lines == 0;
        }
        // Text folds a wide glyph into a replacement cell in a one-cell row.
        let width = crate::cells::get_character_cell_size(ch).min(self.width);
        if width > self.cells {
            return true;
        }
        self.cells -= width;
        false
    }

    fn take(&mut self, text: &str) -> Option<usize> {
        text.char_indices()
            .find_map(|(offset, ch)| self.consumed(ch).then_some(offset + ch.len_utf8()))
    }
}

impl Json {
    /// Create a new Json renderable from a `serde_json::Value`.
    #[must_use]
    pub fn new(value: Value) -> Self {
        Self {
            value,
            indent: JsonIndent::default(),
            sort_keys: false,
            ensure_ascii: false,
            highlight: true,
            theme: JsonTheme::default(),
            theme_explicit: false,
        }
    }

    /// Create a new Json renderable from a `serde_json::Value` with explicit options.
    #[must_use]
    pub fn with_options(value: Value, options: JsonOptions) -> Self {
        Self {
            value,
            indent: options.indent,
            sort_keys: options.sort_keys,
            ensure_ascii: options.ensure_ascii,
            highlight: options.highlight,
            theme: JsonTheme::default(),
            theme_explicit: false,
        }
    }

    /// Create a Json renderable from a JSON string.
    ///
    /// # Errors
    ///
    /// Returns an error if the string is not valid JSON.
    #[expect(
        clippy::should_implement_trait,
        reason = "returns Result with custom error, not FromStr pattern"
    )]
    pub fn from_str(s: &str) -> Result<Self, JsonError> {
        Self::from_str_with_options(s, JsonOptions::default())
    }

    /// Create a Json renderable from a JSON string with explicit options.
    ///
    /// # Errors
    ///
    /// Returns an error if the string is not valid JSON.
    pub fn from_str_with_options(s: &str, options: JsonOptions) -> Result<Self, JsonError> {
        let value = parse_json_source(s).map_err(JsonError::Parse)?;
        Ok(Self::with_options(value, options))
    }

    /// Read one complete JSON document. Use a buffered reader for files.
    ///
    /// # Errors
    ///
    /// Returns a parse or input error, including for trailing non-whitespace.
    pub fn from_reader(reader: impl std::io::Read) -> Result<Self, JsonError> {
        Self::from_reader_with_options(reader, JsonOptions::default())
    }

    /// Read one complete JSON document with the supplied formatting options.
    ///
    /// # Errors
    ///
    /// Returns the same errors as [`Self::from_reader`].
    pub fn from_reader_with_options(
        reader: impl std::io::Read,
        options: JsonOptions,
    ) -> Result<Self, JsonError> {
        let raw: Box<RawValue> =
            serde_json::from_reader(JsonDepthReader::new(reader)).map_err(JsonError::Parse)?;
        Self::from_str_with_options(raw.get(), options)
    }

    /// Read successive JSON values from a buffered input, including JSON Lines.
    /// Whitespace and newlines inside a document are allowed. A top-level array
    /// is one document. Each iteration reads just the next value, and the first
    /// syntax or input error terminates the stream.
    ///
    /// ```
    /// use rich_rust::renderables::json::{Json, JsonOptions};
    ///
    /// let mut records = Json::stream(&b"42\n{\"ok\":true}"[..], JsonOptions::default());
    /// assert_eq!(records.next().unwrap()?.to_plain_string(), "42");
    /// assert!(records.next().unwrap().is_ok());
    /// assert!(records.next().is_none());
    /// # Ok::<(), rich_rust::renderables::json::JsonError>(())
    /// ```
    pub fn stream(
        reader: impl std::io::BufRead,
        options: JsonOptions,
    ) -> impl Iterator<Item = Result<Self, JsonError>> {
        serde_json::Deserializer::from_reader(JsonDepthReader::new(reader))
            .into_iter::<SourceValue>()
            .map(move |value| {
                value
                    .map(|value| Self::with_options(value.0, options.clone()))
                    .map_err(JsonError::Parse)
            })
    }

    /// Deliver each element of a single JSON array as a separate document.
    ///
    /// This keeps only one element in memory and calls `emit` before requesting
    /// the next. Nested arrays remain intact. The outer array counts toward the
    /// same nesting limit as in [`Self::from_reader`]. Success requires the
    /// closing bracket followed by whitespace or EOF and returns the number of
    /// elements delivered.
    ///
    /// # Errors
    ///
    /// Stops on the first read, parse or callback failure. A malformed suffix
    /// does not undo earlier callbacks. Callback errors are returned unchanged.
    ///
    /// ```
    /// use rich_rust::renderables::json::{Json, JsonOptions};
    ///
    /// let mut documents = Vec::new();
    /// let count = Json::stream_array(&b"[42, [true, null]]"[..], JsonOptions::default(), |doc| {
    ///     documents.push(doc.compact().to_plain_string());
    ///     Ok(())
    /// })?;
    /// assert_eq!(count, 2);
    /// assert_eq!(documents, ["42", "[true, null]"]);
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn stream_array(
        reader: impl io::BufRead,
        options: JsonOptions,
        emit: impl FnMut(Self) -> io::Result<()>,
    ) -> io::Result<usize> {
        let stopped = Cell::new(false);
        let mut parser = serde_json::Deserializer::from_reader(ArrayInput {
            reader: JsonDepthReader::new(reader),
            stopped: &stopped,
        });
        let mut visitor = ArrayVisitor {
            options,
            emit,
            delivered: 0,
            stopped: &stopped,
            emit_error: None,
        };
        let result = parser.deserialize_seq(&mut visitor);
        if let Some(error) = visitor.emit_error {
            return Err(error);
        }
        result.and_then(|()| parser.end()).map_err(|error| {
            let error = io::Error::from(error);
            io::Error::new(
                error.kind(),
                format!("JSON array (elements read: {}): {error}", visitor.delivered),
            )
        })?;
        Ok(visitor.delivered)
    }

    /// Encode structured Rust data using [`serde_json::to_value`]. When the input
    /// is already a [`RawValue`], pass `raw.get()` to [`Self::from_str`] to apply
    /// the same number and object-key handling as a JSON file.
    ///
    /// # Errors
    ///
    /// Returns an error if the input cannot be represented as a JSON value.
    pub fn from_data<T: Serialize>(data: &T) -> Result<Self, JsonError> {
        let value = serde_json::to_value(data).map_err(JsonError::Serialize)?;
        Ok(Self::new(value))
    }

    /// Set the number of spaces for indentation (pretty mode).
    #[must_use]
    pub fn indent(mut self, spaces: usize) -> Self {
        self.indent = JsonIndent::Spaces(spaces);
        self
    }

    /// Set a custom indentation string (pretty mode).
    #[must_use]
    pub fn indent_str(mut self, unit: impl Into<String>) -> Self {
        self.indent = JsonIndent::String(unit.into());
        self
    }

    /// Render JSON in compact mode (Python `indent=None`).
    #[must_use]
    pub fn compact(mut self) -> Self {
        self.indent = JsonIndent::None;
        self
    }

    /// Set whether to sort object keys alphabetically.
    #[must_use]
    pub fn sort_keys(mut self, sort: bool) -> Self {
        self.sort_keys = sort;
        self
    }

    /// Set whether to escape non-ASCII characters.
    #[must_use]
    pub fn ensure_ascii(mut self, ensure_ascii: bool) -> Self {
        self.ensure_ascii = ensure_ascii;
        self
    }

    /// Set whether to apply syntax highlighting.
    #[must_use]
    pub fn highlight(mut self, highlight: bool) -> Self {
        self.highlight = highlight;
        self
    }

    /// Set a custom theme for syntax highlighting.
    #[must_use]
    pub fn theme(mut self, theme: JsonTheme) -> Self {
        self.theme = theme;
        self.theme_explicit = true;
        self
    }

    /// Get a style, or no style if highlighting is disabled.
    fn style(&self, style: &Style) -> Option<Style> {
        if self.highlight {
            Some(style.clone())
        } else {
            None
        }
    }

    fn is_compact(&self) -> bool {
        matches!(self.indent, JsonIndent::None)
    }

    fn indent_prefix(&self, depth: usize, layout: JsonLayout) -> String {
        match &self.indent {
            JsonIndent::None => String::new(),
            JsonIndent::Spaces(n) => {
                " ".repeat(n.saturating_mul(depth).min(layout.max_indent_spaces))
            }
            JsonIndent::String(unit) => expand_indent(unit, depth, layout),
        }
    }

    /// Visit in formatting order, stopping when the consumer has enough output.
    fn visit_tokens<'a>(&'a self, mut visit: impl FnMut(JsonToken<'a>) -> bool) {
        enum Frame<'a> {
            Value(&'a Value, usize),
            Array(std::slice::Iter<'a, Value>, usize, bool),
            Object(
                Box<dyn Iterator<Item = (&'a String, &'a Value)> + 'a>,
                usize,
                bool,
            ),
            Token(JsonToken<'a>),
        }

        let mut stack = vec![Frame::Value(&self.value, 0)];
        while let Some(frame) = stack.pop() {
            let token = match frame {
                Frame::Token(token) => Some(token),
                Frame::Value(value, depth) => match value {
                    Value::Null => Some(JsonToken::Null),
                    Value::Bool(value) => Some(JsonToken::Bool(*value)),
                    Value::Number(value) => Some(JsonToken::Number(value)),
                    Value::String(value) => Some(JsonToken::String(value)),
                    Value::Array(items) => {
                        if items.is_empty() {
                            Some(JsonToken::Bracket("[]"))
                        } else {
                            stack.push(Frame::Array(items.iter(), depth, true));
                            Some(JsonToken::Bracket("["))
                        }
                    }
                    Value::Object(items) => {
                        if items.is_empty() {
                            Some(JsonToken::Bracket("{}"))
                        } else {
                            let entries: Box<dyn Iterator<Item = _>> = if self.sort_keys {
                                let mut entries: Vec<_> = items.iter().collect();
                                entries.sort_unstable_by_key(|(key, _)| *key);
                                Box::new(entries.into_iter())
                            } else {
                                Box::new(items.iter())
                            };
                            stack.push(Frame::Object(entries, depth, true));
                            Some(JsonToken::Bracket("{"))
                        }
                    }
                },
                Frame::Array(mut items, depth, first) => {
                    if let Some(value) = items.next() {
                        stack.push(Frame::Array(items, depth, false));
                        stack.push(Frame::Value(value, depth + 1));
                        if !self.is_compact() {
                            stack.push(Frame::Token(JsonToken::Indent(depth + 1)));
                            stack.push(Frame::Token(JsonToken::Line));
                        }
                        if !first {
                            stack.push(Frame::Token(JsonToken::Punctuation(
                                if self.is_compact() { ", " } else { "," },
                            )));
                        }
                    } else {
                        stack.push(Frame::Token(JsonToken::Bracket("]")));
                        if !self.is_compact() {
                            stack.push(Frame::Token(JsonToken::Indent(depth)));
                            stack.push(Frame::Token(JsonToken::Line));
                        }
                    }
                    None
                }
                Frame::Object(mut items, depth, first) => {
                    if let Some((key, value)) = items.next() {
                        stack.push(Frame::Object(items, depth, false));
                        stack.push(Frame::Value(value, depth + 1));
                        stack.push(Frame::Token(JsonToken::Punctuation(": ")));
                        stack.push(Frame::Token(JsonToken::Key(key)));
                        if !self.is_compact() {
                            stack.push(Frame::Token(JsonToken::Indent(depth + 1)));
                            stack.push(Frame::Token(JsonToken::Line));
                        }
                        if !first {
                            stack.push(Frame::Token(JsonToken::Punctuation(
                                if self.is_compact() { ", " } else { "," },
                            )));
                        }
                    } else {
                        stack.push(Frame::Token(JsonToken::Bracket("}")));
                        if !self.is_compact() {
                            stack.push(Frame::Token(JsonToken::Indent(depth)));
                            stack.push(Frame::Token(JsonToken::Line));
                        }
                    }
                    None
                }
            };
            if let Some(token) = token
                && !visit(token)
            {
                break;
            }
        }
    }

    fn render_values(&self, layout: JsonLayout, theme: &JsonTheme) -> Vec<Segment<'_>> {
        let mut segments = Vec::new();
        let mut budget = (layout.height != usize::MAX).then(|| ViewportBudget::new(layout));
        self.visit_tokens(|token| {
            let mut segment = match token {
                JsonToken::Null => Segment::new("null", self.style(&theme.null)),
                JsonToken::Bool(true) => Segment::new("true", self.style(&theme.bool_true)),
                JsonToken::Bool(false) => Segment::new("false", self.style(&theme.bool_false)),
                JsonToken::Number(value) => {
                    // JSON number tokens are ASCII. Bound the borrowed slice before
                    // the viewport's final lookahead is converted to an owned segment.
                    let digits = value.as_str();
                    let end = budget.as_ref().map_or(digits.len(), |budget| {
                        digits.len().min(budget.cells.saturating_add(1))
                    });
                    Segment::new(&digits[..end], self.style(&theme.number))
                }
                JsonToken::String(value) | JsonToken::Key(value) => {
                    let style = if matches!(token, JsonToken::Key(_)) {
                        &theme.key
                    } else {
                        &theme.string
                    };
                    let escaped =
                        escape_json_string(value, self.ensure_ascii, layout.width, budget.as_ref());
                    Segment::new(format!("\"{escaped}\""), self.style(style))
                }
                JsonToken::Bracket(text) => Segment::new(text, self.style(&theme.bracket)),
                JsonToken::Punctuation(text) => Segment::new(text, self.style(&theme.punctuation)),
                JsonToken::Line => Segment::line(),
                JsonToken::Indent(depth) => Segment::new(self.indent_prefix(depth, layout), None),
            };
            if let Some(budget) = &mut budget
                && let Some(end) = budget.take(&segment.text)
            {
                segment.text.to_mut().truncate(end);
                segments.push(segment);
                return false;
            }
            segments.push(segment);
            true
        });
        segments
    }

    /// Render the JSON to segments, using the given tab size for indentation expansion.
    ///
    /// All values are preserved, including deeply nested containers. Traversal
    /// uses a heap-allocated stack rather than recursive renderer calls.
    /// A zero tab size leaves indentation tabs unchanged, as in [`crate::text::Text::expand_tabs`].
    #[must_use]
    pub fn render_with_tab_size(&self, tab_size: usize) -> Vec<Segment<'_>> {
        self.render_for_viewport(tab_size, usize::MAX, usize::MAX)
    }

    pub(super) fn render_for_viewport(
        &self,
        tab_size: usize,
        width: usize,
        height: usize,
    ) -> Vec<Segment<'_>> {
        self.render_for_viewport_with_theme(tab_size, width, height, None)
    }

    pub(super) fn render_for_viewport_with_theme(
        &self,
        tab_size: usize,
        width: usize,
        height: usize,
        theme: Option<&JsonTheme>,
    ) -> Vec<Segment<'_>> {
        if width == 0 || height == 0 {
            return Vec::new();
        }
        // A longer run of spaces cannot affect the visible rows. Keep one
        // additional space so folding sees the continuation at the boundary.
        let max_indent_spaces = width.saturating_mul(height).saturating_add(1);
        let theme = theme
            .filter(|_| !self.theme_explicit)
            .unwrap_or(&self.theme);
        self.render_values(
            JsonLayout {
                tab_size,
                width,
                max_indent_spaces,
                height,
            },
            theme,
        )
    }

    /// Render the JSON to segments using the default tab size (8).
    #[must_use]
    pub fn render(&self) -> Vec<Segment<'_>> {
        self.render_with_tab_size(8)
    }

    /// Render to a plain string without ANSI codes.
    #[must_use]
    pub fn to_plain_string(&self) -> String {
        self.render().iter().map(|s| s.text.as_ref()).collect()
    }
}

impl RichMeasure for Json {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        if options.max_width == 0 {
            return Measurement::zero();
        }
        let mut measured = JsonMeasurement {
            bounds: Measurement::zero(),
            line: 0,
            word: 0,
            width: options.max_width,
            tab_size: console.tab_size(),
        };
        self.visit_tokens(|token| {
            let _ = match token {
                JsonToken::Null => measured.write_str("null"),
                JsonToken::Bool(true) => measured.write_str("true"),
                JsonToken::Bool(false) => measured.write_str("false"),
                JsonToken::Number(value) => measured.write_str(value.as_str()),
                JsonToken::String(value) | JsonToken::Key(value) => measured
                    .write_char('"')
                    .and_then(|()| {
                        write_json_escaped(
                            &mut measured,
                            value,
                            self.ensure_ascii,
                            options.max_width,
                        )
                    })
                    .and_then(|()| measured.write_char('"')),
                JsonToken::Bracket(text) | JsonToken::Punctuation(text) => measured.write_str(text),
                JsonToken::Line => measured.write_char('\n'),
                JsonToken::Indent(depth) => {
                    measured.indent(&self.indent, depth);
                    Ok(())
                }
            };
            !measured.saturated()
        });
        measured.bounds
    }
}

/// Escape special characters in a JSON string.
fn escape_json_string(
    s: &str,
    ensure_ascii: bool,
    width: usize,
    budget: Option<&ViewportBudget>,
) -> String {
    // A JSON escape is at least as wide as its source character. A prefix
    // wider than the entire remaining viewport suffices even before escaping.
    let s = if let Some(budget) = budget {
        let mut cells = budget.cells;
        let end = s.char_indices().find_map(|(i, ch)| {
            let width = if ch.is_control() || (ensure_ascii && !ch.is_ascii()) {
                1
            } else {
                crate::cells::get_character_cell_size(ch)
            };
            if width > cells {
                Some(i + ch.len_utf8())
            } else {
                cells -= width;
                None
            }
        });
        &s[..end.unwrap_or(s.len())]
    } else {
        s
    };
    let mut result = String::with_capacity(s.len());
    let _ = write_json_escaped(&mut result, s, ensure_ascii, width);
    result
}

fn write_json_escaped(
    result: &mut impl std::fmt::Write,
    s: &str,
    ensure_ascii: bool,
    width: usize,
) -> std::fmt::Result {
    for c in s.chars() {
        match c {
            '"' => result.write_str("\\\"")?,
            '\\' => result.write_str("\\\\")?,
            '\u{0008}' => result.write_str("\\b")?,
            '\u{000c}' => result.write_str("\\f")?,
            '\n' => result.write_str("\\n")?,
            '\r' => result.write_str("\\r")?,
            '\t' => result.write_str("\\t")?,
            // A double-width glyph cannot fit in a one-cell layout. Its JSON
            // escape preserves the value across several display rows.
            c if (ensure_ascii && !c.is_ascii())
                || (width == 1 && crate::cells::get_character_cell_size(c) > 1) =>
            {
                let code = c as u32;
                if code <= 0xFFFF {
                    write!(result, "\\u{code:04x}")?;
                } else {
                    // Encode as UTF-16 surrogate pair.
                    let n = code - 0x1_0000;
                    let high_bits = u16::try_from((n >> 10) & 0x03FF).unwrap_or_default();
                    let low_bits = u16::try_from(n & 0x03FF).unwrap_or_default();
                    let high = 0xD800u16 | high_bits;
                    let low = 0xDC00u16 | low_bits;
                    write!(result, "\\u{high:04x}\\u{low:04x}")?;
                }
            }
            c if c.is_control() => {
                write!(result, "\\u{:04x}", c as u32)?;
            }
            c => result.write_char(c)?,
        }
    }
    Ok(())
}

fn expand_indent(unit: &str, depth: usize, layout: JsonLayout) -> String {
    if unit.is_empty() || depth == 0 {
        return String::new();
    }
    if layout.height == usize::MAX && (layout.tab_size == 0 || !unit.contains('\t')) {
        return unit.repeat(depth);
    }
    let mut out = String::new();
    let mut budget = ViewportBudget::new(layout);
    let mut column = 0usize;
    for ch in (0..depth).flat_map(|_| unit.chars()) {
        if ch == '\t' && layout.tab_size > 0 {
            let spaces = layout.tab_size - column % layout.tab_size;
            out.extend(std::iter::repeat_n(
                ' ',
                spaces.min(budget.cells.saturating_add(1)),
            ));
            if spaces > budget.cells {
                break;
            }
            budget.cells -= spaces;
            column = column.saturating_add(spaces);
        } else {
            out.push(ch);
            if budget.consumed(ch) {
                break;
            }
            column = if ch == '\n' {
                0
            } else {
                column.saturating_add(crate::cells::get_character_cell_size(ch))
            };
        }
    }
    out
}

// Framing each stream item as raw JSON lets us inspect its source shape. Feeding
// parse errors back to StreamDeserializer also stops it at the first bad record.
struct SourceValue(Value);

impl<'de> Deserialize<'de> for SourceValue {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Box::<RawValue>::deserialize(deserializer)?;
        parse_json_source(raw.get())
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

// serde_json checks for a closing bracket even when a sequence visitor fails.
// Signal EOF on that cleanup path so a failed sink never waits for a producer
// to write another byte to a still-open pipe.
struct ArrayInput<'a, R> {
    reader: R,
    stopped: &'a Cell<bool>,
}

impl<R: Read> Read for ArrayInput<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.stopped.get() {
            return Ok(0);
        }
        self.reader.read(buffer)
    }
}

struct ArrayVisitor<'a, F> {
    options: JsonOptions,
    emit: F,
    delivered: usize,
    stopped: &'a Cell<bool>,
    emit_error: Option<io::Error>,
}

impl<'de, F: FnMut(Json) -> io::Result<()>> Visitor<'de> for &mut ArrayVisitor<'_, F> {
    type Value = ();

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a top-level JSON array")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut array: A) -> Result<(), A::Error> {
        while let Some(SourceValue(value)) = array
            .next_element()
            .inspect_err(|_| self.stopped.set(true))?
        {
            if let Err(error) = (self.emit)(Json::with_options(value, self.options.clone())) {
                self.stopped.set(true);
                self.emit_error = Some(error);
                return Err(serde::de::Error::custom("array consumer stopped"));
            }
            self.delivered = self.delivered.saturating_add(1);
        }
        Ok(())
    }
}

// Match serde_json's default maximum of 127 open containers.
const MAX_JSON_DEPTH: usize = 127;

/// `RawValue` frames a document before deserializing it and skips `serde_json`'s
/// normal depth checks. Reject an over-deep stream as soon as the offending
/// opening delimiter arrives, even when a pipe stays open without sending EOF.
struct JsonDepthReader<R> {
    inner: R,
    depth: usize,
    quoted: bool,
    escaped: bool,
    exceeded: bool,
}

impl<R> JsonDepthReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            depth: 0,
            quoted: false,
            escaped: false,
            exceeded: false,
        }
    }

    fn accept(&mut self, byte: u8) -> bool {
        if self.quoted {
            if self.escaped {
                self.escaped = false;
            } else {
                self.escaped = byte == b'\\';
                self.quoted = byte != b'"';
            }
        } else {
            match byte {
                b'"' => self.quoted = true,
                b'[' | b'{' => {
                    if self.depth == MAX_JSON_DEPTH {
                        return false;
                    }
                    self.depth += 1;
                }
                b']' | b'}' => self.depth = self.depth.saturating_sub(1),
                _ => {}
            }
        }
        true
    }
}

impl<R: Read> Read for JsonDepthReader<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        let depth_error = || io::Error::new(io::ErrorKind::InvalidData, "recursion limit exceeded");
        if self.exceeded {
            return Err(depth_error());
        }
        let count = self.inner.read(buffer)?;
        for (index, &byte) in buffer[..count].iter().enumerate() {
            if !self.accept(byte) {
                self.exceeded = true;
                // Deliver a valid prefix, including any complete earlier records,
                // before the parser encounters the error on its next read.
                return if index == 0 {
                    Err(depth_error())
                } else {
                    Ok(index)
                };
            }
        }
        Ok(count)
    }
}

fn parse_json_source(source: &str) -> serde_json::Result<Value> {
    // With arbitrary_precision and raw_value, Value::deserialize interprets
    // certain first object keys as internal tokens. A JSON Unicode escape can
    // spell any character of such a key. Other documents use the normal parser.
    let possible_marker = source.contains(r#""\u0024"#)
        || (source.contains("\"$")
            && (source.contains("$serde_json::private::") || source.contains("\\u")));
    if !possible_marker {
        return serde_json::from_str(source);
    }
    parse_literal_node(source, MAX_JSON_DEPTH)
}

fn parse_literal_node(source: &str, remaining_depth: usize) -> serde_json::Result<Value> {
    let first = source
        .trim_start_matches([' ', '\t', '\n', '\r'])
        .as_bytes()
        .first();
    if !matches!(first, Some(b'[' | b'{')) {
        return serde_json::from_str(source);
    }
    // serde_json's default parser accepts 127 nested containers. RawValue can
    // frame deeper input, so carry a single depth budget through every child.
    let next = remaining_depth
        .checked_sub(1)
        .ok_or_else(|| serde::de::Error::custom("recursion limit exceeded"))?;
    let mut parser = serde_json::Deserializer::from_str(source);
    let container = parser.deserialize_any(LiteralChildren {
        remaining_depth: next,
    })?;
    parser.end()?;
    Ok(container)
}

struct LiteralChildren {
    remaining_depth: usize,
}

impl<'de> Visitor<'de> for LiteralChildren {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a JSON array or object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
        let mut object = serde_json::Map::new();
        while let Some((key, raw)) = entries.next_entry::<String, &'de RawValue>()? {
            let value = parse_literal_node(raw.get(), self.remaining_depth)
                .map_err(serde::de::Error::custom)?;
            object.insert(key, value);
        }
        Ok(Value::Object(object))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut entries: A) -> Result<Value, A::Error> {
        let mut array = Vec::new();
        while let Some(raw) = entries.next_element::<&'de RawValue>()? {
            let value = parse_literal_node(raw.get(), self.remaining_depth)
                .map_err(serde::de::Error::custom)?;
            array.push(value);
        }
        Ok(Value::Array(array))
    }
}

/// Error type for JSON parsing.
#[derive(Debug)]
pub enum JsonError {
    /// JSON parsing error.
    Parse(serde_json::Error),
    /// JSON serialization error.
    Serialize(serde_json::Error),
}

impl std::fmt::Display for JsonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(e) => write!(f, "JSON parse error: {e}"),
            Self::Serialize(e) => write!(f, "JSON serialize error: {e}"),
        }
    }
}

impl std::error::Error for JsonError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Parse(e) => Some(e),
            Self::Serialize(e) => Some(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_reader_counts_only_unquoted_delimiters_and_delivers_the_valid_prefix() {
        // Escaped quotes, literal backslashes and unmatched brackets in strings
        // remain data even when a read stops in the middle of an escape.
        let quoted = serde_json::to_string(&format!("{}\\\"{{}}\\\\", "[".repeat(200))).unwrap();
        let prefix = format!("[{quoted}]\n{}", "[".repeat(MAX_JSON_DEPTH));
        let bytes = format!("{prefix}{{");
        for chunk in [1, 2, 3, 1024] {
            let mut reader = JsonDepthReader::new(bytes.as_bytes());
            let mut buffer = vec![0; chunk];
            let mut seen = Vec::new();
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => panic!("nesting violation was accepted"),
                    Ok(n) => seen.extend_from_slice(&buffer[..n]),
                    Err(error) => {
                        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
                        break;
                    }
                }
            }
            assert_eq!(seen, prefix.as_bytes());
            assert_eq!(reader.read(&mut []).unwrap(), 0);
            assert!(reader.read(&mut buffer).is_err());
        }
    }

    #[test]
    fn test_json_null() {
        let json = Json::new(Value::Null);
        let segments = json.render();
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "null");
    }

    #[test]
    fn test_json_bool_true() {
        let json = Json::new(Value::Bool(true));
        let segments = json.render();
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "true");
    }

    #[test]
    fn test_json_bool_false() {
        let json = Json::new(Value::Bool(false));
        let segments = json.render();
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "false");
    }

    #[test]
    fn test_json_number_int() {
        let json = Json::new(serde_json::json!(42));
        let segments = json.render();
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "42");
    }

    #[test]
    fn test_json_number_float() {
        let json = Json::new(serde_json::json!(1.23));
        let segments = json.render();
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "1.23");
    }

    #[test]
    fn test_json_string() {
        let json = Json::new(serde_json::json!("hello"));
        let segments = json.render();
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "\"hello\"");
    }

    #[test]
    fn test_json_string_escaped() {
        let json = Json::new(serde_json::json!("line1\nline2"));
        let segments = json.render();
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "\"line1\\nline2\"");
    }

    #[test]
    fn test_json_string_ensure_ascii_surrogate_pair() {
        let json = Json::new(serde_json::json!("😀")).ensure_ascii(true);
        let text = json.to_plain_string();
        assert_eq!(text, "\"\\ud83d\\ude00\"");
    }

    #[test]
    fn test_json_empty_array() {
        let json = Json::new(serde_json::json!([]));
        let segments = json.render();
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "[]");
    }

    #[test]
    fn test_json_simple_array() {
        let json = Json::new(serde_json::json!([1, 2, 3])).indent(2);
        let text = json.to_plain_string();
        assert!(text.contains("[\n"));
        assert!(text.contains("  1"));
        assert!(text.contains("  2"));
        assert!(text.contains("  3"));
        assert!(text.contains(']'));
    }

    #[test]
    fn bounded_viewport_only_tokenizes_a_prefix_of_large_values() {
        let object: serde_json::Map<_, _> = (0..10_000)
            .map(|i| (format!("key-{i}"), Value::from(i)))
            .collect();
        let json = Json::new(Value::Object(object));
        for value in [
            json.clone(),
            json.compact(),
            Json::new(Value::String("文 and \"quoted\" ".repeat(10_000))),
        ] {
            let tokens = value.render_for_viewport(8, 12, 3);
            assert!(tokens.len() < 40);
            assert!(tokens.iter().map(|s| s.text.len()).sum::<usize>() < 100);
        }
    }

    #[test]
    fn bounded_json_matches_full_render_at_every_visible_break() {
        use crate::{Console, renderables::Renderable};
        let console = Console::builder().width(20).build();
        let value = serde_json::json!({"z": ["界a\u{301}   b", "te\nxt", false], "a": 12});
        for json in [
            Json::new(value.clone()),
            Json::new(value.clone()).sort_keys(true).compact(),
            Json::new(value.clone()).indent_str("界\u{301}界界"),
            Json::new(value).indent_str("\t.").ensure_ascii(true),
        ] {
            for width in 1..=12 {
                let options = console.options().update_width(width);
                let rows = |options: &crate::console::ConsoleOptions| {
                    crate::segment::split_lines(
                        Renderable::render(&json, &console, options).into_iter(),
                    )
                };
                let full = rows(&options);
                for height in 1..=full.len() {
                    assert_eq!(
                        rows(&options.update_dimensions(width, height)),
                        full[..height],
                        "JSON viewport {width} x {height}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_json_empty_object() {
        let json = Json::new(serde_json::json!({}));
        let segments = json.render();
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "{}");
    }

    #[test]
    fn test_json_simple_object() {
        let json = Json::new(serde_json::json!({"name": "Alice"})).indent(2);
        let text = json.to_plain_string();
        assert!(text.contains("{\n"));
        assert!(text.contains("\"name\""));
        assert!(text.contains(": \"Alice\""));
        assert!(text.contains('}'));
    }

    #[test]
    fn test_json_compact_object_has_spaces() {
        let json = Json::new(serde_json::json!({"age": 30, "name": "Alice"})).compact();
        let text = json.to_plain_string();
        assert!(text.starts_with('{'));
        assert!(text.ends_with('}'));
        assert!(text.contains("\"age\": 30"));
        assert!(text.contains(", \"name\""));
        assert!(text.contains(": "));
        assert!(text.contains(", "));
        assert!(!text.contains('\n'));
    }

    #[test]
    fn test_json_nested_object() {
        let json = Json::new(serde_json::json!({
            "person": {
                "name": "Alice",
                "age": 30
            }
        }))
        .indent(2);
        let text = json.to_plain_string();
        assert!(text.contains("\"person\""));
        assert!(text.contains("\"name\""));
        assert!(text.contains("\"Alice\""));
        assert!(text.contains("\"age\""));
        assert!(text.contains("30"));
    }

    #[test]
    fn test_json_from_str() {
        let json = Json::from_str(r#"{"key": "value"}"#).unwrap();
        let text = json.to_plain_string();
        assert!(text.contains("\"key\""));
        assert!(text.contains("\"value\""));
    }

    #[test]
    fn test_json_from_str_invalid() {
        let result = Json::from_str("not valid json");
        assert!(result.is_err());
    }

    #[test]
    fn test_json_from_data_round_trip() {
        #[derive(Serialize)]
        struct X {
            a: i32,
        }
        let json = Json::from_data(&X { a: 1 }).unwrap();
        assert!(json.to_plain_string().contains("\"a\""));
    }

    #[test]
    fn test_json_sort_keys() {
        let json = Json::new(serde_json::json!({"z": 1, "a": 2, "m": 3})).sort_keys(true);
        let text = json.to_plain_string();

        // Find positions of keys
        let pos_a = text.find("\"a\"").unwrap();
        let pos_m = text.find("\"m\"").unwrap();
        let pos_z = text.find("\"z\"").unwrap();

        // Keys should appear in sorted order
        assert!(pos_a < pos_m);
        assert!(pos_m < pos_z);
    }

    #[test]
    fn test_json_no_highlight() {
        let json = Json::new(serde_json::json!("test")).highlight(false);
        let segments = json.render();
        // Without highlighting, styles should be None
        assert!(segments.iter().all(|s| s.style.is_none()));
    }

    #[test]
    fn test_json_with_highlight() {
        let json = Json::new(serde_json::json!("test")).highlight(true);
        let segments = json.render();
        // With highlighting, string should have a style
        assert!(segments.iter().any(|s| s.style.is_some()));
    }

    #[test]
    fn test_json_custom_indent() {
        let json = Json::new(serde_json::json!([1])).indent(4);
        let text = json.to_plain_string();
        // Should have 4-space indentation
        assert!(text.contains("    1"));
    }

    #[test]
    fn test_json_mixed_array() {
        let json = Json::new(serde_json::json!([1, "two", true, null]));
        let text = json.to_plain_string();
        assert!(text.contains('1'));
        assert!(text.contains("\"two\""));
        assert!(text.contains("true"));
        assert!(text.contains("null"));
    }

    #[test]
    fn test_json_complex() {
        let json = Json::new(serde_json::json!({
            "users": [
                {"name": "Alice", "active": true},
                {"name": "Bob", "active": false}
            ],
            "count": 2,
            "meta": null
        }))
        .sort_keys(true);

        let text = json.to_plain_string();
        assert!(text.contains("\"users\""));
        assert!(text.contains("\"count\""));
        assert!(text.contains("\"meta\""));
        assert!(text.contains("\"Alice\""));
        assert!(text.contains("\"Bob\""));
        assert!(text.contains("true"));
        assert!(text.contains("false"));
        assert!(text.contains("null"));
        assert!(text.contains('2'));
    }

    #[test]
    fn test_escape_json_string() {
        let escape = |text: &str| escape_json_string(text, false, usize::MAX, None);
        assert_eq!(escape("hello"), "hello");
        assert_eq!(escape("say \"hi\""), "say \\\"hi\\\"");
        assert_eq!(escape("a\\b"), "a\\\\b");
        assert_eq!(escape("line1\nline2"), "line1\\nline2");
        assert_eq!(escape("tab\there"), "tab\\there");
        assert_eq!(escape("\u{0008}"), "\\b");
        assert_eq!(escape("\u{000c}"), "\\f");
    }

    #[test]
    fn test_json_custom_theme() {
        let theme = JsonTheme {
            key: Style::new().color_str("red").unwrap_or_default(),
            string: Style::new().color_str("blue").unwrap_or_default(),
            number: Style::new().color_str("green").unwrap_or_default(),
            bool_true: Style::new().color_str("yellow").unwrap_or_default(),
            bool_false: Style::new().color_str("yellow").unwrap_or_default(),
            null: Style::new().color_str("white").unwrap_or_default(),
            bracket: Style::new().color_str("cyan").unwrap_or_default(),
            punctuation: Style::new().color_str("magenta").unwrap_or_default(),
        };

        let json = Json::new(serde_json::json!({"key": "value"})).theme(theme);
        let segments = json.render();

        // Should have styled segments
        assert!(segments.iter().any(|s| s.style.is_some()));
    }

    #[test]
    fn indentation_tabs_use_cell_stops_and_preserve_zero_tab_size() {
        for (source, expected) in [
            (" \t \t", "        "),
            ("界\t界\t", "界  界  "),
            ("e\u{301}\te\u{301}\t", "e\u{301}   e\u{301}   "),
            (" \t\n界\t", "    \n界  "),
        ] {
            let expand = |tab_size| {
                expand_indent(
                    source,
                    1,
                    JsonLayout {
                        tab_size,
                        width: usize::MAX,
                        height: usize::MAX,
                        max_indent_spaces: usize::MAX,
                    },
                )
            };
            assert_eq!(expand(4), expected);
            assert_eq!(expand(0), source);
        }
        let json = Json::from_str(r#"{"outer":{"inner":1}}"#)
            .unwrap()
            .indent_str(" \t");
        let plain: String = json
            .render_with_tab_size(0)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "{\n \t\"outer\": {\n \t \t\"inner\": 1\n \t}\n}");
    }

    #[test]
    fn deeply_nested_values_retain_styles_and_indentation() {
        let mut value = serde_json::json!({"message": "界😀", "count": 42, "empty": []});
        for _ in 0..32 {
            value = Value::Array(vec![value]);
        }
        let theme = JsonTheme {
            key: Style::new().bold().link("https://example.com/field"),
            string: Style::new().italic().link("https://example.com/value"),
            number: Style::new().underline(),
            ..JsonTheme::default()
        };
        let json = Json::new(value.clone()).theme(theme.clone());
        let segments = json.render();
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, serde_json::to_string_pretty(&value).unwrap());
        for (token, expected) in [
            ("\"message\"", &theme.key),
            ("\"界😀\"", &theme.string),
            ("42", &theme.number),
            ("[]", &theme.bracket),
        ] {
            assert!(
                segments.iter().any(
                    |segment| segment.text == token && segment.style.as_ref() == Some(expected)
                )
            );
        }
        let ascii = json.clone().indent_str("\t").ensure_ascii(true);
        let segments = ascii.render_with_tab_size(3);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(plain.is_ascii());
        assert!(plain.contains("\\u754c\\ud83d\\ude00"));
        assert!(
            plain
                .lines()
                .any(|line| line.starts_with(&" ".repeat(33 * 3))
                    && line.trim_start().starts_with("\"message\""))
        );
        assert_eq!(serde_json::from_str::<Value>(&plain).unwrap(), value);
        let unstyled = json
            .highlight(false)
            .render()
            .into_iter()
            .map(Segment::into_owned)
            .collect::<Vec<_>>();
        assert!(unstyled.iter().all(|segment| segment.style.is_none()));
    }

    #[test]
    fn deeply_nested_rendering_uses_a_bounded_call_stack() {
        // Construct the fixture before constraining the rendering stack.
        let depth = 2048;
        let mut value = Value::Bool(true);
        for level in 0..depth {
            value = if level % 2 == 0 {
                Value::Array(vec![value])
            } else {
                Value::Object(serde_json::Map::from_iter([("k".to_string(), value)]))
            };
        }
        let json = Json::new(value).compact();
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || {
                let plain = json.to_plain_string();
                // Value's destructor is recursive; drain the fixture iteratively.
                let mut remaining = json.value;
                loop {
                    remaining = match remaining {
                        Value::Array(mut items) => items.pop().unwrap(),
                        Value::Object(mut items) => items.remove("k").unwrap(),
                        _ => break,
                    };
                }
                let mut expected = String::new();
                for level in (0..depth).rev() {
                    expected.push_str(if level % 2 == 0 { "[" } else { "{\"k\": " });
                }
                expected.push_str("true");
                for level in 0..depth {
                    expected.push(if level % 2 == 0 { ']' } else { '}' });
                }
                assert_eq!(plain, expected);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
