//! Align - Horizontal alignment wrapper for renderables.
//!
//! This module provides alignment functionality to position content
//! within a given width (left, center, or right aligned).
//!
//! # Example
//!
//! ```rust,ignore
//! use rich_rust::renderables::align::{Align, AlignMethod};
//! use rich_rust::segment::Segment;
//!
//! let content = vec![Segment::new("Hello", None)];
//! let aligned = Align::new(content, 20)
//!     .method(AlignMethod::Center)
//!     .render();
//! ```

use crate::cells::cell_len;
use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::Renderable;
use crate::segment::{Segment, adjust_line_length, line_length, split_lines};
use crate::style::Style;

/// Horizontal alignment method.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlignMethod {
    /// Align content to the left (default).
    #[default]
    Left,
    /// Center content horizontally.
    Center,
    /// Align content to the right.
    Right,
}

/// Vertical alignment method for multi-line content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VerticalAlignMethod {
    /// Align content to the top (default).
    #[default]
    Top,
    /// Center content vertically.
    Middle,
    /// Align content to the bottom.
    Bottom,
}

/// A wrapper that aligns content within a given width.
#[derive(Debug, Clone)]
pub struct Align<'a> {
    /// Content segments to align.
    content: Vec<Segment<'a>>,
    /// Target width.
    width: usize,
    /// Horizontal alignment method.
    method: AlignMethod,
    /// Style for padding spaces.
    pad_style: Style,
}

type ChildMeasure<R> = fn(&R, &Console, &ConsoleOptions) -> Measurement;

/// A renderable aligned within the current console's available rectangle.
#[derive(Debug, Clone)]
pub struct RenderableAlign<'a, R> {
    frame: Align<'a>,
    child: R,
    measure: Option<ChildMeasure<R>>,
    vertical: VerticalAlignMethod,
    height: Option<usize>,
    pad: bool,
}

impl<'a> Align<'a> {
    /// Align an owned or borrowed child using the available width on every draw.
    /// Use [`Self::from_measurable`] to align a child that expands to fill its
    /// allocation, such as a panel, at its natural width.
    ///
    /// ```
    /// use rich_rust::renderables::{Align, Panel, VerticalAlignMethod};
    /// let centered = Align::from_renderable(Panel::from_text("Ready").expand(false))
    ///     .center()
    ///     .vertical(VerticalAlignMethod::Middle)
    ///     .height(8);
    /// # rich_rust::Console::new().print_renderable(&centered);
    /// ```
    #[must_use]
    pub fn from_renderable<R: Renderable>(child: R) -> RenderableAlign<'a, R> {
        Self::new(Vec::new(), usize::MAX).with_renderable(child)
    }

    /// Measure an owned or borrowed child before aligning its natural-width block.
    ///
    /// Measurement uses the active console and never renders the child. The
    /// child is rendered once at its measured width, bounded by the available
    /// canvas. This lets expanding panels and other responsive children retain
    /// their natural size when centered or right-aligned.
    ///
    /// ```
    /// use rich_rust::renderables::{Align, Panel};
    /// let centered = Align::from_measurable(Panel::from_text("Ready")).center();
    /// # rich_rust::Console::new().print_renderable(&centered);
    /// ```
    #[must_use]
    pub fn from_measurable<R: Renderable + RichMeasure>(child: R) -> RenderableAlign<'a, R> {
        Self::new(Vec::new(), usize::MAX).with_measurable(child)
    }

    /// Replace pre-rendered segments with a child that is rendered on every draw.
    #[must_use]
    pub fn with_renderable<R: Renderable>(mut self, child: R) -> RenderableAlign<'a, R> {
        self.content.clear();
        RenderableAlign {
            frame: self,
            child,
            measure: None,
            vertical: VerticalAlignMethod::Top,
            height: None,
            pad: true,
        }
    }

    /// Replace pre-rendered segments with a child measured before each draw.
    ///
    /// The frame's width, alignment, and fill style are retained. The measured
    /// child renders within that canvas without a speculative rendering pass.
    #[must_use]
    pub fn with_measurable<R: Renderable + RichMeasure>(self, child: R) -> RenderableAlign<'a, R> {
        let mut aligned = self.with_renderable(child);
        aligned.measure = Some(R::rich_measure);
        aligned
    }

    /// Create a new Align wrapper for single-line content.
    #[must_use]
    pub fn new(content: impl IntoIterator<Item = Segment<'a>>, width: usize) -> Self {
        Self {
            content: content.into_iter().collect(),
            width,
            method: AlignMethod::Left,
            pad_style: Style::new(),
        }
    }

    /// Create an Align wrapper from a string.
    #[must_use]
    pub fn from_str(text: &'a str, width: usize) -> Self {
        Self::new(vec![Segment::new(text, None)], width)
    }

    /// Set the alignment method.
    #[must_use]
    pub fn method(mut self, method: AlignMethod) -> Self {
        self.method = method;
        self
    }

    /// Align content to the left.
    #[must_use]
    pub fn left(self) -> Self {
        self.method(AlignMethod::Left)
    }

    /// Center content horizontally.
    #[must_use]
    pub fn center(self) -> Self {
        self.method(AlignMethod::Center)
    }

    /// Align content to the right.
    #[must_use]
    pub fn right(self) -> Self {
        self.method(AlignMethod::Right)
    }

    /// Set the style for padding spaces.
    #[must_use]
    pub fn pad_style(mut self, style: Style) -> Self {
        self.pad_style = style;
        self
    }

    /// Get the content width in cells.
    #[must_use]
    pub fn content_width(&self) -> usize {
        self.content.iter().map(|s| cell_len(&s.text)).sum()
    }

    /// Render the aligned content.
    #[must_use]
    pub fn render(self) -> Vec<Segment<'a>> {
        let content_width = self.content_width();

        // If content is wider than or equal to target width, return as-is
        if content_width >= self.width {
            return self.content;
        }

        let padding_total = self.width - content_width;
        let mut result = Vec::with_capacity(self.content.len() + 2);

        match self.method {
            AlignMethod::Left => {
                // Content first, then right padding
                result.extend(self.content);
                if padding_total > 0 {
                    result.push(Segment::new(
                        " ".repeat(padding_total),
                        Some(self.pad_style),
                    ));
                }
            }
            AlignMethod::Center => {
                // Left padding, content, right padding
                let left_pad = padding_total / 2;
                let right_pad = padding_total - left_pad;

                if left_pad > 0 {
                    result.push(Segment::new(
                        " ".repeat(left_pad),
                        Some(self.pad_style.clone()),
                    ));
                }
                result.extend(self.content);
                if right_pad > 0 {
                    result.push(Segment::new(" ".repeat(right_pad), Some(self.pad_style)));
                }
            }
            AlignMethod::Right => {
                // Left padding first, then content
                if padding_total > 0 {
                    result.push(Segment::new(
                        " ".repeat(padding_total),
                        Some(self.pad_style),
                    ));
                }
                result.extend(self.content);
            }
        }

        result
    }
}

