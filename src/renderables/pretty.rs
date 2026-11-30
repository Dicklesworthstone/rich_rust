//! Pretty printing / inspection helpers.
//!
//! This is a Rust-idiomatic implementation inspired by Python Rich's `rich.pretty`
//! and `rich.inspect` modules.
//!
//! ## Differences vs Python Rich
//!
//! Rust doesn't support general-purpose runtime reflection of struct fields and
//! attributes (like Python). As a result:
//! - `Pretty` renders values via their `Debug` representation.
//! - `Inspect` can show the Rust type name and a pretty representation; it may
//!   also extract *simple* top-level `Debug` struct fields when available, but
//!   this depends on the `Debug` implementation.

use std::any;
use std::fmt::Debug;

use crate::cells::{cell_len, cell_len_uncached, chop_cells, get_character_cell_size};
use crate::console::{Console, ConsoleOptions};
use crate::renderables::Renderable;
use crate::segment::Segment;
use crate::style::Style;
use crate::text::Text;

use super::table::{Column, Table};

/// Configuration for [`Pretty`].
#[derive(Debug, Clone)]
pub struct PrettyOptions {
    /// Override the width used for wrapping (defaults to `ConsoleOptions.max_width`).
    pub max_width: Option<usize>,
    /// If true, use compact `Debug` (`{:?}`) instead of pretty `Debug` (`{:#?}`).
    pub compact: bool,
    /// If true, wrap long lines to `max_width`.
    pub wrap: bool,
}

impl Default for PrettyOptions {
    fn default() -> Self {
        Self {
            max_width: None,
            compact: false,
            wrap: true,
        }
    }
}

/// Render a Rust value using a stable, width-aware `Debug` representation.
///
/// This "pretty printer" is intended for terminal UIs and is based on `Debug`
/// output (no general-purpose runtime reflection).
#[derive(Debug)]
pub struct Pretty<'a, T: Debug + ?Sized> {
    value: &'a T,
    options: PrettyOptions,
    adaptive: bool,
    style: Option<Style>,
}

impl<'a, T: Debug + ?Sized> Pretty<'a, T> {
    /// Create a new [`Pretty`] wrapper.
    #[must_use]
    pub fn new(value: &'a T) -> Self {
        Self {
            value,
            options: PrettyOptions::default(),
            adaptive: true,
            style: None,
        }
    }

    /// Override the wrapping width.
    #[must_use]
    pub fn max_width(mut self, width: usize) -> Self {
        self.options.max_width = Some(width);
        self
    }

    /// Select compact (`true`) or fully expanded (`false`) Debug output.
    /// By default, standard Debug groups are collapsed when they fit.
    #[must_use]
    pub fn compact(mut self, compact: bool) -> Self {
        self.options.compact = compact;
        self.adaptive = false;
        self
    }

    /// Enable/disable wrapping.
    #[must_use]
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.options.wrap = wrap;
        self
    }

    /// Apply a style to the entire pretty output.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }
}

impl<T: Debug + ?Sized> Renderable for Pretty<'_, T> {
    fn render<'a>(&'a self, _console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let width = self
            .options
            .max_width
            .unwrap_or(usize::MAX)
            .min(options.max_width);
        let height = options
            .height
            .map_or(usize::MAX, |h| h.min(options.max_height));
        if width == 0 || height == 0 {
            return Vec::new();
        }

        let repr = if self.options.compact || self.adaptive {
            format!("{:?}", self.value)
        } else {
            format!("{:#?}", self.value)
        };

        self.render_repr(&repr, width, height)
    }
}

impl<T: Debug + ?Sized> Pretty<'_, T> {
    fn render_repr(&self, repr: &str, width: usize, height: usize) -> Vec<Segment<'static>> {
        let logical_lines = if self.adaptive {
            fit_debug_groups(repr, width)
        } else {
            repr.lines().map(str::to_string).collect()
        };
        let mut segments = Vec::new();
        let lines = logical_lines.into_iter().flat_map(|line| {
            if self.options.wrap {
                wrap_line_preserving_indent(&line, width)
            } else {
                vec![line]
            }
        });
        for (idx, line) in lines.take(height).enumerate() {
            if idx > 0 {
                segments.push(Segment::line());
            }
            segments.push(Segment::new(line, self.style.clone()));
        }
        segments
    }
}

