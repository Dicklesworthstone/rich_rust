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
use std::borrow::{Borrow, Cow};
use std::fmt::Debug;
use std::marker::PhantomData;
use std::ops::Range;
use std::sync::Arc;

use crate::cells::{cell_len, cell_len_uncached, chop_cells, get_character_cell_size};
use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::Renderable;
use crate::segment::{Segment, split_lines};
use crate::style::Style;
use crate::text::{OverflowMethod, Text};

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
pub struct Pretty<'a, T: Debug + ?Sized, Storage: Borrow<T> = &'a T> {
    value: Storage,
    options: PrettyOptions,
    adaptive: bool,
    style: Option<Style>,
    highlight: Option<bool>,
    limits: DebugLimits,
    value_type: PhantomData<fn() -> &'a T>,
}

impl<T: Debug + ?Sized, Storage: Borrow<T>> Debug for Pretty<'_, T, Storage> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Pretty")
            .field("value", &self.value())
            .field("options", &self.options)
            .field("adaptive", &self.adaptive)
            .field("style", &self.style)
            .field("highlight", &self.highlight)
            .field("limits", &self.limits)
            .finish()
    }
}

impl<'a, T: Debug + ?Sized> Pretty<'a, T> {
    /// Create a new [`Pretty`] wrapper.
    #[must_use]
    pub fn new(value: &'a T) -> Self {
        Self::with_value(value)
    }

    /// Keep shared data alive while formatting its current Debug representation.
    ///
    /// This also accepts unsized data such as `Arc<[T]>` or an erased Debug
    /// value. The underlying value's type name and formatting remain unchanged.
    #[must_use]
    pub fn shared(value: Arc<T>) -> Pretty<'a, T, Arc<T>> {
        Pretty::with_value(value)
    }
}

impl<T: Debug + ?Sized, Storage: Borrow<T>> Pretty<'_, T, Storage> {
    fn with_value(value: Storage) -> Self {
        Self {
            value,
            options: PrettyOptions::default(),
            adaptive: true,
            style: None,
            highlight: None,
            limits: DebugLimits::default(),
            value_type: PhantomData,
        }
    }

    fn value(&self) -> &T {
        self.value.borrow()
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

    /// Apply a style over the theme and highlighted tokens in the entire output.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }

    /// Override the console's highlighting setting for this value.
    ///
    /// The console's configured highlighter runs once on the complete formatted
    /// representation before wrapping, retaining token styles across line breaks.
    #[must_use]
    pub fn highlight(mut self, enabled: bool) -> Self {
        self.highlight = Some(enabled);
        self
    }

    /// Limit the number of nested Debug groups shown, counting the root as
    /// depth zero. Nonempty groups at the limit display `...`.
    ///
    /// Limits are opt-in and apply to recognized Rust Debug representations.
    /// Unrecognized custom Debug output is retained unchanged. The value is
    /// still formatted completely: this limits presentation, not the work or
    /// memory used by the value's [`Debug`] implementation.
    #[must_use]
    pub fn max_depth(mut self, depth: usize) -> Self {
        self.limits.depth = Some(depth);
        self
    }

    /// Show at most this many entries per Debug container or named record.
    /// Omitted entries are represented by `... +N`, including at a zero limit.
    ///
    /// Like [`Self::max_depth`], this limits the formatted presentation only.
    #[must_use]
    pub fn max_length(mut self, length: usize) -> Self {
        self.limits.entries = Some(length);
        self
    }

    /// Show at most this many Unicode scalar values per quoted Debug string.
    /// Escape sequences remain intact; omitted scalars are counted in `+N`
    /// after the closing quote. Character literals are never abbreviated.
    ///
    /// Like [`Self::max_depth`], this limits the formatted presentation only.
    #[must_use]
    pub fn max_string(mut self, length: usize) -> Self {
        self.limits.string_scalars = Some(length);
        self
    }

    fn width(&self, options: &ConsoleOptions) -> usize {
        self.options
            .max_width
            .unwrap_or(usize::MAX)
            .min(options.max_width)
    }

    fn format_value(&self) -> String {
        if self.options.compact || self.adaptive {
            format!("{:?}", self.value())
        } else {
            format!("{:#?}", self.value())
        }
    }

    fn logical_lines(&self, repr: &str, width: usize) -> Vec<String> {
        let repr = abbreviate_debug(repr, self.limits);
        if self.adaptive {
            fit_debug_groups(&repr, width)
        } else {
            repr.lines().map(str::to_string).collect()
        }
    }
}

impl<'a, T: Debug + 'a> Pretty<'a, T> {
    /// Own a value for use in Live, table cells, layouts, and other containers.
    ///
    /// No Clone implementation is required. Debug is evaluated at measurement
    /// and rendering time rather than eagerly converted to a String.
    #[must_use]
    pub fn owned(value: T) -> Pretty<'a, T, Box<T>> {
        Pretty::with_value(Box::new(value))
    }
}

impl<T: Debug + ?Sized, Storage: Borrow<T>> Renderable for Pretty<'_, T, Storage> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let width = self.width(options);
        let height = options
            .height
            .map_or(usize::MAX, |h| h.min(options.max_height));
        if width == 0 || height == 0 {
            return Vec::new();
        }

        self.render_repr(&self.format_value(), console, options)
    }
}