impl Renderable for Align<'_> {
    fn render<'b>(&'b self, _console: &Console, options: &ConsoleOptions) -> Vec<Segment<'b>> {
        let mut frame = self.clone();
        frame.width = frame.width.min(options.max_width);
        let height = options.render_height();
        if frame.width == 0 || height == 0 {
            return Vec::new();
        }
        frame.content = adjust_line_length(frame.content, frame.width, None, false);
        frame.render()
    }
}

impl<R> RenderableAlign<'_, R> {
    /// Set the horizontal alignment.
    #[must_use]
    pub fn method(mut self, method: AlignMethod) -> Self {
        self.frame.method = method;
        self
    }

    /// Align the child's block to the left.
    #[must_use]
    pub fn left(self) -> Self {
        self.method(AlignMethod::Left)
    }

    /// Center the child's block horizontally.
    #[must_use]
    pub fn center(self) -> Self {
        self.method(AlignMethod::Center)
    }

    /// Align the child's block to the right.
    #[must_use]
    pub fn right(self) -> Self {
        self.method(AlignMethod::Right)
    }

    /// Set the vertical placement within the available height.
    #[must_use]
    pub fn vertical(mut self, vertical: VerticalAlignMethod) -> Self {
        self.vertical = vertical;
        self
    }

    /// Limit the aligned canvas width to this many terminal cells.
    #[must_use]
    pub fn width(mut self, width: usize) -> Self {
        self.frame.width = width;
        self
    }

    /// Set an aligned canvas height, bounded by the parent's available height.
    #[must_use]
    pub fn height(mut self, height: usize) -> Self {
        self.height = Some(height);
        self
    }

    /// Set the fill style. Child styles are combined over this base style.
    #[must_use]
    pub fn pad_style(mut self, style: Style) -> Self {
        self.frame.pad_style = style;
        self
    }

    /// Set whether to fill trailing space and vertical blank rows with spaces.
    #[must_use]
    pub fn pad(mut self, pad: bool) -> Self {
        self.pad = pad;
        self
    }
}

