//! Columns - Arrange items in multiple columns.
//!
//! This module provides a Columns renderable for arranging content
//! in a newspaper-style multi-column layout.
//!
//! # Example
//!
//! ```rust,ignore
//! use rich_rust::renderables::columns::Columns;
//! use rich_rust::segment::Segment;
//!
//! let items = vec![
//!     vec![Segment::new("Item 1", None)],
//!     vec![Segment::new("Item 2", None)],
//!     vec![Segment::new("Item 3", None)],
//! ];
//! let columns = Columns::new(items)
//!     .column_count(2)
//!     .gutter(2)
//!     .render(40);
//! ```

use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::Renderable;
use crate::segment::{Segment, adjust_line_length, line_length, split_lines};
use crate::style::Style;
use crate::text::{OverflowMethod, Text};
use std::fmt;
use std::sync::Arc;

use super::align::{Align, AlignMethod};

trait MeasurableRenderable: Renderable + RichMeasure {}
impl<T: Renderable + RichMeasure> MeasurableRenderable for T {}

#[derive(Clone)]
enum ColumnItem<'a> {
    Segments(Vec<Segment<'a>>),
    Renderable(Arc<dyn Renderable + Send + Sync + 'a>),
    Measurable(Arc<dyn MeasurableRenderable + Send + Sync + 'a>),
}

impl fmt::Debug for ColumnItem<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Segments(segments) => segments.fmt(f),
            Self::Renderable(_) => f.write_str("Renderable(..)"),
            Self::Measurable(_) => f.write_str("Measurable(..)"),
        }
    }
}

/// A renderable that arranges items in columns.
#[derive(Debug, Clone)]
pub struct Columns<'a> {
    /// Text or children that are rendered at their allocated column width.
    items: Vec<ColumnItem<'a>>,
    /// Number of columns (None = auto-calculate based on content width).
    column_count: Option<usize>,
    /// Preferred content width of each column, excluding padding and gutters.
    column_width: Option<usize>,
    /// Space between columns.
    gutter: usize,
    /// Whether to expand columns to fill available width.
    expand: bool,
    /// Whether columns should have equal width.
    equal_width: bool,
    /// Alignment within each column.
    align: AlignMethod,
    /// Padding around each item.
    padding: usize,
    /// Style for column separators (gutter).
    gutter_style: Style,
    /// Maximum total width for the columns layout.
    /// When set, prevents columns from spreading across very wide terminals.
    max_width: Option<usize>,
    /// Fill each column from top to bottom before starting the next column.
    column_first: bool,
    /// Reverse the visual order of columns, including empty final cells.
    right_to_left: bool,
}

impl Default for Columns<'_> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            column_count: None,
            column_width: None,
            gutter: 2,
            expand: true,
            equal_width: false,
            align: AlignMethod::Left,
            padding: 0,
            gutter_style: Style::new(),
            max_width: None,
            column_first: false,
            right_to_left: false,
        }
    }
}

impl<'a> Columns<'a> {
    /// Create a new Columns layout with the given items.
    #[must_use]
    pub fn new(items: Vec<Vec<Segment<'a>>>) -> Self {
        Self {
            items: items.into_iter().map(ColumnItem::Segments).collect(),
            ..Default::default()
        }
    }

    /// Create columns from strings.
    #[must_use]
    pub fn from_strings(items: &[&'a str]) -> Self {
        let segments: Vec<Vec<Segment<'a>>> =
            items.iter().map(|s| vec![Segment::new(*s, None)]).collect();
        Self::new(segments)
    }

    /// Create columns containing owned or borrowed renderables of one type.
    ///
    /// Children receive the active console and their allocated width on every
    /// render. Use [`Self::push`] to combine different renderable types.
    /// Renderables without a measurement use the available width. Set
    /// [`Self::column_width`] to pack them automatically at a preferred width,
    /// or [`Self::column_count`] to choose how many appear side by side.
    ///
    /// ```
    /// use rich_rust::renderables::{Columns, Panel};
    /// let columns = Columns::from_renderables([
    ///     Panel::from_text("First"),
    ///     Panel::from_text("Second"),
    /// ]).column_count(2);
    /// # rich_rust::Console::new().print_renderable(&columns);
    /// ```
    #[must_use]
    pub fn from_renderables<R: Renderable + Send + Sync + 'a>(
        items: impl IntoIterator<Item = R>,
    ) -> Self {
        items.into_iter().fold(Self::default(), Self::push)
    }

