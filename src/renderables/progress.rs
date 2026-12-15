//! Progress bars and a thread-safe, multi-task live progress display.
//!
//! This module provides progress bar components for displaying task progress
//! in the terminal with various styles and features.

use crate::console::{Console, ConsoleOptions};
use crate::filesize::{self, SizeUnit, binary, binary_speed, decimal, decimal_speed};
use crate::live::{Live, LiveOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::Renderable;
use crate::segment::Segment;
use crate::style::Style;
use crate::sync::lock_recover;
use crate::text::{OverflowMethod, Text};
use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

mod column;
mod text_column;
mod tracking;
pub use column::{
    BarColumn, ConfiguredColumn, DescriptionColumn, MofNCompleteColumn, ProgressColumn,
    SpinnerColumn, TaskFieldColumn, TaskProgressColumn, TimeElapsedColumn, TimeRemainingColumn,
};
pub use text_column::{TextColumn, TextColumnError};
pub use tracking::{ProgressIter, ProgressIterator, ProgressReader, ProgressWriter};

/// Resolve semantic defaults only at rendering time. An explicitly supplied
/// style, including an empty style, takes precedence over the active theme.
fn progress_style(
    explicit: Option<&Style>,
    console: Option<&Console>,
    name: &str,
    standalone: &str,
) -> Style {
    explicit.cloned().unwrap_or_else(|| {
        console.map_or_else(
            || Style::parse(standalone).unwrap_or_default(),
            |console| console.get_style(name),
        )
    })
}

fn progress_text(text: impl Into<String>, console: Option<&Console>, name: &str) -> Text {
    Text::styled(text, progress_style(None, console, name, "none"))
}

/// Bar style variants for the progress bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BarStyle {
    /// Standard ASCII bar using # and -
    Ascii,
    /// Unicode block characters (█▓░)
    #[default]
    Block,
    /// Line style (━╺)
    Line,
    /// Dots style (●○)
    Dots,
    /// Shaded gradient style (█▇▆▅▄▃▂▁░)
    Gradient,
}

impl BarStyle {
    /// Get the completed character for this style.
    #[must_use]
    pub const fn completed_char(&self) -> &'static str {
        match self {
            Self::Ascii => "#",
            Self::Block => "\u{2588}",    // █
            Self::Line => "\u{2501}",     // ━
            Self::Dots => "\u{25CF}",     // ●
            Self::Gradient => "\u{2588}", // █
        }
    }

    /// Get the remaining character for this style.
    #[must_use]
    pub const fn remaining_char(&self) -> &'static str {
        match self {
            Self::Ascii => "-",
            Self::Block => "\u{2591}",    // ░
            Self::Line => "\u{2501}",     // ━
            Self::Dots => "\u{25CB}",     // ○
            Self::Gradient => "\u{2591}", // ░
        }
    }

    /// Get the pulse character for this style (edge of completion).
    #[must_use]
    pub const fn pulse_char(&self) -> &'static str {
        match self {
            Self::Ascii => ">",
            Self::Block => "\u{2593}",    // ▓
            Self::Line => "\u{257A}",     // ╺
            Self::Dots => "\u{25CF}",     // ●
            Self::Gradient => "\u{2593}", // ▓
        }
    }
}

/// Spinner animation frames.
#[derive(Debug, Clone)]
pub struct Spinner {
    /// Animation frames.
    frames: Arc<[Cow<'static, str>]>,
    /// Current frame index.
    frame_index: usize,
    /// Style for the spinner.
    style: Option<Style>,
    /// Duration of each frame at normal speed.
    interval: Duration,
    /// Animation speed multiplier; zero freezes the current frame.
    speed: f64,
    /// Shared time origin for cloned renderable animations.
    started: Instant,
}

/// A requested spinner name is not in the built-in catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpinnerError {
    /// Names are case-sensitive; use [`Spinner::names`] to discover the catalog.
    UnknownName(String),
}

impl fmt::Display for SpinnerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownName(name) => write!(formatter, "no spinner called {name:?}"),
        }
    }
}

impl std::error::Error for SpinnerError {}

impl Default for Spinner {
    fn default() -> Self {
        Self::dots()
    }
}

impl Spinner {
    /// Create one of the 73 named animations from Python Rich 13.9.4.
    ///
    /// Names, complete Unicode frames (including spaces), and frame intervals
    /// match that catalog. Names are case-sensitive. The existing convenience
    /// constructors retain their own frames and default timing; for example,
    /// `named("line")` is the catalog's 130ms ASCII animation, while [`Self::line`]
    /// is the established 80ms horizontal-line animation.
    ///
    /// ```
    /// use rich_rust::renderables::Spinner;
    /// use std::time::Duration;
    ///
    /// let spinner: Spinner = "earth".parse()?;
    /// assert_eq!(spinner.frame_at(Duration::ZERO), "🌍 ");
    /// assert_eq!(spinner.frame_at(Duration::from_millis(180)), "🌎 ");
    /// # Ok::<(), rich_rust::renderables::progress::SpinnerError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// Returns [`SpinnerError::UnknownName`] for an unrecognized name.
    pub fn named(name: &str) -> Result<Self, SpinnerError> {
        let index = NAMED_SPINNERS
            .binary_search_by_key(&name, |entry| entry.0)
            .map_err(|_| SpinnerError::UnknownName(name.to_owned()))?;
        let (_, interval, frames) = NAMED_SPINNERS[index];
        Ok(Self::with_frames(frames.to_frames()).interval(Duration::from_millis(interval)))
    }

    /// Discover every built-in name in ascending, case-sensitive order.
    pub fn names() -> impl ExactSizeIterator<Item = &'static str> + DoubleEndedIterator + Clone {
        NAMED_SPINNERS.iter().map(|entry| entry.0)
    }

    /// Create a dots spinner (⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏).
    #[must_use]
    pub fn dots() -> Self {
        Self::custom(vec!["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"])
    }

    /// Create a line spinner (⎺⎻⎼⎽⎼⎻).
    #[must_use]
    pub fn line() -> Self {
        Self::custom(vec!["⎺", "⎻", "⎼", "⎽", "⎼", "⎻"])
    }

    /// Create a simple spinner (|/-\).
    #[must_use]
    pub fn simple() -> Self {
        Self::custom(vec!["|", "/", "-", "\\"])
    }

    /// Create a bouncing ball spinner (⠁⠂⠄⠂).
    #[must_use]
    pub fn bounce() -> Self {
        Self::custom(vec!["⠁", "⠂", "⠄", "⠂"])
    }

    /// Create a growing dots spinner (⣾⣽⣻⢿⡿⣟⣯⣷).
    #[must_use]
    pub fn growing() -> Self {
        Self::custom(vec!["⣾", "⣽", "⣻", "⢿", "⡿", "⣟", "⣯", "⣷"])
    }

    /// Create a moon phase spinner (🌑🌒🌓🌔🌕🌖🌗🌘).
    #[must_use]
    pub fn moon() -> Self {
        Self::custom(vec!["🌑", "🌒", "🌓", "🌔", "🌕", "🌖", "🌗", "🌘"])
    }

    /// Create a clock spinner (🕐🕑🕒🕓🕔🕕🕖🕗🕘🕙🕚🕛).
    #[must_use]
    pub fn clock() -> Self {
        Self::custom(vec![
            "🕐", "🕑", "🕒", "🕓", "🕔", "🕕", "🕖", "🕗", "🕘", "🕙", "🕚", "🕛",
        ])
    }

    /// Create a spinner from custom frames.
    ///
    /// Static frames are borrowed. Use [`Self::custom_owned`] for strings read
    /// from configuration or constructed at runtime. An empty list renders one
    /// space. Custom animations use an 80ms frame interval by default.
    #[must_use]
    pub fn custom(frames: Vec<&'static str>) -> Self {
        Self::with_frames(frames.into_iter().map(Cow::Borrowed).collect())
    }

    /// Create a spinner that owns runtime-defined frames without leaking them.
    ///
    /// Each string is one complete frame, so combining marks, emoji sequences,
    /// and padding remain intact. Cloning a spinner shares its frame storage.
    /// As with [`Self::custom`], an empty list renders one space and the default
    /// frame interval is 80ms.
    #[must_use]
    pub fn custom_owned(frames: Vec<String>) -> Self {
        Self::with_frames(frames.into_iter().map(Cow::Owned).collect())
    }

    fn with_frames(frames: Vec<Cow<'static, str>>) -> Self {
        Self {
            frames: frames.into(),
            frame_index: 0,
            style: None,
            interval: Duration::from_millis(80),
            speed: 1.0,
            started: Instant::now(),
        }
    }

    /// Set the spinner style.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }

    /// Set the duration of each frame at normal speed (80ms by default).
    /// A zero duration uses 1ms. This does not change a Live display's refresh rate.
    #[must_use]
    pub fn interval(mut self, interval: Duration) -> Self {
        self.interval = if interval.is_zero() {
            Duration::from_millis(1)
        } else {
            interval
        };
        self
    }

    /// Set the animation speed multiplier. Zero freezes the current frame;
    /// negative or non-finite values select normal speed (1.0).
    #[must_use]
    pub fn speed(mut self, speed: f64) -> Self {
        self.speed = if speed.is_finite() && speed >= 0.0 {
            speed
        } else {
            1.0
        };
        self
    }

    /// Select a frame from elapsed animation time without mutating the spinner.
    /// Repeated renders at the same time return the same frame. Manually
    /// advancing the spinner changes the starting frame of the animation.
    /// The returned string borrows this spinner; use [`Self::render_at`] when a
    /// frame must outlive it.
    #[must_use]
    pub fn frame_at(&self, elapsed: Duration) -> &str {
        self.frames
            .get(self.frame_index_at(elapsed))
            .map_or(" ", |frame| frame.as_ref())
    }

    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    fn frame_index_at(&self, elapsed: Duration) -> usize {
        if self.frames.is_empty() || self.speed == 0.0 {
            return self.frame_index;
        }
        let offset = if self.speed.to_bits() == 1.0_f64.to_bits() {
            // Keep long-running clocks exact at normal speed, without a float
            // conversion or an overflowing multiplication of elapsed ticks.
            let ticks = elapsed.as_nanos() / self.interval.as_nanos();
            usize::try_from(ticks % self.frames.len() as u128).unwrap_or(0)
        } else {
            let ticks = elapsed.as_nanos() as f64 / self.interval.as_nanos() as f64 * self.speed;
            let frame = if ticks.is_finite() {
                // Dividing by a rounded fractional cycle first can place an
                // exact frame boundary on the preceding frame (e.g. 3x speed).
                ticks.rem_euclid(self.frames.len() as f64)
            } else {
                // Only extreme speed/duration products need reduction before
                // multiplication to avoid overflow to infinity.
                let cycle = self.interval.as_nanos() as f64 * self.frames.len() as f64 / self.speed;
                let phase = (elapsed.as_nanos() as f64).rem_euclid(cycle) / cycle;
                phase * self.frames.len() as f64
            };
            frame as usize % self.frames.len()
        };
        (self.frame_index + offset) % self.frames.len()
    }

    /// Render a frame for caller-controlled elapsed time, retaining its style.
    #[must_use]
    pub fn render_at(&self, elapsed: Duration) -> Segment<'static> {
        self.render_at_with_style(elapsed, Style::new())
    }

    pub(crate) fn render_at_with_style(
        &self,
        elapsed: Duration,
        fallback: Style,
    ) -> Segment<'static> {
        Segment::new(
            self.frames
                .get(self.frame_index_at(elapsed))
                .cloned()
                .unwrap_or(Cow::Borrowed(" ")),
            Some(self.style.clone().unwrap_or(fallback)),
        )
    }

    /// Advance to the next frame and return the current frame.
    /// The returned string borrows this spinner, including for owned frames.
    pub fn next_frame(&mut self) -> &str {
        if self.frames.is_empty() {
            return " ";
        }
        let index = self.frame_index;
        self.frame_index = (self.frame_index + 1) % self.frames.len();
        self.frames[index].as_ref()
    }

    /// Get the current frame without advancing.
    /// The returned string borrows this spinner; [`Self::render`] returns a
    /// segment that remains valid after the spinner is dropped.
    #[must_use]
    pub fn current_frame(&self) -> &str {
        if self.frames.is_empty() {
            return " ";
        }
        self.frames[self.frame_index].as_ref()
    }

    /// Render the current spinner frame as a segment.
    #[must_use]
    pub fn render(&self) -> Segment<'static> {
        Segment::new(
            self.frames
                .get(self.frame_index)
                .cloned()
                .unwrap_or(Cow::Borrowed(" ")),
            Some(self.style.clone().unwrap_or_default()),
        )
    }
}

impl std::str::FromStr for Spinner {
    type Err = SpinnerError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::named(name)
    }
}

/// A spinner can be composed directly into Live, panels, tables, or layouts.
/// Its renderable clock starts at construction and is retained by clones.
impl Renderable for Spinner {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let frame = self.render_at(self.started.elapsed());
        let text = Text::styled(frame.text.as_ref(), frame.style.unwrap_or_default());
        <Text as Renderable>::render(&text, console, options)
            .into_iter()
            .map(Segment::into_owned)
            .collect()
    }
}

impl RichMeasure for Spinner {
    fn rich_measure(&self, _console: &Console, options: &ConsoleOptions) -> Measurement {
        // Reserve the widest frame so animation does not change column sizes.
        let width = self
            .frames
            .iter()
            .map(|frame| Text::new(frame.as_ref()).natural_width())
            .max()
            .unwrap_or(1);
        Measurement::exact(width).with_maximum(options.max_width)
    }
}

#[derive(Clone, Copy)]
enum SpinnerFrameSet {
    Characters(&'static str),
    Frames(&'static [&'static str]),
}

impl SpinnerFrameSet {
    fn to_frames(self) -> Vec<Cow<'static, str>> {
        match self {
            Self::Characters(frames) => frames
                .char_indices()
                .map(|(index, character)| {
                    Cow::Borrowed(&frames[index..index + character.len_utf8()])
                })
                .collect(),
            Self::Frames(frames) => frames.iter().copied().map(Cow::Borrowed).collect(),
        }
    }
}

