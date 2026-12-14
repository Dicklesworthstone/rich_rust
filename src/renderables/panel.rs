//! Panel - bordered box containing content.
//!
//! A Panel renders content inside a decorative border with optional
//! title and subtitle.

use crate::r#box::{ASCII, BoxChars, ROUNDED, SQUARE};
use crate::console::{Console, ConsoleOptions};
use crate::markup;
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::Renderable;
use crate::segment::{Segment, adjust_line_length, line_length, split_lines};
use crate::style::Style;
use crate::text::{JustifyMethod, OverflowMethod, Text};
use std::borrow::{Borrow, Cow};

use super::padding::PaddingDimensions;

#[derive(Debug, Clone)]
enum PanelContent<'a> {
    Lines(Vec<Vec<Segment<'a>>>),
    Plain(&'a str),
    Text(&'a Text),
}

/// A bordered panel containing content.
#[derive(Debug, Clone)]
pub struct Panel<'a> {
    /// Keep text available for layout at the enclosing viewport's width.
    content: PanelContent<'a>,
    /// Box drawing style.
    box_style: BoxChars,
    /// Use ASCII-safe characters.
    safe_box: Option<bool>,
    /// Expand to fill available width.
    expand: bool,
    /// Style for the panel background.
    style: Style,
    /// Style for the border.
    border_style: Style,
    /// Fixed width (None = auto).
    width: Option<usize>,
    /// Fixed height (None = auto).
    height: Option<usize>,
    /// Padding inside the border.
    padding: PaddingDimensions,
    /// Optional title.
    title: Option<Text>,
    /// Title alignment.
    title_align: JustifyMethod,
    /// Optional subtitle (bottom).
    subtitle: Option<Text>,
    /// Subtitle alignment.
    subtitle_align: JustifyMethod,
}

type ChildMeasure<R> = fn(&R, &Console, &ConsoleOptions) -> Measurement;

/// A panel that renders its child at the available interior width on every draw.
#[derive(Debug, Clone)]
pub struct RenderablePanel<'a, R> {
    frame: Panel<'a>,
    child: R,
    measure: Option<ChildMeasure<R>>,
}

impl Default for Panel<'_> {
    fn default() -> Self {
        Self {
            content: PanelContent::Lines(Vec::new()),
            box_style: ROUNDED,
            safe_box: None,
            expand: true,
            style: Style::new(),
            border_style: Style::new(),
            width: None,
            height: None,
            padding: PaddingDimensions::symmetric(0, 1),
            title: None,
            title_align: JustifyMethod::Center,
            subtitle: None,
            subtitle_align: JustifyMethod::Center,
        }
    }
}