    /// Append an owned or borrowed renderable.
    ///
    /// Children are shared when the columns are cloned. Their `Send + Sync`
    /// bounds allow the layout to be used in a live display on another thread.
    #[must_use]
    pub fn push<R: Renderable + Send + Sync + 'a>(mut self, child: R) -> Self {
        self.items.push(ColumnItem::Renderable(Arc::new(child)));
        self
    }

    /// Append a child with a width measurement used for automatic packing.
    ///
    /// Measurement and rendering both use the active console. The child is
    /// never rendered speculatively while deciding how many columns fit.
    #[must_use]
    pub fn push_measurable<R: Renderable + RichMeasure + Send + Sync + 'a>(
        mut self,
        child: R,
    ) -> Self {
        self.items.push(ColumnItem::Measurable(Arc::new(child)));
        self
    }

    /// Append already styled text segments, preserving explicit line breaks.
    #[must_use]
    pub fn push_segments(mut self, segments: Vec<Segment<'a>>) -> Self {
        self.items.push(ColumnItem::Segments(segments));
        self
    }

    /// Set the number of columns. When the natural minimum widths fit, each
    /// column keeps room for its widest unbreakable word or measured child.
    /// If even those widths cannot fit, columns shrink proportionally.
    #[must_use]
    pub fn column_count(mut self, count: usize) -> Self {
        self.column_count = Some(count.max(1));
        self
    }

    /// Set the preferred content width of every column, in terminal cells.
    ///
    /// The layout fits as many columns as possible at this width, reflowing
    /// when the available width changes. This also works for children without
    /// a width measurement. Padding and gutters are added separately.
    ///
    /// An explicit [`Self::column_count`] takes precedence over automatic
    /// packing. Columns shrink when the requested grid is too wide, and
    /// [`Self::expand`] may grow them to fill spare space. Use `expand(false)`
    /// to retain the preferred width whenever it fits. Zero selects one cell.
    ///
    /// ```
    /// use rich_rust::renderables::{Columns, Panel};
    /// let cards = Columns::from_renderables([
    ///     Panel::from_text("First"),
    ///     Panel::from_text("Second"),
    ///     Panel::from_text("Third"),
    /// ]).column_width(24).expand(false);
    /// # rich_rust::Console::new().print_renderable(&cards);
    /// ```
    #[must_use]
    pub fn column_width(mut self, width: usize) -> Self {
        self.column_width = Some(width.max(1));
        self
    }

    /// Set the gutter (space between columns).
    #[must_use]
    pub fn gutter(mut self, gutter: usize) -> Self {
        self.gutter = gutter;
        self
    }

    /// Set whether to expand columns to fill width.
    #[must_use]
    pub fn expand(mut self, expand: bool) -> Self {
        self.expand = expand;
        self
    }

    /// Set whether columns should have equal width.
    #[must_use]
    pub fn equal_width(mut self, equal: bool) -> Self {
        self.equal_width = equal;
        self
    }

    /// Fill down columns instead of across rows, balancing their item counts.
    #[must_use]
    pub fn column_first(mut self, column_first: bool) -> Self {
        self.column_first = column_first;
        self
    }

    /// Display columns from right to left without reversing text within cells.
    #[must_use]
    pub fn right_to_left(mut self, right_to_left: bool) -> Self {
        self.right_to_left = right_to_left;
        self
    }

    /// Set alignment within columns.
    #[must_use]
    pub fn align(mut self, align: AlignMethod) -> Self {
        self.align = align;
        self
    }

    /// Set padding around each item.
    #[must_use]
    pub fn padding(mut self, padding: usize) -> Self {
        self.padding = padding;
        self
    }

    /// Set the gutter style.
    #[must_use]
    pub fn gutter_style(mut self, style: Style) -> Self {
        self.gutter_style = style;
        self
    }

    /// Set a maximum width for the columns layout.
    ///
    /// When set, the columns will not expand beyond this width even if
    /// more terminal space is available. This prevents excessive whitespace
    /// on very wide terminals (e.g., 300+ columns).
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let cols = Columns::from_strings(&["A", "B", "C"])
    ///     .max_width(120)  // Never wider than 120 columns
    ///     .expand(true);   // But expand up to that limit
    /// ```
    #[must_use]
    pub fn max_width(mut self, width: usize) -> Self {
        self.max_width = Some(width);
        self
    }

    fn item_text(segments: &[Segment<'_>], tab_size: usize) -> Text {
        let mut text = Text::new("");
        text.tab_size = tab_size;
        for segment in segments.iter().filter(|segment| !segment.is_control()) {
            if let Some(style) = &segment.style {
                text.append_styled(segment.text.as_ref(), style.clone());
            } else {
                text.append(segment.text.as_ref());
            }
        }
        text
    }

    fn measure_items(&self, console: &Console, options: &ConsoleOptions) -> Vec<Measurement> {
        let padding = self.padding.saturating_mul(2).min(options.max_width);
        let content_width = self
            .column_width
            .unwrap_or(options.max_width)
            .min(options.max_width - padding);
        let mut child_options = options.update_width(content_width);
        child_options.min_width = 0;
        child_options.size.width = content_width;
        self.items
            .iter()
            .map(|item| {
                let measurement = match item {
                    // Measure through style boundaries without materializing
                    // tab stops that may be wider than the whole viewport.
                    ColumnItem::Segments(segments) => {
                        Self::item_text(segments, console.tab_size()).natural_measurement()
                    }
                    ColumnItem::Renderable(_) => Measurement::get(console, &child_options, None),
                    ColumnItem::Measurable(child) => {
                        Measurement::get(console, &child_options, Some(&**child))
                    }
                };
                let measurement = if self.column_width.is_some() {
                    Measurement::new(measurement.minimum.min(content_width), content_width)
                } else {
                    measurement
                };
                measurement
                    .add(padding)
                    .with_maximum(options.max_width)
                    .normalize()
            })
            .collect()
    }

    /// Map a visual cell to its item, including balanced column-first ordering.
    fn item_index(&self, row: usize, column: usize, num_columns: usize) -> Option<usize> {
        let column = if self.right_to_left {
            num_columns - 1 - column
        } else {
            column
        };
        self.logical_item_index(row, column, num_columns)
    }

    fn logical_item_index(&self, row: usize, column: usize, num_columns: usize) -> Option<usize> {
        if self.column_first {
            let base = self.items.len() / num_columns;
            let remainder = self.items.len() % num_columns;
            let length = base + usize::from(column < remainder);
            (row < length).then(|| column * base + column.min(remainder) + row)
        } else {
            let index = row * num_columns + column;
            (index < self.items.len()).then_some(index)
        }
    }

    /// Aggregate both bounds using the same visual ordering as rendering.
    fn column_measurements(
        &self,
        measurements: &[Measurement],
        num_columns: usize,
    ) -> Vec<Measurement> {
        if self.equal_width {
            return vec![crate::measure::measure_union(measurements); num_columns];
        }
        let mut widths = vec![Measurement::zero(); num_columns];
        for row in 0..self.items.len().div_ceil(num_columns) {
            for (column, width) in widths.iter_mut().enumerate() {
                if let Some(index) = self.item_index(row, column, num_columns) {
                    *width = width.union(&measurements[index]);
                }
            }
        }
        widths
    }

    /// Allocate widths once, before rendering any children.
    fn calculate_column_widths(
        &self,
        total_width: usize,
        num_columns: usize,
        measurements: &[Measurement],
    ) -> Vec<usize> {
        if num_columns == 0 || self.items.is_empty() {
            return Vec::new();
        }
        let total_gutter = self.gutter.saturating_mul(num_columns - 1);
        let available_width = total_width.saturating_sub(total_gutter);
        let bounds = self.column_measurements(measurements, num_columns);
        let mut widths: Vec<_> = bounds.iter().map(|m| m.maximum).collect();

        if self.equal_width {
            let available_per_column = available_width / num_columns;
            let column_width = if self.expand {
                available_per_column
            } else {
                widths[0].min(available_per_column)
            };
            widths.fill(column_width);
            return widths;
        }

        let total: u128 = widths.iter().map(|&width| width as u128).sum();
        if total > available_width as u128 {
            // A long paragraph must not shrink a two-cell glyph in another
            // column to one cell when every unbreakable item can still fit.
            let minimum: u128 = bounds.iter().map(|m| m.minimum as u128).sum();
            let feasible = minimum <= available_width as u128;
            let reserved = if feasible { minimum } else { 0 };
            let free = available_width as u128 - reserved;
            let capacity = total - reserved;
            for (width, measurement) in widths.iter_mut().zip(&bounds) {
                let floor = if feasible { measurement.minimum } else { 0 };
                // Both factors fit usize, including extreme tab and padding
                // values, even if the sum of all measurements does not.
                let share = (*width - floor) as u128 * free / capacity;
                *width = floor + usize::try_from(share).expect("share fits the available width");
            }
            let mut remaining = available_width - widths.iter().sum::<usize>();
            for (width, measurement) in widths.iter_mut().zip(&bounds) {
                if remaining == 0 {
                    break;
                }
                // Preserve the old left-to-right correction for infeasible
                // grids. Otherwise skip columns already at their maximum.
                if !feasible || *width < measurement.maximum {
                    *width += 1;
                    remaining -= 1;
                }
            }
        } else if self.expand {
            let extra = available_width - widths.iter().sum::<usize>();
            for (index, width) in widths.iter_mut().enumerate() {
                *width += extra / num_columns + usize::from(index < extra % num_columns);
            }
        }
        widths
    }

    /// Pack according to each actual column's widest item, not the widest item
    /// in the entire collection. This allows mixed short and wide cells to fit.
    fn auto_column_count(&self, total_width: usize, measurements: &[Measurement]) -> usize {
        if total_width == 0 || self.items.is_empty() {
            return 1;
        }

        let mut count = total_width
            .checked_div(self.gutter)
            .map_or(self.items.len(), |gaps| {
                self.items.len().min(gaps.saturating_add(1))
            });
        let equal_width = self.equal_width.then(|| {
            measurements
                .iter()
                .map(|measurement| measurement.maximum)
                .max()
                .unwrap_or(0)
        });
        'candidate: while count > 1 {
            let mut widths = vec![0; count];
            let mut visited = 0;
            let mut needed = 0u128;
            for row in 0..self.items.len().div_ceil(count) {
                for (column, width) in widths.iter_mut().enumerate() {
                    if column >= visited {
                        if column > 0 {
                            needed += self.gutter as u128;
                        }
                        visited = column + 1;
                    }
                    // Choose the grid before mirroring it. Right-to-left is a
                    // presentation option and must not alter the item grouping.
                    if let Some(index) = self.logical_item_index(row, column, count) {
                        let desired = equal_width.unwrap_or(measurements[index].maximum);
                        if desired > *width {
                            needed += (desired - *width) as u128;
                            *width = desired;
                        }
                    }
                    if needed > total_width as u128 {
                        // Row-major layouts keep the first items in distinct
                        // columns, so an early overflow rules out all larger
                        // candidates. Column-first layouts regroup those items
                        // when the count changes; wide neighbors may then share
                        // one column, so no intermediate candidate can be skipped.
                        count = if self.column_first {
                            count - 1
                        } else {
                            visited.saturating_sub(1).max(1)
                        };
                        continue 'candidate;
                    }
                }
            }
            return count;
        }
        1
    }

    fn render_item(
        &self,
        item: &ColumnItem<'_>,
        console: &Console,
        options: &ConsoleOptions,
    ) -> Vec<Vec<Segment<'a>>> {
        if options.max_width == 0 || options.render_height() == 0 {
            return vec![Vec::new()];
        }
        let mut lines = match item {
            ColumnItem::Segments(segments) => {
                let text = Self::item_text(segments, console.tab_size());
                let mut bounded;
                let options = if text.plain().contains('\t') {
                    // Use Text's lazy tab cursor even when the parent permits
                    // scrolling. Each prose break consumes at least one source
                    // character (a folded tab discards its remaining spaces),
                    // plus a possible trailing empty row.
                    let rows = text.len().saturating_add(1).min(options.render_height());
                    bounded = options.update_height_limit(rows);
                    if options.overflow == Some(OverflowMethod::Ignore) {
                        // A column always crops to its allocated cells. Avoid
                        // building discarded spaces beyond the right edge.
                        bounded.overflow = Some(OverflowMethod::Crop);
                        bounded.no_wrap = Some(true);
                    }
                    &bounded
                } else {
                    options
                };
                split_lines(
                    Renderable::render(&text, console, options)
                        .into_iter()
                        .map(Segment::into_owned),
                )
            }
            ColumnItem::Renderable(child) => Self::render_child(&**child, console, options),
            ColumnItem::Measurable(child) => Self::render_child(&**child, console, options),
        };
        lines.truncate(options.render_height());
        for line in &mut lines {
            *line = adjust_line_length(std::mem::take(line), options.max_width, None, false);
        }
        lines
    }

    fn render_child(
        child: &dyn Renderable,
        console: &Console,
        options: &ConsoleOptions,
    ) -> Vec<Vec<Segment<'a>>> {
        let segments = child
            .render(console, options)
            .into_iter()
            .filter(|segment| !segment.is_control())
            .map(Segment::into_owned);
        let mut lines = split_lines(segments);
        // Renderables commonly terminate their final row with a newline. Only
        // that terminator is removed; earlier empty rows are actual content.
        if lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        lines
    }

    fn render_with(&self, console: &Console, options: &ConsoleOptions) -> Vec<Vec<Segment<'a>>> {
        let effective_width = self
            .max_width
            .unwrap_or(options.max_width)
            .min(options.max_width);
        let height = options.render_height();
        if self.items.is_empty() || height == 0 {
            return Vec::new();
        }
        let measurements = self.measure_items(console, &options.update_width(effective_width));

        let num_columns = self
            .column_count
            .unwrap_or_else(|| self.auto_column_count(effective_width, &measurements))
            .min(self.items.len());
        let column_widths =
            self.calculate_column_widths(effective_width, num_columns, &measurements);
        let num_rows = self.items.len().div_ceil(num_columns);
        let mut result = Vec::with_capacity(num_rows);

        for row_idx in 0..num_rows {
            if result.len() == height {
                break;
            }
            let remaining_height = height - result.len();
            let mut cells = Vec::with_capacity(num_columns);
            for (col_idx, &column_width) in column_widths.iter().enumerate() {
                let lines = if let Some(item_idx) = self.item_index(row_idx, col_idx, num_columns) {
                    let effective_padding = self.padding.min(column_width / 2);
                    let content_width = column_width - effective_padding * 2;
                    let mut child_options = options
                        .for_flow(remaining_height)
                        .update_width(content_width);
                    child_options.min_width = content_width;
                    child_options.size.width = content_width;
                    self.render_item(&self.items[item_idx], console, &child_options)
                        .into_iter()
                        .map(|line| {
                            let mut padded = Vec::new();
                            if effective_padding > 0 {
                                padded.push(Segment::new(" ".repeat(effective_padding), None));
                            }
                            padded.extend(
                                Align::new(line, content_width).method(self.align).render(),
                            );
                            if effective_padding > 0 {
                                padded.push(Segment::new(" ".repeat(effective_padding), None));
                            }
                            padded
                        })
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                cells.push(lines);
            }

            let row_height = cells
                .iter()
                .map(Vec::len)
                .max()
                .unwrap_or(0)
                .max(1)
                .min(remaining_height);
            for line_idx in 0..row_height {
                let mut row_segments = Vec::new();
                for (column, (&column_width, cell)) in column_widths.iter().zip(&cells).enumerate()
                {
                    if column > 0 {
                        let gutter = self
                            .gutter
                            .min(effective_width.saturating_sub(line_length(&row_segments)));
                        if gutter > 0 {
                            row_segments.push(Segment::new(
                                " ".repeat(gutter),
                                Some(self.gutter_style.clone()),
                            ));
                        }
                    }
                    if let Some(line) = cell.get(line_idx) {
                        row_segments.extend(line.clone());
                    } else if column_width > 0 {
                        row_segments.push(Segment::new(" ".repeat(column_width), None));
                    }
                }
                result.push(adjust_line_length(
                    row_segments,
                    effective_width,
                    None,
                    false,
                ));
            }
        }
        result
    }

    /// Render to lines of segments using a default console.
    ///
    /// Printing through [`Renderable`] forwards the enclosing console instead.
    #[must_use]
    pub fn render(&self, total_width: usize) -> Vec<Vec<Segment<'a>>> {
        let console = Console::new();
        let mut options = console.options();
        options.max_width = total_width;
        options.min_width = options.min_width.min(total_width);
        options.size.width = total_width;
        self.render_with(&console, &options)
    }

    /// Render to a single flat list of segments with newlines.
    #[must_use]
    pub fn render_flat(&self, total_width: usize) -> Vec<Segment<'a>> {
        let lines = self.render(total_width);
        let mut result = Vec::new();

        for (i, line) in lines.into_iter().enumerate() {
            if i > 0 {
                result.push(Segment::new("\n", None));
            }
            result.extend(line);
        }

        result
    }
}

