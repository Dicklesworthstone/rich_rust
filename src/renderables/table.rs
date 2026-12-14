//! Table - structured data display with columns and rows.
//!
//! A [`Table`] renders data in a grid with configurable columns,
//! optional headers/footers, and flexible styling. Tables support:
//!
//! - Automatic sizing that keeps words and measured children intact when they fit
//! - Fixed, minimum, and maximum column widths
//! - Text wrapping and overflow handling
//! - Header and footer rows
//! - Cell-level styling and alignment
//! - Unicode and ASCII box characters
//!
//! # Examples
//!
//! ## Basic Table
//!
//! ```
//! use rich_rust::renderables::table::{Table, Column, Row, Cell};
//!
//! let mut table = Table::new()
//!     .with_column(Column::new("Name"))
//!     .with_column(Column::new("Age"));
//! table.add_row_cells(["Alice", "30"]);
//! table.add_row_cells(["Bob", "25"]);
//!
//! // Render at 40 characters width
//! let segments = table.render(40);
//! for seg in segments {
//!     print!("{}", seg.text);
//! }
//! ```
//!
//! ## Styled Table
//!
//! ```
//! use rich_rust::renderables::table::{Table, Column, Row, VerticalAlign};
//! use rich_rust::style::Style;
//! use rich_rust::text::JustifyMethod;
//!
//! let table = Table::new()
//!     .title("Employee Directory")
//!     .with_column(Column::new("Name")
//!         .style(Style::new().bold())
//!         .min_width(15))
//!     .with_column(Column::new("Department")
//!         .justify(JustifyMethod::Center))
//!     .with_column(Column::new("Salary")
//!         .justify(JustifyMethod::Right));
//! ```
//!
//! ## Column Configuration
//!
//! Columns support various configuration options:
//!
//! - `width(n)`: Fixed width in characters
//! - `min_width(n)`: Minimum width
//! - `max_width(n)`: Maximum width
//! - `justify(method)`: Left, right, center, or full justification
//! - `no_wrap`: Disable text wrapping
//! - `highlight(enabled)`: Override automatic highlighting for this column
//! - `style(s)`: Apply a style to cell content

use crate::r#box::{ASCII, BoxChars, HEAVY_HEAD, RowLevel};
use crate::console::{Console, ConsoleOptions};
use crate::markup;
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::Renderable;
use crate::segment::{Segment, adjust_line_length};
use crate::style::Style;
use crate::text::{JustifyMethod, OverflowMethod, Text};
use std::borrow::{Borrow, Cow};
use std::cell::OnceCell;
use std::fmt;
use std::sync::Arc;

// PaddingDimensions is available but not needed for current implementation

/// Vertical alignment methods for cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VerticalAlign {
    /// Align to top of cell.
    #[default]
    Top,
    /// Align to middle of cell.
    Middle,
    /// Align to bottom of cell.
    Bottom,
}

/// Column definition for a table.
#[derive(Debug, Clone)]
pub struct Column<T = Text> {
    /// Header cell.
    pub header: T,
    /// Footer cell.
    pub footer: T,
    /// Style for header.
    pub header_style: Style,
    /// Style for footer.
    pub footer_style: Style,
    /// Style for cell content.
    pub style: Style,
    /// Content justification.
    pub justify: JustifyMethod,
    /// Vertical alignment.
    pub vertical: VerticalAlign,
    /// Overflow handling.
    pub overflow: OverflowMethod,
    /// Fixed width.
    pub width: Option<usize>,
    /// Minimum width.
    pub min_width: Option<usize>,
    /// Maximum width.
    pub max_width: Option<usize>,
    /// Ratio for flexible sizing.
    pub ratio: Option<usize>,
    /// Disable text wrapping.
    pub no_wrap: bool,
    /// Override the table's automatic highlighting for this column.
    pub highlight: Option<bool>,
}

impl Default for Column {
    fn default() -> Self {
        Self::new("")
    }
}

impl<T> Column<T> {
    fn with_labels(header: T, footer: T) -> Self {
        Self {
            header,
            footer,
            header_style: Style::new(),
            footer_style: Style::new(),
            style: Style::new(),
            justify: JustifyMethod::Left,
            vertical: VerticalAlign::Top,
            overflow: OverflowMethod::Fold,
            width: None,
            min_width: None,
            max_width: None,
            ratio: None,
            no_wrap: false,
            highlight: None,
        }
    }
}

impl Column {
    /// Create a new column with a header.
    #[must_use]
    pub fn new(header: impl Into<Text>) -> Self {
        Self::with_labels(header.into(), Text::new(""))
    }
}

impl<'a> Column<TableEntry<'a>> {
    /// Create a column with rich header and footer cells. Their contents
    /// participate in layout only while the corresponding row is visible.
    /// Use [`TableEntry::measurable`] for children with a natural width.
    #[must_use]
    pub fn from_entries(
        header: impl Into<TableEntry<'a>>,
        footer: impl Into<TableEntry<'a>>,
    ) -> Self {
        Self::with_labels(header.into(), footer.into())
    }
}

impl<T> Column<T> {
    /// Set the footer.
    #[must_use]
    pub fn footer(mut self, footer: impl Into<T>) -> Self {
        self.footer = footer.into();
        self
    }

    /// Set header style.
    #[must_use]
    pub fn header_style(mut self, style: Style) -> Self {
        self.header_style = style;
        self
    }

    /// Set footer style.
    #[must_use]
    pub fn footer_style(mut self, style: Style) -> Self {
        self.footer_style = style;
        self
    }

    /// Set cell style.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set content justification.
    #[must_use]
    pub fn justify(mut self, justify: JustifyMethod) -> Self {
        self.justify = justify;
        self
    }

    /// Set vertical alignment.
    #[must_use]
    pub fn vertical(mut self, align: VerticalAlign) -> Self {
        self.vertical = align;
        self
    }

    /// Set fixed width.
    #[must_use]
    pub fn width(mut self, width: usize) -> Self {
        self.width = Some(width);
        self
    }

    /// Set minimum width.
    #[must_use]
    pub fn min_width(mut self, width: usize) -> Self {
        self.min_width = Some(width);
        self
    }

    /// Set maximum width.
    #[must_use]
    pub fn max_width(mut self, width: usize) -> Self {
        self.max_width = Some(width);
        self
    }

    /// Set overflow handling.
    #[must_use]
    pub fn overflow(mut self, overflow: OverflowMethod) -> Self {
        self.overflow = overflow;
        self
    }

    /// Set the ratio used to share the space in an expanding table.
    ///
    /// Positive ratios divide the available width after content-sized columns.
    /// When positive ratios are present, zero-ratio columns retain their content
    /// widths. This deliberately avoids Python Rich's position-dependent sizing
    /// of zero-ratio columns. With no positive ratios, expansion uses content widths.
    #[must_use]
    pub fn ratio(mut self, ratio: usize) -> Self {
        self.ratio = Some(ratio);
        self
    }

    /// Disable text wrapping.
    #[must_use]
    pub fn no_wrap(mut self) -> Self {
        self.no_wrap = true;
        self
    }

    /// Override [`Table::highlight`] for the header, body and footer of this column.
    #[must_use]
    pub fn highlight(mut self, enabled: bool) -> Self {
        self.highlight = Some(enabled);
        self
    }
}

impl From<Column> for Column<TableEntry<'_>> {
    fn from(column: Column) -> Self {
        Self {
            header: column.header.into(),
            footer: column.footer.into(),
            header_style: column.header_style,
            footer_style: column.footer_style,
            style: column.style,
            justify: column.justify,
            vertical: column.vertical,
            overflow: column.overflow,
            width: column.width,
            min_width: column.min_width,
            max_width: column.max_width,
            ratio: column.ratio,
            no_wrap: column.no_wrap,
            highlight: column.highlight,
        }
    }
}

/// A table cell.
#[derive(Debug, Clone)]
pub struct Cell {
    /// Cell content.
    pub content: Text,
    /// Cell-specific style (overrides column style).
    pub style: Option<Style>,
}

impl Cell {
    /// Create a new cell with plain text content.
    ///
    /// This method does NOT parse Rich markup syntax. If you pass `"[bold]text[/]"`,
    /// the literal string `"[bold]text[/]"` will be displayed in the cell.
    ///
    /// Use [`Cell::from_markup`] if you want to parse Rich markup tags.
    ///
    /// # Examples
    ///
    /// ```
    /// use rich_rust::renderables::table::Cell;
    ///
    /// // Plain text - markup is NOT parsed
    /// let cell = Cell::new("[bold]text[/]");
    /// assert_eq!(cell.content.plain(), "[bold]text[/]"); // Literal text
    ///
    /// // Compare with from_markup which DOES parse:
    /// let styled_cell = Cell::from_markup("[bold]text[/]");
    /// assert_eq!(styled_cell.content.plain(), "text"); // Markup removed
    /// ```
    #[must_use]
    pub fn new(content: impl Into<Text>) -> Self {
        Self {
            content: content.into(),
            style: None,
        }
    }

    /// Create a new cell from markup string.
    ///
    /// This parses Rich markup syntax like `[bold]text[/]` or `[red]colored[/]`.
    ///
    /// # Examples
    ///
    /// ```
    /// use rich_rust::renderables::table::Cell;
    ///
    /// // Styled cell using markup
    /// let cell = Cell::from_markup("[bold green]Success[/]");
    ///
    /// // Mixed markup
    /// let cell = Cell::from_markup("Status: [red]FAIL[/]");
    /// ```
    #[must_use]
    pub fn from_markup(content: &str) -> Self {
        Self {
            content: markup::render_or_plain(content),
            style: None,
        }
    }

    /// Set cell style.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }
}

impl<T: Into<Text>> From<T> for Cell {
    fn from(value: T) -> Self {
        Cell::new(value)
    }
}

/// A table child that can report its natural width before rendering.
///
/// Implementing both protocols automatically provides this combined trait.
pub trait MeasurableTableCell: Renderable + RichMeasure {}
impl<T: Renderable + RichMeasure> MeasurableTableCell for T {}

/// Contents of a table cell. A nested renderable receives its allocated column width.
///
/// Children may be owned or borrow data for the lifetime of the table. Cloning
/// an entry shares the child without cloning it or formatting it eagerly.
#[derive(Clone)]
pub enum TableEntry<'a> {
    /// Text with an optional cell-specific style.
    Text(Box<Cell>),
    /// An owned or borrowed renderable shared when the table is cloned.
    Renderable(Arc<dyn Renderable + Send + Sync + 'a>),
    /// A child whose natural width participates in column allocation.
    Measurable(Arc<dyn MeasurableTableCell + Send + Sync + 'a>),
}

impl<'a> TableEntry<'a> {
    /// Place an owned or borrowed renderable in a cell using the enclosing console.
    #[must_use]
    pub fn renderable(child: impl Renderable + Send + Sync + 'a) -> Self {
        Self::Renderable(Arc::new(child))
    }

    /// Place a child in a naturally sized cell without speculative rendering.
    ///
    /// Both measurement and rendering receive the enclosing console. Use this
    /// for nested tables, panels, and other children implementing `RichMeasure`.
    #[must_use]
    pub fn measurable(child: impl MeasurableTableCell + Send + Sync + 'a) -> Self {
        Self::Measurable(Arc::new(child))
    }

    fn cell_style(&self) -> Option<Style> {
        match self {
            Self::Text(cell) => cell.style.clone(),
            Self::Renderable(_) | Self::Measurable(_) => None,
        }
    }
}

impl<T: Into<Cell>> From<T> for TableEntry<'_> {
    fn from(value: T) -> Self {
        Self::Text(Box::new(value.into()))
    }
}

impl fmt::Debug for TableEntry<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(cell) => fmt::Debug::fmt(cell, f),
            Self::Renderable(_) => f.write_str("Renderable(..)"),
            Self::Measurable(_) => f.write_str("Measurable(..)"),
        }
    }
}

/// A table row. The default cell type accepts text, including styled text spans.
#[derive(Debug, Clone)]
pub struct Row<T = Cell> {
    /// Cells in this row.
    pub cells: Vec<T>,
    /// Row-level style.
    pub style: Style,
    /// Draw separator after this row.
    pub end_section: bool,
}

impl<T> Default for Row<T> {
    fn default() -> Self {
        Self {
            cells: Vec::new(),
            style: Style::default(),
            end_section: false,
        }
    }
}

impl Row {
    /// Create a new row with cells.
    #[must_use]
    pub fn new(cells: Vec<Cell>) -> Self {
        Self {
            cells,
            ..Self::default()
        }
    }
}

impl<'a> Row<TableEntry<'a>> {
    /// Create a row containing text and nested renderables.
    #[must_use]
    pub fn from_entries(cells: impl IntoIterator<Item = TableEntry<'a>>) -> Self {
        Self {
            cells: cells.into_iter().collect(),
            ..Self::default()
        }
    }
}

impl<T> Row<T> {
    /// Set row style.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Mark this row as ending a section.
    #[must_use]
    pub fn end_section(mut self) -> Self {
        self.end_section = true;
        self
    }
}

impl From<Vec<Cell>> for Row {
    fn from(cells: Vec<Cell>) -> Self {
        Self::new(cells)
    }
}

/// A data table with columns and rows.
///
/// [`ConsoleOptions::height_limit`] limits output to a prefix of physical rows.
/// An explicit [`ConsoleOptions::height`] also limits the prefix, capped by
/// [`ConsoleOptions::max_height`]. Without either bound, the full table is
/// rendered for normal scrolling output. If all columns are top-aligned, the
/// table passes its remaining row budget to nested renderables. Middle and
/// bottom alignment use the natural height of every cell to position content.
///
/// Cells, headers, and footers may borrow renderables or application data for
/// `'a`. A table containing only owned data can be `Table<'static>` and used in
/// Live and Layout. Borrowed tables compose in borrowing containers such as
/// Panel and Columns, retaining their `Send + Sync` guarantees.
///
/// ```
/// use rich_rust::prelude::*;
///
/// let values = vec!["queued", "running"];
/// let table = Table::grid().with_row_cells([
///     TableEntry::from("Jobs"),
///     TableEntry::measurable(Pretty::new(&values)),
/// ]);
/// Console::new().print_renderable(&table);
/// ```
#[derive(Debug, Clone)]
pub struct Table<'a> {
    /// Column definitions.
    columns: Vec<Column<TableEntry<'a>>>,
    /// Data rows.
    rows: Vec<Row<TableEntry<'a>>>,
    /// Table title.
    title: Option<Text>,
    /// Table caption (below).
    caption: Option<Text>,
    /// Fixed width.
    width: Option<usize>,
    /// Minimum width.
    min_width: Option<usize>,
    /// Box style.
    box_style: Option<BoxChars>,
    /// Force ASCII boxes.
    safe_box: Option<bool>,
    /// Cell padding (horizontal, vertical).
    padding: (usize, usize),
    /// Collapse padding between cells.
    collapse_padding: bool,
    /// Pad outer edges.
    pad_edge: bool,
    /// Expand to fill width.
    expand: bool,
    /// Show header row.
    show_header: bool,
    /// Show footer row.
    show_footer: bool,
    /// Show left/right edges.
    show_edge: bool,
    /// Show lines between rows.
    show_lines: bool,
    /// Extra blank lines between rows.
    leading: usize,
    /// Base style for the table frame (combined with `border_style`).
    style: Style,
    /// Alternating row styles.
    row_styles: Vec<Style>,
    /// Override automatic highlighting unless a column supplies its own setting.
    highlight: Option<bool>,
    /// Explicit header style; otherwise resolved from the active console theme.
    header_style: Option<Style>,
    /// Explicit footer style; otherwise resolved from the active console theme.
    footer_style: Option<Style>,
    /// Border style.
    border_style: Style,
    /// Explicit title style; otherwise resolved from the active console theme.
    title_style: Option<Style>,
    /// Explicit caption style; otherwise resolved from the active console theme.
    caption_style: Option<Style>,
    /// Title justification.
    title_justify: JustifyMethod,
    /// Caption justification.
    caption_justify: JustifyMethod,
}

/// Geometry and hidden-row width hints shared by all table rendering paths.
#[derive(Clone, Copy)]
struct TableRenderOptions<'a> {
    max_width: usize,
    safe_box: bool,
    height: Option<usize>,
    omitted_row_widths: &'a [Measurement],
}

/// Standalone tables need a console only for renderable children or explicit
/// highlighting. Share one lazy fallback across measurement and visible rows.
#[derive(Default)]
struct CellContext<'a> {
    console: Option<&'a Console>,
    options: Option<&'a ConsoleOptions>,
    fallback: OnceCell<Box<Console>>,
}

impl<'a> CellContext<'a> {
    fn active(console: &'a Console, options: &'a ConsoleOptions) -> Self {
        Self {
            console: Some(console),
            options: Some(options),
            ..Self::default()
        }
    }

    fn for_column(
        &self,
        column: &Column<TableEntry<'_>>,
        table_highlight: Option<bool>,
        width: usize,
    ) -> (&Console, ConsoleOptions) {
        let console = self
            .console
            .unwrap_or_else(|| self.fallback.get_or_init(Box::default));
        let mut options = self.options.cloned().unwrap_or_else(|| console.options());
        options.size.width = width;
        options.max_width = width;
        options.min_width = 0;
        options.height = None;
        options.height_limit = None;
        options.justify = Some(column.justify);
        options.overflow = Some(column.overflow);
        options.no_wrap = column.no_wrap.then_some(true);
        options.highlight = column.highlight.or(table_highlight).or(options.highlight);
        (console, options)
    }
}

/// Resolve semantic defaults once per render without cloning the table's rows.
struct TableRoleStyles {
    header: Style,
    footer: Style,
    title: Style,
    caption: Style,
}

/// Collect complete table rows without generating output below an explicit height.
struct TableRenderBuffer {
    segments: Vec<Segment<'static>>,
    remaining_lines: Option<usize>,
}

impl TableRenderBuffer {
    fn new(height: Option<usize>) -> Self {
        Self {
            segments: Vec::new(),
            remaining_lines: height,
        }
    }

    fn is_full(&self) -> bool {
        self.remaining_lines == Some(0)
    }

    fn remaining_height(&self) -> usize {
        self.remaining_lines.unwrap_or(usize::MAX)
    }

    fn push(&mut self, mut segment: Segment<'static>) {
        if let Some(remaining) = self.remaining_lines.as_mut() {
            if *remaining == 0 {
                return;
            }
            if !segment.is_control() {
                let mut completed = 0;
                let mut end = segment.text.len();
                for (index, _) in segment.text.match_indices('\n') {
                    completed += 1;
                    if completed == *remaining {
                        end = index + 1;
                        break;
                    }
                }
                *remaining -= completed;
                if end < segment.text.len() {
                    segment.text = segment.text[..end].to_owned().into();
                }
            }
        }
        self.segments.push(segment);
    }

    fn extend(&mut self, segments: impl IntoIterator<Item = Segment<'static>>) {
        if self.remaining_lines.is_none() {
            self.segments.extend(segments);
        } else {
            for segment in segments {
                if self.is_full() {
                    break;
                }
                self.push(segment);
            }
        }
    }
}

impl Default for Table<'_> {
    fn default() -> Self {
        Self {
            columns: Vec::new(),
            rows: Vec::new(),
            title: None,
            caption: None,
            width: None,
            min_width: None,
            box_style: Some(HEAVY_HEAD),
            safe_box: None,
            padding: (1, 0),
            collapse_padding: false,
            pad_edge: true,
            expand: false,
            show_header: true,
            show_footer: false,
            show_edge: true,
            show_lines: false,
            leading: 0,
            style: Style::new(),
            row_styles: Vec::new(),
            highlight: None,
            header_style: None,
            footer_style: None,
            border_style: Style::new(),
            title_style: None,
            caption_style: None,
            title_justify: JustifyMethod::Center,
            caption_justify: JustifyMethod::Center,
        }
    }
}

