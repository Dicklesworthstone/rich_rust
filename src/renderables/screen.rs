//! A renderable that repaints an entire rectangular viewport.

use super::Renderable;
use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::segment::Segment;
use crate::style::Style;

/// Fill the available terminal region with a child and a styled background.
///
/// The child receives the allocated width and height. Long rows and excess
/// rows are cropped, and unused cells (including empty rows) are filled with
/// spaces. Repainting this rectangle overwrites a previous, larger frame.
/// Use a [`Group`](super::Group) to place multiple children on one screen.
#[derive(Clone, Debug)]
pub struct Screen<R> {
    child: R,
    style: Option<Style>,
    application_mode: bool,
}

impl<R> Screen<R> {
    /// Fill a screen with an owned or borrowed renderable.
    #[must_use]
    pub const fn new(child: R) -> Self {
        Self {
            child,
            style: None,
            application_mode: false,
        }
    }

    /// Set the base style for all cells, including the background.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }

    /// Follow each inter-row line feed with a carriage return.
    ///
    /// This also returns the cursor to column zero in application terminals
    /// that have disabled normal newline translation.
    #[must_use]
    pub const fn application_mode(mut self, enabled: bool) -> Self {
        self.application_mode = enabled;
        self
    }
}

impl<R: Renderable> Screen<R> {
    pub(crate) fn render_frame(
        &self,
        console: &Console,
        options: &ConsoleOptions,
    ) -> Vec<Segment<'static>> {
        let width = options.max_width.min(options.size.width);
        let height = options
            .height
            .unwrap_or(options.size.height)
            .min(options.size.height)
            .min(options.max_height);
        if width == 0 || height == 0 || options.render_height() == 0 {
            return Vec::new();
        }
        let mut child_options = options.update_dimensions(width, height);
        child_options.min_width = width;
        let rows = console.render_lines(
            &self.child,
            &child_options,
            self.style.as_ref(),
            true,
            false,
        );
        let mut segments = Vec::new();
        for (index, row) in rows.into_iter().enumerate() {
            if index > 0 {
                segments.push(if self.application_mode {
                    Segment::plain("\n\r")
                } else {
                    Segment::line()
                });
            }
            segments.extend(row);
        }
        segments
    }
}

impl<R: Renderable> Renderable for Screen<R> {
    fn render(&self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'_>> {
        self.render_frame(console, options)
    }
}

impl<R: Renderable> RichMeasure for Screen<R> {
    fn rich_measure(&self, _console: &Console, options: &ConsoleOptions) -> Measurement {
        Measurement::exact(options.max_width.min(options.size.width))
    }
}