type NamedSpinner = (&'static str, u64, SpinnerFrameSet);

// Catalog data from Python Rich 13.9.4:
// https://github.com/Textualize/rich/blob/v13.9.4/rich/_spinners.py
// Source blob: d0bb1fe751677f0ee83fc6bb876ed72443fdcde7
// Each entry retains the upstream name, interval in milliseconds, and frames.
// Character strings are split on Unicode scalar boundaries, as in Python;
// explicit frame lists retain their complete strings and trailing spaces.
//
// Original cli-spinners data is distributed under the MIT License:
// Copyright (c) Sindre Sorhus <sindresorhus@gmail.com> (sindresorhus.com)
// Copyright (c) 2020 Will McGugan
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
const NAMED_SPINNERS: &[NamedSpinner] = {
    use SpinnerFrameSet::{Characters, Frames};
    &[
        (
            "aesthetic",
            80,
            Frames(&[
                "▰▱▱▱▱▱▱",
                "▰▰▱▱▱▱▱",
                "▰▰▰▱▱▱▱",
                "▰▰▰▰▱▱▱",
                "▰▰▰▰▰▱▱",
                "▰▰▰▰▰▰▱",
                "▰▰▰▰▰▰▰",
                "▰▱▱▱▱▱▱",
            ]),
        ),
        ("arc", 100, Characters("◜◠◝◞◡◟")),
        ("arrow", 100, Characters("←↖↑↗→↘↓↙")),
        (
            "arrow2",
            80,
            Frames(&["⬆️ ", "↗️ ", "➡️ ", "↘️ ", "⬇️ ", "↙️ ", "⬅️ ", "↖️ "]),
        ),
        (
            "arrow3",
            120,
            Frames(&["▹▹▹▹▹", "▸▹▹▹▹", "▹▸▹▹▹", "▹▹▸▹▹", "▹▹▹▸▹", "▹▹▹▹▸"]),
        ),
        ("balloon", 140, Characters(" .oO@* ")),
        ("balloon2", 120, Characters(".oO°Oo.")),
        (
            "betaWave",
            80,
            Frames(&[
                "ρββββββ",
                "βρβββββ",
                "ββρββββ",
                "βββρβββ",
                "ββββρββ",
                "βββββρβ",
                "ββββββρ",
            ]),
        ),
        ("bounce", 120, Characters("⠁⠂⠄⠂")),
        (
            "bouncingBall",
            80,
            Frames(&[
                "( ●    )",
                "(  ●   )",
                "(   ●  )",
                "(    ● )",
                "(     ●)",
                "(    ● )",
                "(   ●  )",
                "(  ●   )",
                "( ●    )",
                "(●     )",
            ]),
        ),
        (
            "bouncingBar",
            80,
            Frames(&[
                "[    ]", "[=   ]", "[==  ]", "[=== ]", "[ ===]", "[  ==]", "[   =]", "[    ]",
                "[   =]", "[  ==]", "[ ===]", "[====]", "[=== ]", "[==  ]", "[=   ]",
            ]),
        ),
        ("boxBounce", 120, Characters("▖▘▝▗")),
        ("boxBounce2", 100, Characters("▌▀▐▄")),
        ("christmas", 400, Characters("🌲🎄")),
        ("circle", 120, Characters("◡⊙◠")),
        ("circleHalves", 50, Characters("◐◓◑◒")),
        ("circleQuarters", 120, Characters("◴◷◶◵")),
        (
            "clock",
            100,
            Frames(&[
                "🕛 ", "🕐 ", "🕑 ", "🕒 ", "🕓 ", "🕔 ", "🕕 ", "🕖 ", "🕗 ", "🕘 ", "🕙 ", "🕚 ",
            ]),
        ),
        ("dots", 80, Characters("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏")),
        ("dots10", 80, Characters("⢄⢂⢁⡁⡈⡐⡠")),
        ("dots11", 100, Characters("⠁⠂⠄⡀⢀⠠⠐⠈")),
        (
            "dots12",
            80,
            Frames(&[
                "⢀⠀", "⡀⠀", "⠄⠀", "⢂⠀", "⡂⠀", "⠅⠀", "⢃⠀", "⡃⠀", "⠍⠀", "⢋⠀", "⡋⠀", "⠍⠁", "⢋⠁", "⡋⠁",
                "⠍⠉", "⠋⠉", "⠋⠉", "⠉⠙", "⠉⠙", "⠉⠩", "⠈⢙", "⠈⡙", "⢈⠩", "⡀⢙", "⠄⡙", "⢂⠩", "⡂⢘", "⠅⡘",
                "⢃⠨", "⡃⢐", "⠍⡐", "⢋⠠", "⡋⢀", "⠍⡁", "⢋⠁", "⡋⠁", "⠍⠉", "⠋⠉", "⠋⠉", "⠉⠙", "⠉⠙", "⠉⠩",
                "⠈⢙", "⠈⡙", "⠈⠩", "⠀⢙", "⠀⡙", "⠀⠩", "⠀⢘", "⠀⡘", "⠀⠨", "⠀⢐", "⠀⡐", "⠀⠠", "⠀⢀", "⠀⡀",
            ]),
        ),
        ("dots2", 80, Characters("⣾⣽⣻⢿⡿⣟⣯⣷")),
        ("dots3", 80, Characters("⠋⠙⠚⠞⠖⠦⠴⠲⠳⠓")),
        ("dots4", 80, Characters("⠄⠆⠇⠋⠙⠸⠰⠠⠰⠸⠙⠋⠇⠆")),
        ("dots5", 80, Characters("⠋⠙⠚⠒⠂⠂⠒⠲⠴⠦⠖⠒⠐⠐⠒⠓⠋")),
        ("dots6", 80, Characters("⠁⠉⠙⠚⠒⠂⠂⠒⠲⠴⠤⠄⠄⠤⠴⠲⠒⠂⠂⠒⠚⠙⠉⠁")),
        ("dots7", 80, Characters("⠈⠉⠋⠓⠒⠐⠐⠒⠖⠦⠤⠠⠠⠤⠦⠖⠒⠐⠐⠒⠓⠋⠉⠈")),
        ("dots8", 80, Characters("⠁⠁⠉⠙⠚⠒⠂⠂⠒⠲⠴⠤⠄⠄⠤⠠⠠⠤⠦⠖⠒⠐⠐⠒⠓⠋⠉⠈⠈")),
        (
            "dots8Bit",
            80,
            Characters(concat!(
                "⠀⠁⠂⠃⠄⠅⠆⠇⡀⡁⡂⡃⡄⡅⡆⡇⠈⠉⠊⠋⠌⠍⠎⠏⡈⡉⡊⡋⡌⡍⡎⡏⠐⠑⠒⠓⠔⠕⠖⠗⡐⡑⡒⡓⡔⡕⡖⡗⠘⠙⠚⠛⠜⠝⠞⠟⡘⡙",
                "⡚⡛⡜⡝⡞⡟⠠⠡⠢⠣⠤⠥⠦⠧⡠⡡⡢⡣⡤⡥⡦⡧⠨⠩⠪⠫⠬⠭⠮⠯⡨⡩⡪⡫⡬⡭⡮⡯⠰⠱⠲⠳⠴⠵⠶⠷⡰⡱⡲⡳⡴⡵⡶⡷⠸⠹⠺⠻",
                "⠼⠽⠾⠿⡸⡹⡺⡻⡼⡽⡾⡿⢀⢁⢂⢃⢄⢅⢆⢇⣀⣁⣂⣃⣄⣅⣆⣇⢈⢉⢊⢋⢌⢍⢎⢏⣈⣉⣊⣋⣌⣍⣎⣏⢐⢑⢒⢓⢔⢕⢖⢗⣐⣑⣒⣓⣔⣕",
                "⣖⣗⢘⢙⢚⢛⢜⢝⢞⢟⣘⣙⣚⣛⣜⣝⣞⣟⢠⢡⢢⢣⢤⢥⢦⢧⣠⣡⣢⣣⣤⣥⣦⣧⢨⢩⢪⢫⢬⢭⢮⢯⣨⣩⣪⣫⣬⣭⣮⣯⢰⢱⢲⢳⢴⢵⢶⢷",
                "⣰⣱⣲⣳⣴⣵⣶⣷⢸⢹⢺⢻⢼⢽⢾⢿⣸⣹⣺⣻⣼⣽⣾⣿",
            )),
        ),
        ("dots9", 80, Characters("⢹⢺⢼⣸⣇⡧⡗⡏")),
        ("dqpb", 100, Characters("dqpb")),
        ("earth", 180, Frames(&["🌍 ", "🌎 ", "🌏 "])),
        ("flip", 70, Characters("___-``'´-___")),
        (
            "grenade",
            80,
            Frames(&[
                "،   ", "′   ", " ´ ", " ‾ ", "  ⸌", "  ⸊", "  |", "  ⁎", "  ⁕", " ෴ ", "  ⁓",
                "   ", "   ", "   ",
            ]),
        ),
        ("growHorizontal", 120, Characters("▏▎▍▌▋▊▉▊▋▌▍▎")),
        ("growVertical", 120, Characters("▁▃▄▅▆▇▆▅▄▃")),
        ("hamburger", 100, Characters("☱☲☴")),
        ("hearts", 100, Frames(&["💛 ", "💙 ", "💜 ", "💚 ", "❤️ "])),
        ("layer", 150, Characters("-=≡")),
        ("line", 130, Frames(&["-", "\\", "|", "/"])),
        ("line2", 100, Characters("⠂-–—–-")),
        (
            "material",
            17,
            Frames(&[
                "█▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁",
                "██▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁",
                "███▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁",
                "████▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁",
                "██████▁▁▁▁▁▁▁▁▁▁▁▁▁▁",
                "██████▁▁▁▁▁▁▁▁▁▁▁▁▁▁",
                "███████▁▁▁▁▁▁▁▁▁▁▁▁▁",
                "████████▁▁▁▁▁▁▁▁▁▁▁▁",
                "█████████▁▁▁▁▁▁▁▁▁▁▁",
                "█████████▁▁▁▁▁▁▁▁▁▁▁",
                "██████████▁▁▁▁▁▁▁▁▁▁",
                "███████████▁▁▁▁▁▁▁▁▁",
                "█████████████▁▁▁▁▁▁▁",
                "██████████████▁▁▁▁▁▁",
                "██████████████▁▁▁▁▁▁",
                "▁██████████████▁▁▁▁▁",
                "▁██████████████▁▁▁▁▁",
                "▁██████████████▁▁▁▁▁",
                "▁▁██████████████▁▁▁▁",
                "▁▁▁██████████████▁▁▁",
                "▁▁▁▁█████████████▁▁▁",
                "▁▁▁▁██████████████▁▁",
                "▁▁▁▁██████████████▁▁",
                "▁▁▁▁▁██████████████▁",
                "▁▁▁▁▁██████████████▁",
                "▁▁▁▁▁██████████████▁",
                "▁▁▁▁▁▁██████████████",
                "▁▁▁▁▁▁██████████████",
                "▁▁▁▁▁▁▁█████████████",
                "▁▁▁▁▁▁▁█████████████",
                "▁▁▁▁▁▁▁▁████████████",
                "▁▁▁▁▁▁▁▁████████████",
                "▁▁▁▁▁▁▁▁▁███████████",
                "▁▁▁▁▁▁▁▁▁███████████",
                "▁▁▁▁▁▁▁▁▁▁██████████",
                "▁▁▁▁▁▁▁▁▁▁██████████",
                "▁▁▁▁▁▁▁▁▁▁▁▁████████",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁███████",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁██████",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁█████",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁█████",
                "█▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁████",
                "██▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁███",
                "██▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁███",
                "███▁▁▁▁▁▁▁▁▁▁▁▁▁▁███",
                "████▁▁▁▁▁▁▁▁▁▁▁▁▁▁██",
                "█████▁▁▁▁▁▁▁▁▁▁▁▁▁▁█",
                "█████▁▁▁▁▁▁▁▁▁▁▁▁▁▁█",
                "██████▁▁▁▁▁▁▁▁▁▁▁▁▁█",
                "████████▁▁▁▁▁▁▁▁▁▁▁▁",
                "█████████▁▁▁▁▁▁▁▁▁▁▁",
                "█████████▁▁▁▁▁▁▁▁▁▁▁",
                "█████████▁▁▁▁▁▁▁▁▁▁▁",
                "█████████▁▁▁▁▁▁▁▁▁▁▁",
                "███████████▁▁▁▁▁▁▁▁▁",
                "████████████▁▁▁▁▁▁▁▁",
                "████████████▁▁▁▁▁▁▁▁",
                "██████████████▁▁▁▁▁▁",
                "██████████████▁▁▁▁▁▁",
                "▁██████████████▁▁▁▁▁",
                "▁██████████████▁▁▁▁▁",
                "▁▁▁█████████████▁▁▁▁",
                "▁▁▁▁▁████████████▁▁▁",
                "▁▁▁▁▁████████████▁▁▁",
                "▁▁▁▁▁▁███████████▁▁▁",
                "▁▁▁▁▁▁▁▁█████████▁▁▁",
                "▁▁▁▁▁▁▁▁█████████▁▁▁",
                "▁▁▁▁▁▁▁▁▁█████████▁▁",
                "▁▁▁▁▁▁▁▁▁█████████▁▁",
                "▁▁▁▁▁▁▁▁▁▁█████████▁",
                "▁▁▁▁▁▁▁▁▁▁▁████████▁",
                "▁▁▁▁▁▁▁▁▁▁▁████████▁",
                "▁▁▁▁▁▁▁▁▁▁▁▁███████▁",
                "▁▁▁▁▁▁▁▁▁▁▁▁███████▁",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁███████",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁███████",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁█████",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁████",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁████",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁████",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁███",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁███",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁██",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁██",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁██",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁█",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁█",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁█",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁",
                "▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁",
            ]),
        ),
        ("monkey", 300, Frames(&["🙈 ", "🙈 ", "🙉 ", "🙊 "])),
        (
            "moon",
            80,
            Frames(&["🌑 ", "🌒 ", "🌓 ", "🌔 ", "🌕 ", "🌖 ", "🌗 ", "🌘 "]),
        ),
        ("noise", 100, Characters("▓▒░")),
        ("pipe", 100, Characters("┤┘┴└├┌┬┐")),
        ("point", 125, Frames(&["∙∙∙", "●∙∙", "∙●∙", "∙∙●", "∙∙∙"])),
        (
            "pong",
            80,
            Frames(&[
                "▐⠂       ▌",
                "▐⠈       ▌",
                "▐ ⠂      ▌",
                "▐ ⠠      ▌",
                "▐  ⡀     ▌",
                "▐  ⠠     ▌",
                "▐   ⠂    ▌",
                "▐   ⠈    ▌",
                "▐    ⠂   ▌",
                "▐    ⠠   ▌",
                "▐     ⡀  ▌",
                "▐     ⠠  ▌",
                "▐      ⠂ ▌",
                "▐      ⠈ ▌",
                "▐       ⠂▌",
                "▐       ⠠▌",
                "▐       ⡀▌",
                "▐      ⠠ ▌",
                "▐      ⠂ ▌",
                "▐     ⠈  ▌",
                "▐     ⠂  ▌",
                "▐    ⠠   ▌",
                "▐    ⡀   ▌",
                "▐   ⠠    ▌",
                "▐   ⠂    ▌",
                "▐  ⠈     ▌",
                "▐  ⠂     ▌",
                "▐ ⠠      ▌",
                "▐ ⡀      ▌",
                "▐⠠       ▌",
            ]),
        ),
        ("runner", 140, Frames(&["🚶 ", "🏃 "])),
        (
            "shark",
            120,
            Frames(&[
                "▐|\\____________▌",
                "▐_|\\___________▌",
                "▐__|\\__________▌",
                "▐___|\\_________▌",
                "▐____|\\________▌",
                "▐_____|\\_______▌",
                "▐______|\\______▌",
                "▐_______|\\_____▌",
                "▐________|\\____▌",
                "▐_________|\\___▌",
                "▐__________|\\__▌",
                "▐___________|\\_▌",
                "▐____________|\\▌",
                "▐____________/|▌",
                "▐___________/|_▌",
                "▐__________/|__▌",
                "▐_________/|___▌",
                "▐________/|____▌",
                "▐_______/|_____▌",
                "▐______/|______▌",
                "▐_____/|_______▌",
                "▐____/|________▌",
                "▐___/|_________▌",
                "▐__/|__________▌",
                "▐_/|___________▌",
                "▐/|____________▌",
            ]),
        ),
        ("simpleDots", 400, Frames(&[".  ", ".. ", "...", "   "])),
        (
            "simpleDotsScrolling",
            200,
            Frames(&[".  ", ".. ", "...", " ..", "  .", "   "]),
        ),
        ("smiley", 200, Frames(&["😄 ", "😝 "])),
        ("squareCorners", 180, Characters("◰◳◲◱")),
        ("squish", 100, Characters("╫╪")),
        ("star", 70, Characters("✶✸✹✺✹✷")),
        ("star2", 80, Characters("+x*")),
        ("toggle", 250, Characters("⊶⊷")),
        ("toggle10", 100, Characters("㊂㊀㊁")),
        ("toggle11", 50, Characters("⧇⧆")),
        ("toggle12", 120, Characters("☗☖")),
        ("toggle13", 80, Characters("=*-")),
        ("toggle2", 80, Characters("▫▪")),
        ("toggle3", 120, Characters("□■")),
        ("toggle4", 100, Characters("■□▪▫")),
        ("toggle5", 100, Characters("▮▯")),
        ("toggle6", 300, Characters("ဝ၀")),
        ("toggle7", 80, Characters("⦾⦿")),
        ("toggle8", 100, Characters("◍◌")),
        ("toggle9", 100, Characters("◉◎")),
        ("triangle", 50, Characters("◢◣◤◥")),
        (
            "weather",
            100,
            Frames(&[
                "☀️ ", "☀️ ", "☀️ ", "🌤 ", "⛅️ ", "🌥 ", "☁️ ", "🌧 ", "🌨 ", "🌧 ", "🌨 ", "🌧 ", "🌨 ",
                "⛈ ", "🌨 ", "🌧 ", "🌨 ", "☁️ ", "🌥 ", "⛅️ ", "🌤 ", "☀️ ", "☀️ ",
            ]),
        ),
    ]
};

/// A progress bar with percentage, ETA, and customizable appearance.
#[derive(Debug, Clone)]
pub struct ProgressBar {
    /// Current progress (0.0 - 1.0).
    completed: f64,
    /// Total expected count (for ETA calculation).
    total: Option<u64>,
    /// Current count (for ETA calculation).
    current: u64,
    /// Bar width in cells.
    width: usize,
    /// Bar style.
    bar_style: BarStyle,
    /// Style for completed portion.
    completed_style: Option<Style>,
    /// Style for remaining portion.
    remaining_style: Option<Style>,
    /// Style for the pulse character.
    pulse_style: Option<Style>,
    /// Show percentage.
    show_percentage: bool,
    /// Show ETA.
    show_eta: bool,
    /// Show elapsed time.
    show_elapsed: bool,
    /// Show speed (items/sec).
    show_speed: bool,
    /// Task description.
    description: Option<Text>,
    /// Start time for ETA calculation.
    start_time: Option<Instant>,
    /// Whether to show brackets around the bar.
    show_brackets: bool,
    /// Finished message (replaces bar when complete).
    finished_message: Option<String>,
    /// Whether the task is complete.
    is_finished: bool,
    /// Total bytes for file transfer (optional).
    total_bytes: Option<u64>,
    /// Bytes transferred so far.
    transferred_bytes: u64,
    /// Show file size (current/total).
    show_file_size: bool,
    /// Show transfer speed (bytes/sec).
    show_transfer_speed: bool,
    /// Use binary (1024-based) units for file sizes, or decimal (1000-based).
    use_binary_units: bool,
}

impl Default for ProgressBar {
    fn default() -> Self {
        Self {
            completed: 0.0,
            total: None,
            current: 0,
            width: 40,
            bar_style: BarStyle::default(),
            completed_style: None,
            remaining_style: None,
            pulse_style: None,
            show_percentage: true,
            show_eta: false,
            show_elapsed: false,
            show_speed: false,
            description: None,
            start_time: None,
            show_brackets: true,
            finished_message: None,
            is_finished: false,
            total_bytes: None,
            transferred_bytes: 0,
            show_file_size: false,
            show_transfer_speed: false,
            use_binary_units: false,
        }
    }
}

impl ProgressBar {
    /// Create a new progress bar.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a progress bar with a known total.
    /// A zero total is already complete.
    #[must_use]
    pub fn with_total(total: u64) -> Self {
        let mut bar = Self {
            total: Some(total),
            show_eta: true,
            start_time: Some(Instant::now()),
            ..Self::default()
        };
        bar.update(0);
        bar
    }

    /// Set the bar width.
    #[must_use]
    pub fn width(mut self, width: usize) -> Self {
        self.width = width;
        self
    }

    /// Set the bar style.
    #[must_use]
    pub fn bar_style(mut self, style: BarStyle) -> Self {
        self.bar_style = style;
        self
    }

    /// Set the completed portion style, overriding the active Console theme.
    #[must_use]
    pub fn completed_style(mut self, style: Style) -> Self {
        self.completed_style = Some(style);
        self
    }

    /// Set the remaining portion style, overriding the active Console theme.
    #[must_use]
    pub fn remaining_style(mut self, style: Style) -> Self {
        self.remaining_style = Some(style);
        self
    }

    /// Set the pulse character style, overriding the active Console theme.
    #[must_use]
    pub fn pulse_style(mut self, style: Style) -> Self {
        self.pulse_style = Some(style);
        self
    }

    /// Set whether to show percentage.
    #[must_use]
    pub fn show_percentage(mut self, show: bool) -> Self {
        self.show_percentage = show;
        self
    }

    /// Set whether to show ETA.
    #[must_use]
    pub fn show_eta(mut self, show: bool) -> Self {
        self.show_eta = show;
        if show && self.start_time.is_none() {
            self.start_time = Some(Instant::now());
        }
        self
    }

    /// Set whether to show elapsed time.
    #[must_use]
    pub fn show_elapsed(mut self, show: bool) -> Self {
        self.show_elapsed = show;
        if show && self.start_time.is_none() {
            self.start_time = Some(Instant::now());
        }
        self
    }

    /// Set whether to show speed.
    #[must_use]
    pub fn show_speed(mut self, show: bool) -> Self {
        self.show_speed = show;
        if show && self.start_time.is_none() {
            self.start_time = Some(Instant::now());
        }
        self
    }

    /// Set the task description.
    ///
    /// Passing a `&str` uses `Text::new()` and does **NOT** parse markup.
    /// For styled descriptions, pass a pre-styled `Text` (e.g. from
    /// [`crate::markup::render_or_plain`]).
    #[must_use]
    pub fn description(mut self, desc: impl Into<Text>) -> Self {
        self.description = Some(desc.into());
        self
    }

    /// Set whether to show brackets around the bar.
    #[must_use]
    pub fn show_brackets(mut self, show: bool) -> Self {
        self.show_brackets = show;
        self
    }

    /// Set the finished message.
    ///
    /// This takes a plain string and does **NOT** parse markup.
    #[must_use]
    pub fn finished_message(mut self, msg: impl Into<String>) -> Self {
        self.finished_message = Some(msg.into());
        self
    }

    /// Update progress directly (0.0 - 1.0).
    ///
    /// Values outside this range are clamped; NaN is treated as zero.
    /// Updating below completion clears the finished state.
    pub fn set_progress(&mut self, progress: f64) {
        self.completed = if progress.is_nan() {
            0.0
        } else {
            progress.clamp(0.0, 1.0)
        };
        self.is_finished = self.completed >= 1.0;
    }

    /// Update progress with current/total counts.
    ///
    /// Updating below the known total clears the finished state.
    /// Count and byte update methods refer to the same completed work, so this
    /// also updates the byte count if file-transfer metrics are displayed.
    pub fn update(&mut self, current: u64) {
        self.current = current;
        self.transferred_bytes = current;
        self.set_count_progress(current, self.total);
    }

    fn set_count_progress(&mut self, current: u64, total: Option<u64>) {
        if let Some(total) = total {
            self.is_finished = current >= total;
            self.completed = if self.is_finished {
                1.0
            } else {
                #[allow(clippy::cast_precision_loss)]
                let fraction = (current as f64) / (total as f64);
                // Large adjacent integers can round to the same f64. Keep an
                // incomplete count below 100% despite that loss of precision.
                fraction.min(f64::from_bits(1.0_f64.to_bits() - 1))
            };
        } else {
            self.is_finished = self.completed >= 1.0;
        }
    }

    /// Advance progress by a delta, saturating at `u64::MAX`.
    pub fn advance(&mut self, delta: u64) {
        self.update(self.current.saturating_add(delta));
    }

    /// Mark the progress bar as finished.
    pub fn finish(&mut self) {
        self.completed = 1.0;
        self.is_finished = true;
    }

    /// Get the current progress (0.0 - 1.0).
    #[must_use]
    pub fn progress(&self) -> f64 {
        self.completed
    }

    /// Check if the progress bar is finished.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.is_finished
    }

    /// Get the elapsed time since start.
    #[must_use]
    pub fn elapsed(&self) -> Option<Duration> {
        self.start_time.map(|start| start.elapsed())
    }

    /// Calculate estimated time remaining.
    ///
    /// Returns `None` until enough time has elapsed or if the estimate exceeds
    /// the duration range, such as for an extremely small progress fraction.
    #[must_use]
    pub fn eta(&self) -> Option<Duration> {
        if self.completed <= 0.0 || self.completed >= 1.0 {
            return None;
        }

        let elapsed = self.elapsed()?;
        let elapsed_secs = elapsed.as_secs_f64();
        if elapsed_secs < 0.1 {
            return None; // Not enough data
        }

        let remaining_ratio = (1.0 - self.completed) / self.completed;
        let eta_secs = elapsed_secs * remaining_ratio;

        Duration::try_from_secs_f64(eta_secs).ok()
    }

    /// Calculate items per second.
    #[must_use]
    pub fn speed(&self) -> Option<f64> {
        let elapsed = self.elapsed()?;
        let elapsed_secs = elapsed.as_secs_f64();
        if elapsed_secs < 0.1 {
            return None;
        }

        #[allow(clippy::cast_precision_loss)]
        Some((self.current as f64) / elapsed_secs)
    }

    // -------------------------------------------------------------------------
    // File Size / Transfer Progress Methods
    // -------------------------------------------------------------------------

    /// Create a progress bar for file transfers with a known total size.
    ///
    /// This automatically enables file size display and transfer speed. An
    /// empty transfer is already complete.
    ///
    /// # Example
    ///
    /// ```rust
    /// use rich_rust::renderables::ProgressBar;
    ///
    /// let mut bar = ProgressBar::for_download(1_000_000); // 1 MB download
    /// bar.update_bytes(500_000); // 500 KB transferred
    /// ```
    #[must_use]
    pub fn for_download(total_bytes: u64) -> Self {
        let mut bar = Self {
            total_bytes: Some(total_bytes),
            total: Some(total_bytes),
            show_file_size: true,
            show_transfer_speed: true,
            show_percentage: true,
            show_eta: true,
            start_time: Some(Instant::now()),
            ..Self::default()
        };
        bar.update_bytes(0);
        bar
    }

    /// Set the total bytes for file transfer progress.
    ///
    /// Retain the current count and recompute completion immediately. Increasing
    /// the total can reopen a completed transfer; a zero total completes it.
    #[must_use]
    pub fn total_bytes(mut self, bytes: u64) -> Self {
        self.total_bytes = Some(bytes);
        self.total = Some(bytes);
        self.update(self.current);
        self
    }

    /// Set whether to show file size (current/total bytes).
    #[must_use]
    pub fn show_file_size(mut self, show: bool) -> Self {
        self.show_file_size = show;
        self
    }

    /// Set whether to show transfer speed (bytes/sec).
    #[must_use]
    pub fn show_transfer_speed(mut self, show: bool) -> Self {
        self.show_transfer_speed = show;
        if show && self.start_time.is_none() {
            self.start_time = Some(Instant::now());
        }
        self
    }

    /// Set whether to use binary (1024-based: KiB, MiB) or decimal (1000-based: KB, MB) units.
    ///
    /// By default, decimal units are used.
    #[must_use]
    pub fn use_binary_units(mut self, use_binary: bool) -> Self {
        self.use_binary_units = use_binary;
        self
    }

    /// Update the transferred bytes and recalculate progress.
    ///
    /// Updating below the known total clears the finished state. A total set by
    /// [`Self::with_total`] is also used when byte display is not configured yet.
    pub fn update_bytes(&mut self, bytes: u64) {
        self.update(bytes);
    }

    /// Advance the transferred bytes by a delta, saturating at `u64::MAX`.
    pub fn advance_bytes(&mut self, delta: u64) {
        self.update_bytes(self.transferred_bytes.saturating_add(delta));
    }

    /// Get the current transferred bytes.
    #[must_use]
    pub fn transferred_bytes(&self) -> u64 {
        self.transferred_bytes
    }

    /// Get the total bytes (if set).
    #[must_use]
    pub fn total_bytes_value(&self) -> Option<u64> {
        self.total_bytes
    }

    /// Calculate transfer speed in bytes per second.
    #[must_use]
    pub fn transfer_speed(&self) -> Option<f64> {
        let elapsed = self.elapsed()?;
        let elapsed_secs = elapsed.as_secs_f64();
        if elapsed_secs < 0.1 {
            return None;
        }

        #[allow(clippy::cast_precision_loss)]
        Some((self.transferred_bytes as f64) / elapsed_secs)
    }

    /// Format the current file size as a human-readable string.
    #[must_use]
    pub fn format_file_size(&self) -> String {
        if self.use_binary_units {
            binary(self.transferred_bytes)
        } else {
            decimal(self.transferred_bytes)
        }
    }

    /// Format the total file size as a human-readable string.
    #[must_use]
    pub fn format_total_size(&self) -> Option<String> {
        self.total_bytes.map(|total| {
            if self.use_binary_units {
                binary(total)
            } else {
                decimal(total)
            }
        })
    }

    /// Format the transfer speed as a human-readable string.
    #[must_use]
    pub fn format_transfer_speed(&self) -> Option<String> {
        self.transfer_speed().map(|speed| {
            if self.use_binary_units {
                binary_speed(speed)
            } else {
                decimal_speed(speed)
            }
        })
    }

    /// Format a duration as a human-readable string.
    #[must_use]
    fn format_duration(duration: Duration) -> String {
        let total_secs = duration.as_secs();
        if total_secs < 60 {
            format!("{total_secs}s")
        } else if total_secs < 3600 {
            let mins = total_secs / 60;
            let secs = total_secs % 60;
            format!("{mins}:{secs:02}")
        } else {
            let hours = total_secs / 3600;
            let mins = (total_secs % 3600) / 60;
            let secs = total_secs % 60;
            format!("{hours}:{mins:02}:{secs:02}")
        }
    }

    /// Render the progress bar to segments for a given width.
    ///
    /// Narrow rows keep a complete percentage or visible bar ahead of the
    /// description and optional metrics. Descriptions and finished messages
    /// occupy one row, with tabs expanded and line breaks replaced by spaces.
    /// This direct method uses the standalone palette. Rendering through a
    /// [`Console`] resolves the active `bar.*` and `progress.*` theme styles.
    #[must_use]
    pub fn render(&self, available_width: usize) -> Vec<Segment<'static>> {
        self.render_with_theme(available_width, None)
    }

    fn render_with_theme(
        &self,
        available_width: usize,
        console: Option<&Console>,
    ) -> Vec<Segment<'static>> {
        if available_width == 0 {
            return Vec::new();
        }
        let completed_style = progress_style(
            self.completed_style.as_ref(),
            console,
            if self.is_finished {
                "bar.finished"
            } else {
                "bar.complete"
            },
            "green",
        );
        let remaining_style = progress_style(
            self.remaining_style.as_ref(),
            console,
            "bar.back",
            "bright_black",
        );
        let pulse_style = progress_style(self.pulse_style.as_ref(), console, "bar.pulse", "cyan");

        // If finished and has a finished message, show that
        if self.is_finished
            && let Some(ref msg) = self.finished_message
        {
            let message = if available_width == 1 {
                "✓".to_string()
            } else {
                let mut message = Text::new(msg);
                if let Some(console) = console {
                    message.tab_size = console.tab_size();
                }
                let mut message = Self::single_line_text(&message, available_width - 2);
                message.truncate(available_width - 2, OverflowMethod::Ellipsis, false);
                format!("✓ {}", message.plain())
            };
            return vec![
                Segment::new(message, Some(completed_style)),
                Segment::line(),
            ];
        }

        let mut description = self
            .description
            .as_ref()
            .map(|text| Self::single_line_text(text, available_width));
        if let Some(description) = &mut description {
            description.set_style(
                progress_style(None, console, "progress.description", "none")
                    .combine(description.style()),
            );
        }
        let description_width = description
            .as_ref()
            .map_or(0, |text| text.cell_len().saturating_add(1));

        // Calculate bar width
        let mut suffix_parts: Vec<Text> = Vec::new();

        if self.show_percentage {
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let pct = (self.completed * 100.0) as u32;
            suffix_parts.push(progress_text(
                format!("{pct:3}%"),
                console,
                "progress.percentage",
            ));
        }

        if self.show_elapsed
            && let Some(elapsed) = self.elapsed()
        {
            suffix_parts.push(progress_text(
                Self::format_duration(elapsed),
                console,
                "progress.elapsed",
            ));
        }

        if self.show_eta
            && !self.is_finished
            && let Some(eta) = self.eta()
        {
            suffix_parts.push(progress_text(
                format!("ETA {}", Self::format_duration(eta)),
                console,
                "progress.remaining",
            ));
        }

        if self.show_speed
            && let Some(speed) = self.speed()
        {
            if speed >= 1.0 {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let speed_int = speed as u64;
                suffix_parts.push(progress_text(
                    format!("{speed_int}/s"),
                    console,
                    "progress.data.speed",
                ));
            } else {
                suffix_parts.push(progress_text(
                    format!("{speed:.2}/s"),
                    console,
                    "progress.data.speed",
                ));
            }
        }

        // File size display (e.g., "1.5 MB / 10.0 MB")
        if self.show_file_size {
            let current_size = self.format_file_size();
            if let Some(total_size) = self.format_total_size() {
                suffix_parts.push(progress_text(
                    format!("{current_size}/{total_size}"),
                    console,
                    "progress.download",
                ));
            } else {
                suffix_parts.push(progress_text(current_size, console, "progress.filesize"));
            }
        }

        // Transfer speed display (e.g., "1.5 MB/s")
        if self.show_transfer_speed
            && let Some(speed_str) = self.format_transfer_speed()
        {
            suffix_parts.push(progress_text(speed_str, console, "progress.data.speed"));
        }

        let mut suffix = Text::new("");
        if !suffix_parts.is_empty() {
            suffix.append(" ");
            suffix.append_text(&Text::new(" ").join(suffix_parts.iter()));
        }
        let suffix_width = suffix.cell_len();

        let mut show_brackets = self.show_brackets;
        let bracket_width = if show_brackets { 2 } else { 0 };
        let mut bar_width = available_width
            .saturating_sub(description_width)
            .saturating_sub(suffix_width)
            .saturating_sub(bracket_width)
            .min(self.width);

        if bar_width < 3 {
            (bar_width, show_brackets, suffix) =
                self.compact_layout(available_width, &mut description, &suffix_parts);
        }

        let mut segments = Vec::new();
        if let Some(mut description) = description {
            if bar_width > 0 || !suffix.is_empty() {
                description.append(" ");
            }
            segments.extend(
                super::render_prepared_text(&description, console)
                    .into_iter()
                    .map(Segment::into_owned),
            );
        }

        // Render the bar
        if show_brackets {
            segments.push(Segment::new("[", None));
        }

        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let completed_width = ((self.completed * bar_width as f64).floor() as usize).min(bar_width);
        let remaining_width = bar_width.saturating_sub(completed_width);

        // Completed portion
        if completed_width > 0 {
            let completed_chars = self.bar_style.completed_char().repeat(completed_width);
            segments.push(Segment::new(completed_chars, Some(completed_style)));
        }

        // Pulse character (at the edge)
        // Show pulse if we have remaining space and we are active (progress > 0 and < 1)
        // or if we have calculated some completion but still have space.
        let show_pulse = remaining_width > 0 && self.completed > 0.0 && self.completed < 1.0;

        if show_pulse {
            // Replace first remaining char with pulse
            let remaining_after_pulse = remaining_width.saturating_sub(1);
            segments.push(Segment::new(self.bar_style.pulse_char(), Some(pulse_style)));

            if remaining_after_pulse > 0 {
                let remaining_chars = self
                    .bar_style
                    .remaining_char()
                    .repeat(remaining_after_pulse);
                segments.push(Segment::new(remaining_chars, Some(remaining_style)));
            }
        } else if remaining_width > 0 {
            let remaining_chars = self.bar_style.remaining_char().repeat(remaining_width);
            segments.push(Segment::new(remaining_chars, Some(remaining_style)));
        }

        if show_brackets {
            segments.push(Segment::new("]", None));
        }

        // Suffix (percentage, ETA, etc.)
        if !suffix.is_empty() {
            segments.extend(suffix.render("").into_iter().map(Segment::into_owned));
        }

        segments.push(Segment::line());
        segments
    }

    /// Fit the status first, then spend the remaining cells on the description
    /// and bar. Optional metrics are retained only as complete fields.
    fn compact_layout(
        &self,
        width: usize,
        description: &mut Option<Text>,
        suffix_parts: &[Text],
    ) -> (usize, bool, Text) {
        let mut status = if self.show_percentage {
            suffix_parts.first().map_or_else(
                || Text::new(""),
                |percentage| {
                    let leading = percentage
                        .plain()
                        .chars()
                        .take_while(|character| character.is_whitespace())
                        .count();
                    let percentage = percentage.slice(leading, percentage.len());
                    if percentage.cell_len() <= width {
                        percentage
                    } else {
                        Text::new("")
                    }
                },
            )
        } else {
            Text::new("")
        };
        let status_width = status.cell_len();
        let bar_space = width
            .saturating_sub(status_width)
            .saturating_sub(usize::from(!status.is_empty()));
        let minimum_bar = self.width.min(3).min(bar_space);
        let show_brackets =
            self.show_brackets && minimum_bar > 0 && bar_space >= minimum_bar.saturating_add(2);
        let bracket_width = if show_brackets { 2 } else { 0 };
        let bar_reserve = minimum_bar + bracket_width;
        let status_separator = usize::from(bar_reserve > 0 && !status.is_empty());
        let description_budget = width
            .saturating_sub(bar_reserve)
            .saturating_sub(status_width)
            .saturating_sub(status_separator)
            .saturating_sub(1)
            .min(if self.width == 0 { width } else { width / 3 });
        if let Some(text) = description {
            text.truncate(description_budget, OverflowMethod::Ellipsis, false);
            if text.is_empty() {
                *description = None;
            }
        }
        let description_width = description
            .as_ref()
            .map_or(0, |text| text.cell_len().saturating_add(1));
        let suffix_budget = width
            .saturating_sub(description_width)
            .saturating_sub(bar_reserve)
            .saturating_sub(usize::from(bar_reserve > 0));

        for part in suffix_parts.iter().skip(usize::from(self.show_percentage)) {
            let candidate_width = status
                .cell_len()
                .saturating_add(usize::from(!status.is_empty()))
                .saturating_add(part.cell_len());
            if candidate_width <= suffix_budget {
                if !status.is_empty() {
                    status.append(" ");
                }
                status.append_text(part);
            }
        }

        let bar_width = width
            .saturating_sub(description_width)
            .saturating_sub(status.cell_len())
            .saturating_sub(usize::from(!status.is_empty()))
            .saturating_sub(bracket_width)
            .min(self.width);
        if bar_width > 0 && !status.is_empty() {
            let mut spaced = Text::new(" ");
            spaced.append_text(&status);
            status = spaced;
        }
        (bar_width, show_brackets, status)
    }

    /// Normalize only the prefix needed for one row, retaining one overflow
    /// character for the caller's final ellipsis and all visible span metadata.
    fn single_line_text(text: &Text, width: usize) -> Text {
        if width == 0 {
            return text.blank_copy();
        }

        // Every tab occupies at least one cell. This lower bound lets us
        // discard an offscreen source suffix before normalizing its newlines
        // or cloning it. Actual tab expansion uses Text's visible-row cursor.
        let mut source_end = 0;
        let mut minimum_width = 0usize;
        let mut line_breaks = false;
        let mut previous_cr = false;
        for (index, character) in text.plain().chars().enumerate() {
            let cells = match character {
                '\r' | '\n' => {
                    line_breaks = true;
                    usize::from(character != '\n' || !previous_cr)
                }
                '\t' => 1,
                _ => crate::cells::get_character_cell_size(character),
            };
            minimum_width = minimum_width.saturating_add(cells);
            source_end = index + 1;
            previous_cr = character == '\r';
            if minimum_width > width {
                break;
            }
        }

        let mut normalized = if line_breaks {
            let mut line = text.blank_copy();
            let mut start = 0;
            let mut previous_cr = false;
            for (index, character) in text.plain().chars().take(source_end).enumerate() {
                if matches!(character, '\r' | '\n') {
                    line.append_text(&text.slice(start, index));
                    if character != '\n' || !previous_cr {
                        let replacement = line.len();
                        line.append(" ");
                        for span in text.spans() {
                            if span.start <= index && index < span.end {
                                line.add_span(span.with_range(replacement, replacement + 1));
                            }
                        }
                    }
                    start = index + 1;
                }
                previous_cr = character == '\r';
            }
            line.append_text(&text.slice(start, source_end));
            Cow::Owned(line)
        } else if source_end == text.len() {
            Cow::Borrowed(text)
        } else {
            Cow::Owned(text.slice(0, source_end))
        };
        if normalized.tab_size == 0 {
            normalized.to_mut().tab_size = 1;
        }
        normalized
            .wrap_visible(
                width,
                1,
                crate::text::JustifyMethod::Left,
                OverflowMethod::Crop,
                true,
            )
            .into_iter()
            .next()
            .unwrap_or_else(|| text.blank_copy())
    }

    /// Render the progress bar as a plain string.
    #[must_use]
    pub fn render_plain(&self, width: usize) -> String {
        self.render(width)
            .into_iter()
            .map(|seg| seg.text.into_owned())
            .collect()
    }
}