impl<'a> Table<'a> {
    /// Create a new empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a borderless grid with no header or outer padding.
    ///
    /// Rows create columns as needed. Set horizontal padding to leave a gutter
    /// between columns, for example when positioning labels next to values.
    #[must_use]
    pub fn grid() -> Self {
        Self {
            box_style: None,
            show_header: false,
            show_edge: false,
            padding: (0, 0),
            pad_edge: false,
            collapse_padding: true,
            ..Self::default()
        }
    }

    /// Add a column to the table.
    pub fn add_column(&mut self, column: Column) {
        self.add_column_entries(column.into());
    }

    /// Add a column with text or nested renderables in its header and footer.
    pub fn add_column_entries(&mut self, column: Column<TableEntry<'a>>) {
        self.columns.push(column);
    }

    /// Add multiple columns to the table.
    pub fn add_columns(&mut self, columns: impl IntoIterator<Item = Column>) {
        self.columns
            .extend(columns.into_iter().map(Column::<TableEntry>::from));
    }

    /// Add a column (builder pattern).
    #[must_use]
    pub fn with_column(mut self, column: Column) -> Self {
        self.add_column(column);
        self
    }

    /// Add a column with renderable header or footer cells (builder pattern).
    #[must_use]
    pub fn with_column_entries(mut self, column: Column<TableEntry<'a>>) -> Self {
        self.add_column_entries(column);
        self
    }

    /// Add multiple columns (builder pattern).
    #[must_use]
    pub fn with_columns(mut self, columns: impl IntoIterator<Item = Column>) -> Self {
        self.add_columns(columns);
        self
    }

    /// Add a row, creating unnamed columns for any extra cells.
    pub fn add_row(&mut self, row: Row) {
        self.add_row_entries(Row {
            cells: row.cells.into_iter().map(TableEntry::from).collect(),
            style: row.style,
            end_section: row.end_section,
        });
    }

    /// Add a row of text and renderables with its own style and section boundary.
    pub fn add_row_entries(&mut self, row: Row<TableEntry<'a>>) {
        if row.cells.len() > self.columns.len() {
            self.columns
                .resize_with(row.cells.len(), || Column::from_entries("", ""));
        }
        self.rows.push(row);
    }

    /// Add multiple rows to the table.
    pub fn add_rows(&mut self, rows: impl IntoIterator<Item = Row>) {
        for row in rows {
            self.add_row(row);
        }
    }

    /// Add a row (builder pattern).
    #[must_use]
    pub fn with_row(mut self, row: Row) -> Self {
        self.add_row(row);
        self
    }

    /// Add multiple rows (builder pattern).
    #[must_use]
    pub fn with_rows(mut self, rows: impl IntoIterator<Item = Row>) -> Self {
        self.add_rows(rows);
        self
    }

