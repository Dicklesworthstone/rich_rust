//! Rich text with styled spans.
//!
//! This module provides the `Text` type for representing styled text with
//! overlapping style spans. It's the primary way to build complex styled
//! output that gets rendered to segments.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ops::{Add, AddAssign, Range};
use std::sync::Arc;

use crate::ansi::AnsiDecoder;
use crate::cells::cell_len;
use crate::console::{Console, ConsoleOptions};
use crate::renderables::Renderable;
use crate::segment::Segment;
use crate::style::Style;

/// Text justification method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JustifyMethod {
    /// Use console default justification.
    #[default]
    Default,
    /// Left-align text.
    Left,
    /// Center text.
    Center,
    /// Right-align text.
    Right,
    /// Justify to fill width (add spaces between words).
    Full,
}

/// Overflow handling method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OverflowMethod {
    /// Fold onto next line (default).
    #[default]
    Fold,
    /// Wrap at word boundaries and crop words that exceed the line width.
    Crop,
    /// Wrap at word boundaries and show "..." when a word must be truncated.
    Ellipsis,
    /// No overflow handling.
    Ignore,
}

/// Options for splitting styled text at a literal separator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SplitOptions {
    /// Include each matched separator at the end of the preceding piece.
    pub include_separator: bool,
    /// Keep the final empty piece when the source ends with a separator.
    pub allow_blank: bool,
}

/// A span of styled text.
///
/// Spans use character indices (not byte indices) to define regions
/// of styled text within a `Text` object. Spans can overlap, with
/// later spans taking precedence during rendering.
///
/// Construct spans with [`Self::new`] or [`Self::named`]. Named spans retain
/// their definition until rendering; their public `style` is the concrete
/// fallback used without a console. Use a separate concrete span to overlay
/// attributes on a named style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// Start character index (inclusive).
    pub start: usize,
    /// End character index (exclusive).
    pub end: usize,
    /// Concrete style, or the standalone fallback for a named style.
    pub style: Style,
    deferred: Option<Arc<DeferredStyle>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DeferredStyle {
    definition: String,
    overlay: Style,
}

impl Span {
    /// Create a new span.
    #[must_use]
    pub fn new(start: usize, end: usize, style: Style) -> Self {
        Self {
            start: start.min(end),
            end: end.max(start),
            style,
            deferred: None,
        }
    }

    /// Create a span whose style definition is resolved by the rendering console.
    ///
    /// Without a console, the built-in parser supplies its concrete fallback.
    /// Names absent from both the parser and the active theme have an empty style.
    #[must_use]
    pub fn named(start: usize, end: usize, definition: impl Into<String>) -> Self {
        let definition = Style::normalize(&definition.into());
        let fallback = Style::parse(&definition).unwrap_or_else(|_| Style::new());
        Self::with_deferred_style(start, end, definition, fallback, Style::null())
    }

    pub(crate) fn with_deferred_style(
        start: usize,
        end: usize,
        definition: String,
        fallback: Style,
        overlay: Style,
    ) -> Self {
        Self {
            start: start.min(end),
            end: end.max(start),
            style: fallback,
            deferred: Some(Arc::new(DeferredStyle {
                definition,
                overlay,
            })),
        }
    }

    /// Get the deferred definition, if this is a named span.
    #[must_use]
    pub fn style_definition(&self) -> Option<&str> {
        self.deferred
            .as_ref()
            .map(|style| style.definition.as_str())
    }

    pub(crate) fn style_overlay(&self) -> Option<&Style> {
        self.deferred.as_ref().map(|style| &style.overlay)
    }

    /// Resolve this span against the console's current theme.
    ///
    /// A missing name does not reuse an earlier console's fallback. Explicit
    /// `link=` markup overlays apply after resolving the named definition.
    #[must_use]
    pub fn resolved_style(&self, console: &Console) -> Style {
        self.deferred.as_ref().map_or_else(
            || self.style.clone(),
            |style| {
                let resolved = if style.definition.is_empty() {
                    Style::null()
                } else {
                    console.get_style(&style.definition)
                };
                resolved.combine(&style.overlay)
            },
        )
    }

    /// Copy the span to a new range, preserving its deferred definition.
    #[must_use]
    pub fn with_range(&self, start: usize, end: usize) -> Self {
        Self {
            start: start.min(end),
            end: end.max(start),
            style: self.style.clone(),
            deferred: self.deferred.clone(),
        }
    }

    /// Check if this span is empty (zero length).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.start >= self.end
    }

    /// Get the length of this span in characters.
    #[must_use]
    pub fn len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    /// Right-adjust span by offset, clamped to max.
    #[must_use]
    pub fn move_right(&self, offset: usize, max: usize) -> Self {
        self.with_range(
            self.start.saturating_add(offset).min(max),
            self.end.saturating_add(offset).min(max),
        )
    }

    /// Split span at a relative offset.
    ///
    /// Returns (left, right) spans where left ends at `self.start + offset`
    /// and right starts there.
    #[must_use]
    pub fn split(&self, offset: usize) -> (Self, Self) {
        let split_point = self.start.saturating_add(offset).min(self.end);
        (
            self.with_range(self.start, split_point),
            self.with_range(split_point, self.end),
        )
    }

    /// Adjust span to be relative to a new start position.
    #[must_use]
    pub fn adjust(&self, offset: usize) -> Self {
        self.with_range(
            self.start.saturating_sub(offset),
            self.end.saturating_sub(offset),
        )
    }
}

/// Rich text with styled spans.
///
/// `Text` represents styled text where different regions can have different
/// styles. Styles are applied via `Span` objects which can overlap - when
/// they do, later spans take precedence.
#[derive(Debug, Clone, Default)]
pub struct Text {
    /// Plain text content.
    plain: String,
    /// Style spans (character indices).
    spans: Vec<Span>,
    /// Cached character length.
    length: usize,
    /// Base style for entire text.
    style: Style,
    /// Text justification method.
    pub justify: JustifyMethod,
    /// Overflow handling method.
    pub overflow: OverflowMethod,
    /// Disable wrapping.
    pub no_wrap: bool,
    /// Keep whitespace at the start of soft-wrapped continuation lines.
    /// Enable this for literals where spaces at a break carry meaning.
    pub preserve_whitespace: bool,
    /// String to append after text (default "\n").
    pub end: String,
    /// Tab expansion size (default 8).
    pub tab_size: usize,
}

/// Expand tabs on demand while retaining the original character coordinates.
/// A tab's remaining spaces may be discarded together after a word-wrap break.
struct RenderCharacters<'a> {
    remaining: &'a str,
    source_index: usize,
    tab_size: usize,
    column: usize,
    tab_remaining: usize,
    tab_index: usize,
}

impl<'a> RenderCharacters<'a> {
    fn new(text: &'a Text) -> Self {
        Self {
            remaining: &text.plain,
            source_index: 0,
            tab_size: text.tab_size,
            column: 0,
            tab_remaining: 0,
            tab_index: 0,
        }
    }

    fn peek(&self) -> Option<char> {
        if self.tab_remaining > 0 {
            Some(' ')
        } else {
            self.remaining.chars().next().map(|ch| {
                if ch == '\t' && self.tab_size > 0 {
                    ' '
                } else {
                    ch
                }
            })
        }
    }

    fn next(&mut self) -> Option<(char, usize)> {
        if self.tab_remaining > 0 {
            self.tab_remaining -= 1;
            return Some((' ', self.tab_index));
        }
        let ch = self.remaining.chars().next()?;
        self.remaining = &self.remaining[ch.len_utf8()..];
        let index = self.source_index;
        self.source_index += 1;
        if ch == '\t' && self.tab_size > 0 {
            let spaces = self.tab_size - self.column % self.tab_size;
            // Only the offset since the previous stop matters. Even discarded
            // tabs may span usize::MAX cells, so don't accumulate their width.
            self.column = 0;
            self.tab_remaining = spaces - 1;
            self.tab_index = index;
            Some((' ', index))
        } else {
            self.column = if ch == '\n' {
                0
            } else {
                self.column
                    .saturating_add(crate::cells::get_character_cell_size(ch))
            };
            Some((ch, index))
        }
    }

    fn skip_break_whitespace(&mut self) {
        self.tab_remaining = 0;
        while self
            .peek()
            .is_some_and(|ch| ch != '\n' && ch.is_whitespace())
        {
            self.next();
            self.tab_remaining = 0;
        }
    }

    /// Skip a cropped line without expanding its hidden tabs. Returns whether
    /// a newline introduced another logical line, including a trailing blank.
    fn skip_line(&mut self) -> bool {
        self.tab_remaining = 0;
        let Some(end) = self.remaining.find('\n') else {
            self.remaining = "";
            return false;
        };
        self.source_index += self.remaining[..=end].chars().count();
        self.remaining = &self.remaining[end + 1..];
        self.column = 0;
        true
    }

    /// A tab is a single run even when its stop is far beyond the viewport.
    fn next_run(&mut self) -> Option<(char, usize, usize)> {
        let (ch, index) = self.next()?;
        let count = 1 + std::mem::take(&mut self.tab_remaining);
        Some((ch, index, count))
    }
}

/// One whole word and its surrounding whitespace, retaining only the prefix
/// needed for cropping. Width accounting still includes discarded characters.
struct RenderWord {
    characters: Vec<(char, usize)>,
    width: usize,
    significant_width: usize,
    has_word: bool,
}

impl RenderWord {
    fn next(characters: &mut RenderCharacters<'_>, width: usize) -> Option<Self> {
        characters.peek().filter(|&ch| ch != '\n')?;
        let mut word = Self {
            characters: Vec::new(),
            width: 0,
            significant_width: 0,
            has_word: false,
        };
        let mut trailing_space = false;
        while let Some(ch) = characters.peek().filter(|&ch| ch != '\n') {
            if trailing_space && !ch.is_whitespace() {
                break;
            }
            let (ch, source, count) = characters.next_run().expect("peeked character");
            let size = crate::cells::get_character_cell_size(ch);
            let keep = if word.width > width {
                0
            } else {
                (width - word.width)
                    .checked_div(size)
                    .map_or(count, |fitting| count.min(fitting.saturating_add(1)))
            };
            word.characters
                .extend(std::iter::repeat_n((ch, source), keep));
            word.width = word.width.saturating_add(size.saturating_mul(count));
            if ch.is_whitespace() {
                trailing_space = word.has_word;
            } else {
                word.has_word = true;
                word.significant_width = word.width;
            }
        }
        Some(word)
    }
}

/// Produce rows on demand, including for scrolling output. Buffered characters
/// belong to the current visual row; source coordinates survive tabs and folds.
struct RenderLines<'a> {
    characters: RenderCharacters<'a>,
    pending: Vec<(char, usize)>,
    width: usize,
    fold: bool,
    wrap_words: bool,
    pending_word: Option<RenderWord>,
    crop_trailing_space: bool,
    preserve_whitespace: bool,
    ignore_width: bool,
    skip_line: bool,
    finished: bool,
}

impl<'a> RenderLines<'a> {
    fn new(text: &'a Text, width: usize, overflow: OverflowMethod, no_wrap: bool) -> Self {
        Self {
            characters: RenderCharacters::new(text),
            pending: Vec::new(),
            width,
            fold: !no_wrap && overflow == OverflowMethod::Fold,
            wrap_words: !no_wrap
                && matches!(overflow, OverflowMethod::Crop | OverflowMethod::Ellipsis),
            pending_word: None,
            crop_trailing_space: false,
            preserve_whitespace: text.preserve_whitespace,
            ignore_width: overflow == OverflowMethod::Ignore,
            skip_line: false,
            finished: false,
        }
    }

    fn finish_paragraph(&mut self) {
        if self.characters.peek() == Some('\n') {
            self.characters.next();
        } else {
            self.finished = true;
        }
    }

    fn take_row(&mut self, end: usize) -> (Vec<(char, usize)>, bool) {
        let row = self.pending.drain(..end).collect();
        let final_line =
            self.pending.is_empty() && matches!(self.characters.peek(), None | Some('\n'));
        if final_line {
            self.finish_paragraph();
        }
        (row, final_line)
    }

    fn next_words(&mut self) -> (Vec<(char, usize)>, bool) {
        let mut used = 0usize;
        let mut significant_width = 0usize;
        let mut has_word = false;
        loop {
            let Some(word) = self
                .pending_word
                .take()
                .or_else(|| RenderWord::next(&mut self.characters, self.width))
            else {
                self.crop_trailing_space = significant_width <= self.width;
                return self.take_row(self.pending.len());
            };
            if has_word && word.significant_width > self.width.saturating_sub(used) {
                self.pending_word = Some(word);
                self.crop_trailing_space = significant_width <= self.width;
                return (std::mem::take(&mut self.pending), false);
            }
            let mut retained_width = used;
            for character @ (ch, _) in word.characters {
                if retained_width > self.width {
                    break;
                }
                self.pending.push(character);
                retained_width =
                    retained_width.saturating_add(crate::cells::get_character_cell_size(ch));
            }
            if word.has_word {
                significant_width = used.saturating_add(word.significant_width);
            }
            used = used.saturating_add(word.width);
            has_word = true;
        }
    }

    fn next(&mut self) -> Option<(Vec<(char, usize)>, bool)> {
        if self.finished {
            return None;
        }
        if self.wrap_words {
            return Some(self.next_words());
        }
        if self.skip_line {
            self.skip_line = false;
            if !self.characters.skip_line() {
                self.finished = true;
                return None;
            }
        }
        let mut cells: usize = self
            .pending
            .iter()
            .map(|&(ch, _)| crate::cells::get_character_cell_size(ch))
            .sum();
        let mut last_space = None;
        if self.preserve_whitespace {
            for (index, &(ch, _)) in self.pending.iter().enumerate() {
                if ch.is_whitespace()
                    || (crate::cells::get_character_cell_size(ch) == 0
                        && last_space == Some(index.saturating_sub(1)))
                {
                    last_space = Some(index);
                }
            }
        }

        loop {
            let Some(ch) = self.characters.peek().filter(|&ch| ch != '\n') else {
                let row = self.take_row(self.pending.len());
                return Some(row);
            };
            let size = crate::cells::get_character_cell_size(ch);
            // An oversized glyph in a one-cell prose column remains a word
            // character for line breaking, but occupies one styled space.
            let replacement = self.fold && !self.preserve_whitespace && size > self.width;
            let size = if replacement { 1 } else { size };
            let overflows = cells.saturating_add(size) > self.width;

            if !self.fold {
                self.pending
                    .push(self.characters.next().expect("peeked character"));
                cells = cells.saturating_add(size);
                if overflows && !self.ignore_width {
                    // Keep the first overflowing character for truncate() to
                    // distinguish a fitting row from one requiring an ellipsis.
                    self.skip_line = true;
                    return Some((std::mem::take(&mut self.pending), true));
                }
                continue;
            }

            if self.preserve_whitespace {
                if overflows {
                    if self.pending.is_empty() {
                        let (_, source) = self.characters.next().expect("peeked character");
                        self.pending.push((' ', source));
                        while self.characters.peek().is_some_and(|next| {
                            next != '\n' && crate::cells::get_character_cell_size(next) == 0
                        }) {
                            self.pending
                                .push(self.characters.next().expect("peeked character"));
                        }
                        return Some(self.take_row(self.pending.len()));
                    }
                    let end = if ch.is_whitespace() {
                        self.pending.len()
                    } else {
                        last_space.map_or(self.pending.len(), |index| index + 1)
                    };
                    return Some(self.take_row(end));
                }
                if ch.is_whitespace()
                    || (size == 0
                        && self
                            .pending
                            .len()
                            .checked_sub(1)
                            .is_some_and(|index| last_space == Some(index)))
                {
                    last_space = Some(self.pending.len());
                }
                self.pending
                    .push(self.characters.next().expect("peeked character"));
                cells += size;
                continue;
            }

            // Ordinary folding retains its first break-space but discards the
            // continuation's whitespace, matching Text::wrap_line.
            if ch.is_whitespace() {
                last_space = Some(self.pending.len());
            }
            if overflows {
                let end = last_space
                    .filter(|&index| index > 0 && index < self.pending.len())
                    .map_or(self.pending.len(), |index| index + 1);
                if end == self.pending.len() {
                    self.characters.skip_break_whitespace();
                }
                // Reconsider the next glyph against the carried word. A break
                // after zero-width characters may free only one terminal cell.
                return Some(self.take_row(end));
            }
            let (ch, source) = self.characters.next().expect("peeked character");
            self.pending
                .push((if replacement { ' ' } else { ch }, source));
            cells += size;
        }
    }
}