/// Configuration for [`Inspect`].
#[derive(Debug, Clone)]
pub struct InspectOptions {
    /// Override the width used for rendering (defaults to `ConsoleOptions.max_width`).
    pub max_width: Option<usize>,
    /// Show the Rust type name.
    pub show_type: bool,
    /// Attempt to extract simple top-level fields from `Debug` output.
    pub show_fields: bool,
}

impl Default for InspectOptions {
    fn default() -> Self {
        Self {
            max_width: None,
            show_type: true,
            show_fields: true,
        }
    }
}

/// Inspect a Rust value: show its type and a readable representation.
///
/// This is inspired by Python Rich's `inspect`, but is limited by Rust's lack
/// of runtime reflection. Field extraction follows a documented heuristic over
/// the value's `Debug` output; types with custom `Debug` impls may not expose
/// field structure.
#[derive(Debug)]
pub struct Inspect<'a, T: Debug + ?Sized> {
    value: &'a T,
    options: InspectOptions,
    expand_fields: bool,
}

impl<'a, T: Debug + ?Sized> Inspect<'a, T> {
    /// Create a new inspector.
    #[must_use]
    pub fn new(value: &'a T) -> Self {
        Self {
            value,
            options: InspectOptions::default(),
            expand_fields: false,
        }
    }

    /// Override the rendering width.
    #[must_use]
    pub fn max_width(mut self, width: usize) -> Self {
        self.options.max_width = Some(width);
        self
    }

    /// Show/hide the type line.
    #[must_use]
    pub fn show_type(mut self, show: bool) -> Self {
        self.options.show_type = show;
        self
    }

    /// Enable/disable field extraction.
    #[must_use]
    pub fn show_fields(mut self, show: bool) -> Self {
        self.options.show_fields = show;
        self
    }

    /// Show complete nested Debug values in field rows. The default view
    /// summarizes nonempty nested groups, for example `[...]` for a vector.
    #[must_use]
    pub fn expand_fields(mut self, expand: bool) -> Self {
        self.expand_fields = expand;
        self
    }
}

impl<T: Debug + ?Sized> Renderable for Inspect<'_, T> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let options = options.update_width(self.options.max_width.unwrap_or(options.max_width));
        let width = options.max_width;
        let height = options
            .height
            .map_or(usize::MAX, |h| h.min(options.max_height));
        if width == 0 || height == 0 {
            return Vec::new();
        }

        let mut output: Vec<Segment<'static>> = Vec::new();
        let mut remaining = height;

        if self.options.show_type {
            let type_name = any::type_name_of_val(self.value);
            let header =
                Text::assemble(&[("Type: ", Some(Style::new().bold())), (type_name, None)]);
            for line in header.wrap(width) {
                output.extend(line.render("").into_iter().map(Segment::into_owned));
                remaining -= 1;
                if remaining == 0 {
                    return output;
                }
                output.push(Segment::line());
            }
        }

        let repr = format!("{:?}", self.value);
        if self.options.show_fields {
            if let Some(fields) = struct_fields(&repr, self.expand_fields) {
                let mut table = Table::new()
                    .with_column(Column::new("Field").style(Style::new().bold()))
                    .with_column(Column::new("Value"));
                for (name, value) in fields {
                    table.add_row_cells([name, value]);
                }
                let segments = Renderable::render(&table, console, &options);
                for segment in segments {
                    if segment.text == "\n" {
                        remaining -= 1;
                        if remaining == 0 {
                            break;
                        }
                    }
                    output.push(segment.into_owned());
                }
                return output;
            }
        }

        output.extend(Pretty::new(self.value).render_repr(&repr, width, remaining));
        output
    }
}

/// Convenience helper to print an [`Inspect`] view to a [`Console`].
pub fn inspect<T: Debug + ?Sized>(console: &Console, value: &T) {
    let renderable = Inspect::new(value);
    console.print_renderable(&renderable);
}

// Standard Debug builders emit balanced groups, comma separators, and quoted
// literals. Index the structural punctuation once so fitting a nested value
// takes constant time and never invokes a user-defined formatter again.
struct DebugPunctuation {
    byte: usize,
    cell: usize,
    ch: char,
    close: usize,
}