    /// Add a row from cell values.
    ///
    /// This does **NOT** parse Rich markup. If you pass strings like
    /// `"[bold]text[/]"`, the literal markup will be shown. Use
    /// [`Table::add_row_markup`] if you want markup parsing.
    pub fn add_row_cells<T: Into<TableEntry<'a>>>(&mut self, cells: impl IntoIterator<Item = T>) {
        self.add_row_entries(Row::from_entries(cells.into_iter().map(Into::into)));
    }

    /// Add a row from cell values (builder pattern).
    #[must_use]
    pub fn with_row_cells<T: Into<TableEntry<'a>>>(
        mut self,
        cells: impl IntoIterator<Item = T>,
    ) -> Self {
        self.add_row_cells(cells);
        self
    }

    /// Add a row from markup strings.
    ///
    /// Each string is parsed as Rich markup syntax.
    ///
    /// # Examples
    ///
    /// ```
    /// use rich_rust::renderables::table::Table;
    ///
    /// let mut table = Table::new();
    /// table.add_row_markup(["[bold]Name[/]", "[green]Status[/]"]);
    /// ```
    pub fn add_row_markup<S: AsRef<str>>(&mut self, cells: impl IntoIterator<Item = S>) {
        self.add_row_cells(cells.into_iter().map(|s| Cell::from_markup(s.as_ref())));
    }

    /// Add a row from markup strings (builder pattern).
    #[must_use]
    pub fn with_row_markup<S: AsRef<str>>(mut self, cells: impl IntoIterator<Item = S>) -> Self {
        self.add_row_markup(cells);
        self
    }

    /// Set the title.
    #[must_use]
    pub fn title(mut self, title: impl Into<Text>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Set the caption.
    #[must_use]
    pub fn caption(mut self, caption: impl Into<Text>) -> Self {
        self.caption = Some(caption.into());
        self
    }

    /// Set fixed width.
    #[must_use]
    pub fn width(mut self, width: usize) -> Self {
        self.width = Some(width);
        self
    }

    /// Set minimum width.
    #[must_use]
    pub fn min_width(mut self, width: usize) -> Self {
        self.min_width = Some(width);
        self
    }

    /// Set the box style, copying its characters into the table.
    ///
    /// Accepts an owned configuration or a reference, including a locally
    /// constructed [`BoxChars`]. Later changes to that configuration do not
    /// affect this table, and the table does not borrow it.
    #[must_use]
    pub fn box_style(mut self, style: impl Borrow<BoxChars>) -> Self {
        self.box_style = Some(style.borrow().clone());
        self
    }

    /// Use ASCII boxes.
    #[must_use]
    pub fn ascii(mut self) -> Self {
        self.box_style = Some(ASCII);
        self.safe_box = Some(true);
        self
    }

    /// Set safe box mode.
    #[must_use]
    pub fn safe_box(mut self, safe: bool) -> Self {
        self.safe_box = Some(safe);
        self
    }

    /// Set cell padding.
    #[must_use]
    pub fn padding(mut self, horizontal: usize, vertical: usize) -> Self {
        self.padding = (horizontal, vertical);
        self
    }

    /// Collapse padding between cells.
    #[must_use]
    pub fn collapse_padding(mut self, collapse: bool) -> Self {
        self.collapse_padding = collapse;
        self
    }

    /// Set whether to pad outer edges.
    #[must_use]
    pub fn pad_edge(mut self, pad: bool) -> Self {
        self.pad_edge = pad;
        self
    }

    /// Set whether to expand to fill width.
    #[must_use]
    pub fn expand(mut self, expand: bool) -> Self {
        self.expand = expand;
        self
    }

    /// Set whether to show header.
    #[must_use]
    pub fn show_header(mut self, show: bool) -> Self {
        self.show_header = show;
        self
    }

    /// Set whether to show footer.
    #[must_use]
    pub fn show_footer(mut self, show: bool) -> Self {
        self.show_footer = show;
        self
    }

    /// Set whether to show edges.
    #[must_use]
    pub fn show_edge(mut self, show: bool) -> Self {
        self.show_edge = show;
        self
    }

    /// Set whether to show lines between rows.
    #[must_use]
    pub fn show_lines(mut self, show: bool) -> Self {
        self.show_lines = show;
        self
    }

    /// Set the number of extra blank lines between rows.
    #[must_use]
    pub fn leading(mut self, leading: usize) -> Self {
        self.leading = leading;
        self
    }

    /// Set the base style for the table frame.
    ///
    /// As in Python Rich, `border_style` overrides this style. Cell content,
    /// titles, and captions keep their own styles; use column, row, header,
    /// footer, or cell styles to format them.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set border style, overriding the table frame's base style.
    #[must_use]
    pub fn border_style(mut self, style: Style) -> Self {
        self.border_style = style;
        self
    }

    /// Override the console's `table.title` style. Text spans still take precedence.
    #[must_use]
    pub fn title_style(mut self, style: Style) -> Self {
        self.title_style = Some(style);
        self
    }

    /// Override the console's `table.caption` style. Text spans still take precedence.
    #[must_use]
    pub fn caption_style(mut self, style: Style) -> Self {
        self.caption_style = Some(style);
        self
    }

    /// Set title justification.
    #[must_use]
    pub fn title_justify(mut self, justify: JustifyMethod) -> Self {
        self.title_justify = justify;
        self
    }

    /// Set caption justification.
    #[must_use]
    pub fn caption_justify(mut self, justify: JustifyMethod) -> Self {
        self.caption_justify = justify;
        self
    }

    /// Override the console's `table.header` style, beneath column and cell styles.
    #[must_use]
    pub fn header_style(mut self, style: Style) -> Self {
        self.header_style = Some(style);
        self
    }

    /// Override the console's `table.footer` style, beneath column and cell styles.
    #[must_use]
    pub fn footer_style(mut self, style: Style) -> Self {
        self.footer_style = Some(style);
        self
    }

    /// Set alternating row styles.
    ///
    /// Stripes override column styles, while each explicit [`Row::style`]
    /// overrides its stripe. Cell styles and styled content apply last.
    #[must_use]
    pub fn row_styles(mut self, styles: Vec<Style>) -> Self {
        self.row_styles = styles;
        self
    }

    /// Apply the active console's highlighter to text cells before wrapping.
    ///
    /// By default text cells retain only their supplied styles, and nested
    /// renderables inherit the console's highlighting setting. An explicit
    /// setting also reaches nested renderables through their console options.
    /// Their output is never highlighted a second time. [`Column::highlight`]
    /// overrides this setting independently of builder order.
    ///
    /// ```
    /// use rich_rust::renderables::{Column, Table};
    ///
    /// let table = Table::new()
    ///     .highlight(true)
    ///     .with_column(Column::new("Identifier").highlight(false))
    ///     .with_column(Column::new("Value"))
    ///     .with_row_cells(["123", "True"]);
    /// ```
    #[must_use]
    pub fn highlight(mut self, enabled: bool) -> Self {
        self.highlight = Some(enabled);
        self
    }

    /// Get the effective box characters.
    fn effective_box(&self, safe: bool) -> Option<&BoxChars> {
        let style = self.box_style.as_ref()?;
        Some(if safe && !style.ascii { &ASCII } else { style })
    }

    fn column_padding(&self, index: usize, count: usize) -> (bool, bool) {
        let left = if index == 0 {
            self.pad_edge
        } else {
            !self.collapse_padding
        };
        (left, index + 1 < count || self.pad_edge)
    }

    /// Border cells and horizontal padding slots, excluding cell content.
    fn decoration_counts(&self, count: usize) -> (usize, usize) {
        let gaps = count.saturating_sub(1);
        let borders = if self.box_style.is_some() {
            gaps.saturating_add(2 * usize::from(self.show_edge))
        } else {
            0
        };
        let padding = gaps
            .saturating_mul(1 + usize::from(!self.collapse_padding))
            .saturating_add(2 * usize::from(self.pad_edge));
        (borders, padding)
    }

    fn width_overhead(&self, count: usize) -> usize {
        let (borders, padding) = self.decoration_counts(count);
        borders.saturating_add(padding.saturating_mul(self.padding.0))
    }

    /// Decorations are accounted for by the table. Unmeasured children may
    /// share spare cells after all natural widths have been allocated.
    fn measure_column(
        &self,
        index: usize,
        available: usize,
        accumulated: Measurement,
        context: &CellContext<'_>,
    ) -> (Measurement, bool) {
        let column = &self.columns[index];
        if let Some(width) = column.width {
            return (Measurement::exact(width), false);
        }
        let mut size = accumulated;
        let mut flexible = false;
        let budget = available.min(column.max_width.unwrap_or(usize::MAX));
        let entries = self
            .show_header
            .then_some(&column.header)
            .into_iter()
            .chain(self.rows.iter().filter_map(|row| row.cells.get(index)))
            .chain(self.show_footer.then_some(&column.footer));
        for entry in entries {
            let cell = match entry {
                TableEntry::Text(cell) if cell.content.no_wrap || column.no_wrap => {
                    Measurement::exact(cell.content.natural_width())
                }
                TableEntry::Text(cell) => cell.content.natural_measurement(),
                TableEntry::Measurable(child) => {
                    let (console, options) = context.for_column(column, self.highlight, budget);
                    Measurement::get(console, &options, Some(child.as_ref()))
                }
                TableEntry::Renderable(_) => {
                    flexible = true;
                    continue;
                }
            };
            size = size.union(&cell);
        }
        if column.no_wrap {
            size.minimum = size.maximum;
        }
        (
            size.clamp(Some(column.min_width.unwrap_or(1)), column.max_width),
            flexible,
        )
    }

    #[cfg(test)]
    fn calculate_widths(&self, max_width: usize) -> Vec<usize> {
        self.calculate_widths_with(max_width, &[], &CellContext::default())
    }

    fn calculate_widths_with(
        &self,
        max_width: usize,
        omitted_row_widths: &[Measurement],
        context: &CellContext<'_>,
    ) -> Vec<usize> {
        if self.columns.is_empty() {
            return Vec::new();
        }

        let num_cols = self.columns.len();
        let base_max_width = self.width.unwrap_or(max_width).min(max_width);

        let overhead = self.width_overhead(num_cols);
        let available = base_max_width.saturating_sub(overhead);

        // Unknown children share leftover space. Measured children contribute
        // natural widths without being rendered during allocation.
        let mut flexible_cells = Vec::new();
        let mut natural_minimums = Vec::with_capacity(num_cols);
        let mut widths: Vec<usize> = self
            .columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                let (measurement, unmeasured) = self.measure_column(
                    index,
                    available,
                    omitted_row_widths.get(index).copied().unwrap_or_default(),
                    context,
                );
                natural_minimums.push(measurement.minimum);
                let width = measurement.maximum;
                let maximum = column.max_width.unwrap_or(usize::MAX);
                if unmeasured && width < maximum {
                    flexible_cells.push((index, maximum - width));
                }
                width
            })
            .collect();

        if self.expand || self.width.is_some() {
            self.allocate_ratio_widths(&mut widths, available);
        }

        // Multiple fixed or minimum widths may exceed even usize::MAX in
        // aggregate. Fit them before computing a usize total or giving a child
        // its dimensions; cropping the completed row is too late.
        let requested: u128 = widths.iter().map(|&width| width as u128).sum();
        if requested > available as u128 {
            widths = self.collapse_widths(&widths, natural_minimums, available);
        }
        let mut total: usize = widths.iter().sum();
        if !self.expand && self.width.is_none() && total < available && !flexible_cells.is_empty() {
            // Fill capped columns first so their unused share goes to other children.
            flexible_cells.sort_unstable_by_key(|&(index, capacity)| (capacity, index));
            let count = flexible_cells.len();
            for (position, (index, capacity)) in flexible_cells.into_iter().enumerate() {
                let extra = (available - total).div_ceil(count - position).min(capacity);
                widths[index] += extra;
                total += extra;
            }
        }

        let mut target_available = available;
        let mut should_expand = self.expand || self.width.is_some();

        if !should_expand && let Some(min_width) = self.min_width {
            let min_table_width = min_width.min(base_max_width);
            let min_available = min_table_width.saturating_sub(overhead);
            if total < min_available {
                target_available = min_available;
                should_expand = true;
            }
        }

        if should_expand && total < target_available {
            // Expand to fill target width
            Self::distribute_extra_width(&mut widths, target_available - total);
        }

        widths
    }

    /// Collapse column widths to fit available space.
    fn collapse_widths(
        &self,
        widths: &[usize],
        mut natural_minimums: Vec<usize>,
        available: usize,
    ) -> Vec<usize> {
        let mut total: u128 = widths.iter().map(|&width| width as u128).sum();
        if total <= available as u128 {
            return widths.to_vec();
        }

        // Fixed widths and configured minimums are preserved whenever they
        // fit. A maximum can cap a minimum, and no minimum may exceed the
        // column's actual requested width.
        let mut minimums: Vec<usize> = self
            .columns
            .iter()
            .zip(widths)
            .map(|(col, &width)| {
                let explicit_min = col.min_width.unwrap_or(1);
                col.width.unwrap_or(explicit_min).min(width)
            })
            .collect();
        // Wrappable cells can carry their remaining text onto the next line;
        // shrinking an unwrapped cell loses that text. Preserve unwrapped
        // widths until wrappable columns reach their configured floors.
        let mut widths = Cow::Borrowed(widths);
        if self.columns.iter().any(|column| column.no_wrap) {
            let preferred: Vec<usize> = self
                .columns
                .iter()
                .zip(widths.iter().zip(&minimums))
                .map(|(column, (&width, &minimum))| if column.no_wrap { width } else { minimum })
                .collect();
            let preferred_total: u128 = preferred.iter().map(|&width| width as u128).sum();
            if preferred_total <= available as u128 {
                minimums = preferred;
            } else {
                // Even the unwrapped content cannot fit. Divide the remaining
                // cells among it, still honoring feasible explicit minima.
                widths = Cow::Owned(preferred);
                total = preferred_total;
            }
        }
        // Use the same floors reported to fitting parents. Shrinking every
        // column toward a single cell can otherwise split a short identifier
        // or erase a wide glyph beside text that can wrap at spaces. Explicit
        // constraints and no-wrap priority still apply when the words or
        // measured children cannot all fit.
        for (floor, &width) in natural_minimums.iter_mut().zip(widths.iter()) {
            *floor = (*floor).min(width);
        }
        if natural_minimums
            .iter()
            .map(|&width| width as u128)
            .sum::<u128>()
            <= available as u128
        {
            minimums = natural_minimums;
        }
        let minimum_total: u128 = minimums.iter().map(|&width| width as u128).sum();

        if minimum_total > available as u128 {
            // Infeasible constraints must yield to the viewport. Cap the
            // widest columns first so short fixed-width status columns remain
            // readable instead of being cropped off the right of the row.
            let mut low = 0;
            let mut high = minimums.iter().copied().max().unwrap_or(0);
            while low < high {
                let middle = low + (high - low).div_ceil(2);
                let capped_total: u128 = minimums
                    .iter()
                    .map(|&width| width.min(middle) as u128)
                    .sum();
                if capped_total <= available as u128 {
                    low = middle;
                } else {
                    high = middle - 1;
                }
            }
            let mut result: Vec<usize> = minimums.iter().map(|&width| width.min(low)).collect();
            let mut remaining = available - result.iter().sum::<usize>();
            for (width, minimum) in result.iter_mut().zip(&minimums) {
                if remaining == 0 {
                    break;
                }
                if *width < *minimum {
                    *width += 1;
                    remaining -= 1;
                }
            }
            return result;
        }

        let minimum_total =
            usize::try_from(minimum_total).expect("feasible minimums fit in the available width");
        let extra = available - minimum_total;
        let shrinkable = total - minimum_total as u128;
        let mut result: Vec<usize> = widths
            .iter()
            .zip(&minimums)
            .map(|(&width, &minimum)| {
                // Retaining ceil(capacity * budget / total_capacity) is the
                // existing proportional shrink with its rounding direction.
                // Both factors fit usize, so their u128 product cannot overflow.
                let retained = ((width - minimum) as u128 * extra as u128).div_ceil(shrinkable);
                minimum + usize::try_from(retained).expect("retained width fits its budget")
            })
            .collect();

        // Match the established right-to-left rounding correction without
        // overflowing while summing independently rounded allocations.
        let rounded_total: u128 = result.iter().map(|&width| width as u128).sum();
        let mut excess = rounded_total.saturating_sub(available as u128);
        for (width, &minimum) in result.iter_mut().zip(&minimums).rev() {
            if excess == 0 {
                break;
            }
            let reduction = ((*width - minimum) as u128).min(excess);
            *width -= usize::try_from(reduction).expect("reduction cannot exceed column width");
            excess -= reduction;
        }
        result
    }

    /// Allocate the entire flexible budget before content-driven shrinking.
    fn allocate_ratio_widths(&self, widths: &mut [usize], available: usize) {
        let mut flexible = Vec::new();
        let mut fixed_total = 0u128;
        let mut minimum_total = 0u128;
        let mut remaining_weight = 0u128;
        for (index, (column, &width)) in self.columns.iter().zip(widths.iter()).enumerate() {
            let ratio = column.ratio.unwrap_or(0);
            if ratio == 0 {
                fixed_total += width as u128;
            } else {
                let minimum = column
                    .width
                    .unwrap_or(column.min_width.unwrap_or(1))
                    .min(width);
                flexible.push((index, ratio, minimum));
                minimum_total += minimum as u128;
                remaining_weight += ratio as u128;
            }
        }
        if flexible.is_empty() {
            return;
        }

        if fixed_total + minimum_total > available as u128 {
            // Let the existing collapse algorithm resolve infeasible constraints.
            // Discard intrinsic widths only for columns that requested a ratio.
            for (index, _, minimum) in flexible {
                widths[index] = minimum;
            }
            return;
        }

        let mut remaining = available
            - usize::try_from(fixed_total).expect("reserved columns fit in the available width");
        // A binding width or minimum must be reserved before computing the other
        // ratios. This preserves feasible minimums without favoring earlier columns.
        while let Some(position) = flexible.iter().position(|&(_, ratio, minimum)| {
            (ratio as u128 * remaining as u128) / remaining_weight < minimum as u128
        }) {
            let (index, ratio, minimum) = flexible.remove(position);
            widths[index] = minimum;
            remaining -= minimum;
            remaining_weight -= ratio as u128;
            minimum_total -= minimum as u128;
        }

        let mut remaining_minimum =
            usize::try_from(minimum_total).expect("flexible minimums fit in the available width");
        for (index, ratio, minimum) in flexible {
            remaining_minimum -= minimum;
            let share = (ratio as u128 * remaining as u128).div_ceil(remaining_weight);
            let width = usize::try_from(share)
                .expect("a ratio share fits in the available width")
                .max(minimum)
                .min(remaining - remaining_minimum);
            widths[index] = width;
            remaining -= width;
            remaining_weight -= ratio as u128;
        }
    }

    /// Share remaining cells by content width when no ratio allocation is active.
    fn distribute_extra_width(widths: &mut [usize], mut remaining: usize) {
        let weights: Vec<usize> = widths.iter().map(|&width| width.max(1)).collect();
        let mut remaining_weight: u128 = weights.iter().map(|&weight| weight as u128).sum();

        for (width, weight) in widths.iter_mut().zip(weights) {
            if weight == 0 {
                continue;
            }
            // Round up as in Rich's ratio_distribute, then use the remaining
            // budget and weights so rounding can never overspend the last column.
            let weight = weight as u128;
            let share = (weight * remaining as u128).div_ceil(remaining_weight);
            let extra = usize::try_from(share).expect("share cannot exceed remaining width");
            *width += extra;
            remaining -= extra;
            remaining_weight -= weight;
        }
    }

    fn role_styles(&self, console: Option<&Console>) -> TableRoleStyles {
        let resolve = |explicit: &Option<Style>, name: &str, fallback: Style| {
            explicit
                .clone()
                .unwrap_or_else(|| console.map_or(fallback, |console| console.get_style(name)))
        };
        TableRoleStyles {
            header: resolve(&self.header_style, "table.header", Style::new().bold()),
            footer: resolve(&self.footer_style, "table.footer", Style::new()),
            title: resolve(&self.title_style, "table.title", Style::new().italic()),
            caption: resolve(&self.caption_style, "table.caption", Style::new()),
        }
    }

    /// Render the table to segments using its standalone palette.
    ///
    /// Printing through [`Renderable`] resolves the active console's
    /// `table.header`, `table.footer`, `table.title`, and `table.caption` styles
    /// on every render. Explicit style builders override those defaults,
    /// including when the explicit style is empty.
    #[must_use]
    pub fn render(&self, max_width: usize) -> Vec<Segment<'static>> {
        self.render_prefix(None, max_width, None, &[])
    }

    /// Render a visible prefix using the natural width bounds of omitted text
    /// rows. Markdown measures the hidden suffix while consuming its events.
    pub(super) fn render_prefix(
        &self,
        active_console: Option<&Console>,
        max_width: usize,
        height: Option<usize>,
        omitted_row_widths: &[Measurement],
    ) -> Vec<Segment<'static>> {
        self.render_with(
            TableRenderOptions {
                max_width,
                safe_box: self
                    .safe_box
                    .unwrap_or_else(|| active_console.is_some_and(Console::safe_box)),
                height,
                omitted_row_widths,
            },
            &self.role_styles(active_console),
            &CellContext {
                console: active_console,
                ..CellContext::default()
            },
        )
    }

    fn render_child(
        child: &dyn Renderable,
        console: &Console,
        mut options: ConsoleOptions,
        height_limit: Option<usize>,
    ) -> Text {
        options.min_width = options.max_width;
        options.height_limit = height_limit;
        let mut text = Text::new("");
        let segments = child.render(console, &options);
        // Custom renderables may ignore the prefix budget. Discard hidden
        // rows before copying their text and style spans into a table cell.
        let segments =
            super::truncate_rendered_prefix(segments, height_limit.unwrap_or(usize::MAX), true);
        for segment in segments {
            if segment.is_control() {
                continue;
            }
            if let Some(style) = segment.style {
                text.append_styled(&segment.text, style);
            } else {
                text.append(&segment.text);
            }
        }
        // The final newline terminates the child's last row. Interior blank
        // lines belong to the child and must keep their place in the cell.
        if text.plain().ends_with('\n') {
            text = text.slice(0, text.len() - 1);
        }
        text.no_wrap = true;
        text
    }

    /// Keep text borrowed and render nested entries only after allocating their column.
    fn resolve_cells<'b>(
        &self,
        entries: impl Iterator<Item = Option<&'b TableEntry<'a>>>,
        widths: &[usize],
        height_limit: Option<usize>,
        context: &CellContext<'_>,
    ) -> Vec<Cow<'b, Text>>
    where
        'a: 'b,
    {
        entries
            .zip(widths)
            .zip(&self.columns)
            .map(|((entry, &width), column)| {
                let Some(entry) = entry else {
                    return Cow::Owned(Text::new(""));
                };
                let child: &dyn Renderable = match entry {
                    TableEntry::Text(cell) => {
                        if width == 0
                            || column.highlight.or(self.highlight) != Some(true)
                            || cell.content.is_empty()
                        {
                            return Cow::Borrowed(&cell.content);
                        }
                        let (console, options) = context.for_column(column, self.highlight, width);
                        let mut text = cell.content.clone();
                        console.apply_highlighter_to_text(&options, &mut text);
                        return Cow::Owned(text);
                    }
                    TableEntry::Renderable(child) => child.as_ref(),
                    TableEntry::Measurable(child) => child.as_ref(),
                };
                if width == 0 {
                    return Cow::Owned(Text::new(""));
                }
                let (console, options) = context.for_column(column, self.highlight, width);
                Cow::Owned(Self::render_child(child, console, options, height_limit))
            })
            .collect()
    }

    fn render_with(
        &self,
        options: TableRenderOptions<'_>,
        styles: &TableRoleStyles,
        context: &CellContext<'_>,
    ) -> Vec<Segment<'static>> {
        let TableRenderOptions {
            max_width,
            safe_box,
            height,
            omitted_row_widths,
        } = options;
        let render_width = self.width.unwrap_or(max_width).min(max_width);
        if render_width == 0 || height == Some(0) {
            return Vec::new();
        }
        let (borders, padding_slots) = self.decoration_counts(self.columns.len());
        if let Some(padding_limit) = render_width
            .saturating_sub(borders)
            .checked_div(padding_slots)
            && self.padding.0 > padding_limit
        {
            // Resolve oversized decoration before measuring columns or
            // constructing separators, rows, titles, or child output.
            // Feasible layouts use the original configuration unchanged.
            let mut bounded = self.clone();
            bounded.padding.0 = padding_limit;
            return bounded.render_with(options, styles, context);
        }
        let box_chars = self.effective_box(safe_box);
        let border_style = self.style.combine(&self.border_style);
        let widths = self.calculate_widths_with(max_width, omitted_row_widths, context);

        if widths.is_empty() {
            return Vec::new();
        }

        let mut segments = TableRenderBuffer::new(height);
        // Middle and bottom offsets require every cell's natural height,
        // even when only the first physical row can reach the screen.
        let top_aligned = self
            .columns
            .iter()
            .all(|c| c.vertical == VerticalAlign::Top);
        let has_body_rows = !self.rows.is_empty();
        let has_footer = self.show_footer && !self.columns.is_empty();

        // Title
        if let Some(title) = &self.title {
            let total_width = self.total_row_width(&widths).min(render_width);
            segments.extend(Self::render_title_or_caption(
                title,
                total_width,
                &styles.title,
                self.title_justify,
                segments.remaining_height(),
                context.console,
            ));
            segments.push(Segment::line());
        }

        // Top border
        if self.show_edge
            && !segments.is_full()
            && let Some(chars) = box_chars
        {
            let top = self.build_separator(chars, &widths, RowLevel::Top);
            segments.push(Segment::new(top, Some(border_style.clone())));
            segments.push(Segment::line());
        }

        // Header
        if self.show_header && !self.columns.is_empty() && !segments.is_full() {
            let header_overrides: Vec<_> = self
                .columns
                .iter()
                .map(|column| column.header.cell_style())
                .collect();
            let header_styles: Vec<&Style> = self.columns.iter().map(|c| &c.header_style).collect();
            if self.padding.1 > 0 {
                segments.extend(self.render_leading_lines(
                    box_chars,
                    &widths,
                    &styles.header,
                    &header_styles,
                    &header_overrides,
                    self.padding.1.min(segments.remaining_height()),
                    RowLevel::HeadRow,
                ));
            }
            if !segments.is_full() {
                let header_cells = self.resolve_cells(
                    self.columns.iter().map(|c| Some(&c.header)),
                    &widths,
                    segments.remaining_lines.filter(|_| top_aligned),
                    context,
                );
                segments.extend(self.render_row_content(
                    box_chars,
                    &widths,
                    &header_cells,
                    &header_styles,
                    &styles.header,
                    &header_overrides,
                    RowLevel::HeadRow,
                    segments.remaining_height(),
                    context.console,
                ));
                segments.push(Segment::line());
            }
            if self.padding.1 > 0 {
                segments.extend(self.render_leading_lines(
                    box_chars,
                    &widths,
                    &styles.header,
                    &header_styles,
                    &header_overrides,
                    self.padding.1.min(segments.remaining_height()),
                    RowLevel::HeadRow,
                ));
            }

            if self.leading > 0 && (has_body_rows || has_footer) {
                segments.extend(self.render_leading_lines(
                    box_chars,
                    &widths,
                    &styles.header,
                    &header_styles,
                    &header_overrides,
                    self.leading.min(segments.remaining_height()),
                    RowLevel::HeadRow,
                ));
            }

            // Header separator
            if !segments.is_full()
                && let Some(chars) = box_chars
            {
                let sep = self.build_separator(chars, &widths, RowLevel::HeadRow);
                segments.push(Segment::new(sep, Some(border_style.clone())));
                segments.push(Segment::line());
            }
        }

        // Data rows
        for (row_idx, row) in self.rows.iter().enumerate() {
            if segments.is_full() {
                break;
            }
            let row_style = if self.row_styles.is_empty() {
                row.style.clone()
            } else {
                self.row_styles[row_idx % self.row_styles.len()].combine(&row.style)
            };

            let overrides: Vec<_> = (0..widths.len())
                .map(|index| row.cells.get(index).and_then(TableEntry::cell_style))
                .collect();

            let col_styles: Vec<&Style> = self.columns.iter().map(|c| &c.style).collect();
            if self.padding.1 > 0 {
                segments.extend(self.render_leading_lines(
                    box_chars,
                    &widths,
                    &row_style,
                    &col_styles,
                    &overrides,
                    self.padding.1.min(segments.remaining_height()),
                    RowLevel::Row,
                ));
            }
            if !segments.is_full() {
                // Only visible rows invoke child renderers. Width measurement
                // still considers every row, including those below the crop.
                let cells = self.resolve_cells(
                    (0..widths.len()).map(|index| row.cells.get(index)),
                    &widths,
                    segments.remaining_lines.filter(|_| top_aligned),
                    context,
                );
                segments.extend(self.render_row_content(
                    box_chars,
                    &widths,
                    &cells,
                    &col_styles,
                    &row_style,
                    &overrides,
                    RowLevel::Row,
                    segments.remaining_height(),
                    context.console,
                ));
                segments.push(Segment::line());
            }
            if self.padding.1 > 0 {
                segments.extend(self.render_leading_lines(
                    box_chars,
                    &widths,
                    &row_style,
                    &col_styles,
                    &overrides,
                    self.padding.1.min(segments.remaining_height()),
                    RowLevel::Row,
                ));
            }

            let is_last = row_idx == self.rows.len() - 1;
            let has_next_row = row_idx + 1 < self.rows.len() || has_footer;

            // Leading blank lines between rows
            if self.leading > 0 && has_next_row {
                segments.extend(self.render_leading_lines(
                    box_chars,
                    &widths,
                    &row_style,
                    &col_styles,
                    &overrides,
                    self.leading.min(segments.remaining_height()),
                    RowLevel::Row,
                ));
            }

            // Row separator (if show_lines or end_section)
            if (self.show_lines || row.end_section)
                && !is_last
                && !segments.is_full()
                && let Some(chars) = box_chars
            {
                let sep = self.build_separator(chars, &widths, RowLevel::Row);
                segments.push(Segment::new(sep, Some(border_style.clone())));
                segments.push(Segment::line());
            }
        }

        // Footer
        if has_footer && !segments.is_full() {
            // Footer separator
            if let Some(chars) = box_chars {
                let sep = self.build_separator(chars, &widths, RowLevel::FootRow);
                segments.push(Segment::new(sep, Some(border_style.clone())));
                segments.push(Segment::line());
            }

            let footer_overrides: Vec<_> = self
                .columns
                .iter()
                .map(|column| column.footer.cell_style())
                .collect();
            let footer_styles: Vec<&Style> = self.columns.iter().map(|c| &c.footer_style).collect();
            if self.padding.1 > 0 {
                segments.extend(self.render_leading_lines(
                    box_chars,
                    &widths,
                    &styles.footer,
                    &footer_styles,
                    &footer_overrides,
                    self.padding.1.min(segments.remaining_height()),
                    RowLevel::FootRow,
                ));
            }
            if !segments.is_full() {
                let footer_cells = self.resolve_cells(
                    self.columns.iter().map(|c| Some(&c.footer)),
                    &widths,
                    segments.remaining_lines.filter(|_| top_aligned),
                    context,
                );
                segments.extend(self.render_row_content(
                    box_chars,
                    &widths,
                    &footer_cells,
                    &footer_styles,
                    &styles.footer,
                    &footer_overrides,
                    RowLevel::FootRow,
                    segments.remaining_height(),
                    context.console,
                ));
                segments.push(Segment::line());
            }
            if self.padding.1 > 0 {
                segments.extend(self.render_leading_lines(
                    box_chars,
                    &widths,
                    &styles.footer,
                    &footer_styles,
                    &footer_overrides,
                    self.padding.1.min(segments.remaining_height()),
                    RowLevel::FootRow,
                ));
            }
        }

        // Bottom border
        if self.show_edge
            && !segments.is_full()
            && let Some(chars) = box_chars
        {
            let bottom = self.build_separator(chars, &widths, RowLevel::Bottom);
            segments.push(Segment::new(bottom, Some(border_style)));
            segments.push(Segment::line());
        }

        // Caption
        if !segments.is_full()
            && let Some(caption) = &self.caption
        {
            let total_width = self.total_row_width(&widths).min(render_width);
            segments.extend(Self::render_title_or_caption(
                caption,
                total_width,
                &styles.caption,
                self.caption_justify,
                segments.remaining_height(),
                context.console,
            ));
            segments.push(Segment::line());
        }

        let segments = segments.segments;
        if self.width_overhead(widths.len()) <= render_width {
            return segments;
        }

        // With no room even for the borders and gutters, content widths are
        // already zero. Clip the remaining decoration without asking any child
        // to render outside its allocated region.
        let mut lines = crate::segment::split_lines(segments.into_iter());
        if lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        lines
            .into_iter()
            .flat_map(|line| {
                let mut line = adjust_line_length(line, render_width, None, false);
                line.push(Segment::line());
                line
            })
            .collect()
    }

    /// Build a separator line.
    fn build_separator(&self, box_chars: &BoxChars, widths: &[usize], level: RowLevel) -> String {
        let chars = box_chars.get_row_chars(level);
        let left = chars[0];
        let mid = chars[1];
        let cross = chars[2];
        let right = chars[3];

        let mut result = String::new();

        if self.show_edge {
            result.push(left);
        }

        for (i, &width) in widths.iter().enumerate() {
            // Left padding
            let (pad_left, pad_right) = self.column_padding(i, widths.len());
            if pad_left {
                for _ in 0..self.padding.0 {
                    result.push(mid);
                }
            }

            // Column content width
            for _ in 0..width {
                result.push(mid);
            }

            // Right padding
            if pad_right {
                for _ in 0..self.padding.0 {
                    result.push(mid);
                }
            }

            // Cross or right edge
            if i < widths.len() - 1 {
                result.push(cross);
            }
        }

        if self.show_edge {
            result.push(right);
        }

        result
    }

    /// Calculate total row width.
    fn total_row_width(&self, widths: &[usize]) -> usize {
        widths.iter().sum::<usize>() + self.width_overhead(widths.len())
    }

    /// Render a row's content.
    #[allow(clippy::too_many_arguments)]
    fn render_row_content(
        &self,
        box_chars: Option<&BoxChars>,
        widths: &[usize],
        cells: &[impl Borrow<Text>],
        cell_styles: &[&Style],
        row_style: &Style,
        cell_overrides: &[Option<Style>],
        row_level: RowLevel,
        height: usize,
        console: Option<&Console>,
    ) -> Vec<Segment<'static>> {
        let mut segments = Vec::new();
        let (_, padding_slots) = self.decoration_counts(widths.len());
        let pad_str = if padding_slots == 0 {
            String::new()
        } else {
            " ".repeat(self.padding.0)
        };
        let cell_chars = box_chars.map(|chars| match row_level {
            RowLevel::HeadRow => &chars.head,
            _ => &chars.foot,
        });
        let border_style = self.style.combine(&self.border_style);
        let divider_style = if cell_chars.is_some_and(|chars| chars[2].is_whitespace())
            && matches!(row_level, RowLevel::Row)
        {
            // A blank divider continues the row background without copying its
            // text attributes or hyperlink. An explicit frame background wins.
            let mut background = Style::new();
            background.bgcolor.clone_from(&row_style.bgcolor);
            background.combine(&border_style)
        } else {
            border_style.clone()
        };

        // Prepare cell content (split into lines)
        let mut row_cells_lines: Vec<Vec<Vec<Segment<'static>>>> = Vec::with_capacity(widths.len());
        let mut row_cells_styles = Vec::with_capacity(widths.len());
        let mut max_height = 0;
        let wrap_visible = height != usize::MAX
            && self
                .columns
                .iter()
                .all(|c| c.vertical == VerticalAlign::Top);

        for (i, (&width, cell)) in widths.iter().zip(cells.iter()).enumerate() {
            let cell = cell.borrow();
            let override_style = cell_overrides.get(i).and_then(|style| style.as_ref());

            let mut combined_style = match cell_styles.get(i) {
                Some(cell_style) if matches!(row_level, RowLevel::HeadRow | RowLevel::FootRow) => {
                    row_style.combine(cell_style)
                }
                Some(cell_style) => cell_style.combine(row_style),
                None => row_style.clone(),
            };
            if let Some(override_style) = override_style {
                combined_style = combined_style.combine(override_style);
            }
            combined_style = combined_style.combine(cell.style());

            let column = &self.columns[i];
            let no_wrap = cell.no_wrap || column.no_wrap;
            let lines = if width == 0 {
                vec![Text::new("")]
            } else if wrap_visible || cell.plain().contains('\t') {
                // Even an unwrapped cell is clipped at its right edge. Skip
                // the hidden part of a tab instead of allocating every space.
                let (overflow, no_wrap) = match column.overflow {
                    OverflowMethod::Ignore => (OverflowMethod::Crop, true),
                    method => (method, no_wrap),
                };
                cell.wrap_visible_with_remainder(
                    width,
                    if wrap_visible { height } else { usize::MAX },
                    column.justify,
                    overflow,
                    no_wrap,
                    &combined_style,
                )
                .0
            } else {
                let mut cell_text = cell.clone();
                cell_text.set_style(combined_style.clone());
                cell_text.overflow = column.overflow;
                cell_text.no_wrap = no_wrap;
                cell_text.justify = column.justify;
                cell_text.wrap(width)
            };
            let justify = column.justify;
            let mut cell_lines_segments = Vec::with_capacity(lines.len());

            for mut line in lines {
                if line.no_wrap {
                    line.truncate(width, column.overflow, false);
                }
                if line.cell_len() < width {
                    line.pad(width, justify);
                    // Re-apply style to ensure padding gets background color
                    line.set_style(combined_style.clone());
                }

                let segs: Vec<Segment<'static>> = super::render_prepared_text(&line, console)
                    .into_iter()
                    .map(Segment::into_owned)
                    .collect();
                let segs = adjust_line_length(segs, width, None, false);
                let segs = adjust_line_length(segs, width, Some(combined_style.clone()), true);
                cell_lines_segments.push(segs);
            }

            max_height = max_height.max(cell_lines_segments.len());
            row_cells_lines.push(cell_lines_segments);
            row_cells_styles.push(combined_style);
        }

        // Render each line of the row
        // If max_height is 0 (empty row), we still render one line if it's supposed to be there?
        // But cell_lines_segments usually has at least 1 line (even if empty).
        // Text::wrap always returns at least one line.

        let visible_height = max_height.min(height);
        for h in 0..visible_height {
            // Left edge
            if self.show_edge
                && let Some(chars) = cell_chars
            {
                segments.push(Segment::new(
                    chars[0].to_string(),
                    Some(border_style.clone()),
                ));
            }

            for (i, (&width, cell_lines)) in widths.iter().zip(row_cells_lines.iter()).enumerate() {
                // Padding and vertical alignment use the same resolved style
                // as the cell, including explicit attribute resets and links.
                let combined_style = &row_cells_styles[i];

                // Left padding
                let (pad_left, pad_right) = self.column_padding(i, widths.len());
                if pad_left {
                    segments.push(Segment::new(pad_str.clone(), Some(combined_style.clone())));
                }

                // Content
                let slack = max_height - cell_lines.len();
                let offset = match self.columns[i].vertical {
                    VerticalAlign::Top => 0,
                    VerticalAlign::Middle => slack / 2,
                    VerticalAlign::Bottom => slack,
                };
                if let Some(line) = h
                    .checked_sub(offset)
                    .and_then(|index| cell_lines.get(index))
                {
                    segments.extend(line.iter().cloned());
                } else {
                    // Empty line (padding for shorter cells)
                    segments.push(Segment::new(
                        " ".repeat(width),
                        Some(combined_style.clone()),
                    ));
                }

                // Right padding
                if pad_right {
                    segments.push(Segment::new(pad_str.clone(), Some(combined_style.clone())));
                }

                // Cell divider
                if i < widths.len() - 1
                    && let Some(chars) = cell_chars
                {
                    segments.push(Segment::new(
                        chars[2].to_string(),
                        Some(divider_style.clone()),
                    ));
                }
            }

            // Right edge
            if self.show_edge
                && let Some(chars) = cell_chars
            {
                segments.push(Segment::new(
                    chars[3].to_string(),
                    Some(border_style.clone()),
                ));
            }

            if h < visible_height - 1 {
                segments.push(Segment::line());
            }
        }

        segments
    }
    /// Render multiple leading blank lines between rows.
    #[allow(clippy::too_many_arguments)]
    fn render_leading_lines(
        &self,
        box_chars: Option<&BoxChars>,
        widths: &[usize],
        row_style: &Style,
        cell_styles: &[&Style],
        cell_overrides: &[Option<Style>],
        count: usize,
        row_level: RowLevel,
    ) -> Vec<Segment<'static>> {
        if count == 0 {
            return Vec::new();
        }

        let empty_cells: Vec<Text> = (0..widths.len()).map(|_| Text::new("")).collect();
        let mut segments = Vec::new();
        for _ in 0..count {
            segments.extend(self.render_row_content(
                box_chars,
                widths,
                &empty_cells,
                cell_styles,
                row_style,
                cell_overrides,
                row_level,
                1,
                None,
            ));
            segments.push(Segment::line());
        }
        segments
    }

    /// Render title or caption.
    fn render_title_or_caption(
        text: &Text,
        width: usize,
        style: &Style,
        justify: JustifyMethod,
        height: usize,
        console: Option<&Console>,
    ) -> Vec<Segment<'static>> {
        if width == 0 {
            return Vec::new();
        }

        // Titles and captions have the same row budget as the body. Avoid
        // cloning a long annotation or expanding tabs below the viewport.
        let (overflow, no_wrap) = match text.overflow {
            OverflowMethod::Ignore => (OverflowMethod::Crop, true),
            method => (method, text.no_wrap),
        };
        let (lines, _) = text.wrap_visible_with_remainder(
            width,
            height,
            justify,
            overflow,
            no_wrap,
            &style.combine(text.style()),
        );
        let mut segments = Vec::new();
        for (index, mut line) in lines.into_iter().enumerate() {
            if index != 0 {
                segments.push(Segment::line());
            }
            // A space at a soft wrap must not shift centered or right-aligned text.
            if matches!(justify, JustifyMethod::Center | JustifyMethod::Right) {
                let end = line.plain().trim_end();
                if end.len() < line.plain().len() {
                    line = line.slice(0, end.chars().count());
                }
            }
            line.truncate(width, overflow, false);
            line.pad(width, justify);
            segments.extend(
                super::render_prepared_text(&line, console)
                    .into_iter()
                    .map(Segment::into_owned),
            );
        }
        segments
    }

    /// Render to plain text.
    #[must_use]
    pub fn render_plain(&self, max_width: usize) -> String {
        self.render(max_width)
            .into_iter()
            .map(|seg| seg.text)
            .collect()
    }
}