impl<R: Renderable> Renderable for RenderableAlign<'_, R> {
    fn render<'b>(&'b self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'b>> {
        let width = self.frame.width.min(options.max_width);
        let max_height = options
            .height
            .map_or(usize::MAX, |height| height.min(options.max_height));
        let height = self
            .height
            .or(options.height)
            .map(|height| height.min(max_height));
        let max_height = height.unwrap_or(max_height);
        let height_limit = options.render_height().min(max_height);
        if width == 0 || height_limit == 0 {
            return Vec::new();
        }
        let mut child_options = options.update_width(width);
        child_options.size.width = width;
        child_options.size.height = child_options.size.height.min(max_height);
        // The alignment canvas needs natural child geometry, without making
        // short panels expand vertically. A top-left filled block can stop at
        // the visible prefix; other alignments still need hidden rows to find
        // the block's width or its vertical placement.
        child_options.height = None;
        child_options.height_limit = height.map(|_| max_height);
        child_options.max_height = options.max_height.min(max_height);
        if self.vertical == VerticalAlignMethod::Top
            && self.frame.method == AlignMethod::Left
            && self.pad
            && (height.is_some() || options.render_height_limit().is_some())
        {
            child_options.height_limit = Some(height_limit);
        }
        let child_width = if let Some(measure) = self.measure {
            // A parent's minimum describes the alignment canvas, not the
            // child's intrinsic width. Measure before asking expanding
            // children to render, using the same console and layout options.
            child_options.min_width = 0;
            measure(&self.child, console, &child_options)
                .normalize()
                .with_maximum(width)
                .maximum
        } else {
            width
        };
        // Zero-cell content may still occupy blank rows. Give it a nonempty
        // viewport for its one render, then retain its measured zero width
        // when shaping the block below.
        let render_width = child_width.max(1);
        child_options.max_width = render_width;
        child_options.min_width = options.min_width.min(render_width);
        child_options.size.width = render_width;
        let mut lines = split_lines(self.child.render(console, &child_options).into_iter());
        if lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        lines.truncate(max_height);
        let block_width = lines
            .iter()
            .map(|line| line_length(line))
            .max()
            .unwrap_or(0)
            .min(child_width);
        let excess_width = width - block_width;
        let left = match self.frame.method {
            AlignMethod::Left => 0,
            AlignMethod::Center => excess_width / 2,
            AlignMethod::Right => excess_width,
        };
        let right = if self.pad { excess_width - left } else { 0 };
        let height = height.unwrap_or(lines.len());
        let excess_height = height - lines.len();
        let top = match self.vertical {
            VerticalAlignMethod::Top => 0,
            VerticalAlignMethod::Middle => excess_height / 2,
            VerticalAlignMethod::Bottom => excess_height,
        };
        let mut segments = Vec::new();
        let mut content_lines = lines.into_iter();
        for row in 0..height.min(height_limit) {
            if row > 0 {
                segments.push(Segment::line());
            }
            if row < top || row >= height - (excess_height - top) {
                if self.pad {
                    segments.push(Segment::new(
                        " ".repeat(width),
                        Some(self.frame.pad_style.clone()),
                    ));
                }
                continue;
            }
            if left > 0 {
                segments.push(Segment::new(
                    " ".repeat(left),
                    Some(self.frame.pad_style.clone()),
                ));
            }
            let line = content_lines.next().unwrap_or_default();
            let mut line =
                adjust_line_length(line, block_width, Some(self.frame.pad_style.clone()), true);
            for segment in line.iter_mut().filter(|segment| !segment.is_control()) {
                segment.style = Some(match segment.style.take() {
                    Some(style) => self.frame.pad_style.combine(&style),
                    None => self.frame.pad_style.clone(),
                });
            }
            segments.extend(line);
            if right > 0 {
                segments.push(Segment::new(
                    " ".repeat(right),
                    Some(self.frame.pad_style.clone()),
                ));
            }
        }
        segments
    }
}

impl<R: RichMeasure> RichMeasure for RenderableAlign<'_, R> {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        let mut options = options.update_width(self.frame.width.min(options.max_width));
        options.min_width = 0;
        options.size.width = options.max_width;
        Measurement::get(console, &options, Some(&self.child))
    }
}

/// A wrapper that aligns multiple lines of content.
#[derive(Debug, Clone)]
pub struct AlignLines<'a> {
    /// Lines of content (each line is a Vec of Segments).
    lines: Vec<Vec<Segment<'a>>>,
    /// Target width.
    width: usize,
    /// Horizontal alignment method.
    method: AlignMethod,
    /// Style for padding spaces.
    pad_style: Style,
}