impl Renderable for ProgressBar {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        if options.render_height() == 0 {
            return Vec::new();
        }
        self.render_with_theme(options.max_width, Some(console))
    }
}

/// A task identifier scoped to the [`Progress`] instance that allocated it.
///
/// Identifiers are never reused when tasks are removed or reset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TaskId(u64);

impl TaskId {
    /// Return the numeric identifier for logging or application bookkeeping.
    #[must_use]
    pub const fn value(self) -> u64 {
        self.0
    }
}

impl fmt::Display for TaskId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

/// Initial state for a task, including delayed starts and unknown totals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaskOptions {
    /// Expected work, or `None` for an indeterminate task.
    pub total: Option<u64>,
    /// Work already completed when the task is added or reset.
    pub completed: u64,
    /// Start the task's elapsed-time clock immediately.
    pub start: bool,
    /// Include the task in the display.
    pub visible: bool,
}

impl Default for TaskOptions {
    fn default() -> Self {
        Self {
            total: Some(100),
            completed: 0,
            start: true,
            visible: true,
        }
    }
}

/// A change to the expected amount of work in a [`TaskUpdate`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TaskTotalUpdate {
    /// Keep the task's current total.
    #[default]
    Unchanged,
    /// Switch to indeterminate progress.
    Unknown,
    /// Set an expected total, including zero.
    Known(u64),
}