impl Table<'_> {
    /// Measure using already accumulated cell bounds alongside retained cells.
    /// This lets streaming callers share native column constraints and geometry
    /// without retaining every row solely for its intrinsic width.
    pub(crate) fn measure_with_column_widths(
        &self,
        console: &Console,
        options: &ConsoleOptions,
        column_widths: &[Measurement],
    ) -> Measurement {
        if options.max_width == 0 || self.columns.is_empty() {
            return Measurement::zero();
        }
        let render_width = self
            .width
            .unwrap_or(options.max_width)
            .min(options.max_width);
        // Measurement must use the same decoration budget as rendering. In
        // particular, extreme padding can leave an unused rounding cell.
        let (borders, padding_slots) = self.decoration_counts(self.columns.len());
        if let Some(limit) = render_width
            .saturating_sub(borders)
            .checked_div(padding_slots)
            && self.padding.0 > limit
        {
            let mut bounded = self.clone();
            bounded.padding.0 = limit;
            return bounded.measure_with_column_widths(console, options, column_widths);
        }
        let overhead = self.width_overhead(self.columns.len());
        let available = render_width.saturating_sub(overhead);
        let mut total = Measurement::exact(overhead);
        let context = CellContext::active(console, options);
        for (index, column) in self.columns.iter().enumerate() {
            let (mut size, flexible) = self.measure_column(
                index,
                available,
                column_widths.get(index).copied().unwrap_or_default(),
                &context,
            );
            if flexible {
                size.maximum = size
                    .maximum
                    .max(available.min(column.max_width.unwrap_or(available)));
            }
            total += size;
        }
        if let Some(width) = self.width {
            // A requested width sets the natural maximum. The minimum still
            // describes the content, allowing a fitting parent to shrink it.
            total.maximum = width;
        }
        total.clamp(self.min_width, Some(render_width))
    }
}

impl RichMeasure for Table<'_> {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        self.measure_with_column_widths(console, options, &[])
    }
}

impl Renderable for Table<'_> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        self.render_with(
            TableRenderOptions {
                max_width: options.max_width,
                safe_box: self.safe_box.unwrap_or_else(|| console.safe_box()),
                height: options.render_height_limit(),
                omitted_row_widths: &[],
            },
            &self.role_styles(Some(console)),
            &CellContext::active(console, options),
        )
    }
}

#[cfg(test)]
#[allow(clippy::similar_names)]
mod tests {
    use super::*;
    use crate::cells::cell_len;
    use crate::color::Color;
    use crate::highlighter::Highlighter;
    use crate::style::Attributes;
    use crate::theme::Theme;

    #[derive(Clone, Default)]
    struct RecordingHighlighter(Arc<std::sync::Mutex<Vec<String>>>);

    impl Highlighter for RecordingHighlighter {
        fn highlight(&self, console: &Console, text: &mut Text) {
            self.0.lock().unwrap().push(text.plain().to_owned());
            text.stylize_all(console.get_style("report.value"));
        }
    }

    impl RecordingHighlighter {
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    #[test]
    fn cell_highlighting_uses_the_current_theme_and_only_visible_contents() {
        let calls = RecordingHighlighter::default();
        let console = Console::builder()
            .width(40)
            .highlight(false)
            .highlighter(calls.clone())
            .theme(Theme::from_style_definitions([("report.value", "cyan")], true).unwrap())
            .build();
        let table = Table::grid()
            .show_header(true)
            .show_footer(true)
            .with_columns([
                Column::new("H").footer("F"),
                Column::new("ID").footer("skip").highlight(false),
                Column::new("hidden").width(0),
            ])
            .with_row_cells([
                Text::styled("[界]", Style::new().link("https://example.com")),
                Text::new("123"),
                Text::new("hidden"),
            ])
            .with_row_cells(["tail"])
            .highlight(true);
        let options = console.options();
        assert_eq!(
            table.rich_measure(&console, &options),
            Measurement::exact(8)
        );
        assert_eq!(
            Renderable::render(&table, &console, &options.update_height(0)),
            Vec::<Segment<'_>>::new()
        );
        assert_eq!(calls.take(), Vec::<String>::new());
        let check = |options: &ConsoleOptions, color: &str| {
            let lines = Renderable::render(&table, &console, options);
            let cell = lines.iter().find(|s| s.text == "[界]").unwrap();
            let style = cell.style.as_ref().unwrap();
            assert_eq!(style.color, Style::parse(color).unwrap().color);
            assert_eq!(style.link.as_deref(), Some("https://example.com"));
            let id = lines.iter().find(|s| s.text.contains("123")).unwrap();
            assert!(id.style.as_ref().unwrap().color.is_none());
        };
        check(&options.update_height(2), "cyan");
        assert_eq!(calls.take(), ["H", "[界]"]);
        {
            let _theme = console.use_theme(
                Theme::from_style_definitions([("report.value", "red")], false).unwrap(),
                true,
            );
            check(&options, "red");
            assert_eq!(calls.take(), ["H", "[界]", "tail", "F"]);
        }
        check(&options, "cyan");
        assert_eq!(calls.take(), ["H", "[界]", "tail", "F"]);
    }

    #[test]
    fn column_highlighting_preserves_defaults_and_never_reprocesses_child_output() {
        let calls = RecordingHighlighter::default();
        let console = Console::builder()
            .width(60)
            .highlight(true)
            .highlighter(calls.clone())
            .build();
        let table = Table::grid().with_row_cells([
            TableEntry::from("plain"),
            TableEntry::measurable("[bold]child[/]"),
            TableEntry::renderable(Text::new("prepared")),
        ]);
        let render = |table: &Table<'_>| {
            let segments = Renderable::render(table, &console, &console.options());
            assert!(segments.iter().any(|s| {
                s.text.contains("child")
                    && s.style
                        .as_ref()
                        .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
            }));
            calls.take()
        };
        assert_eq!(render(&table), ["child"]);
        assert_eq!(
            render(&table.clone().highlight(false)),
            Vec::<String>::new()
        );
        assert_eq!(render(&table.highlight(true)), ["plain", "child"]);

        let table = Table::grid()
            .highlight(false)
            .with_column(Column::default().highlight(true))
            .with_column_entries(Column::from_entries("", "").highlight(true))
            .with_row_cells([
                TableEntry::from("plain"),
                TableEntry::renderable("[bold]child[/]"),
            ]);
        assert_eq!(render(&table), ["plain", "child"]);
    }

    #[test]
    fn nested_strings_use_column_overflow_and_wrapping_in_every_row_role() {
        let table = Table::grid()
            .show_header(true)
            .show_footer(true)
            .with_column_entries(
                Column::from_entries(
                    TableEntry::measurable("header words"),
                    TableEntry::renderable("footer words"),
                )
                .justify(JustifyMethod::Right)
                .width(6)
                .no_wrap()
                .overflow(OverflowMethod::Ellipsis),
            )
            .with_row_cells([TableEntry::renderable("one two three")])
            .with_row_cells([TableEntry::measurable("ok")]);
        let expected = "hea...\none...\n    ok\nfoo...\n";
        assert_eq!(table.render_plain(60), expected);
        let console = Console::builder().width(60).build();
        let mut options = console.options();
        options.justify = Some(JustifyMethod::Center);
        options.overflow = Some(OverflowMethod::Crop);
        options.no_wrap = Some(false);
        for height in 1..=4 {
            let segments = Renderable::render(&table, &console, &options.update_height(height));
            let plain: String = segments.iter().map(|s| s.text.as_ref()).collect();
            assert_eq!(
                plain,
                expected
                    .split_inclusive('\n')
                    .take(height)
                    .collect::<String>()
            );
        }
    }