/// Options for [`Text::from_ansi_with_options`].
#[derive(Debug, Clone)]
pub struct FromAnsiOptions {
    /// Base style applied to all decoded text (Python `Text.from_ansi(style=...)`).
    pub style: Style,
    pub justify: Option<JustifyMethod>,
    pub overflow: Option<OverflowMethod>,
    pub no_wrap: Option<bool>,
    /// String to append after text (Python `end=`), default `"\n"`.
    pub end: String,
    /// Tab expansion size. Python uses an integer, with default 8.
    pub tab_size: Option<usize>,
}

impl Default for FromAnsiOptions {
    fn default() -> Self {
        Self {
            style: Style::null(),
            justify: None,
            overflow: None,
            no_wrap: None,
            end: "\n".to_string(),
            tab_size: Some(8),
        }
    }
}

impl Text {
    /// Parse Rich markup into styled text, preserving literal emoji shortcodes.
    ///
    /// Style definitions are retained and resolved against the active console
    /// when rendered. Standalone [`Self::render`] uses the built-in parser's
    /// fallback. [`crate::markup::render_with_style_resolver`] instead fixes
    /// styles at parsing time with an explicit resolver.
    ///
    /// # Errors
    ///
    /// Returns a markup error for a closing tag with no matching open tag.
    pub fn from_markup(markup: &str) -> Result<Self, crate::markup::MarkupError> {
        crate::markup::render(markup)
    }