/// Changes to publish together with [`Progress::update_task`].
///
/// Omitted properties keep their current values. An absolute `completed`
/// count takes precedence over `advance`, as in Python Rich's `Progress.update`.
#[derive(Debug, Clone, Default)]
pub struct TaskUpdate {
    /// Optional change to the expected total.
    pub total: TaskTotalUpdate,
    /// Absolute completed count, which may also move backwards.
    pub completed: Option<u64>,
    /// Work added to the current count when `completed` is omitted.
    pub advance: u64,
    /// Replacement plain or styled description.
    pub description: Option<Text>,
    /// Replacement visibility.
    pub visible: Option<bool>,
    /// Fields to insert or replace, preserving other keys.
    pub fields: BTreeMap<String, Text>,
}

/// A consistent copy of a task's state at one instant.
///
/// Snapshots do not hold locks and may be inspected or rendered independently
/// while worker threads keep updating the original task.
#[derive(Debug, Clone)]
pub struct TaskSnapshot {
    pub id: TaskId,
    pub description: Text,
    pub total: Option<u64>,
    pub completed: u64,
    pub visible: bool,
    pub started: bool,
    pub running: bool,
    pub finished: bool,
    /// Application-supplied plain or styled values, copied with the task snapshot.
    pub fields: BTreeMap<String, Text>,
    /// Active elapsed time; paused intervals are excluded and completion freezes it.
    pub elapsed: Option<Duration>,
    /// Estimated units per second over at most the last 30 active seconds.
    pub speed: Option<f64>,
    /// Estimated remaining time, or `None` without a total or enough samples.
    pub time_remaining: Option<Duration>,
}

impl TaskSnapshot {
    /// Completed percentage, clamped to 0–100. An empty task is complete.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn percentage(&self) -> f64 {
        match self.total {
            None => 0.0,
            Some(total) if self.completed >= total => 100.0,
            Some(total) => (self.completed as f64 / total as f64 * 100.0)
                .min(f64::from_bits(100.0_f64.to_bits() - 1)),
        }
    }

    fn configure_bar(&self, bar: &mut ProgressBar) {
        if self.total == Some(0) {
            bar.finish();
        } else {
            bar.set_count_progress(self.completed, self.total);
        }
    }

    /// Work still required, saturating at zero when completion exceeds the total.
    #[must_use]
    pub fn remaining(&self) -> Option<u64> {
        self.total.map(|total| total.saturating_sub(self.completed))
    }
}

/// An invalid task update. Failed updates leave the task unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgressError {
    /// No task with this identifier exists in the display.
    UnknownTask(TaskId),
    /// Adding work would overflow the task's `u64` completed count.
    CounterOverflow(TaskId),
}

impl fmt::Display for ProgressError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownTask(id) => write!(formatter, "unknown progress task {id}"),
            Self::CounterOverflow(id) => {
                write!(formatter, "completed count overflow for task {id}")
            }
        }
    }
}

impl std::error::Error for ProgressError {}

const SPEED_ESTIMATE_PERIOD: Duration = Duration::from_secs(30);
const MAX_PROGRESS_SAMPLES: usize = 1000;

#[derive(Debug)]
struct ProgressTask {
    id: TaskId,
    description: Text,
    total: Option<u64>,
    completed: u64,
    visible: bool,
    started: bool,
    paused: bool,
    active_since: Option<Instant>,
    elapsed: Duration,
    samples: VecDeque<(Duration, u64)>,
    fields: BTreeMap<String, Text>,
}

impl ProgressTask {
    fn new(id: TaskId, description: Text, options: TaskOptions, now: Instant) -> Self {
        let mut task = Self {
            id,
            description,
            total: options.total,
            completed: options.completed,
            visible: options.visible,
            started: options.start,
            paused: !options.start,
            active_since: None,
            elapsed: Duration::ZERO,
            samples: VecDeque::from([(Duration::ZERO, options.completed)]),
            fields: BTreeMap::new(),
        };
        task.reconcile_clock(now);
        task
    }

    fn finished(&self) -> bool {
        self.total.is_some_and(|total| self.completed >= total)
    }

    fn elapsed_at(&self, now: Instant) -> Option<Duration> {
        self.started.then(|| {
            self.active_since.map_or(self.elapsed, |since| {
                self.elapsed
                    .saturating_add(now.saturating_duration_since(since))
            })
        })
    }

    fn pause_clock(&mut self, now: Instant) {
        if let Some(since) = self.active_since.take() {
            self.elapsed = self
                .elapsed
                .saturating_add(now.saturating_duration_since(since));
        }
    }

    fn reconcile_clock(&mut self, now: Instant) {
        if self.finished() || self.paused {
            self.pause_clock(now);
        } else if self.started && self.active_since.is_none() {
            self.active_since = Some(now);
        }
    }

    fn reset_samples(&mut self, now: Instant) {
        self.samples.clear();
        self.samples
            .push_back((self.elapsed_at(now).unwrap_or_default(), self.completed));
    }

    fn set_completed(&mut self, completed: u64, now: Instant) {
        self.set_counts(self.total, completed, now);
    }

    fn set_counts(&mut self, total: Option<u64>, completed: u64, now: Instant) {
        let previous = self.completed;
        let total_changed = self.total != total;
        self.total = total;
        self.completed = completed;
        self.reconcile_clock(now);
        if total_changed || completed < previous || !self.started || self.paused {
            self.reset_samples(now);
        } else if completed > previous {
            let elapsed = self.elapsed_at(now).unwrap_or_default();
            self.samples.push_back((elapsed, completed));
            let oldest = elapsed.saturating_sub(SPEED_ESTIMATE_PERIOD);
            while self.samples.len() > MAX_PROGRESS_SAMPLES
                || (self.samples.len() > 1
                    && self.samples.front().is_some_and(|(time, _)| *time < oldest))
            {
                self.samples.pop_front();
            }
        }
    }

    fn advanced_count(&self, amount: u64) -> Result<u64, ProgressError> {
        self.completed
            .checked_add(amount)
            .ok_or(ProgressError::CounterOverflow(self.id))
    }

    #[allow(clippy::cast_precision_loss)]
    fn snapshot_at(&self, now: Instant) -> TaskSnapshot {
        let elapsed = self.elapsed_at(now);
        let speed = elapsed.and_then(|elapsed| {
            let oldest = elapsed.saturating_sub(SPEED_ESTIMATE_PERIOD);
            let (first_time, first_completed) =
                self.samples.iter().find(|(time, _)| *time >= oldest)?;
            let seconds = elapsed.saturating_sub(*first_time).as_secs_f64();
            let completed = self.completed.saturating_sub(*first_completed);
            (seconds > 0.0 && completed > 0).then(|| completed as f64 / seconds)
        });
        let finished = self.finished();
        let time_remaining = if finished {
            Some(Duration::ZERO)
        } else {
            self.total.zip(speed).and_then(|(total, speed)| {
                Duration::try_from_secs_f64(total.saturating_sub(self.completed) as f64 / speed)
                    .ok()
            })
        };
        TaskSnapshot {
            id: self.id,
            description: self.description.clone(),
            total: self.total,
            completed: self.completed,
            visible: self.visible,
            started: self.started,
            running: self.active_since.is_some(),
            finished,
            fields: self.fields.clone(),
            elapsed,
            speed,
            time_remaining,
        }
    }
}

#[derive(Default)]
struct ProgressState {
    next_id: u64,
    tasks: BTreeMap<TaskId, ProgressTask>,
    columns: Option<Vec<Arc<dyn ProgressColumn>>>,
}

impl ProgressState {
    fn snapshots(&self) -> Vec<TaskSnapshot> {
        let now = Instant::now();
        self.tasks
            .values()
            .map(|task| task.snapshot_at(now))
            .collect()
    }

    fn display(&self) -> ProgressDisplay {
        ProgressDisplay {
            tasks: self.snapshots(),
            columns: self.columns.clone(),
        }
    }
}

#[derive(Default)]
struct ProgressLifecycle {
    requested: bool,
    active: bool,
    driving: bool,
    revision: u64,
}

#[derive(Clone, Copy)]
enum ProgressOperation {
    Start,
    Stop,
    Refresh,
}

/// Release the driver slot even if a user-defined column panics.
struct ProgressDriverGuard<'a> {
    lifecycle: &'a Mutex<ProgressLifecycle>,
    armed: bool,
}

impl Drop for ProgressDriverGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            lock_recover(self.lifecycle).driving = false;
        }
    }
}

struct ProgressInner {
    state: Arc<Mutex<ProgressState>>,
    console: Arc<Console>,
    live: Live,
    lifecycle: Mutex<ProgressLifecycle>,
    interactive: bool,
    transient: bool,
}

impl ProgressInner {
    fn request_started(&self, requested: bool) -> io::Result<()> {
        {
            let mut lifecycle = lock_recover(&self.lifecycle);
            if lifecycle.requested != requested {
                lifecycle.requested = requested;
                lifecycle.revision = lifecycle.revision.wrapping_add(1);
            }
            if lifecycle.driving || lifecycle.active == requested {
                return Ok(());
            }
            lifecycle.driving = true;
        }
        self.drive(false)
    }

    fn stop(&self) -> io::Result<()> {
        self.request_started(false)
    }

    fn refresh(&self) -> io::Result<()> {
        {
            let mut lifecycle = lock_recover(&self.lifecycle);
            if !self.interactive || !lifecycle.requested || lifecycle.driving {
                return Ok(());
            }
            lifecycle.driving = true;
        }
        self.drive(true)
    }

    fn drive(&self, mut refresh: bool) -> io::Result<()> {
        let mut guard = ProgressDriverGuard {
            lifecycle: &self.lifecycle,
            armed: true,
        };
        let mut first_error = None;
        let mut first_panic = None;
        loop {
            let (operation, revision) = {
                let mut lifecycle = lock_recover(&self.lifecycle);
                let operation = if lifecycle.active != lifecycle.requested {
                    lifecycle.active = lifecycle.requested;
                    refresh = false;
                    if lifecycle.requested {
                        ProgressOperation::Start
                    } else {
                        ProgressOperation::Stop
                    }
                } else if refresh {
                    refresh = false;
                    ProgressOperation::Refresh
                } else {
                    lifecycle.driving = false;
                    guard.armed = false;
                    break;
                };
                (operation, lifecycle.revision)
            };

            // Neither rendering nor Live's worker joins may hold lifecycle.
            // A callback (including one on the worker being joined) can publish
            // another request; this driver reconciles it after the operation.
            match panic::catch_unwind(AssertUnwindSafe(|| self.perform(operation))) {
                Ok(Ok(())) => continue,
                Ok(Err(error)) => {
                    first_error.get_or_insert(error);
                }
                Err(payload) => {
                    first_panic.get_or_insert(payload);
                }
            }

            if matches!(operation, ProgressOperation::Start) {
                // Live rolls its registration back for both I/O failures and
                // panics. Cancel only this attempt, preserving a queued restart.
                let mut lifecycle = lock_recover(&self.lifecycle);
                lifecycle.active = false;
                if lifecycle.revision == revision {
                    lifecycle.requested = false;
                }
            }
        }
        if let Some(payload) = first_panic {
            panic::resume_unwind(payload);
        }
        first_error.map_or(Ok(()), Err)
    }

    fn perform(&self, operation: ProgressOperation) -> io::Result<()> {
        match operation {
            ProgressOperation::Start if self.interactive => self.live.start(true),
            ProgressOperation::Start => Ok(()),
            ProgressOperation::Stop if self.interactive => self.live.stop(),
            ProgressOperation::Stop if self.transient => Ok(()),
            ProgressOperation::Stop => {
                let display = lock_recover(&self.state).display();
                let segments = display
                    .render(&self.console, &self.console.options())
                    .into_iter()
                    .map(Segment::into_owned)
                    .collect();
                self.console.write_rendered_segments(segments)
            }
            ProgressOperation::Refresh => self.live.refresh(),
        }
    }
}

impl Drop for ProgressInner {
    fn drop(&mut self) {
        // Live's destructor restores the terminal without invoking renderers
        // during unwinding. A second panic from a column would abort cleanup.
        if !std::thread::panicking() {
            let _ = self.stop();
        }
    }
}

/// Manage independent tasks in one automatically refreshed progress display.
///
/// Clones share task state and the same display; dropping a worker's clone does
/// not stop other workers. The last handle stops the display automatically.
/// All task updates and snapshots are thread-safe. Rendering happens after the
/// task lock is released, so workers can keep reporting progress during output.
/// Lifecycle requests during a render or another transition publish their desired
/// state without waiting. The operation already in progress applies the latest
/// start/stop request before returning; redundant refresh requests are coalesced.
/// This also permits custom columns to stop or restart their own display.
/// When a lifecycle callback unwinds, pending requests are reconciled before the
/// panic resumes. Dropping the last handle during an existing unwind restores
/// the display without rendering a final task snapshot.
///
/// Start and stop control the display, independently of each task's clock.
/// For files, pipes, and dumb terminals, refreshes are silent and stopping emits
/// one final snapshot (unless `LiveOptions::transient` is enabled).
///
/// ```rust
/// use rich_rust::renderables::progress::Progress;
/// use rich_rust::Console;
///
/// let progress = Progress::new(Console::new().shared());
/// let download = progress.add_task("Downloading", Some(100));
/// progress.start()?;
/// progress.advance(download, 40)?;
/// progress.update(download, 100)?;
/// progress.stop()?;
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Clone)]
pub struct Progress {
    inner: Arc<ProgressInner>,
}

