//! Padding - CSS-style padding for renderables.
//!
//! This module provides padding dimensions that follow CSS conventions:
//! - 1 value: all sides equal
//! - 2 values: (vertical, horizontal) -> top/bottom, left/right
//! - 4 values: (top, right, bottom, left) -> individual sides

use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::Renderable;
use crate::segment::{Segment, adjust_line_length, line_length, split_lines};
use crate::style::Style;

/// CSS-style padding dimensions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PaddingDimensions {
    /// Top padding in cells.
    pub top: usize,
    /// Right padding in cells.
    pub right: usize,
    /// Bottom padding in cells.
    pub bottom: usize,
    /// Left padding in cells.
    pub left: usize,
}

impl PaddingDimensions {
    /// Create padding with all sides equal.
    #[must_use]
    pub const fn all(n: usize) -> Self {
        Self {
            top: n,
            right: n,
            bottom: n,
            left: n,
        }
    }

    /// Create padding with separate vertical and horizontal values.
    #[must_use]
    pub const fn symmetric(vertical: usize, horizontal: usize) -> Self {
        Self {
            top: vertical,
            right: horizontal,
            bottom: vertical,
            left: horizontal,
        }
    }

    /// Create padding with individual values for each side.
    #[must_use]
    pub const fn new(top: usize, right: usize, bottom: usize, left: usize) -> Self {
        Self {
            top,
            right,
            bottom,
            left,
        }
    }

    /// Create zero padding.
    #[must_use]
    pub const fn zero() -> Self {
        Self::all(0)
    }

    /// Total horizontal padding (left + right).
    #[must_use]
    pub const fn horizontal(&self) -> usize {
        self.left.saturating_add(self.right)
    }

    /// Total vertical padding (top + bottom).
    #[must_use]
    pub const fn vertical(&self) -> usize {
        self.top.saturating_add(self.bottom)
    }
}

impl From<usize> for PaddingDimensions {
    fn from(n: usize) -> Self {
        Self::all(n)
    }
}

impl From<(usize, usize)> for PaddingDimensions {
    fn from((vertical, horizontal): (usize, usize)) -> Self {
        Self::symmetric(vertical, horizontal)
    }
}

impl From<[usize; 2]> for PaddingDimensions {
    fn from([vertical, horizontal]: [usize; 2]) -> Self {
        Self::symmetric(vertical, horizontal)
    }
}

impl From<(usize, usize, usize, usize)> for PaddingDimensions {
    fn from((top, right, bottom, left): (usize, usize, usize, usize)) -> Self {
        Self::new(top, right, bottom, left)
    }
}

impl From<[usize; 4]> for PaddingDimensions {
    fn from([top, right, bottom, left]: [usize; 4]) -> Self {
        Self::new(top, right, bottom, left)
    }
}

/// A wrapper that adds padding around content.
#[derive(Debug, Clone)]
pub struct Padding<'a> {
    /// Lines of content (each line is a Vec of Segments).
    content_lines: Vec<Vec<Segment<'a>>>,
    /// Padding dimensions.
    pad: PaddingDimensions,
    /// Style for the padding (background fill).
    style: Style,
    /// Width to expand content to.
    width: usize,
    /// Expand lines to the full inner width.
    expand: bool,
}

type ChildMeasure<R> = fn(&R, &Console, &ConsoleOptions) -> Measurement;

/// Padding around a child rendered using the current console and available space.
#[derive(Debug, Clone)]
pub struct RenderablePadding<'a, R> {
    frame: Padding<'a>,
    child: R,
    measure: Option<ChildMeasure<R>>,
}