impl<T: Debug + ?Sized, Storage: Borrow<T>> Pretty<'_, T, Storage> {
    fn render_repr(
        &self,
        repr: &str,
        console: &Console,
        options: &ConsoleOptions,
    ) -> Vec<Segment<'static>> {
        let width = self.width(options);
        let height = options
            .height
            .map_or(usize::MAX, |height| height.min(options.max_height));
        if width == 0 || height == 0 {
            return Vec::new();
        }

        let mut text = Text::new(self.logical_lines(repr, width).join("\n"));
        text.set_style(console.get_style("pretty"));
        let mut highlight_options = options.clone();
        if let Some(enabled) = self.highlight {
            highlight_options.highlight = Some(enabled);
        }
        console.apply_highlighter_to_text(&highlight_options, &mut text);
        if let Some(style) = &self.style {
            text.stylize(0, text.len(), style.clone());
        }
        let mut segments = Vec::new();
        let lines = text.split_lines().into_iter().flat_map(|line| {
            if self.options.wrap {
                wrap_styled_line_preserving_indent(line, width)
            } else {
                vec![line]
            }
        });
        for (idx, line) in lines.take(height).enumerate() {
            if idx > 0 {
                segments.push(Segment::line());
            }
            segments.extend(line.render("").into_iter().map(Segment::into_owned));
        }
        segments
    }
}

impl<T: Debug + ?Sized, Storage: Borrow<T>> RichMeasure for Pretty<'_, T, Storage> {
    fn rich_measure(&self, _console: &Console, options: &ConsoleOptions) -> Measurement {
        let width = self.width(options);
        if width == 0 {
            return Measurement::zero();
        }
        // Measure the same layout without rendering or invoking a configured
        // highlighter. As with Python Rich, Debug is evaluated once per measure.
        let maximum = self
            .logical_lines(&self.format_value(), width)
            .into_iter()
            .flat_map(|line| {
                if self.options.wrap {
                    wrap_line_preserving_indent(&line, width)
                } else {
                    vec![line]
                }
            })
            .map(|line| cell_len(&line))
            .max()
            .unwrap_or(0)
            .min(width);
        Measurement::exact(maximum)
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
pub struct Inspect<'a, T: Debug + ?Sized, Storage: Borrow<T> = &'a T> {
    value: Storage,
    options: InspectOptions,
    expand_fields: bool,
    limits: DebugLimits,
    value_type: PhantomData<fn() -> &'a T>,
}

impl<T: Debug + ?Sized, Storage: Borrow<T>> Debug for Inspect<'_, T, Storage> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Inspect")
            .field("value", &self.value())
            .field("options", &self.options)
            .field("expand_fields", &self.expand_fields)
            .field("limits", &self.limits)
            .finish()
    }
}

impl<'a, T: Debug + ?Sized> Inspect<'a, T> {
    /// Create a new inspector.
    #[must_use]
    pub fn new(value: &'a T) -> Self {
        Self::with_value(value)
    }

    /// Inspect shared data without adding `Arc` to the displayed type name.
    /// Field extraction and formatting use the current underlying value.
    #[must_use]
    pub fn shared(value: Arc<T>) -> Inspect<'a, T, Arc<T>> {
        Inspect::with_value(value)
    }
}

impl<T: Debug + ?Sized, Storage: Borrow<T>> Inspect<'_, T, Storage> {
    fn with_value(value: Storage) -> Self {
        Self {
            value,
            options: InspectOptions::default(),
            expand_fields: false,
            limits: DebugLimits::default(),
            value_type: PhantomData,
        }
    }

    fn value(&self) -> &T {
        self.value.borrow()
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

    /// Limit nesting within each field value, with that value's root at depth
    /// zero. With field extraction disabled or unavailable, the limit applies
    /// to the complete representation instead. See [`Pretty::max_depth`] for
    /// the supported Debug forms and the scope of presentation limits.
    #[must_use]
    pub fn max_depth(mut self, depth: usize) -> Self {
        self.limits.depth = Some(depth);
        self
    }

    /// Limit entries in each field value's containers, retaining every field
    /// row. Enable [`Self::expand_fields`] to apply this to complete nested
    /// values rather than the default group summaries.
    #[must_use]
    pub fn max_length(mut self, length: usize) -> Self {
        self.limits.entries = Some(length);
        self
    }

    /// Limit quoted strings in field values by Unicode scalar count, using
    /// the same escape-preserving abbreviation as [`Pretty::max_string`].
    #[must_use]
    pub fn max_string(mut self, length: usize) -> Self {
        self.limits.string_scalars = Some(length);
        self
    }
}

impl<'a, T: Debug + 'a> Inspect<'a, T> {
    /// Own a value so its inspection can be stored in a Live display or layout.
    /// The value is formatted lazily and does not need to implement Clone.
    #[must_use]
    pub fn owned(value: T) -> Inspect<'a, T, Box<T>> {
        Inspect::with_value(Box::new(value))
    }
}