impl<'a> Panel<'a> {
    /// Set the panel's content to a renderable, which may be owned or borrowed.
    /// The child receives the active console and the space inside the border and padding.
    ///
    /// ```
    /// use rich_rust::renderables::{Panel, Rule};
    ///
    /// let panel = Panel::default().title("Status").with_renderable(Rule::new());
    /// # let console = rich_rust::console::Console::new();
    /// # console.print_renderable(&panel);
    /// ```
    #[must_use]
    pub fn with_renderable<R: Renderable>(mut self, child: R) -> RenderablePanel<'a, R> {
        self.content = PanelContent::Lines(Vec::new());
        RenderablePanel {
            frame: self,
            child,
            measure: None,
        }
    }

    /// Set a child whose natural width is measured before rendering a fitting panel.
    ///
    /// Use this with expand(false) when a nested child normally expands to its
    /// available width. Measurement uses the active console without rendering
    /// the child speculatively.
    #[must_use]
    pub fn with_measurable<R: Renderable + RichMeasure>(
        mut self,
        child: R,
    ) -> RenderablePanel<'a, R> {
        self.content = PanelContent::Lines(Vec::new());
        RenderablePanel {
            frame: self,
            child,
            measure: Some(R::rich_measure),
        }
    }

    /// Create a panel with already laid-out content lines.
    ///
    /// Segments are cropped to the allocated interior, preserving their existing
    /// layout. Use [`Self::from_text`] or [`Self::from_rich_text`] for text that
    /// should wrap again when the panel is resized.
    #[must_use]
    pub fn new(content_lines: Vec<Vec<Segment<'a>>>) -> Self {
        Self {
            content: PanelContent::Lines(content_lines),
            ..Self::default()
        }
    }

    /// Create a panel from plain text content.
    ///
    /// This does **NOT** parse Rich markup. If you want markup styling,
    /// parse into a [`Text`] first with [`crate::markup::render_or_plain`]
    /// and use [`Panel::from_rich_text`].
    #[must_use]
    pub fn from_text(text: &'a str) -> Self {
        Self {
            content: PanelContent::Plain(text),
            ..Self::default()
        }
    }

    /// Create a panel from a pre-styled Text object.
    ///
    /// Use this when you already have a `Text` with spans (for example from
    /// [`crate::markup::render_or_plain`]).
    #[must_use]
    pub fn from_rich_text(text: &'a Text, width: usize) -> Self {
        Self {
            content: PanelContent::Text(text),
            width: Some(width),
            ..Self::default()
        }
    }

    /// Set the box style, copying its characters into the panel.
    ///
    /// Accepts an owned configuration or a reference, including a locally
    /// constructed [`BoxChars`]. Later changes to that configuration do not
    /// affect this panel, and the panel does not borrow it.
    #[must_use]
    pub fn box_style(mut self, style: impl Borrow<BoxChars>) -> Self {
        self.box_style = style.borrow().clone();
        self
    }

    /// Use rounded box style.
    #[must_use]
    pub fn rounded(mut self) -> Self {
        self.box_style = ROUNDED;
        self
    }

    /// Use square box style.
    #[must_use]
    pub fn square(mut self) -> Self {
        self.box_style = SQUARE;
        self
    }

    /// Use ASCII-safe box style.
    #[must_use]
    pub fn ascii(mut self) -> Self {
        self.box_style = ASCII;
        self.safe_box = Some(true);
        self
    }

    /// Force ASCII-safe rendering.
    #[must_use]
    pub fn safe_box(mut self, safe: bool) -> Self {
        self.safe_box = Some(safe);
        self
    }

    /// Set whether to expand to fill width.
    #[must_use]
    pub fn expand(mut self, expand: bool) -> Self {
        self.expand = expand;
        self
    }

    /// Set the background style.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set the border style.
    #[must_use]
    pub fn border_style(mut self, style: Style) -> Self {
        self.border_style = style;
        self
    }

    /// Set fixed width.
    #[must_use]
    pub fn width(mut self, width: usize) -> Self {
        self.width = Some(width);
        self
    }

    /// Set fixed height.
    #[must_use]
    pub fn height(mut self, height: usize) -> Self {
        self.height = Some(height);
        self
    }

    /// Set padding.
    #[must_use]
    pub fn padding(mut self, padding: impl Into<PaddingDimensions>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Set the title.
    ///
    /// Captions occupy one border row: controls become spaces and tabs use
    /// terminal-cell stops (a zero tab size selects eight). Styles and links
    /// are preserved when the caption is normalized or clipped.
    ///
    /// Passing a `&str` uses `Text::new()` and does **NOT** parse markup.
    /// For styled titles, pass a pre-styled `Text` (e.g. from
    /// [`crate::markup::render_or_plain`]).
    #[must_use]
    pub fn title(mut self, title: impl Into<Text>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Set title alignment.
    #[must_use]
    pub fn title_align(mut self, align: JustifyMethod) -> Self {
        self.title_align = align;
        self
    }

    /// Set the title from a markup string.
    ///
    /// This parses Rich markup tags like `[bold cyan]Title[/]` into styled text.
    ///
    /// # Example
    ///
    /// ```rust
    /// use rich_rust::renderables::Panel;
    ///
    /// let panel = Panel::from_text("Content")
    ///     .title_from_markup("[bold cyan]Styled Title[/]");
    /// ```
    #[must_use]
    pub fn title_from_markup(mut self, title: &str) -> Self {
        self.title = Some(markup::render_or_plain(title));
        self
    }

    /// Set the subtitle.
    ///
    /// Captions occupy one border row: controls become spaces and tabs use
    /// terminal-cell stops (a zero tab size selects eight). Styles and links
    /// are preserved when the caption is normalized or clipped.
    ///
    /// Passing a `&str` uses `Text::new()` and does **NOT** parse markup.
    /// For styled subtitles, pass a pre-styled `Text` (e.g. from
    /// [`crate::markup::render_or_plain`]).
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<Text>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Set subtitle alignment.
    #[must_use]
    pub fn subtitle_align(mut self, align: JustifyMethod) -> Self {
        self.subtitle_align = align;
        self
    }

    /// Set the subtitle from a markup string.
    ///
    /// This parses Rich markup tags like `[dim]Subtitle[/]` into styled text.
    ///
    /// # Example
    ///
    /// ```rust
    /// use rich_rust::renderables::Panel;
    ///
    /// let panel = Panel::from_text("Content")
    ///     .subtitle_from_markup("[dim italic]Footer text[/]");
    /// ```
    #[must_use]
    pub fn subtitle_from_markup(mut self, subtitle: &str) -> Self {
        self.subtitle = Some(markup::render_or_plain(subtitle));
        self
    }

    /// Get the effective box characters.
    fn effective_box(&self, default_safe: bool) -> &BoxChars {
        let safe = self.safe_box.unwrap_or(default_safe);
        if safe && !self.box_style.ascii {
            &ASCII
        } else {
            &self.box_style
        }
    }

    fn natural_width(&self, content_width: usize) -> usize {
        let content_width = content_width
            .saturating_add(self.padding.left)
            .saturating_add(self.padding.right)
            .saturating_add(2);
        // Border captions need their surrounding spaces and rule cells as
        // well as the two corners. Fitting a short body must not truncate a
        // longer title or subtitle when the parent has room for it.
        self.title
            .iter()
            .chain(&self.subtitle)
            .filter(|caption| !caption.is_empty())
            .map(|caption| caption_cell_width(caption).saturating_add(6))
            .fold(content_width, usize::max)
    }

    /// Render the panel to segments.
    #[must_use]
    pub fn render(&self, max_width: usize) -> Vec<Segment<'a>> {
        let console = Console::builder()
            .width(max_width)
            .height(usize::MAX)
            .build();
        self.render_content(&console, &console.options())
    }

    fn effective_height(&self, options: &ConsoleOptions) -> Option<usize> {
        match (self.height, options.height) {
            (Some(panel), Some(parent)) => Some(panel.min(parent).min(options.max_height)),
            (Some(height), None) => Some(height),
            (None, Some(height)) => Some(height.min(options.max_height)),
            (None, None) => None,
        }
    }

    fn content_width(&self, console: &Console) -> usize {
        match &self.content {
            PanelContent::Lines(lines) => lines
                .iter()
                .map(|line| line_length(line))
                .max()
                .unwrap_or(0),
            PanelContent::Plain(source) => Self::text_width(source, console.tab_size()),
            PanelContent::Text(text) => Self::text_width(text.plain(), text.tab_size),
        }
    }

    fn text_width(source: &str, tab_size: usize) -> usize {
        source
            .split('\n')
            .map(|line| {
                line.chars().fold(0_usize, |width, character| {
                    let cells = if character == '\t' && tab_size > 0 {
                        tab_size - width % tab_size
                    } else {
                        crate::cells::get_character_cell_size(character)
                    };
                    width.saturating_add(cells)
                })
            })
            .max()
            .unwrap_or(0)
    }

    fn render_content(&self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let height = self.effective_height(options);
        let height_limit = options.render_height();
        if options.max_width == 0 || height == Some(0) || height_limit == 0 {
            return Vec::new();
        }
        let mut plain;
        let text = match &self.content {
            PanelContent::Lines(lines) => {
                return self.render_lines(
                    options.max_width,
                    None,
                    height,
                    height_limit,
                    console,
                    lines.clone(),
                );
            }
            PanelContent::Plain(source) => {
                // An empty plain panel has historically contained no body row.
                // Explicit blank lines and pre-styled Text retain their rows.
                if source.is_empty() {
                    return self.render_lines(
                        options.max_width,
                        None,
                        height,
                        height_limit,
                        console,
                        Vec::new(),
                    );
                }
                // str::lines previously normalized CRLF; keep that behavior
                // while retaining explicit trailing blank rows for Text layout.
                plain = Text::new(source.replace("\r\n", "\n"));
                plain.tab_size = console.tab_size();
                &plain
            }
            PanelContent::Text(text) => text,
        };
        let width = self
            .width
            .unwrap_or_else(|| {
                if self.expand {
                    options.max_width
                } else {
                    self.natural_width(Self::text_width(text.plain(), text.tab_size))
                }
            })
            .min(options.max_width);
        let inner_width = width.saturating_sub(2);
        // Preserve padding where possible, but reserve enough room for a source
        // glyph before wrapping. A narrow frame must not turn all its text into
        // padding, especially when the source contains double-width characters.
        let minimum_text_width = text
            .plain()
            .chars()
            .map(crate::cells::get_character_cell_size)
            .max()
            .unwrap_or(0)
            .max(1)
            .min(inner_width);
        let padding_budget = inner_width.saturating_sub(minimum_text_width);
        let mut frame = self.clone();
        frame.padding.left = frame.padding.left.min(padding_budget);
        frame.padding.right = frame.padding.right.min(padding_budget - frame.padding.left);
        let content_width = inner_width - frame.padding.left - frame.padding.right;
        let mut child_options = options.update_width(content_width);
        child_options.min_width = 0;
        // render_lines allocates the complete frame's height, prioritizing its
        // content over optional vertical padding as on the preformatted path.
        child_options.height = height.map(|height| height.saturating_sub(2));
        child_options.max_height = child_options.height.unwrap_or(usize::MAX);
        // A visible prefix does not reserve the bottom border or padding. In
        // an explicitly sized frame, optional vertical padding depends on the
        // natural content height, so retain that geometry before clipping.
        child_options.height_limit = if height.is_none() || frame.padding.vertical() == 0 {
            options
                .render_height_limit()
                .map(|limit| limit.saturating_sub(1).saturating_sub(frame.padding.top))
        } else {
            None
        };
        let lines = if content_width == 0 || child_options.render_height() == 0 || height_limit == 1
        {
            Vec::new()
        } else {
            // Text rendering inserts only internal newlines. Its final empty
            // row, including an empty input or a trailing newline, is content.
            split_lines(Renderable::render(text, console, &child_options).into_iter())
                .into_iter()
                .map(|line| line.into_iter().map(Segment::into_owned).collect())
                .collect()
        };
        frame.render_lines(
            options.max_width,
            Some(width),
            height,
            height_limit,
            console,
            lines,
        )
    }

    fn render_lines<'s>(
        &self,
        max_width: usize,
        measured_width: Option<usize>,
        height: Option<usize>,
        height_limit: usize,
        console: &Console,
        mut content_lines: Vec<Vec<Segment<'s>>>,
    ) -> Vec<Segment<'s>> {
        let box_chars = self.effective_box(console.safe_box());
        let max_content_width = content_lines
            .iter()
            .map(|line| line_length(line))
            .max()
            .unwrap_or(0);

        // A measured child may reserve width without emitting padding. Keep
        // that allocation when drawing the frame, including an empty child.
        let requested_width = self.width.or(measured_width);
        let panel_width = if self.expand {
            requested_width.unwrap_or(max_width).min(max_width)
        } else {
            let min_width = self.natural_width(max_content_width);
            requested_width.unwrap_or(min_width).min(max_width)
        };

        let height_limit = height_limit.min(height.unwrap_or(usize::MAX));
        if panel_width == 0 || height_limit == 0 {
            return Vec::new();
        }

        // Inner width (inside borders)
        let inner_width = panel_width.saturating_sub(2);

        if height == Some(1) {
            let mut top = if panel_width == 1 {
                vec![Segment::new(
                    box_chars.top[0].to_string(),
                    Some(self.border_style.clone()),
                )]
            } else {
                self.render_top_border(box_chars, inner_width, console)
            };
            top.push(Segment::line());
            return top;
        }

        let mut pad_left = self.padding.left.min(inner_width);
        let mut pad_right = self.padding.right.min(inner_width - pad_left);
        if max_content_width <= inner_width {
            let available_for_padding = inner_width.saturating_sub(max_content_width);
            if pad_left + pad_right > available_for_padding {
                let mut remaining = available_for_padding;
                pad_left = pad_left.min(remaining);
                remaining = remaining.saturating_sub(pad_left);
                pad_right = pad_right.min(remaining);
            }
        }

        // Content width (inside borders and padding)
        let content_width = inner_width.saturating_sub(pad_left + pad_right);

        let mut pad_top = self.padding.top;
        let mut pad_bottom = self.padding.bottom;
        let mut content_height = content_lines.len();
        if let Some(height) = height {
            let max_inner_lines = height.saturating_sub(2);
            if content_lines.len() > max_inner_lines {
                content_lines.truncate(max_inner_lines);
                content_height = max_inner_lines;
                pad_top = 0;
                pad_bottom = 0;
            } else {
                let remaining_after_content = max_inner_lines - content_lines.len();
                if pad_top.saturating_add(pad_bottom) > remaining_after_content {
                    let mut remaining = remaining_after_content;
                    pad_top = pad_top.min(remaining);
                    remaining = remaining.saturating_sub(pad_top);
                    pad_bottom = pad_bottom.min(remaining);
                }

                let max_content_lines = max_inner_lines.saturating_sub(pad_top + pad_bottom);
                content_height = max_content_lines;
            }
        }

        if panel_width == 1 {
            let body_rows = content_height
                .saturating_add(pad_top)
                .saturating_add(pad_bottom);
            let edges = std::iter::once(box_chars.top[0])
                .chain(std::iter::repeat_n(box_chars.head[0], body_rows))
                .chain(std::iter::once(box_chars.bottom[0]));
            return edges
                .take(height_limit)
                .flat_map(|edge| {
                    [
                        Segment::new(edge.to_string(), Some(self.border_style.clone())),
                        Segment::line(),
                    ]
                })
                .collect();
        }

        let mut segments = Vec::new();

        // Top border with optional title
        segments.extend(self.render_top_border(box_chars, inner_width, console));
        segments.push(Segment::line());
        let mut remaining = height_limit - 1;

        // Top padding
        let visible_top = pad_top.min(remaining);
        for _ in 0..visible_top {
            segments.push(Segment::new(
                box_chars.head[0].to_string(),
                Some(self.border_style.clone()),
            ));
            segments.push(Segment::new(
                " ".repeat(inner_width),
                Some(self.style.clone()),
            ));
            segments.push(Segment::new(
                box_chars.head[3].to_string(),
                Some(self.border_style.clone()),
            ));
            segments.push(Segment::line());
        }
        remaining -= visible_top;

        // Content lines
        let left_pad = " ".repeat(pad_left);
        let right_pad = " ".repeat(pad_right);

        let visible_content = content_height.min(remaining);
        for line in content_lines
            .into_iter()
            .chain(std::iter::repeat_with(Vec::new))
            .take(visible_content)
        {
            // Left border
            segments.push(Segment::new(
                box_chars.head[0].to_string(),
                Some(self.border_style.clone()),
            ));

            // Left padding
            if pad_left > 0 {
                segments.push(Segment::new(left_pad.clone(), Some(self.style.clone())));
            }

            // Content (truncate/pad to content width)
            let mut content_segments: Vec<_> = line
                .into_iter()
                .map(|mut seg| {
                    if !seg.is_control() {
                        seg.style = Some(match seg.style.take() {
                            Some(existing) => self.style.combine(&existing),
                            None => self.style.clone(),
                        });
                    }
                    seg
                })
                .collect();

            content_segments = adjust_line_length(
                content_segments,
                content_width,
                Some(self.style.clone()),
                true,
            );

            segments.extend(content_segments);

            // Right padding
            if pad_right > 0 {
                segments.push(Segment::new(right_pad.clone(), Some(self.style.clone())));
            }

            // Right border
            segments.push(Segment::new(
                box_chars.head[3].to_string(),
                Some(self.border_style.clone()),
            ));
            segments.push(Segment::line());
        }
        remaining -= visible_content;

        // Bottom padding
        let visible_bottom = pad_bottom.min(remaining);
        for _ in 0..visible_bottom {
            segments.push(Segment::new(
                box_chars.head[0].to_string(),
                Some(self.border_style.clone()),
            ));
            segments.push(Segment::new(
                " ".repeat(inner_width),
                Some(self.style.clone()),
            ));
            segments.push(Segment::new(
                box_chars.head[3].to_string(),
                Some(self.border_style.clone()),
            ));
            segments.push(Segment::line());
        }
        remaining -= visible_bottom;

        // Bottom border with optional subtitle
        if remaining > 0 {
            segments.extend(self.render_bottom_border(box_chars, inner_width, console));
            segments.push(Segment::line());
        }

        segments
    }

    /// Render the top border with optional title.
    fn render_top_border(
        &self,
        box_chars: &BoxChars,
        inner_width: usize,
        console: &Console,
    ) -> Vec<Segment<'static>> {
        let border_style = Some(self.border_style.clone());
        if let Some(title) = &self.title {
            let mut segments = Vec::new();
            let max_text_width = if inner_width >= 4 {
                inner_width.saturating_sub(4)
            } else {
                inner_width.saturating_sub(2)
            };
            let title_text = prepare_caption(
                title,
                if inner_width >= 2 {
                    max_text_width
                } else {
                    inner_width
                },
            );

            let title_width = title_text.cell_len();
            if inner_width < 2 {
                segments.push(Segment::new(
                    box_chars.top[0].to_string(),
                    border_style.clone(),
                ));
                segments.extend(
                    title_text
                        .render_with_console(console, "")
                        .into_iter()
                        .map(super::super::segment::Segment::into_owned),
                );
                let remaining = inner_width.saturating_sub(title_width);
                if remaining > 0 {
                    segments.push(Segment::new(
                        box_chars.top[1].to_string().repeat(remaining),
                        border_style.clone(),
                    ));
                }
                segments.push(Segment::new(
                    box_chars.top[3].to_string(),
                    border_style.clone(),
                ));
                return segments;
            }

            let title_total_width = title_width.saturating_add(2);
            let available = inner_width.saturating_sub(title_total_width);
            let (left_rule, right_rule) = if available == 0 {
                (0, 0)
            } else {
                match self.title_align {
                    JustifyMethod::Left | JustifyMethod::Default => {
                        (1, available.saturating_sub(1))
                    }
                    JustifyMethod::Right => (available.saturating_sub(1), 1),
                    JustifyMethod::Center | JustifyMethod::Full => {
                        let left = available / 2;
                        (left, available - left)
                    }
                }
            };

            let left_border = if left_rule > 0 {
                format!("{}{}", box_chars.top[0], box_chars.top[1])
            } else {
                box_chars.top[0].to_string()
            };
            segments.push(Segment::new(left_border, border_style.clone()));
            if left_rule > 1 {
                segments.push(Segment::new(
                    box_chars.top[1].to_string().repeat(left_rule - 1),
                    border_style.clone(),
                ));
            }

            // Keep title padding colored like the border to match Rich's ANSI output.
            segments.push(Segment::new(" ", border_style.clone()));
            segments.extend(
                title_text
                    .render_with_console(console, "")
                    .into_iter()
                    .map(super::super::segment::Segment::into_owned),
            );
            segments.push(Segment::new(" ", border_style.clone()));

            if right_rule > 1 {
                segments.push(Segment::new(
                    box_chars.top[1].to_string().repeat(right_rule - 1),
                    border_style.clone(),
                ));
            }
            let right_border = if right_rule > 0 {
                format!("{}{}", box_chars.top[1], box_chars.top[3])
            } else {
                box_chars.top[3].to_string()
            };
            segments.push(Segment::new(right_border, border_style));
            return segments;
        }

        vec![Segment::new(
            format!(
                "{}{}{}",
                box_chars.top[0],
                box_chars.top[1].to_string().repeat(inner_width),
                box_chars.top[3]
            ),
            border_style,
        )]
    }

    /// Render the bottom border with optional subtitle.
    fn render_bottom_border(
        &self,
        box_chars: &BoxChars,
        inner_width: usize,
        console: &Console,
    ) -> Vec<Segment<'static>> {
        let mut segments = Vec::new();

        if let Some(subtitle) = &self.subtitle {
            // Left corner
            segments.push(Segment::new(
                box_chars.bottom[0].to_string(),
                Some(self.border_style.clone()),
            ));
            let max_text_width = if inner_width >= 4 {
                inner_width.saturating_sub(4)
            } else {
                inner_width.saturating_sub(2)
            };
            let subtitle_text = prepare_caption(
                subtitle,
                if inner_width >= 2 {
                    max_text_width
                } else {
                    inner_width
                },
            );

            let subtitle_width = subtitle_text.cell_len();
            if inner_width < 2 {
                segments.extend(
                    subtitle_text
                        .render_with_console(console, "")
                        .into_iter()
                        .map(super::super::segment::Segment::into_owned),
                );
                let remaining = inner_width.saturating_sub(subtitle_width);
                if remaining > 0 {
                    segments.push(Segment::new(
                        box_chars.bottom[1].to_string().repeat(remaining),
                        Some(self.border_style.clone()),
                    ));
                }
            } else {
                let subtitle_total_width = subtitle_width.saturating_add(2);
                let available = inner_width.saturating_sub(subtitle_total_width);
                let (left_rule, right_rule) = if available == 0 {
                    (0, 0)
                } else {
                    match self.subtitle_align {
                        JustifyMethod::Left | JustifyMethod::Default => {
                            (1, available.saturating_sub(1))
                        }
                        JustifyMethod::Right => (available.saturating_sub(1), 1),
                        JustifyMethod::Center | JustifyMethod::Full => {
                            let left = available / 2;
                            (left, available - left)
                        }
                    }
                };

                if left_rule > 0 {
                    segments.push(Segment::new(
                        box_chars.bottom[1].to_string().repeat(left_rule),
                        Some(self.border_style.clone()),
                    ));
                }

                segments.push(Segment::new(" ", Some(subtitle_text.style().clone())));
                segments.extend(
                    subtitle_text
                        .render_with_console(console, "")
                        .into_iter()
                        .map(super::super::segment::Segment::into_owned),
                );
                segments.push(Segment::new(" ", Some(subtitle_text.style().clone())));

                if right_rule > 0 {
                    segments.push(Segment::new(
                        box_chars.bottom[1].to_string().repeat(right_rule),
                        Some(self.border_style.clone()),
                    ));
                }
            }
        } else {
            // No subtitle: render as one border segment to preserve ANSI continuity.
            return vec![Segment::new(
                format!(
                    "{}{}{}",
                    box_chars.bottom[0],
                    box_chars.bottom[1].to_string().repeat(inner_width),
                    box_chars.bottom[3]
                ),
                Some(self.border_style.clone()),
            )];
        }

        // Right corner (subtitle case)
        segments.push(Segment::new(
            box_chars.bottom[3].to_string(),
            Some(self.border_style.clone()),
        ));

        segments
    }

    /// Render to plain text.
    #[must_use]
    pub fn render_plain(&self, max_width: usize) -> String {
        self.render(max_width)
            .into_iter()
            .map(|seg| seg.text.into_owned())
            .collect()
    }
}