impl<'a> Padding<'a> {
    /// Pad an owned or borrowed renderable, adapting to the available width.
    ///
    /// ```
    /// use rich_rust::renderables::{Padding, Rule};
    /// let padded = Padding::from_renderable(Rule::new(), (1, 2));
    /// # rich_rust::Console::new().print_renderable(&padded);
    /// ```
    #[must_use]
    pub fn from_renderable<R: Renderable>(
        child: R,
        pad: impl Into<PaddingDimensions>,
    ) -> RenderablePadding<'a, R> {
        Self::new(Vec::new(), pad, usize::MAX).with_renderable(child)
    }

    /// Pad a child that can report its natural width. With `expand(false)`,
    /// measure the child before rendering so an expanding panel or table can
    /// fit its contents. Expanded padding still gives the child all free space.
    #[must_use]
    pub fn from_measurable<R: Renderable + RichMeasure>(
        child: R,
        pad: impl Into<PaddingDimensions>,
    ) -> RenderablePadding<'a, R> {
        Self::new(Vec::new(), pad, usize::MAX).with_measurable(child)
    }

    /// Replace pre-rendered content with a child that is rendered on every draw.
    #[must_use]
    pub fn with_renderable<R: Renderable>(mut self, child: R) -> RenderablePadding<'a, R> {
        self.content_lines.clear();
        RenderablePadding {
            frame: self,
            child,
            measure: None,
        }
    }

    /// Replace pre-rendered content with a measurable child, retaining this
    /// frame's width limit, style, padding and expansion mode.
    #[must_use]
    pub fn with_measurable<R: Renderable + RichMeasure>(
        self,
        child: R,
    ) -> RenderablePadding<'a, R> {
        let mut padded = self.with_renderable(child);
        padded.measure = Some(R::rich_measure);
        padded
    }

    /// Create a new Padding wrapper.
    #[must_use]
    pub fn new(
        content_lines: Vec<Vec<Segment<'a>>>,
        pad: impl Into<PaddingDimensions>,
        width: usize,
    ) -> Self {
        Self {
            content_lines,
            pad: pad.into(),
            style: Style::new(),
            width,
            expand: true,
        }
    }

    /// Set the padding style.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set whether to expand lines to the full inner width.
    #[must_use]
    pub const fn expand(mut self, expand: bool) -> Self {
        self.expand = expand;
        self
    }

    /// Get the width of a line in cells.
    fn line_width(line: &[Segment<'_>]) -> usize {
        line.iter().map(Segment::cell_length).sum()
    }

    /// Render with padding applied.
    #[must_use]
    pub fn render(self) -> Vec<Vec<Segment<'a>>> {
        self.render_visible(usize::MAX)
    }

    fn render_visible(self, height_limit: usize) -> Vec<Vec<Segment<'a>>> {
        if self.width == 0 || height_limit == 0 {
            return Vec::new();
        }
        let mut result = Vec::new();

        let pad_left = self.pad.left.min(self.width);
        let pad_right = self.pad.right.min(self.width - pad_left);
        let inner_width = self.width - pad_left - pad_right;
        let left_pad = " ".repeat(pad_left);
        let right_pad = " ".repeat(pad_right);
        let blank_line_inner = " ".repeat(inner_width);

        // Top padding
        for _ in 0..self.pad.top.min(height_limit) {
            let mut line = Vec::new();
            if pad_left > 0 {
                line.push(Segment::new(left_pad.clone(), Some(self.style.clone())));
            }
            line.push(Segment::new(
                blank_line_inner.clone(),
                Some(self.style.clone()),
            ));
            if pad_right > 0 {
                line.push(Segment::new(right_pad.clone(), Some(self.style.clone())));
            }
            result.push(line);
        }

        // Content lines with left/right padding
        let visible_content = height_limit - result.len();
        for content_line in self.content_lines.into_iter().take(visible_content) {
            let mut line = Vec::new();

            if pad_left > 0 {
                line.push(Segment::new(left_pad.clone(), Some(self.style.clone())));
            }

            let content_line = adjust_line_length(content_line, inner_width, None, false);
            let content_width = Self::line_width(&content_line);
            line.extend(content_line);

            if self.expand && content_width < inner_width {
                let fill = inner_width.saturating_sub(content_width);
                if fill > 0 {
                    line.push(Segment::new(" ".repeat(fill), Some(self.style.clone())));
                }
            }

            if pad_right > 0 {
                line.push(Segment::new(right_pad.clone(), Some(self.style.clone())));
            }

            result.push(line);
        }

        // Bottom padding
        for _ in 0..self.pad.bottom.min(height_limit - result.len()) {
            let mut line = Vec::new();
            if pad_left > 0 {
                line.push(Segment::new(left_pad.clone(), Some(self.style.clone())));
            }
            line.push(Segment::new(
                blank_line_inner.clone(),
                Some(self.style.clone()),
            ));
            if pad_right > 0 {
                line.push(Segment::new(right_pad.clone(), Some(self.style.clone())));
            }
            result.push(line);
        }

        result
    }
}