    #[test]
    fn measured_children_receive_consistent_column_options_without_highlighter_callbacks() {
        struct Child;
        impl Child {
            fn check(options: &ConsoleOptions) {
                assert_eq!(options.justify, Some(JustifyMethod::Right));
                assert_eq!(options.overflow, Some(OverflowMethod::Crop));
                assert_eq!(options.no_wrap, Some(true));
                assert_eq!(options.highlight, Some(true));
                assert_eq!(options.markup, Some(false));
                assert_eq!(options.max_width, options.size.width);
                assert_eq!(options.height, None);
            }
        }
        impl RichMeasure for Child {
            fn rich_measure(&self, _: &Console, options: &ConsoleOptions) -> Measurement {
                Self::check(options);
                assert_eq!(options.min_width, 0);
                assert_eq!(options.max_width, 8);
                assert_eq!(options.height_limit, None);
                Measurement::exact(4)
            }
        }
        impl Renderable for Child {
            fn render<'a>(&'a self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
                Self::check(options);
                assert_eq!(options.min_width, 4);
                assert_eq!(options.max_width, 4);
                assert_eq!(options.height_limit, Some(2));
                vec![Segment::styled("X", Style::new().italic())]
            }
        }
        let calls = RecordingHighlighter::default();
        let console = Console::builder()
            .width(40)
            .markup(false)
            .highlight(false)
            .highlighter(calls.clone())
            .build();
        let table = Table::grid()
            .with_column(
                Column::default()
                    .justify(JustifyMethod::Right)
                    .no_wrap()
                    .overflow(OverflowMethod::Crop)
                    .max_width(8)
                    .highlight(true),
            )
            .with_row_cells([TableEntry::measurable(Child)])
            .highlight(false);
        let options = console.options().update_height(2);
        assert_eq!(
            table.rich_measure(&console, &options),
            Measurement::exact(4)
        );
        let segments = Renderable::render(&table, &console, &options);
        assert_eq!(
            segments.iter().map(|s| s.text.as_ref()).collect::<String>(),
            "   X\n"
        );
        assert_eq!(calls.take(), Vec::<String>::new());
    }

    #[test]
    fn table_row_style_cascade_matches_python_rich_reference() {
        // Independently rendered with Python Rich 13.9.4 Table.grid:
        // column -> alternating row style -> explicit row -> styled Text.
        let mut table = Table::grid()
            .with_column(Column::new("").style(Style::parse("bold green on yellow").unwrap()))
            .row_styles(vec![
                Style::parse("red on blue").unwrap(),
                Style::parse("magenta on black").unwrap(),
            ]);
        table.add_row(
            Row::new(vec![Cell::new("A")])
                .style(Style::parse("not bold cyan link https://example.com/row").unwrap()),
        );
        table.add_row(Row::new(vec![Cell::new("B")]).style(Style::new().italic()));
        table.add_row(
            Row::new(vec![Cell::new(Text::styled(
                "C",
                Style::parse("yellow underline link https://example.com/cell").unwrap(),
            ))])
            .style(Style::parse("not bold cyan").unwrap()),
        );

        let segments = table.render(30);
        for (text, expected) in [
            ("A", "not bold cyan on blue link https://example.com/row"),
            ("B", "bold italic magenta on black"),
            (
                "C",
                "not bold underline yellow on blue link https://example.com/cell",
            ),
        ] {
            let segment = segments
                .iter()
                .find(|segment| segment.text == text)
                .unwrap();
            assert_eq!(segment.style, Some(Style::parse(expected).unwrap()));
        }
        assert_eq!(table.render_plain(30), "A\nB\nC\n");

        // An explicit row still overrides its column without alternating styles.
        let plain_row = Table::grid()
            .with_column(Column::new("").style(Style::parse("bold green on yellow").unwrap()))
            .with_row(Row::new(vec![Cell::new("D")]).style(Style::parse("not bold cyan").unwrap()));
        assert_eq!(
            plain_row.render(30)[0].style,
            Some(Style::parse("not bold cyan on yellow").unwrap())
        );
    }

    #[test]
    fn table_frame_style_and_footer_match_python_rich_reference() {
        // Python Rich 13.9.4 applies Table.style to the frame only. Annotations,
        // headers, body cells and footers resolve their own independent styles.
        let table = Table::new()
            .box_style(&crate::r#box::SQUARE)
            .style(Style::parse("bold red on blue link https://example.com/frame").unwrap())
            .border_style(Style::parse("not bold cyan").unwrap())
            .title("Title")
            .title_style(Style::new().italic())
            .caption("Caption")
            .caption_style(Style::new().dim().italic())
            .header_style(Style::parse("bold magenta").unwrap())
            .footer_style(Style::parse("dim green").unwrap())
            .show_footer(true)
            .show_lines(true)
            .with_column(
                Column::new("Head")
                    .footer("Foot")
                    .style(Style::parse("yellow").unwrap()),
            )
            .with_row_cells(["Body"])
            .with_row_cells(["Next"]);
        let segments = table.render(30);
        let expected_border =
            Style::parse("not bold cyan on blue link https://example.com/frame").unwrap();
        let borders: Vec<_> = segments
            .iter()
            .filter(|segment| {
                !segment.text.is_empty()
                    && segment.text.chars().all(|ch| "┌┐└┘─│├┤┬┴┼".contains(ch))
            })
            .collect();
        assert!(borders.len() >= 12);
        for segment in borders {
            assert_eq!(segment.style.as_ref(), Some(&expected_border));
        }
        for (text, expected) in [
            ("Title", "italic"),
            ("Caption", "dim italic"),
            ("Head", "bold magenta"),
            ("Body", "yellow"),
            ("Foot", "dim green"),
        ] {
            let segment = segments
                .iter()
                .find(|segment| segment.text.contains(text))
                .unwrap();
            assert_eq!(segment.style, Some(Style::parse(expected).unwrap()));
        }
        for width in [0, 1, 3, 8, 30] {
            assert!(
                table
                    .render_plain(width)
                    .lines()
                    .all(|line| cell_len(line) <= width)
            );
        }
    }

    #[test]
    fn table_whitespace_dividers_match_python_rich_reference() {
        // Rich 13.9.4 SIMPLE dividers inherit only the row background; an
        // explicit frame background overrides it. Text links never spill over.
        for (base, border, expected) in [
            ("", "", "on blue"),
            ("", "on yellow", "on yellow"),
            ("italic on green", "", "italic on green"),
        ] {
            let table = Table::new()
                .box_style(&crate::r#box::SIMPLE)
                .show_header(false)
                .show_edge(false)
                .padding(0, 0)
                .style(Style::parse(base).unwrap())
                .border_style(Style::parse(border).unwrap())
                .row_styles(vec![
                    Style::parse("bold red on blue link https://example.com/row").unwrap(),
                ])
                .with_columns([Column::default(), Column::default()])
                .with_row_cells(["A", "B"]);
            assert_eq!(table.render_plain(30), "A B\n");
            let segments = table.render(30);
            let divider = segments.iter().find(|segment| segment.text == " ").unwrap();
            assert_eq!(divider.style, Some(Style::parse(expected).unwrap()));
        }

        // A visible separator keeps the frame style instead of the row background.
        let table = Table::new()
            .box_style(&crate::r#box::MINIMAL)
            .show_header(false)
            .show_edge(false)
            .padding(0, 0)
            .row_styles(vec![Style::parse("bold red on blue").unwrap()])
            .with_columns([Column::default(), Column::default()])
            .with_row_cells(["A", "B"]);
        let segments = table.render(30);
        let divider = segments.iter().find(|segment| segment.text == "│").unwrap();
        assert_eq!(divider.style, Some(Style::new()));
    }

    #[test]
    fn table_header_and_footer_column_and_cell_styles_keep_precedence() {
        let table = Table::grid()
            .show_header(true)
            .show_footer(true)
            .header_style(Style::parse("bold red on blue").unwrap())
            .footer_style(Style::parse("bold magenta on black").unwrap())
            .row_styles(vec![Style::parse("italic yellow on white").unwrap()])
            .with_column_entries(
                Column::from_entries(
                    Cell::new("H").style(Style::new().underline()),
                    Cell::new(Text::styled("F", Style::new().underline()))
                        .style(Style::parse("yellow").unwrap()),
                )
                .header_style(Style::parse("not bold green").unwrap())
                .footer_style(
                    Style::parse("not bold cyan link https://example.com/footer").unwrap(),
                )
                .style(Style::new().dim()),
            )
            .with_row_cells(["B"]);
        let segments = table.render(30);
        for (text, expected) in [
            ("H", "not bold underline green on blue"),
            ("B", "dim italic yellow on white"),
            (
                "F",
                "not bold underline yellow on black link https://example.com/footer",
            ),
        ] {
            let segment = segments
                .iter()
                .find(|segment| segment.text == text)
                .unwrap();
            assert_eq!(segment.style, Some(Style::parse(expected).unwrap()));
        }
    }

    #[test]
    fn table_explicit_height_preserves_complete_styled_row_prefixes() {
        fn lines(segments: Vec<Segment<'_>>) -> Vec<Vec<Segment<'_>>> {
            let mut lines = crate::segment::split_lines(segments.into_iter());
            if lines.last().is_some_and(Vec::is_empty) {
                lines.pop();
            }
            lines
        }

        let link = Style::new().bold().link("https://example.com/height");
        let table = Table::new()
            .title(Text::styled("A long title\nsecond line", link.clone()))
            .caption(Text::styled("A long caption\nlast line", link.clone()))
            .padding(1, 1)
            .leading(1)
            .show_lines(true)
            .show_footer(true)
            .with_column(Column::new("Header\nnext").footer("Footer\nend"))
            .with_column(
                Column::new("Other")
                    .footer("Total")
                    .vertical(VerticalAlign::Bottom),
            )
            .with_row(Row::new(vec![
                Cell::new(Text::styled("界\nlinked text\n\nlast", link)),
                Cell::new("bottom"),
            ]))
            .with_row_cells(["final row", "done"]);
        let console = Console::builder().width(40).height(2).build();
        for width in [1, 7, 18, 28] {
            let mut options = console.options().update_width(width);
            // A terminal's height does not truncate normal scrolling output.
            let complete = lines(Renderable::render(&table, &console, &options));
            assert!(complete.len() > options.max_height);
            options.max_height = usize::MAX;
            for height in 0..=complete.len() + 1 {
                options.height = Some(height);
                let visible = lines(Renderable::render(&table, &console, &options));
                assert_eq!(
                    visible,
                    complete[..height.min(complete.len())],
                    "width={width}, height={height}"
                );
            }
            for cap in [0, 1, 3] {
                options.height = Some(usize::MAX);
                options.max_height = cap;
                assert_eq!(
                    lines(Renderable::render(&table, &console, &options)),
                    complete[..cap.min(complete.len())]
                );
            }
        }
    }

    #[test]
    fn table_height_skips_hidden_renderers_but_measures_all_rows() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct MeasuredCell {
            width: usize,
            content: &'static str,
            measures: Arc<AtomicUsize>,
            renders: Arc<AtomicUsize>,
        }
        impl RichMeasure for MeasuredCell {
            fn rich_measure(&self, _: &Console, _: &ConsoleOptions) -> Measurement {
                self.measures.fetch_add(1, Ordering::SeqCst);
                Measurement::exact(self.width)
            }
        }
        impl Renderable for MeasuredCell {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                self.renders.fetch_add(1, Ordering::SeqCst);
                vec![Segment::new(self.content, None)]
            }
        }

        let measures = Arc::new(AtomicUsize::new(0));
        let first_renders = Arc::new(AtomicUsize::new(0));
        let hidden_renders = Arc::new(AtomicUsize::new(0));
        let table = Table::grid()
            .with_row_cells([TableEntry::measurable(MeasuredCell {
                width: 3,
                content: "top",
                measures: Arc::clone(&measures),
                renders: Arc::clone(&first_renders),
            })])
            .with_row_cells([TableEntry::measurable(MeasuredCell {
                width: 8,
                content: "hiddenxx",
                measures: Arc::clone(&measures),
                renders: Arc::clone(&hidden_renders),
            })]);
        let console = Console::builder().width(20).build();
        for (width, height, cap) in [(20, 0, 24), (20, 5, 0), (0, 5, 24)] {
            let mut options = console.options().update_dimensions(width, height);
            options.max_height = cap;
            assert_eq!(
                Renderable::render(&table, &console, &options),
                Vec::<Segment<'_>>::new()
            );
        }
        assert_eq!(measures.load(Ordering::SeqCst), 0);
        assert_eq!(first_renders.load(Ordering::SeqCst), 0);
        assert_eq!(hidden_renders.load(Ordering::SeqCst), 0);

        let segments = Renderable::render(&table, &console, &console.options().update_height(1));
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "top     \n");
        assert_eq!(measures.load(Ordering::SeqCst), 2);
        assert_eq!(first_renders.load(Ordering::SeqCst), 1);
        assert_eq!(hidden_renders.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn top_aligned_nested_cells_receive_the_remaining_prefix_in_every_row_role() {
        use std::sync::Mutex;
        struct Probe {
            text: &'static str,
            seen: Arc<Mutex<Vec<Option<usize>>>>,
        }
        impl Renderable for Probe {
            fn render<'a>(&'a self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
                assert_eq!(options.height, None);
                self.seen.lock().unwrap().push(options.height_limit);
                vec![Segment::styled(self.text, Style::new().bold())]
            }
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        let probe = |text| {
            TableEntry::renderable(Probe {
                text,
                seen: Arc::clone(&seen),
            })
        };
        let table = Table::grid()
            .show_header(true)
            .show_footer(true)
            .with_column_entries(
                Column::from_entries(probe("head\n"), probe("end\n\nhidden")).width(4),
            )
            .with_row_cells([probe("one\ntwo\n")]);
        let console = Console::builder().height(1).build();
        let options = console.options().update_height_limit(5);
        let visible = Renderable::render(&table, &console, &options);
        assert_eq!(*seen.lock().unwrap(), [Some(5), Some(4), Some(2)]);
        assert_eq!(
            visible.iter().map(|s| s.text.as_ref()).collect::<String>(),
            "head\none \ntwo \nend \n    \n"
        );
        assert!(visible.iter().any(|s| {
            s.text == "end"
                && s.style
                    .as_ref()
                    .unwrap()
                    .attributes
                    .contains(Attributes::BOLD)
        }));
    }

    #[test]
    fn vertically_aligned_peer_keeps_nested_cells_at_natural_height() {
        struct Tall;
        impl Renderable for Tall {
            fn render<'a>(&'a self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
                assert_eq!(options.height_limit, None);
                vec![Segment::new("1\n2\n3\n4\n5", None)]
            }
        }
        let console = Console::new();
        for align in [VerticalAlign::Middle, VerticalAlign::Bottom] {
            let table = Table::grid()
                .with_column(Column::default().width(1))
                .with_column(Column::default().width(1).vertical(align))
                .with_row_cells([TableEntry::renderable(Tall), "X".into()]);
            let rows =
                Renderable::render(&table, &console, &console.options().update_height_limit(2));
            assert_eq!(
                rows.iter().map(|s| s.text.as_ref()).collect::<String>(),
                "1 \n2 \n"
            );
        }
    }

    #[test]
    fn bounded_table_wraps_only_visible_text_and_preserves_styled_rows() {
        let console = Console::builder().width(20).build();
        let base = Style::parse("red on blue").unwrap();
        let mut content = Text::styled("a b one 界\n\nnext\tword", Style::new().italic());
        content.stylize(0, 1, Style::new().bold());
        content.stylize(2, 3, Style::parse("bold red").unwrap());
        for width in [1, 4, 6, 12] {
            for justify in [
                JustifyMethod::Left,
                JustifyMethod::Center,
                JustifyMethod::Full,
            ] {
                for overflow in [
                    OverflowMethod::Fold,
                    OverflowMethod::Crop,
                    OverflowMethod::Ellipsis,
                    OverflowMethod::Ignore,
                ] {
                    let table = Table::grid()
                        .with_column(
                            Column::default()
                                .width(width)
                                .style(base.clone())
                                .justify(justify)
                                .overflow(overflow),
                        )
                        .with_row_cells([content.clone()]);
                    let full = table.render(width);
                    let full_lines = crate::segment::split_lines(full.into_iter());
                    for height in [1, 2, 3] {
                        let visible = Renderable::render(
                            &table,
                            &console,
                            &console
                                .options()
                                .update_width(width)
                                .update_height_limit(height),
                        );
                        let visible_lines = crate::segment::split_lines(visible.into_iter());
                        assert_eq!(
                            &visible_lines[..visible_lines.len() - 1],
                            &full_lines[..height.min(full_lines.len() - 1)],
                            "width={width}, height={height}, justify={justify:?}, overflow={overflow:?}"
                        );
                    }
                }
            }
        }

        // The next logical row cannot be eagerly expanded in memory.
        let mut text = Text::new("ok\n\t");
        text.tab_size = usize::MAX;
        let table = Table::grid()
            .with_column(Column::default().width(4))
            .with_row_cells([text]);
        let rows = Renderable::render(&table, &console, &console.options().update_height_limit(1));
        assert_eq!(
            rows.iter().map(|s| s.text.as_ref()).collect::<String>(),
            "ok  \n"
        );
    }

    #[test]
    fn table_height_bounds_padding_and_leading_before_rendering_hidden_cells() {
        struct HiddenCell;
        impl Renderable for HiddenCell {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("a cell hidden below the height budget must not render");
            }
        }

        let console = Console::builder().width(10).build();
        let tables = [
            Table::new()
                .title("Title")
                .with_row_cells([TableEntry::renderable(HiddenCell)]),
            Table::new()
                .with_column_entries(Column::from_entries(TableEntry::renderable(HiddenCell), "")),
            Table::new()
                .padding(1, usize::MAX)
                .with_column_entries(Column::from_entries(TableEntry::renderable(HiddenCell), "")),
            Table::grid()
                .padding(0, usize::MAX)
                .with_row_cells([TableEntry::renderable(HiddenCell)]),
            Table::grid()
                .padding(0, usize::MAX)
                .show_footer(true)
                .with_column_entries(Column::from_entries("", TableEntry::renderable(HiddenCell))),
        ];
        for (table, height) in tables.iter().zip([1, 1, 2, 3, 3]) {
            let segments =
                Renderable::render(table, &console, &console.options().update_height(height));
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain.lines().count(), height);
            assert!(plain.lines().all(|line| cell_len(line) <= 10));
        }

        let table = Table::grid()
            .with_column(Column::default().width(5))
            .leading(usize::MAX)
            .with_row_cells(["first"])
            .with_row_cells([TableEntry::renderable(HiddenCell)]);
        let segments = Renderable::render(&table, &console, &console.options().update_height(3));
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "first\n     \n     \n");
    }

    #[test]
    fn table_natural_measurements_match_python_rich_reference() {
        // Independently obtained from Python Rich 13.9.4 Table and Measurement
        // with the same columns, row, and 80-cell console.
        let console = Console::builder().width(80).build();
        let options = console.options();
        let table = Table::new()
            .with_column(Column::new("Name"))
            .with_column(Column::new("Age"))
            .with_row_cells(["Alice Smith", "30"]);
        for (table, expected) in [
            (table.clone(), Measurement::new(15, 21)),
            (table.clone().expand(true), Measurement::new(15, 21)),
            (table.clone().min_width(30), Measurement::exact(30)),
            (table.clone().width(20), Measurement::new(15, 20)),
        ] {
            assert_eq!(table.rich_measure(&console, &options), expected);
        }
        assert_eq!(
            table
                .width(20)
                .rich_measure(&console, &options.update_width(9)),
            Measurement::exact(9)
        );
    }

    #[test]
    fn table_measurement_uses_the_rendered_padding_budget() {
        let console = Console::builder().width(9).build();
        let table = Table::new()
            .padding(usize::MAX, 0)
            .with_column(Column::new("").width(0))
            .with_row_cells([""]);
        assert_eq!(
            table.rich_measure(&console, &console.options()),
            Measurement::exact(8)
        );
        let rendered = table.render_plain(9);
        assert_ne!(rendered, "");
        assert!(rendered.lines().all(|line| cell_len(line) == 8));
        for width in [0, 1, 2, 3, 8, 20] {
            let size = table.rich_measure(&console, &console.options().update_width(width));
            assert!(size.minimum <= size.maximum && size.maximum <= width);
            assert!(
                table
                    .render_plain(width)
                    .lines()
                    .all(|line| cell_len(line) <= width)
            );
        }
    }

    #[test]
    fn accumulated_cell_widths_keep_native_table_decoration_budgets() {
        let console = Console::builder().width(usize::MAX).build();
        let base = Table::new().with_columns([Column::default(), Column::default()]);
        let accumulated = [Measurement::new(5, 11), Measurement::new(3, 6)];
        let complete = base
            .clone()
            .with_row_cells(["hello world", "界 tab"])
            .with_row_cells(["alpha", "z"]);
        assert_eq!(
            complete.rich_measure(&console, &console.options()),
            Measurement::new(15, 24)
        );

        for table in [
            base.clone(),
            base.clone().collapse_padding(true).pad_edge(false),
            base.clone().show_edge(false),
            base.clone().padding(usize::MAX, 0),
            base.clone().width(13).min_width(8),
            Table::grid().with_columns([Column::default(), Column::default()]),
            Table::grid()
                .padding(2, 0)
                .pad_edge(true)
                .with_columns([Column::default(), Column::default()]),
            Table::new().with_columns([
                Column::default().width(4),
                Column::default().no_wrap().min_width(2).max_width(5),
            ]),
        ] {
            let complete = table
                .clone()
                .with_row_cells(["hello world", "界 tab"])
                .with_row_cells(["alpha", "z"]);
            for width in [0, 1, 2, 3, 6, 8, 9, 13, 20, 80, usize::MAX] {
                let options = console.options().update_width(width);
                assert_eq!(
                    table.measure_with_column_widths(&console, &options, &accumulated),
                    complete.rich_measure(&console, &options),
                    "width {width}, table {table:?}"
                );
            }
        }
    }

    #[test]
    fn measured_tables_pack_in_columns_and_refit_expanding_children() {
        use crate::renderables::{Columns, Panel};

        let table = Table::grid().padding(1, 0).with_row_cells(["a", "bc"]);
        let panel = Panel::from_text("")
            .expand(false)
            .with_measurable(table.clone().expand(true));
        let console = Console::builder().width(40).build();
        let segments = Renderable::render(&panel, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "╭──────╮\n│ a bc │\n╰──────╯\n");

        let columns = Columns::default()
            .expand(false)
            .gutter(1)
            .push_measurable(table.clone())
            .push_measurable(table);
        for (width, expected) in [(40, "a bc a bc"), (8, "a bc\na bc"), (9, "a bc a bc")] {
            let segments =
                Renderable::render(&columns, &console, &console.options().update_width(width));
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain.trim_end(), expected);
            assert!(plain.lines().all(|line| cell_len(line) <= width));
        }
    }

    #[test]
    fn unknown_table_children_respect_column_measurement_caps() {
        struct NeverRender;
        impl Renderable for NeverRender {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("measurement must not render children")
            }
        }
        let console = Console::builder().width(20).build();
        let table = Table::grid()
            .padding(1, 0)
            .with_column(Column::new("").max_width(4))
            .with_column(Column::new("").width(2))
            .with_row_cells([TableEntry::renderable(NeverRender), TableEntry::from("ok")]);
        assert_eq!(
            table.rich_measure(&console, &console.options()),
            Measurement::new(4, 7)
        );
    }

    #[test]
    fn table_measurement_counts_visible_cells_constraints_and_decoration() {
        let console = Console::new();
        let options = console.options();
        let table = Table::new()
            .with_columns([
                Column::new("x").footer("footer is longest"),
                Column::default().width(2),
            ])
            .with_row_cells(["界 tab", "0"]);
        // Two borders, one divider, four padding cells and a fixed column.
        assert_eq!(
            table.rich_measure(&console, &options),
            Measurement::new(12, 15)
        );
        let footer = table.clone().show_footer(true);
        assert_eq!(
            footer.rich_measure(&console, &options),
            Measurement::new(16, 26)
        );
        assert_eq!(
            footer.rich_measure(&console, &options.update_width(8)),
            Measurement::exact(8)
        );
        assert_eq!(
            Table::new().rich_measure(&console, &options),
            Measurement::zero()
        );
        assert_eq!(
            table
                .clone()
                .width(42)
                .rich_measure(&console, &options.update_width(6)),
            Measurement::exact(6)
        );
        assert_eq!(
            table
                .padding(usize::MAX, 0)
                .rich_measure(&console, &options.update_width(6)),
            Measurement::exact(6)
        );
    }

    #[test]
    fn nested_measurable_tables_fit_groups_and_panels_without_speculative_rendering() {
        use crate::renderables::{Group, Panel};
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Probe(Arc<AtomicUsize>);
        impl RichMeasure for Probe {
            fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
                assert!(console.safe_box());
                assert_eq!(options.markup, Some(false));
                assert_eq!(options.min_width, 0);
                assert!(options.max_width <= 6);
                Measurement::new(2, 6)
            }
        }
        impl Renderable for Probe {
            fn render<'a>(&'a self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
                self.0.fetch_add(1, Ordering::Relaxed);
                assert_eq!(options.size.width, options.max_width);
                assert!(options.max_width <= 6);
                vec![Segment::styled(
                    "界",
                    Style::new().bold().link("https://example.com"),
                )]
            }
        }

        let renders = Arc::new(AtomicUsize::new(0));
        let console = Console::builder().markup(false).safe_box(true).build();
        let inner = Table::grid()
            .padding(1, 0)
            .with_column(Column::default().max_width(6))
            .with_row_cells([
                TableEntry::measurable(Probe(renders.clone())),
                TableEntry::from("id"),
            ]);
        let table = Table::grid().with_row_cells([TableEntry::measurable(inner)]);
        let group = Group::new().push_measurable(table);
        let panel = Panel::default()
            .padding(0)
            .expand(false)
            .with_measurable(group);
        for (step, (viewport, expected)) in [(40, 11), (8, 8), (24, 11)].into_iter().enumerate() {
            let options = console.options().update_width(viewport);
            assert_eq!(
                panel.rich_measure(&console, &options),
                Measurement::exact(expected)
            );
            assert_eq!(renders.load(Ordering::Relaxed), step);
            let segments = Renderable::render(&panel, &console, &options);
            assert_eq!(renders.load(Ordering::Relaxed), step + 1);
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert!(
                plain.lines().all(|line| cell_len(line) == expected),
                "{plain:?}"
            );
            assert!(segments.iter().any(|segment| {
                segment.text.contains('界')
                    && segment
                        .style
                        .as_ref()
                        .is_some_and(|style| style.link.as_deref() == Some("https://example.com"))
            }));
        }
    }

    #[test]
    fn tabs_in_table_cells_use_the_same_width_during_measurement_and_layout() {
        let table = Table::grid().with_row_cells(["界\tz"]);
        let console = Console::new();
        assert_eq!(
            table.rich_measure(&console, &console.options()),
            Measurement::new(2, 9)
        );
        assert_eq!(table.render_plain(20), "界      z\n");
    }

    #[test]
    fn full_justified_column_expands_wrapped_lines_but_not_the_final_line() {
        let text = Text::styled(
            "one two three four five",
            Style::new().bold().link("https://example.com/cell"),
        );
        let table = Table::grid()
            .padding(0, 0)
            .with_column(Column::new("").width(12).justify(JustifyMethod::Full))
            .with_row_cells([text]);
        let segments = table.render(12);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "one      two\nthree   four\nfive        \n");
        for word in ["one", "two", "three", "four", "five"] {
            let segment = segments
                .iter()
                .find(|segment| segment.text.contains(word))
                .unwrap();
            let style = segment.style.as_ref().unwrap();
            assert!(style.attributes.contains(Attributes::BOLD));
            assert_eq!(style.link.as_deref(), Some("https://example.com/cell"));
        }
    }

    #[test]
    fn test_column_new() {
        let col = Column::new("Name");
        assert_eq!(col.header.plain(), "Name");
    }

    #[test]
    fn test_table_new() {
        let table = Table::new();
        assert!(table.columns.is_empty());
        assert!(table.rows.is_empty());
    }

    #[test]
    fn test_table_with_columns() {
        let table = Table::new()
            .with_column(Column::new("Name"))
            .with_column(Column::new("Age"));
        assert_eq!(table.columns.len(), 2);
    }

    #[test]
    fn test_table_add_row() {
        let mut table = Table::new()
            .with_column(Column::new("Name"))
            .with_column(Column::new("Age"));

        table.add_row_cells(["Alice", "30"]);
        table.add_row_cells(["Bob", "25"]);

        assert_eq!(table.rows.len(), 2);
    }

    #[test]
    fn grid_grows_with_ragged_rows_and_pads_earlier_rows() {
        let mut grid = Table::grid()
            .padding(1, 0)
            .with_row_cells(["A"])
            .with_row(Row::new(vec![Cell::new("BB"), Cell::new("12")]));
        grid.add_rows([Row::new(vec![
            Cell::new("C"),
            Cell::new("3"),
            Cell::from_markup("[bold]Z[/]"),
        ])]);

        assert_eq!(grid.render_plain(80), "A      \nBB 12  \nC  3  Z\n");
        assert!(grid.render(80).iter().any(|seg| {
            seg.text == "Z"
                && seg
                    .style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
        }));
    }

    #[test]
    fn grid_only_measures_visible_cells_and_has_no_border_in_safe_mode() {
        let grid = Table::grid()
            .safe_box(true)
            .with_column(Column::new("invisible header").footer("invisible footer"))
            .with_row_markup(["[bold]x[/]", "y"]);
        assert_eq!(grid.render_plain(40), "xy\n");
        let headed = grid.show_header(true).show_footer(true);
        let output = headed.render_plain(40);
        assert_eq!(output.lines().count(), 3);
        assert!(output.contains("invisible header"));
        assert!(output.contains("invisible footer"));
    }

    #[test]
    fn test_table_render() {
        let mut table = Table::new()
            .with_column(Column::new("Name"))
            .with_column(Column::new("Age"));

        table.add_row_cells(["Alice", "30"]);

        let segments = table.render(40);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();

        assert!(text.contains("Name"));
        assert!(text.contains("Age"));
        assert!(text.contains("Alice"));
        assert!(text.contains("30"));
    }

    #[test]
    fn test_table_leading_without_separators() {
        let mut table = Table::new()
            .with_column(Column::new("X"))
            .show_header(false)
            .show_lines(false)
            .leading(1);

        table.add_row_cells(["1"]);
        table.add_row_cells(["2"]);

        let output = table.render_plain(20);
        let lines: Vec<&str> = output.lines().collect();

        assert_eq!(lines.len(), 5);
        assert!(lines[1].contains('1'));
        assert!(lines[3].contains('2'));
        assert!(!lines[2].contains('1'));
        assert!(!lines[2].contains('2'));
        assert_eq!(cell_len(lines[2]), cell_len(lines[1]));
    }

    #[test]
    fn test_table_leading_with_separators() {
        let mut table = Table::new()
            .with_column(Column::new("X"))
            .ascii()
            .show_header(false)
            .show_lines(true)
            .leading(1);

        table.add_row_cells(["1"]);
        table.add_row_cells(["2"]);

        let output = table.render_plain(20);
        let lines: Vec<&str> = output.lines().collect();

        assert_eq!(lines.len(), 6);
        assert!(lines[1].contains('1'));
        assert!(lines[4].contains('2'));
        assert!(!lines[2].contains('1'));
        assert!(!lines[2].contains('2'));
        assert!(!lines[2].contains('-'));
        assert!(lines[3].contains('-'));
        assert_eq!(cell_len(lines[2]), cell_len(lines[1]));
    }

    #[test]
    fn test_table_vertical_padding_header_body_footer() {
        let mut table = Table::new()
            .with_column(Column::new("H").footer("F"))
            .ascii()
            .padding(1, 1)
            .show_footer(true);

        table.add_row_cells(["B"]);

        let output = table.render_plain(40);
        let lines: Vec<&str> = output.lines().collect();

        let header_idx = lines.iter().position(|line| line.contains('H')).unwrap();
        let body_idx = lines.iter().position(|line| line.contains('B')).unwrap();
        let footer_idx = lines.iter().position(|line| line.contains('F')).unwrap();

        let blank_indices = [
            header_idx - 1,
            header_idx + 1,
            body_idx - 1,
            body_idx + 1,
            footer_idx - 1,
            footer_idx + 1,
        ];

        for &idx in &blank_indices {
            let line = lines[idx];
            assert!(line.contains('|'));
            assert!(!line.contains('-'));
            assert!(!line.contains('H'));
            assert!(!line.contains('B'));
            assert!(!line.contains('F'));
        }

        let header_width = cell_len(lines[header_idx]);
        assert_eq!(cell_len(lines[header_idx - 1]), header_width);
        assert_eq!(cell_len(lines[header_idx + 1]), header_width);

        let body_width = cell_len(lines[body_idx]);
        assert_eq!(cell_len(lines[body_idx - 1]), body_width);
        assert_eq!(cell_len(lines[body_idx + 1]), body_width);

        let footer_width = cell_len(lines[footer_idx]);
        assert_eq!(cell_len(lines[footer_idx - 1]), footer_width);
        assert_eq!(cell_len(lines[footer_idx + 1]), footer_width);
    }

    #[test]
    fn test_table_ascii() {
        let mut table = Table::new().with_column(Column::new("X")).ascii();

        table.add_row_cells(["1"]);

        let text = table.render_plain(20);
        assert!(text.contains('+')); // ASCII corners
        assert!(text.contains('-')); // ASCII horizontal
    }

    #[test]
    fn test_table_no_header() {
        let mut table = Table::new()
            .with_column(Column::new("Name"))
            .show_header(false);

        table.add_row_cells(["Alice"]);

        let text = table.render_plain(30);
        assert!(!text.contains("Name")); // Header hidden
        assert!(text.contains("Alice"));
    }

    #[test]
    fn test_table_with_title() {
        let mut table = Table::new()
            .with_column(Column::new("X").width(10))
            .title("My Table");

        table.add_row_cells(["1"]);

        let text = table.render_plain(30);
        assert!(text.contains("My Table"));
    }

    #[test]
    fn test_table_title_preserves_spans_and_style() {
        use crate::style::Attributes;

        let mut title = Text::new("Title");
        title.stylize(0, 5, Style::new().bold());

        let red = Style::new().color(crate::color::Color::parse("red").unwrap());
        let mut table = Table::new()
            .with_column(Column::new("X"))
            .title(title)
            .title_style(red);

        table.add_row_cells(["1"]);

        let segments = table.render(30);
        let has_styled_title = segments.iter().any(|seg| {
            seg.text.contains("Title")
                && seg
                    .style
                    .as_ref()
                    .is_some_and(|style| style.color.is_some())
                && seg
                    .style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
        });

        assert!(has_styled_title);
    }

    #[test]
    fn test_caption_alignment_preserves_line_width() {
        let justifies = [
            JustifyMethod::Left,
            JustifyMethod::Center,
            JustifyMethod::Right,
        ];

        for justify in justifies {
            let mut table = Table::new()
                .with_column(Column::new("Col").width(6))
                .caption("A very long caption")
                .caption_justify(justify);
            table.add_row_cells(["Value"]);

            let output = table.render_plain(40);
            let lines: Vec<&str> = output.lines().collect();
            assert!(lines.len() >= 2, "Expected at least border + caption");

            let caption_line = lines.last().expect("caption line");
            let border_line = lines.iter().rev().nth(1).expect("bottom border line");

            assert_eq!(
                cell_len(caption_line),
                cell_len(border_line),
                "caption width mismatch for {justify:?}"
            );
        }
    }

    #[test]
    fn multiline_annotations_fit_each_line_and_preserve_title_styles() {
        let mut title = Text::styled("one two three\n界", Style::new().italic());
        title.stylize(8, 13, Style::new().link("https://example.com/title"));
        let table = Table::grid()
            .with_column(Column::default().width(8))
            .with_row_cells(["body"])
            .title(title)
            .title_style(Style::new().bold())
            .title_justify(JustifyMethod::Right)
            .caption("A\n\nB")
            .caption_justify(JustifyMethod::Center);
        // Rich 13.9.4 Table.grid with width=8, a right title and centered caption.
        assert_eq!(
            table.render_plain(20),
            " one two\n   three\n      界\nbody    \n   A    \n        \n   B    \n"
        );
        assert!(table.render(20).iter().any(|segment| {
            segment.text == "three"
                && segment.style.as_ref().is_some_and(|style| {
                    style
                        .attributes
                        .contains(Attributes::ITALIC | Attributes::BOLD)
                        && style.link.as_deref() == Some("https://example.com/title")
                })
        }));
    }

    #[test]
    fn bounded_annotations_and_cells_skip_hidden_tab_expansion() {
        let link = Style::new().link("https://example.com/build");
        let mut title = Text::styled("界\nA\tB", link.clone());
        title.tab_size = usize::MAX;
        let mut value = Text::new("C\tD");
        value.tab_size = usize::MAX;
        let mut caption = Text::new("E\tF\nend");
        caption.tab_size = usize::MAX;
        caption.overflow = OverflowMethod::Ignore;
        let table = Table::grid()
            .with_column(Column::default().width(4).overflow(OverflowMethod::Ignore))
            .title(title)
            .title_justify(JustifyMethod::Left)
            .with_row_cells([value])
            .caption(caption)
            .caption_justify(JustifyMethod::Left);
        let console = Console::builder().width(4).build();
        let expected = "界  \nA   \nB   \nC   \nE   \nend \n";
        for height in 1..=6 {
            let rows =
                Renderable::render(&table, &console, &console.options().update_height(height));
            assert_eq!(
                rows.iter().map(|s| s.text.as_ref()).collect::<String>(),
                expected
                    .split_inclusive('\n')
                    .take(height)
                    .collect::<String>()
            );
            assert!(rows.iter().any(|s| {
                s.text.contains('界')
                    && s.style
                        .as_ref()
                        .is_some_and(|style| style.link == link.link)
            }));
        }
        assert_eq!(table.render_plain(4), expected);
    }

    #[test]
    fn annotations_respect_no_wrap_and_refit_on_resize() {
        let mut caption = Text::new("long caption\nend");
        caption.no_wrap = true;
        caption.overflow = OverflowMethod::Ignore;
        let table = Table::grid()
            .with_column(Column::default().width(5))
            .with_row_cells(["x"])
            .title("alpha beta gamma")
            .title_justify(JustifyMethod::Left)
            .caption(caption)
            .caption_justify(JustifyMethod::Left);
        assert_eq!(
            table.render_plain(5),
            "alpha\nbeta \ngamma\nx    \nlong \nend  \n"
        );
        for width in [1, 3, 5] {
            let plain = table.render_plain(width);
            assert!(plain.lines().all(|line| cell_len(line) == width));
        }
    }

    #[test]
    fn table_measurement_combines_natural_text_widths_and_tab_stops() {
        let console = Console::builder().width(40).build();
        let table = Table::grid().with_row_cells(["alpha beta", "xyz"]);
        assert_eq!(console.measure(&table, None), Measurement::new(8, 13));

        let mut tabbed = Text::new("界\tx");
        tabbed.tab_size = 4;
        let table = Table::grid()
            .padding(1, 0)
            .with_row_cells([tabbed, Text::new("a bb")]);
        assert_eq!(console.measure(&table, None), Measurement::new(5, 10));
        assert_eq!(table.render_plain(40), "界  x a bb\n");
    }

    #[test]
    fn table_measurement_obeys_visibility_and_explicit_bounds() {
        let console = Console::builder().width(40).build();
        let table = Table::grid()
            .with_column(Column::new("long title").footer("footer words"))
            .with_row_cells(["ok"]);
        assert_eq!(console.measure(&table, None), Measurement::exact(2));
        let table = table.show_header(true).show_footer(true);
        assert_eq!(console.measure(&table, None), Measurement::new(6, 12));

        let bounded = Table::grid()
            .with_column(Column::default().width(6))
            .with_column(Column::default().min_width(3).max_width(4))
            .with_row_cells(["a", "bb"]);
        assert_eq!(console.measure(&bounded, None), Measurement::exact(9));
        assert_eq!(
            console.measure(&bounded.clone().min_width(20), None),
            Measurement::exact(20)
        );
        // Python Rich 13.9.4 Measurement.get reports (9, 12) here: the
        // content minimum is 6 + 3, while width=20 only fixes the maximum
        // before the enclosing 12-cell budget is applied.
        assert_eq!(
            bounded
                .width(20)
                .rich_measure(&console, &console.options().update_width(12)),
            Measurement::new(9, 12)
        );
        assert_eq!(console.measure(&Table::new(), None), Measurement::zero());

        let extreme = Table::new()
            .padding(usize::MAX, 0)
            .with_column(Column::default().min_width(usize::MAX))
            .with_row_cells(["x"]);
        for width in [0, 1, 7, 40] {
            let measured = extreme.rich_measure(&console, &console.options().update_width(width));
            assert!(measured.minimum <= measured.maximum);
            assert!(measured.maximum <= width);
        }
    }

    #[test]
    fn measured_table_cells_receive_active_options_without_speculative_rendering() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Probe {
            renders: Arc<AtomicUsize>,
            widths: Arc<Mutex<Vec<usize>>>,
        }
        impl RichMeasure for Probe {
            fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
                assert_eq!(console.tab_size(), 3);
                assert_eq!(options.min_width, 0);
                assert_eq!(options.height, None);
                assert!(options.max_width <= 19);
                Measurement::new(2, 4)
            }
        }
        impl Renderable for Probe {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert_eq!(console.tab_size(), 3);
                assert_eq!(options.min_width, options.max_width);
                assert_eq!(options.height, None);
                self.renders.fetch_add(1, Ordering::SeqCst);
                self.widths.lock().unwrap().push(options.max_width);
                vec![Segment::styled(
                    "link",
                    Style::new().bold().link("https://example.com/table"),
                )]
            }
        }

        let renders = Arc::new(AtomicUsize::new(0));
        let widths = Arc::new(Mutex::new(Vec::new()));
        let table = Table::grid().padding(1, 0).with_row_cells([
            TableEntry::measurable(Probe {
                renders: Arc::clone(&renders),
                widths: Arc::clone(&widths),
            }),
            TableEntry::from("OK"),
        ]);
        let console = Console::builder().width(20).tab_size(3).build();
        let mut options = console.options();
        options.height = Some(8);
        assert_eq!(
            table.rich_measure(&console, &options),
            Measurement::new(5, 7)
        );
        assert_eq!(renders.load(Ordering::SeqCst), 0);

        for width in [20, 6, 3, 20] {
            let segments = Renderable::render(&table, &console, &options.update_width(width));
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert!(plain.lines().all(|line| cell_len(line) <= width));
            assert!(segments.iter().any(|segment| {
                segment.style.as_ref().is_some_and(|style| {
                    style.link.as_deref() == Some("https://example.com/table")
                        && style.attributes.contains(Attributes::BOLD)
                })
            }));
            if width == 20 {
                assert_eq!(plain, "link OK\n");
            }
        }
        assert_eq!(renders.load(Ordering::SeqCst), 4);
        let widths = widths.lock().unwrap();
        assert_eq!(widths[0], 4);
        assert_eq!(widths[3], 4);
    }

    #[test]
    fn nested_measured_tables_keep_natural_widths_and_survive_cloning() {
        fn assert_send_sync<T: Send + Sync>(_: &T) {}

        let child = Table::grid().padding(1, 0).with_row_cells(["one", "two"]);
        let table = Table::grid()
            .padding(1, 0)
            .with_row_cells([TableEntry::measurable(child), TableEntry::from("OK")]);
        assert_send_sync(&table);
        let console = Console::builder().width(80).build();
        assert_eq!(console.measure(&table, None), Measurement::exact(10));
        assert_eq!(table.render_plain(80), "one two OK\n");
        assert_eq!(table.clone().render_plain(80), "one two OK\n");

        let panels = Table::grid().padding(1, 0).with_row_cells([
            TableEntry::measurable(crate::renderables::Panel::from_text("OK")),
            TableEntry::from("status"),
        ]);
        let output = panels.render_plain(80);
        assert_eq!(output, "╭────╮ status\n│ OK │       \n╰────╯       \n");
        assert_eq!(console.measure(&panels, None), Measurement::exact(13));
    }

    #[test]
    fn nested_tables_in_header_and_footer_match_python_rich() {
        let header = Table::grid()
            .with_row_cells(["日", "x"])
            .with_row_cells(["a", "y"]);
        let footer = Table::grid().with_row_cells(["end"]);
        let table = Table::grid()
            .show_header(true)
            .show_footer(true)
            .with_column_entries(Column::from_entries(
                TableEntry::measurable(header),
                TableEntry::measurable(footer),
            ))
            .with_row_cells(["1"]);

        // Rich 13.9.4, Table.grid with nested Table.grid header and footer.
        for width in [3, 12] {
            let console = Console::builder().width(width).build();
            assert_eq!(console.measure(&table, None), Measurement::exact(3));
            assert_eq!(table.render_plain(width), "日x\na y\n1  \nend\n");
        }
        let hidden = table.clone().show_header(false).show_footer(false);
        assert_eq!(hidden.render_plain(12), "1\n");
    }

    #[test]
    fn header_and_footer_render_only_when_visible_and_inherit_styles() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Bar(Arc<AtomicUsize>);
        impl Renderable for Bar {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert_eq!(console.tab_size(), 3);
                assert_eq!(options.max_width, 4);
                assert_eq!(options.min_width, options.max_width);
                self.0.fetch_add(1, Ordering::Relaxed);
                vec![Segment::styled(
                    "=".repeat(options.max_width),
                    Style::new().link("https://example.com/column"),
                )]
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let column = Column::from_entries(
            TableEntry::renderable(Bar(Arc::clone(&calls))),
            Cell::new("end").style(Style::new().italic()),
        )
        .max_width(4)
        .header_style(Style::new().underline())
        .footer_style(Style::new().dim());
        let table = Table::grid()
            .with_column_entries(column)
            .with_row_cells(["x"]);
        let console = Console::builder().width(10).tab_size(3).build();
        assert_eq!(console.measure(&table, None), Measurement::exact(1));
        let hidden_output = Renderable::render(&table, &console, &console.options());
        assert!(hidden_output.iter().any(|segment| segment.text == "x"));
        assert_eq!(calls.load(Ordering::Relaxed), 0);

        let table = table.show_header(true).show_footer(true);
        assert_eq!(console.measure(&table, None), Measurement::new(3, 4));
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        let visible = Renderable::render(&table, &console, &console.options());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(visible.iter().any(|segment| {
            segment.text == "===="
                && segment.style.as_ref().is_some_and(|style| {
                    style.link.as_deref() == Some("https://example.com/column")
                        && style.attributes.contains(Attributes::UNDERLINE)
                })
        }));
        assert!(visible.iter().any(|segment| segment.text.contains("end")
            && segment.style.as_ref().is_some_and(|style| {
                style
                    .attributes
                    .contains(Attributes::DIM | Attributes::ITALIC)
            })));
    }

    #[test]
    fn tables_compose_with_fitting_panels_groups_and_automatic_columns() {
        use crate::renderables::{Columns, Group, Panel};

        let console = Console::builder().width(40).build();
        let table = Table::grid().expand(true).with_row_cells(["hello"]);
        let panel = Panel::default().expand(false).with_measurable(&table);
        let plain: String = Renderable::render(&panel, &console, &console.options())
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "╭───────╮\n│ hello │\n╰───────╯\n");

        let group = Group::new().push_measurable(&table);
        assert_eq!(console.measure(&group, None), Measurement::exact(5));
        let columns = Columns::default()
            .gutter(1)
            .expand(false)
            .push_measurable(Table::grid().with_row_cells(["one"]))
            .push_measurable(Table::grid().with_row_cells(["two"]));
        let segments = Renderable::render(&columns, &console, &console.options().update_width(7));
        let output: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(output.trim_end_matches('\n'), "one two");
    }

    #[test]
    fn unmeasured_cells_keep_conservative_measurement_and_leftover_allocation() {
        struct Unknown;
        impl Renderable for Unknown {
            fn render<'a>(&'a self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
                vec![Segment::new("x".repeat(options.max_width), None)]
            }
        }

        let console = Console::builder().width(20).build();
        let table = Table::grid().with_row_cells([
            TableEntry::from("1234567890"),
            TableEntry::renderable(Unknown),
        ]);
        assert_eq!(console.measure(&table, None), Measurement::new(11, 20));
        assert_eq!(table.render_plain(20), "1234567890xxxxxxxxxx\n");

        let capped = Table::grid()
            .with_column(Column::default().max_width(7))
            .with_column(Column::default())
            .with_row_cells([TableEntry::renderable(Unknown), TableEntry::from("OK")]);
        assert_eq!(console.measure(&capped, None), Measurement::new(3, 9));
        assert_eq!(capped.render_plain(20), "xxxxxxxOK\n");
    }

    #[test]
    fn test_calculate_widths() {
        let mut table = Table::new()
            .with_column(Column::new("Name"))
            .with_column(Column::new("Age"));

        table.add_row_cells(["Alice", "30"]);

        let widths = table.calculate_widths(50);
        assert_eq!(widths.len(), 2);
        assert!(widths[0] >= 4); // "Name" or "Alice"
        assert!(widths[1] >= 2); // "30"
    }

    #[test]
    fn test_column_constraints() {
        let table = Table::new()
            .with_column(Column::new("X").width(10))
            .with_column(Column::new("Y").min_width(5));

        let widths = table.calculate_widths(50);
        assert_eq!(widths[0], 10);
        assert!(widths[1] >= 5);
    }

    #[test]
    fn test_table_fixed_width_applies_even_without_expand() {
        let mut table = Table::new()
            .with_column(Column::new("A"))
            .with_column(Column::new("B"))
            .width(12);
        table.add_row_cells(["1", "2"]);

        let output = table.render_plain(40);
        let line = output.lines().next().expect("output line");

        assert_eq!(cell_len(line), 12);
    }

    #[test]
    fn expansion_assigns_every_spare_cell_once() {
        for ratio in [None, Some(1), Some(usize::MAX)] {
            let column = Column {
                ratio,
                ..Column::default()
            };
            let grid = Table::grid()
                .expand(true)
                .with_columns(vec![column; 4])
                .with_row_cells(["a", "b", "c", "d"]);
            for width in 4..24 {
                let widths = grid.calculate_widths(width);
                assert_eq!(widths.iter().sum::<usize>(), width);
                assert!(widths.iter().max().unwrap() - widths.iter().min().unwrap() <= 1);
                assert_eq!(
                    cell_len(grid.render_plain(width).trim_end_matches('\n')),
                    width
                );
            }
        }
    }

    #[test]
    fn positive_ratios_reserve_content_sized_and_zero_ratio_columns() {
        let grid = Table::grid()
            .expand(true)
            .with_columns([
                Column::default(),
                Column::default().ratio(1),
                Column::default().ratio(0),
                Column::default().ratio(3),
            ])
            .with_row_cells(["a", "b", "c", "d"]);
        assert_eq!(grid.calculate_widths(12), [1, 3, 1, 7]);

        // Deliberate Rust behavior: a zero ratio keeps its content width even
        // beside positive ratios, independently of the column's position.
        let grid = Table::grid()
            .expand(true)
            .with_columns([
                Column::default(),
                Column::default().ratio(1),
                Column::default().ratio(0),
                Column::default().ratio(3),
            ])
            .with_row_cells(["a", "b", "zero", "d"]);
        assert_eq!(grid.calculate_widths(24), [1, 5, 4, 14]);
    }

    #[test]
    fn positive_ratios_share_the_entire_budget_before_content_collapse() {
        // Executed against Python Rich 13.9.4 Table.grid(expand=True).
        // Primary algorithm: Textualize/rich v13.9.4 rich/table.py:525-555.
        for length in [40, 80] {
            let content = "a".repeat(length);
            let equal = Table::grid()
                .expand(true)
                .with_columns([Column::default().ratio(1), Column::default().ratio(1)])
                .with_row_cells([content.as_str(), "bbbb"]);
            assert_eq!(equal.calculate_widths(60), [30, 30]);
        }
        let weighted = Table::grid()
            .expand(true)
            .with_columns([Column::default().ratio(1), Column::default().ratio(3)])
            .with_row_cells(["aaaaaaaaaaaa", "b"]);
        assert_eq!(weighted.calculate_widths(24), [6, 18]);
    }

    #[test]
    fn ratio_allocation_reserves_fixed_and_bounded_columns() {
        // These exact allocations were generated with Python Rich 13.9.4.
        let bounded = Table::grid()
            .expand(true)
            .with_columns([
                Column::default().width(6),
                Column::default().max_width(3),
                Column::default().ratio(1),
                Column::default().ratio(3),
            ])
            .with_row_cells(["fixed", "oversized", "left content", "r"]);
        assert_eq!(bounded.calculate_widths(33), [6, 3, 6, 18]);

        let minimum = Table::grid()
            .expand(true)
            .with_columns([
                Column::default().min_width(8),
                Column::default().ratio(1),
                Column::default().ratio(3),
            ])
            .with_row_cells(["a", "left content", "r"]);
        assert_eq!(minimum.calculate_widths(24), [8, 4, 12]);

        let flexible_width = Table::grid()
            .expand(true)
            .with_columns([
                Column::default().width(10).ratio(1),
                Column::default().ratio(3),
            ])
            .with_row_cells(["a", "right content"]);
        assert_eq!(flexible_width.calculate_widths(24), [10, 14]);
    }

    #[test]
    fn explicit_table_width_activates_ratios_but_minimum_width_does_not() {
        // Python Rich 13.9.4: width=20 produces [10,10]; min_width=20
        // with expand=False pads the natural [6,1] to [18,2].
        let fixed = Table::grid()
            .expand(false)
            .width(20)
            .with_columns([Column::default().ratio(1), Column::default().ratio(1)])
            .with_row_cells(["aaaaaaaaaaaa", "b"]);
        assert_eq!(fixed.calculate_widths(40), [10, 10]);

        let minimum = Table::grid()
            .expand(false)
            .min_width(20)
            .with_columns([Column::default().ratio(1), Column::default().ratio(1)])
            .with_row_cells(["abcdef", "b"]);
        assert_eq!(minimum.calculate_widths(40), [18, 2]);
    }

    #[test]
    fn ratio_rounding_preserves_the_budget_and_feasible_minimums() {
        // Python Rich 13.9.4 allocates an 11-cell 1:1:1 grid as [4,4,3].
        for ratio in [1, usize::MAX] {
            let equal = Table::grid()
                .expand(true)
                .with_columns(vec![Column::default().ratio(ratio); 3])
                .with_row_cells(["a", "b", "c"]);
            assert_eq!(equal.calculate_widths(11), [4, 4, 3]);
            let widths = equal.calculate_widths(usize::MAX);
            assert_eq!(widths.iter().sum::<usize>(), usize::MAX);
            assert!(widths.iter().max().unwrap() - widths.iter().min().unwrap() <= 1);
        }

        // Preserve Rust's configured minimums even when Python's flex phase
        // would override them, including a floor on the last rounded share.
        let minimums = Table::grid()
            .expand(true)
            .with_columns([
                Column::default().ratio(1),
                Column::default().ratio(2).min_width(3),
                Column::default().ratio(3).min_width(5),
            ])
            .with_row_cells(["a", "b", "c"]);
        assert_eq!(minimums.calculate_widths(10), [2, 3, 5]);

        let reserved = Table::grid()
            .expand(true)
            .with_columns([
                Column::default(),
                Column::default().ratio(1),
                Column::default().ratio(3).min_width(16),
            ])
            .with_row_cells(["fixed", "a", "b"]);
        assert_eq!(reserved.calculate_widths(24), [5, 3, 16]);

        let infeasible = Table::grid().expand(true).with_columns(vec![
            Column::default()
                .width(usize::MAX)
                .ratio(usize::MAX);
            2
        ]);
        for available in [0, 1, 2, 10, usize::MAX] {
            let widths = infeasible.calculate_widths(available);
            assert_eq!(widths.iter().sum::<usize>(), available);
            assert!(widths.iter().max().unwrap() - widths.iter().min().unwrap() <= 1);
        }
    }

    #[test]
    fn infeasible_column_minimums_fit_before_rendering_children() {
        use std::sync::Mutex;

        struct WidthProbe(Arc<Mutex<Vec<usize>>>);

        impl Renderable for WidthProbe {
            fn render<'a>(
                &'a self,
                _console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                // Fail before allocating if a requested width leaks through.
                assert!(options.max_width <= 40);
                assert_eq!(options.min_width, options.max_width);
                self.0.lock().unwrap().push(options.max_width);
                vec![Segment::styled(
                    "x".repeat(options.max_width),
                    Style::new().bold(),
                )]
            }
        }

        for first_column in [
            Column::default().width(usize::MAX),
            Column::default().min_width(usize::MAX),
        ] {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let table = Table::grid()
                .padding(1, 0)
                .with_column(first_column)
                .with_column(Column::default().width(4).no_wrap())
                .with_row_cells([
                    TableEntry::renderable(WidthProbe(Arc::clone(&seen))),
                    TableEntry::from("100%"),
                ]);
            let console = Console::builder().width(40).force_terminal(false).build();
            for width in [12, 20, 40, 12] {
                let segments =
                    Renderable::render(&table, &console, &console.options().update_width(width));
                let plain: String = segments
                    .iter()
                    .map(|segment| segment.text.as_ref())
                    .collect();
                assert_eq!(plain, format!("{} 100%\n", "x".repeat(width - 5)));
                assert!(segments.iter().any(|segment| {
                    segment.text.starts_with('x')
                        && segment
                            .style
                            .as_ref()
                            .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
                }));
            }
            assert_eq!(*seen.lock().unwrap(), [7, 15, 35, 7]);
        }
    }

    #[test]
    fn infeasible_widths_and_extreme_requests_cannot_overflow_the_budget() {
        let extreme = Table::grid().with_columns([
            Column::default().width(usize::MAX),
            Column::default().min_width(usize::MAX),
            Column::default().width(usize::MAX),
            Column::default().min_width(usize::MAX),
        ]);
        for available in [0, 1, 2, 3, 4, 7, 20, usize::MAX] {
            let widths = extreme.calculate_widths(available);
            assert_eq!(widths.iter().sum::<usize>(), available);
            assert!(widths.iter().max().unwrap() - widths.iter().min().unwrap() <= 1);
        }

        let flexible = Table::grid().with_columns(vec![Column::default(); 4]);
        let widths = flexible.collapse_widths(&[usize::MAX; 4], vec![1; 4], usize::MAX);
        assert_eq!(widths.iter().sum::<usize>(), usize::MAX);
        assert!(widths.iter().all(|&width| width >= 1));
    }

    #[test]
    fn feasible_widths_keep_fixed_columns_and_existing_proportional_shrink() {
        let fixed = Table::grid()
            .padding(1, 0)
            .with_column(Column::default().width(6))
            .with_column(Column::default().width(4))
            .with_row_cells(["work", "100%"]);
        assert_eq!(fixed.calculate_widths(20), [6, 4]);
        assert_eq!(fixed.render_plain(20), "work   100%\n");

        let flexible = Table::grid().with_row_cells(["abcdefghij", "abcdefghij", "abcdef"]);
        assert_eq!(flexible.calculate_widths(17), [7, 7, 3]);
    }

    #[test]
    fn borders_and_gutters_alone_cannot_exceed_the_viewport() {
        let bordered = Table::new()
            .with_column(Column::default())
            .with_column(Column::default())
            .with_row_cells(["left", "right"]);
        let grid = Table::grid().padding(2, 0).with_row_cells(["a", "b", "c"]);
        for width in 0..=12 {
            for table in [&bordered, &grid] {
                let plain = table.render_plain(width);
                if width == 0 {
                    assert_eq!(plain, "");
                }
                assert!(
                    plain.lines().all(|line| cell_len(line) <= width),
                    "width={width}: {plain:?}"
                );
            }
        }
    }

    #[test]
    fn oversized_padding_is_bounded_before_building_decorations() {
        let table = Table::new()
            .padding(usize::MAX, 0)
            .title("Title")
            .caption("Caption")
            .with_column(Column::new("Header"))
            .with_row_cells(["payload"]);
        let output = table.render_plain(12);
        assert!(output.contains("Title"), "{output:?}");
        assert!(output.contains("Caption"), "{output:?}");
        assert!(output.lines().all(|line| cell_len(line) <= 12));
        assert_ne!(output, "");
    }

    #[test]
    fn unused_grid_padding_does_not_allocate_or_change_content() {
        let table = Table::grid()
            .title("Heading")
            .caption("Caption")
            .with_row_cells(["payload"]);
        let expected = table.render_plain(12);
        let output = table.padding(usize::MAX, 0).render_plain(12);
        assert_eq!(output, expected);
        assert!(output.contains("Heading"));
        assert!(output.contains("payload"));
        assert!(output.contains("Caption"));
        assert!(output.lines().all(|line| cell_len(line) <= 12));
    }

    #[test]
    fn oversized_progress_bar_does_not_hide_the_percentage_column() {
        use crate::renderables::progress::{
            BarColumn, BarStyle, Progress, ProgressColumn, TaskProgressColumn,
        };

        let console = Console::builder()
            .width(12)
            .force_terminal(false)
            .build()
            .shared();
        let progress = Progress::new(Arc::clone(&console)).with_columns(vec![
            Arc::new(
                BarColumn::new()
                    .bar_style(BarStyle::Ascii)
                    .with_table_column(Column::default().width(usize::MAX).no_wrap()),
            ),
            Arc::new(TaskProgressColumn),
        ]);
        let task = progress.add_task("work", Some(100));
        progress.update(task, 25).unwrap();
        let segments = Renderable::render(&progress, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain.lines().count(), 1);
        assert_eq!(cell_len(plain.trim_end_matches('\n')), 12);
        assert!(plain.ends_with(" 25%\n"), "{plain:?}");
        assert_eq!(progress.task(task).unwrap().completed, 25);
    }

    #[test]
    fn test_table_min_width_expands_to_minimum() {
        let mut table = Table::new().with_column(Column::new("A")).min_width(10);
        table.add_row_cells(["B"]);

        let output = table.render_plain(40);
        let line = output.lines().next().expect("output line");

        assert_eq!(cell_len(line), 10);
    }

    #[test]
    fn test_vertical_align() {
        let col = Column::new("Test").vertical(VerticalAlign::Middle);
        assert_eq!(col.vertical, VerticalAlign::Middle);
    }

    #[test]
    fn multiline_grid_positions_cells_within_the_rendered_row() {
        let grid = Table::grid()
            .padding(1, 0)
            .with_column(Column::default().vertical(VerticalAlign::Middle))
            .with_column(Column::default())
            .with_column(Column::default().vertical(VerticalAlign::Bottom))
            .with_row_cells(["M", "1\n2\n3\n4", "B"]);
        assert_eq!(grid.render_plain(40), "  1  \nM 2  \n  3  \n  4 B\n");
    }

    #[test]
    fn automatic_collapse_keeps_short_labels_and_styled_wide_glyphs_visible() {
        let description = "a b c d e f g h";
        let style = Style::new().bold().link("https://example.com/label");
        let table = Table::grid()
            .with_row_cells([Text::new(description), Text::styled("界", style.clone())]);
        // Python Rich Table.grid assigns these widths. A one-cell second
        // column would replace the linked character with a blank.
        for (width, first) in [(4, 2), (6, 4), (10, 8), (12, 10), (17, 15)] {
            assert_eq!(table.calculate_widths(width), [first, 2]);
            let output = table.render(width);
            let label = output.iter().find(|segment| segment.text == "界").unwrap();
            assert_eq!(label.style.as_ref(), Some(&style));
            let plain: String = output.iter().map(|s| s.text.as_ref()).collect();
            assert_eq!(plain.matches('界').count(), 1);
            assert!(plain.lines().all(|line| cell_len(line) == width));
        }
        for (cells, expected) in [
            ([description, "ready"], [5, 5]),
            (["ready", description], [5, 5]),
        ] {
            let table = Table::grid().with_row_cells(cells);
            assert_eq!(table.calculate_widths(10), expected);
            assert!(
                table
                    .render_plain(10)
                    .lines()
                    .next()
                    .unwrap()
                    .contains("ready")
            );
        }
    }

    #[test]
    fn measured_minimum_is_usable_by_nested_children_without_repeating_callbacks() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Child<'a>(&'a AtomicUsize);

        impl RichMeasure for Child<'_> {
            fn rich_measure(&self, _: &Console, _: &ConsoleOptions) -> Measurement {
                self.0.fetch_add(1, Ordering::Relaxed);
                Measurement::new(5, 8)
            }
        }

        impl Renderable for Child<'_> {
            fn render<'a>(&'a self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
                assert_eq!(options.max_width, 5);
                vec![Segment::new("READY", None)]
            }
        }

        let calls = AtomicUsize::new(0);
        let table = Table::grid().padding(1, 0).with_row_cells([
            TableEntry::from("one two six ten one two six ten"),
            TableEntry::measurable(Child(&calls)),
        ]);
        let console = Console::builder().width(40).build();
        let measured = table.rich_measure(&console, &console.options());
        assert_eq!(measured.minimum, 9);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert!(
            table
                .render_plain(measured.minimum)
                .starts_with("one READY\n")
        );
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn column_floors_include_header_footer_and_individual_nonwrapping_cells() {
        let table = Table::grid()
            .show_header(true)
            .with_columns([Column::new("A"), Column::new("HTTP").footer("READY")])
            .with_row_cells(["a b c d e f g h", "ok"]);
        assert_eq!(table.calculate_widths(8), [4, 4]);
        let table = table.show_footer(true);
        assert_eq!(table.calculate_widths(8), [3, 5]);
        assert!(table.render_plain(8).ends_with("   READY\n"));

        let mut status = Text::new("on air");
        status.no_wrap = true;
        let table = Table::grid().with_row_cells([Text::new("a b c d e f g h"), status]);
        assert_eq!(table.calculate_widths(8), [2, 6]);
        assert!(table.render_plain(8).starts_with("a on air\n"));
    }

    #[test]
    fn hidden_rows_affect_prefix_collapse_through_both_width_bounds() {
        let visible = Table::grid().padding(1, 0).with_row_cells(["a", "b"]);
        let complete = visible.clone().with_row_cells(["a b c d e f g h", "ready"]);
        let hidden = [Measurement::new(1, 15), Measurement::exact(5)];
        for width in [7, 9, 11, 18, 21] {
            let prefix = visible.render_prefix(None, width, Some(1), &hidden);
            assert_eq!(prefix, complete.render_prefix(None, width, Some(1), &[]));
            let plain: String = prefix.iter().map(|s| s.text.as_ref()).collect();
            assert_eq!(plain, format!("a{}b    \n", " ".repeat(width - 6)));
        }
    }

    #[test]
    fn no_wrap_status_uses_its_natural_width_before_wrapping_descriptions() {
        let status = Column::default().no_wrap().overflow(OverflowMethod::Crop);
        let table = Table::grid()
            .with_column(status.clone())
            .with_column(Column::default())
            .with_row_cells(["FAILED", "the quick brown fox"]);

        // Widths from Python Rich 13.9.4 Table.grid, measured at each viewport.
        for (width, description_width) in [(25, 19), (14, 8), (10, 4), (8, 2)] {
            assert_eq!(table.calculate_widths(width), [6, description_width]);
            let output = table.render_plain(width);
            assert!(output.starts_with("FAILED"));
            assert!(output.lines().all(|line| cell_len(line) == width));
        }
        let reversed = Table::grid()
            .with_column(Column::default())
            .with_column(status.clone())
            .with_row_cells(["the quick brown fox", "FAILED"]);
        assert_eq!(reversed.calculate_widths(14), [8, 6]);

        // A constrained viewport still respects feasible configured floors.
        let constrained = Table::grid()
            .with_column(status)
            .with_column(Column::default().min_width(6))
            .with_row_cells(["FAILED", "the quick brown fox"]);
        assert_eq!(constrained.calculate_widths(10), [4, 6]);
        assert!(constrained.render_plain(10).starts_with("FAILthe"));
        for width in 0..8 {
            assert!(
                constrained
                    .render_plain(width)
                    .lines()
                    .all(|line| cell_len(line) <= width)
            );
        }
    }

    #[test]
    fn no_wrap_honors_ellipsis_and_explicit_line_breaks() {
        let grid = Table::grid()
            .with_column(
                Column::default()
                    .width(5)
                    .no_wrap()
                    .overflow(OverflowMethod::Ellipsis),
            )
            .with_row_cells(["abcdefghijkl\nnext"]);
        assert_eq!(grid.render_plain(40), "ab...\nnext \n");
    }

    #[test]
    fn nested_grid_receives_remaining_width_and_the_enclosing_console() {
        struct Probe;
        impl Renderable for Probe {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert!(console.safe_box());
                assert_eq!(options.markup, Some(false));
                assert_eq!(options.min_width, options.max_width);
                assert_eq!(options.height, None);
                vec![
                    Segment::styled("界", Style::new().bold()),
                    Segment::line(),
                    Segment::line(),
                    Segment::new(format!("w{}", options.max_width), None),
                    Segment::line(),
                ]
            }
        }
        let table = Table::grid()
            .padding(1, 0)
            .with_row_cells([TableEntry::from("x"), TableEntry::renderable(Probe)]);
        let console = Console::builder().safe_box(true).markup(false).build();
        for width in [8, 12] {
            let mut options = console.options();
            options.max_width = width;
            options.height = Some(20);
            let segments = Renderable::render(&table, &console, &options);
            let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
            let lines: Vec<_> = output.lines().collect();
            assert_eq!(lines.len(), 3);
            assert!(lines.iter().all(|line| cell_len(line) == width));
            assert_eq!(lines[0].trim_end(), "x 界");
            assert_eq!(lines[1].trim(), "");
            assert_eq!(lines[2].trim(), format!("w{}", width - 2));
            assert!(segments.iter().any(|s| {
                s.text == "界"
                    && s.style
                        .as_ref()
                        .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
            }));
        }
    }

    #[test]
    fn nested_tables_respect_fixed_and_capped_columns() {
        let inner = || Table::grid().with_row_cells(["A", "B"]);
        let table = Table::grid()
            .padding(1, 0)
            .with_column(Column::default().width(2))
            .with_column(Column::default().max_width(3))
            .with_column(Column::default())
            .with_row_cells([
                TableEntry::from("id"),
                TableEntry::renderable(inner()),
                TableEntry::renderable(inner()),
            ]);
        assert_eq!(table.calculate_widths(15), [2, 3, 8]);
        assert_eq!(table.render_plain(15), "id AB  AB      \n");
    }

    #[test]
    fn test_cell_from_string() {
        let cell: Cell = "Hello".into();
        assert_eq!(cell.content.plain(), "Hello");
    }

    #[test]
    fn test_row_end_section() {
        let row = Row::new(vec![Cell::new("X")]).end_section();
        assert!(row.end_section);
    }

    #[test]
    fn test_table_cell_style_applies_with_column_style() {
        let red = Style::new().color(Color::parse("red").unwrap());
        let bold = Style::new().bold();

        let mut table = Table::new().with_column(Column::new("Col").style(red.clone()));
        table.add_row(Row::new(vec![Cell::new("X").style(bold.clone())]));

        let segments = table.render(20);
        let cell_seg = segments
            .iter()
            .find(|seg| seg.text.contains('X'))
            .expect("expected cell content segment");

        let style = cell_seg.style.as_ref().expect("expected styled segment");
        assert!(style.attributes.contains(Attributes::BOLD));
        assert_eq!(style.color, red.color);
    }

    #[test]
    fn test_table_preserves_text_spans() {
        let mut text = Text::new("ab");
        text.stylize(0, 1, Style::new().italic());

        let mut table = Table::new().with_column(Column::new("Col"));
        table.add_row(Row::new(vec![Cell::new(text)]));

        let segments = table.render(20);
        let styled_seg = segments
            .iter()
            .find(|seg| seg.text.contains('a'))
            .expect("expected styled text segment");

        let style = styled_seg.style.as_ref().expect("expected styled segment");
        assert!(style.attributes.contains(Attributes::ITALIC));
    }

    #[test]
    fn test_table_leading_adds_blank_lines() {
        let mut table = Table::new().with_column(Column::new("X")).leading(2);

        table.add_row_cells(["A"]);
        table.add_row_cells(["B"]);

        let text = table.render_plain(20);
        let lines: Vec<&str> = text.lines().collect();

        // With leading=2, we expect:
        // 1. Top border
        // 2. Header row
        // 3. Header separator
        // 4. Row A
        // 5-6. Two blank lines (leading)
        // 7. Row B
        // 8. Bottom border
        assert!(
            lines.len() >= 8,
            "expected at least 8 lines with leading=2, got {}",
            lines.len()
        );

        // Check that there are blank content lines between A and B
        let line_with_a = lines.iter().position(|l| l.contains('A')).expect("row A");
        let line_with_b = lines.iter().position(|l| l.contains('B')).expect("row B");

        // There should be 2 blank lines between row A and row B
        assert_eq!(
            line_with_b - line_with_a - 1,
            2,
            "expected 2 blank lines between rows A and B"
        );
    }

    #[test]
    fn test_table_leading_with_show_lines() {
        let mut table = Table::new()
            .with_column(Column::new("X"))
            .leading(1)
            .show_lines(true);

        table.add_row_cells(["A"]);
        table.add_row_cells(["B"]);

        let text = table.render_plain(20);
        let lines: Vec<&str> = text.lines().collect();

        // With leading=1 and show_lines=true:
        // 1. Top border
        // 2. Header row
        // 3. Header separator
        // 4. Row A
        // 5. Blank line (leading)
        // 6. Row separator
        // 7. Row B
        // 8. Bottom border

        let line_with_a = lines.iter().position(|l| l.contains('A')).expect("row A");
        let line_with_b = lines.iter().position(|l| l.contains('B')).expect("row B");

        // There should be 2 lines between row A and row B (1 leading + 1 separator)
        assert_eq!(
            line_with_b - line_with_a - 1,
            2,
            "expected 1 leading line + 1 separator between rows"
        );
    }

    #[test]
    fn test_table_leading_zero_no_extra_lines() {
        let mut table = Table::new().with_column(Column::new("X")).leading(0);

        table.add_row_cells(["A"]);
        table.add_row_cells(["B"]);

        let text = table.render_plain(20);
        let lines: Vec<&str> = text.lines().collect();

        let line_with_a = lines.iter().position(|l| l.contains('A')).expect("row A");
        let line_with_b = lines.iter().position(|l| l.contains('B')).expect("row B");

        // With leading=0, rows should be adjacent
        assert_eq!(
            line_with_b - line_with_a - 1,
            0,
            "expected no blank lines between rows with leading=0"
        );
    }

    #[test]
    fn test_table_leading_preserves_border_structure() {
        let mut table = Table::new()
            .with_column(Column::new("Col").width(5))
            .leading(1)
            .ascii();

        table.add_row_cells(["A"]);
        table.add_row_cells(["B"]);

        let text = table.render_plain(20);
        let lines: Vec<&str> = text.lines().collect();

        // Find the blank leading line (between row A and row B)
        let row_a_idx = lines.iter().position(|l| l.contains('A')).expect("row A");
        let blank_line = lines[row_a_idx + 1];

        // Blank line should have proper border characters
        assert!(
            blank_line.starts_with('|') && blank_line.ends_with('|'),
            "blank leading line should have borders: {blank_line}"
        );
    }

    #[test]
    fn test_cell_from_markup() {
        // Basic markup should be parsed
        let cell = Cell::from_markup("[bold]Bold text[/]");
        assert_eq!(cell.content.plain(), "Bold text");

        // Check that styling is applied in spans
        let spans = cell.content.spans();
        assert!(!spans.is_empty(), "Expected at least one span");
        assert!(
            spans
                .iter()
                .any(|s| s.style.attributes.contains(Attributes::BOLD)),
            "Expected bold span"
        );
    }

    #[test]
    fn test_cell_from_markup_with_color() {
        let cell = Cell::from_markup("[red]Red[/] and [green]Green[/]");
        assert_eq!(cell.content.plain(), "Red and Green");
        // Should have at least 2 spans (one for red, one for green)
        let spans = cell.content.spans();
        assert!(spans.len() >= 2, "Expected at least 2 color spans");
    }

    #[test]
    fn test_cell_from_markup_nested() {
        let cell = Cell::from_markup("[bold italic]Styled[/]");
        let spans = cell.content.spans();
        assert!(!spans.is_empty(), "Expected at least one span");
        // The span should have both bold and italic
        let styled_span = &spans[0];
        assert!(styled_span.style.attributes.contains(Attributes::BOLD));
        assert!(styled_span.style.attributes.contains(Attributes::ITALIC));
    }

    #[test]
    fn test_cell_from_markup_renders_styled() {
        let mut table = Table::new().with_column(Column::new("Status"));
        table.add_row(Row::new(vec![Cell::from_markup("[bold green]PASS[/]")]));

        let segments = table.render(30);
        let pass_seg = segments
            .iter()
            .find(|seg| seg.text.contains("PASS"))
            .expect("expected PASS segment");

        let style = pass_seg.style.as_ref().expect("expected styled segment");
        assert!(style.attributes.contains(Attributes::BOLD));
        assert!(style.color.is_some());
    }

    #[test]
    fn test_cell_from_markup_plain_text() {
        // Plain text without markup should work too
        let cell = Cell::from_markup("Just plain text");
        assert_eq!(cell.content.plain(), "Just plain text");
    }

    #[test]
    fn test_cell_from_markup_empty() {
        let cell = Cell::from_markup("");
        assert_eq!(cell.content.plain(), "");
    }

    #[test]
    fn test_table_add_row_markup() {
        let mut table = Table::new()
            .with_column(Column::new("Name"))
            .with_column(Column::new("Status"));

        table.add_row_markup(["[bold]Alice[/]", "[green]PASS[/]"]);

        let segments = table.render(40);

        // Find Alice segment and verify it's bold
        let alice_seg = segments
            .iter()
            .find(|seg| seg.text.contains("Alice"))
            .expect("expected Alice segment");
        let style = alice_seg.style.as_ref().expect("expected styled segment");
        assert!(style.attributes.contains(Attributes::BOLD));

        // Find PASS segment and verify it has color
        let pass_seg = segments
            .iter()
            .find(|seg| seg.text.contains("PASS"))
            .expect("expected PASS segment");
        let style = pass_seg.style.as_ref().expect("expected styled segment");
        assert!(style.color.is_some());
    }

    #[test]
    fn test_table_with_row_markup() {
        let table = Table::new()
            .with_column(Column::new("Col"))
            .with_row_markup(["[italic]Styled[/]"]);

        let segments = table.render(20);
        let styled_seg = segments
            .iter()
            .find(|seg| seg.text.contains("Styled"))
            .expect("expected Styled segment");
        let style = styled_seg.style.as_ref().expect("expected styled segment");
        assert!(style.attributes.contains(Attributes::ITALIC));
    }

    // ========================================================================
    // REGRESSION TESTS: Cell::new() vs Cell::from_markup()
    // These tests document the EXPECTED difference between the two constructors.
    // Cell::new() does NOT parse markup; Cell::from_markup() DOES.
    // See: bd-2llx
    // ========================================================================

    #[test]
    fn test_cell_new_does_not_parse_markup() {
        // Cell::new() should NOT parse markup - this is by design.
        // The literal string including markup tags should appear in the content.
        let cell = Cell::new("[bold]text[/]");
        assert_eq!(
            cell.content.plain(),
            "[bold]text[/]",
            "Cell::new() should NOT strip markup tags"
        );

        // There should be no styled spans
        let spans = cell.content.spans();
        assert!(
            spans.is_empty(),
            "Cell::new() should NOT create styled spans from markup"
        );
    }

    #[test]
    fn test_cell_from_markup_does_parse_markup() {
        // Cell::from_markup() SHOULD parse markup - this is its purpose.
        // The markup tags should be removed and styles applied.
        let cell = Cell::from_markup("[bold]text[/]");
        assert_eq!(
            cell.content.plain(),
            "text",
            "Cell::from_markup() should strip markup tags"
        );

        // There should be a styled span with bold attribute
        let spans = cell.content.spans();
        assert!(
            !spans.is_empty(),
            "Cell::from_markup() SHOULD create styled spans"
        );
        assert!(
            spans
                .iter()
                .any(|s| s.style.attributes.contains(Attributes::BOLD)),
            "Cell::from_markup() should apply bold style"
        );
    }

    #[test]
    fn test_cell_new_vs_from_markup_same_input_different_output() {
        // Same input string, different constructors, different results.
        // This test documents the API difference clearly.
        let markup_str = "[red]Error:[/] [bold]something went wrong[/]";

        // Cell::new() keeps markup literal
        let plain_cell = Cell::new(markup_str);
        assert_eq!(
            plain_cell.content.plain(),
            markup_str,
            "Cell::new() preserves literal markup"
        );

        // Cell::from_markup() parses it
        let styled_cell = Cell::from_markup(markup_str);
        assert_eq!(
            styled_cell.content.plain(),
            "Error: something went wrong",
            "Cell::from_markup() removes markup tags"
        );

        // Verify styled spans exist for from_markup version
        assert!(
            styled_cell.content.spans().len() >= 2,
            "Cell::from_markup() should create multiple style spans"
        );
    }

    #[test]
    fn test_cell_new_vs_from_markup_table_render() {
        // Verify the difference persists through table rendering
        let mut table_plain = Table::new().with_column(Column::new("Status"));
        table_plain.add_row(Row::new(vec![Cell::new("[green]OK[/]")]));

        let mut table_styled = Table::new().with_column(Column::new("Status"));
        table_styled.add_row(Row::new(vec![Cell::from_markup("[green]OK[/]")]));

        let segments_plain = table_plain.render(40);
        let segments_styled = table_styled.render(40);

        // In plain table, the literal "[green]OK[/]" should appear in output
        let has_literal_markup = segments_plain
            .iter()
            .any(|seg| seg.text.contains("[green]"));
        assert!(
            has_literal_markup,
            "Cell::new() output should contain literal markup tags in rendered table"
        );

        // In styled table, "OK" should appear but NOT with literal markup tags
        let styled_ok = segments_styled
            .iter()
            .find(|seg| seg.text.contains("OK") && !seg.text.contains("[green]"));
        assert!(
            styled_ok.is_some(),
            "Cell::from_markup() output should have 'OK' without literal tags"
        );

        // The styled version should have color applied
        if let Some(seg) = styled_ok {
            assert!(
                seg.style.as_ref().is_some_and(|s| s.color.is_some()),
                "Cell::from_markup() should apply green color to 'OK'"
            );
        }
    }

    #[test]
    fn test_add_row_cells_uses_cell_new_not_from_markup() {
        // add_row_cells uses Into<Text> which does NOT parse markup.
        // Users who want markup should use add_row_markup instead.
        let mut table = Table::new().with_column(Column::new("Col"));
        table.add_row_cells(["[bold]test[/]"]);

        let segments = table.render(40);
        let has_literal = segments
            .iter()
            .any(|seg| seg.text.contains("[bold]test[/]"));
        assert!(
            has_literal,
            "add_row_cells() should NOT parse markup (uses Cell::new)"
        );
    }

    #[test]
    fn test_add_row_markup_uses_from_markup() {
        // add_row_markup explicitly parses markup via Cell::from_markup
        let mut table = Table::new().with_column(Column::new("Col"));
        table.add_row_markup(["[bold]test[/]"]);

        let segments = table.render(40);

        // Should NOT have literal markup tags
        let has_literal = segments
            .iter()
            .any(|seg| seg.text.contains("[bold]") || seg.text.contains("[/]"));
        assert!(
            !has_literal,
            "add_row_markup() SHOULD parse markup (uses Cell::from_markup)"
        );

        // Should have styled "test" segment
        let test_seg = segments.iter().find(|seg| seg.text.contains("test"));
        assert!(test_seg.is_some(), "Should contain 'test' segment");
        if let Some(seg) = test_seg {
            assert!(
                seg.style
                    .as_ref()
                    .is_some_and(|s| s.attributes.contains(Attributes::BOLD)),
                "add_row_markup() should apply bold style"
            );
        }
    }
}