    /// Encode the text and its style definitions as a Rich markup string.
    ///
    /// Parsing the result with [`Self::from_markup`] preserves the characters
    /// and ordered style definitions. Concrete colors, attributes, and links
    /// are encoded as equivalent markup; deferred names remain deferred.
    /// A named span's earlier console-specific fallback is not serialized.
    /// The original span boundaries, wrapping settings, and print terminator
    /// belong to the `Text` object and are not part of the markup.
    ///
    /// # Errors
    ///
    /// Returns [`crate::markup::MarkupEncodeError`] for unrepresentable style
    /// metadata, explicit hyperlink IDs, tag-delimited URLs, or a style with
    /// no equivalent markup definition.
    ///
    /// ```
    /// use rich_rust::{style::Style, text::Text};
    ///
    /// let mut text = Text::new("build ");
    /// text.append_styled("[ok]", Style::new().bold());
    /// let markup = text.to_markup()?;
    /// assert_eq!(markup, r"build [bold]\[ok][/]");
    /// assert_eq!(Text::from_markup(&markup)?.plain(), text.plain());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn to_markup(&self) -> Result<String, crate::markup::MarkupEncodeError> {
        crate::markup::encode(self)
    }

    /// Create a [`Text`] object from a string containing ANSI escape codes.
    ///
    /// Python reference: `rich.text.Text.from_ansi` + `rich.ansi.AnsiDecoder`.
    #[must_use]
    pub fn from_ansi(text: &str) -> Self {
        Self::from_ansi_with_options(text, &FromAnsiOptions::default())
    }

    /// Create a [`Text`] object from ANSI escape codes with explicit options.
    #[must_use]
    pub fn from_ansi_with_options(text: &str, options: &FromAnsiOptions) -> Self {
        let mut decoder = AnsiDecoder::new();
        let lines = decoder.decode(text);

        let mut result = Self::new("");
        result.set_style(options.style.clone());
        if let Some(justify) = options.justify {
            result.justify = justify;
        }
        if let Some(overflow) = options.overflow {
            result.overflow = overflow;
        }
        if let Some(no_wrap) = options.no_wrap {
            result.no_wrap = no_wrap;
        }
        result.end.clone_from(&options.end);
        result.tab_size = options.tab_size.unwrap_or(8);

        for (idx, line) in lines.iter().enumerate() {
            if idx > 0 {
                result.append("\n");
            }
            result.append_text(line);
        }

        result
    }

    /// Create a new Text from plain text.
    ///
    /// This does **NOT** parse Rich markup. If you pass `"[bold]text[/]"`,
    /// the literal markup will be preserved in the text. To parse markup into
    /// styled spans, use [`crate::markup::render`] or
    /// [`crate::markup::render_or_plain`] and pass the resulting `Text`.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        let plain: String = text.into();
        let length = plain.chars().count();
        Self {
            plain,
            spans: Vec::new(),
            length,
            style: Style::default(),
            justify: JustifyMethod::Default,
            overflow: OverflowMethod::Fold,
            no_wrap: false,
            preserve_whitespace: false,
            end: String::from("\n"),
            tab_size: 8,
        }
    }

    /// Create a styled Text.
    #[must_use]
    pub fn styled(text: impl Into<String>, style: Style) -> Self {
        let plain: String = text.into();
        let length = plain.chars().count();
        let span = if length > 0 {
            vec![Span::new(0, length, style.clone())]
        } else {
            Vec::new()
        };
        Self {
            plain,
            spans: span,
            length,
            style,
            justify: JustifyMethod::Default,
            overflow: OverflowMethod::Fold,
            no_wrap: false,
            preserve_whitespace: false,
            end: String::from("\n"),
            tab_size: 8,
        }
    }

    /// Create Text by assembling multiple styled pieces.
    #[must_use]
    pub fn assemble(pieces: &[(&str, Option<Style>)]) -> Self {
        let mut text = Self::new("");
        for (content, style) in pieces {
            if let Some(s) = style {
                text.append_styled(content, s.clone());
            } else {
                text.append(content);
            }
        }
        text
    }

    /// Get the plain text content.
    #[must_use]
    pub fn plain(&self) -> &str {
        &self.plain
    }

    /// Get the spans.
    #[must_use]
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// Append a span, preserving its definition and clamping its range to the text.
    pub fn add_span(&mut self, mut span: Span) {
        span.start = span.start.min(self.length);
        span.end = span.end.min(self.length);
        if !span.is_empty() {
            self.spans.push(span);
        }
    }

    /// Insert a span beneath existing spans, preserving its deferred definition.
    ///
    /// The range is clamped to the text. The base style remains below this span.
    pub fn add_span_before(&mut self, mut span: Span) {
        span.start = span.start.min(self.length);
        span.end = span.end.min(self.length);
        if !span.is_empty() {
            self.spans.insert(0, span);
        }
    }

    /// Freeze named spans to the console's current styles in place.
    ///
    /// Normal rendering resolves names without changing the text. Use this when
    /// a concrete style snapshot is needed, including before handing spans to
    /// code that only retains their `style` field.
    pub fn resolve_styles(&mut self, console: &Console) {
        for span in &mut self.spans {
            if span.deferred.is_some() {
                span.style = span.resolved_style(console);
                span.deferred = None;
            }
        }
    }

    /// Get the character length.
    #[must_use]
    pub fn len(&self) -> usize {
        self.length
    }

    /// Check if the text is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.plain.is_empty()
    }

    /// Get the cell width (for terminal display).
    #[must_use]
    pub fn cell_len(&self) -> usize {
        cell_len(&self.plain)
    }

    /// Get the base style.
    #[must_use]
    pub fn style(&self) -> &Style {
        &self.style
    }

    /// Set the base style.
    pub fn set_style(&mut self, style: Style) {
        self.style = style;
    }

    /// Append plain text.
    pub fn append(&mut self, text: &str) {
        self.plain.push_str(text);
        self.length += text.chars().count();
    }

    /// Append styled text.
    pub fn append_styled(&mut self, text: &str, style: Style) {
        let start = self.length;
        let text_len = text.chars().count();
        self.plain.push_str(text);
        self.length += text_len;

        if text_len > 0 {
            self.spans.push(Span::new(start, self.length, style));
        }
    }

    /// Append another Text object, retaining its base style underneath its spans.
    pub fn append_text(&mut self, other: &Text) {
        if other.is_empty() {
            return;
        }
        let offset = self.length;
        self.plain.push_str(&other.plain);
        self.length += other.length;

        // Text::styled already represents the base as a full-length first
        // span. Text::set_style and FromAnsiOptions can supply a base alone.
        if !other.style.is_null()
            && other.style != Style::default()
            && !other.spans.first().is_some_and(|span| {
                span.start == 0
                    && span.end == other.length
                    && span.deferred.is_none()
                    && span.style == other.style
            })
        {
            self.spans
                .push(Span::new(offset, self.length, other.style.clone()));
        }
        for span in &other.spans {
            self.spans.push(span.move_right(offset, self.length));
        }
    }

    /// Apply a style to a character range.
    pub fn stylize(&mut self, start: usize, end: usize, style: Style) {
        let clamped_start = start.min(self.length);
        let clamped_end = end.min(self.length);
        if clamped_start < clamped_end {
            self.spans
                .push(Span::new(clamped_start, clamped_end, style));
        }
    }

    /// Apply a deferred style definition to a character range.
    ///
    /// The active console resolves this name at rendering time, including when
    /// a theme overrides a built-in style such as `red`.
    pub fn stylize_named(&mut self, start: usize, end: usize, definition: impl Into<String>) {
        let end = end.min(self.length);
        if start < end {
            self.spans.push(Span::named(start, end, definition));
        }
    }

    /// Apply a range style underneath existing spans, above the base style.
    pub fn stylize_before(&mut self, start: usize, end: usize, style: Style) {
        let end = end.min(self.length);
        if start < end {
            self.spans.insert(0, Span::new(start, end, style));
        }
    }

    /// Apply style to entire text.
    pub fn stylize_all(&mut self, style: Style) {
        if self.length > 0 {
            self.spans.push(Span::new(0, self.length, style));
        }
    }

    /// Highlight text matching a pattern with a style.
    pub fn highlight_regex(&mut self, pattern: &str, style: &Style) -> Result<(), regex::Error> {
        let re = regex::Regex::new(pattern)?;

        // Optimization: Map byte indices to char indices once
        let char_starts: Vec<usize> = self.plain.char_indices().map(|(i, _)| i).collect();
        let total_chars = char_starts.len();
        let total_bytes = self.plain.len();

        // Find all matches and convert byte indices to char indices
        for mat in re.find_iter(&self.plain) {
            let byte_start = mat.start();
            let byte_end = mat.end();

            // Convert byte indices to character indices using binary search
            // This is O(log N) instead of O(N) per match
            let char_start = char_starts.binary_search(&byte_start).unwrap_or_else(|x| x);

            let char_end = if byte_end == total_bytes {
                total_chars
            } else {
                char_starts.binary_search(&byte_end).unwrap_or_else(|x| x)
            };

            if char_start < char_end {
                self.spans
                    .push(Span::new(char_start, char_end, style.clone()));
            }
        }

        Ok(())
    }

    /// Highlight specific words with a style.
    pub fn highlight_words(&mut self, words: &[&str], style: &Style, case_sensitive: bool) {
        if words.is_empty() {
            return;
        }

        if case_sensitive {
            // Optimization: Map byte indices to char indices once
            let char_starts: Vec<usize> = self.plain.char_indices().map(|(i, _)| i).collect();
            let total_chars = char_starts.len();
            let total_bytes = self.plain.len();

            for word in words {
                if word.is_empty() {
                    continue;
                }
                let mut search_start = 0;
                while let Some(pos) = self.plain[search_start..].find(word) {
                    let byte_start = search_start + pos;
                    let byte_end = byte_start + word.len();

                    // Convert byte indices to character indices using binary search
                    // This is O(log N) instead of O(N) per match
                    let char_start = char_starts.binary_search(&byte_start).unwrap_or_else(|x| x);
                    let char_end = if byte_end == total_bytes {
                        total_chars
                    } else {
                        char_starts.binary_search(&byte_end).unwrap_or_else(|x| x)
                    };

                    if char_start < char_end {
                        self.spans
                            .push(Span::new(char_start, char_end, style.clone()));
                    }
                    search_start = byte_end;
                }
            }
            return;
        }

        // Case-insensitive matching requires stable index mapping between
        // the lowercased string and the original string.
        let mut lowered = String::new();
        let mut lower_to_original: Vec<usize> = Vec::new();

        for (orig_idx, c) in self.plain.chars().enumerate() {
            for lower in c.to_lowercase() {
                lowered.push(lower);
                lower_to_original.push(orig_idx);
            }
        }

        // Optimization: Map byte indices of lowered string to its char indices
        let lowered_char_starts: Vec<usize> = lowered.char_indices().map(|(i, _)| i).collect();
        let total_lowered_chars = lowered_char_starts.len();
        let total_lowered_bytes = lowered.len();

        for word in words {
            let search_word = word.to_lowercase();
            if search_word.is_empty() {
                continue;
            }

            let mut search_start = 0;
            while let Some(pos) = lowered[search_start..].find(&search_word) {
                let byte_start = search_start + pos;
                let byte_end = byte_start + search_word.len();

                // Convert byte indices in lowered string to char indices in lowered string
                let char_start_lowered = lowered_char_starts
                    .binary_search(&byte_start)
                    .unwrap_or_else(|x| x);
                let char_end_lowered = if byte_end == total_lowered_bytes {
                    total_lowered_chars
                } else {
                    lowered_char_starts
                        .binary_search(&byte_end)
                        .unwrap_or_else(|x| x)
                };

                if char_start_lowered < char_end_lowered
                    && char_end_lowered <= lower_to_original.len()
                {
                    let orig_start = lower_to_original[char_start_lowered];
                    let orig_end = lower_to_original[char_end_lowered - 1] + 1;
                    if orig_start < orig_end {
                        self.spans
                            .push(Span::new(orig_start, orig_end, style.clone()));
                    }
                }

                search_start = byte_end;
            }
        }
    }

    /// Get a slice of the text as a new Text object.
    #[must_use]
    pub fn slice(&self, start: usize, end: usize) -> Self {
        let clamped_start = start.min(self.length);
        let clamped_end = end.min(self.length).max(clamped_start);

        if clamped_start >= clamped_end {
            return self.blank_copy();
        }

        // Find byte offsets without allocating Vec<char>
        let mut indices = self.plain.char_indices();
        let byte_start = indices
            .nth(clamped_start)
            .map_or(self.plain.len(), |(i, _)| i);

        let byte_end = if clamped_end > clamped_start {
            // We have consumed `clamped_start` items (last was at index clamped_start)
            // We want index `clamped_end`.
            // Delta = clamped_end - (clamped_start + 1)
            indices
                .nth(clamped_end - clamped_start - 1)
                .map_or(self.plain.len(), |(i, _)| i)
        } else {
            byte_start
        };

        let plain = self.plain[byte_start..byte_end].to_string();

        // Adjust spans that overlap with the slice
        let mut spans = Vec::new();
        for span in &self.spans {
            if span.end <= clamped_start || span.start >= clamped_end {
                continue; // Span doesn't overlap
            }

            // Calculate intersection and adjust to new coordinates
            let new_start = span.start.max(clamped_start) - clamped_start;
            let new_end = span.end.min(clamped_end) - clamped_start;

            if new_start < new_end {
                spans.push(span.with_range(new_start, new_end));
            }
        }

        Self {
            plain,
            spans,
            length: clamped_end - clamped_start,
            style: self.style.clone(),
            justify: self.justify,
            overflow: self.overflow,
            no_wrap: self.no_wrap,
            preserve_whitespace: self.preserve_whitespace,
            end: self.end.clone(),
            tab_size: self.tab_size,
        }
    }

    /// Make empty text with the same base style and rendering options.
    #[must_use]
    pub fn blank_copy(&self) -> Self {
        Self {
            plain: String::new(),
            spans: Vec::new(),
            length: 0,
            style: self.style.clone(),
            justify: self.justify,
            overflow: self.overflow,
            no_wrap: self.no_wrap,
            preserve_whitespace: self.preserve_whitespace,
            end: self.end.clone(),
            tab_size: self.tab_size,
        }
    }

    /// Join an iterator of Text objects with this text as separator.
    ///
    /// Creates a new Text by concatenating all items with this text inserted
    /// between each pair. The result inherits the separator's base style and
    /// rendering options. The separator's spans apply only between items.
    ///
    /// # Examples
    ///
    /// ```rust,ignore
    /// let separator = Text::new(", ");
    /// let items = vec![Text::new("a"), Text::new("b"), Text::new("c")];
    /// let joined = separator.join(&items);
    /// assert_eq!(joined.plain(), "a, b, c");
    /// ```
    #[must_use]
    pub fn join<'a, I>(&self, items: I) -> Self
    where
        I: IntoIterator<Item = &'a Self>,
    {
        let mut result = self.blank_copy();
        let mut first = true;

        for item in items {
            if first {
                first = false;
            } else {
                result.append_text(self);
            }
            result.append_text(item);
        }

        result
    }

    /// Split at a literal separator, preserving overlapping styles. Leading and
    /// interior empty pieces are kept. A trailing separator terminates a piece.
    ///
    /// # Panics
    ///
    /// Panics if the separator is empty.
    #[must_use]
    pub fn split(&self, separator: &str) -> Vec<Self> {
        self.split_with_options(separator, SplitOptions::default())
    }

    /// Split on nonoverlapping occurrences of a literal separator. All pieces
    /// inherit the base style and rendering options, including empty pieces.
    ///
    /// # Panics
    ///
    /// Panics if the separator is empty.
    #[must_use]
    pub fn split_with_options(&self, separator: &str, options: SplitOptions) -> Vec<Self> {
        assert!(!separator.is_empty(), "separator must not be empty");
        if self.is_empty() {
            return vec![self.clone()];
        }
        let separator_chars = separator.chars().count();
        let mut next_char = 0;
        let mut terminated = false;
        let mut pieces = self.copy_rows(self.plain.split_inclusive(separator).map(|chunk| {
            let field = chunk.strip_suffix(separator);
            terminated = field.is_some();
            let start = next_char;
            next_char += chunk.chars().count();
            match field {
                Some(field) if !options.include_separator => {
                    (start..next_char - separator_chars, field)
                }
                _ => (start..next_char, chunk),
            }
        }));
        if options.allow_blank && terminated {
            pieces.push(self.blank_copy());
        }
        pieces
    }

    /// Split text at newlines, including the blank line after a final newline.
    #[must_use]
    pub fn split_lines(&self) -> Vec<Self> {
        self.split_with_options(
            "\n",
            SplitOptions {
                allow_blank: true,
                ..SplitOptions::default()
            },
        )
    }

    /// Materialize disjoint visual rows in source order. Track the remaining
    /// UTF-8 suffix so skipping a break or finding a row end never rescans a
    /// previously consumed character.
    pub(crate) fn slice_rows(&self, ranges: impl IntoIterator<Item = Range<usize>>) -> Vec<Self> {
        let mut chars = self.plain.chars();
        let mut previous_end = 0;
        self.copy_rows(ranges.into_iter().map(|range| {
            debug_assert!(previous_end <= range.start && range.end <= self.length);
            if previous_end < range.start {
                let _ = chars.nth(range.start - previous_end - 1);
            }
            let rest = chars.as_str();
            if !range.is_empty() {
                let _ = chars.nth(range.len() - 1);
            }
            let part = &rest[..rest.len() - chars.as_str().len()];
            previous_end = range.end;
            (range, part)
        }))
    }

    fn copy_rows<'a>(&self, parts: impl Iterator<Item = (Range<usize>, &'a str)>) -> Vec<Self> {
        let mut lines = Vec::new();
        let mut ranges = Vec::new();
        for (range, part) in parts {
            let mut line = self.blank_copy();
            part.clone_into(&mut line.plain);
            line.length = range.len();
            if !self.spans.is_empty() && !part.is_empty() {
                ranges.push((range.start, range.end, lines.len()));
            }
            lines.push(line);
        }

        // Visit spans in insertion order so overlapping styles keep their
        // precedence. Only nonempty lines can intersect a span.
        for span in &self.spans {
            if span.is_empty() {
                continue;
            }
            let first = ranges.partition_point(|&(_, end, _)| end <= span.start);
            for &(start, end, index) in &ranges[first..] {
                if start >= span.end {
                    break;
                }
                lines[index].spans.push(
                    span.with_range(span.start.saturating_sub(start), span.end.min(end) - start),
                );
            }
        }

        lines
    }

    /// Divide text at specified character offsets.
    #[must_use]
    pub fn divide(&self, offsets: &[usize]) -> Vec<Self> {
        if offsets.is_empty() {
            return vec![self.clone()];
        }

        let mut prev = 0;
        let ranges = offsets.iter().copied().chain([self.length]).map(|offset| {
            let end = offset.min(self.length);
            let start = std::mem::replace(&mut prev, end);
            start..end.max(start)
        });
        if offsets.is_sorted() {
            self.slice_rows(ranges)
        } else {
            // Existing callers may supply a backwards cut. Such a cut emits an
            // empty piece and resumes slicing at the earlier offset.
            ranges
                .map(|range| self.slice(range.start, range.end))
                .collect()
        }
    }

    /// Expand tabs to spaces.
    #[must_use]
    pub fn expand_tabs(&self, tab_size: usize) -> Self {
        if tab_size == 0 || !self.plain.contains('\t') {
            return self.clone();
        }

        let mut new_plain = String::new();
        let mut char_map: Vec<usize> = Vec::new(); // Maps new char index to old char index
        let mut new_len = 0;
        let mut col = 0usize;
        let mut cell_run_start = 0;

        for (old_idx, (byte_idx, c)) in self.plain.char_indices().enumerate() {
            if c == '\t' {
                // Use terminal cells for tab stops: wide characters and
                // combining marks do not occupy one cell per Unicode scalar.
                col = col.saturating_add(cell_len(&self.plain[cell_run_start..byte_idx]));
                let spaces = tab_size - (col % tab_size);
                for _ in 0..spaces {
                    new_plain.push(' ');
                    char_map.push(old_idx);
                    new_len += 1;
                    col += 1;
                }
                cell_run_start = byte_idx + c.len_utf8();
            } else {
                new_plain.push(c);
                char_map.push(old_idx);
                new_len += 1;
                if c == '\n' {
                    col = 0;
                    cell_run_start = byte_idx + c.len_utf8();
                }
            }
        }

        // Remap spans to new indices
        let mut new_spans = Vec::new();
        for span in &self.spans {
            // Find new start position
            // Use binary search (partition_point) for O(log N) instead of O(N) linear scan
            let new_start = char_map.partition_point(|&old| old < span.start);

            // Find new end position
            let new_end = char_map.partition_point(|&old| old < span.end);

            if new_start < new_end {
                new_spans.push(span.with_range(new_start, new_end));
            }
        }

        Self {
            plain: new_plain,
            spans: new_spans,
            length: new_len,
            style: self.style.clone(),
            justify: self.justify,
            overflow: self.overflow,
            no_wrap: self.no_wrap,
            preserve_whitespace: self.preserve_whitespace,
            end: self.end.clone(),
            tab_size: self.tab_size,
        }
    }

    /// Truncate text to a maximum cell width.
    pub fn truncate(&mut self, max_width: usize, overflow: OverflowMethod, pad: bool) {
        let current_width = self.cell_len();

        if current_width <= max_width {
            if pad && current_width < max_width {
                let padding = " ".repeat(max_width - current_width);
                self.append(&padding);
            }
            return;
        }

        if overflow == OverflowMethod::Ignore {
            return;
        }
        let suffix = if overflow == OverflowMethod::Ellipsis && max_width >= 3 {
            "..."
        } else {
            ""
        };
        let target = max_width - suffix.len();
        let mut width = 0;
        for (index, (byte, ch)) in self.plain.char_indices().enumerate() {
            let size = crate::cells::get_character_cell_size(ch);
            if size > target - width {
                // Match Segment::split_at_cell: the visible half of a wide
                // glyph is a space with the same spans as the source glyph.
                let partial = width < target;
                self.plain.truncate(byte);
                if partial {
                    self.plain.push(' ');
                }
                self.length = index + usize::from(partial);
                self.spans.retain_mut(|span| {
                    span.end = span.end.min(self.length);
                    span.start < span.end
                });
                self.append(suffix);
                return;
            }
            width += size;
        }
    }

    /// Pad text to a specific width.
    pub fn pad(&mut self, width: usize, align: JustifyMethod) {
        let current_width = self.cell_len();
        if current_width >= width {
            return;
        }

        let padding = width - current_width;

        let (left, right) = match align {
            JustifyMethod::Right => (padding, 0),
            JustifyMethod::Center => (padding / 2, padding - padding / 2),
            // Full justification is applied by wrap(), which knows paragraph
            // boundaries. Padding an isolated line remains left aligned.
            JustifyMethod::Left | JustifyMethod::Default | JustifyMethod::Full => (0, padding),
        };
        if left > 0 {
            // Modify the existing text so its base style and rendering options
            // survive alignment along with the shifted span styles.
            self.plain.insert_str(0, &" ".repeat(left));
            self.length += left;
            for span in &mut self.spans {
                *span = span.move_right(left, self.length);
            }
        }
        if right > 0 {
            self.append(&" ".repeat(right));
        }
    }

    /// Strip leading and trailing whitespace.
    #[must_use]
    pub fn strip(&self) -> Self {
        let chars: Vec<char> = self.plain.chars().collect();

        // Find first non-whitespace
        let start = chars
            .iter()
            .position(|c| !c.is_whitespace())
            .unwrap_or(chars.len());

        // Find last non-whitespace
        let end = chars
            .iter()
            .rposition(|c| !c.is_whitespace())
            .map_or(0, |p| p + 1);

        if start >= end {
            Self::new("")
        } else {
            self.slice(start, end)
        }
    }

    /// Convert text to lowercase.
    #[must_use]
    pub fn to_lowercase(&self) -> Self {
        self.map_case(char::to_lowercase)
    }

    /// Convert text to uppercase.
    #[must_use]
    pub fn to_uppercase(&self) -> Self {
        self.map_case(char::to_uppercase)
    }

    /// Map text case while remapping spans to updated character positions.
    fn map_case<I, F>(&self, mut mapper: F) -> Self
    where
        I: Iterator<Item = char>,
        F: FnMut(char) -> I,
    {
        let old_len = self.plain.chars().count();
        let mut positions = Vec::with_capacity(old_len + 1);
        let mut new_plain = String::new();
        let mut new_len = 0usize;

        positions.push(0);
        for c in self.plain.chars() {
            for mapped in mapper(c) {
                new_plain.push(mapped);
                new_len += 1;
            }
            positions.push(new_len);
        }

        let mut new_spans = Vec::new();
        for span in &self.spans {
            let start = span.start.min(old_len);
            let end = span.end.min(old_len);
            let new_start = positions[start];
            let new_end = positions[end];

            if new_start < new_end {
                new_spans.push(span.with_range(new_start, new_end));
            }
        }

        Self {
            plain: new_plain,
            spans: new_spans,
            length: new_len,
            style: self.style.clone(),
            justify: self.justify,
            overflow: self.overflow,
            no_wrap: self.no_wrap,
            preserve_whitespace: self.preserve_whitespace,
            end: self.end.clone(),
            tab_size: self.tab_size,
        }
    }

    /// Render text to segments using concrete standalone fallback styles.
    ///
    /// Use [`Self::render_with_console`] to resolve retained theme names.
    #[must_use]
    pub fn render<'a>(&'a self, end: &'a str) -> Vec<Segment<'a>> {
        self.render_resolved(end, None)
    }

    /// Render text to segments with names resolved against the active console.
    ///
    /// The text retains its definitions for subsequent renders under other
    /// themes. This method emits the supplied text without wrapping; the
    /// [`Renderable`] implementation applies console layout first.
    #[must_use]
    pub fn render_with_console<'a>(&'a self, console: &Console, end: &'a str) -> Vec<Segment<'a>> {
        self.render_resolved(end, Some(console))
    }

    fn render_resolved<'a>(&'a self, end: &'a str, console: Option<&Console>) -> Vec<Segment<'a>> {
        if self.spans.is_empty() {
            let mut segments = Vec::with_capacity(
                usize::from(!self.plain.is_empty()) + usize::from(!end.is_empty()),
            );
            if !self.plain.is_empty() {
                segments.push(Segment::new(self.plain(), Some(self.style.clone())));
            }
            if !end.is_empty() {
                segments.push(Segment::new(end, None));
            }
            return segments;
        }

        // Build event map: position -> list of (span_index, is_start)
        let mut events: BTreeMap<usize, Vec<(usize, bool)>> = BTreeMap::new();
        let mut resolved_spans = HashMap::new();
        for (idx, span) in self.spans.iter().enumerate() {
            if span.deferred.is_some() {
                if span.start >= self.length || span.end <= span.start {
                    continue;
                }
                let style: &Style = if let Some(console) = console {
                    resolved_spans
                        .entry(idx)
                        .or_insert_with(|| span.resolved_style(console))
                } else {
                    &span.style
                };
                // Keep semantic names in Text, but an inactive name must not
                // split a grapheme or add redundant terminal style transitions.
                // Explicit negative attributes, links and metadata remain active.
                if style.is_null() || *style == Style::default() {
                    continue;
                }
            }
            events.entry(span.start).or_default().push((idx, true));
            events.entry(span.end).or_default().push((idx, false));
        }

        // Pre-allocate based on expected sizes to minimize reallocations
        let mut result = Vec::with_capacity(self.spans.len() + 2);
        let mut active_spans: Vec<usize> = Vec::with_capacity(self.spans.len());
        let mut style_cache: HashMap<u64, Style> = HashMap::with_capacity(self.spans.len() + 1);
        let mut pos = 0;
        let mut remaining = self.plain();

        for (event_pos, span_events) in events {
            // Emit text before this event
            if event_pos > pos && pos < self.length {
                let end_char_idx = event_pos.min(self.length);
                // Walk forward only to the next boundary. The final slice can
                // use its known byte length without scanning the text at all.
                let end_byte = if end_char_idx == self.length {
                    remaining.len()
                } else {
                    remaining
                        .char_indices()
                        .nth(end_char_idx - pos)
                        .map_or(remaining.len(), |(byte, _)| byte)
                };
                let (text_slice, rest) = remaining.split_at(end_byte);
                remaining = rest;
                let style = self.compute_style(
                    &active_spans,
                    &mut style_cache,
                    console,
                    &mut resolved_spans,
                );
                result.push(Segment::new(text_slice, Some(style)));
                pos = event_pos;
            }

            // Process events (ends before starts for correct nesting)
            let mut ends: Vec<usize> = Vec::new();
            let mut starts: Vec<usize> = Vec::new();

            for (span_idx, is_start) in span_events {
                if is_start {
                    starts.push(span_idx);
                } else {
                    ends.push(span_idx);
                }
            }

            // Remove ended spans
            for span_idx in ends {
                active_spans.retain(|&x| x != span_idx);
            }

            // Span precedence follows insertion order, including when a later
            // overlay begins before a previously inserted token span.
            for span_idx in starts {
                let index = active_spans.partition_point(|&active| active < span_idx);
                active_spans.insert(index, span_idx);
            }
        }

        // Emit remaining text
        if !remaining.is_empty() {
            let style = self.compute_style(
                &active_spans,
                &mut style_cache,
                console,
                &mut resolved_spans,
            );
            result.push(Segment::new(remaining, Some(style)));
        }

        // Append end string
        if !end.is_empty() {
            result.push(Segment::new(end, None));
        }

        result
    }

    /// Compute combined style from active spans.
    fn compute_style(
        &self,
        active_spans: &[usize],
        cache: &mut HashMap<u64, Style>,
        console: Option<&Console>,
        resolved_spans: &mut HashMap<usize, Style>,
    ) -> Style {
        // Create cache key
        let cache_key = self.hash_spans(active_spans);

        if let Some(cached) = cache.get(&cache_key) {
            return cached.clone();
        }

        let mut combined = self.style.clone();
        for &span_idx in active_spans {
            if let Some(span) = self.spans.get(span_idx) {
                let style = if let Some(console) = console.filter(|_| span.deferred.is_some()) {
                    &*resolved_spans
                        .entry(span_idx)
                        .or_insert_with(|| span.resolved_style(console))
                } else {
                    &span.style
                };
                combined = combined.combine(style);
            }
        }

        cache.insert(cache_key, combined.clone());
        combined
    }

    /// Hash span indices for caching.
    fn hash_spans(&self, spans: &[usize]) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        spans.hash(&mut hasher);
        hasher.finish()
    }

    // Whole-word cropping and prose folding discard spaces beyond a break.
    // A renderer also crops a nonwrapping line at its viewport, while the
    // public wrap() API keeps such lines at their original expanded width.
    fn can_skip_tab_spaces(&self, overflow: OverflowMethod, no_wrap: bool) -> bool {
        self.tab_size != 0
            && overflow != OverflowMethod::Ignore
            && (no_wrap || overflow != OverflowMethod::Fold || !self.preserve_whitespace)
            && self.plain.contains('\t')
    }

    /// Word wrap text to fit within a width.
    #[must_use]
    pub fn wrap(&self, width: usize) -> Vec<Self> {
        if width == 0 {
            return vec![Self::new("")];
        }

        if !self.no_wrap && self.can_skip_tab_spaces(self.overflow, false) {
            return self.wrap_visible(width, usize::MAX, self.justify, self.overflow, false);
        }

        let expanded = self.expand_tabs(self.tab_size);

        if !expanded.plain.contains('\n') && (expanded.no_wrap || expanded.cell_len() <= width) {
            return vec![expanded];
        }

        let mut lines = Vec::new();

        for line in expanded.split_lines() {
            let mut wrapped = if line.no_wrap || line.cell_len() <= width {
                vec![line]
            } else {
                self.wrap_line(&line, width)
            };
            if self.justify == JustifyMethod::Full {
                // Each explicit newline ends a paragraph. Only soft-wrapped
                // continuation lines are stretched, never the final line.
                let justified_lines = wrapped.len().saturating_sub(1);
                for line in wrapped.iter_mut().take(justified_lines) {
                    line.justify_full(width);
                }
            }
            lines.extend(wrapped);
        }

        lines
    }

    /// Lay out the visible prefix without expanding hidden tabs, cloning the
    /// whole source, or materializing all of a long paragraph's wrapped rows.
    pub(crate) fn wrap_visible(
        &self,
        width: usize,
        height: usize,
        justify: JustifyMethod,
        overflow: OverflowMethod,
        no_wrap: bool,
    ) -> Vec<Self> {
        self.wrap_visible_with_remainder(width, height, justify, overflow, no_wrap, self.style())
            .0
    }

    /// Return whether a logical row remains without laying out hidden content.
    pub(crate) fn wrap_visible_with_remainder(
        &self,
        width: usize,
        height: usize,
        justify: JustifyMethod,
        overflow: OverflowMethod,
        no_wrap: bool,
        base_style: &Style,
    ) -> (Vec<Self>, bool) {
        if width == 0 {
            return (Vec::new(), true);
        }
        let mut cursor = RenderLines::new(self, width, overflow, no_wrap);
        let mut rows = Vec::new();
        for _ in 0..height {
            let Some((characters, final_line)) = cursor.next() else {
                break;
            };
            let mut row = self.blank_copy();
            row.style.clone_from(base_style);
            row.justify = justify;
            row.overflow = overflow;
            row.no_wrap = no_wrap;
            row.length = characters.len();
            row.plain = characters.iter().map(|&(ch, _)| ch).collect();
            // Tab spaces map to the same source character. Partitioning this
            // monotonic map preserves overlaps and insertion-order precedence.
            for span in &self.spans {
                let start = characters.partition_point(|&(_, index)| index < span.start);
                let end = characters.partition_point(|&(_, index)| index < span.end);
                if start < end {
                    row.spans.push(span.with_range(start, end));
                }
            }
            if cursor.wrap_words {
                // Whole-word layout crops insignificant trailing whitespace
                // before justification, matching wrap_without_folding_words.
                let row_overflow = if cursor.crop_trailing_space {
                    OverflowMethod::Crop
                } else {
                    overflow
                };
                row.truncate(width, row_overflow, false);
            }
            if justify == JustifyMethod::Full && !final_line && (cursor.fold || cursor.wrap_words) {
                row.justify_full(width);
            }
            rows.push(row);
        }
        // A cropped, nonwrapping row can still have hidden characters from
        // this same logical line. Only a newline introduces another row; no
        // tab expansion or layout of that suffix is necessary to check it.
        let has_more =
            !cursor.finished && (!cursor.skip_line || cursor.characters.remaining.contains('\n'));
        (rows, has_more)
    }

    /// Expand inter-word spaces on a nonfinal wrapped line.
    fn justify_full(&mut self, width: usize) {
        // A one-cell row has no inter-word gaps to stretch. Preserve its
        // styled cell even when it represents a cropped double-width glyph.
        if width == 1 {
            return;
        }
        let mut ranges = Vec::new();
        let mut start = 0;
        for (index, character) in self.plain.chars().enumerate() {
            if character == ' ' {
                ranges.push(start..index);
                start = index + 1;
            }
        }
        // A trailing separator terminates the preceding word, rather than
        // creating an extra word. Keep earlier empty words so intentional
        // repeated spaces and indentation retain their spacing opportunities.
        if start < self.length || ranges.is_empty() {
            ranges.push(start..self.length);
        }

        let words: Vec<_> = ranges
            .iter()
            .map(|range| self.slice(range.start, range.end))
            .collect();
        let word_width = words.iter().map(Self::cell_len).sum::<usize>();
        let gaps = words.len().saturating_sub(1);
        let extra = width.saturating_sub(word_width.saturating_add(gaps));
        let spans_at = |offset: usize| {
            self.spans
                .iter()
                .filter(|span| span.start <= offset && offset < span.end)
                .collect::<Vec<_>>()
        };

        let mut justified = self.blank_copy();
        for (index, word) in words.iter().enumerate() {
            justified.append_text(word);
            if index >= gaps {
                continue;
            }
            let left = &ranges[index];
            let right = &ranges[index + 1];
            let left_spans = if left.is_empty() {
                Vec::new()
            } else {
                spans_at(left.end - 1)
            };
            let right_spans = if right.is_empty() {
                Vec::new()
            } else {
                spans_at(right.start)
            };
            // Rich distributes remainder cells from the rightmost gap.
            let spaces = 1 + extra / gaps + usize::from(index >= gaps - extra % gaps);
            let padding = " ".repeat(spaces);
            if left_spans
                .iter()
                .chain(&right_spans)
                .any(|span| span.deferred.is_some())
            {
                // Equal concrete fallbacks do not imply equal named styles.
                // Preserve matching layer definitions until the active theme
                // is known, including literal overlays and their precedence.
                let same_layers = left_spans.len() == right_spans.len()
                    && left_spans.iter().zip(&right_spans).all(|(left, right)| {
                        match (&left.deferred, &right.deferred) {
                            (Some(left), Some(right)) => left == right,
                            (None, None) => left.style == right.style,
                            _ => false,
                        }
                    });
                let start = justified.len();
                justified.append(&padding);
                if same_layers {
                    // The current console resolves matching names identically;
                    // standalone rendering uses the left word's fallback.
                    for span in left_spans {
                        justified
                            .spans
                            .push(span.with_range(start, justified.len()));
                    }
                }
            } else {
                let combined = |spans: Vec<&Span>| {
                    spans
                        .into_iter()
                        .fold(self.style.clone(), |style, span| style.combine(&span.style))
                };
                let left_style = combined(left_spans);
                let right_style = combined(right_spans);
                // Extend a shared concrete style, including hyperlinks, only
                // when both adjacent words agree. Otherwise retain the base.
                let gap_style = if left_style == right_style {
                    left_style
                } else {
                    self.style.clone()
                };
                justified.append_styled(&padding, gap_style);
            }
        }
        *self = justified;
    }

    /// Fold one logical line at word boundaries without discarding spaces.
    /// Input tabs must already be expanded to the intended tab stops.
    pub(crate) fn fold_literal_line(&self, width: usize) -> Vec<Self> {
        if width == 0 {
            return Vec::new();
        }
        if self.cell_len() <= width {
            return vec![self.clone()];
        }
        let chars: Vec<_> = self.plain.chars().collect();
        let mut ranges = Vec::new();
        let mut replacements = Vec::new();
        let mut start = 0;
        while start < chars.len() {
            let mut end = start;
            let mut cells = 0;
            let mut word_break = None;
            while let Some(&ch) = chars.get(end) {
                let size = crate::cells::get_character_cell_size(ch);
                if size > width - cells {
                    break;
                }
                cells += size;
                end += 1;
                if ch.is_whitespace() || (size == 0 && word_break == Some(end - 1)) {
                    word_break = Some(end);
                }
            }
            if end == start {
                // Keep the style spans and combining marks on the replacement
                // cell when a two-cell glyph cannot fit a one-cell column.
                end += 1;
                while end < chars.len() && crate::cells::get_character_cell_size(chars[end]) == 0 {
                    end += 1;
                }
                replacements.push((ranges.len(), chars[start].len_utf8()));
            } else if end < chars.len() && !chars[end].is_whitespace() {
                end = word_break.unwrap_or(end);
            }
            ranges.push(start..end);
            start = end;
        }
        let mut lines = self.slice_rows(ranges);
        for (row, bytes) in replacements {
            lines[row].plain.replace_range(..bytes, " ");
        }
        lines
    }

    /// Wrap a single line of text.
    fn wrap_line(&self, line: &Text, width: usize) -> Vec<Self> {
        if line.overflow == OverflowMethod::Fold && line.preserve_whitespace {
            return line.fold_literal_line(width);
        }
        let mut result = Vec::new();
        if line.is_empty() {
            return vec![Self::new("")];
        }

        match line.overflow {
            OverflowMethod::Fold => {
                let chars: Vec<_> = line.plain.chars().collect();
                // Wrap at word boundaries when possible
                let mut ranges = Vec::new();
                let mut current_line_start = 0;
                let mut current_width = 0;
                let mut last_space = None;

                for (i, c) in chars.iter().enumerate() {
                    // A break may consume an entire whitespace run ahead of
                    // this iterator. Those discarded characters occupy no
                    // cells on the new line and cannot provide its next break.
                    if i < current_line_start {
                        continue;
                    }
                    let char_width = crate::cells::get_character_cell_size(*c).min(width);

                    if c.is_whitespace() && *c != '\n' {
                        last_space = Some(i);
                    }

                    if current_width + char_width > width {
                        // Need to wrap
                        let (wrap_at, next_start) = if let Some(space_pos) = last_space {
                            if space_pos > current_line_start && space_pos < i {
                                // Preserve the whitespace we wrapped at on the previous line.
                                // This matches Python Rich's wrapping behavior and matters for
                                // renderables that include significant trailing spaces (e.g. `": "`).
                                (space_pos + 1, space_pos + 1)
                            } else {
                                (i, i)
                            }
                        } else {
                            (i, i)
                        };

                        if wrap_at > current_line_start {
                            ranges.push(current_line_start..wrap_at);
                        }

                        // Skip whitespace at wrap point (but keep the first break-space above if we chose it)
                        current_line_start = next_start;
                        while current_line_start < chars.len()
                            && chars[current_line_start].is_whitespace()
                        {
                            current_line_start += 1;
                        }

                        current_width = 0;
                        last_space = None;

                        // Recalculate width from new start
                        for j in current_line_start..=i {
                            if j < chars.len() {
                                current_width +=
                                    crate::cells::get_character_cell_size(chars[j]).min(width);
                            }
                        }
                        // The previous break can free only one cell when a
                        // space follows zero-width characters. A wide glyph
                        // still needs its own row after the carried word.
                        if current_width > width {
                            ranges.push(current_line_start..i);
                            current_line_start = i;
                            current_width = char_width;
                        }
                    } else {
                        current_width += char_width;
                    }
                }

                // Add remaining text
                if current_line_start < chars.len() {
                    ranges.push(current_line_start..chars.len());
                }
                result = line.slice_rows(ranges);
                if width == 1 {
                    for row in &mut result {
                        if let Some((byte, ch)) = row
                            .plain
                            .char_indices()
                            .find(|&(_, ch)| crate::cells::get_character_cell_size(ch) > width)
                        {
                            row.plain.replace_range(byte..byte + ch.len_utf8(), " ");
                        }
                    }
                }
            }
            OverflowMethod::Crop | OverflowMethod::Ellipsis => {
                return line.wrap_without_folding_words(width);
            }
            OverflowMethod::Ignore => {
                result.push(line.clone());
            }
        }

        if result.is_empty() {
            result.push(Self::new(""));
        }

        result
    }

    /// Keep an oversized word on its own row. Its hidden suffix must not
    /// consume the following words, even when both occur on one logical line.
    fn wrap_without_folding_words(&self, width: usize) -> Vec<Self> {
        static WORDS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"\s*\S+\s*").expect("valid word pattern")
        });
        let mut breaks = Vec::new();
        let mut offset = 0;
        let mut used = 0usize;
        for token in WORDS.find_iter(&self.plain) {
            let word = token.as_str();
            // Trailing whitespace is kept if possible, but never forces its
            // own row or causes an ellipsis after an otherwise complete word.
            if offset > 0 && cell_len(word.trim_end()) > width.saturating_sub(used) {
                breaks.push(offset);
                used = 0;
            }
            used = used.saturating_add(cell_len(word));
            offset += word.chars().count();
        }
        let mut rows = self.divide(&breaks);
        for row in &mut rows {
            let overflow = if cell_len(row.plain.trim_end()) <= width {
                OverflowMethod::Crop
            } else {
                self.overflow
            };
            row.truncate(width, overflow, false);
        }
        rows
    }
}