impl Renderable for Padding<'_> {
    fn render<'b>(&'b self, _console: &Console, options: &ConsoleOptions) -> Vec<Segment<'b>> {
        let mut frame = self.clone();
        frame.width = frame.width.min(options.max_width);
        let height = options
            .height
            .map_or(usize::MAX, |height| height.min(options.max_height));
        frame.pad.top = frame.pad.top.min(height);
        frame.pad.bottom = frame.pad.bottom.min(height - frame.pad.top);
        frame
            .content_lines
            .truncate(height - frame.pad.top - frame.pad.bottom);
        let lines = frame.render_visible(options.render_height());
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

impl<R> RenderablePadding<'_, R> {
    fn child_options(&self, options: &ConsoleOptions) -> ConsoleOptions {
        let frame_width = self.frame.width.min(options.max_width);
        let inner_width = frame_width.saturating_sub(self.frame.pad.horizontal());
        let vertical = self.frame.pad.vertical();
        let mut child = options.update_width(inner_width);
        child.size.width = inner_width;
        child.min_width = options.min_width.min(inner_width);
        child.height = options
            .height
            .map(|h| h.min(options.max_height).saturating_sub(vertical));
        // Width measurement and exact padding geometry are independent of a
        // visible prefix. Rendering applies the prefix after measuring.
        child.height_limit = None;
        child.max_height = options
            .max_height
            .saturating_sub(vertical)
            .min(child.height.unwrap_or(usize::MAX));
        child.size.height = child
            .height
            .unwrap_or_else(|| options.size.height.saturating_sub(vertical));
        child
    }

    /// Limit the padded width, including the padding itself.
    #[must_use]
    pub fn width(mut self, width: usize) -> Self {
        self.frame.width = width;
        self
    }

    /// Set the fill style. Child styles are combined over this base style.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.frame.style = style;
        self
    }

    /// Expand to available width, or fit to the child's natural width. A measured
    /// child is sized before rendering. Other children fit to the widest output row.
    #[must_use]
    pub fn expand(mut self, expand: bool) -> Self {
        self.frame.expand = expand;
        self
    }
}