/// Natural width of the selected column grid, excluding optional expansion.
///
/// This uses the same item measurements and column ordering as rendering, so
/// parent renderables can size the grid without calling any child's render
/// method. The maximum is the packed width at the current viewport; a fixed
/// column count also contributes its required gutters to the minimum.
impl RichMeasure for Columns<'_> {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        let width = self
            .max_width
            .unwrap_or(options.max_width)
            .min(options.max_width);
        if width == 0 || self.items.is_empty() {
            return Measurement::zero();
        }

        let measurements = self.measure_items(console, &options.update_width(width));
        let count = self
            .column_count
            .unwrap_or_else(|| self.auto_column_count(width, &measurements))
            .min(self.items.len());
        let bounds = self.column_measurements(&measurements, count);
        let gutters = self.gutter.saturating_mul(count.saturating_sub(1));
        let maximum = bounds
            .iter()
            .map(|m| m.maximum)
            .fold(gutters, usize::saturating_add)
            .min(width);

        let minimum = if self.column_count.is_some() {
            // A fixed grid cannot reduce its count to one column. Take the
            // widest unbreakable child in each visual column (including
            // column-first and mirrored ordering).
            bounds
                .iter()
                .map(|m| m.minimum)
                .fold(gutters, usize::saturating_add)
        } else {
            // Automatic packing can fall back to a single column when the
            // viewport narrows. Do not require the current grid's gutters.
            measurements
                .iter()
                .map(|measurement| measurement.minimum)
                .max()
                .unwrap_or(0)
        };

        Measurement::new(minimum.min(maximum), maximum)
    }
}