impl Renderable for Panel<'_> {
    fn render<'b>(&'b self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'b>> {
        self.render_content(console, options)
    }
}

impl RichMeasure for Panel<'_> {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        let width = self
            .width
            .unwrap_or_else(|| self.natural_width(self.content_width(console)));
        Measurement::exact(width.min(options.max_width))
    }
}

impl<R: RichMeasure> RichMeasure for RenderablePanel<'_, R> {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        if let Some(width) = self.frame.width {
            return Measurement::exact(width.min(options.max_width));
        }
        if options.max_width == 0 {
            return Measurement::zero();
        }
        let overhead = self
            .frame
            .padding
            .left
            .saturating_add(self.frame.padding.right)
            .saturating_add(2);
        let mut child_options = options.update_width(options.max_width.saturating_sub(overhead));
        child_options.min_width = 0;
        let child = Measurement::get(console, &child_options, Some(&self.child));
        Measurement::exact(
            self.frame
                .natural_width(child.maximum)
                .min(options.max_width),
        )
    }
}

impl<R: Renderable> Renderable for RenderablePanel<'_, R> {
    fn render<'b>(&'b self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'b>> {
        let frame = &self.frame;
        let height = frame.effective_height(options);
        let height_limit = options.render_height();
        if options.max_width == 0 || height == Some(0) || height_limit == 0 {
            return Vec::new();
        }
        let mut width = frame
            .width
            .unwrap_or(options.max_width)
            .min(options.max_width);
        let mut measured_width = None;
        if width > 0
            && !frame.expand
            && frame.width.is_none()
            && let Some(measure) = self.measure
        {
            let overhead = frame
                .padding
                .left
                .saturating_add(frame.padding.right)
                .saturating_add(2);
            let mut measure_options = options.update_width(width.saturating_sub(overhead));
            measure_options.min_width = 0;
            let child_width = if measure_options.max_width == 0 {
                0
            } else {
                measure(&self.child, console, &measure_options)
                    .normalize()
                    .with_maximum(measure_options.max_width)
                    .maximum
            };
            width = frame.natural_width(child_width).min(width);
            measured_width = Some(width);
        }
        let inner_width = width.saturating_sub(2);
        let child_width = inner_width
            .saturating_sub(frame.padding.left)
            .saturating_sub(frame.padding.right)
            .max(inner_width.min(1));
        let interior_height = |h: usize| {
            h.saturating_sub(2)
                .saturating_sub(frame.padding.top)
                .saturating_sub(frame.padding.bottom)
        };
        let mut child_options = options.update_width(child_width);
        child_options.min_width = child_options.min_width.min(child_width);
        child_options.height = height.map(interior_height);
        child_options.max_height =
            height.map_or_else(|| interior_height(options.max_height), interior_height);
        // Fitting an unmeasured child needs its widest natural row, including
        // rows below the visible prefix. Other frames can bound child output
        // without changing their width or manufacturing a bottom border.
        let known_width = frame.expand || frame.width.is_some() || measured_width.is_some();
        child_options.height_limit =
            if known_width && (height.is_none() || frame.padding.vertical() == 0) {
                options
                    .render_height_limit()
                    .map(|limit| limit.saturating_sub(1).saturating_sub(frame.padding.top))
            } else {
                None
            };
        if let Some(limit) = child_options.height_limit {
            let limit = limit.min(child_options.height.unwrap_or(usize::MAX));
            child_options.height_limit = Some(limit);
        }

        if child_width == 0
            || child_options.render_height() == 0
            || (height_limit == 1 && known_width)
        {
            return frame.render_lines(
                options.max_width,
                measured_width,
                height,
                height_limit,
                console,
                Vec::new(),
            );
        }
        let child_segments = self.child.render(console, &child_options);
        let mut lines = split_lines(child_segments.into_iter());
        // A final newline terminates a row. Earlier empty rows are real child content.
        if lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        frame.render_lines(
            options.max_width,
            measured_width,
            height,
            height_limit,
            console,
            lines,
        )
    }
}