impl<R: Renderable> Renderable for RenderablePadding<'_, R> {
    fn render<'b>(&'b self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'b>> {
        let width = self.frame.width.min(options.max_width);
        let height = options
            .height
            .map_or(usize::MAX, |height| height.min(options.max_height));
        let height_limit = options.render_height();
        if width == 0 || height_limit == 0 {
            return Vec::new();
        }
        let mut frame: Padding<'b> = self.frame.clone();
        frame.pad.left = frame.pad.left.min(width);
        frame.pad.right = frame.pad.right.min(width - frame.pad.left);
        frame.pad.top = frame.pad.top.min(height);
        frame.pad.bottom = frame.pad.bottom.min(height - frame.pad.top);
        let inner_height = height - frame.pad.vertical();
        let mut child_options = self.child_options(options);
        let available = child_options.max_width;
        let measured_width =
            self.measure
                .filter(|_| !frame.expand && available > 0)
                .map(|measure| {
                    child_options.min_width = 0;
                    measure(&self.child, console, &child_options)
                        .normalize()
                        .with_maximum(available)
                        .maximum
                });
        let visible_body = height_limit.saturating_sub(frame.pad.top);
        // Fitting without a measurement depends on hidden rows' widths. Keep
        // that natural geometry, then retain only the rows that will be drawn.
        if frame.expand || measured_width.is_some() {
            child_options.height_limit = options
                .render_height_limit()
                .map(|_| visible_body.min(inner_height));
        }
        let mut lines = if available == 0 || inner_height == 0 || child_options.render_height() == 0
        {
            Vec::new()
        } else {
            // Zero-cell children can still contain explicit blank lines.
            let render_width = measured_width.unwrap_or(available).max(1);
            child_options.size.width = render_width;
            child_options.max_width = render_width;
            child_options.min_width = options.min_width.min(render_width);
            let mut lines = split_lines(self.child.render(console, &child_options).into_iter());
            // A final newline ends a row; it does not introduce another blank row.
            if lines.last().is_some_and(Vec::is_empty) {
                lines.pop();
            }
            lines
        };
        lines.truncate(inner_height);
        frame.width = if frame.expand {
            width
        } else {
            let content_width = measured_width.unwrap_or_else(|| {
                lines
                    .iter()
                    .map(|line| line_length(line))
                    .max()
                    .unwrap_or(0)
                    .min(available)
            });
            content_width + frame.pad.horizontal()
        };
        lines.truncate(visible_body);
        if options.height.is_some() {
            lines.resize_with(inner_height.min(visible_body), Vec::new);
        }
        for line in &mut lines {
            for segment in line.iter_mut().filter(|segment| !segment.is_control()) {
                segment.style = Some(match segment.style.take() {
                    Some(style) => frame.style.combine(&style),
                    None => frame.style.clone(),
                });
            }
        }
        if frame.width == 0 {
            // The parent has space, but fitting an empty child can produce a
            // zero-column block. Its vertical padding / allocated rows still
            // exist, and each empty row needs a newline to reach the terminal.
            let rows = lines.len().saturating_add(frame.pad.vertical());
            return (0..rows.min(height_limit))
                .map(|_| Segment::line())
                .collect();
        }
        frame.expand = true;
        frame.content_lines = lines;
        let mut segments = Vec::new();
        for (index, line) in frame.render_visible(height_limit).into_iter().enumerate() {
            if index > 0 {
                segments.push(Segment::line());
            }
            segments.extend(line);
        }
        segments
    }
}

impl<R: RichMeasure> RichMeasure for RenderablePadding<'_, R> {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        let width = self.frame.width.min(options.max_width);
        let padding = self.frame.pad.horizontal().min(width);
        let mut child_options = self.child_options(options);
        child_options.min_width = 0;
        Measurement::get(console, &child_options, Some(&self.child))
            .add(padding)
            .with_maximum(width)
            .normalize()
    }
}