impl Renderable for Text {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let width = options.max_width;
        let height = options.render_height();
        if width == 0 || height == 0 {
            return Vec::new();
        }

        let justify = options.justify.unwrap_or(self.justify);
        let overflow = options.overflow.unwrap_or(self.overflow);
        let no_wrap = options.no_wrap.unwrap_or(self.no_wrap);
        let (lines, has_more) =
            if height == usize::MAX && !self.can_skip_tab_spaces(overflow, no_wrap) {
                if !self.plain.contains(['\n', '\t'])
                    && self.cell_len() <= width
                    && matches!(justify, JustifyMethod::Default | JustifyMethod::Left)
                {
                    return self.render_with_console(console, "");
                }
                let mut text = self.clone();
                text.justify = justify;
                text.overflow = overflow;
                text.no_wrap = no_wrap;
                (text.wrap(width), false)
            } else {
                self.wrap_visible_with_remainder(
                    width,
                    height,
                    justify,
                    overflow,
                    no_wrap,
                    self.style(),
                )
            };

        let mut segments = Vec::new();
        let mut final_row_empty = false;
        for (index, mut line) in lines.into_iter().enumerate() {
            // no_wrap still crops/ellipsizes when requested. A wide character
            // that cannot fit a single-cell line is also handled here.
            line.truncate(width, overflow, false);
            if matches!(justify, JustifyMethod::Center | JustifyMethod::Right) {
                line.pad(width, justify);
            }
            final_row_empty = line.is_empty();
            if index > 0 {
                segments.push(Segment::line());
            }
            segments.extend(
                line.render_with_console(console, "")
                    .into_iter()
                    .map(Segment::into_owned),
            );
        }
        // Flow containers discard the empty row after a final terminator.
        // Terminate an actual retained blank row at a clipped boundary so it
        // cannot be mistaken for that sentinel. A natural trailing newline or
        // unterminated final row keeps its existing representation.
        if options.height_limit.is_some() && final_row_empty && has_more {
            segments.push(Segment::line());
        }
        segments
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.plain)
    }
}

impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.plain == other.plain && self.spans == other.spans
    }
}

impl Eq for Text {}

impl Add for Text {
    type Output = Self;

    fn add(mut self, rhs: Self) -> Self::Output {
        self.append_text(&rhs);
        self
    }
}

impl AddAssign for Text {
    fn add_assign(&mut self, rhs: Self) {
        self.append_text(&rhs);
    }
}

impl From<&str> for Text {
    fn from(s: &str) -> Self {
        Self::new(s)
    }
}

impl From<String> for Text {
    fn from(s: String) -> Self {
        Self::new(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn themed_characters(text: &Text, console: &Console) -> Vec<(char, Style)> {
        text.render_with_console(console, "")
            .into_iter()
            .flat_map(|segment| {
                let style = segment.style.unwrap_or_default();
                segment
                    .text
                    .chars()
                    .map(|ch| (ch, style.clone()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn inactive_named_spans_preserve_grapheme_segments_and_fallbacks() {
        use crate::theme::Theme;

        let base = Style::new().bold();
        let mut text = Text::new("👩\u{200d}💻!");
        text.set_style(base.clone());
        text.stylize_named(1, 2, "future");
        text.stylize_named(0, 1, "none");
        let console = Console::builder().highlight(false).build();
        for segments in [text.render(""), text.render_with_console(&console, "")] {
            assert_eq!(segments.len(), 1);
            assert_eq!(segments[0].text.as_ref(), text.plain());
            assert_eq!(segments[0].style.as_ref(), Some(&base));
            assert_eq!(segments[0].cell_length(), text.cell_len());
        }

        let _guard = console.use_theme(
            Theme::from_style_definitions([("future", "red")], true).unwrap(),
            true,
        );
        let characters = themed_characters(&text, &console);
        assert_eq!(characters[1].0, '\u{200d}');
        assert_eq!(characters[1].1.color, console.get_style("future").color);
        assert!(characters[0].1.color.is_none());
        assert!(characters[2].1.color.is_none());
        assert_eq!(text.spans().len(), 2);
        assert_eq!(text.spans()[0].style_definition(), Some("future"));
    }

    #[test]
    fn deferred_rendering_retains_negative_attributes_links_and_metadata() {
        use crate::style::Attributes;
        use crate::theme::Theme;

        let mut text = Text::styled("ABCD", Style::new().bold());
        text.stylize_named(1, 2, "off");
        let link = Style::new().link("https://Example.test/Case");
        text.add_span(Span::with_deferred_style(
            2,
            3,
            "missing".to_owned(),
            link.clone(),
            link,
        ));
        let mut metadata = Style::new();
        metadata.meta = Some(vec![1, 2, 3]);
        text.add_span(Span::with_deferred_style(
            3,
            4,
            "missing".to_owned(),
            metadata.clone(),
            metadata,
        ));

        let console = Console::builder().highlight(false).build();
        let _guard = console.use_theme(
            Theme::from_style_definitions([("off", "not bold")], true).unwrap(),
            true,
        );
        let characters = themed_characters(&text, &console);
        assert!(characters[0].1.attributes.contains(Attributes::BOLD));
        assert!(!characters[1].1.attributes.contains(Attributes::BOLD));
        assert!(characters[1].1.set_attributes.contains(Attributes::BOLD));
        assert_eq!(
            characters[2].1.link.as_deref(),
            Some("https://Example.test/Case")
        );
        assert_eq!(characters[3].1.meta.as_deref(), Some([1, 2, 3].as_slice()));
    }

    #[test]
    fn deferred_styles_survive_unicode_edits_rows_and_span_movement() {
        use crate::style::Attributes;
        use crate::theme::Theme;

        let url = "https://Example.test/Build?q=ABC";
        let mut source = Text::from_markup(&format!("[notice link={url}]aß\t界\nZ[/]")).unwrap();
        source.set_style(Style::new().underline());
        source.stylize(1, 2, Style::new().italic());
        let expanded = source.to_uppercase().expand_tabs(4);
        assert_eq!(expanded.plain(), "ASS 界\nZ");
        let mut pieces = vec![expanded.slice(1, 5), source.to_lowercase()];
        pieces.extend(expanded.split_lines());
        pieces.extend(expanded.divide(&[1, 5]));
        pieces.extend(expanded.wrap(3));
        pieces.extend(expanded.wrap_visible(
            3,
            2,
            JustifyMethod::Left,
            OverflowMethod::Fold,
            false,
        ));
        let joined = Text::new("").join(&pieces);
        pieces.push(joined);

        let console = Console::new();
        for definition in ["bold red", "green"] {
            let theme = Theme::from_style_definitions([("notice", definition)], true).unwrap();
            let _guard = console.use_theme(theme, true);
            let expected = console.get_style("notice");
            for piece in &pieces {
                for (_, style) in themed_characters(piece, &console) {
                    assert_eq!(style.color, expected.color, "{:?}", piece.plain());
                    assert_eq!(style.link.as_deref(), Some(url), "{:?}", piece.plain());
                    assert!(style.attributes.contains(Attributes::UNDERLINE));
                }
            }
            for (ch, style) in themed_characters(&expanded, &console) {
                if ch == 'S' {
                    assert!(style.attributes.contains(Attributes::ITALIC));
                }
            }

            let (_, right) = source.spans()[0].split(3);
            let mut moved = Text::new("....");
            moved.add_span(right.adjust(3).move_right(1, 4));
            let styles = themed_characters(&moved, &console);
            assert!(styles[0].1.link.is_none());
            for (_, style) in &styles[1..] {
                assert_eq!(style.color, expected.color);
                assert_eq!(style.link.as_deref(), Some(url));
            }
        }
        assert_eq!(source.spans()[0].style_definition(), Some("notice"));
    }

    #[test]
    fn full_justification_retains_named_layers_without_equating_empty_fallbacks() {
        use crate::theme::Theme;

        let console = Console::new();
        for (left, right) in [("red", "green"), ("blue", "yellow")] {
            let theme =
                Theme::from_style_definitions([("first", left), ("second", right)], true).unwrap();
            let _guard = console.use_theme(theme, true);
            for (markup, shared) in [
                ("[first]aa[/] [second]bb[/] tail", false),
                ("[first]aa[/] [first]bb[/] tail", true),
            ] {
                let mut text = Text::from_markup(markup).unwrap();
                text.justify = JustifyMethod::Full;
                let rows = text.wrap(6);
                assert_eq!(rows[0].plain(), "aa  bb");
                let characters = themed_characters(&rows[0], &console);
                assert_eq!(characters[0].1.color, console.get_style("first").color);
                let gap = &characters[2..4];
                for (_, style) in gap {
                    let expected = shared.then(|| console.get_style("first").color).flatten();
                    assert_eq!(style.color, expected);
                }
                let rendered =
                    Renderable::render(&text, &console, &console.options().update_dimensions(6, 1));
                let expected = rows[0].render_with_console(&console, "");
                assert_eq!(rendered, expected);
            }
        }
    }

    #[test]
    fn appended_named_span_keeps_its_concrete_base_under_theme_replacement() {
        use crate::style::Attributes;
        use crate::theme::Theme;

        let mut child = Text::from_markup("[bold red]x[/]").unwrap();
        child.set_style(Style::parse("bold red").unwrap());
        let mut parent = Text::new("");
        parent.append_text(&child);
        let console = Console::new();
        let theme = Theme::from_style_definitions([("bold red", "green")], true).unwrap();
        let _guard = console.use_theme(theme, true);
        let expected = themed_characters(&child, &console);
        assert!(expected[0].1.attributes.contains(Attributes::BOLD));
        assert_eq!(themed_characters(&parent, &console), expected);
    }

    #[test]
    fn full_justification_ignores_historical_fallbacks_for_matching_names() {
        use crate::console::PrintOptions;
        use crate::theme::Theme;

        let console = Console::builder().highlight(false).build();
        let prepare = |definition: &str, word: &str| {
            let _guard = console.use_theme(
                Theme::from_style_definitions([("notice", definition)], true).unwrap(),
                true,
            );
            console.render_str(&format!("[notice]{word}[/]"), &PrintOptions::default())
        };
        let left = prepare("red", "aa");
        let right = prepare("green", "bb");
        assert_ne!(left.spans()[0].style, right.spans()[0].style);
        let mut joined = Text::new(" ").join([&left, &right]);
        joined.append(" tail");
        joined.justify = JustifyMethod::Full;
        let rows = joined.wrap(6);
        assert_eq!(rows[0].plain(), "aa  bb");

        let _guard = console.use_theme(
            Theme::from_style_definitions([("notice", "blue")], true).unwrap(),
            true,
        );
        let expected = console.get_style("notice").color;
        for (_, style) in themed_characters(&rows[0], &console) {
            assert_eq!(style.color, expected);
        }
        let rendered = Renderable::render(
            &joined,
            &console,
            &console.options().update_dimensions(6, 1),
        );
        assert!(rendered.iter().all(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.color == expected)
        }));
    }

    #[test]
    fn full_justification_matches_python_rich_wrapped_lines() {
        // Independently rendered with Python Rich 13.9.4 Text.wrap.
        for (source, width, expected) in [
            (
                "one two three four five",
                12,
                vec!["one      two", "three   four", "five"],
            ),
            ("a b c d efg", 8, vec!["a b c  d", "efg"]),
            ("ab cd efghijk", 8, vec!["ab    cd", "efghijk"]),
            (
                "one  two   three four",
                12,
                vec!["one  two    ", "three four"],
            ),
            ("  a b c d efg", 8, vec!["  a b  c", "d efg"]),
            ("界 a e\u{301} z next", 8, vec!["界 a e\u{301} z", "next"]),
            ("abcdefghijk", 4, vec!["abcd", "efgh", "ijk"]),
        ] {
            let mut text = Text::new(source);
            text.justify = JustifyMethod::Full;
            let lines = text.wrap(width);
            let actual: Vec<_> = lines.iter().map(Text::plain).collect();
            assert_eq!(actual, expected, "{source:?} at width {width}");
            assert!(lines.iter().all(|line| line.cell_len() <= width));
            assert_eq!(text.plain(), source);
        }
    }

    #[test]
    fn full_justification_preserves_word_styles_and_shared_gap_links() {
        use crate::style::Attributes;

        let mut text = Text::new("red blue green yellow");
        text.set_style(Style::new().underline());
        text.justify = JustifyMethod::Full;
        text.stylize(0, 8, Style::new().bold().link("https://example.com/shared"));
        text.stylize(9, 14, Style::new().italic());
        let lines = text.wrap(15);
        assert_eq!(lines[0].plain(), "red blue  green");
        assert_eq!(lines[1].plain(), "yellow");
        assert_eq!(lines[0].style(), text.style());
        assert!(
            lines[0]
                .spans()
                .iter()
                .all(|span| span.end <= lines[0].plain().chars().count())
        );

        let segments = lines[0].render("");
        let same = segments.iter().find(|segment| segment.text == " ").unwrap();
        let shared = same.style.as_ref().unwrap();
        assert!(
            shared
                .attributes
                .contains(Attributes::BOLD | Attributes::UNDERLINE)
        );
        assert_eq!(shared.link.as_deref(), Some("https://example.com/shared"));

        let mixed = segments
            .iter()
            .find(|segment| segment.text == "  ")
            .unwrap();
        assert_eq!(mixed.style.as_ref(), Some(text.style()));
        let green = segments
            .iter()
            .find(|segment| segment.text == "green")
            .unwrap();
        assert!(
            green
                .style
                .as_ref()
                .unwrap()
                .attributes
                .contains(Attributes::ITALIC | Attributes::UNDERLINE)
        );
        assert!(green.style.as_ref().unwrap().link.is_none());
        assert!(
            lines[1].render("").iter().all(|segment| segment
                .style
                .as_ref()
                .unwrap()
                .link
                .is_none())
        );
    }

    #[test]
    fn full_justification_keeps_explicit_breaks_and_final_lines_natural() {
        let console = Console::builder().width(10).build();
        let text = Text::new("one two three\nshort line\na b c d e f\n");
        let options = ConsoleOptions {
            justify: Some(JustifyMethod::Full),
            ..console.options()
        };
        let plain: String = Renderable::render(&text, &console, &options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "one    two\nthree\nshort line\na b c d  e\nf\n");
    }

    #[test]
    fn full_justification_respects_no_wrap_overflow_and_height() {
        let console = Console::builder().width(12).build();
        let text = Text::new("one two three four five");
        let mut options = ConsoleOptions {
            justify: Some(JustifyMethod::Full),
            height: Some(1),
            ..console.options()
        };
        let render = |options: &ConsoleOptions| -> String {
            Renderable::render(&text, &console, options)
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect()
        };
        assert_eq!(render(&options), "one      two");
        options.height = None;
        options.no_wrap = Some(true);
        options.overflow = Some(OverflowMethod::Ellipsis);
        assert_eq!(render(&options), "one two t...");
        options.overflow = Some(OverflowMethod::Ignore);
        assert_eq!(render(&options), text.plain());
        options.max_width = 0;
        assert_eq!(render(&options), "");
    }

    #[test]
    fn tab_stops_use_cell_widths_and_preserve_span_offsets() {
        use crate::style::Attributes;

        for (source, expected) in [
            ("界\tz", "界  z"),
            ("e\u{301}\tz", "e\u{301}   z"),
            ("😀\tz", "😀  z"),
            ("界\tz\nabcd\tq", "界  z\nabcd    q"),
            ("a\tb\tc", "a   b   c"),
        ] {
            assert_eq!(Text::new(source).expand_tabs(4).plain(), expected);
        }

        let mut text = Text::new("界\tx");
        text.stylize(1, 2, Style::new().bold());
        text.stylize(2, 3, Style::new().italic().link("https://example.com/x"));
        let expanded = text.expand_tabs(4);
        assert_eq!(expanded.spans()[0], Span::new(1, 3, Style::new().bold()));
        let segments = expanded.render("");
        let spaces = segments
            .iter()
            .find(|segment| segment.text == "  ")
            .unwrap();
        assert!(
            spaces
                .style
                .as_ref()
                .unwrap()
                .attributes
                .contains(Attributes::BOLD)
        );
        let x = segments.iter().find(|segment| segment.text == "x").unwrap();
        assert!(
            x.style
                .as_ref()
                .unwrap()
                .attributes
                .contains(Attributes::ITALIC)
        );
        assert_eq!(
            x.style.as_ref().unwrap().link.as_deref(),
            Some("https://example.com/x")
        );
        assert_eq!(text.plain(), "界\tx");
    }

    #[test]
    fn test_renderable_text_wraps_with_styles_and_preserves_blank_lines() {
        let console = Console::builder().width(4).build();
        let mut text = Text::new("abcdef\n\nxy\n");
        text.stylize(0, 6, Style::new().bold().link("https://example.com"));
        let segments = Renderable::render(&text, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "abcd\nef\n\nxy\n");
        for segment in segments
            .iter()
            .filter(|segment| segment.text.contains(['a', 'e']))
        {
            let style = segment.style.as_ref().unwrap();
            assert_eq!(style.link.as_deref(), Some("https://example.com"));
            assert!(style.attributes.contains(crate::style::Attributes::BOLD));
        }
    }

    #[test]
    fn test_renderable_text_respects_overflow_and_justification() {
        let console = Console::builder().width(5).build();
        let text = Text::new("abcdefgh");
        let mut options = console.options();
        options.no_wrap = Some(true);
        options.overflow = Some(OverflowMethod::Ellipsis);
        let plain = |segments: Vec<Segment<'_>>| {
            segments
                .into_iter()
                .map(|segment| segment.text.into_owned())
                .collect::<String>()
        };
        assert_eq!(
            plain(Renderable::render(&text, &console, &options)),
            "ab..."
        );
        options.overflow = Some(OverflowMethod::Ignore);
        assert_eq!(
            plain(Renderable::render(&text, &console, &options)),
            "abcdefgh"
        );

        options.justify = Some(JustifyMethod::Right);
        let short = Text::new("界");
        assert_eq!(
            plain(Renderable::render(&short, &console, &options)),
            "   界"
        );
        assert_eq!(
            Renderable::render(&text, &console, &options.update_width(0)),
            Vec::<Segment<'_>>::new()
        );
        assert_eq!(
            Renderable::render(&text, &console, &options.update_height(0)),
            Vec::<Segment<'_>>::new()
        );
    }

    #[test]
    fn test_renderable_justification_preserves_base_style_and_span_overrides() {
        let console = Console::builder().width(6).build();
        let base = Style::parse("bold red")
            .unwrap()
            .link("https://example.com");
        let override_style = Style::parse("not bold blue").unwrap();
        for justify in [JustifyMethod::Right, JustifyMethod::Center] {
            let mut text = Text::styled("AB", base.clone());
            text.stylize(1, 2, override_style.clone());
            let mut options = console.options();
            options.justify = Some(justify);
            let segments = Renderable::render(&text, &console, &options);
            let first = segments
                .iter()
                .find(|segment| segment.text.contains('A'))
                .unwrap();
            let second = segments
                .iter()
                .find(|segment| segment.text.contains('B'))
                .unwrap();
            assert_eq!(first.style.as_ref(), Some(&base));
            assert_eq!(second.style, Some(base.combine(&override_style)));
            assert_eq!(segments.iter().map(Segment::cell_length).sum::<usize>(), 6);

            text.no_wrap = true;
            text.overflow = OverflowMethod::Ellipsis;
            text.end = "!".to_string();
            text.tab_size = 3;
            text.pad(6, justify);
            assert_eq!(text.style(), &base);
            assert!(text.no_wrap);
            assert_eq!(text.overflow, OverflowMethod::Ellipsis);
            assert_eq!(text.end, "!");
            assert_eq!(text.tab_size, 3);
        }
    }

    #[test]
    fn test_text_inside_layout_wraps_instead_of_losing_content() {
        use crate::renderables::Layout;
        let console = Console::builder().width(4).height(3).build();
        let layout = Layout::from_renderable(Text::new("abcdefghij"));
        let segments = Renderable::render(&layout, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "abcd\nefgh\nij  ");
    }

    #[test]
    fn test_renderable_text_scrolls_unless_height_is_explicit() {
        let console = Console::builder().width(4).height(2).build();
        let text = Text::new("a\nb\nc");
        let options = console.options();
        let segments = Renderable::render(&text, &console, &options);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "a\nb\nc");
        let segments = Renderable::render(&text, &console, &options.update_height(2));
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "a\nb");
    }

    #[test]
    fn flow_prefix_terminates_retained_blank_rows_without_adding_natural_rows() {
        let console = Console::builder().width(12).build();
        for (source, height, expected) in [
            ("a\n\nhidden", 2, "a\n\n"),
            ("\n\nhidden", 2, "\n\n"),
            ("a\nb\n\n", 3, "a\nb\n\n"),
            ("a\n\n", 2, "a\n\n"),
            ("a\n", 2, "a\n"),
            ("", 1, ""),
            ("tail", 1, "tail"),
            ("a\nb\nc", 2, "a\nb"),
        ] {
            let text = Text::new(source);
            let actual: String = Renderable::render(
                &text,
                &console,
                &console.options().update_height_limit(height),
            )
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
            assert_eq!(actual, expected, "{source:?} at {height} rows");
        }
        let legacy: String = Renderable::render(
            &Text::new("a\n\nhidden"),
            &console,
            &console.options().update_height(2),
        )
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
        assert_eq!(legacy, "a\n");

        let mut wide = Text::new("界");
        wide.no_wrap = true;
        wide.overflow = OverflowMethod::Crop;
        let options = console.options().update_width(1).update_height_limit(1);
        let first = Renderable::render(&wide, &console, &options);
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].text, " ");
        wide.append("\nhidden");
        let cropped: String = Renderable::render(&wide, &console, &options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(cropped, " ");
    }

    #[test]
    fn test_text_new() {
        let text = Text::new("hello");
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.len(), 5);
        assert!(!text.is_empty());
    }