fn debug_punctuation(repr: &str) -> Option<Vec<DebugPunctuation>> {
    let mut punctuation: Vec<DebugPunctuation> = Vec::new();
    let mut stack = Vec::new();
    let mut quote = None;
    let mut escaped = false;
    let mut cell = 0;
    for (byte, ch) in repr.char_indices() {
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == delimiter {
                quote = None;
            }
        } else if matches!(ch, '"' | '\'') {
            quote = Some(ch);
        } else {
            match ch {
                '[' | '(' | '{' => stack.push((ch, punctuation.len())),
                ']' | ')' | '}' => {
                    let (opener, index) = stack.pop()?;
                    if !matches!((opener, ch), ('[', ']') | ('(', ')') | ('{', '}')) {
                        return None;
                    }
                    punctuation[index].close = punctuation.len();
                }
                ',' if !stack.is_empty() => {}
                _ => {
                    cell += get_character_cell_size(ch);
                    continue;
                }
            }
            punctuation.push(DebugPunctuation {
                byte,
                cell,
                ch,
                close: 0,
            });
        }
        cell += get_character_cell_size(ch);
    }
    (stack.is_empty() && quote.is_none()).then_some(punctuation)
}

fn fit_debug_groups(repr: &str, width: usize) -> Vec<String> {
    if repr.contains(['\n', '\r', '\t']) || cell_len_uncached(repr) <= width {
        return repr.lines().map(str::to_owned).collect();
    }
    let Some(tokens) = debug_punctuation(repr) else {
        return vec![repr.to_owned()];
    };
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut depth = 0_usize;
    let mut start = 0;
    let mut index = 0;
    let indent = |depth: usize| " ".repeat(depth.saturating_mul(4).min(width.saturating_sub(2)));
    while let Some(token) = tokens.get(index) {
        line.push_str(&repr[start..token.byte]);
        start = token.byte + 1;
        match token.ch {
            '[' | '{' | '(' => {
                let end = &tokens[token.close];
                let flat_width = end.cell - token.cell + 1;
                // Include the trailing separator when this group is an element.
                if flat_width == 2
                    || cell_len_uncached(&line)
                        .saturating_add(flat_width)
                        .saturating_add(usize::from(depth > 0))
                        <= width
                {
                    line.push_str(&repr[token.byte..=end.byte]);
                    start = end.byte + 1;
                    index = token.close;
                } else {
                    line.push(token.ch);
                    lines.push(line);
                    depth += 1;
                    line = indent(depth);
                    start += repr[start..].len() - repr[start..].trim_start_matches(' ').len();
                }
            }
            ',' => {
                line.push(',');
                start += repr[start..].len() - repr[start..].trim_start_matches(' ').len();
                if !repr[start..].starts_with([']', ')', '}']) {
                    lines.push(line);
                    line = indent(depth);
                }
            }
            closer => {
                line.truncate(line.trim_end_matches(' ').len());
                if !line.ends_with(',') && !line.ends_with("..") {
                    line.push(',');
                }
                lines.push(line);
                depth -= 1;
                line = indent(depth);
                line.push(closer);
            }
        }
        index += 1;
    }
    line.push_str(&repr[start..]);
    lines.push(line);
    lines
}

fn wrap_line_preserving_indent(line: &str, width: usize) -> Vec<String> {
    if cell_len(line) <= width {
        return vec![line.to_owned()];
    }
    let rest = line.trim_start_matches(' ');
    let indent = &line[..line.len() - rest.len()];
    let (indent, _) = chop_cells(indent, width.saturating_sub(2));
    let available = width - indent.len();
    let wrapped = Text::new(rest).wrap(available);
    wrapped
        .into_iter()
        .map(|t| {
            if t.cell_len() > available {
                format!(
                    "{indent}{}",
                    crate::cells::set_cell_size(t.plain(), available)
                )
            } else {
                format!("{indent}{}", t.plain())
            }
        })
        .collect()
}