impl Progress {
    /// Create a progress display using default [`LiveOptions`].
    #[must_use]
    pub fn new(console: Arc<Console>) -> Self {
        Self::with_options(console, LiveOptions::default())
    }

    /// Configure refresh frequency, transient output, and terminal behavior.
    ///
    /// # Panics
    /// Panics if the refresh rate is nonpositive, nonfinite, or too small to
    /// represent its refresh interval as a [`Duration`].
    #[must_use]
    pub fn with_options(console: Arc<Console>, options: LiveOptions) -> Self {
        let state = Arc::new(Mutex::new(ProgressState::default()));
        let render_state = Arc::clone(&state);
        let interactive = console.is_interactive();
        let transient = options.transient || options.screen;
        let live = Live::with_options(Arc::clone(&console), options).get_renderable(move || {
            let display = lock_recover(&render_state).display();
            Box::new(display)
        });
        Self {
            inner: Arc::new(ProgressInner {
                state,
                console,
                live,
                lifecycle: Mutex::new(ProgressLifecycle::default()),
                interactive,
                transient,
            }),
        }
    }

    /// Select columns for this display and all its worker handles.
    ///
    /// Columns render immutable task snapshots after the task lock is released.
    /// Their table configuration controls widths, alignment, and wrapping. An
    /// empty list hides all task rows. See [`ProgressColumn`] for an example.
    #[must_use]
    pub fn with_columns(self, columns: Vec<Arc<dyn ProgressColumn>>) -> Self {
        self.set_columns(columns);
        self
    }

    /// Replace the columns, including while the live display is running.
    pub fn set_columns(&self, columns: Vec<Arc<dyn ProgressColumn>>) {
        // User-defined columns may have Drop implementations that call Progress.
        // Release the state lock before dropping the previous configuration.
        let previous = lock_recover(&self.inner.state).columns.replace(columns);
        drop(previous);
    }

    /// Restore the compact built-in description/bar/count display.
    pub fn reset_columns(&self) {
        let previous = lock_recover(&self.inner.state).columns.take();
        drop(previous);
    }

    /// Add a visible, immediately started task. `None` selects an animated spinner.
    ///
    /// Descriptions are plain text unless a styled [`Text`] is supplied.
    ///
    /// # Panics
    /// Panics if this display has exhausted all `u64` task identifiers.
    pub fn add_task(&self, description: impl Into<Text>, total: Option<u64>) -> TaskId {
        self.add_task_with_options(
            description,
            TaskOptions {
                total,
                ..TaskOptions::default()
            },
        )
    }

    /// Add a task with an initial count, visibility, and optional delayed start.
    ///
    /// # Panics
    /// Panics if this display has exhausted all `u64` task identifiers.
    pub fn add_task_with_options(
        &self,
        description: impl Into<Text>,
        options: TaskOptions,
    ) -> TaskId {
        let description = description.into();
        let mut state = lock_recover(&self.inner.state);
        let id = TaskId(state.next_id);
        state.next_id = state
            .next_id
            .checked_add(1)
            .expect("progress task identifiers exhausted");
        state.tasks.insert(
            id,
            ProgressTask::new(id, description, options, Instant::now()),
        );
        id
    }

    fn with_task_mut<T>(
        &self,
        id: TaskId,
        update: impl FnOnce(&mut ProgressTask, Instant) -> Result<T, ProgressError>,
    ) -> Result<T, ProgressError> {
        let mut state = lock_recover(&self.inner.state);
        let task = state
            .tasks
            .get_mut(&id)
            .ok_or(ProgressError::UnknownTask(id))?;
        update(task, Instant::now())
    }

    /// Set the completed count. Moving backwards discards the speed estimate.
    /// Counts may exceed the total; the rendered percentage remains at 100%.
    pub fn update(&self, id: TaskId, completed: u64) -> Result<(), ProgressError> {
        self.with_task_mut(id, |task, now| {
            task.set_completed(completed, now);
            Ok(())
        })
    }

    /// Atomically add work without losing concurrent updates or overflowing.
    pub fn advance(&self, id: TaskId, amount: u64) -> Result<(), ProgressError> {
        self.with_task_mut(id, |task, now| {
            let completed = task.advanced_count(amount)?;
            task.set_completed(completed, now);
            Ok(())
        })
    }

    /// Publish counts, description, visibility and fields as a single update.
    /// Snapshots and Live displays observe the entire change together. A
    /// counter overflow or unknown task leaves all properties untouched.
    /// Changed totals and backwards counts start a new speed estimate.
    ///
    /// ```
    /// use rich_rust::prelude::*;
    ///
    /// let progress = Progress::new(Console::new().shared());
    /// let task = progress.add_task("Discovering files", None);
    /// progress.update_task(task, TaskUpdate {
    ///     total: TaskTotalUpdate::Known(40),
    ///     completed: Some(3),
    ///     description: Some(Text::new("Uploading")),
    ///     fields: [("filename".into(), Text::new("archive.tar"))].into(),
    ///     ..TaskUpdate::default()
    /// })?;
    /// # Ok::<(), ProgressError>(())
    /// ```
    pub fn update_task(&self, id: TaskId, update: TaskUpdate) -> Result<(), ProgressError> {
        self.with_task_mut(id, |task, now| {
            let completed = match update.completed {
                Some(completed) => completed,
                None => task.advanced_count(update.advance)?,
            };
            let total = match update.total {
                TaskTotalUpdate::Unchanged => task.total,
                TaskTotalUpdate::Unknown => None,
                TaskTotalUpdate::Known(total) => Some(total),
            };
            if completed != task.completed || total != task.total {
                task.set_counts(total, completed, now);
            }
            if let Some(description) = update.description {
                task.description = description;
            }
            if let Some(visible) = update.visible {
                task.visible = visible;
            }
            task.fields.extend(update.fields);
            Ok(())
        })
    }

    /// Change the total, including switching to or from an unknown total.
    /// A changed total discards stale speed estimates and can reopen a finished task.
    pub fn set_total(&self, id: TaskId, total: Option<u64>) -> Result<(), ProgressError> {
        self.with_task_mut(id, |task, now| {
            if task.total != total {
                task.set_counts(total, task.completed, now);
            }
            Ok(())
        })
    }

    /// Change a task's plain or styled description.
    pub fn set_description(
        &self,
        id: TaskId,
        description: impl Into<Text>,
    ) -> Result<(), ProgressError> {
        let description = description.into();
        self.with_task_mut(id, |task, _| {
            task.description = description;
            Ok(())
        })
    }

    /// Set a value exposed to custom columns through [`TaskSnapshot::fields`].
    ///
    /// Strings are literal text. Supply a styled [`Text`] to retain colors,
    /// hyperlinks, and spans. Field changes do not alter task timing or counts.
    pub fn set_field(
        &self,
        id: TaskId,
        name: impl Into<String>,
        value: impl Into<Text>,
    ) -> Result<(), ProgressError> {
        let name = name.into();
        let value = value.into();
        self.with_task_mut(id, |task, _| {
            task.fields.insert(name, value);
            Ok(())
        })
    }

    /// Merge several fields atomically; existing values with matching keys change.
    pub fn update_fields(
        &self,
        id: TaskId,
        fields: impl IntoIterator<Item = (String, Text)>,
    ) -> Result<(), ProgressError> {
        let fields: BTreeMap<_, _> = fields.into_iter().collect();
        self.with_task_mut(id, |task, _| {
            task.fields.extend(fields);
            Ok(())
        })
    }

    /// Remove a field and return its previous value, if present.
    pub fn remove_field(&self, id: TaskId, name: &str) -> Result<Option<Text>, ProgressError> {
        self.with_task_mut(id, |task, _| Ok(task.fields.remove(name)))
    }

    /// Hide or show a task without changing its work or timing.
    pub fn set_visible(&self, id: TaskId, visible: bool) -> Result<(), ProgressError> {
        self.with_task_mut(id, |task, _| {
            task.visible = visible;
            Ok(())
        })
    }

    /// Start a delayed task or resume a paused task, excluding time spent paused.
    pub fn start_task(&self, id: TaskId) -> Result<(), ProgressError> {
        self.with_task_mut(id, |task, now| {
            task.started = true;
            task.paused = false;
            task.reconcile_clock(now);
            Ok(())
        })
    }

    /// Pause a task's clock. The task remains visible and can still be updated.
    pub fn stop_task(&self, id: TaskId) -> Result<(), ProgressError> {
        self.with_task_mut(id, |task, now| {
            task.paused = true;
            task.reconcile_clock(now);
            Ok(())
        })
    }

    /// Mark a task complete, including tasks whose total was unknown.
    pub fn finish_task(&self, id: TaskId) -> Result<(), ProgressError> {
        self.with_task_mut(id, |task, now| {
            let completed = task
                .total
                .map_or(task.completed, |total| total.max(task.completed));
            task.total.get_or_insert(completed);
            task.set_completed(completed, now);
            Ok(())
        })
    }

    /// Reset count and timing, retaining identity, total, visibility, and fields.
    /// The task starts immediately after resetting.
    pub fn reset(&self, id: TaskId) -> Result<(), ProgressError> {
        self.with_task_mut(id, |task, now| {
            let options = TaskOptions {
                total: task.total,
                visible: task.visible,
                ..TaskOptions::default()
            };
            let fields = std::mem::take(&mut task.fields);
            *task = ProgressTask::new(id, task.description.clone(), options, now);
            task.fields = fields;
            Ok(())
        })
    }

    /// Reset task state, retaining its description, ID, and application fields.
    pub fn reset_with_options(
        &self,
        id: TaskId,
        options: TaskOptions,
    ) -> Result<(), ProgressError> {
        self.with_task_mut(id, |task, now| {
            let fields = std::mem::take(&mut task.fields);
            *task = ProgressTask::new(id, task.description.clone(), options, now);
            task.fields = fields;
            Ok(())
        })
    }

    /// Remove a task and return its final snapshot. Its identifier is not reused.
    pub fn remove_task(&self, id: TaskId) -> Result<TaskSnapshot, ProgressError> {
        let task = lock_recover(&self.inner.state)
            .tasks
            .remove(&id)
            .ok_or(ProgressError::UnknownTask(id))?;
        Ok(task.snapshot_at(Instant::now()))
    }

    /// Read one task without exposing mutable shared state.
    #[must_use]
    pub fn task(&self, id: TaskId) -> Option<TaskSnapshot> {
        lock_recover(&self.inner.state)
            .tasks
            .get(&id)
            .map(|task| task.snapshot_at(Instant::now()))
    }

    /// Read all tasks at one instant, in creation order, including hidden tasks.
    #[must_use]
    pub fn tasks(&self) -> Vec<TaskSnapshot> {
        lock_recover(&self.inner.state).snapshots()
    }

    /// Whether all tasks are complete. An empty display is finished.
    #[must_use]
    pub fn finished(&self) -> bool {
        lock_recover(&self.inner.state)
            .tasks
            .values()
            .all(ProgressTask::finished)
    }

    /// Access the console used by the live display.
    #[must_use]
    pub fn console(&self) -> &Arc<Console> {
        &self.inner.console
    }

    /// Whether the display is requested to be active, independently of task clocks.
    /// A request made during another lifecycle operation is applied by that operation.
    #[must_use]
    pub fn is_started(&self) -> bool {
        lock_recover(&self.inner.lifecycle).requested
    }

    /// Start rendering. Repeated starts are idempotent.
    pub fn start(&self) -> io::Result<()> {
        self.inner.request_started(true)
    }

    /// Stop rendering, restoring terminal state or emitting the final pipe snapshot.
    /// Repeated stops are idempotent. Task clocks are controlled separately.
    pub fn stop(&self) -> io::Result<()> {
        self.inner.stop()
    }

    /// Refresh an active interactive display. This is a no-op for files and pipes.
    pub fn refresh(&self) -> io::Result<()> {
        self.inner.refresh()
    }
}

struct ProgressDisplay {
    tasks: Vec<TaskSnapshot>,
    columns: Option<Vec<Arc<dyn ProgressColumn>>>,
}

impl ProgressDisplay {
    fn render_row(
        task: &TaskSnapshot,
        width: usize,
        console: Option<&Console>,
    ) -> Vec<Segment<'static>> {
        if width == 0 {
            return Vec::new();
        }
        let status = task.total.map_or_else(
            || Text::new(task.completed.to_string()),
            |total| {
                let mut status = Text::new(format!("{}/{total} ", task.completed));
                status.append_text(&progress_text(
                    format!("{:3.0}%", task.percentage()),
                    console,
                    "progress.percentage",
                ));
                status
            },
        );
        // A clipped count can misstate the denominator. Select a complete
        // status before allowing the description to consume any cells.
        let status = if status.cell_len() <= width {
            status
        } else if task.total.is_some() && width >= 4 {
            progress_text(
                format!("{:.0}%", task.percentage()),
                console,
                "progress.percentage",
            )
        } else {
            Text::new("")
        };
        let status_width = status.cell_len();
        let description_budget = if task.total.is_some() && status.is_empty() {
            // One to three cells cannot always show a percentage. Use all of
            // them for a determinate bar instead of a partial number.
            0
        } else {
            width
                .saturating_sub(status_width.max(1))
                .saturating_sub(1)
                .min(width / 3)
        };
        let mut description = ProgressBar::single_line_text(&task.description, description_budget);
        description.set_style(
            progress_style(None, console, "progress.description", "none")
                .combine(task.description.style()),
        );
        description.truncate(description_budget, OverflowMethod::Ellipsis, false);
        let description_width = description.cell_len();
        let mut row: Vec<_> = if description_width > 0 {
            super::render_prepared_text(&description, console)
                .into_iter()
                .map(Segment::into_owned)
                .collect()
        } else {
            Vec::new()
        };
        let bar_width = if status.is_empty() {
            width
                .saturating_sub(description_width)
                .saturating_sub(usize::from(description_width > 0))
        } else {
            width
                .saturating_sub(description_width)
                .saturating_sub(status_width)
                .saturating_sub(2)
        };
        if task.total.is_some() && (bar_width >= 3 || status.is_empty()) {
            if !row.is_empty() {
                row.push(Segment::new(" ", None));
            }
            let mut bar = ProgressBar::new()
                .width(bar_width)
                .show_brackets(false)
                .show_percentage(false);
            task.configure_bar(&mut bar);
            let mut bar_segments = bar.render_with_theme(bar_width, console);
            bar_segments.pop(); // The row supplies its own final newline.
            row.extend(bar_segments);
        } else if task.total.is_none() && bar_width > 0 {
            if !row.is_empty() {
                row.push(Segment::new(" ", None));
            }
            let spinner =
                Spinner::dots().style(progress_style(None, console, "progress.spinner", "cyan"));
            row.push(spinner.render_at(task.elapsed.unwrap_or_default()));
        }
        if !status.is_empty() {
            if !row.is_empty() {
                row.push(Segment::new(" ", None));
            }
            row.extend(status.render("").into_iter().map(Segment::into_owned));
        }
        let mut row = crate::segment::adjust_line_length(row, width, None, false);
        row.push(Segment::line());
        row
    }
}

impl Renderable for ProgressDisplay {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let height = options.render_height();
        if options.max_width == 0 || height == 0 {
            return Vec::new();
        }
        let segments = if let Some(columns) = &self.columns {
            if columns.is_empty() {
                return Vec::new();
            }
            let mut table = crate::renderables::Table::grid().padding(1, 0).expand(true);
            for column in columns {
                table.add_column(column.table_column());
            }
            for task in self.tasks.iter().filter(|task| task.visible) {
                table.add_row_entries(crate::renderables::Row::from_entries(
                    columns
                        .iter()
                        .map(|column| column.render_with_console(task, console)),
                ));
            }
            Renderable::render(&table, console, options)
                .into_iter()
                .map(Segment::into_owned)
                .collect()
        } else {
            self.tasks
                .iter()
                .filter(|task| task.visible)
                .take(height)
                .flat_map(|task| Self::render_row(task, options.max_width, Some(console)))
                .collect::<Vec<_>>()
        };
        // A custom column can return multiline content or enforce a minimum
        // wider than the viewport. The enclosing progress display still obeys
        // its allocated dimensions, including in a Panel or Layout.
        if segments.is_empty() {
            return Vec::new();
        }
        let mut lines = crate::segment::split_lines(segments.into_iter());
        if lines.last().is_some_and(Vec::is_empty) {
            lines.pop(); // A final newline terminates the row; it does not add one.
        }
        lines
            .into_iter()
            .take(height)
            .flat_map(|line| {
                let mut line =
                    crate::segment::adjust_line_length(line, options.max_width, None, false);
                line.push(Segment::line());
                line
            })
            .collect()
    }
}

impl Renderable for Progress {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let display = lock_recover(&self.inner.state).display();
        display
            .render(console, options)
            .into_iter()
            .map(Segment::into_owned)
            .collect()
    }
}

/// Create an ASCII-style progress bar.
#[must_use]
pub fn ascii_bar() -> ProgressBar {
    ProgressBar::new().bar_style(BarStyle::Ascii)
}

/// Create a line-style progress bar.
#[must_use]
pub fn line_bar() -> ProgressBar {
    ProgressBar::new().bar_style(BarStyle::Line)
}

/// Create a dots-style progress bar.
#[must_use]
pub fn dots_bar() -> ProgressBar {
    ProgressBar::new().bar_style(BarStyle::Dots)
}

/// Create a gradient-style progress bar.
#[must_use]
pub fn gradient_bar() -> ProgressBar {
    ProgressBar::new().bar_style(BarStyle::Gradient)
}

// =============================================================================
// Standalone File Size and Transfer Speed Columns
// =============================================================================

/// A renderable that displays a file size in human-readable format.
#[derive(Debug, Clone)]
pub struct FileSizeColumn {
    size: u64,
    unit: SizeUnit,
    precision: usize,
    style: Option<Style>,
}