impl<T: Debug + ?Sized, Storage: Borrow<T>> Renderable for Inspect<'_, T, Storage> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let width = self
            .options
            .max_width
            .unwrap_or(usize::MAX)
            .min(options.max_width);
        let height = options
            .height
            .map_or(usize::MAX, |height| height.min(options.max_height));
        if width == 0 || height == 0 {
            return Vec::new();
        }
        let mut child_options = options.update_width(width);
        let mut output: Vec<Segment<'static>> = Vec::new();
        let mut remaining = height;

        if self.options.show_type {
            let type_name = any::type_name_of_val(self.value());
            let header = Text::assemble(&[
                ("Type: ", Some(Style::new().bold())),
                (type_name, Some(console.get_style("inspect.class"))),
            ]);
            let mut header_options = child_options.clone();
            header_options.no_wrap = Some(false);
            header_options.overflow = Some(OverflowMethod::Fold);
            let rendered: Vec<_> = Renderable::render(&header, console, &header_options)
                .into_iter()
                .map(Segment::into_owned)
                .collect();
            let header_height = split_lines(rendered.iter().cloned()).len();
            output.extend(rendered);
            remaining = remaining.saturating_sub(header_height);
            if remaining == 0 {
                return output;
            }
            output.push(Segment::line());
        }

        if options.height.is_some() {
            child_options.height = Some(remaining);
            child_options.max_height = remaining;
        }

        let repr = format!("{:?}", self.value());
        if self.options.show_fields
            && let Some(fields) = struct_fields(&repr, self.expand_fields)
        {
            let mut table = Table::new()
                .header_style(console.get_style("table.header"))
                .with_column(Column::new("Field"))
                .with_column(Column::new("Value"));
            for (name, value) in fields {
                let name = Text::styled(name, console.get_style("inspect.attr"));
                let value = match abbreviate_debug(&value, self.limits) {
                    Cow::Borrowed(_) => value,
                    Cow::Owned(abbreviated) => abbreviated,
                };
                let mut value = Text::new(value);
                value.preserve_whitespace = true;
                console.apply_highlighter_to_text(options, &mut value);
                table.add_row_cells([name, value]);
            }
            output.extend(
                Renderable::render(&table, console, &child_options)
                    .into_iter()
                    .map(Segment::into_owned),
            );
            return truncate_inspect_height(output, height);
        }

        let mut pretty = Pretty::new(self.value());
        pretty.limits = self.limits;
        output.extend(pretty.render_repr(&repr, console, &child_options));
        truncate_inspect_height(output, height)
    }
}

fn truncate_inspect_height(
    mut segments: Vec<Segment<'static>>,
    height: usize,
) -> Vec<Segment<'static>> {
    if height == usize::MAX {
        return segments;
    }
    let mut remaining = height;
    for (index, segment) in segments.iter_mut().enumerate() {
        if segment.is_control() {
            continue;
        }
        if let Some((end, _)) = segment.text.match_indices('\n').nth(remaining - 1) {
            if end == 0 {
                segments.truncate(index);
            } else {
                segment.text = segment.text[..end].to_owned().into();
                segments.truncate(index + 1);
            }
            break;
        }
        remaining -= segment.text.bytes().filter(|&byte| byte == b'\n').count();
    }
    segments
}

/// Convenience helper to print an [`Inspect`] view to a [`Console`].
pub fn inspect<T: Debug + ?Sized>(console: &Console, value: &T) {
    let renderable = Inspect::new(value);
    console.print_renderable(&renderable);
}

#[derive(Debug, Clone, Copy, Default)]
struct DebugLimits {
    depth: Option<usize>,
    entries: Option<usize>,
    string_scalars: Option<usize>,
}

struct DebugItem {
    range: Range<usize>,
    value: Range<usize>,
    map_value: Option<Range<usize>>,
}

struct DebugVisit {
    range: Range<usize>,
    depth: usize,
    visible: bool,
}

struct DebugAbbreviation {
    range: Range<usize>,
    replacement: String,
}

/// Validate before abbreviating: balanced delimiters alone are not evidence
/// that arbitrary custom Debug prose is a container. Keep byte ranges into the
/// original representation, so retained data never gets decoded and re-escaped.
/// A flat work list also avoids recursively walking or dropping deep values.
fn abbreviate_debug(repr: &str, limits: DebugLimits) -> Cow<'_, str> {
    if limits.depth.is_none() && limits.entries.is_none() && limits.string_scalars.is_none() {
        return Cow::Borrowed(repr);
    }
    let Some(tokens) = debug_punctuation(repr) else {
        return Cow::Borrowed(repr);
    };
    let mut pending = vec![DebugVisit {
        range: trim_debug_range(repr, 0..repr.len()),
        depth: 0,
        visible: true,
    }];
    let mut edits = Vec::new();
    while let Some(visit) = pending.pop() {
        let value = &repr[visit.range.clone()];
        if value.starts_with(['\'', '"']) {
            let limit = limits.string_scalars.unwrap_or(usize::MAX);
            let Some((length, prefix_end)) = debug_literal_length(value, limit) else {
                return Cow::Borrowed(repr);
            };
            if visit.visible && value.starts_with('"') && length > limit {
                edits.push(DebugAbbreviation {
                    range: visit.range,
                    replacement: format!("{}\"+{}", &value[..prefix_end], length - limit),
                });
            }
            continue;
        }

        let token_index = tokens.partition_point(|token| token.byte < visit.range.start);
        if tokens
            .get(token_index)
            .is_none_or(|token| token.byte >= visit.range.end)
        {
            if !debug_atom(value) {
                return Cow::Borrowed(repr);
            }
            continue;
        }
        let Some(items) = debug_group_items(repr, visit.range, &tokens, token_index) else {
            return Cow::Borrowed(repr);
        };
        let hide_contents = limits.depth.is_some_and(|depth| visit.depth >= depth);
        let kept = limits.entries.unwrap_or(usize::MAX).min(items.len());
        if visit.visible {
            if hide_contents {
                if let (Some(first), Some(last)) = (items.first(), items.last()) {
                    edits.push(DebugAbbreviation {
                        range: first.range.start..last.range.end,
                        replacement: "...".to_owned(),
                    });
                }
            } else if kept < items.len() {
                edits.push(DebugAbbreviation {
                    range: items[kept].range.start..items[items.len() - 1].range.end,
                    replacement: format!("... +{}", items.len() - kept),
                });
            }
        }
        for (index, item) in items.into_iter().enumerate() {
            let visible = visit.visible && !hide_contents && index < kept;
            let depth = visit.depth.saturating_add(1);
            pending.push(DebugVisit {
                range: item.value,
                depth,
                visible,
            });
            if let Some(range) = item.map_value {
                pending.push(DebugVisit {
                    range,
                    depth,
                    visible,
                });
            }
        }
    }
    if edits.is_empty() {
        return Cow::Borrowed(repr);
    }
    edits.sort_unstable_by_key(|edit| edit.range.start);
    let mut output = String::new();
    let mut start = 0;
    for edit in edits {
        output.push_str(&repr[start..edit.range.start]);
        output.push_str(&edit.replacement);
        start = edit.range.end;
    }
    output.push_str(&repr[start..]);
    Cow::Owned(output)
}