// Debug builders have no reflection API. Only treat a complete named record
// with identifier fields as a field table. Any ambiguity keeps the full repr.
fn debug_identifier(value: &str) -> bool {
    let mut chars = value.strip_prefix("r#").unwrap_or(value).chars();
    chars
        .next()
        .is_some_and(|ch| ch == '_' || ch.is_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_alphanumeric())
}

fn struct_fields(repr: &str, expand: bool) -> Option<Vec<(String, String)>> {
    let tokens = debug_punctuation(repr)?;
    let record = tokens.first()?;
    if record.ch != '{'
        || record.close + 1 != tokens.len()
        || !repr[..record.byte].trim().split("::").all(debug_identifier)
        || !repr[tokens[record.close].byte + 1..].trim().is_empty()
    {
        return None;
    }
    let mut fields = Vec::new();
    let mut start = record.byte + 1;
    let mut index = 1;
    let mut group = None;
    while index <= record.close {
        let token = &tokens[index];
        if matches!(token.ch, '[' | '(' | '{') {
            group.get_or_insert((token, &tokens[token.close]));
            index = token.close + 1;
            continue;
        }
        let field = repr[start..token.byte].trim();
        if field.is_empty() && index == record.close {
            break;
        }
        let (name, value) = field.split_once(':')?;
        let name = name.trim();
        let value = value.trim();
        if !debug_identifier(name) || value.is_empty() {
            return None;
        }
        let mut displayed = value.to_owned();
        if let Some((open, close)) = group.take() {
            // Collapse a single complete group only. Punctuation inside
            // quoted keys or strings was excluded by the token scan.
            if !expand
                && repr[close.byte + 1..token.byte].trim().is_empty()
                && !repr[open.byte + 1..close.byte].trim().is_empty()
            {
                let (_, prefix) = repr[start..open.byte].split_once(':')?;
                displayed = format!("{}{}...{}", prefix.trim_start(), open.ch, close.ch);
            }
        }
        fields.push((name.to_owned(), displayed));
        start = token.byte + 1;
        index += 1;
    }
    (!fields.is_empty()).then_some(fields)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::Console;
    use std::collections::HashMap;

    #[derive(Debug)]
    #[allow(dead_code)]
    struct Inner {
        name: String,
        values: Vec<i32>,
    }

    #[derive(Debug)]
    #[allow(dead_code)]
    struct Outer {
        id: u32,
        inner: Inner,
    }

    #[derive(Debug)]
    #[allow(dead_code)]
    struct Simple {
        field1: String,
        field2: i32,
    }

    fn test_console(width: usize) -> Console {
        Console::builder()
            .no_color()
            .force_terminal(false)
            .emoji(false)
            .markup(false)
            .highlight(false)
            .width(width)
            .build()
    }

    // =========================================================================
    // PrettyOptions Tests
    // =========================================================================

    #[test]
    fn test_pretty_options_default() {
        let options = PrettyOptions::default();
        assert!(options.max_width.is_none());
        assert!(!options.compact);
        assert!(options.wrap);
    }

    #[test]
    fn test_pretty_options_custom() {
        let options = PrettyOptions {
            max_width: Some(50),
            compact: true,
            wrap: false,
        };
        assert_eq!(options.max_width, Some(50));
        assert!(options.compact);
        assert!(!options.wrap);
    }

    // =========================================================================
    // InspectOptions Tests
    // =========================================================================

    #[test]
    fn test_inspect_options_default() {
        let options = InspectOptions::default();
        assert!(options.max_width.is_none());
        assert!(options.show_type);
        assert!(options.show_fields);
    }

    #[test]
    fn test_inspect_options_custom() {
        let options = InspectOptions {
            max_width: Some(100),
            show_type: false,
            show_fields: false,
        };
        assert_eq!(options.max_width, Some(100));
        assert!(!options.show_type);
        assert!(!options.show_fields);
    }

    // =========================================================================
    // Pretty Creation Tests
    // =========================================================================

    #[test]
    fn test_pretty_new() {
        let value = 42i32;
        let pretty = Pretty::new(&value);
        assert!(!pretty.options.compact);
        assert!(pretty.options.wrap);
        assert!(pretty.style.is_none());
    }

    #[test]
    fn test_pretty_builder_chain() {
        let value = "test";
        let pretty = Pretty::new(&value)
            .max_width(40)
            .compact(true)
            .wrap(false)
            .style(Style::new().bold());

        assert_eq!(pretty.options.max_width, Some(40));
        assert!(pretty.options.compact);
        assert!(!pretty.options.wrap);
        assert!(pretty.style.is_some());
    }

    // =========================================================================
    // Inspect Creation Tests
    // =========================================================================

    #[test]
    fn test_inspect_new() {
        let value = 42i32;
        let inspect = Inspect::new(&value);
        assert!(inspect.options.show_type);
        assert!(inspect.options.show_fields);
    }

    #[test]
    fn test_inspect_builder_chain() {
        let value = "test";
        let inspect = Inspect::new(&value)
            .max_width(80)
            .show_type(false)
            .show_fields(false);

        assert_eq!(inspect.options.max_width, Some(80));
        assert!(!inspect.options.show_type);
        assert!(!inspect.options.show_fields);
    }

    // =========================================================================
    // Pretty Rendering Tests
    // =========================================================================

    #[test]
    fn test_pretty_render_primitive() {
        let value = 42i32;
        let console = test_console(80);
        let pretty = Pretty::new(&value);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("42"));
    }

    #[test]
    fn test_pretty_render_string() {
        let value = "Hello, World!";
        let console = test_console(80);
        let pretty = Pretty::new(&value);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Hello"));
    }

    #[test]
    fn test_pretty_render_struct() {
        let value = Simple {
            field1: "test".to_string(),
            field2: 123,
        };
        let console = test_console(80);
        let pretty = Pretty::new(&value);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Simple"));
        assert!(text.contains("field1"));
        assert!(text.contains("field2"));
        assert!(text.contains("test"));
        assert!(text.contains("123"));
    }

    #[test]
    fn test_pretty_render_vec() {
        let value = vec![1, 2, 3, 4, 5];
        let console = test_console(80);
        let pretty = Pretty::new(&value);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains('1'));
        assert!(text.contains('5'));
    }

    #[test]
    fn test_pretty_render_compact() {
        let value = Simple {
            field1: "test".to_string(),
            field2: 123,
        };
        let console = test_console(80);
        let pretty = Pretty::new(&value).compact(true);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        // Compact format should be single line
        assert!(!text.contains('\n') || text.lines().count() == 1);
    }

    #[test]
    fn test_pretty_render_no_wrap() {
        let value = "a".repeat(100);
        let console = test_console(20);
        let pretty = Pretty::new(&value).wrap(false);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        // Without wrapping, line should exceed 20 chars
        let longest_line = text.lines().map(str::len).max().unwrap_or(0);
        assert!(longest_line > 20);
    }

    #[test]
    fn test_pretty_render_with_style() {
        let value = 42i32;
        let console = test_console(80);
        let style = Style::new().bold();
        let pretty = Pretty::new(&value).style(style.clone());
        let options = console.options();
        let segments = pretty.render(&console, &options);

        // At least one segment should have the style
        assert!(segments.iter().any(|s| s.style.as_ref() == Some(&style)));
    }

    // =========================================================================
    // Inspect Rendering Tests
    // =========================================================================

    #[test]
    fn test_inspect_render_with_type() {
        let value = 42i32;
        let console = test_console(80);
        let inspect = Inspect::new(&value).show_type(true).show_fields(false);
        let options = console.options();
        let segments = inspect.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Type:"));
        assert!(text.contains("i32"));
    }

    #[test]
    fn test_inspect_render_without_type() {
        let value = 42i32;
        let console = test_console(80);
        let inspect = Inspect::new(&value).show_type(false);
        let options = console.options();
        let segments = inspect.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(!text.contains("Type:"));
    }

    #[test]
    fn test_inspect_render_struct_fields() {
        let value = Simple {
            field1: "hello".to_string(),
            field2: 42,
        };
        let console = test_console(80);
        let inspect = Inspect::new(&value).show_fields(true);
        let options = console.options();
        let segments = inspect.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        // Should contain field names
        assert!(text.contains("field1") || text.contains("Simple"));
    }

    #[test]
    fn inspect_can_expand_complete_nested_field_values() {
        let value = Outer {
            id: 9,
            inner: Inner {
                name: "a, b: closing }".into(),
                values: vec![21, 34],
            },
        };
        let console = test_console(110);
        let summary = console.export_renderable_text(&Inspect::new(&value).show_type(false));
        assert!(summary.contains("Inner {...}"));
        let full = Inspect::new(&value).show_type(false).expand_fields(true);
        let displayed = console.export_renderable_text(&full);
        assert!(displayed.contains(r#"Inner { name: "a, b: closing }", values: [21, 34] }"#));
        let options = console.options().update_dimensions(30, 3);
        let lines: String = full
            .render(&console, &options)
            .iter()
            .map(|s| s.text.as_ref())
            .collect();
        assert_eq!(lines.lines().count(), 3);
        assert!(lines.lines().all(|line| cell_len(line) <= 30));
    }

    #[test]
    fn inspection_preserves_maps_and_custom_debug_on_field_detection_failure() {
        use std::collections::BTreeMap;
        let console = test_console(80);
        let map = BTreeMap::from([("key: ]", vec![1, 2])]);
        assert_eq!(
            console.export_renderable_text(&Inspect::new(&map).show_type(false)),
            format!("{map:?}")
        );

        for ambiguous in [
            "A { ok: 1, unnamed }",
            "{\"key\": 1}",
            "A { a: 1 } suffix",
            "A { a: [oops }",
        ] {
            assert!(struct_fields(ambiguous, false).is_none());
        }
        let repr = "Message { detail: Some((1, 2)), empty: [], r#type: ',' }";
        assert_eq!(
            struct_fields(repr, false).unwrap(),
            [
                ("detail".into(), "Some(...)".into()),
                ("empty".into(), "[]".into()),
                ("r#type".into(), "','".into())
            ]
        );
        assert_eq!(struct_fields(repr, true).unwrap()[0].1, "Some((1, 2))");
    }

    #[test]
    fn test_inspect_render_without_fields() {
        let value = Simple {
            field1: "hello".to_string(),
            field2: 42,
        };
        let console = test_console(80);
        let inspect = Inspect::new(&value).show_type(false).show_fields(false);
        let options = console.options();
        let segments = inspect.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        // Should fall back to Pretty output
        assert!(text.contains("Simple"));
    }

    // =========================================================================
    // Adaptive Debug layout and wrapping
    // =========================================================================

    #[test]
    fn test_wrap_debug_short_lines() {
        let text = "Short line\nAnother short";
        let wrapped = fit_debug_groups(text, 80);
        assert_eq!(wrapped.len(), 2);
        assert_eq!(wrapped[0], "Short line");
        assert_eq!(wrapped[1], "Another short");
    }

    #[test]
    fn test_wrap_debug_with_indent() {
        let text = "    indented line";
        let wrapped = wrap_line_preserving_indent(text, 80);
        assert_eq!(wrapped.len(), 1);
        assert!(wrapped[0].starts_with("    "));
    }

    #[test]
    fn test_wrap_line_preserving_indent_empty() {
        let wrapped = wrap_line_preserving_indent("", 80);
        assert_eq!(wrapped.len(), 1);
        assert_eq!(wrapped[0], "");
    }

    #[test]
    fn test_wrap_line_preserving_indent_only_whitespace() {
        let wrapped = wrap_line_preserving_indent("    ", 80);
        assert_eq!(wrapped.len(), 1);
    }

    #[test]
    fn test_wrap_line_width_too_small() {
        let wrapped = wrap_line_preserving_indent("    some text", 2);
        assert!(wrapped.iter().all(|line| cell_len(line) <= 2));
        assert!(wrapped.concat().contains("some"));
    }

    #[test]
    fn adaptive_layout_refits_nested_groups_to_allocated_width() {
        let console = test_console(80);
        let value = [[1, 2], [3, 4]];
        let pretty = Pretty::new(&value).max_width(120);
        let render = |options: &ConsoleOptions| -> String {
            pretty
                .render(&console, options)
                .iter()
                .map(|s| s.text.as_ref())
                .collect()
        };
        let options = console.options();
        assert_eq!(render(&options), "[[1, 2], [3, 4]]");
        assert_eq!(
            render(&options.update_width(12)),
            "[\n    [1, 2],\n    [3, 4],\n]"
        );
        assert_eq!(render(&options.update_dimensions(12, 2)), "[\n    [1, 2],");
        assert_eq!(render(&options.update_width(0)), "");
        assert_eq!(render(&options.update_height(0)), "");
        assert_eq!(render(&options), "[[1, 2], [3, 4]]");
    }

    #[test]
    fn adaptive_layout_treats_quoted_delimiters_as_data() {
        let items = ["literal ] ) {", "x\\\"],", "界"];
        let repr = format!("{items:?}");
        assert_eq!(
            fit_debug_groups(&repr, 17),
            [
                "[",
                r#"    "literal ] ) {","#,
                r#"    "x\\\"],","#,
                r#"    "界","#,
                "]"
            ]
        );
        assert_eq!(
            fit_debug_groups("[']', '\\'', ',']", 10),
            ["[", "    ']',", "    '\\'',", "    ',',", "]"]
        );
        assert_eq!(fit_debug_groups("[broken)", 4), ["[broken)"]);
        assert_eq!(
            fit_debug_groups("custom\n  lines", 4),
            ["custom", "  lines"]
        );
    }

    #[test]
    fn explicit_compact_and_alternate_debug_still_use_the_requested_formatter() {
        use std::cell::Cell;
        struct Counted(Cell<usize>);
        impl Debug for Counted {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.set(self.0.get() + 1);
                if f.alternate() {
                    f.write_str("alternate")
                } else {
                    f.write_str("[111, 222]")
                }
            }
        }
        let value = Counted(Cell::new(0));
        let console = test_console(8);
        let default = console.export_renderable_text(&Pretty::new(&value));
        assert_eq!(default, "[\n    111,\n    222,\n]");
        assert_eq!(value.0.get(), 1);
        let console = test_console(40);
        assert_eq!(
            console.export_renderable_text(&Pretty::new(&value).compact(false)),
            "alternate"
        );
        assert_eq!(
            console.export_renderable_text(&Pretty::new(&value).compact(true)),
            "[111, 222]"
        );
    }

    // =========================================================================
    // extract_simple_struct_fields Tests
    // =========================================================================

    #[test]
    fn test_extract_simple_struct_fields_valid() {
        let repr = "MyStruct {\n    field1: \"value\",\n    field2: 42,\n}";
        let fields = struct_fields(repr, false);
        assert!(fields.is_some());
        let fields = fields.unwrap();
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].0, "field1");
        assert_eq!(fields[0].1, "\"value\"");
        assert_eq!(fields[1].0, "field2");
        assert_eq!(fields[1].1, "42");
    }

    #[test]
    fn test_extract_simple_struct_fields_no_brace() {
        let repr = "NotAStruct";
        let fields = struct_fields(repr, false);
        assert!(fields.is_none());
    }

    #[test]
    fn test_extract_simple_struct_fields_empty() {
        let repr = "EmptyStruct {\n}";
        let fields = struct_fields(repr, false);
        assert!(fields.is_none()); // No fields extracted
    }

    #[test]
    fn test_extract_simple_struct_fields_nested() {
        // Nested structs have deeper indentation
        let repr = "Outer {\n    inner: Inner {\n        field: 1,\n    },\n}";
        let fields = struct_fields(repr, false);
        // Should only extract top-level fields
        assert!(fields.is_some());
        let fields = fields.unwrap();
        // "inner" should be extracted with the collapsed value
        let inner_field = fields.iter().find(|(name, _)| name == "inner");
        assert!(inner_field.is_some(), "should have 'inner' field");
        let (_, value) = inner_field.unwrap();
        assert_eq!(value, "Inner {...}", "nested struct should be collapsed");
    }

    #[test]
    fn test_extract_simple_struct_fields_array_of_structs() {
        // Bug bd-1bt2: nested struct fields were being extracted as top-level
        let repr = r#"DemoState {
    name: "test",
    services: [
        Service {
            name: "api",
            health: Ok,
            latency: 12,
        },
        Service {
            name: "worker",
            health: Warn,
            latency: 45,
        },
    ],
    count: 2,
}"#;
        let fields = struct_fields(repr, false);
        assert!(fields.is_some());
        let fields = fields.unwrap();

        // Should extract only top-level fields
        let names: Vec<&str> = fields.iter().map(|(n, _)| n.as_str()).collect();
        assert!(names.contains(&"name"), "Should have 'name' field");
        assert!(names.contains(&"services"), "Should have 'services' field");
        assert!(names.contains(&"count"), "Should have 'count' field");

        // Should NOT have nested field names at top level
        assert!(
            !names.contains(&"health"),
            "Should NOT have nested 'health' at top level"
        );
        assert!(
            !names.contains(&"latency"),
            "Should NOT have nested 'latency' at top level"
        );

        // services value should be collapsed
        let services = fields.iter().find(|(n, _)| n == "services").unwrap();
        assert_eq!(
            services.1, "[...]",
            "Nested array should be collapsed to [...]"
        );
    }

    #[test]
    fn test_extract_simple_struct_fields_no_colon() {
        let repr = "TupleStruct {\n    element1\n}";
        let fields = struct_fields(repr, false);
        assert!(fields.is_none()); // No colon means no key-value
    }

    // =========================================================================
    // inspect helper function Tests
    // =========================================================================

    #[test]
    fn test_inspect_helper_function() {
        let console = test_console(80);
        let value = 42i32;
        // Should not panic
        inspect(&console, &value);
    }

    // =========================================================================
    // Edge Cases
    // =========================================================================

    #[test]
    fn test_pretty_render_nested_struct() {
        let value = Outer {
            id: 1,
            inner: Inner {
                name: "nested".to_string(),
                values: vec![1, 2, 3],
            },
        };
        let console = test_console(80);
        let pretty = Pretty::new(&value);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Outer"));
        assert!(text.contains("Inner"));
        assert!(text.contains("nested"));
    }

    #[test]
    fn test_pretty_render_hashmap() {
        let mut map = HashMap::new();
        map.insert("key1", 1);
        map.insert("key2", 2);

        let console = test_console(80);
        let pretty = Pretty::new(&map);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("key1") || text.contains("key2"));
    }

    #[test]
    fn test_pretty_render_option_some() {
        let value: Option<i32> = Some(42);
        let console = test_console(80);
        let pretty = Pretty::new(&value);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Some"));
        assert!(text.contains("42"));
    }

    #[test]
    fn test_pretty_render_option_none() {
        let value: Option<i32> = None;
        let console = test_console(80);
        let pretty = Pretty::new(&value);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("None"));
    }

    #[test]
    fn test_pretty_render_result_ok() {
        let value: Result<i32, &str> = Ok(42);
        let console = test_console(80);
        let pretty = Pretty::new(&value);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Ok"));
    }

    #[test]
    fn test_pretty_render_result_err() {
        let value: Result<i32, &str> = Err("error");
        let console = test_console(80);
        let pretty = Pretty::new(&value);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Err"));
        assert!(text.contains("error"));
    }

    #[test]
    fn test_pretty_narrow_width() {
        let value = Simple {
            field1: "a-very-long-string-value".to_string(),
            field2: 12345,
        };
        let console = test_console(15);
        let pretty = Pretty::new(&value).wrap(true);
        let options = console.options();
        let segments = pretty.render(&console, &options);

        // Should produce multiple lines due to wrapping
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.lines().count() > 1);
    }

    // =========================================================================
    // Snapshot Tests (kept from original)
    // =========================================================================

    #[test]
    fn pretty_wraps_to_width_and_is_stable() {
        let value = Outer {
            id: 42,
            inner: Inner {
                name: "a-very-long-name-to-wrap".to_string(),
                values: vec![1, 2, 3, 4, 5],
            },
        };
        let console = test_console(22);
        let pretty = Pretty::new(&value);
        let plain = console.export_renderable_text(&pretty);
        insta::assert_snapshot!(plain);
    }

    #[test]
    fn inspect_shows_type_and_fields_when_available() {
        let value = Inner {
            name: "Zed".to_string(),
            values: vec![1, 2, 3],
        };
        let console = test_console(60);
        let inspect = Inspect::new(&value);
        let plain = console.export_renderable_text(&inspect);
        insta::assert_snapshot!(plain);
    }
}