    #[test]
    fn test_text_styled() {
        let style = Style::new().bold();
        let text = Text::styled("hello", style);
        assert_eq!(text.spans().len(), 1);
        assert_eq!(text.spans()[0].start, 0);
        assert_eq!(text.spans()[0].end, 5);
    }

    #[test]
    fn test_text_append() {
        let mut text = Text::new("hello");
        text.append(" world");
        assert_eq!(text.plain(), "hello world");
        assert_eq!(text.len(), 11);
    }

    #[test]
    fn test_text_append_styled() {
        let mut text = Text::new("hello ");
        text.append_styled("world", Style::new().bold());
        assert_eq!(text.plain(), "hello world");
        assert_eq!(text.spans().len(), 1);
        assert_eq!(text.spans()[0].start, 6);
        assert_eq!(text.spans()[0].end, 11);
    }

    #[test]
    fn test_text_slice() {
        let mut text = Text::new("hello world");
        text.stylize(0, 5, Style::new().bold());
        text.stylize(6, 11, Style::new().italic());

        let slice = text.slice(3, 8);
        assert_eq!(slice.plain(), "lo wo");
        assert_eq!(slice.len(), 5);
        // Should have adjusted spans
        assert_eq!(slice.spans().len(), 2);
    }

    #[test]
    fn test_text_split_lines() {
        let text = Text::new("line1\nline2\nline3");
        let lines = text.split_lines();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].plain(), "line1");
        assert_eq!(lines[1].plain(), "line2");
        assert_eq!(lines[2].plain(), "line3");
    }

    #[test]
    fn test_text_divide() {
        let text = Text::new("hello world");
        let parts = text.divide(&[5]);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].plain(), "hello");
        assert_eq!(parts[1].plain(), " world");
    }

    #[test]
    fn test_text_expand_tabs() {
        let text = Text::new("a\tb");
        let expanded = text.expand_tabs(8);
        assert_eq!(expanded.plain(), "a       b");
    }

    #[test]
    fn test_text_truncate() {
        let mut text = Text::new("hello world");
        text.truncate(8, OverflowMethod::Ellipsis, false);
        assert_eq!(text.plain(), "hello...");
    }

    #[test]
    fn test_text_truncate_ellipsis_small_width_respects_cells() {
        let mut text = Text::new("日本");
        text.truncate(1, OverflowMethod::Ellipsis, false);
        assert!(
            text.cell_len() <= 1,
            "truncate should respect cell width for small max"
        );
    }

    #[test]
    fn test_text_pad() {
        let mut text = Text::new("hi");
        text.pad(5, JustifyMethod::Center);
        assert_eq!(text.cell_len(), 5);
    }

    #[test]
    fn test_text_strip() {
        let text = Text::new("  hello  ");
        let stripped = text.strip();
        assert_eq!(stripped.plain(), "hello");
    }

    #[test]
    fn test_text_render() {
        let mut text = Text::new("hello world");
        text.stylize(0, 5, Style::new().bold());

        let segments = text.render("");
        assert!(segments.len() >= 2);
    }

    #[test]
    fn test_text_add() {
        let a = Text::new("hello ");
        let b = Text::new("world");
        let combined = a + b;
        assert_eq!(combined.plain(), "hello world");
    }

    #[test]
    fn test_span_split() {
        let span = Span::new(0, 10, Style::new().bold());
        let (left, right) = span.split(5);
        assert_eq!(left.start, 0);
        assert_eq!(left.end, 5);
        assert_eq!(right.start, 5);
        assert_eq!(right.end, 10);
    }

    #[test]
    fn test_span_move_right() {
        let span = Span::new(0, 5, Style::new().bold());
        let moved = span.move_right(10, 20);
        assert_eq!(moved.start, 10);
        assert_eq!(moved.end, 15);
    }

    #[test]
    fn test_cell_len_cjk() {
        let text = Text::new("Hello\u{4e2d}\u{6587}");
        // "Hello" = 5 cells, "中文" = 4 cells (2 chars * 2 cells each)
        assert_eq!(text.cell_len(), 9);
    }

    #[test]
    fn test_assemble() {
        let text = Text::assemble(&[("hello ", None), ("world", Some(Style::new().bold()))]);
        assert_eq!(text.plain(), "hello world");
        assert_eq!(text.spans().len(), 1);
    }

    // ============================================================
    // Additional tests for comprehensive coverage (rich_rust-zca)
    // ============================================================

    // --- Text Construction Tests ---

    #[test]
    fn test_text_from_str() {
        let text: Text = "hello".into();
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.len(), 5);
    }

    #[test]
    fn test_text_from_string() {
        let text: Text = String::from("hello").into();
        assert_eq!(text.plain(), "hello");
        assert_eq!(text.len(), 5);
    }

    #[test]
    fn test_text_empty() {
        let text = Text::new("");
        assert!(text.is_empty());
        assert_eq!(text.len(), 0);
        assert_eq!(text.plain(), "");
    }

    #[test]
    fn test_text_styled_empty() {
        let text = Text::styled("", Style::new().bold());
        assert!(text.is_empty());
        // Empty styled text should have no spans
        assert_eq!(text.spans().len(), 0);
    }

    // --- Overlapping Spans Tests ---

    #[test]
    fn test_overlapping_spans() {
        let mut text = Text::new("hello world");
        // First span: bold for "hello world"
        text.stylize(0, 11, Style::new().bold());
        // Second span: italic for "llo wor" (overlapping)
        text.stylize(2, 9, Style::new().italic());

        assert_eq!(text.spans().len(), 2);
        // Both spans should be stored
        let segments = text.render("");
        // Should render with combined styles where spans overlap
        assert_ne!(segments.len(), 0);
    }

    #[test]
    fn test_adjacent_spans() {
        let mut text = Text::new("helloworld");
        // Adjacent spans: "hello" bold, "world" italic
        text.stylize(0, 5, Style::new().bold());
        text.stylize(5, 10, Style::new().italic());

        assert_eq!(text.spans().len(), 2);
        let segments = text.render("");
        // Should have at least 2 segments with different styles
        assert!(segments.len() >= 2);
    }

    #[test]
    fn test_nested_spans() {
        let mut text = Text::new("hello world");
        // Outer: entire text bold
        text.stylize(0, 11, Style::new().bold());
        // Inner: "world" also red
        text.stylize(6, 11, Style::new().color_str("red").unwrap_or_default());

        let segments = text.render("");
        // "hello " should be bold only, "world" should be bold+red
        assert_ne!(segments.len(), 0);
    }

    // --- Text Rendering Tests ---

    #[test]
    fn test_render_empty() {
        let text = Text::new("");
        let segments = text.render("");
        assert_eq!(segments.len(), 0);
    }

    #[test]
    fn test_render_with_end() {
        let text = Text::new("hello");
        let segments = text.render("\n");
        // Should have text segment + end segment
        assert!(segments.len() >= 2);
        assert_eq!(segments.last().unwrap().text, "\n");
    }

    #[test]
    fn test_render_base_style() {
        let mut text = Text::new("hello");
        text.set_style(Style::new().bold());
        let segments = text.render("");
        // Base style should be applied
        assert_ne!(segments.len(), 0);
        let style = segments[0].style.as_ref().unwrap();
        assert!(style.attributes.contains(crate::style::Attributes::BOLD));
    }

    // --- Text Division Tests (CRITICAL) ---

    #[test]
    fn overlapping_spans_follow_application_order_across_boundaries() {
        let red = Style::parse("red").unwrap();
        let green = Style::parse("green").unwrap();
        let blue = Style::parse("blue").unwrap();
        let mut text = Text::new("aβcd");
        text.stylize(1, 3, green.clone());
        text.stylize(0, 2, red.clone());
        text.stylize_before(2, usize::MAX, blue.clone());
        let rendered = text.render("");
        let runs: Vec<_> = rendered
            .iter()
            .map(|s| (s.text.as_ref(), s.style.as_ref()))
            .collect();
        assert_eq!(
            runs,
            [
                ("a", Some(&red)),
                ("β", Some(&red)),
                ("c", Some(&green)),
                ("d", Some(&blue))
            ]
        );
    }

    #[test]
    fn test_divide_with_span_crossing_boundary() {
        let mut text = Text::new("hello world");
        // Span covers "lo wor" (positions 3-9)
        text.stylize(3, 9, Style::new().bold());

        // Divide at position 5 (between "hello" and " world")
        let parts = text.divide(&[5]);

        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].plain(), "hello");
        assert_eq!(parts[1].plain(), " world");

        // First part should have span for "lo" (original 3-5 → adjusted to 3-5)
        assert_eq!(parts[0].spans().len(), 1);
        assert_eq!(parts[0].spans()[0].start, 3);
        assert_eq!(parts[0].spans()[0].end, 5);

        // Second part should have span for " wor" (original 5-9 → adjusted to 0-4)
        assert_eq!(parts[1].spans().len(), 1);
        assert_eq!(parts[1].spans()[0].start, 0);
        assert_eq!(parts[1].spans()[0].end, 4);
    }

    #[test]
    fn test_divide_span_starts_at_cut() {
        let mut text = Text::new("hello world");
        // Span starts exactly at position 5
        text.stylize(5, 11, Style::new().bold());

        let parts = text.divide(&[5]);

        assert_eq!(parts[0].spans().len(), 0); // No span in first part
        assert_eq!(parts[1].spans().len(), 1); // Span in second part
        assert_eq!(parts[1].spans()[0].start, 0);
        assert_eq!(parts[1].spans()[0].end, 6);
    }

    #[test]
    fn test_divide_span_ends_at_cut() {
        let mut text = Text::new("hello world");
        // Span ends exactly at position 5
        text.stylize(0, 5, Style::new().bold());

        let parts = text.divide(&[5]);

        assert_eq!(parts[0].spans().len(), 1); // Span in first part
        assert_eq!(parts[0].spans()[0].start, 0);
        assert_eq!(parts[0].spans()[0].end, 5);
        assert_eq!(parts[1].spans().len(), 0); // No span in second part
    }

    #[test]
    fn test_divide_multiple_spans() {
        let mut text = Text::new("hello world!");
        text.stylize(0, 5, Style::new().bold()); // "hello"
        text.stylize(6, 11, Style::new().italic()); // "world"

        let parts = text.divide(&[6]);

        assert_eq!(parts[0].plain(), "hello ");
        assert_eq!(parts[1].plain(), "world!");

        // First part has "hello" span
        assert_eq!(parts[0].spans().len(), 1);
        // Second part has "world" span (adjusted)
        assert_eq!(parts[1].spans().len(), 1);
        assert_eq!(parts[1].spans()[0].start, 0);
        assert_eq!(parts[1].spans()[0].end, 5);
    }

    #[test]
    fn test_divide_empty_offsets() {
        let text = Text::new("hello");
        let parts = text.divide(&[]);
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].plain(), "hello");
    }

    #[test]
    fn test_divide_multiple_cuts() {
        let text = Text::new("hello world!");
        let parts = text.divide(&[5, 6, 11]);

        assert_eq!(parts.len(), 4);
        assert_eq!(parts[0].plain(), "hello");
        assert_eq!(parts[1].plain(), " ");
        assert_eq!(parts[2].plain(), "world");
        assert_eq!(parts[3].plain(), "!");
    }

    #[test]
    fn test_divide_cut_at_end() {
        let text = Text::new("hello");
        let parts = text.divide(&[5]);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].plain(), "hello");
        assert_eq!(parts[1].plain(), "");
    }

    #[test]
    fn test_divide_cut_beyond_length() {
        let text = Text::new("hello");
        let parts = text.divide(&[10]);
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].plain(), "hello");
        assert_eq!(parts[1].plain(), "");
    }

    // --- Text Wrapping Tests ---

    #[test]
    fn test_wrap_basic() {
        let text = Text::new("hello world foo bar");
        let lines = text.wrap(10);
        // Should wrap at word boundaries
        assert!(lines.len() >= 2);
        for line in &lines {
            assert!(line.cell_len() <= 10);
        }
    }

    #[test]
    fn test_wrap_preserves_break_space() {
        let text = Text::new("a b");
        let lines = text.wrap(2);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].plain(), "a ");
        assert_eq!(lines[1].plain(), "b");
    }

    #[test]
    fn wrap_does_not_charge_skipped_whitespace_to_the_next_line() {
        // Independently rendered with Python Rich 13.9.4 Text.wrap.
        for (source, width, expected) in [
            ("a   bc", 2, vec!["a ", "bc"]),
            ("a     bcd", 3, vec!["a  ", "bcd"]),
            ("a    bcde", 3, vec!["a  ", "bcd", "e"]),
            ("a    e\u{301}x", 2, vec!["a ", "e\u{301}x"]),
            ("a    界x", 3, vec!["a  ", "界x"]),
            ("a      b c", 3, vec!["a  ", "b c"]),
        ] {
            let text = Text::new(source);
            let lines = text.wrap(width);
            assert_eq!(
                lines.iter().map(Text::plain).collect::<Vec<_>>(),
                expected,
                "{source:?} at width {width}"
            );
            assert!(lines.iter().all(|line| line.cell_len() <= width));
            assert_eq!(text.plain(), source);
        }
    }

    #[test]
    fn literal_folding_preserves_styled_spaces_and_combining_marks() {
        let source = "a     b";
        let mut text = Text::new(source);
        let prose = text.wrap(3);
        assert_eq!(
            prose.iter().map(Text::plain).collect::<Vec<_>>(),
            ["a  ", "b"]
        );
        text.preserve_whitespace = true;
        let literal = text.wrap(3);
        assert_eq!(
            literal.iter().map(Text::plain).collect::<Vec<_>>(),
            ["a  ", "   ", "b"]
        );

        let style = Style::new().link("https://example.org/literal");
        let mut text = Text::styled("界\u{301} \u{301}ab", style.clone());
        text.preserve_whitespace = true;
        for (width, expected) in [
            (1, vec![" \u{301}", " \u{301}", "a", "b"]),
            (2, vec!["界\u{301}", " \u{301}", "ab"]),
            (3, vec!["界\u{301} \u{301}", "ab"]),
        ] {
            let lines = text.wrap(width);
            assert_eq!(lines.iter().map(Text::plain).collect::<Vec<_>>(), expected);
            for line in lines {
                assert!(line.cell_len() <= width);
                assert!(
                    line.render("")
                        .iter()
                        .all(|seg| seg.style.as_ref() == Some(&style))
                );
            }
        }
    }

    #[test]
    fn wrapped_rows_keep_source_spans_across_multibyte_gaps_and_replacements() {
        let mut text = Text::styled("é\u{2002}\u{2002}界\u{301}xy", Style::new().italic());
        text.stylize(3, 7, Style::new().bold());
        text.stylize(1, 5, Style::new().link("https://example.org"));
        text.stylize(0, 4, Style::new().underline());
        let rows = text.wrap(2);
        assert_eq!(rows, [text.slice(0, 2), text.slice(3, 5), text.slice(5, 7)]);

        text.preserve_whitespace = true;
        let mut replaced = text.slice(3, 5);
        replaced.plain = " \u{301}".to_owned();
        let rows = text.wrap(1);
        assert_eq!(
            rows,
            [
                text.slice(0, 1),
                text.slice(1, 2),
                text.slice(2, 3),
                replaced,
                text.slice(5, 6),
                text.slice(6, 7),
            ]
        );
    }

    #[test]
    fn test_wrap_long_word() {
        let text = Text::new("supercalifragilistic");
        let lines = text.wrap(10);
        // Should break the long word
        assert!(lines.len() >= 2);
        for line in &lines {
            assert!(line.cell_len() <= 10);
        }
    }

    #[test]
    fn test_wrap_zero_width() {
        let text = Text::new("hello");
        let lines = text.wrap(0);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].plain(), "");
    }

    #[test]
    fn test_wrap_no_wrap_flag() {
        let mut text = Text::new("hello world this is long");
        text.no_wrap = true;
        let lines = text.wrap(10);
        // Should return original text without wrapping
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].plain(), "hello world this is long");
    }

    #[test]
    fn test_wrap_fits_width() {
        let text = Text::new("hello");
        let lines = text.wrap(20);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].plain(), "hello");
    }

    #[test]
    fn explicit_line_breaks_survive_wrapping_at_any_width() {
        let mut text = Text::new("one\n\n界\n");
        text.stylize(5, 6, Style::new().bold());
        for (width, no_wrap) in [(80, false), (2, true)] {
            text.no_wrap = no_wrap;
            let lines = text.wrap(width);
            assert_eq!(
                lines.iter().map(Text::plain).collect::<Vec<_>>(),
                ["one", "", "界", ""]
            );
            assert_eq!(lines[2].spans()[0].start, 0);
            assert_eq!(lines[2].spans()[0].end, 1);
        }
    }

    #[test]
    fn test_wrap_with_wide_chars() {
        let text = Text::new("你好世界"); // 8 cells (4 chars * 2 cells each)
        let lines = text.wrap(6);
        // Should wrap CJK characters correctly
        assert!(lines.len() >= 2);
    }

    #[test]
    fn test_wrap_preserves_spans() {
        let mut text = Text::new("hello world");
        text.stylize(0, 5, Style::new().bold());
        let lines = text.wrap(6);
        // First line should contain span
        assert_ne!(lines[0].spans().len(), 0);
    }

    #[test]
    fn crop_and_ellipsis_wrap_fitting_words_and_keep_later_words() {
        for overflow in [OverflowMethod::Crop, OverflowMethod::Ellipsis] {
            for (source, width, expected) in [
                (
                    "hello world this is too long",
                    10,
                    vec!["hello ", "world this", "is too ", "long"],
                ),
                ("a       bc", 5, vec!["a    ", "bc"]),
                ("     ", 3, vec!["   "]),
                ("one\n\n界界 z", 4, vec!["one", "", "界界", "z"]),
                ("ab e\u{301} cd", 4, vec!["ab e\u{301}", "cd"]),
            ] {
                let mut text = Text::new(source);
                text.overflow = overflow;
                let rows = text.wrap(width);
                assert_eq!(rows.iter().map(Text::plain).collect::<Vec<_>>(), expected);
            }
            let mut text = Text::new("one abcdefghijkl two");
            text.overflow = overflow;
            text.stylize(17, 20, Style::new().bold().link("https://example.com"));
            let rows = text.wrap(5);
            let middle = if overflow == OverflowMethod::Crop {
                "abcde"
            } else {
                "ab..."
            };
            assert_eq!(
                rows.iter().map(Text::plain).collect::<Vec<_>>(),
                ["one ", middle, "two"]
            );
            assert_eq!(
                rows[2].spans()[0],
                Span::new(0, 3, text.spans()[0].style.clone())
            );
        }
    }

    #[test]
    fn test_wrap_overflow_ellipsis_narrow_respects_cells() {
        let mut text = Text::new("你");
        text.overflow = OverflowMethod::Ellipsis;
        let lines = text.wrap(1);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].cell_len() <= 1);
    }

    // --- Justification Tests ---

    #[test]
    fn test_pad_left() {
        let mut text = Text::new("hi");
        text.pad(5, JustifyMethod::Left);
        assert_eq!(text.cell_len(), 5);
        assert_eq!(text.plain(), "hi   ");
    }

    #[test]
    fn test_pad_right() {
        let mut text = Text::new("hi");
        text.pad(5, JustifyMethod::Right);
        assert_eq!(text.cell_len(), 5);
        assert_eq!(text.plain(), "   hi");
    }

    #[test]
    fn test_pad_center() {
        let mut text = Text::new("hi");
        text.pad(6, JustifyMethod::Center);
        assert_eq!(text.cell_len(), 6);
        assert_eq!(text.plain(), "  hi  ");
    }

    #[test]
    fn test_pad_full() {
        let mut text = Text::new("hi");
        text.pad(5, JustifyMethod::Full);
        // Full justify just right-pads for single text
        assert_eq!(text.cell_len(), 5);
    }

    #[test]
    fn test_pad_already_wide() {
        let mut text = Text::new("hello");
        text.pad(3, JustifyMethod::Center);
        // Should not change if already wider
        assert_eq!(text.plain(), "hello");
    }

    // --- Slice Tests ---

    #[test]
    fn test_slice_empty_range() {
        let text = Text::new("hello");
        let slice = text.slice(3, 3);
        assert!(slice.is_empty());
    }

    #[test]
    fn test_slice_out_of_bounds() {
        let text = Text::new("hello");
        let slice = text.slice(10, 20);
        assert!(slice.is_empty());
    }

    #[test]
    fn test_slice_reversed_range() {
        let text = Text::new("hello");
        let slice = text.slice(4, 2);
        // Should handle reversed range gracefully
        assert!(slice.is_empty());
    }

    #[test]
    fn test_slice_preserves_span() {
        let mut text = Text::new("hello world");
        text.stylize(0, 5, Style::new().bold());
        let slice = text.slice(0, 3);
        assert_eq!(slice.plain(), "hel");
        assert_eq!(slice.spans().len(), 1);
        assert_eq!(slice.spans()[0].start, 0);
        assert_eq!(slice.spans()[0].end, 3);
    }

    // --- Span Helper Tests ---

    #[test]
    fn test_span_is_empty() {
        let empty = Span::new(5, 5, Style::new());
        assert!(empty.is_empty());

        let non_empty = Span::new(0, 5, Style::new());
        assert!(!non_empty.is_empty());
    }

    #[test]
    fn test_span_len() {
        let span = Span::new(3, 10, Style::new());
        assert_eq!(span.len(), 7);
    }

    #[test]
    fn test_span_adjust() {
        let span = Span::new(10, 15, Style::new());
        let adjusted = span.adjust(5);
        assert_eq!(adjusted.start, 5);
        assert_eq!(adjusted.end, 10);
    }

    #[test]
    fn test_span_new_swaps_if_needed() {
        // If start > end, they should be swapped
        let span = Span::new(10, 5, Style::new());
        assert_eq!(span.start, 5);
        assert_eq!(span.end, 10);
    }

    // --- Tab Expansion Tests ---

    #[test]
    fn test_expand_tabs_multiple() {
        let text = Text::new("a\tb\tc");
        let expanded = text.expand_tabs(4);
        // Each tab expands to fill to next multiple of 4
        assert!(!expanded.plain().contains('\t'));
    }

    #[test]
    fn test_expand_tabs_preserves_spans() {
        let mut text = Text::new("a\tb");
        text.stylize(0, 1, Style::new().bold()); // Just "a"
        let expanded = text.expand_tabs(4);
        // Span should still exist
        assert_ne!(expanded.spans().len(), 0);
    }

    #[test]
    fn test_expand_tabs_zero_size() {
        let text = Text::new("a\tb");
        let expanded = text.expand_tabs(0);
        // Should return unchanged
        assert_eq!(expanded.plain(), "a\tb");
    }

    // --- Other Tests ---

    #[test]
    fn test_text_display() {
        let text = Text::new("hello");
        assert_eq!(format!("{text}"), "hello");
    }

    #[test]
    fn test_text_equality() {
        let a = Text::new("hello");
        let b = Text::new("hello");
        assert_eq!(a, b);

        let c = Text::new("world");
        assert_ne!(a, c);
    }

    #[test]
    fn test_text_add_assign() {
        let mut text = Text::new("hello ");
        text += Text::new("world");
        assert_eq!(text.plain(), "hello world");
    }

    #[test]
    fn test_stylize_all() {
        let mut text = Text::new("hello");
        text.stylize_all(Style::new().bold());
        assert_eq!(text.spans().len(), 1);
        assert_eq!(text.spans()[0].start, 0);
        assert_eq!(text.spans()[0].end, 5);
    }

    #[test]
    fn test_stylize_clamps() {
        let mut text = Text::new("hello");
        // Stylize beyond text length - should clamp
        text.stylize(3, 100, Style::new().bold());
        assert_eq!(text.spans().len(), 1);
        assert_eq!(text.spans()[0].end, 5); // Clamped to text length
    }

    #[test]
    fn test_to_lowercase() {
        let text = Text::new("Hello WORLD");
        let lower = text.to_lowercase();
        assert_eq!(lower.plain(), "hello world");
    }

    #[test]
    fn test_to_uppercase() {
        let text = Text::new("Hello World");
        let upper = text.to_uppercase();
        assert_eq!(upper.plain(), "HELLO WORLD");
    }

    #[test]
    fn test_to_uppercase_updates_length_and_clamps_spans() {
        let mut text = Text::new("ß");
        text.stylize_all(Style::new().bold());

        let upper = text.to_uppercase();

        assert_eq!(upper.plain(), "SS");
        assert_eq!(upper.len(), 2);
        assert!(upper.spans().iter().all(|span| span.end <= upper.len()));
    }

    #[test]
    fn test_to_uppercase_remaps_spans_for_expansion() {
        let mut text = Text::new("aßb");
        text.stylize(1, 2, Style::new().bold());

        let upper = text.to_uppercase();

        assert_eq!(upper.plain(), "ASSB");
        assert_eq!(upper.spans().len(), 1);
        assert_eq!(upper.spans()[0].start, 1);
        assert_eq!(upper.spans()[0].end, 3);
    }

    #[test]
    fn test_append_text_merges_spans() {
        let mut a = Text::new("hello");
        a.stylize(0, 5, Style::new().bold());

        let mut b = Text::new("world");
        b.stylize(0, 5, Style::new().italic());

        a.append_text(&b);

        assert_eq!(a.plain(), "helloworld");
        assert_eq!(a.spans().len(), 2);
        // Second span should be offset
        assert_eq!(a.spans()[1].start, 5);
        assert_eq!(a.spans()[1].end, 10);
    }

    #[test]
    fn composed_text_retains_base_links_and_nested_overrides() {
        let outer = Style::parse("bold on green").unwrap();
        let inner = Style::parse("italic red")
            .unwrap()
            .link("https://example.org");
        let child = Text::from_ansi_with_options(
            "a\x1b[22;34m界",
            &FromAnsiOptions {
                style: inner.clone(),
                ..FromAnsiOptions::default()
            },
        );
        let mut text = Text::new("左");
        text.set_style(outer.clone());
        text += child;
        text.append("右");
        let segments = text.render("");
        assert_eq!(
            segments.iter().map(|s| s.text.as_ref()).collect::<Vec<_>>(),
            ["左", "a", "界", "右"]
        );
        assert_eq!(segments[0].style.as_ref(), Some(&outer));
        let combined = outer.combine(&inner);
        assert_eq!(segments[1].style.as_ref(), Some(&combined));
        let sgr = Style::parse("not dim not bold color(4)").unwrap();
        assert_eq!(segments[2].style.as_ref(), Some(&combined.combine(&sgr)));
        assert_eq!(segments[3].style.as_ref(), Some(&outer));
    }

    #[test]
    fn join_inherits_separator_options_and_keeps_overlays_local() {
        let base = Style::new().italic();
        let mut separator = Text::new("|");
        separator.set_style(base.clone());
        separator.stylize_all(Style::new().bold());
        separator.end = "!".to_string();
        separator.tab_size = 3;
        separator.justify = JustifyMethod::Right;
        separator.overflow = OverflowMethod::Ellipsis;
        separator.no_wrap = true;

        let mut child = Text::new("文");
        let link = Style::new().link("https://example.org");
        child.set_style(link.clone());
        let joined = separator.join([&child, &Text::new("x")]);
        let segments = joined.render("");
        assert_eq!(joined.plain(), "文|x");
        assert_eq!(segments[0].style.as_ref(), Some(&base.combine(&link)));
        assert_eq!(segments[1].style.as_ref(), Some(&base.clone().bold()));
        assert_eq!(segments[2].style.as_ref(), Some(&base));
        for result in [joined, separator.join([])] {
            assert_eq!(result.style(), &base);
            assert_eq!(result.end, "!");
            assert_eq!(result.tab_size, 3);
            assert_eq!(result.justify, JustifyMethod::Right);
            assert_eq!(result.overflow, OverflowMethod::Ellipsis);
            assert!(result.no_wrap);
        }
    }

    #[test]
    fn test_highlight_regex() {
        let mut text = Text::new("hello world hello");
        text.highlight_regex("hello", &Style::new().bold()).unwrap();
        // Should have 2 spans for the two "hello" matches
        assert_eq!(text.spans().len(), 2);
    }

    #[test]
    fn test_highlight_words() {
        let mut text = Text::new("Hello World HELLO");
        text.highlight_words(&["hello"], &Style::new().bold(), false);
        // Case insensitive - should find 2 matches
        assert_eq!(text.spans().len(), 2);
    }

    #[test]
    fn test_highlight_words_empty_word_ignored() {
        let mut text = Text::new("Hello");
        text.highlight_words(&[""], &Style::new().bold(), false);
        assert_eq!(text.spans().len(), 0);
    }

    #[test]
    fn test_highlight_words_case_insensitive_unicode() {
        let mut text = Text::new("Ångström ångström");
        text.highlight_words(&["ÅNGSTRÖM"], &Style::new().bold(), false);
        assert_eq!(text.spans().len(), 2);
    }

    #[test]
    fn test_split_lines_empty() {
        let text = Text::new("");
        let lines = text.split_lines();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].is_empty());
    }

    #[test]
    fn test_split_lines_trailing_newline() {
        let text = Text::new("hello\n");
        let lines = text.split_lines();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].plain(), "hello");
        assert_eq!(lines[1].plain(), "");
    }

    #[test]
    fn split_literal_separator_preserves_empty_fields_and_trailing_policy() {
        let text = Text::new("::a::::b::");
        // These four modes match Python Rich 13.9.4 Text.split.
        for (include_separator, allow_blank, expected) in [
            (false, false, vec!["", "a", "", "b"]),
            (false, true, vec!["", "a", "", "b", ""]),
            (true, false, vec!["::", "a::", "::", "b::"]),
            (true, true, vec!["::", "a::", "::", "b::", ""]),
        ] {
            let pieces = text.split_with_options(
                "::",
                SplitOptions {
                    include_separator,
                    allow_blank,
                },
            );
            assert_eq!(pieces.iter().map(Text::plain).collect::<Vec<_>>(), expected);
        }
        for (source, separator, expected) in [
            ("", ".", vec![""]),
            (".", ".", vec![""]),
            ("a.b", "[.]", vec!["a.b"]),
            ("x[.]y", "[.]", vec!["x", "y"]),
            ("ababa", "aba", vec!["", "ba"]),
        ] {
            let pieces = Text::new(source).split(separator);
            assert_eq!(pieces.iter().map(Text::plain).collect::<Vec<_>>(), expected);
        }
    }

    #[test]
    fn split_keeps_unicode_styles_and_options_on_each_piece() {
        let mut text = Text::new("A界·e\u{301}界·");
        text.set_style(Style::new().italic());
        text.end = "!".into();
        let bold = Style::new().bold();
        let link = Style::new().link("https://example.org");
        text.stylize(2, 7, bold.clone());
        text.stylize(1, 5, link.clone());
        // Plain text and span offsets from Python Rich 13.9.4.
        for (include_separator, expected) in [
            (
                false,
                [
                    ("A", vec![]),
                    (
                        "e\u{301}",
                        vec![Span::new(0, 2, bold.clone()), Span::new(0, 2, link.clone())],
                    ),
                    ("", vec![]),
                ],
            ),
            (
                true,
                [
                    (
                        "A界·",
                        vec![Span::new(2, 3, bold.clone()), Span::new(1, 3, link.clone())],
                    ),
                    (
                        "e\u{301}界·",
                        vec![Span::new(0, 4, bold), Span::new(0, 2, link)],
                    ),
                    ("", vec![]),
                ],
            ),
        ] {
            let parts = text.split_with_options(
                "界·",
                SplitOptions {
                    include_separator,
                    allow_blank: true,
                },
            );
            assert_eq!(parts.len(), expected.len());
            for (part, (plain, spans)) in parts.iter().zip(expected) {
                assert_eq!(part.plain(), plain);
                assert_eq!(part.spans(), spans);
                assert_eq!(part.style(), text.style());
                assert_eq!(part.end, "!");
            }
        }
    }

    #[test]
    #[should_panic(expected = "separator must not be empty")]
    fn split_rejects_an_empty_separator() {
        let _ = Text::new("").split("");
    }

    #[test]
    fn divide_handles_duplicate_extreme_and_backwards_offsets() {
        let mut text = Text::new("文e\u{301}A");
        text.tab_size = 3;
        text.set_style(Style::new().italic());
        text.stylize(1, 4, Style::new().link("https://example.org"));
        for (offsets, ranges) in [
            (
                [0, 0, 2, usize::MAX],
                [(0, 0), (0, 0), (0, 2), (2, 4), (4, 4)],
            ),
            (
                [2, 1, 1, usize::MAX],
                [(0, 2), (2, 2), (1, 1), (1, 4), (4, 4)],
            ),
        ] {
            let pieces = text.divide(&offsets);
            assert_eq!(pieces.len(), ranges.len());
            for (piece, (start, end)) in pieces.iter().zip(ranges) {
                let expected = text.slice(start, end);
                assert_eq!(piece.plain(), expected.plain());
                assert_eq!(piece.spans(), expected.spans());
                assert_eq!(piece.style(), text.style());
                assert_eq!(piece.tab_size, 3);
            }
        }
    }

    #[test]
    fn split_lines_preserves_ordered_overlaps_and_options_across_empty_rows() {
        let mut text = Text::styled("\nA界\n\n👩\u{200d}💻Z\n", Style::new().italic());
        text.justify = JustifyMethod::Right;
        text.overflow = OverflowMethod::Ellipsis;
        text.no_wrap = true;
        text.preserve_whitespace = true;
        text.tab_size = 3;
        text.end = "!".to_owned();
        // Apply later offsets first, then overlaps, including a newline-only
        // span. Sorting by offset would change the visible style precedence.
        text.stylize(6, 9, Style::new().bold());
        text.stylize(2, 7, Style::new().link("https://example.org"));
        text.stylize(3, 5, Style::new().underline());
        text.stylize_all(Style::new().dim());

        let lines = text.split_lines();
        let ranges = [(0, 0), (1, 3), (4, 4), (5, 9), (10, 10)];
        assert_eq!(lines.len(), ranges.len());
        for (line, (start, end)) in lines.iter().zip(ranges) {
            let slice = text.slice(start, end);
            assert_eq!(line.plain(), slice.plain());
            assert_eq!(line.spans(), slice.spans());
            assert_eq!(line.length, end - start);
            assert_eq!(line.style, text.style);
            assert_eq!(line.justify, text.justify);
            assert_eq!(line.overflow, text.overflow);
            assert!(line.no_wrap && line.preserve_whitespace);
            assert_eq!(line.tab_size, text.tab_size);
            assert_eq!(line.end, text.end);
        }
    }

    #[test]
    fn test_truncate_crop() {
        let mut text = Text::new("hello world");
        text.truncate(5, OverflowMethod::Crop, false);
        assert_eq!(text.plain(), "hello");
    }

    #[test]
    fn truncated_wide_glyph_retains_its_visible_cell_and_styles() {
        let mut source = Text::new("e\u{301}界\u{302}xyz");
        let link = Style::new().underline().link("https://example.org");
        source.stylize(2, 4, link.clone());
        source.stylize(3, 5, Style::new().bold());
        // The retained accent belongs to e. The hidden accent belongs to 界.
        for (width, overflow, expected) in [
            (0, OverflowMethod::Crop, ""),
            (1, OverflowMethod::Crop, "e\u{301}"),
            (2, OverflowMethod::Crop, "e\u{301} "),
            (2, OverflowMethod::Fold, "e\u{301} "),
            (2, OverflowMethod::Ellipsis, "e\u{301} "),
            (3, OverflowMethod::Crop, "e\u{301}界\u{302}"),
            (5, OverflowMethod::Ellipsis, "e\u{301} ..."),
        ] {
            for pad in [false, true] {
                let mut cropped = source.clone();
                cropped.truncate(width, overflow, pad);
                assert_eq!(cropped.plain(), expected);
                assert_eq!(cropped.len(), expected.chars().count());
                assert_eq!(cropped.cell_len(), width);
                if expected.contains(' ') {
                    assert_eq!(cropped.spans(), [Span::new(2, 3, link.clone())]);
                }
            }
        }
    }

    #[test]
    fn one_cell_fold_keeps_glyph_styles_and_marks_in_visible_rows() {
        let mut source = Text::new("A界\u{301}😀Z");
        source.justify = JustifyMethod::Full;
        let linked = Style::new().link("https://example.org");
        source.stylize(1, 4, linked.clone());
        source.stylize(2, 3, Style::new().italic());
        let rows = source.wrap(1);
        assert_eq!(
            rows.iter().map(Text::plain).collect::<Vec<_>>(),
            ["A", " \u{301}", " ", "Z"]
        );
        assert_eq!(
            rows[1].spans(),
            [
                Span::new(0, 2, linked.clone()),
                Span::new(1, 2, Style::new().italic())
            ]
        );
        assert_eq!(rows[2].spans(), [Span::new(0, 1, linked)]);
        for height in 1..=rows.len() {
            let visible = source.wrap_visible(1, height, source.justify, source.overflow, false);
            assert_eq!(visible.as_slice(), &rows[..height]);
        }
    }

    #[test]
    fn test_truncate_with_pad() {
        let mut text = Text::new("hi");
        text.truncate(5, OverflowMethod::Crop, true);
        assert_eq!(text.cell_len(), 5);
        assert_eq!(text.plain(), "hi   ");
    }

    #[test]
    fn test_join_basic() {
        let separator = Text::new(", ");
        let items = vec![Text::new("a"), Text::new("b"), Text::new("c")];
        let joined = separator.join(&items);
        assert_eq!(joined.plain(), "a, b, c");
    }

    #[test]
    fn test_join_empty() {
        let separator = Text::new(", ");
        let items: Vec<Text> = vec![];
        let joined = separator.join(&items);
        assert_eq!(joined.plain(), "");
    }

    #[test]
    fn test_join_single() {
        let separator = Text::new(", ");
        let items = vec![Text::new("only")];
        let joined = separator.join(&items);
        assert_eq!(joined.plain(), "only");
    }

    #[test]
    fn test_join_preserves_styles() {
        let mut separator = Text::new(" | ");
        separator.stylize_all(Style::new().bold());

        let mut item1 = Text::new("a");
        item1.stylize_all(Style::new().italic());
        let item2 = Text::new("b");

        let items = vec![item1, item2];
        let joined = separator.join(&items);

        assert_eq!(joined.plain(), "a | b");
        // Should have spans for "a" (italic), " | " (bold), and potentially "b"
        assert!(joined.spans().len() >= 2);
    }
}