fn trim_debug_range(repr: &str, range: Range<usize>) -> Range<usize> {
    let source = &repr[range.clone()];
    let start = range.start + source.len() - source.trim_start().len();
    start..start + source.trim().len()
}

fn debug_atom(value: &str) -> bool {
    (!value.is_empty() && value.split("::").all(debug_identifier))
        || value.parse::<f64>().is_ok()
        || value.strip_prefix("0x").is_some_and(|digits| {
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
}

fn debug_group_items(
    repr: &str,
    range: Range<usize>,
    tokens: &[DebugPunctuation],
    open_index: usize,
) -> Option<Vec<DebugItem>> {
    let open = &tokens[open_index];
    if !matches!(open.ch, '[' | '{' | '(') || tokens[open.close].byte + 1 != range.end {
        return None;
    }
    let prefix = repr[range.start..open.byte].trim();
    let named = !prefix.is_empty();
    if named && (open.ch == '[' || !prefix.split("::").all(debug_identifier)) {
        return None;
    }

    let mut ranges = Vec::new();
    let mut start = open.byte + 1;
    let mut index = open_index + 1;
    while index < open.close {
        let token = &tokens[index];
        if matches!(token.ch, '[' | '{' | '(') {
            index = token.close + 1;
        } else if token.ch == ',' {
            let item = trim_debug_range(repr, start..token.byte);
            if item.is_empty() {
                return None;
            }
            ranges.push(item);
            start = token.byte + 1;
            index += 1;
        } else {
            return None;
        }
    }
    let tail = trim_debug_range(repr, start..tokens[open.close].byte);
    if !tail.is_empty() {
        ranges.push(tail);
    }

    let mut mapping = None;
    let mut items = Vec::with_capacity(ranges.len());
    for range in ranges {
        let separator = debug_item_colon(repr, range.clone(), tokens).ok()?;
        if open.ch == '{' && named {
            let separator = separator?;
            if !debug_identifier(repr[range.start..separator].trim()) {
                return None;
            }
            items.push(DebugItem {
                value: trim_debug_range(repr, separator + 1..range.end),
                range,
                map_value: None,
            });
        } else if open.ch == '{' {
            if mapping.is_some_and(|mapping| mapping != separator.is_some()) {
                return None;
            }
            mapping = Some(separator.is_some());
            let (value, map_value) = separator.map_or_else(
                || (range.clone(), None),
                |separator| {
                    (
                        trim_debug_range(repr, range.start..separator),
                        Some(trim_debug_range(repr, separator + 1..range.end)),
                    )
                },
            );
            items.push(DebugItem {
                range,
                value,
                map_value,
            });
        } else {
            if separator.is_some() {
                return None;
            }
            items.push(DebugItem {
                value: range.clone(),
                range,
                map_value: None,
            });
        }
    }
    Some(items)
}

/// Find one top-level field/map separator, ignoring paths, nested containers,
/// and quoted punctuation. An error means the item is ambiguous.
fn debug_item_colon(
    repr: &str,
    range: Range<usize>,
    tokens: &[DebugPunctuation],
) -> Result<Option<usize>, ()> {
    let mut cursor = range.start;
    let mut token_index = tokens.partition_point(|token| token.byte < cursor);
    let mut quote = None;
    let mut escaped = false;
    let mut colon = None;
    while cursor < range.end {
        let ch = repr[cursor..].chars().next().ok_or(())?;
        if let Some(delimiter) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == delimiter {
                quote = None;
            }
        } else if matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if tokens
            .get(token_index)
            .is_some_and(|token| token.byte == cursor)
        {
            let token = &tokens[token_index];
            if !matches!(token.ch, '[' | '{' | '(') {
                return Err(());
            }
            cursor = tokens[token.close].byte + 1;
            token_index = token.close + 1;
            continue;
        } else if ch == ':'
            && repr.as_bytes().get(cursor.wrapping_sub(1)) != Some(&b':')
            && repr.as_bytes().get(cursor + 1) != Some(&b':')
            && colon.replace(cursor).is_some()
        {
            return Err(());
        }
        cursor += ch.len_utf8();
    }
    Ok(colon)
}

/// Return the decoded scalar count and the byte boundary of the retained
/// prefix, including the opening quote. Validate complete Rust escapes, even
/// in text that will be hidden, instead of guessing at their source lengths.
fn debug_literal_length(value: &str, limit: usize) -> Option<(usize, usize)> {
    let mut chars = value.char_indices();
    let (_, quote) = chars.next()?;
    let mut length = 0;
    let mut prefix_end = 1;
    while let Some((index, ch)) = chars.next() {
        if ch == quote {
            return (index + 1 == value.len() && (quote != '\'' || length == 1))
                .then_some((length, prefix_end));
        }
        let mut end = index + ch.len_utf8();
        if ch == '\\' {
            let (index, escaped) = chars.next()?;
            end = index + escaped.len_utf8();
            match escaped {
                '0' | 'n' | 'r' | 't' | '\\' | '\'' | '"' => {}
                'x' => {
                    let (_, high) = chars.next()?;
                    let (index, low) = chars.next()?;
                    if high.to_digit(16)? * 16 + low.to_digit(16)? > 0x7f {
                        return None;
                    }
                    end = index + low.len_utf8();
                }
                'u' => {
                    if chars.next()?.1 != '{' {
                        return None;
                    }
                    let mut scalar = 0_u32;
                    let mut digits = 0;
                    loop {
                        let (index, digit) = chars.next()?;
                        if digit == '}' {
                            if digits == 0 || char::from_u32(scalar).is_none() {
                                return None;
                            }
                            end = index + 1;
                            break;
                        }
                        digits += 1;
                        if digits > 6 {
                            return None;
                        }
                        scalar = scalar * 16 + digit.to_digit(16)?;
                    }
                }
                _ => return None,
            }
        } else if ch.is_control() {
            return None;
        }
        length += 1;
        if length <= limit {
            prefix_end = end;
        }
    }
    None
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
    wrap_styled_line_preserving_indent(Text::new(line), width)
        .into_iter()
        .map(|line| line.plain().to_owned())
        .collect()
}

fn wrap_styled_line_preserving_indent(line: Text, width: usize) -> Vec<Text> {
    if width == 0 {
        return Vec::new();
    }
    if line.cell_len() <= width {
        return vec![line];
    }
    let plain = line.plain();
    let rest = plain.trim_start_matches(' ');
    let indent = &plain[..plain.len() - rest.len()];
    let rest = line.slice(indent.len(), line.len());
    let (indent, _) = chop_cells(indent, width.saturating_sub(2));
    let available = width - indent.len();
    let indent = line.slice(0, indent.len());
    rest.fold_literal_line(available)
        .into_iter()
        .map(|part| {
            let mut wrapped = indent.clone();
            wrapped.append_text(&part);
            wrapped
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
    fn pretty_wrapping_preserves_significant_spaces() {
        let value = "a     b";
        let pretty = Pretty::new(&value);
        let console = test_console(5);
        assert_eq!(console.export_renderable_text(&pretty), "\"a   \n  b\"");
        assert_eq!(console.measure(&pretty, None), Measurement::exact(5));
        for width in 1..=9 {
            let segments = pretty.render(&console, &console.options().update_width(width));
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain.replace('\n', ""), format!("{value:?}"));
            assert!(
                split_lines(segments.into_iter())
                    .iter()
                    .all(|line| { line.iter().map(Segment::cell_length).sum::<usize>() <= width })
            );
        }
    }

    #[test]
    fn pretty_wrapping_retains_styles_on_spaces_and_bounds_wide_glyphs() {
        let source = "    \"a     界 e\u{301}\"";
        let style = Style::parse("green on blue")
            .unwrap()
            .link("https://example.org/value");
        for width in [3_usize, 5, 8] {
            let lines =
                wrap_styled_line_preserving_indent(Text::styled(source, style.clone()), width);
            let indent = " ".repeat(4.min(width.saturating_sub(2)));
            let plain: String = lines
                .iter()
                .map(|line| line.plain().strip_prefix(&indent).unwrap())
                .collect();
            assert_eq!(plain, source.trim_start_matches(' '));
            for line in lines {
                assert!(line.cell_len() <= width);
                for segment in line.render("") {
                    assert_eq!(segment.style.as_ref(), Some(&style));
                }
            }
        }
        assert_eq!(wrap_line_preserving_indent("界a", 1), [" ", "a"]);
    }

    #[test]
    fn pretty_limits_abbreviate_nested_containers_and_map_keys() {
        use std::collections::BTreeMap;

        let console = test_console(100);
        let value = vec![vec![1, 2, 3], vec![4, 5]];
        assert_eq!(
            console.export_renderable_text(&Pretty::new(&value).max_length(1)),
            "[[1, ... +2], ... +1]"
        );
        assert_eq!(
            console.export_renderable_text(&Pretty::new(&value).max_depth(1)),
            "[[...], [...]]"
        );
        assert_eq!(
            console.export_renderable_text(&Pretty::new(&value).max_depth(0)),
            "[...]"
        );
        assert_eq!(
            console.export_renderable_text(&Pretty::new(&value)),
            "[[1, 2, 3], [4, 5]]"
        );

        let map = BTreeMap::from([((1, 2), vec![10, 11, 12]), ((3, 4), vec![20])]);
        assert_eq!(
            console.export_renderable_text(&Pretty::new(&map).max_length(1)),
            "{(1, ... +1): [10, ... +2], ... +1}"
        );
    }

    #[test]
    fn debug_limits_keep_singleton_tuples_records_and_empty_values_distinct() {
        let limits = DebugLimits {
            entries: Some(0),
            string_scalars: Some(0),
            ..DebugLimits::default()
        };
        for (source, expected) in [
            ("(1,)", "(... +1,)"),
            ("(1, 2)", "(... +2)"),
            ("Some(1)", "Some(... +1)"),
            ("Point { x: 1, y: 2 }", "Point { ... +2 }"),
            ("[1, 2, 3]", "[... +3]"),
            ("[]", "[]"),
            ("{}", "{}"),
            ("()", "()"),
            ("Empty {}", "Empty {}"),
            ("\"\"", "\"\""),
            ("\"界a\"", "\"\"+2"),
        ] {
            assert_eq!(abbreviate_debug(source, limits), expected, "{source}");
        }
        let depth = DebugLimits {
            depth: Some(0),
            ..DebugLimits::default()
        };
        assert_eq!(abbreviate_debug("(1,)", depth), "(...,)");
        assert_eq!(abbreviate_debug("[]", depth), "[]");
        assert_eq!(abbreviate_debug("{1, 2}", depth), "{...}");
    }

    #[test]
    fn debug_string_limits_count_unicode_scalars_and_complete_escapes() {
        for (source, limit, expected) in [
            (r#""界\n\"\\\u{1b}é""#, 3, r#""界\n\""+3"#),
            (r#""\\u{1f600}""#, 2, r#""\\u"+7"#),
            (r#""\x7fab""#, 1, r#""\x7f"+2"#),
            (r#""\u{1f600}ab""#, 1, r#""\u{1f600}"+2"#),
            ("\"e\u{301}界\"", 2, "\"e\u{301}\"+1"),
            (
                r#"["a,b}c", '\'', '"', '\\', '\u{1b}']"#,
                2,
                r#"["a,"+3, '\'', '"', '\\', '\u{1b}']"#,
            ),
        ] {
            let limits = DebugLimits {
                string_scalars: Some(limit),
                ..DebugLimits::default()
            };
            assert_eq!(abbreviate_debug(source, limits), expected, "{source}");
        }
    }

    #[test]
    fn debug_limits_validate_hidden_values_and_preserve_custom_prose() {
        let limits = DebugLimits {
            depth: Some(0),
            entries: Some(1),
            string_scalars: Some(1),
        };
        for source in [
            "custom report [1, 2]",
            "Point { x: 1 } trailing text",
            "[1] + [2]",
            "[1, custom output]",
            "[1,,2]",
            "[1, 1..3]",
            "{a: b: c}",
            "{a: }",
            "Point { x: 1, .. }",
            r#"["valid", "\q"]"#,
            r#"["valid", "\u{d800}"]"#,
            r#"["valid", "\u{110000}"]"#,
            r#"["valid", "\xFF"]"#,
            "unmatched )",
            "NaN",
            "1..3",
        ] {
            assert_eq!(abbreviate_debug(source, limits), source, "{source}");
        }
        assert_eq!(
            abbreviate_debug(r#"{"a,b:c}": [1, 2], "other": 3}"#, limits),
            "{...}"
        );
    }

    #[test]
    fn pretty_limits_share_measurement_and_keep_alternate_debug_formatting() {
        use crate::highlighter::Highlighter;
        use std::cell::Cell;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Counted(Cell<usize>);
        impl Debug for Counted {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.set(self.0.get() + 1);
                formatter.debug_list().entries([1, 2, 3]).finish()
            }
        }
        struct CheckHighlighter(Arc<AtomicUsize>);
        impl Highlighter for CheckHighlighter {
            fn highlight(&self, _console: &Console, text: &mut Text) {
                assert_eq!(text.plain(), "[\n    1,\n    ... +2,\n]");
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let console = Console::builder()
            .width(80)
            .highlighter(CheckHighlighter(calls.clone()))
            .build();
        let value = Counted(Cell::new(0));
        let pretty = Pretty::new(&value).compact(false).max_length(1);
        assert_eq!(console.measure(&pretty, None), Measurement::exact(11));
        assert_eq!(value.0.get(), 1);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            console.export_renderable_text(&pretty),
            "[\n    1,\n    ... +2,\n]"
        );
        assert_eq!(value.0.get(), 2);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            pretty.render(&console, &console.options().update_height(0)),
            Vec::<Segment<'_>>::new()
        );
        assert_eq!(value.0.get(), 2);
    }

    #[test]
    fn pretty_limited_strings_retain_literal_spaces_styles_and_viewport_bounds() {
        use crate::theme::Theme;

        let theme = Theme::from_style_definitions(
            [("repr.str", "green link https://example.org/short")],
            true,
        )
        .unwrap();
        let console = Console::builder().width(80).theme(theme).build();
        let value = "界  secret";
        let pretty = Pretty::new(&value).max_string(3).compact(true);
        assert_eq!(console.measure(&pretty, None), Measurement::exact(8));
        for width in 2..=10 {
            let segments = pretty.render(&console, &console.options().update_width(width));
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain.replace('\n', ""), "\"界  \"+6");
            let linked: String = segments
                .iter()
                .filter(|segment| {
                    segment
                        .style
                        .as_ref()
                        .and_then(|style| style.link.as_deref())
                        == Some("https://example.org/short")
                })
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(linked, "\"界  \"");
            assert!(
                split_lines(segments.into_iter())
                    .iter()
                    .all(|line| { line.iter().map(Segment::cell_length).sum::<usize>() <= width })
            );
        }
    }

    #[test]
    fn inspect_limits_each_value_while_retaining_all_field_rows() {
        #[derive(Debug)]
        #[allow(dead_code)]
        struct Record {
            title: &'static str,
            items: Vec<Vec<u32>>,
            marker: char,
        }
        let value = Record {
            title: "界abcdef",
            items: vec![vec![1, 2, 3], vec![4]],
            marker: '\'',
        };
        let console = test_console(80);
        let inspect = Inspect::new(&value)
            .show_type(false)
            .expand_fields(true)
            .max_depth(1)
            .max_length(1)
            .max_string(3);
        let output = console.export_renderable_text(&inspect);
        for expected in [
            "title",
            "items",
            "marker",
            "\"界ab\"+4",
            "[[...], ... +1]",
            "'\\''",
        ] {
            assert!(output.contains(expected), "missing {expected}: {output}");
        }
        let fallback = Inspect::new(&value)
            .show_type(false)
            .show_fields(false)
            .max_depth(0);
        assert_eq!(console.export_renderable_text(&fallback), "Record { ... }");
    }

    #[test]
    fn debug_limits_validate_deep_values_without_recursive_walks() {
        let repr = format!("{}\"value\"{}", "[".repeat(4096), "]".repeat(4096));
        let worker = std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(move || {
                abbreviate_debug(
                    &repr,
                    DebugLimits {
                        depth: Some(2),
                        ..DebugLimits::default()
                    },
                )
                .into_owned()
            })
            .unwrap();
        assert_eq!(worker.join().unwrap(), "[[[...]]]");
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
    // Rendering context and measurement
    // =========================================================================

    #[test]
    fn pretty_preserves_themed_string_tokens_across_unicode_wrapping() {
        use crate::style::Attributes;
        use crate::theme::Theme;

        let theme =
            Theme::from_style_definitions([("pretty", "on blue"), ("repr.str", "green")], true)
                .unwrap();
        let console = Console::builder().width(8).theme(theme).build();
        let value = "界abcdefghijk";
        let pretty = Pretty::new(&value).style(Style::new().underline());
        let check = |color: &str| {
            let segments = pretty.render(&console, &console.options());
            assert!(segments.iter().any(|segment| segment.text == "\n"));
            let lines = split_lines(segments.iter().cloned());
            assert!(
                lines
                    .iter()
                    .all(|line| { line.iter().map(Segment::cell_length).sum::<usize>() <= 8 })
            );
            for segment in segments
                .iter()
                .filter(|segment| !segment.text.trim().is_empty())
            {
                let style = segment.style.as_ref().unwrap();
                assert_eq!(style.color, console.get_style(color).color);
                assert_eq!(style.bgcolor, console.get_style("pretty").bgcolor);
                assert!(style.attributes.contains(Attributes::UNDERLINE));
            }
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain.replace('\n', ""), format!("{value:?}"));
        };
        check("green");
        {
            let _guard = console.use_theme(
                Theme::from_style_definitions([("repr.str", "red")], false).unwrap(),
                true,
            );
            check("red");
        }
        check("green");
        let plain = Pretty::new(&value).highlight(false);
        assert!(
            plain
                .render(&console, &console.options())
                .iter()
                .all(|segment| segment
                    .style
                    .as_ref()
                    .is_none_or(|style| style.color.is_none()))
        );
    }

    #[test]
    fn pretty_invokes_configured_highlighter_once_and_measurement_never_does() {
        use crate::highlighter::Highlighter;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct LinkedHighlighter(Arc<AtomicUsize>);
        impl Highlighter for LinkedHighlighter {
            fn highlight(&self, _console: &Console, text: &mut Text) {
                self.0.fetch_add(1, Ordering::SeqCst);
                text.stylize(
                    0,
                    text.len(),
                    Style::new().link("https://example.org/value"),
                );
            }
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let console = Console::builder()
            .width(6)
            .highlight(false)
            .highlighter(LinkedHighlighter(calls.clone()))
            .build();
        let value = "long-value";
        let pretty = Pretty::new(&value).highlight(true);
        let measurement = console.measure(&pretty, None);
        assert_eq!(measurement, Measurement::exact(6));
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        let segments = pretty.render(&console, &console.options());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        for segment in segments
            .iter()
            .filter(|segment| !segment.text.trim().is_empty())
        {
            assert_eq!(
                segment
                    .style
                    .as_ref()
                    .and_then(|style| style.link.as_deref()),
                Some("https://example.org/value")
            );
        }
        let disabled = Pretty::new(&value);
        disabled.render(&console, &console.options());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn pretty_measurement_matches_reference_widths_and_fits_borrowed_panels() {
        use crate::renderables::Panel;

        // Independently measured with Python Rich 13.9.4's Pretty([[1, 2], [3, 4]])
        // and Console.measure at the same three available widths.
        let console = test_console(80);
        let value = [[1, 2], [3, 4]];
        let pretty = Pretty::new(&value);
        for (width, expected) in [(80, 16), (12, 11), (8, 8)] {
            assert_eq!(
                pretty.rich_measure(&console, &console.options().update_width(width)),
                Measurement::exact(expected)
            );
        }
        let panel = Panel::new(Vec::new())
            .expand(false)
            .with_measurable(&pretty);
        let segments = Renderable::render(&panel, &console, &console.options());
        let lines = split_lines(segments.into_iter());
        assert!(
            lines
                .iter()
                .filter(|line| !line.is_empty())
                .all(|line| { line.iter().map(Segment::cell_length).sum::<usize>() == 20 })
        );
        let options = console.options().update_width(10);
        let segments = Renderable::render(&panel, &console, &options);
        assert!(
            split_lines(segments.into_iter())
                .iter()
                .all(|line| { line.iter().map(Segment::cell_length).sum::<usize>() <= 10 })
        );
    }

    #[test]
    fn pretty_measurement_formats_once_and_skips_empty_width() {
        use std::cell::Cell;

        struct Counted(Cell<usize>);
        impl Debug for Counted {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.set(self.0.get() + 1);
                formatter.write_str("[1, 2]")
            }
        }
        let value = Counted(Cell::new(0));
        let console = test_console(80);
        let pretty = Pretty::new(&value);
        assert_eq!(
            pretty.rich_measure(&console, &console.options().update_width(0)),
            Measurement::zero()
        );
        assert_eq!(value.0.get(), 0);
        assert_eq!(console.measure(&pretty, None), Measurement::exact(6));
        assert_eq!(value.0.get(), 1);
    }

    // =========================================================================
    #[test]
    fn inspect_wraps_type_header_and_bounds_the_combined_viewport() {
        let value = Simple {
            field1: "visible-data".to_owned(),
            field2: 42,
        };
        let console = test_console(12);
        let inspect = Inspect::new(&value)
            .max_width(usize::MAX)
            .show_fields(false);
        let options = console.options();
        let segments = inspect.render(&console, &options);
        let lines = split_lines(segments.iter().cloned());
        assert!(
            lines
                .iter()
                .all(|line| { line.iter().map(Segment::cell_length).sum::<usize>() <= 12 })
        );
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        let compact: String = plain.chars().filter(|ch| !ch.is_whitespace()).collect();
        assert!(compact.contains(any::type_name_of_val(&value)));
        assert!(compact.contains("visible-data"));

        let mut bounded = options.update_height(100);
        bounded.max_height = 3;
        let segments = inspect.render(&console, &bounded);
        assert_eq!(split_lines(segments.into_iter()).len(), 3);

        let mut scrolling = options;
        scrolling.max_height = 1;
        let segments = inspect.render(&console, &scrolling);
        assert!(split_lines(segments.into_iter()).len() > 3);
    }

    #[test]
    fn inspect_skips_debug_when_no_body_fits_and_clips_field_tables() {
        use std::cell::Cell;

        struct Counted(Cell<usize>);
        impl Debug for Counted {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.set(self.0.get() + 1);
                formatter.write_str("unused")
            }
        }
        let value = Counted(Cell::new(0));
        let console = test_console(8);
        let inspect = Inspect::new(&value);
        let options = console.options();
        assert_eq!(
            inspect.render(&console, &options.update_width(0)),
            Vec::<Segment<'_>>::new()
        );
        assert_eq!(
            inspect.render(&console, &options.update_height(0)),
            Vec::<Segment<'_>>::new()
        );
        let header_only = inspect.render(&console, &options.update_height(1));
        assert_eq!(split_lines(header_only.into_iter()).len(), 1);
        assert_eq!(value.0.get(), 0);

        let body = Inspect::new(&value).show_type(false);
        let rendered: String = body
            .render(&console, &options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(rendered, "unused");
        assert_eq!(value.0.get(), 1);

        let value = Simple {
            field1: "text".to_owned(),
            field2: 7,
        };
        let inspect = Inspect::new(&value).show_type(false);
        let bounded = options.update_dimensions(8, 3);
        let segments = inspect.render(&console, &bounded);
        let lines = split_lines(segments.into_iter());
        assert_eq!(lines.len(), 3);
        assert!(
            lines
                .iter()
                .all(|line| { line.iter().map(Segment::cell_length).sum::<usize>() <= 8 })
        );
    }

    #[test]
    fn inspect_field_values_use_the_active_console_theme_and_highlighter() {
        use crate::theme::Theme;

        let theme = Theme::from_style_definitions(
            [
                ("inspect.class", "cyan"),
                ("inspect.attr", "red"),
                ("table.header", "yellow"),
                ("repr.str", "green"),
                ("repr.number", "magenta"),
            ],
            true,
        )
        .unwrap();
        let console = Console::builder().width(70).theme(theme).build();
        let value = Simple {
            field1: "styled".to_owned(),
            field2: 42,
        };
        let inspect = Inspect::new(&value);
        let segments = inspect.render(&console, &console.options());
        for (needle, theme_name) in [
            ("::Simple", "inspect.class"),
            ("field1", "inspect.attr"),
            ("Field", "table.header"),
            ("styled", "repr.str"),
            ("42", "repr.number"),
        ] {
            let segment = segments
                .iter()
                .find(|segment| segment.text.contains(needle))
                .unwrap();
            assert_eq!(
                segment.style.as_ref().and_then(|style| style.color.clone()),
                console.get_style(theme_name).color,
                "missing themed style for {needle}"
            );
        }
    }

    #[test]
    fn inspect_preserves_linked_literal_spaces_in_allocated_field_cells() {
        use crate::theme::Theme;

        let theme = Theme::from_style_definitions(
            [("repr.str", "green link https://example.org/field")],
            true,
        )
        .unwrap();
        let console = Console::builder().width(80).theme(theme).build();
        let value = Simple {
            field1: "   界a       b  界   ".to_owned(),
            field2: 17,
        };
        let inspect = Inspect::new(&value).show_type(false).expand_fields(true);
        for width in 14..=44 {
            let segments = inspect.render(&console, &console.options().update_width(width));
            let literal: String = segments
                .iter()
                .filter(|segment| {
                    segment
                        .style
                        .as_ref()
                        .and_then(|style| style.link.as_deref())
                        == Some("https://example.org/field")
                })
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(literal, format!("{:?}", value.field1), "width {width}");
            assert!(
                split_lines(segments.into_iter())
                    .iter()
                    .all(|line| { line.iter().map(Segment::cell_length).sum::<usize>() <= width })
            );
        }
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