impl<'a> AlignLines<'a> {
    /// Create a new `AlignLines` wrapper.
    #[must_use]
    pub fn new(lines: Vec<Vec<Segment<'a>>>, width: usize) -> Self {
        Self {
            lines,
            width,
            method: AlignMethod::Left,
            pad_style: Style::new(),
        }
    }

    /// Set the alignment method.
    #[must_use]
    pub fn method(mut self, method: AlignMethod) -> Self {
        self.method = method;
        self
    }

    /// Align content to the left.
    #[must_use]
    pub fn left(self) -> Self {
        self.method(AlignMethod::Left)
    }

    /// Center content horizontally.
    #[must_use]
    pub fn center(self) -> Self {
        self.method(AlignMethod::Center)
    }

    /// Align content to the right.
    #[must_use]
    pub fn right(self) -> Self {
        self.method(AlignMethod::Right)
    }

    /// Set the style for padding spaces.
    #[must_use]
    pub fn pad_style(mut self, style: Style) -> Self {
        self.pad_style = style;
        self
    }

    /// Get the width of a line in cells.
    #[must_use]
    pub fn line_width(line: &[Segment]) -> usize {
        line.iter().map(|s| cell_len(&s.text)).sum()
    }

    /// Render all lines with alignment applied.
    #[must_use]
    pub fn render(self) -> Vec<Vec<Segment<'a>>> {
        self.lines
            .into_iter()
            .map(|line| {
                Align::new(line, self.width)
                    .method(self.method)
                    .pad_style(self.pad_style.clone())
                    .render()
            })
            .collect()
    }
}

impl Renderable for AlignLines<'_> {
    fn render<'b>(&'b self, _console: &Console, options: &ConsoleOptions) -> Vec<Segment<'b>> {
        let mut frame = self.clone();
        frame.width = frame.width.min(options.max_width);
        let height = options.render_height();
        if frame.width == 0 || height == 0 {
            return Vec::new();
        }
        frame.lines.truncate(height);
        frame.lines = frame
            .lines
            .into_iter()
            .map(|line| adjust_line_length(line, frame.width, None, false))
            .collect();
        let lines = frame.render();
        let mut result = Vec::new();
        for (i, line) in lines.into_iter().enumerate() {
            if i > 0 {
                result.push(Segment::line());
            }
            result.extend(line);
        }
        result.into_iter().collect()
    }
}