/// Measure normalized captions without allocating expanded tab stops.
fn caption_cell_width(text: &Text) -> usize {
    let tab_size = if text.tab_size == 0 { 8 } else { text.tab_size };
    text.plain().chars().fold(0usize, |column, character| {
        column.saturating_add(if character == '\t' {
            tab_size - column % tab_size
        } else if character.is_control() {
            1
        } else {
            crate::cells::get_character_cell_size(character)
        })
    })
}

/// Lay out one border row, retaining only the visible prefix and lookahead.
fn prepare_caption(text: &Text, max_width: usize) -> Text {
    let mut normalized = if text
        .plain()
        .chars()
        .any(|character| character.is_control() && character != '\t')
    {
        let mut normalized = text.blank_copy();
        normalized.append(
            &text
                .plain()
                .chars()
                .map(|character| {
                    if character.is_control() && character != '\t' {
                        ' '
                    } else {
                        character
                    }
                })
                .collect::<String>(),
        );
        // Replacement is one character for one character, so span offsets
        // remain valid until the shared Text path expands styled tabs.
        for span in text.spans() {
            normalized.add_span(span.clone());
        }
        Cow::Owned(normalized)
    } else {
        Cow::Borrowed(text)
    };
    if normalized.tab_size == 0 {
        normalized.to_mut().tab_size = 8;
    }
    let mut visible = normalized
        .wrap_visible_with_remainder(
            max_width,
            1,
            JustifyMethod::Left,
            OverflowMethod::Crop,
            true,
            text.style(),
        )
        .0
        .into_iter()
        .next()
        .unwrap_or_else(|| normalized.blank_copy());
    // The shared bounded path retains one overflow character. Keep the
    // established ellipsis behavior without expanding a potentially huge tab.
    visible.truncate(max_width, OverflowMethod::Ellipsis, false);
    visible
}