impl Renderable for Columns<'_> {
    fn render<'b>(&'b self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'b>> {
        let mut segments = Vec::new();
        for (index, line) in self.render_with(console, options).into_iter().enumerate() {
            if index > 0 {
                segments.push(Segment::line());
            }
            segments.extend(line);
        }
        segments
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::cell_len;
    use crate::renderables::{Panel, Table};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn measurements(columns: &Columns<'_>, width: usize) -> Vec<Measurement> {
        let console = Console::builder().width(width).build();
        columns.measure_items(&console, &console.options())
    }

    fn plain_lines(columns: &Columns<'_>, width: usize) -> Vec<String> {
        columns
            .render(width)
            .into_iter()
            .map(|line| line.into_iter().map(|segment| segment.text).collect())
            .collect()
    }

    #[test]
    fn preferred_column_width_reflows_like_python_rich_reference() {
        // Python Rich 13.9.4: Columns(["a", "bb", "ccc", "dddd"],
        // width=5, padding=0, expand=False), captured at each console width.
        let columns = Columns::from_strings(&["a", "bb", "ccc", "dddd"])
            .column_width(5)
            .gutter(0)
            .expand(false);
        assert_eq!(
            plain_lines(&columns, 15),
            ["a    bb   ccc  ", "dddd           "]
        );
        assert_eq!(plain_lines(&columns, 10), ["a    bb   ", "ccc  dddd "]);
        assert_eq!(
            plain_lines(&columns, 5),
            ["a    ", "bb   ", "ccc  ", "dddd "]
        );
        // A viewport narrower than the preference still keeps all text.
        assert_eq!(
            plain_lines(&columns, 3),
            ["a  ", "bb ", "ccc", "ddd", "d  "]
        );
    }

    #[test]
    fn preferred_width_respects_gutters_explicit_count_and_expansion() {
        let columns = Columns::from_strings(&["a", "bb", "ccc", "dddd"])
            .column_width(5)
            .gutter(1)
            .expand(false);
        assert_eq!(
            plain_lines(&columns, 17),
            ["a     bb    ccc  ", "dddd             "]
        );
        assert_eq!(
            plain_lines(&columns.clone().max_width(11), 40),
            ["a     bb   ", "ccc   dddd "]
        );
        let fixed_count = columns.column_count(2);
        assert_eq!(
            plain_lines(&fixed_count, 17),
            ["a     bb   ", "ccc   dddd "]
        );
        assert_eq!(
            plain_lines(&fixed_count.expand(true), 17),
            ["a        bb      ", "ccc      dddd    "]
        );
    }

    #[test]
    fn preferred_width_packs_unmeasured_children_without_speculative_rendering() {
        struct Probe(Arc<Mutex<Vec<usize>>>);
        impl Renderable for Probe {
            fn render<'b>(
                &'b self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'b>> {
                assert_eq!(console.tab_size(), 4);
                assert_eq!(options.markup, Some(false));
                assert_eq!(options.min_width, options.max_width);
                assert_eq!(options.size.width, options.max_width);
                self.0.lock().unwrap().push(options.max_width);
                vec![Segment::plain("ok")]
            }
        }
        let widths = Arc::new(Mutex::new(Vec::new()));
        let probe = Probe(Arc::clone(&widths));
        let columns = Columns::from_renderables([&probe, &probe, &probe, &probe])
            .column_width(5)
            .gutter(1)
            .expand(false);
        let console = Console::builder()
            .width(17)
            .tab_size(4)
            .markup(false)
            .build();
        assert_eq!(
            columns.rich_measure(&console, &console.options()),
            Measurement::new(0, 17)
        );
        assert!(widths.lock().unwrap().is_empty());
        for (width, expected_rows) in [(17, 2), (11, 2), (4, 4)] {
            let output =
                Renderable::render(&columns, &console, &console.options().update_width(width));
            let lines = split_lines(output.into_iter());
            assert_eq!(lines.len(), expected_rows);
            assert!(lines.iter().all(|line| line_length(line) <= width));
        }
        assert_eq!(
            *widths.lock().unwrap(),
            [5, 5, 5, 5, 5, 5, 5, 5, 4, 4, 4, 4]
        );
    }

    #[test]
    fn preferred_width_measurement_includes_padding_and_fits_parent_alignment() {
        let console = Console::builder().width(25).build();
        let columns = Columns::from_strings(&["a", "bb"])
            .column_width(5)
            .padding(1)
            .gutter(1)
            .expand(false);
        assert_eq!(
            columns.rich_measure(&console, &console.options()),
            Measurement::new(4, 15)
        );
        assert_eq!(plain_lines(&columns, 25), [" a       bb    "]);
        let aligned = Align::from_measurable(&columns).center();
        let plain: String = Renderable::render(&aligned, &console, &console.options())
            .into_iter()
            .map(|segment| segment.text)
            .collect();
        assert_eq!(plain, "      a       bb         ");
    }

    #[test]
    fn preferred_width_preserves_wrapped_unicode_links_and_column_order() {
        let linked = Style::new().bold().link("https://example.com/item");
        let columns = Columns::new(vec![
            vec![Segment::new("ab界cd", Some(linked.clone()))],
            vec![Segment::plain("e")],
        ])
        .column_width(4)
        .gutter(1)
        .expand(false);
        assert_eq!(plain_lines(&columns, 9), ["ab界 e   ", "cd       "]);
        let linked_text: String = columns
            .render(9)
            .into_iter()
            .flatten()
            .filter(|segment| segment.style.as_ref() == Some(&linked))
            .map(|segment| segment.text)
            .collect();
        assert_eq!(linked_text, "ab界cd");

        let ordered = Columns::from_strings(&["a", "bb", "ccc", "dddd", "ee"])
            .column_width(4)
            .gutter(1)
            .expand(false)
            .column_first(true)
            .right_to_left(true);
        assert_eq!(
            plain_lines(&ordered, 14),
            ["ee   ccc  a   ", "     dddd bb  "]
        );
    }

    #[test]
    fn preferred_width_clamps_zero_and_extreme_widths() {
        let columns = Columns::from_strings(&["A", "B"])
            .column_width(0)
            .gutter(1)
            .expand(false);
        assert_eq!(plain_lines(&columns, 3), ["A B"]);
        assert_eq!(plain_lines(&columns, 0), ["", ""]);
        let huge = columns.column_width(usize::MAX);
        assert_eq!(plain_lines(&huge, 4), ["A   ", "B   "]);
        let huge_spacing = huge.padding(usize::MAX).gutter(usize::MAX);
        for width in [0, 1, 7] {
            assert!(
                huge_spacing
                    .render(width)
                    .iter()
                    .all(|line| line_length(line) <= width)
            );
        }
    }

    #[test]
    fn natural_measurement_packs_columns_without_expansion() {
        let console = Console::builder().width(40).build();
        let options = console.options();
        let columns = Columns::from_strings(&["alpha", "bb", "ccc"]).gutter(2);
        assert_eq!(
            columns.rich_measure(&console, &options),
            Measurement::new(5, 14)
        );
        assert_eq!(
            columns
                .clone()
                .max_width(9)
                .rich_measure(&console, &options),
            Measurement::new(5, 9)
        );
        assert_eq!(
            columns.rich_measure(&console, &options.update_width(7)),
            Measurement::exact(5)
        );
    }

    #[test]
    fn fixed_grid_minimum_accounts_for_gutters_order_and_equal_width() {
        let console = Console::builder().width(40).build();
        let columns = Columns::from_strings(&["long name", "a", "bb", "cc"])
            .column_count(2)
            .gutter(3)
            .expand(false);
        let measured = columns.rich_measure(&console, &console.options());
        assert_eq!(measured, Measurement::new(9, 14));
        let equal = columns.equal_width(true);
        assert_eq!(
            equal.rich_measure(&console, &console.options()),
            Measurement::new(11, 21)
        );
        let narrow = console.options().update_width(6);
        assert_eq!(equal.rich_measure(&console, &narrow), Measurement::exact(6));
    }

    #[test]
    fn fixed_grid_keeps_linked_wide_glyphs_at_its_measured_minimum() {
        let style = Style::new().bold().link("https://example.com/item");
        let columns = Columns::new(vec![
            vec![Segment::plain("a b c d")],
            vec![Segment::styled("界", style.clone())],
        ])
        .column_count(2)
        .gutter(1)
        .expand(false);
        let console = Console::builder().width(32).build();
        let minimum = columns.rich_measure(&console, &console.options()).minimum;
        assert_eq!(minimum, 4);
        assert_eq!(
            plain_lines(&columns, minimum),
            ["a 界", "b   ", "c   ", "d   "]
        );
        for width in minimum..=12 {
            let rows = columns.render(width);
            assert!(rows.iter().all(|line| line_length(line) <= width));
            let linked: String = rows
                .iter()
                .flatten()
                .filter(|segment| segment.style.as_ref() == Some(&style))
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(linked, "界", "width {width}");
        }
    }

    #[test]
    fn balanced_mirrored_grid_reserves_padded_floors_and_calls_children_once() {
        struct Probe {
            measurements: AtomicUsize,
            renders: AtomicUsize,
        }
        impl RichMeasure for Probe {
            fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
                assert_eq!(console.tab_size(), 3);
                assert_eq!(options.size.width, 6);
                assert_eq!((options.min_width, options.max_width), (0, 6));
                self.measurements.fetch_add(1, Ordering::Relaxed);
                Measurement::exact(2)
            }
        }
        impl Renderable for Probe {
            fn render<'b>(&'b self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'b>> {
                assert_eq!(options.size.width, 2);
                assert_eq!((options.min_width, options.max_width), (2, 2));
                self.renders.fetch_add(1, Ordering::Relaxed);
                vec![Segment::plain("界")]
            }
        }
        let child = Probe {
            measurements: AtomicUsize::new(0),
            renders: AtomicUsize::new(0),
        };
        let columns = Columns::from_strings(&["a b c d", "e"])
            .push_measurable(&child)
            .column_count(2)
            .column_first(true)
            .right_to_left(true)
            .padding(1)
            .gutter(1)
            .max_width(8);
        let console = Console::builder().width(40).tab_size(3).build();
        let output = Renderable::render(&columns, &console, &console.options());
        let plain: String = output.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(plain, " 界   a \n      b \n      c \n      d \n      e ");
        assert_eq!(child.measurements.load(Ordering::Relaxed), 1);
        assert_eq!(child.renders.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn fixed_grid_rounding_skips_saturated_cells_and_retains_infeasible_fallback() {
        let grid = Columns::from_strings(&["界", "a b c", "x y z"])
            .column_count(3)
            .gutter(0);
        assert_eq!(
            grid.calculate_column_widths(5, 3, &measurements(&grid, 5)),
            [2, 2, 1]
        );
        let grid = Columns::from_strings(&["界", "1234"])
            .column_count(2)
            .gutter(0);
        assert_eq!(
            grid.calculate_column_widths(3, 2, &measurements(&grid, 10)),
            [1, 2]
        );
        let extreme = [
            Measurement::exact(usize::MAX),
            Measurement::new(1, usize::MAX),
        ];
        let widths = grid.calculate_column_widths(usize::MAX, 2, &extreme);
        assert_eq!(widths, [usize::MAX / 2 + 1, usize::MAX / 2]);
    }

    #[test]
    fn segment_tabs_are_measured_and_rendered_without_expanding_hidden_spaces() {
        let style = Style::new().underline().link("https://example.com/tab");
        let columns = Columns::new(vec![vec![
            Segment::plain("A"),
            Segment::styled("\t界", style.clone()),
            Segment::plain("\nb"),
        ]])
        .column_count(1)
        .expand(false);
        let console = Console::builder().width(5).tab_size(usize::MAX).build();
        let options = console.options();
        assert_eq!(
            columns.rich_measure(&console, &options),
            Measurement::new(2, 5)
        );
        let rows = Renderable::render(&columns, &console, &options);
        let plain: String = rows.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(plain, "A    \n界   \nb    ");
        let styled: String = rows
            .iter()
            .filter(|s| s.style.as_ref() == Some(&style))
            .map(|s| s.text.as_ref())
            .collect();
        assert_eq!(styled, "    界");
        let clipped = Renderable::render(&columns, &console, &options.update_height_limit(1));
        assert_eq!(
            clipped.iter().map(|s| s.text.as_ref()).collect::<String>(),
            "A    "
        );
        let mut ignored = options.clone();
        ignored.overflow = Some(OverflowMethod::Ignore);
        let cropped = Renderable::render(&columns, &console, &ignored);
        assert_eq!(
            cropped.iter().map(|s| s.text.as_ref()).collect::<String>(),
            "A    \nb    "
        );
        let padded = columns.padding(usize::MAX);
        assert_eq!(
            padded.rich_measure(&console, &options),
            Measurement::exact(5)
        );
        let rows = Renderable::render(&padded, &console, &options);
        let plain: String = rows.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(plain, "  A  \n     \n  b  ");
    }

    #[test]
    fn columns_can_be_centered_as_a_measured_child_without_speculative_render() {
        struct Probe(Arc<AtomicUsize>);
        impl Renderable for Probe {
            fn render<'b>(
                &'b self,
                _console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'b>> {
                self.0.fetch_add(1, Ordering::SeqCst);
                assert_eq!(options.max_width, 3);
                vec![Segment::plain("cat")]
            }
        }
        impl RichMeasure for Probe {
            fn rich_measure(&self, _console: &Console, _options: &ConsoleOptions) -> Measurement {
                Measurement::exact(3)
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let columns = Columns::default()
            .push_measurable(Probe(Arc::clone(&calls)))
            .push_segments(vec![Segment::plain("dog")])
            .gutter(1);
        let console = Console::builder().width(15).build();
        let aligned = Align::from_measurable(&columns).center();
        let rendered = Renderable::render(&aligned, &console, &console.options());
        let plain: String = rendered
            .into_iter()
            .map(|segment| segment.text.into_owned())
            .collect();
        assert_eq!(plain, "    cat dog    ");
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn multiline_cells_match_python_rich_reference() {
        // Python Rich 13.9.4, Columns(items, padding=(0, 2)), Console(width=60).
        // Reference commit: 43d3b04725ab9731727fb1126e35980c62f32377.
        let columns = Columns::from_strings(&[
            "First column\nwith multiple\nlines",
            "Second column\nalso multiline",
            "Third",
        ])
        .gutter(2)
        .expand(false);
        assert_eq!(
            plain_lines(&columns, 60),
            [
                "First column   Second column   Third",
                "with multiple  also multiline       ",
                "lines                               ",
            ]
        );
    }

    #[test]
    fn multiline_cells_preserve_blank_rows_trailing_rows_and_styles() {
        let linked = Style::new().bold().link("https://example.com/item");
        let columns = Columns::new(vec![
            vec![Segment::new("one\n\nthree\n", Some(linked.clone()))],
            vec![Segment::new("right\nend", Some(Style::new().italic()))],
            vec![Segment::new("last", None)],
        ])
        .gutter(1)
        .expand(false);
        // Python Rich 13.9.4: Columns([Text("one\n\nthree\n"),
        // Text("right\nend"), Text("last")], padding=(0, 1)), width=11.
        assert_eq!(
            plain_lines(&columns, 11),
            [
                "one   right",
                "      end  ",
                "three      ",
                "           ",
                "last       ",
            ]
        );
        for line in columns.render(11) {
            for segment in line {
                if matches!(segment.text.as_ref(), "one" | "three") {
                    assert_eq!(segment.style.as_ref(), Some(&linked));
                }
            }
        }
    }

    #[test]
    fn column_order_matches_python_rich_for_incomplete_final_rows() {
        // Python Rich 13.9.4, Columns(list("ABCDEFG"), padding=(0, 1),
        // column_first=..., right_to_left=...), Console(width=5).
        let cases = [
            (false, false, ["A B C", "D E F", "G    "]),
            (false, true, ["C B A", "F E D", "    G"]),
            (true, false, ["A D F", "B E G", "C    "]),
            (true, true, ["F D A", "G E B", "    C"]),
        ];
        for (column_first, right_to_left, expected) in cases {
            let columns = Columns::from_strings(&["A", "B", "C", "D", "E", "F", "G"])
                .gutter(1)
                .expand(false)
                .column_first(column_first)
                .right_to_left(right_to_left);
            assert_eq!(plain_lines(&columns, 5), expected);
        }
    }

    #[test]
    fn mirroring_keeps_column_first_groups_with_unequal_item_widths() {
        let columns = Columns::from_strings(&["a", "b", "cccc", "dddd"])
            .gutter(1)
            .expand(false)
            .column_first(true);
        assert_eq!(plain_lines(&columns, 7), ["a cccc", "b dddd"]);
        assert_eq!(
            plain_lines(&columns.right_to_left(true), 7),
            ["cccc a", "dddd b"]
        );
    }

    #[test]
    fn panels_match_python_rich_when_resized_and_can_be_borrowed() {
        let first = Panel::from_text("one");
        let second = Panel::from_text("two\nlast");
        let columns = Columns::from_renderables([&first, &second]).column_count(2);
        // Python Rich 13.9.4: Columns([Panel("one"), Panel("two\nlast")],
        // padding=(0, 2), expand=True), captured at both console widths.
        assert_eq!(
            plain_lines(&columns, 18),
            [
                "╭──────╮  ╭──────╮",
                "│ one  │  │ two  │",
                "╰──────╯  │ last │",
                "          ╰──────╯",
            ]
        );
        assert_eq!(
            plain_lines(&columns, 22),
            [
                "╭────────╮  ╭────────╮",
                "│ one    │  │ two    │",
                "╰────────╯  │ last   │",
                "            ╰────────╯",
            ]
        );
    }

    #[test]
    fn nested_tables_render_in_their_cell_on_each_resize() {
        let table = Table::grid()
            .padding(0, 0)
            .with_row_cells(["two"])
            .with_row_cells(["end"]);
        let columns = Columns::default()
            .push(Panel::default().with_renderable(&table))
            .push(table.clone())
            .column_count(2)
            .equal_width(true);
        for width in [18, 22] {
            let lines = plain_lines(&columns, width);
            let text = lines.join("\n");
            assert_eq!(text.matches("two").count(), 2);
            assert_eq!(text.matches("end").count(), 2);
            assert!(lines.iter().all(|line| cell_len(line) <= width));
            assert_eq!(lines.len(), 4);
        }
    }

    #[test]
    fn children_receive_active_console_and_only_final_allocated_widths() {
        struct Probe {
            widths: Arc<Mutex<Vec<usize>>>,
        }
        impl Renderable for Probe {
            fn render<'b>(
                &'b self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'b>> {
                assert_eq!(console.tab_size(), 4);
                assert_eq!(options.markup, Some(false));
                assert!(!options.is_terminal);
                assert_eq!(options.min_width, options.max_width);
                assert_eq!(options.size.width, options.max_width);
                self.widths.lock().unwrap().push(options.max_width);
                vec![Segment::new("ok\n\nlast\n", Some(Style::new().bold()))]
            }
        }
        let widths = Arc::new(Mutex::new(Vec::new()));
        let probe = Probe {
            widths: Arc::clone(&widths),
        };
        let columns = Columns::default()
            .push(&probe)
            .push(Panel::from_text("owned"))
            .column_count(2)
            .equal_width(true)
            .padding(1);
        let console = Console::builder()
            .width(22)
            .tab_size(4)
            .markup(false)
            .force_terminal(false)
            .build();
        for width in [14, 22] {
            let output =
                Renderable::render(&columns, &console, &console.options().update_width(width));
            assert!(
                split_lines(output.into_iter())
                    .iter()
                    .all(|line| line_length(line) <= width)
            );
        }
        // The probe is rendered exactly once per draw, after allocating gutters
        // and per-cell padding. Cloning columns preserves the borrowed child.
        assert_eq!(*widths.lock().unwrap(), [4, 8]);
        let cloned = columns.clone();
        let _ = Renderable::render(&cloned, &console, &console.options());
        assert_eq!(*widths.lock().unwrap(), [4, 8, 8]);
    }

    #[test]
    fn measured_children_pack_without_speculative_rendering() {
        struct Measured {
            calls: Arc<AtomicUsize>,
            text: &'static str,
        }
        impl Renderable for Measured {
            fn render<'b>(
                &'b self,
                _console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'b>> {
                self.calls.fetch_add(1, Ordering::Relaxed);
                assert_eq!(options.max_width, 4);
                vec![Segment::new(self.text, None)]
            }
        }
        impl RichMeasure for Measured {
            fn rich_measure(&self, console: &Console, _options: &ConsoleOptions) -> Measurement {
                assert_eq!(console.tab_size(), 4);
                Measurement::exact(4)
            }
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let columns = Columns::default()
            .push_measurable(Measured {
                calls: Arc::clone(&calls),
                text: "one",
            })
            .push_measurable(Measured {
                calls: Arc::clone(&calls),
                text: "two",
            })
            .expand(false)
            .gutter(1);
        let console = Console::builder().width(9).tab_size(4).build();
        let output = Renderable::render(&columns, &console, &console.options());
        let plain: String = output.into_iter().map(|segment| segment.text).collect();
        assert_eq!(plain, "one  two ");
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn width_allocation_respects_no_expand_and_mixed_item_sizes() {
        let unequal = Columns::from_strings(&["long entry", "x", "second", "y"])
            .gutter(1)
            .expand(false);
        // Python Rich 13.9.4, default unequal columns, padding=(0, 1), width=12.
        assert_eq!(plain_lines(&unequal, 12), ["long entry x", "second     y"]);
        let equal = Columns::from_strings(&["a", "wide"])
            .gutter(1)
            .equal_width(true)
            .expand(false);
        assert_eq!(plain_lines(&equal, 80), ["a    wide"]);
    }

    #[test]
    fn column_first_packing_reconsiders_wide_items_grouped_into_one_column() {
        // Four columns cannot fit, but two columns put both wide entries in
        // the first column. An early overflow must not skip that candidate.
        let columns = Columns::from_strings(&["aaaa", "bbbb", "x", "y"])
            .gutter(1)
            .expand(false)
            .column_first(true);
        assert_eq!(plain_lines(&columns, 6), ["aaaa x", "bbbb y"]);
        assert_eq!(
            plain_lines(&columns.right_to_left(true), 6),
            ["x aaaa", "y bbbb"]
        );
    }

    #[test]
    fn styled_cells_wrap_instead_of_losing_content_when_narrowed() {
        let style = Style::new().italic().link("https://example.com/wrapped");
        let columns = Columns::new(vec![
            vec![Segment::new("你好世界", Some(style.clone()))],
            vec![Segment::new("abcdef", None)],
        ])
        .column_count(2)
        .equal_width(true)
        .gutter(1);
        let lines = columns.render(9);
        assert_eq!(plain_lines(&columns, 9), ["你好 abcd", "世界 ef  "]);
        let linked: String = lines
            .iter()
            .flatten()
            .filter(|segment| segment.style.as_ref() == Some(&style))
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(linked, "你好世界");
    }

    #[test]
    fn bounded_height_skips_later_rows_and_zero_space_skips_children() {
        struct Counted(Arc<AtomicUsize>);
        impl Renderable for Counted {
            fn render<'b>(
                &'b self,
                _console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'b>> {
                self.0.fetch_add(1, Ordering::Relaxed);
                assert_eq!(options.height_limit, Some(2));
                assert_eq!(options.height, None);
                vec![Segment::new("one\n\nthree\n", None)]
            }
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let columns = Columns::default()
            .push(Counted(Arc::clone(&calls)))
            .push(Counted(Arc::clone(&calls)))
            .column_count(1);
        let console = Console::builder().width(6).build();
        let output = Renderable::render(&columns, &console, &console.options().update_height(2));
        assert_eq!(
            output
                .into_iter()
                .map(|segment| segment.text)
                .collect::<String>(),
            "one   \n      "
        );
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(
            Renderable::render(&columns, &console, &console.options().update_height(0)),
            Vec::<Segment<'_>>::new()
        );
        let _ = Renderable::render(&columns, &console, &console.options().update_width(0));
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn extreme_spacing_and_column_counts_stay_within_small_widths() {
        let columns = Columns::from_strings(&["A", "B"])
            .column_count(usize::MAX)
            .gutter(usize::MAX)
            .padding(usize::MAX);
        for width in [0, 1, 8] {
            let lines = columns.render(width);
            assert_eq!(lines.len(), 1);
            assert!(lines.iter().all(|line| line_length(line) <= width));
        }
    }

    #[test]
    fn test_columns_new() {
        let items = vec![vec![Segment::new("A", None)], vec![Segment::new("B", None)]];
        let cols = Columns::new(items);
        assert_eq!(cols.items.len(), 2);
    }

    #[test]
    fn test_columns_from_strings() {
        let cols = Columns::from_strings(&["A", "B", "C"]);
        assert_eq!(cols.items.len(), 3);
    }

    #[test]
    fn test_columns_builder() {
        let cols = Columns::from_strings(&["A", "B"])
            .column_count(2)
            .gutter(4)
            .expand(false)
            .equal_width(true)
            .align(AlignMethod::Center)
            .padding(1);

        assert_eq!(cols.column_count, Some(2));
        assert_eq!(cols.gutter, 4);
        assert!(!cols.expand);
        assert!(cols.equal_width);
        assert_eq!(cols.align, AlignMethod::Center);
        assert_eq!(cols.padding, 1);
    }

    #[test]
    fn test_columns_render_two_columns() {
        let cols = Columns::from_strings(&["A", "B", "C", "D"])
            .column_count(2)
            .gutter(2)
            .expand(false);

        let lines = cols.render(20);

        // Should have 2 rows (4 items / 2 columns)
        assert_eq!(lines.len(), 2);
    }

    #[test]
    fn test_columns_render_three_columns() {
        let cols = Columns::from_strings(&["A", "B", "C"])
            .column_count(3)
            .gutter(1);

        let lines = cols.render(30);

        // Should have 1 row (3 items / 3 columns)
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn test_columns_render_empty() {
        let cols = Columns::new(vec![]);
        let lines = cols.render(40);
        assert_eq!(lines.len(), 0);
    }

    #[test]
    fn test_columns_auto_count() {
        // With narrow width, should fit fewer columns
        let cols = Columns::from_strings(&["Hello", "World", "Test", "Here"]);

        // Auto-calc should determine column count based on content width
        let auto_count = cols.auto_column_count(50, &measurements(&cols, 50));
        assert!(auto_count >= 1);
    }

    #[test]
    fn test_columns_equal_width() {
        let cols = Columns::from_strings(&["Short", "Much Longer Item"])
            .column_count(2)
            .equal_width(true);

        let widths = cols.calculate_column_widths(40, 2, &measurements(&cols, 40));

        // Both columns should be same width
        assert_eq!(widths[0], widths[1]);
    }

    #[test]
    fn test_columns_with_gutter() {
        let cols = Columns::from_strings(&["A", "B"]).column_count(2).gutter(4);

        let lines = cols.render(20);
        let line = &lines[0];

        // Check that gutter is present (spaces between columns)
        let text: String = line.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("    ")); // 4 spaces for gutter
    }

    #[test]
    fn test_columns_alignment() {
        let cols = Columns::from_strings(&["Hi"])
            .column_count(1)
            .expand(true)
            .equal_width(true)
            .align(AlignMethod::Center);

        let lines = cols.render(20);
        let text: String = lines[0].iter().map(|s| s.text.as_ref()).collect();

        // Content should be centered
        assert!(text.starts_with(' ')); // Has leading spaces
        assert!(text.ends_with(' ')); // Trailing spaces
    }

    #[test]
    fn test_columns_render_flat() {
        let cols = Columns::from_strings(&["A", "B", "C", "D"]).column_count(2);

        let segments = cols.render_flat(20);

        // Should contain a newline between rows
        let has_newline = segments.iter().any(|s| s.text.contains('\n'));
        assert!(has_newline);
    }

    #[test]
    fn test_columns_padding_does_not_overflow_width() {
        let cols = Columns::from_strings(&["A", "B"])
            .column_count(2)
            .gutter(1)
            .padding(2);

        let total_width = 4;
        let lines = cols.render(total_width);

        for line in lines {
            let width: usize = line.iter().map(Segment::cell_length).sum();
            assert!(
                width <= total_width,
                "line width {width} exceeds total_width {total_width}"
            );
        }
    }

    #[test]
    fn test_columns_uneven_items() {
        // 5 items in 2 columns = 3 rows (last row has 1 item + 1 empty)
        let cols = Columns::from_strings(&["1", "2", "3", "4", "5"]).column_count(2);

        let lines = cols.render(20);
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn test_item_width() {
        let item = vec![
            Segment::new("Hello", None),
            Segment::new(" ", None),
            Segment::new("World", None),
        ];
        let columns = Columns::new(vec![item]);
        assert_eq!(measurements(&columns, 20), [Measurement::new(5, 11)]);
    }

    #[test]
    fn test_columns_single_column() {
        let cols = Columns::from_strings(&["A", "B", "C"]).column_count(1);

        let lines = cols.render(20);

        // Should have 3 rows (1 item per row)
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn test_columns_narrow_width() {
        // Width too small for content
        let cols = Columns::from_strings(&["Hello", "World"])
            .column_count(2)
            .gutter(2);

        // Even with narrow width, should not panic
        let total_width = 5;
        let lines = cols.render(total_width);
        assert_ne!(lines.len(), 0);
        for line in lines {
            let width: usize = line.iter().map(Segment::cell_length).sum();
            assert!(width <= total_width);
        }
    }

    #[test]
    fn test_columns_tiny_width_with_gutter_does_not_overflow() {
        let cols = Columns::from_strings(&["A", "B"])
            .column_count(2)
            .gutter(3)
            .equal_width(true)
            .expand(false);

        let total_width = 1;
        let lines = cols.render(total_width);

        assert_eq!(lines.len(), 1);
        for line in lines {
            let width: usize = line.iter().map(Segment::cell_length).sum();
            assert!(
                width <= total_width,
                "line width {width} exceeds total_width {total_width}"
            );
        }
    }

    #[test]
    fn test_columns_tiny_width_with_many_columns_does_not_overflow() {
        let cols = Columns::from_strings(&["A", "B", "C"])
            .column_count(3)
            .gutter(2)
            .equal_width(true);

        let total_width = 2;
        let lines = cols.render(total_width);

        assert_eq!(lines.len(), 1);
        for line in lines {
            let width: usize = line.iter().map(Segment::cell_length).sum();
            assert!(
                width <= total_width,
                "line width {width} exceeds total_width {total_width}"
            );
        }
    }

    #[test]
    fn test_columns_zero_width() {
        let cols = Columns::from_strings(&["A", "B"]);
        let lines = cols.render(0);
        // Zero width should still produce the correct number of rows,
        // but each line must be zero-width to avoid overflow.
        assert_eq!(lines.len(), 2);
        for line in &lines {
            let width: usize = line.iter().map(Segment::cell_length).sum();
            assert_eq!(width, 0);
        }
    }

    #[test]
    fn test_columns_many_items() {
        // Test with many items to verify row calculation
        let items: Vec<&str> = (0..20).map(|_| "X").collect();
        let cols = Columns::from_strings(&items).column_count(4);

        let lines = cols.render(40);

        // 20 items / 4 columns = 5 rows
        assert_eq!(lines.len(), 5);
    }

    #[test]
    fn test_columns_wide_unicode() {
        // Test with CJK characters (2 cells wide each)
        let items = vec![
            vec![Segment::new("你好", None)], // 4 cells
            vec![Segment::new("世界", None)], // 4 cells
        ];
        let cols = Columns::new(items).column_count(2).gutter(2);

        let lines = cols.render(20);
        assert_eq!(lines.len(), 1);
    }

    #[test]
    fn test_columns_content_width_calculation() {
        // Verify content-based width calculation
        let cols = Columns::from_strings(&["Short", "Much Longer Item"])
            .column_count(2)
            .equal_width(false)
            .expand(false);

        let widths = cols.calculate_column_widths(40, 2, &measurements(&cols, 40));

        // Without equal_width, columns can have different widths based on content
        // Both should be within bounds
        assert_eq!(widths.len(), 2);
    }

    #[test]
    fn test_columns_expand_distribution() {
        let cols = Columns::from_strings(&["A", "B"])
            .column_count(2)
            .gutter(2)
            .expand(true);

        let widths = cols.calculate_column_widths(20, 2, &measurements(&cols, 20));

        // With gutter=2, available = 18, so columns should fill that
        let total: usize = widths.iter().sum();
        assert!(total > 0);
    }

    #[test]
    fn test_columns_right_align() {
        let cols = Columns::from_strings(&["X"])
            .column_count(1)
            .expand(true)
            .equal_width(true)
            .align(AlignMethod::Right);

        let lines = cols.render(20);
        let text: String = lines[0].iter().map(|s| s.text.as_ref()).collect();

        // Content should be right-aligned (leading spaces)
        assert!(text.starts_with(' '));
    }

    #[test]
    fn test_columns_padding_applied() {
        let cols = Columns::from_strings(&["X"]).column_count(1).padding(2);

        let lines = cols.render(20);
        let text: String = lines[0].iter().map(|s| s.text.as_ref()).collect();

        // Should have padding around content
        assert!(text.starts_with("  ")); // 2 spaces padding
    }

    #[test]
    fn test_columns_max_width_limits_expansion() {
        // Without max_width, columns expand to fill 400 columns
        let cols = Columns::from_strings(&["A", "B", "C"])
            .column_count(3)
            .gutter(2)
            .expand(true)
            .max_width(60);

        let lines = cols.render(400); // Simulating very wide terminal
        let text: String = lines[0].iter().map(|s| s.text.as_ref()).collect();

        // Width should be capped at 60, not 400
        assert!(
            text.len() <= 60,
            "Output width {} exceeds max_width 60",
            text.len()
        );
    }

    #[test]
    fn test_columns_max_width_no_effect_on_narrow_terminal() {
        // max_width should not affect narrow terminals
        let cols = Columns::from_strings(&["A", "B"])
            .column_count(2)
            .gutter(2)
            .expand(true)
            .max_width(100);

        let lines = cols.render(40); // Narrow terminal
        let text: String = lines[0].iter().map(|s| s.text.as_ref()).collect();

        // Should use actual terminal width (40), not max_width (100)
        assert!(
            text.len() <= 40,
            "Output width {} exceeds terminal width 40",
            text.len()
        );
    }

    #[test]
    fn test_columns_at_400_width_without_max_causes_spread() {
        // This test demonstrates the bug: without max_width, columns spread too wide
        let cols = Columns::from_strings(&["A", "B", "C"])
            .column_count(3)
            .gutter(4)
            .expand(true);

        let lines = cols.render(400);
        let text: String = lines[0].iter().map(|s| s.text.as_ref()).collect();

        // Without max_width, output fills the 400 column width
        // This contains excessive whitespace (30+ consecutive spaces)
        let has_excessive_whitespace = text.contains(&" ".repeat(30));
        assert!(
            has_excessive_whitespace,
            "Expected excessive whitespace without max_width constraint"
        );
    }

    #[test]
    fn test_columns_at_400_width_with_max_prevents_spread() {
        // With max_width, excessive spreading is prevented
        let cols = Columns::from_strings(&["A", "B", "C"])
            .column_count(3)
            .gutter(4)
            .expand(true)
            .max_width(60);

        let lines = cols.render(400);
        let text: String = lines[0].iter().map(|s| s.text.as_ref()).collect();

        // With max_width=60, no runs of 30+ consecutive spaces
        let has_excessive_whitespace = text.contains(&" ".repeat(30));
        assert!(
            !has_excessive_whitespace,
            "max_width should prevent excessive whitespace runs"
        );
    }
}