/// Convenience function to align a single line of text.
#[must_use]
pub fn align_text(text: &str, width: usize, method: AlignMethod) -> String {
    let content_width = cell_len(text);

    if content_width >= width {
        return text.to_string();
    }

    let padding_total = width - content_width;

    match method {
        AlignMethod::Left => {
            format!("{text}{}", " ".repeat(padding_total))
        }
        AlignMethod::Center => {
            let left_pad = padding_total / 2;
            let right_pad = padding_total - left_pad;
            format!("{}{text}{}", " ".repeat(left_pad), " ".repeat(right_pad))
        }
        AlignMethod::Right => {
            format!("{}{text}", " ".repeat(padding_total))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn bounded_alignment_preserves_hidden_widths_and_vertical_placement() {
        use crate::text::Text;

        let console = Console::builder().width(18).height(5).build();
        let text = Text::styled(
            "界\na wider hidden row\nend",
            Style::new().bold().link("https://example.com/alignment"),
        );
        for width in [8, 18] {
            for method in [AlignMethod::Left, AlignMethod::Center, AlignMethod::Right] {
                for vertical in [
                    VerticalAlignMethod::Top,
                    VerticalAlignMethod::Middle,
                    VerticalAlignMethod::Bottom,
                ] {
                    for canvas_height in [None, Some(9)] {
                        let mut aligned = Align::from_renderable(&text)
                            .method(method)
                            .vertical(vertical)
                            .pad_style(Style::new().italic());
                        let mut measured = Align::from_measurable(&text)
                            .method(method)
                            .vertical(vertical)
                            .pad_style(Style::new().italic());
                        if let Some(height) = canvas_height {
                            aligned = aligned.height(height);
                            measured = measured.height(height);
                        }
                        let options = console.options().update_width(width);
                        for renderable in [&aligned as &dyn Renderable, &measured] {
                            let full = styled_rows(renderable.render(&console, &options));
                            for limit in 0..=9 {
                                assert_eq!(
                                    styled_rows(
                                        renderable
                                            .render(&console, &options.update_height_limit(limit))
                                    ),
                                    full.iter().take(limit).cloned().collect::<Vec<_>>(),
                                    "width={width}, method={method:?}, vertical={vertical:?}, height={canvas_height:?}, limit={limit}"
                                );
                            }
                        }
                    }
                }
                let unpadded = Align::from_renderable(&text).method(method).pad(false);
                let options = console.options().update_width(width);
                let full = styled_rows(unpadded.render(&console, &options));
                assert_eq!(
                    styled_rows(unpadded.render(&console, &options.update_height_limit(1))),
                    full.into_iter().take(1).collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn bounded_alignment_skips_empty_viewports_and_does_not_allocate_hidden_canvas() {
        struct NeverRender;
        impl Renderable for NeverRender {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("the viewport is empty");
            }
        }
        impl RichMeasure for NeverRender {
            fn rich_measure(&self, _: &Console, _: &ConsoleOptions) -> Measurement {
                panic!("an empty viewport does not measure children");
            }
        }
        let console = Console::builder().width(5).build();
        let options = console.options();
        let fitting = Align::from_measurable(NeverRender).center();
        assert_eq!(
            fitting.render(&console, &options.update_height_limit(0)),
            []
        );
        for vertical in [
            VerticalAlignMethod::Top,
            VerticalAlignMethod::Middle,
            VerticalAlignMethod::Bottom,
        ] {
            let tall = Align::from_renderable(crate::text::Text::new("x"))
                .height(usize::MAX)
                .vertical(vertical);
            let plain: String = tall
                .render(&console, &options.update_height_limit(3))
                .into_iter()
                .map(|segment| segment.text.into_owned())
                .collect();
            assert_eq!(
                plain,
                if vertical == VerticalAlignMethod::Top {
                    "x    \n     \n     "
                } else {
                    "     \n     \n     "
                }
            );
        }
    }

    #[test]
    fn measured_alignment_fits_expanding_panels_before_centering_or_right_alignment() {
        use crate::renderables::Panel;

        let panel = Panel::from_text("ok").padding(0);
        let centered = Align::from_measurable(&panel)
            .center()
            .vertical(VerticalAlignMethod::Middle)
            .height(5);
        let console = Console::builder().safe_box(true).build();
        for width in [4, 5, 12, 20] {
            let options = console.options().update_width(width);
            let segments = Renderable::render(&centered, &console, &options);
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            let left = " ".repeat((width - 4) / 2);
            let right = " ".repeat((width - 4).div_ceil(2));
            assert_eq!(
                plain.split('\n').collect::<Vec<_>>(),
                [
                    " ".repeat(width),
                    format!("{left}+--+{right}"),
                    format!("{left}|ok|{right}"),
                    format!("{left}+--+{right}"),
                    " ".repeat(width),
                ]
            );

            let aligned_right = Align::from_measurable(&panel).right().pad(false);
            let segments = Renderable::render(&aligned_right, &console, &options);
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            let left = " ".repeat(width - 4);
            assert_eq!(plain, format!("{left}+--+\n{left}|ok|\n{left}+--+"));
        }
    }

    #[test]
    fn measured_alignment_reflows_once_per_draw_with_the_active_console() {
        use std::sync::Mutex;

        #[derive(Default)]
        struct Probe {
            measured: Mutex<Vec<ConsoleOptions>>,
            rendered: Mutex<Vec<ConsoleOptions>>,
        }

        impl RichMeasure for Probe {
            fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
                assert!(console.safe_box());
                assert_eq!(options.markup, Some(false));
                assert_eq!(options.min_width, 0);
                assert_eq!(options.size.width, options.max_width);
                self.measured.lock().unwrap().push(options.clone());
                Measurement::new(2, console.tab_size())
            }
        }

        impl Renderable for Probe {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert!(console.safe_box());
                assert_eq!(options.markup, Some(false));
                assert_eq!(options.height, None);
                assert!(options.min_width <= options.max_width);
                assert_eq!(options.size.width, options.max_width);
                self.rendered.lock().unwrap().push(options.clone());
                vec![Segment::new("=".repeat(options.max_width), None)]
            }
        }

        let probe = Probe::default();
        let aligned = Align::from_measurable(&probe)
            .right()
            .vertical(VerticalAlignMethod::Bottom)
            .height(5);
        let console = Console::builder()
            .width(12)
            .safe_box(true)
            .markup(false)
            .tab_size(4)
            .build();
        assert_eq!(console.measure(&aligned, None), Measurement::new(2, 4));
        assert!(probe.rendered.lock().unwrap().is_empty());

        for width in [10, 3, 10] {
            let mut options = console.options().update_dimensions(width, 3);
            options.min_width = width;
            let segments = Renderable::render(&aligned, &console, &options);
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            let visible_width = width.min(4);
            assert_eq!(
                plain,
                format!(
                    "{}\n{}\n{}{}",
                    " ".repeat(width),
                    " ".repeat(width),
                    " ".repeat(width - visible_width),
                    "=".repeat(visible_width),
                )
            );
        }

        assert_eq!(probe.measured.lock().unwrap().len(), 4);
        let rendered = probe.rendered.lock().unwrap();
        assert_eq!(rendered.len(), 3);
        assert_eq!(
            rendered
                .iter()
                .map(|options| (options.max_width, options.max_height))
                .collect::<Vec<_>>(),
            [(4, 3), (3, 3), (4, 3)]
        );
    }

    #[test]
    fn measured_alignment_preserves_nested_measurements_theme_and_borrowed_content() {
        use crate::renderables::{Group, Padding, Panel};
        use crate::theme::Theme;

        let accent = Style::new().bold().link("https://example.com/aligned");
        let console = Console::builder()
            .width(20)
            .safe_box(true)
            .highlight(false)
            .theme(Theme::new(
                Some([(String::from("accent"), accent.clone())].into()),
                true,
            ))
            .build();
        let text = String::from("[accent]界[/]");
        let padded = Padding::from_renderable(&text, (0, 1));
        let group = Group::new().push_measurable(&padded);
        let panel = Panel::default().padding(0).with_measurable(&group);
        let aligned = Align::new(Vec::new(), 12)
            .right()
            .pad_style(Style::new().italic())
            .with_measurable(&panel);
        assert_eq!(console.measure(&aligned, None), Measurement::exact(6));

        let segments = Renderable::render(&aligned, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "      +----+\n      | 界 |\n      +----+");
        let styled = segments
            .iter()
            .find(|segment| segment.text.contains('界'))
            .unwrap()
            .style
            .as_ref()
            .unwrap();
        assert_eq!(styled.link, accent.link);
        assert!(styled.attributes.contains(crate::style::Attributes::BOLD));
        assert!(styled.attributes.contains(crate::style::Attributes::ITALIC));

        let fitted = Panel::default()
            .padding(0)
            .expand(false)
            .with_measurable(&aligned);
        assert_eq!(console.measure(&fitted, None), Measurement::exact(8));
        for line in
            split_lines(Renderable::render(&fitted, &console, &console.options()).into_iter())
                .into_iter()
                .filter(|line| !line.is_empty())
        {
            assert_eq!(line_length(&line), 8);
        }
    }

    #[test]
    fn measured_alignment_bounds_extreme_measurements_and_empty_children() {
        struct Oversized;
        impl RichMeasure for Oversized {
            fn rich_measure(&self, _: &Console, _: &ConsoleOptions) -> Measurement {
                Measurement {
                    minimum: usize::MAX,
                    maximum: 1,
                }
            }
        }
        impl Renderable for Oversized {
            fn render<'a>(&'a self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
                assert_eq!(options.max_width, 3);
                vec![Segment::new("abcdef", None)]
            }
        }

        let console = Console::builder().width(3).build();
        let aligned = Align::from_measurable(Oversized).center();
        let segments = Renderable::render(&aligned, &console, &console.options());
        assert_eq!(
            segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect::<String>(),
            "abc"
        );

        let empty = Align::from_measurable(crate::text::Text::new(""));
        assert_eq!(
            Renderable::render(&empty, &console, &console.options()),
            Vec::<Segment<'_>>::new()
        );
        let empty = empty.height(2);
        let segments = Renderable::render(&empty, &console, &console.options());
        assert_eq!(
            segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect::<String>(),
            "   \n   "
        );

        let blank_rows = Align::from_measurable(crate::text::Text::new("\n\n"));
        let segments = Renderable::render(&blank_rows, &console, &console.options());
        assert_eq!(
            segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect::<String>(),
            "   \n   "
        );
    }

    #[cfg(feature = "syntax")]
    #[test]
    fn measured_alignment_fits_syntax_before_padding_the_canvas() {
        use crate::renderables::Syntax;

        let syntax = Syntax::new("let x = 1;", "rust").theme("ansi_dark");
        let console = Console::builder().width(16).build();
        let aligned = Align::from_measurable(&syntax).right();
        let segments = Renderable::render(&aligned, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "      let x = 1;");
        assert!(segments.iter().any(|segment| {
            segment.text == "let"
                && segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.color.is_some())
        }));
    }

    #[test]
    fn test_renderable_align_centers_a_panel_in_both_dimensions() {
        use crate::renderables::Panel;

        let panel = Panel::from_text("ok").padding(0).expand(false);
        let aligned = Align::from_renderable(panel)
            .center()
            .vertical(VerticalAlignMethod::Middle)
            .height(5);
        let console = Console::builder().safe_box(true).build();
        for width in [12, 20] {
            let segments =
                Renderable::render(&aligned, &console, &console.options().update_width(width));
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            let side = " ".repeat((width - 4) / 2);
            assert_eq!(
                plain.split('\n').collect::<Vec<_>>(),
                [
                    " ".repeat(width),
                    format!("{side}+--+{side}"),
                    format!("{side}|ok|{side}"),
                    format!("{side}+--+{side}"),
                    " ".repeat(width),
                ]
            );
        }
    }

    #[test]
    fn test_renderable_align_places_multiline_text_as_one_block() {
        use crate::text::Text;

        let console = Console::builder().width(8).build();
        let aligned = Align::from_renderable(Text::new("abcd\nx")).center();
        let segments = Renderable::render(&aligned, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        // Expected block alignment from Python Rich 13.9.4 Align.center.
        assert_eq!(plain, "  abcd  \n  x     ");
        let unpadded = aligned.pad(false);
        let segments = Renderable::render(&unpadded, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "  abcd\n  x   ");
    }

    #[test]
    fn test_renderable_align_does_not_clip_scrolling_output() {
        use crate::text::Text;

        let console = Console::builder().width(3).height(2).build();
        let aligned = Align::from_renderable(Text::new("a\nb\nc")).center();
        let segments = Renderable::render(&aligned, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, " a \n b \n c ");
    }

    #[test]
    fn test_renderable_align_preserves_styles_and_parent_height_limit() {
        use crate::text::Text;

        let mut text = Text::new("界");
        text.stylize(0, 1, Style::new().bold().link("https://example.com"));
        let background = Style::parse("on blue").unwrap();
        let aligned = Align::from_renderable(text)
            .right()
            .vertical(VerticalAlignMethod::Bottom)
            .height(100)
            .pad_style(background.clone());
        let console = Console::new();
        let options = console.options().update_dimensions(6, 3);
        let segments = Renderable::render(&aligned, &console, &options);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "      \n      \n    界");
        let style = segments
            .iter()
            .find(|segment| segment.text == "界")
            .unwrap()
            .style
            .as_ref()
            .unwrap();
        assert_eq!(style.link.as_deref(), Some("https://example.com"));
        assert_eq!(style.bgcolor, background.bgcolor);
        assert!(style.attributes.contains(crate::style::Attributes::BOLD));
    }

    #[test]
    fn test_renderable_align_propagates_options_without_forcing_child_height() {
        struct Probe;
        impl Renderable for Probe {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert!(console.safe_box());
                assert_eq!(options.markup, Some(false));
                assert_eq!(options.max_width, 6);
                assert_eq!(options.max_height, 4);
                assert_eq!(options.height, None);
                vec![Segment::new("done", None), Segment::line()]
            }
        }
        let console = Console::builder().markup(false).safe_box(true).build();
        let aligned = Align::from_renderable(Probe).width(6).height(4);
        let segments = Renderable::render(&aligned, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "done  \n      \n      \n      ");
    }

    #[test]
    fn test_align_zero_dimensions_do_not_render_child() {
        struct NeverRender;
        impl Renderable for NeverRender {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("zero-sized alignment must not render its child");
            }
        }
        impl RichMeasure for NeverRender {
            fn rich_measure(&self, _: &Console, _: &ConsoleOptions) -> Measurement {
                panic!("zero-sized alignment must not measure its child");
            }
        }
        let console = Console::new();
        let aligned = Align::from_renderable(NeverRender);
        assert_eq!(
            Renderable::render(&aligned, &console, &console.options().update_width(0)),
            Vec::<Segment<'_>>::new()
        );
        assert_eq!(
            Renderable::render(&aligned, &console, &console.options().update_height(0)),
            Vec::<Segment<'_>>::new()
        );
        let measured = Align::from_measurable(NeverRender);
        assert_eq!(
            Renderable::render(&measured, &console, &console.options().update_width(0)),
            Vec::<Segment<'_>>::new()
        );
        assert_eq!(
            Renderable::render(&measured, &console, &console.options().update_height(0)),
            Vec::<Segment<'_>>::new()
        );
    }

    #[test]
    fn test_segment_align_wrappers_obey_parent_width_and_height() {
        let console = Console::new();
        let options = console.options().update_dimensions(3, 1);
        let aligned = Align::from_str("界界", 80);
        let segments = Renderable::render(&aligned, &console, &options);
        assert_eq!(line_length(&segments), 3);
        let aligned_lines = AlignLines::new(vec![vec![Segment::new("abcdef", None)]; 3], 80);
        let segments = Renderable::render(&aligned_lines, &console, &options);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "abc");
    }

    #[test]
    fn test_align_method_default() {
        assert_eq!(AlignMethod::default(), AlignMethod::Left);
    }

    #[test]
    fn test_align_left() {
        let content = vec![Segment::new("Hi", None)];
        let aligned = Align::new(content, 10).left().render();

        let text: String = aligned.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "Hi        ");
        assert_eq!(cell_len(&text), 10);
    }

    #[test]
    fn test_align_center() {
        let content = vec![Segment::new("Hi", None)];
        let aligned = Align::new(content, 10).center().render();

        let text: String = aligned.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "    Hi    ");
        assert_eq!(cell_len(&text), 10);
    }

    #[test]
    fn test_align_right() {
        let content = vec![Segment::new("Hi", None)];
        let aligned = Align::new(content, 10).right().render();

        let text: String = aligned.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "        Hi");
        assert_eq!(cell_len(&text), 10);
    }

    #[test]
    fn test_align_content_too_wide() {
        let content = vec![Segment::new("Hello World", None)];
        let aligned = Align::new(content, 5).center().render();

        // Should return content as-is when wider than target
        let text: String = aligned.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "Hello World");
    }

    #[test]
    fn test_align_exact_width() {
        let content = vec![Segment::new("Hello", None)];
        let aligned = Align::new(content, 5).center().render();

        let text: String = aligned.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "Hello");
    }

    #[test]
    fn test_align_multiple_segments() {
        let content = vec![
            Segment::new("Hello", None),
            Segment::new(" ", None),
            Segment::new("World", None),
        ];
        let aligned = Align::new(content, 20).center().render();

        let text: String = aligned.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(cell_len(&text), 20);
        assert!(text.contains("Hello World"));
    }

    #[test]
    fn test_align_center_odd_padding() {
        // 3 char content in 10 width = 7 padding
        // Left: 3, Right: 4
        let content = vec![Segment::new("abc", None)];
        let aligned = Align::new(content, 10).center().render();

        let text: String = aligned.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "   abc    ");
        assert_eq!(cell_len(&text), 10);
    }

    #[test]
    fn test_align_from_str() {
        let aligned = Align::from_str("Test", 10).right().render();

        let text: String = aligned.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(text, "      Test");
    }

    #[test]
    fn test_align_lines() {
        let lines = vec![
            vec![Segment::new("Short", None)],
            vec![Segment::new("Longer line", None)],
            vec![Segment::new("Hi", None)],
        ];
        let aligned = AlignLines::new(lines, 15).center().render();

        assert_eq!(aligned.len(), 3);

        // Each line should be 15 chars wide
        for line in &aligned {
            let text: String = line.iter().map(|s| s.text.as_ref()).collect();
            assert_eq!(cell_len(&text), 15);
        }
    }

    #[test]
    fn test_align_text_function() {
        assert_eq!(align_text("Hi", 10, AlignMethod::Left), "Hi        ");
        assert_eq!(align_text("Hi", 10, AlignMethod::Center), "    Hi    ");
        assert_eq!(align_text("Hi", 10, AlignMethod::Right), "        Hi");
    }

    #[test]
    fn test_align_with_cjk() {
        // CJK characters are 2 cells wide
        let content = vec![Segment::new("日本", None)]; // 4 cells wide
        let aligned = Align::new(content, 10).center().render();

        let text: String = aligned.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(cell_len(&text), 10);
        // 10 - 4 = 6 padding, left: 3, right: 3
        assert!(text.starts_with("   "));
        assert!(text.ends_with("   "));
    }

    #[test]
    fn test_content_width() {
        let content = vec![
            Segment::new("Hello", None),
            Segment::new(" ", None),
            Segment::new("World", None),
        ];
        let align = Align::new(content, 20);
        assert_eq!(align.content_width(), 11);
    }

    #[test]
    fn test_vertical_align_default() {
        assert_eq!(VerticalAlignMethod::default(), VerticalAlignMethod::Top);
    }
}