/// Create indentation padding (left-side only).
#[must_use]
pub fn indent(level: usize) -> PaddingDimensions {
    PaddingDimensions::new(0, 0, 0, level)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::cell_len;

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
    fn bounded_padding_preserves_natural_width_and_exact_canvas_prefixes() {
        use crate::text::Text;

        let console = Console::builder().width(18).height(5).build();
        let accent = Style::new().bold().link("https://example.com/padding");
        let text = Text::styled("界\na much wider hidden row\n\nend", accent.clone());
        for width in [2, 8, 18] {
            for height in [None, Some(4), Some(9)] {
                for expand in [false, true] {
                    let options = height.map_or_else(
                        || console.options().update_width(width),
                        |height| console.options().update_dimensions(width, height),
                    );
                    let child = Padding::from_renderable(&text, (2, 1))
                        .style(Style::new().italic())
                        .expand(expand);
                    let measured = Padding::from_measurable(&text, (2, 1))
                        .style(Style::new().italic())
                        .expand(expand);
                    let raw = Padding::new(
                        vec![
                            vec![Segment::styled("界", accent.clone())],
                            vec![Segment::styled("a much wider hidden row", accent.clone())],
                        ],
                        (2, 1),
                        width,
                    )
                    .expand(expand);
                    for renderable in [&child as &dyn Renderable, &measured, &raw] {
                        let full = styled_rows(renderable.render(&console, &options));
                        for limit in 0..=9 {
                            assert_eq!(
                                styled_rows(
                                    renderable
                                        .render(&console, &options.update_height_limit(limit))
                                ),
                                full.iter().take(limit).cloned().collect::<Vec<_>>(),
                                "width={width}, height={height:?}, expand={expand}, limit={limit}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn bounded_padding_skips_hidden_children_and_bounds_extreme_padding_and_canvas() {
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
        let console = Console::builder().width(5).build();
        let options = console.options();
        let fitting = Padding::from_measurable(NeverRender, 1).expand(false);
        assert_eq!(
            fitting.render(&console, &options.update_height_limit(0)),
            []
        );

        let padded = Padding::from_renderable(
            NeverRender,
            PaddingDimensions::new(usize::MAX, 1, usize::MAX, 1),
        );
        assert_eq!(
            line_text(&padded.render(&console, &options.update_height_limit(3))),
            "     \n     \n     "
        );
        let raw = Padding::new(Vec::new(), usize::MAX, 5);
        assert_eq!(
            line_text(&Renderable::render(
                &raw,
                &console,
                &options.update_height_limit(3)
            )),
            "     \n     \n     "
        );

        let tall = Padding::from_renderable(crate::text::Text::new("x"), 1);
        let options = options.update_height(usize::MAX).update_height_limit(3);
        assert_eq!(
            line_text(&tall.render(&console, &options)),
            "     \n x   \n     "
        );
    }

    #[test]
    fn test_renderable_padding_renders_child_at_each_available_size() {
        use std::sync::Mutex;

        struct Probe(Mutex<Vec<(usize, Option<usize>, usize)>>);
        impl Renderable for Probe {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert!(console.safe_box());
                assert_eq!(options.markup, Some(false));
                self.0.lock().unwrap().push((
                    options.max_width,
                    options.height,
                    options.max_height,
                ));
                vec![
                    Segment::new("=".repeat(options.max_width), None),
                    Segment::line(),
                ]
            }
        }

        let child = Probe(Mutex::new(Vec::new()));
        let padded = Padding::from_renderable(&child, (1, 2));
        let console = Console::builder().safe_box(true).markup(false).build();
        for width in [8, 14] {
            let options = console.options().update_dimensions(width, 5);
            let segments = Renderable::render(&padded, &console, &options);
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            let lines: Vec<&str> = plain.split('\n').collect();
            assert_eq!(lines.len(), 5);
            assert!(lines.iter().all(|line| cell_len(line) == width));
            assert_eq!(lines[1], format!("  {}  ", "=".repeat(width - 4)));
        }
        assert_eq!(
            *child.0.lock().unwrap(),
            [(4, Some(3), 3), (10, Some(3), 3)]
        );
    }

    #[test]
    fn test_renderable_padding_wraps_unicode_and_preserves_child_styles() {
        use crate::text::Text;

        let console = Console::builder().width(8).build();
        let mut text = Text::new("漢字abcdef");
        text.stylize(0, 8, Style::new().bold().link("https://example.com"));
        let background = Style::parse("on blue").unwrap();
        let padded = Padding::from_renderable(text, 1).style(background.clone());
        let segments = Renderable::render(&padded, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "        \n 漢字ab \n cdef   \n        ");
        for segment in segments
            .iter()
            .filter(|segment| segment.text.contains(['漢', 'c']))
        {
            let style = segment.style.as_ref().unwrap();
            assert_eq!(style.link.as_deref(), Some("https://example.com"));
            assert_eq!(style.bgcolor, background.bgcolor);
            assert!(style.attributes.contains(crate::style::Attributes::BOLD));
        }
    }

    #[test]
    fn fitted_measured_padding_sizes_an_expanding_panel_before_drawing() {
        use crate::renderables::Panel;
        let console = Console::builder().width(20).safe_box(true).build();
        let panel = Panel::from_text("OK").padding(0);
        let fitted = Padding::from_measurable(&panel, (0, 1)).expand(false);
        let unmeasured = Padding::from_renderable(&panel, (0, 1)).expand(false);
        for width in [6, 20, 7] {
            let options = console.options().update_width(width);
            let lines = split_lines(Renderable::render(&fitted, &console, &options).into_iter());
            assert_eq!(
                lines.iter().map(|line| line_text(line)).collect::<Vec<_>>(),
                [" +--+ ", " |OK| ", " +--+ "]
            );
            let lines =
                split_lines(Renderable::render(&unmeasured, &console, &options).into_iter());
            assert!(lines.iter().all(|line| line_width(line) == width));
        }
    }

    #[test]
    fn fitted_padding_measures_and_draws_at_local_dimensions() {
        use std::cell::Cell;

        #[derive(Default)]
        struct Child {
            measures: Cell<usize>,
            renders: Cell<usize>,
        }
        impl RichMeasure for Child {
            fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
                self.measures.set(self.measures.get() + 1);
                assert_eq!(options.size.width, options.max_width);
                assert_eq!(options.min_width, 0);
                assert_eq!(
                    (options.size.height, options.height, options.max_height),
                    (2, Some(2), 2)
                );
                Measurement::new(2, console.tab_size())
            }
        }
        impl Renderable for Child {
            fn render<'a>(&'a self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
                self.renders.set(self.renders.get() + 1);
                assert_eq!(options.min_width, options.max_width);
                assert_eq!(options.size.width, options.max_width);
                assert_eq!((options.size.height, options.height), (2, Some(2)));
                vec![Segment::styled("x", Style::new().bold())]
            }
        }

        let child = Child::default();
        let console = Console::builder().width(20).height(20).tab_size(4).build();
        let frame = Padding::new(Vec::new(), 1, 12).expand(false);
        let padded = frame.with_measurable(&child);
        for width in [20, 5] {
            let mut options = console.options().update_width(width).update_height(4);
            options.min_width = width;
            let expected = width.min(6);
            assert_eq!(
                padded.rich_measure(&console, &options),
                Measurement::new(4, expected)
            );
            let segments = Renderable::render(&padded, &console, &options);
            assert_eq!(
                segments.iter().find(|s| s.text == "x").unwrap().style,
                Some(Style::new().bold())
            );
            let lines = split_lines(segments.into_iter());
            assert_eq!(lines.len(), 4);
            assert!(lines.iter().all(|line| line_width(line) == expected));
        }
        assert_eq!((child.measures.get(), child.renders.get()), (4, 2));

        let mut options = console.options().update_width(10).update_height(4);
        options.min_width = 10;
        let padded = padded.expand(true);
        let lines = split_lines(Renderable::render(&padded, &console, &options).into_iter());
        assert!(lines.iter().all(|line| line_width(line) == 10));
        assert_eq!((child.measures.get(), child.renders.get()), (4, 3));
    }

    #[test]
    fn fitted_measured_padding_retains_zero_cell_blank_rows() {
        use crate::text::Text;
        let console = Console::builder().width(12).build();
        let padded = Padding::from_measurable(Text::new("\n\n"), (1, 0)).expand(false);
        let segments = Renderable::render(&padded, &console, &console.options());
        assert_eq!(line_text(&segments), "\n\n\n\n");
    }

    #[test]
    fn test_renderable_padding_fits_nested_panels_and_keeps_blank_lines() {
        use crate::renderables::Panel;

        let panel = Panel::from_text("A\n\nB").padding(0).expand(false);
        let padded = Padding::from_renderable(panel, (0, 1)).expand(false);
        let console = Console::builder().width(30).safe_box(true).build();
        let segments = Renderable::render(&padded, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, " +-+ \n |A| \n | | \n |B| \n +-+ ");
    }

    #[test]
    fn test_renderable_padding_does_not_clip_scrolling_output() {
        use crate::text::Text;

        let console = Console::builder().width(3).height(2).build();
        let padded = Padding::from_renderable(Text::new("a\nb\nc"), (0, 1));
        let segments = Renderable::render(&padded, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, " a \n b \n c ");
    }

    #[test]
    fn test_fitted_empty_padding_preserves_vertical_rows() {
        use crate::text::Text;

        let console = Console::builder().width(8).build();
        let padded = Padding::from_renderable(Text::new(""), (1, 0)).expand(false);
        for (options, expected) in [
            (console.options(), "\n\n"),
            (console.options().update_dimensions(8, 5), "\n\n\n\n\n"),
        ] {
            let segments = Renderable::render(&padded, &console, &options);
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            // Independent Python Rich 13.9.4 Padding(..., expand=False) output.
            assert_eq!(plain, expected);
        }
        assert_eq!(
            Renderable::render(&padded, &console, &console.options().update_width(0)),
            Vec::<Segment<'_>>::new()
        );
        assert_eq!(
            Renderable::render(&padded, &console, &console.options().update_height(0)),
            Vec::<Segment<'_>>::new()
        );
    }

    #[test]
    fn test_padding_respects_narrow_and_zero_viewports() {
        struct NeverRender;
        impl Renderable for NeverRender {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("no space is available for the child");
            }
        }
        let console = Console::new();
        let padded = Padding::from_renderable(NeverRender, (1, usize::MAX));
        let options = console.options().update_dimensions(1, 2);
        let segments = Renderable::render(&padded, &console, &options);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, " \n ");
        assert_eq!(
            Renderable::render(&padded, &console, &options.update_width(0)),
            Vec::<Segment<'_>>::new()
        );
        assert_eq!(
            Renderable::render(&padded, &console, &options.update_height(0)),
            Vec::<Segment<'_>>::new()
        );

        let fixed = Padding::new(vec![vec![Segment::new("界界", None)]], 2, 30);
        let segments = Renderable::render(&fixed, &console, &options);
        assert!(
            split_lines(segments.into_iter())
                .iter()
                .all(|line| line_length(line) <= 1)
        );
    }

    #[test]
    fn test_padding_measurement_includes_padding_and_parent_limit() {
        struct Measured;
        impl Renderable for Measured {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                vec![Segment::new("four", None)]
            }
        }
        impl RichMeasure for Measured {
            fn rich_measure(&self, _: &Console, _: &ConsoleOptions) -> Measurement {
                Measurement::new(2, 4)
            }
        }
        let console = Console::builder().width(8).build();
        let padded = Padding::from_renderable(Measured, (0, 2));
        assert_eq!(
            padded.rich_measure(&console, &console.options()),
            Measurement::new(6, 8)
        );
        assert_eq!(
            padded.rich_measure(&console, &console.options().update_width(3)),
            Measurement::exact(3)
        );
    }

    #[test]
    fn test_padding_all() {
        let pad = PaddingDimensions::all(2);
        assert_eq!(pad.top, 2);
        assert_eq!(pad.right, 2);
        assert_eq!(pad.bottom, 2);
        assert_eq!(pad.left, 2);
    }

    #[test]
    fn test_padding_symmetric() {
        let pad = PaddingDimensions::symmetric(1, 3);
        assert_eq!(pad.top, 1);
        assert_eq!(pad.right, 3);
        assert_eq!(pad.bottom, 1);
        assert_eq!(pad.left, 3);
    }

    #[test]
    fn test_padding_individual() {
        let pad = PaddingDimensions::new(1, 2, 3, 4);
        assert_eq!(pad.top, 1);
        assert_eq!(pad.right, 2);
        assert_eq!(pad.bottom, 3);
        assert_eq!(pad.left, 4);
    }

    #[test]
    fn test_padding_from_usize() {
        let pad: PaddingDimensions = 5.into();
        assert_eq!(pad, PaddingDimensions::all(5));
    }

    #[test]
    fn test_padding_from_tuple2() {
        let pad: PaddingDimensions = (1, 2).into();
        assert_eq!(pad, PaddingDimensions::symmetric(1, 2));
    }

    #[test]
    fn test_padding_from_tuple4() {
        let pad: PaddingDimensions = (1, 2, 3, 4).into();
        assert_eq!(pad, PaddingDimensions::new(1, 2, 3, 4));
    }

    #[test]
    fn test_horizontal_vertical() {
        let pad = PaddingDimensions::new(1, 2, 3, 4);
        assert_eq!(pad.horizontal(), 6); // 2 + 4
        assert_eq!(pad.vertical(), 4); // 1 + 3
    }

    #[test]
    fn test_indent() {
        let pad = indent(4);
        assert_eq!(pad.left, 4);
        assert_eq!(pad.right, 0);
        assert_eq!(pad.top, 0);
        assert_eq!(pad.bottom, 0);
    }

    #[test]
    fn test_padding_render() {
        let content = vec![vec![Segment::new("Hello", None)]];
        let padded = Padding::new(content, 1, 10);
        let lines = padded.render();

        // Should have 1 top + 1 content + 1 bottom = 3 lines
        assert_eq!(lines.len(), 3);
    }

    fn line_text(line: &[Segment<'_>]) -> String {
        line.iter().map(|seg| seg.text.as_ref()).collect::<String>()
    }

    fn line_width(line: &[Segment<'_>]) -> usize {
        line.iter().map(|seg| cell_len(&seg.text)).sum()
    }

    #[test]
    fn test_padding_left_right_expand() {
        let content = vec![vec![Segment::new("Hi", None)]];
        let padded = Padding::new(content, (0, 2, 0, 1), 6);
        let lines = padded.render();

        assert_eq!(lines.len(), 1);
        assert_eq!(line_width(&lines[0]), 6);
        assert_eq!(line_text(&lines[0]), " Hi   ");
    }

    #[test]
    fn test_padding_no_expand() {
        let content = vec![vec![Segment::new("Hi", None)]];
        let padded = Padding::new(content, (0, 2, 0, 1), 6).expand(false);
        let lines = padded.render();

        assert_eq!(lines.len(), 1);
        assert_eq!(line_width(&lines[0]), 5);
        assert_eq!(line_text(&lines[0]), " Hi  ");
    }

    #[test]
    fn test_padding_zero_noop() {
        let content = vec![vec![Segment::new("Hi", None)]];
        let padded = Padding::new(content.clone(), 0, 2).expand(false);
        let lines = padded.render();

        assert_eq!(lines.len(), 1);
        assert_eq!(line_text(&lines[0]), "Hi");
    }

    #[test]
    fn test_padding_nested_accumulates() {
        // Nested padding should add top/bottom lines additively
        // Inner: 1 content line + 1 top + 1 bottom = 3 lines
        // Outer: 3 content lines + 1 top + 1 bottom = 5 lines
        let content = vec![vec![Segment::new("Hi", None)]];
        let inner = Padding::new(content, 1, 4).render();
        let outer = Padding::new(inner, 1, 6).render();

        assert_eq!(outer.len(), 5);
        // Line 0: outer top padding
        // Line 1: inner top padding (wrapped with outer horizontal padding)
        // Line 2: content "Hi" (wrapped with both paddings)
        // Line 3: inner bottom padding (wrapped with outer horizontal padding)
        // Line 4: outer bottom padding
        assert_eq!(line_width(&outer[2]), 6);
        assert_eq!(line_text(&outer[2]), "  Hi  ");
    }
}