/// Create a panel with content that fits (doesn't expand).
#[must_use]
pub fn fit_panel(text: &str) -> Panel<'_> {
    Panel::from_text(text).expand(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::segment::split_lines;
    use crate::style::Attributes;

    fn styled_rows(segments: Vec<Segment<'_>>) -> Vec<Vec<(char, Option<Style>)>> {
        let mut lines = split_lines(segments.into_iter());
        if lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        lines
            .into_iter()
            .map(|line| {
                line.into_iter()
                    .flat_map(|segment| {
                        segment
                            .text
                            .chars()
                            .map(|character| (character, segment.style.clone()))
                            .collect::<Vec<_>>()
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn bounded_panel_prefix_preserves_frame_geometry_and_source_styles() {
        let console = Console::builder()
            .width(18)
            .height(5)
            .safe_box(true)
            .build();
        let mut text = Text::styled(
            "a\t界\nwidest hidden row\n\nlast",
            Style::new().bold().link("https://example.com/panel"),
        );
        text.tab_size = 4;
        for width in [1, 8, 18] {
            for fixed_height in [None, Some(4), Some(9)] {
                let mut panel = Panel::from_rich_text(&text, width)
                    .padding((2, 1))
                    .title("T")
                    .subtitle("S");
                if let Some(height) = fixed_height {
                    panel = panel.height(height);
                }
                let child = panel.clone().with_renderable(&text);
                let fitting_frame = Panel {
                    width: None,
                    expand: false,
                    ..panel.clone()
                };
                let fitting = fitting_frame.clone().with_renderable(&text);
                let measured = fitting_frame.with_measurable(&text);
                let options = console.options().update_width(width);
                for renderable in [&panel as &dyn Renderable, &child, &fitting, &measured] {
                    let full = styled_rows(renderable.render(&console, &options));
                    for limit in 0..=5 {
                        let limited = styled_rows(
                            renderable.render(&console, &options.update_height_limit(limit)),
                        );
                        assert_eq!(
                            limited,
                            full.iter().take(limit).cloned().collect::<Vec<_>>(),
                            "width={width}, height={fixed_height:?}, limit={limit}"
                        );
                    }
                }
            }
        }

        // The final available row remains content when the physical viewport
        // is also the prefix limit; the lower border is still below it.
        let panel = Panel::from_text("a\nb\nc\nd\ne").padding(0);
        let options = console.options();
        let full = styled_rows(Renderable::render(&panel, &console, &options));
        assert_eq!(
            styled_rows(Renderable::render(
                &panel,
                &console,
                &options.update_height_limit(5)
            )),
            full.into_iter().take(5).collect::<Vec<_>>()
        );
        for source in ["a\n\nhidden", "\n\nhidden"] {
            let child = Panel::default()
                .padding(0)
                .with_renderable(Text::new(source));
            let full = styled_rows(child.render(&console, &options));
            for limit in 1..=4 {
                assert_eq!(
                    styled_rows(child.render(&console, &options.update_height_limit(limit))),
                    full.iter().take(limit).cloned().collect::<Vec<_>>(),
                    "blank boundary: source={source:?}, limit={limit}"
                );
            }
        }
    }

    #[test]
    fn bounded_panel_skips_hidden_children_and_does_not_allocate_hidden_canvas_rows() {
        struct NeverRender;
        impl Renderable for NeverRender {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("the child is below the visible prefix");
            }
        }
        impl RichMeasure for NeverRender {
            fn rich_measure(&self, _: &Console, _: &ConsoleOptions) -> Measurement {
                panic!("an empty viewport does not measure children");
            }
        }
        let console = Console::builder().width(5).safe_box(true).build();
        let options = console.options();
        let fitting = Panel::default().expand(false).with_measurable(NeverRender);
        assert_eq!(
            fitting.render(&console, &options.update_height_limit(0)),
            []
        );
        let padded = Panel::default()
            .padding(PaddingDimensions::new(usize::MAX, 0, usize::MAX, 0))
            .with_renderable(NeverRender);
        let plain: String = padded
            .render(&console, &options.update_height_limit(3))
            .into_iter()
            .map(|segment| segment.text.into_owned())
            .collect();
        assert_eq!(plain, "+---+\n|   |\n|   |\n");

        let tall = Panel::from_text("x").padding(0).height(usize::MAX);
        let plain: String = Renderable::render(&tall, &console, &options.update_height_limit(3))
            .into_iter()
            .map(|segment| segment.text.into_owned())
            .collect();
        assert_eq!(plain, "+---+\n|x  |\n|   |\n");
    }

    #[test]
    fn bounded_panel_keeps_nested_dashboard_regions_at_their_original_sizes() {
        use crate::renderables::{Layout, Screen};

        let console = Console::builder()
            .width(12)
            .height(10)
            .safe_box(true)
            .build();
        let mut layout = Layout::new();
        layout.split_column(vec![
            Layout::from_renderable(Text::new("upper\nsecond\nthird")).ratio(2),
            Layout::from_renderable(Text::new("lower")),
        ]);
        let panel = Panel::default()
            .padding((1, 0))
            .with_renderable(layout.clone());
        let screen = Panel::default()
            .padding((1, 0))
            .height(9)
            .with_renderable(Screen::new(layout));
        let options = console.options();
        for renderable in [&panel as &dyn Renderable, &screen] {
            let full = styled_rows(renderable.render(&console, &options));
            for limit in 0..=10 {
                assert_eq!(
                    styled_rows(renderable.render(&console, &options.update_height_limit(limit))),
                    full.iter().take(limit).cloned().collect::<Vec<_>>(),
                    "limit={limit}"
                );
            }
        }
    }

    #[test]
    fn test_panel_from_text() {
        let panel = Panel::from_text("Hello\nWorld");
        assert!(matches!(panel.content, PanelContent::Plain("Hello\nWorld")));
    }

    #[test]
    fn panel_measurement_includes_content_captions_and_explicit_bounds() {
        let console = Console::builder().width(80).build();
        let options = console.options();
        let panel = Panel::from_text("界界\nhi").expand(false);
        assert_eq!(console.measure(&panel, None), Measurement::exact(8));

        let titled = panel.title("Long title").subtitle("Status");
        assert_eq!(console.measure(&titled, None), Measurement::exact(16));
        let output = titled.render_plain(80);
        assert!(output.contains("Long title"));
        assert!(output.contains("Status"));
        assert!(
            output
                .lines()
                .all(|line| crate::cells::cell_len(line) == 16)
        );

        for width in 0..8 {
            assert_eq!(
                Measurement::get(&console, &options.update_width(width), Some(&titled)),
                Measurement::exact(width)
            );
        }
        assert_eq!(
            console.measure(&titled.clone().width(7), None),
            Measurement::exact(7)
        );
        let excessive_padding = Panel::from_text("x").padding((0, usize::MAX));
        assert_eq!(
            console.measure(&excessive_padding, None),
            Measurement::exact(80)
        );
    }

    #[test]
    fn nested_panel_measurement_never_renders_children() {
        use std::sync::Mutex;

        struct Probe(Mutex<Vec<usize>>);
        impl Renderable for Probe {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("measurement must not render a child");
            }
        }
        impl RichMeasure for Probe {
            fn rich_measure(&self, _: &Console, options: &ConsoleOptions) -> Measurement {
                assert_eq!(options.markup, Some(false));
                self.0.lock().unwrap().push(options.max_width);
                Measurement::new(2, 6)
            }
        }

        let probe = Probe(Mutex::new(Vec::new()));
        let panel = Panel::default().padding((0, 2)).with_renderable(&probe);
        let console = Console::builder().width(20).markup(false).build();
        assert_eq!(console.measure(&panel, None), Measurement::exact(12));
        assert_eq!(*probe.0.lock().unwrap(), vec![14]);
        assert_eq!(
            console.measure(&panel, Some(console.options().update_width(8))),
            Measurement::exact(8)
        );
        assert_eq!(*probe.0.lock().unwrap(), vec![14, 2]);

        let fixed = Panel::default().width(9).with_renderable(&probe);
        assert_eq!(console.measure(&fixed, None), Measurement::exact(9));
        assert_eq!(*probe.0.lock().unwrap(), vec![14, 2]);
    }

    #[test]
    fn measurable_panels_pack_and_reflow_with_styled_nested_text() {
        use crate::renderables::Columns;

        let console = Console::builder().width(80).markup(false).build();
        let left = Panel::default()
            .ascii()
            .with_renderable(Text::styled("red", Style::new().bold()));
        let right = Panel::default().ascii().with_renderable("blue");
        let columns = Columns::default()
            .push_measurable(&left)
            .push_measurable(&right)
            .gutter(1)
            .expand(false);

        for (width, expected_rows) in [(16, 3), (9, 6), (16, 3)] {
            let segments =
                Renderable::render(&columns, &console, &console.options().update_width(width));
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain.lines().count(), expected_rows);
            assert!(
                plain
                    .lines()
                    .all(|line| crate::cells::cell_len(line) <= width)
            );
            assert!(plain.contains("red"));
            assert!(plain.contains("blue"));
            assert!(segments.iter().any(|segment| {
                segment.text.contains("red")
                    && segment
                        .style
                        .as_ref()
                        .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
            }));
        }
    }

    #[test]
    fn fitting_measured_panel_limits_an_expanding_child_before_rendering() {
        let console = Console::builder().width(80).build();
        let panel = Panel::default()
            .expand(false)
            .with_measurable(Panel::from_text("x"));
        assert_eq!(console.measure(&panel, None), Measurement::exact(9));

        for width in [80, 7, 80] {
            let options = console.options().update_width(width);
            let segments = Renderable::render(&panel, &console, &options);
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert!(
                plain
                    .lines()
                    .all(|line| crate::cells::cell_len(line) == width.min(9))
            );
            assert!(plain.contains('x'));
        }
    }

    #[test]
    fn fitting_measured_panel_preserves_width_for_short_or_empty_output() {
        struct Reserved(&'static str);
        impl Renderable for Reserved {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                if self.0.is_empty() {
                    Vec::new()
                } else {
                    vec![Segment::new(self.0, None)]
                }
            }
        }
        impl RichMeasure for Reserved {
            fn rich_measure(&self, _: &Console, _: &ConsoleOptions) -> Measurement {
                Measurement::exact(8)
            }
        }

        let console = Console::builder().width(20).build();
        for (content, expected, bounded_expected) in [
            (
                "x",
                "╭──────────╮\n│ x        │\n╰──────────╯\n",
                "╭─────╮\n│ x   │\n╰─────╯\n",
            ),
            ("", "╭──────────╮\n╰──────────╯\n", "╭─────╮\n╰─────╯\n"),
        ] {
            let panel = Panel::default()
                .expand(false)
                .with_measurable(Reserved(content));
            assert_eq!(console.measure(&panel, None), Measurement::exact(12));
            let output: String = panel
                .render(&console, &console.options())
                .into_iter()
                .map(|segment| segment.text.into_owned())
                .collect();
            assert_eq!(output, expected);

            let bounded: String = panel
                .render(&console, &console.options().update_width(7))
                .into_iter()
                .map(|segment| segment.text.into_owned())
                .collect();
            assert_eq!(bounded, bounded_expected);
        }
    }

    #[test]
    fn test_panel_render() {
        let panel = Panel::from_text("Hello").width(20);
        let segments = panel.render(80);
        assert_ne!(segments.len(), 0);

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Hello"));
        // Should have rounded corners by default
        assert!(text.contains('\u{256D}')); // ╭
    }

    #[test]
    fn test_panel_with_title() {
        let panel = Panel::from_text("Content").title("Title").width(30);
        let text = panel.render_plain(80);
        assert!(text.contains("Title"));
        assert!(text.contains("Content"));
    }

    #[test]
    fn test_panel_ascii() {
        let panel = Panel::from_text("Hello").ascii().width(20);
        let text = panel.render_plain(80);
        assert!(text.contains('+')); // ASCII corners
        assert!(text.contains('-')); // ASCII horizontal
    }

    #[test]
    fn test_panel_square() {
        let panel = Panel::from_text("Hello").square().width(20);
        let text = panel.render_plain(80);
        assert!(text.contains('\u{250C}')); // ┌
    }

    #[test]
    fn test_panel_padding() {
        let panel = Panel::from_text("Hi").padding((1, 2)).width(20);
        let segments = panel.render(80);
        // Count newlines to verify padding
        let newlines = segments.iter().filter(|s| s.text == "\n").count();
        // Should have: top border, 1 top pad, content, 1 bottom pad, bottom border
        assert!(newlines >= 5);
    }

    #[test]
    fn test_panel_subtitle() {
        let panel = Panel::from_text("Content").subtitle("Footer").width(30);
        let text = panel.render_plain(80);
        assert!(text.contains("Footer"));
    }

    #[test]
    fn test_panel_truncates_to_width() {
        let panel = Panel::from_text("This is a very long line")
            .width(10)
            .padding(0);

        let segments = panel.render(10);
        let lines = split_lines(segments.into_iter());

        for line in lines {
            let width: usize = line.iter().map(Segment::cell_length).sum();
            if width > 0 {
                assert_eq!(width, 10);
            }
        }
    }

    #[test]
    fn test_panel_height_limits_content_lines() {
        let panel = Panel::from_text("A\nB\nC").height(4).padding(0).width(10);

        let segments = panel.render(10);
        let lines = split_lines(segments.into_iter());
        let non_empty_lines = lines
            .iter()
            .filter(|line| line.iter().map(Segment::cell_length).sum::<usize>() > 0)
            .count();

        assert_eq!(non_empty_lines, 4);
        let text: String = lines
            .iter()
            .map(|line| line.iter().map(|seg| seg.text.as_ref()).collect::<String>())
            .collect();
        assert!(!text.contains('C'));
    }

    #[test]
    fn test_panel_height_pads_content_lines() {
        let panel = Panel::from_text("A").height(5).padding(0).width(10);

        let segments = panel.render(10);
        let lines = split_lines(segments.into_iter());
        let non_empty_lines = lines
            .iter()
            .filter(|line| line.iter().map(Segment::cell_length).sum::<usize>() > 0)
            .count();

        assert_eq!(non_empty_lines, 5);
    }

    #[test]
    fn test_panel_height_prefers_content_over_padding() {
        let panel = Panel::from_text("A").height(4).padding((2, 0)).width(10);

        let segments = panel.render(10);
        let lines = split_lines(segments.into_iter());
        let non_empty_lines = lines
            .iter()
            .filter(|line| line.iter().map(Segment::cell_length).sum::<usize>() > 0)
            .count();

        assert_eq!(non_empty_lines, 4);
        let text: String = lines
            .iter()
            .map(|line| line.iter().map(|seg| seg.text.as_ref()).collect::<String>())
            .collect();
        assert!(text.contains('A'));
    }

    #[test]
    fn test_fit_panel() {
        let panel = fit_panel("Short");
        assert!(!panel.expand);
    }

    #[test]
    fn test_prepare_caption_preserves_ellipsis() {
        let text = Text::new("Hello World");
        let truncated = prepare_caption(&text, 5);
        assert_eq!(truncated.plain(), "He...");
    }

    #[test]
    fn test_panel_title_preserves_spans() {
        let mut title = Text::new("AB");
        title.stylize(0, 1, Style::new().italic());

        let panel = Panel::from_text("Content").title(title).width(20);
        let segments = panel.render(20);
        let title_segment = segments
            .iter()
            .find(|seg| seg.text.contains('A'))
            .expect("expected title segment");
        let style = title_segment
            .style
            .as_ref()
            .expect("expected styled segment");
        assert!(style.attributes.contains(Attributes::ITALIC));
    }

    #[test]
    fn test_panel_title_from_markup() {
        let panel = Panel::from_text("Content")
            .title_from_markup("[bold]Styled Title[/]")
            .width(30);
        let segments = panel.render(30);

        // Find the title segment and verify it has bold style
        let title_segment = segments
            .iter()
            .find(|seg| seg.text.contains("Styled Title"))
            .expect("expected title segment with styled text");
        let style = title_segment
            .style
            .as_ref()
            .expect("expected styled segment");
        assert!(
            style.attributes.contains(Attributes::BOLD),
            "title should be bold"
        );
    }

    #[test]
    fn test_panel_subtitle_from_markup() {
        let panel = Panel::from_text("Content")
            .subtitle_from_markup("[italic]Footer[/]")
            .width(30);
        let segments = panel.render(30);

        // Find the subtitle segment and verify it has italic style
        let footer_segment = segments
            .iter()
            .find(|seg| seg.text.contains("Footer"))
            .expect("expected subtitle segment with styled text");
        let style = footer_segment
            .style
            .as_ref()
            .expect("expected styled segment");
        assert!(
            style.attributes.contains(Attributes::ITALIC),
            "subtitle should be italic"
        );
    }

    #[test]
    fn test_panel_title_from_markup_no_markup() {
        // When there's no markup, text should still render correctly
        let panel = Panel::from_text("Content")
            .title_from_markup("Plain Title")
            .width(30);
        let text = panel.render_plain(30);
        assert!(text.contains("Plain Title"));
    }
}