impl FileSizeColumn {
    #[must_use]
    pub fn new(size: u64) -> Self {
        Self {
            size,
            unit: SizeUnit::Decimal,
            precision: 1,
            style: None,
        }
    }

    #[must_use]
    pub fn unit(mut self, unit: SizeUnit) -> Self {
        self.unit = unit;
        self
    }

    #[must_use]
    pub fn precision(mut self, precision: usize) -> Self {
        self.precision = precision;
        self
    }

    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }

    pub fn set_size(&mut self, size: u64) {
        self.size = size;
    }

    #[must_use]
    pub fn size(&self) -> u64 {
        self.size
    }

    #[must_use]
    pub fn render_plain(&self) -> String {
        filesize::format_size_unsigned(self.size, self.unit, self.precision)
    }

    #[must_use]
    pub fn render(&self) -> Vec<Segment<'static>> {
        vec![Segment::new(
            self.render_plain(),
            Some(progress_style(
                self.style.as_ref(),
                None,
                "progress.filesize",
                "green",
            )),
        )]
    }
}

impl Default for FileSizeColumn {
    fn default() -> Self {
        Self::new(0)
    }
}

/// A renderable that displays a total file size.
#[derive(Debug, Clone)]
pub struct TotalFileSizeColumn {
    inner: FileSizeColumn,
}

impl TotalFileSizeColumn {
    #[must_use]
    pub fn new(size: u64) -> Self {
        Self {
            inner: FileSizeColumn::new(size),
        }
    }

    #[must_use]
    pub fn unit(mut self, unit: SizeUnit) -> Self {
        self.inner = self.inner.unit(unit);
        self
    }

    #[must_use]
    pub fn precision(mut self, precision: usize) -> Self {
        self.inner = self.inner.precision(precision);
        self
    }

    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.inner = self.inner.style(style);
        self
    }

    #[must_use]
    pub fn render_plain(&self) -> String {
        self.inner.render_plain()
    }

    #[must_use]
    pub fn render(&self) -> Vec<Segment<'static>> {
        self.inner.render()
    }
}

impl Default for TotalFileSizeColumn {
    fn default() -> Self {
        Self::new(0)
    }
}

/// A renderable that displays download progress as "current/total unit".
/// Both values use the total's unit, even before the current count reaches it.
#[derive(Debug, Clone)]
pub struct DownloadColumn {
    current: u64,
    total: u64,
    unit: SizeUnit,
    precision: usize,
    current_style: Option<Style>,
    separator_style: Style,
    total_style: Option<Style>,
}

impl DownloadColumn {
    #[must_use]
    pub fn new(current: u64, total: u64) -> Self {
        Self {
            current,
            total,
            unit: SizeUnit::Decimal,
            precision: 1,
            current_style: None,
            separator_style: Style::new(),
            total_style: None,
        }
    }

    #[must_use]
    pub fn unit(mut self, unit: SizeUnit) -> Self {
        self.unit = unit;
        self
    }

    #[must_use]
    pub fn precision(mut self, precision: usize) -> Self {
        self.precision = precision;
        self
    }

    #[must_use]
    pub fn current_style(mut self, style: Style) -> Self {
        self.current_style = Some(style);
        self
    }

    #[must_use]
    pub fn total_style(mut self, style: Style) -> Self {
        self.total_style = Some(style);
        self
    }

    pub fn set_current(&mut self, current: u64) {
        self.current = current;
    }

    pub fn set_total(&mut self, total: u64) {
        self.total = total;
    }

    #[must_use]
    pub fn current(&self) -> u64 {
        self.current
    }

    #[must_use]
    pub fn total(&self) -> u64 {
        self.total
    }

    #[must_use]
    pub fn render_plain(&self) -> String {
        let (current, total) = self.render_parts(Some(self.total));
        format!("{current}/{total}")
    }

    #[must_use]
    pub fn render(&self) -> Vec<Segment<'static>> {
        self.render_with_total(Some(self.total))
    }

    fn render_parts(&self, total: Option<u64>) -> (String, String) {
        let scale = filesize::SizeScale::pick(total.unwrap_or(self.current), self.unit);
        let current = scale.format_value(self.current, self.precision);
        let total = total.map_or_else(
            || "?".to_string(),
            |total| scale.format_value(total, self.precision),
        );
        (current, format!("{total} {}", scale.suffix()))
    }

    // The task-backed column can have an unknown total; the standalone API's
    // total is always known. Both paths share numeric formatting and styling.
    fn render_with_total(&self, total: Option<u64>) -> Vec<Segment<'static>> {
        let (current, total) = self.render_parts(total);
        vec![
            Segment::new(
                current,
                Some(progress_style(
                    self.current_style.as_ref(),
                    None,
                    "progress.download",
                    "green",
                )),
            ),
            Segment::new("/", Some(self.separator_style.clone())),
            Segment::new(
                total,
                Some(progress_style(
                    self.total_style.as_ref(),
                    None,
                    "progress.download",
                    "green",
                )),
            ),
        ]
    }
}

impl Default for DownloadColumn {
    fn default() -> Self {
        Self::new(0, 0)
    }
}

/// A renderable that displays a transfer speed in human-readable format.
#[derive(Debug, Clone)]
pub struct TransferSpeedColumn {
    speed: f64,
    unit: SizeUnit,
    precision: usize,
    style: Option<Style>,
}

impl TransferSpeedColumn {
    #[must_use]
    pub fn new(speed: f64) -> Self {
        Self {
            speed,
            unit: SizeUnit::Decimal,
            precision: 1,
            style: None,
        }
    }

    #[must_use]
    pub fn from_transfer(bytes: u64, duration: Duration) -> Self {
        let secs = duration.as_secs_f64();
        #[allow(clippy::cast_precision_loss)]
        let speed = if secs > 0.0 { bytes as f64 / secs } else { 0.0 };
        Self::new(speed)
    }

    #[must_use]
    pub fn unit(mut self, unit: SizeUnit) -> Self {
        self.unit = unit;
        self
    }

    #[must_use]
    pub fn precision(mut self, precision: usize) -> Self {
        self.precision = precision;
        self
    }

    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }

    pub fn set_speed(&mut self, speed: f64) {
        self.speed = speed;
    }

    pub fn update_from_transfer(&mut self, bytes: u64, duration: Duration) {
        let secs = duration.as_secs_f64();
        #[allow(clippy::cast_precision_loss)]
        {
            self.speed = if secs > 0.0 { bytes as f64 / secs } else { 0.0 };
        }
    }

    #[must_use]
    pub fn speed(&self) -> f64 {
        self.speed
    }

    #[must_use]
    pub fn render_plain(&self) -> String {
        filesize::format_speed(self.speed, self.unit, self.precision)
    }

    #[must_use]
    pub fn render(&self) -> Vec<Segment<'static>> {
        vec![Segment::new(
            self.render_plain(),
            Some(progress_style(
                self.style.as_ref(),
                None,
                "progress.data.speed",
                "red",
            )),
        )]
    }
}

impl Default for TransferSpeedColumn {
    fn default() -> Self {
        Self::new(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells;
    use crate::style::Attributes;
    use crate::theme::Theme;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    #[test]
    fn progress_labels_bound_tab_materialization_to_the_viewport() {
        let mut text = Text::new("界\tHIDDEN");
        // A moderate stop makes the pre-fix failure safe to run. The public
        // viewport regression also covers a maximum-size stop.
        text.tab_size = 16_384;
        let visible = ProgressBar::single_line_text(&text, 8);
        assert!(
            visible.cell_len() <= 9,
            "eight-cell label materialized {} cells",
            visible.cell_len()
        );
        // Retain one overflow cell so later layout can still add an ellipsis.
        assert_eq!(visible.plain(), "界       ");
    }

    #[test]
    fn progress_label_normalization_preserves_deferred_styles_on_replaced_newlines() {
        let text = Text::from_markup("[message]A\r\nB[/]").unwrap();
        let normalized = ProgressBar::single_line_text(&text, 10);
        assert_eq!(normalized.plain(), "A B");

        for definition in [
            "red link https://example.org/task",
            "blue link https://example.org/task",
        ] {
            let console = Console::builder()
                .theme(Theme::from_style_definitions([("message", definition)], true).unwrap())
                .build();
            let segments = normalized.render_with_console(&console, "");
            let expected = Style::parse(definition).unwrap();
            assert_eq!(
                segments
                    .iter()
                    .map(|segment| segment.text.as_ref())
                    .collect::<String>(),
                "A B"
            );
            assert!(
                segments
                    .iter()
                    .all(|segment| segment.style.as_ref() == Some(&expected))
            );
        }
    }

    #[derive(Clone, Default)]
    struct ProgressOutput(Arc<Mutex<Vec<u8>>>);

    impl io::Write for ProgressOutput {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl ProgressOutput {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    fn lifecycle_progress(interactive: bool, auto_refresh: bool) -> (Progress, ProgressOutput) {
        let output = ProgressOutput::default();
        let console = Console::builder()
            .force_terminal(interactive)
            .width(48)
            .file(Box::new(output.clone()))
            .build()
            .shared();
        let progress = Progress::with_options(
            console,
            LiveOptions {
                auto_refresh,
                refresh_per_second: 50.0,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            },
        );
        progress.add_task("work", Some(2));
        (progress, output)
    }

    /// Run potentially reentrant operations away from the test thread so a
    /// regression fails with a deadline instead of hanging the entire suite.
    fn progress_lifecycle_finishes(test: impl FnOnce() + Send + 'static) {
        let (finished_tx, finished_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            test();
            finished_tx.send(()).unwrap();
        });
        match finished_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                worker.join().unwrap();
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                panic!("progress lifecycle callback deadlocked");
            }
        }
    }

    #[test]
    fn test_progress_pipe_stop_callback_is_reentrant() {
        progress_lifecycle_finishes(|| {
            let (progress, output) = lifecycle_progress(false, false);
            let weak = Arc::downgrade(&progress.inner);
            progress.set_columns(vec![Arc::new(move |_: &TaskSnapshot| {
                let handle = Progress {
                    inner: weak.upgrade().unwrap(),
                };
                assert!(!handle.is_started());
                handle.stop().unwrap();
                handle.refresh().unwrap();
                Text::new("completed work")
            })]);
            progress.start().unwrap();
            progress.stop().unwrap();
            assert!(!progress.is_started());
            assert_eq!(output.text().matches("completed work").count(), 1);
            progress.stop().unwrap();
            drop(progress);
            assert_eq!(output.text().matches("completed work").count(), 1);
        });
    }

    #[test]
    fn test_progress_initial_and_manual_refresh_callbacks_can_stop() {
        progress_lifecycle_finishes(|| {
            for stop_initial in [true, false] {
                let (progress, output) = lifecycle_progress(true, false);
                assert!(progress.console().is_interactive());
                let weak = Arc::downgrade(&progress.inner);
                let stop_next = Arc::new(AtomicBool::new(stop_initial));
                let callback_stop = Arc::clone(&stop_next);
                let calls = Arc::new(AtomicUsize::new(0));
                let callback_calls = Arc::clone(&calls);
                progress.set_columns(vec![Arc::new(move |_: &TaskSnapshot| {
                    callback_calls.fetch_add(1, Ordering::SeqCst);
                    let handle = Progress {
                        inner: weak.upgrade().unwrap(),
                    };
                    // Refreshing from a column must not recursively render it.
                    handle.refresh().unwrap();
                    if callback_stop.swap(false, Ordering::SeqCst) {
                        assert!(handle.is_started());
                        handle.stop().unwrap();
                    }
                    Text::new("final work")
                })]);
                progress.start().unwrap();
                if !stop_initial {
                    stop_next.store(true, Ordering::SeqCst);
                    progress.refresh().unwrap();
                }
                assert!(!progress.is_started());
                assert!(progress.console().live_stack_snapshot().is_empty());
                assert!(progress.console().live_driver().is_none());
                assert_eq!(
                    calls.load(Ordering::SeqCst),
                    if stop_initial { 2 } else { 3 }
                );
                assert_eq!(output.text().matches("\x1b[?25h").count(), 1);
                let before = output.text();
                progress.console().print_plain("after");
                assert_eq!(output.text(), format!("{before}after\n"));
            }
        });
    }

    #[test]
    fn test_progress_final_callback_can_restart() {
        progress_lifecycle_finishes(|| {
            for interactive in [false, true] {
                let (progress, output) = lifecycle_progress(interactive, false);
                let weak = Arc::downgrade(&progress.inner);
                let restart_once = AtomicBool::new(true);
                progress.set_columns(vec![Arc::new(move |_: &TaskSnapshot| {
                    let handle = Progress {
                        inner: weak.upgrade().unwrap(),
                    };
                    if !handle.is_started() && restart_once.swap(false, Ordering::SeqCst) {
                        handle.start().unwrap();
                        handle.refresh().unwrap();
                    }
                    Text::new("restartable work")
                })]);
                progress.start().unwrap();
                progress.stop().unwrap();
                assert!(progress.is_started(), "the callback's restart was lost");
                if interactive {
                    assert_eq!(progress.console().live_stack_snapshot().len(), 1);
                    assert_eq!(output.text().matches("\x1b[?25l").count(), 2);
                    assert_eq!(output.text().matches("\x1b[?25h").count(), 1);
                }
                progress.stop().unwrap();
                assert!(!progress.is_started());
                assert!(progress.console().live_driver().is_none());
                if interactive {
                    assert_eq!(output.text().matches("\x1b[?25h").count(), 2);
                } else {
                    assert_eq!(output.text().matches("restartable work").count(), 2);
                }
            }
        });
    }

    #[test]
    fn test_progress_concurrent_requests_during_refresh_keep_latest_state() {
        progress_lifecycle_finishes(|| {
            let (progress, output) = lifecycle_progress(true, false);
            let block_next = Arc::new(AtomicBool::new(false));
            let callback_block = Arc::clone(&block_next);
            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let release_rx = Mutex::new(release_rx);
            progress.set_columns(vec![Arc::new(move |_: &TaskSnapshot| {
                if callback_block.swap(false, Ordering::SeqCst) {
                    entered_tx.send(()).unwrap();
                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(2))
                        .unwrap();
                }
                Text::new("concurrent work")
            })]);
            progress.start().unwrap();
            block_next.store(true, Ordering::SeqCst);
            let refreshing = progress.clone();
            let worker = std::thread::spawn(move || refreshing.refresh().unwrap());
            entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            progress.stop().unwrap();
            assert!(!progress.is_started());
            progress.start().unwrap();
            assert!(progress.is_started());
            release_tx.send(()).unwrap();
            worker.join().unwrap();
            assert_eq!(progress.console().live_stack_snapshot().len(), 1);
            assert_eq!(output.text().matches("\x1b[?25l").count(), 1);
            assert!(!output.text().contains("\x1b[?25h"));
            progress.stop().unwrap();
            assert!(progress.console().live_driver().is_none());
            assert_eq!(output.text().matches("\x1b[?25h").count(), 1);
        });
    }

    #[test]
    fn test_progress_worker_callback_stop_during_concurrent_shutdown() {
        progress_lifecycle_finishes(|| {
            let (progress, output) = lifecycle_progress(true, true);
            let weak = Arc::downgrade(&progress.inner);
            let block_next = Arc::new(AtomicBool::new(false));
            let callback_block = Arc::clone(&block_next);
            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let release_rx = Mutex::new(release_rx);
            progress.set_columns(vec![Arc::new(move |_: &TaskSnapshot| {
                if callback_block.swap(false, Ordering::SeqCst) {
                    entered_tx.send(()).unwrap();
                    release_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(2))
                        .unwrap();
                    let handle = Progress {
                        inner: weak.upgrade().unwrap(),
                    };
                    handle.stop().unwrap();
                }
                Text::new("worker finished")
            })]);
            progress.start().unwrap();
            block_next.store(true, Ordering::SeqCst);
            entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();
            let stopping = progress.clone();
            let stopper = std::thread::spawn(move || stopping.stop().unwrap());
            let deadline = Instant::now() + Duration::from_secs(2);
            while progress.is_started() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(!progress.is_started());
            release_tx.send(()).unwrap();
            stopper.join().unwrap();
            assert!(progress.console().live_driver().is_none());
            assert_eq!(output.text().matches("\x1b[?25h").count(), 1);
        });
    }

    #[test]
    fn test_progress_start_error_releases_lifecycle_driver() {
        struct FailOnce(ProgressOutput, bool);
        impl io::Write for FailOnce {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if std::mem::take(&mut self.1) {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "startup failure"));
                }
                io::Write::write(&mut self.0, bytes)
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        progress_lifecycle_finishes(|| {
            let output = ProgressOutput::default();
            let console = Console::builder()
                .force_terminal(true)
                .file(Box::new(FailOnce(output.clone(), true)))
                .build()
                .shared();
            let progress = Progress::with_options(
                console,
                LiveOptions {
                    auto_refresh: false,
                    redirect_stdout: false,
                    redirect_stderr: false,
                    ..LiveOptions::default()
                },
            );
            assert_eq!(
                progress.start().unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
            assert!(!progress.is_started());
            progress.start().unwrap();
            assert!(progress.is_started());
            progress.stop().unwrap();
            assert!(progress.console().live_driver().is_none());
            assert_eq!(output.text().matches("\x1b[?25l").count(), 1);
        });
    }

    #[test]
    fn test_progress_column_panic_releases_lifecycle_driver() {
        progress_lifecycle_finishes(|| {
            let (progress, output) = lifecycle_progress(false, false);
            progress.set_columns(vec![Arc::new(|_: &TaskSnapshot| -> Text {
                panic!("column failed");
            })]);
            progress.start().unwrap();
            let stopped =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| progress.stop()));
            assert!(stopped.is_err());
            progress.set_columns(vec![Arc::new(|_: &TaskSnapshot| {
                Text::new("recovered work")
            })]);
            progress.start().unwrap();
            progress.stop().unwrap();
            assert!(!progress.is_started());
            assert_eq!(output.text().matches("recovered work").count(), 1);
        });
    }

    #[test]
    fn progress_retries_after_initial_column_panic() {
        for restart_from_column in [false, true] {
            let (progress, output) = lifecycle_progress(true, false);
            let first = AtomicBool::new(true);
            let weak = Arc::downgrade(&progress.inner);
            progress.set_columns(vec![Arc::new(move |_: &TaskSnapshot| {
                if first.swap(false, Ordering::SeqCst) {
                    if restart_from_column {
                        let handle = Progress {
                            inner: weak.upgrade().unwrap(),
                        };
                        handle.stop().unwrap();
                        handle.start().unwrap();
                    }
                    panic!("initial column failed");
                }
                Text::new("retry succeeded")
            })]);
            let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| progress.start()))
                .expect_err("first startup must propagate the column panic");
            assert_eq!(panic.downcast_ref::<&str>(), Some(&"initial column failed"));
            assert_eq!(progress.is_started(), restart_from_column);
            assert_eq!(
                progress.console().live_driver().is_some(),
                restart_from_column
            );
            progress.start().unwrap();
            assert!(output.text().contains("retry succeeded"));
            progress.stop().unwrap();
            assert_eq!(output.text().matches("\x1b[?25h").count(), 2);
        }
    }

    #[test]
    fn dropping_progress_during_unwind_skips_user_columns() {
        for interactive in [false, true] {
            let (progress, output) = lifecycle_progress(interactive, false);
            let console = Arc::clone(progress.console());
            let calls = Arc::new(AtomicUsize::new(0));
            let count = Arc::clone(&calls);
            progress.set_columns(vec![Arc::new(move |_: &TaskSnapshot| {
                count.fetch_add(1, Ordering::SeqCst);
                Text::new("work")
            })]);
            progress.start().unwrap();
            let before = calls.load(Ordering::SeqCst);
            let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                let _progress = progress;
                panic!("application failed");
            }))
            .unwrap_err();
            assert_eq!(panic.downcast_ref::<&str>(), Some(&"application failed"));
            assert_eq!(calls.load(Ordering::SeqCst), before);
            assert!(console.live_driver().is_none());
            assert_eq!(
                output.text().matches("\x1b[?25h").count(),
                usize::from(interactive)
            );
        }
    }

    fn task_at(now: Instant, total: Option<u64>) -> ProgressTask {
        ProgressTask::new(
            TaskId(0),
            Text::new("work"),
            TaskOptions {
                total,
                ..TaskOptions::default()
            },
            now,
        )
    }

    #[test]
    fn progress_bar_resolves_active_themes_and_retains_standalone_styles() {
        let console = Console::builder()
            .width(50)
            .theme(
                Theme::from_style_definitions(
                    [
                        ("bar.complete", "bold red"),
                        ("bar.back", "dim blue"),
                        ("bar.pulse", "underline yellow"),
                        ("bar.finished", "italic magenta"),
                        ("progress.description", "bold cyan"),
                        ("progress.percentage", "underline white"),
                    ],
                    true,
                )
                .unwrap(),
            )
            .build();
        let mut label = Text::styled(
            "work",
            Style::parse("italic link https://example.org/job").unwrap(),
        );
        label.stylize(0, 1, Style::parse("not bold green").unwrap());
        let mut bar = ProgressBar::with_total(100)
            .description(label.clone())
            .width(8)
            .show_brackets(false)
            .show_eta(false);
        bar.update(50);
        let assert_style = |segments: &[Segment<'_>], text: &str, style: &str| {
            assert!(
                segments.iter().any(|segment| segment.text == text
                    && segment.style == Some(Style::parse(style).unwrap())),
                "missing {text:?} / {style}: {segments:?}"
            );
        };
        let standalone = bar.render(50);
        let themed = Renderable::render(&bar, &console, &console.options());
        assert_style(&standalone, "████", "green");
        assert_style(&themed, "████", "bold red");
        assert_style(&themed, "░░░", "dim blue");
        assert_style(&themed, "▓", "underline yellow");
        assert_style(
            &themed,
            "w",
            "not bold italic green link https://example.org/job",
        );
        for text in ["ork", " "] {
            assert_style(
                &themed,
                text,
                "bold italic cyan link https://example.org/job",
            );
        }
        assert_style(&themed, " 50%", "underline white");
        assert_eq!(bar.description.as_ref(), Some(&label));
        {
            let _guard = console.use_theme(
                Theme::from_style_definitions([("bar.complete", "blue")], true).unwrap(),
                true,
            );
            assert_style(
                &Renderable::render(&bar, &console, &console.options()),
                "████",
                "blue",
            );
        }
        assert_style(
            &Renderable::render(&bar, &console, &console.options()),
            "████",
            "bold red",
        );
        bar.finish();
        assert_style(
            &Renderable::render(&bar, &console, &console.options()),
            "████████",
            "italic magenta",
        );
        bar.finished_message = Some("Complete".to_string());
        assert_style(
            &Renderable::render(&bar, &console, &console.options()),
            "✓ Complete",
            "italic magenta",
        );
        assert_style(&bar.render(50), "✓ Complete", "green");
        let explicit = bar.completed_style(Style::new());
        let segments = Renderable::render(&explicit, &console, &console.options());
        assert_eq!(segments[0].text, "✓ Complete");
        assert_eq!(
            segments[0].style,
            Some(Style::new()),
            "an explicitly empty style must suppress the theme default",
        );
    }

    #[test]
    fn themed_progress_metrics_keep_styles_when_compact_layout_selects_fields() {
        let console = Console::builder()
            .width(120)
            .theme(
                Theme::from_style_definitions(
                    [
                        ("progress.percentage", "red"),
                        ("progress.elapsed", "blue"),
                        ("progress.remaining", "green"),
                        ("progress.data.speed", "magenta"),
                        ("progress.download", "yellow"),
                    ],
                    true,
                )
                .unwrap(),
            )
            .build();
        let mut bar = ProgressBar::with_total(100)
            .show_elapsed(true)
            .show_speed(true)
            .show_file_size(true)
            .total_bytes(1_000)
            .width(12);
        bar.start_time = Some(Instant::now().checked_sub(Duration::from_secs(2)).unwrap());
        bar.update(25);
        for (role, expected) in [
            ("progress.percentage", "%"),
            ("progress.elapsed", "s"),
            ("progress.remaining", "ETA"),
            ("progress.data.speed", "/s"),
            ("progress.download", "bytes"),
        ] {
            assert!(
                Renderable::render(&bar, &console, &console.options())
                    .iter()
                    .any(|segment| segment.text.contains(expected)
                        && segment.style.as_ref() == Some(&console.get_style(role))),
                "missing semantic field {role}"
            );
        }
        for width in [1, 2, 3, 4, 8, 12, 20, 30] {
            let themed = Renderable::render(&bar, &console, &console.options().update_width(width));
            let plain: String = themed.iter().map(|segment| segment.text.as_ref()).collect();
            assert!(cells::cell_len(plain.trim_end_matches('\n')) <= width);
            assert_eq!(plain, bar.render_plain(width));
            if let Some(percentage) = themed.iter().find(|segment| segment.text.contains('%')) {
                assert_eq!(
                    percentage.style,
                    Some(console.get_style("progress.percentage"))
                );
            }
        }
    }

    #[test]
    fn default_progress_rows_use_the_rendering_console_and_exact_completion() {
        let owner = Console::builder().force_terminal(false).build().shared();
        let progress = Progress::new(owner);
        let label = Text::styled(
            "work",
            Style::new().italic().link("https://example.org/work"),
        );
        let id = progress.add_task(label, Some(10));
        progress.update(id, 5).unwrap();
        progress.add_task("waiting", None);
        let console = Console::builder()
            .width(50)
            .theme(
                Theme::from_style_definitions(
                    [
                        ("progress.description", "bold cyan"),
                        ("progress.percentage", "red"),
                        ("progress.spinner", "underline blue"),
                        ("bar.complete", "green"),
                        ("bar.finished", "magenta"),
                    ],
                    true,
                )
                .unwrap(),
            )
            .build();
        let segments = Renderable::render(&progress, &console, &console.options());
        assert!(segments.iter().any(|segment| segment.text == "work"
            && segment.style
                == Some(Style::parse("bold italic cyan link https://example.org/work").unwrap())));
        assert!(segments.iter().any(|segment| segment.text.contains('%')
            && segment.style == Some(console.get_style("progress.percentage"))));
        assert!(
            segments
                .iter()
                .any(|segment| segment.style == Some(console.get_style("progress.spinner")))
        );
        progress.set_total(id, Some(u64::MAX)).unwrap();
        progress.update(id, u64::MAX - 1).unwrap();
        let snapshot = progress.task(id).unwrap();
        assert!(!snapshot.finished);
        assert!(snapshot.percentage() < 100.0);
        let mut bar = ProgressBar::new();
        snapshot.configure_bar(&mut bar);
        assert!(!bar.is_finished());
        assert!(bar.progress() < 1.0);
        progress.advance(id, 1).unwrap();
        progress.task(id).unwrap().configure_bar(&mut bar);
        assert!(bar.is_finished());
        assert_eq!(bar.progress(), 1.0);
    }

    #[test]
    fn test_progress_task_pauses_resumes_and_freezes_completion() {
        let start = Instant::now();
        let mut task = task_at(start, Some(100));
        task.set_completed(20, start + Duration::from_secs(2));
        let snapshot = task.snapshot_at(start + Duration::from_secs(2));
        assert_eq!(snapshot.elapsed, Some(Duration::from_secs(2)));
        assert_eq!(snapshot.speed, Some(10.0));
        assert_eq!(snapshot.time_remaining, Some(Duration::from_secs(8)));

        task.paused = true;
        task.reconcile_clock(start + Duration::from_secs(3));
        assert_eq!(
            task.snapshot_at(start + Duration::from_secs(50)).elapsed,
            Some(Duration::from_secs(3))
        );
        task.paused = false;
        task.reconcile_clock(start + Duration::from_secs(50));
        task.set_completed(100, start + Duration::from_secs(52));
        let finished = task.snapshot_at(start + Duration::from_secs(100));
        assert_eq!(finished.elapsed, Some(Duration::from_secs(5)));
        assert!(finished.finished);
        assert!(!finished.running);
        assert_eq!(finished.time_remaining, Some(Duration::ZERO));
    }

    #[test]
    fn test_progress_task_delayed_start_and_regression() {
        let start = Instant::now();
        let mut task = ProgressTask::new(
            TaskId(1),
            Text::new("queued"),
            TaskOptions {
                start: false,
                completed: 25,
                ..TaskOptions::default()
            },
            start,
        );
        assert_eq!(
            task.snapshot_at(start + Duration::from_secs(100)).elapsed,
            None
        );
        task.started = true;
        task.paused = false;
        task.reconcile_clock(start + Duration::from_secs(100));
        task.set_completed(50, start + Duration::from_secs(105));
        assert_eq!(
            task.snapshot_at(start + Duration::from_secs(105)).speed,
            Some(5.0)
        );
        task.set_completed(10, start + Duration::from_secs(106));
        assert_eq!(
            task.snapshot_at(start + Duration::from_secs(106)).speed,
            None
        );
        task.set_completed(20, start + Duration::from_secs(108));
        assert_eq!(
            task.snapshot_at(start + Duration::from_secs(108)).speed,
            Some(5.0)
        );
    }

    #[test]
    fn test_progress_samples_are_bounded_and_expire() {
        let start = Instant::now();
        let mut task = task_at(start, None);
        for count in 1..=5000 {
            task.set_completed(count, start + Duration::from_millis(count));
        }
        assert_eq!(task.samples.len(), MAX_PROGRESS_SAMPLES);
        let snapshot = task.snapshot_at(start + Duration::from_secs(5));
        assert!((snapshot.speed.unwrap() - 1000.0).abs() < 1e-8);
        assert_eq!(snapshot.time_remaining, None);
        assert!(!snapshot.finished);
        assert_eq!(
            task.snapshot_at(start + Duration::from_secs(36)).speed,
            None
        );
    }

    #[test]
    fn test_progress_ids_reset_and_unknown_task_errors() {
        let progress = Progress::new(Console::builder().force_terminal(false).build().shared());
        let first = progress.add_task("first", Some(5));
        let second = progress.add_task("second", None);
        progress.update(first, 5).unwrap();
        assert!(progress.task(first).unwrap().finished);
        progress.reset(first).unwrap();
        let reset = progress.task(first).unwrap();
        assert_eq!(reset.completed, 0);
        assert!(reset.running);
        assert!(!reset.finished);
        assert_eq!(reset.speed, None);
        progress.remove_task(first).unwrap();
        assert_eq!(
            progress.advance(first, 1),
            Err(ProgressError::UnknownTask(first))
        );
        let third = progress.add_task("third", Some(0));
        assert!(third.value() > second.value());
        assert_eq!(
            progress
                .tasks()
                .iter()
                .map(|task| task.id)
                .collect::<Vec<_>>(),
            vec![second, third]
        );
        assert!(!progress.finished());
        progress.finish_task(second).unwrap();
        assert!(progress.finished());
    }

    #[test]
    fn test_progress_total_changes_reopen_and_overflow_is_atomic() {
        let progress = Progress::new(Console::builder().force_terminal(false).build().shared());
        let id = progress.add_task("work", Some(10));
        progress.update(id, 10).unwrap();
        progress.set_total(id, Some(20)).unwrap();
        let reopened = progress.task(id).unwrap();
        assert!(!reopened.finished);
        assert!(reopened.running);
        assert_eq!(reopened.speed, None);
        progress.update(id, 25).unwrap();
        progress.finish_task(id).unwrap();
        let overcomplete = progress.task(id).unwrap();
        assert_eq!(overcomplete.total, Some(20));
        assert_eq!(overcomplete.completed, 25);
        progress.set_total(id, None).unwrap();
        assert_eq!(progress.task(id).unwrap().time_remaining, None);
        progress.update(id, u64::MAX).unwrap();
        assert_eq!(
            progress.advance(id, 1),
            Err(ProgressError::CounterOverflow(id))
        );
        assert_eq!(progress.task(id).unwrap().completed, u64::MAX);
    }

    #[test]
    fn task_update_reopens_finishes_and_validates_before_publishing() {
        let progress = Progress::new(Console::new().shared());
        let id = progress.add_task("queued", Some(0));
        progress.set_field(id, "owner", "worker").unwrap();
        let label = Text::styled("archive", Style::new().link("https://example.org/archive"));
        progress
            .update_task(
                id,
                TaskUpdate {
                    total: TaskTotalUpdate::Known(12),
                    completed: Some(4),
                    description: Some(Text::new("transfer")),
                    visible: Some(false),
                    fields: [("file".into(), label.clone())].into(),
                    ..TaskUpdate::default()
                },
            )
            .unwrap();
        let active = progress.task(id).unwrap();
        assert!(active.running && !active.finished && !active.visible);
        assert_eq!(active.remaining(), Some(8));
        assert_eq!(active.speed, None);
        assert_eq!(active.description.plain(), "transfer");
        assert_eq!(active.fields["file"], label);
        assert_eq!(active.fields["owner"].plain(), "worker");

        progress
            .update_task(
                id,
                TaskUpdate {
                    advance: 8,
                    visible: Some(true),
                    ..TaskUpdate::default()
                },
            )
            .unwrap();
        let frozen = progress.task(id).unwrap();
        assert!(frozen.finished && !frozen.running && frozen.visible);

        let rejected = TaskUpdate {
            advance: u64::MAX,
            total: TaskTotalUpdate::Unknown,
            description: Some(Text::new("rejected")),
            visible: Some(false),
            fields: [("file".into(), Text::new("rejected"))].into(),
            ..TaskUpdate::default()
        };
        assert_eq!(
            progress.update_task(id, rejected.clone()),
            Err(ProgressError::CounterOverflow(id))
        );
        let after = progress.task(id).unwrap();
        assert_eq!(after.completed, frozen.completed);
        assert_eq!(after.total, frozen.total);
        assert_eq!(after.description, frozen.description);
        assert_eq!(after.fields, frozen.fields);
        assert_eq!(after.visible, frozen.visible);
        assert_eq!(after.elapsed, frozen.elapsed);
        assert_eq!(after.speed, frozen.speed);

        progress
            .update_task(
                id,
                TaskUpdate {
                    completed: Some(2),
                    ..rejected.clone()
                },
            )
            .unwrap();
        let unknown = progress.task(id).unwrap();
        assert!(unknown.running);
        assert_eq!(unknown.total, None);
        assert_eq!(unknown.completed, 2);
        assert_eq!(unknown.speed, None);
        progress.remove_task(id).unwrap();
        assert_eq!(
            progress.update_task(id, rejected),
            Err(ProgressError::UnknownTask(id))
        );
    }

    #[test]
    fn concurrent_task_snapshots_keep_counts_and_fields_in_the_same_phase() {
        let progress = Progress::new(Console::new().shared());
        let id = progress.add_task("work", Some(1));
        progress.set_field(id, "phase", "0").unwrap();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                barrier.wait();
                for phase in 1..=500 {
                    progress
                        .update_task(
                            id,
                            TaskUpdate {
                                advance: 1,
                                total: TaskTotalUpdate::Known(phase + 1),
                                fields: [("phase".into(), Text::new(phase.to_string()))].into(),
                                ..TaskUpdate::default()
                            },
                        )
                        .unwrap();
                }
            });
            barrier.wait();
            for _ in 0..500 {
                let snapshot = progress.task(id).unwrap();
                assert_eq!(snapshot.total, Some(snapshot.completed + 1));
                assert_eq!(
                    snapshot.fields["phase"].plain(),
                    snapshot.completed.to_string()
                );
            }
        });
        assert_eq!(progress.task(id).unwrap().completed, 500);
    }

    #[test]
    fn test_progress_render_bounds_styles_visibility_and_animation() {
        let now = Instant::now();
        let mut task = task_at(now, None);
        task.description = Text::new("下载界面\nsecond line");
        task.description.set_style(
            Style::new()
                .bold()
                .color_str("red")
                .unwrap()
                .link("https://example.com/task"),
        );
        task.description.stylize(0, 2, Style::new().underline());
        let early = task.snapshot_at(now);
        let late = task.snapshot_at(now + Duration::from_millis(160));
        let first: String = ProgressDisplay::render_row(&early, 40, None)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        let next: String = ProgressDisplay::render_row(&late, 40, None)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_ne!(
            first, next,
            "indeterminate tasks must animate without updates"
        );
        task.paused = true;
        task.reconcile_clock(now + Duration::from_millis(160));
        let paused = task.snapshot_at(now + Duration::from_secs(50));
        let paused_line: String = ProgressDisplay::render_row(&paused, 40, None)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(
            paused_line, next,
            "pausing must freeze the current spinner frame"
        );
        for width in 1..=45 {
            let segments = ProgressDisplay::render_row(&late, width, None);
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(plain.lines().count(), 1);
            assert!(
                cells::cell_len(plain.trim_end_matches('\n')) <= width,
                "width={width}, {plain:?}"
            );
        }
        assert!(
            ProgressDisplay::render_row(&late, 40, None)
                .iter()
                .any(|segment| {
                    segment.text.contains('下')
                        && segment.style.as_ref().is_some_and(|style| {
                            style
                                .attributes
                                .contains(Attributes::BOLD | Attributes::UNDERLINE)
                                && style.color == task.description.style().color
                                && style.link.as_deref() == Some("https://example.com/task")
                        })
                })
        );

        let console = Console::new();
        let mut hidden = late.clone();
        hidden.visible = false;
        let display = ProgressDisplay {
            tasks: vec![hidden],
            columns: None,
        };
        assert_eq!(
            display.render(&console, &console.options()),
            Vec::<Segment<'_>>::new()
        );
    }

    #[test]
    fn test_progress_snapshot_changes_do_not_mutate_shared_tasks() {
        let progress = Progress::new(Console::builder().force_terminal(false).build().shared());
        let id = progress.add_task("original", Some(10));
        let mut snapshot = progress.task(id).unwrap();
        snapshot.description.append(" changed");
        snapshot.completed = 999;
        let current = progress.task(id).unwrap();
        assert_eq!(current.description.plain(), "original");
        assert_eq!(current.completed, 0);
        progress.set_description(id, "renamed").unwrap();
        progress.set_visible(id, false).unwrap();
        progress.stop_task(id).unwrap();
        let paused = progress.task(id).unwrap();
        assert_eq!(paused.description.plain(), "renamed");
        assert!(!paused.visible);
        assert!(!paused.running);
        progress.start_task(id).unwrap();
        assert!(progress.task(id).unwrap().running);
    }

    #[test]
    fn test_progress_render_releases_task_lock_before_output() {
        type SharedProgressState = Arc<Mutex<ProgressState>>;
        struct InspectWriter {
            state: Arc<Mutex<Option<SharedProgressState>>>,
            inspected: Arc<AtomicBool>,
        }
        impl io::Write for InspectWriter {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if let Some(state) = lock_recover(&self.state).as_ref() {
                    assert!(state.try_lock().is_ok(), "task state held during output");
                    self.inspected.store(true, Ordering::SeqCst);
                }
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let state = Arc::new(Mutex::new(None));
        let inspected = Arc::new(AtomicBool::new(false));
        let console = Console::builder()
            .force_terminal(false)
            .file(Box::new(InspectWriter {
                state: Arc::clone(&state),
                inspected: Arc::clone(&inspected),
            }))
            .build()
            .shared();
        let progress = Progress::new(console);
        *lock_recover(&state) = Some(Arc::clone(&progress.inner.state));
        progress.add_task("work", Some(1));
        progress.start().unwrap();
        progress.stop().unwrap();
        assert!(inspected.load(Ordering::SeqCst));
    }

    #[test]
    fn test_progress_bar_new() {
        let bar = ProgressBar::new();
        assert!((bar.progress() - 0.0).abs() < f64::EPSILON);
        assert!(!bar.is_finished());
    }

    #[test]
    fn test_progress_bar_with_total() {
        let mut bar = ProgressBar::with_total(100);
        bar.update(50);
        assert!((bar.progress() - 0.5).abs() < f64::EPSILON);
    }

    #[test]
    fn test_progress_bar_set_progress() {
        let mut bar = ProgressBar::new();
        bar.set_progress(0.75);
        assert!((bar.progress() - 0.75).abs() < f64::EPSILON);
    }

    #[test]
    fn test_progress_bar_advance() {
        let mut bar = ProgressBar::with_total(10);
        bar.advance(3);
        assert!((bar.progress() - 0.3).abs() < f64::EPSILON);
        bar.advance(2);
        assert!((bar.progress() - 0.5).abs() < f64::EPSILON);
    }

    #[test]
    fn test_progress_bar_finish() {
        let mut bar = ProgressBar::new();
        bar.finish();
        assert!(bar.is_finished());
        assert!((bar.progress() - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_progress_bar_render() {
        let mut bar = ProgressBar::new().width(20).show_brackets(true);
        bar.set_progress(0.5);
        let segments = bar.render(80);
        assert_ne!(segments.len(), 0);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains('['));
        assert!(text.contains(']'));
        assert!(text.contains('%'));
    }

    #[test]
    fn test_progress_bar_render_plain() {
        let mut bar = ProgressBar::new().width(10).show_brackets(false);
        bar.set_progress(0.5);
        let plain = bar.render_plain(40);
        assert_ne!(plain, "");
    }

    #[test]
    fn test_progress_bar_styles() {
        for style in [
            BarStyle::Ascii,
            BarStyle::Block,
            BarStyle::Line,
            BarStyle::Dots,
        ] {
            let mut bar = ProgressBar::new().bar_style(style).width(10);
            bar.set_progress(0.5);
            let segments = bar.render(40);
            assert_ne!(segments.len(), 0);
        }
    }

    #[test]
    fn test_progress_bar_with_description() {
        let mut bar = ProgressBar::new().description("Downloading").width(20);
        bar.set_progress(0.5);
        let plain = bar.render_plain(80);
        assert!(plain.contains("Downloading"));
    }

    #[test]
    fn test_progress_bar_description_preserves_spans() {
        let mut desc = Text::new("Download");
        desc.stylize(0, 8, Style::new().bold());
        let bar = ProgressBar::new().description(desc).width(20);
        let segments = bar.render(80);
        let has_bold = segments.iter().any(|seg| {
            seg.text.contains("Download")
                && seg
                    .style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
        });
        assert!(has_bold, "description should preserve span styles");
    }

    #[test]
    fn test_progress_bar_finished_message() {
        let mut bar = ProgressBar::new().finished_message("Done!").width(20);
        bar.finish();
        let plain = bar.render_plain(80);
        assert!(plain.contains("Done!"));
        assert!(plain.contains('✓'));
    }

    #[test]
    fn test_spinner_next_frame() {
        let mut spinner = Spinner::simple();
        assert_eq!(spinner.next_frame(), "|");
        assert_eq!(spinner.next_frame(), "/");
        assert_eq!(spinner.next_frame(), "-");
        assert_eq!(spinner.next_frame(), "\\");
        assert_eq!(spinner.next_frame(), "|"); // Wraps around
    }

    #[test]
    fn test_spinner_current_frame() {
        let spinner = Spinner::simple();
        assert_eq!(spinner.current_frame(), "|");
        assert_eq!(spinner.current_frame(), "|"); // Doesn't advance
    }

    #[test]
    fn test_spinner_render() {
        let spinner = Spinner::dots();
        let segment = spinner.render();
        assert!(!segment.text.is_empty());
    }

    #[test]
    fn test_bar_style_chars() {
        assert_eq!(BarStyle::Ascii.completed_char(), "#");
        assert_eq!(BarStyle::Ascii.remaining_char(), "-");
        assert_eq!(BarStyle::Block.completed_char(), "\u{2588}");
        assert_eq!(BarStyle::Block.remaining_char(), "\u{2591}");
    }

    #[test]
    fn test_ascii_bar() {
        let mut bar = ascii_bar();
        bar.set_progress(0.5);
        let plain = bar.render_plain(40);
        assert!(plain.contains('#'));
        assert!(plain.contains('-'));
    }

    #[test]
    fn test_format_duration() {
        assert_eq!(ProgressBar::format_duration(Duration::from_secs(30)), "30s");
        assert_eq!(
            ProgressBar::format_duration(Duration::from_secs(90)),
            "1:30"
        );
        assert_eq!(
            ProgressBar::format_duration(Duration::from_secs(3661)),
            "1:01:01"
        );
    }

    #[test]
    fn test_progress_clamp() {
        let mut bar = ProgressBar::new();
        bar.set_progress(-0.5);
        assert!((bar.progress() - 0.0).abs() < f64::EPSILON);
        bar.set_progress(1.5);
        assert!((bar.progress() - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_update_clamps_progress() {
        let mut bar = ProgressBar::with_total(10);
        bar.update(15);
        assert!((bar.progress() - 1.0).abs() < f64::EPSILON);
        assert!(bar.is_finished());
    }

    // -------------------------------------------------------------------------
    // File Size / Transfer Progress Tests
    // -------------------------------------------------------------------------

    #[test]
    fn test_for_download() {
        let bar = ProgressBar::for_download(1_000_000);
        assert_eq!(bar.total_bytes_value(), Some(1_000_000));
        assert!(bar.show_file_size);
        assert!(bar.show_transfer_speed);
    }

    #[test]
    fn test_update_bytes() {
        let mut bar = ProgressBar::for_download(1_000_000);
        bar.update_bytes(500_000);
        assert_eq!(bar.transferred_bytes(), 500_000);
        assert!((bar.progress() - 0.5).abs() < f64::EPSILON);
    }

    #[test]
    fn test_advance_bytes() {
        let mut bar = ProgressBar::for_download(1_000_000);
        bar.advance_bytes(250_000);
        bar.advance_bytes(250_000);
        assert_eq!(bar.transferred_bytes(), 500_000);
        assert!((bar.progress() - 0.5).abs() < f64::EPSILON);
    }

    #[test]
    fn test_format_file_size_decimal() {
        let mut bar = ProgressBar::for_download(10_000_000);
        bar.update_bytes(1_500_000);
        assert_eq!(bar.format_file_size(), "1.5 MB");
        assert_eq!(bar.format_total_size(), Some("10.0 MB".to_string()));
    }

    #[test]
    fn test_format_file_size_binary() {
        let mut bar = ProgressBar::for_download(10_485_760) // 10 MiB
            .use_binary_units(true);
        bar.update_bytes(1_572_864); // 1.5 MiB
        assert_eq!(bar.format_file_size(), "1.5 MiB");
        assert_eq!(bar.format_total_size(), Some("10.0 MiB".to_string()));
    }

    #[test]
    fn test_render_with_file_size() {
        let mut bar = ProgressBar::for_download(10_000_000)
            .width(20)
            .show_percentage(false)
            .show_eta(false);
        bar.update_bytes(5_000_000);
        let plain = bar.render_plain(100);
        // Should contain file size info
        assert!(plain.contains("MB") || plain.contains("bytes"));
    }

    #[test]
    fn test_total_bytes_builder() {
        let bar = ProgressBar::new()
            .total_bytes(2_000_000)
            .show_file_size(true)
            .show_transfer_speed(true);
        assert_eq!(bar.total_bytes_value(), Some(2_000_000));
        assert!(bar.show_file_size);
        assert!(bar.show_transfer_speed);
    }

    #[test]
    fn test_use_binary_units() {
        let bar = ProgressBar::for_download(1024).use_binary_units(true);
        assert!(bar.use_binary_units);

        let bar_decimal = ProgressBar::for_download(1000).use_binary_units(false);
        assert!(!bar_decimal.use_binary_units);
    }

    #[test]
    fn test_download_finishes_at_100() {
        let mut bar = ProgressBar::for_download(1_000_000);
        bar.update_bytes(1_000_000);
        assert!(bar.is_finished());
        assert!((bar.progress() - 1.0).abs() < f64::EPSILON);
    }

    // =========================================================================
    // Standalone Column Tests
    // =========================================================================

    #[test]
    fn test_file_size_column_decimal() {
        let column = FileSizeColumn::new(1_500_000);
        assert_eq!(column.render_plain(), "1.5 MB");
        assert_eq!(column.size(), 1_500_000);
    }

    #[test]
    fn test_file_size_column_binary() {
        let column = FileSizeColumn::new(1_048_576).unit(SizeUnit::Binary);
        assert_eq!(column.render_plain(), "1.0 MiB");
    }

    #[test]
    fn test_file_size_column_precision() {
        let column = FileSizeColumn::new(1_234_567).precision(2);
        assert_eq!(column.render_plain(), "1.23 MB");
    }

    #[test]
    fn test_file_size_column_set_size() {
        let mut column = FileSizeColumn::new(1000);
        column.set_size(2_000_000);
        assert_eq!(column.size(), 2_000_000);
        assert_eq!(column.render_plain(), "2.0 MB");
    }

    #[test]
    fn test_total_file_size_column() {
        let column = TotalFileSizeColumn::new(10_000_000);
        assert_eq!(column.render_plain(), "10.0 MB");
    }

    #[test]
    fn test_size_columns_preserve_full_unsigned_counts() {
        assert_eq!(FileSizeColumn::new(u64::MAX).render_plain(), "18.4 EB");
        assert_eq!(
            TotalFileSizeColumn::new(u64::MAX)
                .unit(SizeUnit::Binary)
                .render_plain(),
            "16.0 EiB"
        );
    }

    #[test]
    fn test_download_column() {
        let column = DownloadColumn::new(1_500_000, 10_000_000);
        assert_eq!(column.render_plain(), "1.5/10.0 MB");
        assert_eq!(column.current(), 1_500_000);
        assert_eq!(column.total(), 10_000_000);
    }

    #[test]
    fn test_download_column_binary() {
        let column = DownloadColumn::new(1_048_576, 10_485_760).unit(SizeUnit::Binary);
        assert_eq!(column.render_plain(), "1.0/10.0 MiB");
    }

    #[test]
    fn test_download_column_common_units_match_python_reference() {
        // Independent values from rich.progress.DownloadColumn.render, Python
        // Rich v13.9.4 (43d3b04725ab9731727fb1126e35980c62f32377).
        let cases = [
            (0, 0, SizeUnit::Decimal, "0/0 bytes"),
            (500, 1000, SizeUnit::Decimal, "0.5/1.0 kB"),
            (0, 10_000_000, SizeUnit::Decimal, "0.0/10.0 MB"),
            (2000, 1000, SizeUnit::Decimal, "2.0/1.0 kB"),
            (123, 0, SizeUnit::Decimal, "123/0 bytes"),
            (512, 1024, SizeUnit::Binary, "0.5/1.0 KiB"),
            (1024, 1_048_576, SizeUnit::Binary, "0.0/1.0 MiB"),
            (u64::MAX, u64::MAX, SizeUnit::Decimal, "18.4/18.4 EB"),
            (u64::MAX, u64::MAX, SizeUnit::Binary, "16.0/16.0 EiB"),
        ];
        for (current, total, unit, expected) in cases {
            let column = DownloadColumn::new(current, total).unit(unit);
            assert_eq!(column.render_plain(), expected);
            let rendered: String = column
                .render()
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(rendered, expected);
        }
    }

    #[test]
    fn test_download_column_precision_styles_and_unknown_total() {
        let current_style = Style::new().bold().link("https://example.com/file");
        let total_style = Style::new().underline();
        let column = DownloadColumn::new(512, 1024)
            .unit(SizeUnit::Binary)
            .precision(3)
            .current_style(current_style.clone())
            .total_style(total_style.clone());
        assert_eq!(column.render_plain(), "0.500/1.000 KiB");
        let segments = column.render();
        assert_eq!(segments[0].text, "0.500");
        assert_eq!(segments[0].style, Some(current_style));
        assert_eq!(segments[1].text, "/");
        assert_eq!(segments[2].text, "1.000 KiB");
        assert_eq!(segments[2].style, Some(total_style));

        // Python Rich v13.9.4 also selects the completed count's unit when
        // total is unknown, with a single suffix after the question mark.
        let column = DownloadColumn::new(1500, 0);
        let segments = column.render_with_total(None);
        let rendered: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(rendered, "1.5/? kB");
    }

    #[test]
    fn test_download_column_update() {
        let mut column = DownloadColumn::new(0, 1000);
        column.set_current(500);
        assert_eq!(column.current(), 500);
        column.set_total(2000);
        assert_eq!(column.total(), 2000);
    }

    #[test]
    fn test_transfer_speed_column() {
        let column = TransferSpeedColumn::new(1_500_000.0);
        assert_eq!(column.render_plain(), "1.5 MB/s");
        assert!((column.speed() - 1_500_000.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_transfer_speed_column_binary() {
        let column = TransferSpeedColumn::new(1_048_576.0).unit(SizeUnit::Binary);
        assert_eq!(column.render_plain(), "1.0 MiB/s");
    }

    #[test]
    fn test_transfer_speed_from_transfer() {
        let column = TransferSpeedColumn::from_transfer(1_000_000, Duration::from_secs(1));
        assert!((column.speed() - 1_000_000.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_transfer_speed_update() {
        let mut column = TransferSpeedColumn::new(0.0);
        column.set_speed(5_000_000.0);
        assert!((column.speed() - 5_000_000.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_column_default_impls() {
        assert_eq!(FileSizeColumn::default().size(), 0);
        assert_eq!(TotalFileSizeColumn::default().render_plain(), "0 bytes");
        assert_eq!(DownloadColumn::default().current(), 0);
        assert!((TransferSpeedColumn::default().speed() - 0.0).abs() < f64::EPSILON);
    }
}
