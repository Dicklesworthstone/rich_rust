//! Interactive helpers inspired by Python Rich.
//!
//! This module contains Rust-idiomatic equivalents of a few Rich conveniences
//! that combine rendering with terminal interactivity.
//!
//! Note: `rich_rust`'s core remains output-focused; these helpers are designed to
//! degrade cleanly when the console is not interactive (TTY detection, piped output,
//! and CI-safe behavior).
//!
//! # Design RFC: Input Length Limiting Strategy (bd-191n)
//!
//! ## Problem Statement
//!
//! The current `Prompt::ask_from` implementation uses `BufRead::read_line()` with no
//! upper bound on input length. A malicious or accidental input stream could allocate
//! unbounded memory, leading to OOM or denial-of-service. This RFC defines how we
//! limit input length across all interactive prompt types.
//!
//! ## Decision 1: Default Limit Value
//!
//! **Chosen: 64 KiB (65,536 bytes).**
//!
//! Rationale:
//! - Large enough for any reasonable single-line interactive input (names, passwords,
//!   paths, URLs, freeform text responses).
//! - Small enough to prevent accidental memory exhaustion from piped/redirected input.
//! - Matches typical terminal line-buffer sizes and is consistent with common POSIX
//!   defaults (e.g., `LINE_MAX` is often 2048, but we are generous for rich text use).
//! - Alternatives considered: 256 bytes (too small for paths), 4 KiB (too small for
//!   pasted content), 1 MiB (too permissive, defeats the purpose).
//!
//! The default is exposed as a public constant:
//! ```rust,ignore
//! pub const DEFAULT_MAX_INPUT_LENGTH: usize = 64 * 1024; // 64 KiB
//! ```
//!
//! ## Decision 2: Error Handling
//!
//! **Chosen: New `PromptError::InputTooLong` variant.**
//!
//! ```rust,ignore
//! pub enum PromptError {
//!     NotInteractive,
//!     Eof,
//!     Validation(String),
//!     Io(io::Error),
//!     InputTooLong { limit: usize, received: usize },
//! }
//! ```
//!
//! The variant carries both the configured limit and the number of bytes received
//! before the limit was exceeded, enabling callers to produce informative error
//! messages. `Display` renders as:
//! `"input too long: received at least {received} bytes, limit is {limit} bytes"`.
//!
//! ## Decision 3: Configuration API
//!
//! **Chosen: Per-prompt `max_length()` builder method.**
//!
//! ```rust,ignore
//! let name = Prompt::new("Name")
//!     .max_length(256)        // Override default for this prompt
//!     .ask(&console)?;
//!
//! let essay = Prompt::new("Description")
//!     .max_length(1024 * 1024)  // Allow up to 1 MiB for this prompt
//!     .ask(&console)?;
//!
//! let default_limit = Prompt::new("City")
//!     .ask(&console)?;          // Uses DEFAULT_MAX_INPUT_LENGTH (64 KiB)
//! ```
//!
//! The `Prompt` struct gains a new field:
//! ```rust,ignore
//! pub struct Prompt {
//!     // ... existing fields ...
//!     max_length: usize,  // defaults to DEFAULT_MAX_INPUT_LENGTH
//! }
//! ```
//!
//! `Select` and `Confirm` prompts also gain `max_length` with the same default.
//! Their inputs are inherently shorter (a number or "y"/"n"), but the limit
//! applies uniformly for defense-in-depth.
//!
//! No global `Console`-level override is needed: per-prompt is sufficient, and a
//! global setting adds complexity without clear benefit. If a future use case
//! demands it, a `ConsoleBuilder::default_max_input()` can be added non-breakingly.
//!
//! ## Decision 4: Limit Enforcement Point
//!
//! **Chosen: During read (Option A from the bead description), with streaming check.**
//!
//! A new helper function enforces the limit *before* the full input is buffered:
//!
//! ```rust,ignore
//! fn read_line_limited<R: BufRead>(
//!     reader: &mut R,
//!     max_bytes: usize,
//! ) -> Result<String, PromptError> {
//!     let mut buf = Vec::new();
//!     let mut total = 0usize;
//!     loop {
//!         let available = reader.fill_buf().map_err(PromptError::Io)?;
//!         if available.is_empty() {
//!             // EOF reached
//!             if total == 0 {
//!                 return Err(PromptError::Eof);
//!             }
//!             break;
//!         }
//!         if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
//!             let line_len = newline_pos + 1; // include the newline
//!             if total + line_len > max_bytes {
//!                 return Err(PromptError::InputTooLong {
//!                     limit: max_bytes,
//!                     received: total + line_len,
//!                 });
//!             }
//!             buf.extend_from_slice(&available[..line_len]);
//!             reader.consume(line_len);
//!             break;
//!         }
//!         // No newline yet; check running total
//!         if total + available.len() > max_bytes {
//!             return Err(PromptError::InputTooLong {
//!                 limit: max_bytes,
//!                 received: total + available.len(),
//!             });
//!         }
//!         buf.extend_from_slice(available);
//!         total += available.len();
//!         let len = available.len();
//!         reader.consume(len);
//!     }
//!     String::from_utf8(buf)
//!         .map(|s| s.trim_end_matches(&['\n', '\r'][..]).to_string())
//!         .map_err(|e| PromptError::Validation(format!("invalid UTF-8: {e}")))
//! }
//! ```
//!
//! Key advantages over post-read checking:
//! - Memory is never allocated beyond the limit.
//! - Fail-fast: stops reading as soon as the limit is exceeded.
//! - Works correctly with piped input where `read_line()` might buffer megabytes.
//!
//! ## Decision 5: Behavior on Limit Exceeded
//!
//! **Chosen: Error immediately (fail-fast).**
//!
//! - Returning `Err(PromptError::InputTooLong { .. })` immediately on exceeding
//!   the limit is the safest and most predictable behavior.
//! - Silent truncation risks data loss and confused users.
//! - Truncation with warning adds UX complexity without clear benefit.
//! - Callers can catch the error and retry with a message, e.g.:
//!   ```rust,ignore
//!   loop {
//!       match Prompt::new("Name").max_length(256).ask(&console) {
//!           Ok(name) => break name,
//!           Err(PromptError::InputTooLong { limit, .. }) => {
//!               console.print(&format!("[red]Input must be under {limit} bytes.[/]"));
//!           }
//!           Err(e) => return Err(e),
//!       }
//!   }
//!   ```
//!
//! ## Security Considerations
//!
//! - **Memory exhaustion:** The primary threat. Without a limit, `read_line()` will
//!   allocate until OOM on a stream of bytes with no newline. The 64 KiB default
//!   bounds worst-case allocation per prompt invocation.
//! - **Denial of service:** In server-like contexts where prompts read from network
//!   streams, the limit prevents a slow-loris style attack filling memory.
//! - **UTF-8 validation:** `read_line_limited` converts from `Vec<u8>` to `String`,
//!   returning a `Validation` error on invalid UTF-8 rather than panicking.
//! - **No truncation:** We never silently lose data. The caller always knows when
//!   input was rejected.
//!
//! ## Migration Path
//!
//! This is additive and non-breaking:
//! 1. Add `DEFAULT_MAX_INPUT_LENGTH` constant.
//! 2. Add `InputTooLong` variant to `PromptError`.
//! 3. Add `max_length` field to `Prompt`, `Select`, `Confirm` (defaults to 64 KiB).
//! 4. Add `read_line_limited()` helper function.
//! 5. Replace `reader.read_line()` calls in `ask_from()` with `read_line_limited()`.
//!
//! Existing code that doesn't set `max_length` gains the 64 KiB safety net.
//! Code that needs larger inputs can opt in with `.max_length(n)`.
//!
//! ## Implementation Beads (Downstream)
//!
//! - **bd-2e33**: Add `PromptError::InputTooLong` variant
//! - **bd-uqdk**: Implement `read_line_limited` helper function
//! - **bd-1jm0**: Add `max_length` to `Prompt` builder
//! - **bd-fal7**: Wire `read_line_limited` into `Prompt::ask_from`

use std::io::Write as _;
use std::io::{self, IsTerminal};
use std::process::{Command, Stdio};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use crossterm::terminal;

use crate::console::{Console, ConsoleOptions, PrintOptions};
use crate::live::{Live, LiveOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::protocol::RichRenderable;
use crate::renderables::{Column, Renderable, Spinner, Table, TableEntry};
use crate::segment::Segment;
use crate::style::Style;
use crate::text::Text;

/// Default maximum input length for interactive prompts (64 KiB).
///
/// This is the default value for `Prompt::max_length`, `Select::max_length`, and
/// `Confirm::max_length`. Override per-prompt with `.max_length(n)`.
///
/// See the module-level RFC documentation for the rationale behind this value.
pub const DEFAULT_MAX_INPUT_LENGTH: usize = 64 * 1024;

/// Text or structured content displayed beside a status spinner.
///
/// Strings and [`Text`] retain inline text wrapping. Other renderables occupy
/// a separate column, keeping continuation rows aligned with their first row.
/// Owned children and shared [`Arc`] handles must be `Send + Sync + 'static`
/// because an interactive status may render on its Live refresh thread.
#[derive(Clone)]
pub enum StatusContent {
    /// Literal text, including its styles, links, and wrapping options.
    Text(Box<Text>),
    /// A renderable whose column uses the remaining available width.
    Renderable(Arc<dyn Renderable + Send + Sync>),
    /// A renderable that supplies its natural width without being rendered.
    Measurable(Arc<dyn RichRenderable + Send + Sync>),
}

impl StatusContent {
    /// Display an owned or shared renderable beside the spinner.
    #[must_use]
    pub fn renderable(content: impl Renderable + Send + Sync + 'static) -> Self {
        Self::Renderable(Arc::new(content))
    }

    /// Display a naturally sized child, retaining its measurement protocol.
    #[must_use]
    pub fn measurable(content: impl RichRenderable + Send + Sync + 'static) -> Self {
        Self::Measurable(Arc::new(content))
    }

    fn print(&self, console: &Console) -> io::Result<()> {
        match self {
            Self::Text(text) => console.try_print_text(text),
            Self::Renderable(content) => console.try_print_renderable(content.as_ref()),
            Self::Measurable(content) => console.try_print_renderable(content.as_ref()),
        }
    }
}

impl<T: Into<Text>> From<T> for StatusContent {
    fn from(value: T) -> Self {
        Self::Text(Box::new(value.into()))
    }
}

impl std::fmt::Debug for StatusContent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Text(text) => std::fmt::Debug::fmt(text, formatter),
            Self::Renderable(_) => formatter.write_str("Renderable(..)"),
            Self::Measurable(_) => formatter.write_str("Measurable(..)"),
        }
    }
}

impl Renderable for StatusContent {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        match self {
            Self::Text(text) => Renderable::render(text.as_ref(), console, options),
            Self::Renderable(content) => content.render(console, options),
            Self::Measurable(content) => content.render(console, options),
        }
    }
}

impl RichMeasure for StatusContent {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        match self {
            Self::Text(text) => text.rich_measure(console, options),
            Self::Renderable(_) => Measurement::get(console, options, None),
            Self::Measurable(content) => content.rich_measure(console, options),
        }
        .with_maximum(options.max_width)
    }
}

/// Configure a status animation and its interactive Live display.
#[derive(Debug, Clone)]
pub struct StatusOptions {
    /// Animation frames, timing, speed, and an optional explicit spinner style.
    /// Without an explicit style, the active `status.spinner` theme style is used.
    pub spinner: Spinner,
    /// Interactive refresh, output redirection, and terminal cleanup settings.
    /// Noninteractive consoles print the message once per start without a Live session.
    pub live_options: LiveOptions,
}

impl Default for StatusOptions {
    fn default() -> Self {
        Self {
            spinner: Spinner::simple().interval(Duration::from_millis(100)),
            live_options: LiveOptions {
                refresh_per_second: 10.0,
                transient: true,
                ..LiveOptions::default()
            },
        }
    }
}

struct StatusState {
    message: StatusContent,
    spinner: Spinner,
    animation_started: Instant,
    fallback_started: bool,
    fallback_generation: usize,
}

struct StatusStart<'a> {
    state: &'a Mutex<StatusState>,
    generation: usize,
    completed: bool,
}

impl Drop for StatusStart<'_> {
    fn drop(&mut self) {
        if !self.completed {
            let mut state = crate::sync::lock_recover(self.state);
            if state.fallback_generation == self.generation {
                state.fallback_started = false;
            }
        }
    }
}

#[derive(Clone)]
struct StatusDisplay {
    state: Arc<Mutex<StatusState>>,
}

impl StatusDisplay {
    fn snapshot(&self) -> (StatusContent, Spinner, Duration) {
        let state = crate::sync::lock_recover(&self.state);
        (
            state.message.clone(),
            state.spinner.clone(),
            state.animation_started.elapsed(),
        )
    }

    fn inline_text(frame: Segment<'_>, message: &Text) -> Text {
        let mut text = Text::new("");
        text.justify = message.justify;
        text.overflow = message.overflow;
        text.no_wrap = message.no_wrap;
        text.preserve_whitespace = message.preserve_whitespace;
        text.tab_size = message.tab_size;
        text.append_styled(&frame.text, frame.style.unwrap_or_default());
        if !message.is_empty() {
            text.append(" ");
            text.append_text(message);
        }
        text
    }

    fn grid(
        content: StatusContent,
        frame: Text,
        spinner_width: usize,
        content_width: usize,
        height: Option<usize>,
        height_limit: Option<usize>,
    ) -> Table<'static> {
        let measured = matches!(content, StatusContent::Measurable(_));
        let child = StatusChild {
            content,
            max_width: content_width,
            height,
            height_limit,
        };
        let entry = if measured {
            TableEntry::measurable(child)
        } else {
            TableEntry::renderable(child)
        };
        let mut table = Table::grid()
            .padding(1, 0)
            .with_column(Column::new("").width(spinner_width).no_wrap())
            .with_column(Column::new(""));
        table.add_row_cells([TableEntry::from(frame), entry]);
        table
    }
}

/// A status has one top-aligned content row, so its child can retain the exact
/// allocation and independent visible prefix. General tables remove both
/// constraints to determine natural heights for other vertical alignments.
struct StatusChild {
    content: StatusContent,
    max_width: usize,
    height: Option<usize>,
    height_limit: Option<usize>,
}

impl Renderable for StatusChild {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let mut options = options.clone();
        options.height = self.height;
        options.height_limit = self.height_limit;
        if let Some(height) = self.height {
            options.max_height = height;
        }
        self.content.render(console, &options)
    }
}

impl RichMeasure for StatusChild {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        let mut options = options.update_width(self.max_width);
        options.size.width = options.max_width;
        self.content.rich_measure(console, &options)
    }
}

impl Renderable for StatusDisplay {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let height = options.render_height_limit();
        if options.max_width == 0 || height == Some(0) {
            return Vec::new();
        }
        let (content, spinner, elapsed) = self.snapshot();
        let frame = spinner.render_at_with_style(elapsed, console.get_style("status.spinner"));
        match content {
            StatusContent::Text(message) => {
                Renderable::render(&Self::inline_text(frame, &message), console, options)
                    .into_iter()
                    .map(Segment::into_owned)
                    .collect()
            }
            content => {
                let spinner_width = spinner.rich_measure(console, options).maximum;
                let frame = Text::styled(frame.text.as_ref(), frame.style.unwrap_or_default());
                let content_width = options
                    .max_width
                    .saturating_sub(spinner_width)
                    .saturating_sub(1);
                if content_width == 0 {
                    return Renderable::render(&frame, console, options)
                        .into_iter()
                        .map(Segment::into_owned)
                        .collect();
                }
                let table = Self::grid(
                    content,
                    frame,
                    spinner_width,
                    content_width,
                    options.height.map(|height| height.min(options.max_height)),
                    options.height_limit,
                );
                Renderable::render(&table, console, options)
                    .into_iter()
                    .map(Segment::into_owned)
                    .collect()
            }
        }
    }
}

impl RichMeasure for StatusDisplay {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        if options.max_width == 0 {
            return Measurement::zero();
        }
        let (content, spinner, _) = self.snapshot();
        let spinner_width = spinner.rich_measure(console, options).maximum;
        let frame = " ".repeat(spinner_width);
        match content {
            StatusContent::Text(message) => {
                // Use the widest prefix for stable natural sizing. Spaces
                // preserve the message's tab stops without inventing a word.
                let text = Self::inline_text(Segment::plain(frame), &message);
                let mut size = text.rich_measure(console, options);
                size.minimum = size.minimum.max(spinner_width);
                size.with_maximum(options.max_width)
            }
            content => {
                let content_width = options
                    .max_width
                    .saturating_sub(spinner_width)
                    .saturating_sub(1);
                if content_width == 0 {
                    return Measurement::exact(spinner_width);
                }
                Self::grid(
                    content,
                    Text::new(frame),
                    spinner_width,
                    content_width,
                    None,
                    None,
                )
                .rich_measure(console, options)
            }
        }
    }
}

/// A configurable spinner with a styled message, backed by Live on interactive consoles.
///
/// Construction starts the display. [`stop`](Self::stop) reports terminal cleanup
/// errors and [`start`](Self::start) can restart the same status with its current
/// message and spinner. Dropping the status also stops it, without reporting errors.
/// On noninteractive consoles, each start prints the current message once; updates,
/// refreshes, and stop do not produce additional output.
///
/// Strings remain literal. Pass a [`Text`] to retain styles, links, and layout options,
/// or [`StatusContent::renderable`] / [`StatusContent::measurable`] for a structured
/// report beside the spinner. The status implements [`Renderable`] and [`RichMeasure`]
/// for snapshots and composition. Measuring a status never renders its children.
///
/// `Status` is `Send + Sync`. Message and spinner updates replace a shared snapshot
/// without doing I/O. An automatic Live refresh displays the latest snapshot; with
/// manual refresh (including a manually refreshed enclosing Live), call
/// [`refresh`](Self::refresh) when the display should change.
pub struct Status {
    console: Arc<Console>,
    display: StatusDisplay,
    live: Option<Live>,
}

impl Status {
    /// Start a status with the default spinner and refresh settings.
    pub fn new(console: &Arc<Console>, message: impl Into<StatusContent>) -> io::Result<Self> {
        Self::with_options(console, message, StatusOptions::default())
    }

    /// Start a status with explicit animation and Live settings.
    ///
    /// The refresh rate must be finite and positive, with a representable nonzero
    /// refresh interval. Startup and noninteractive output errors are returned.
    pub fn with_options(
        console: &Arc<Console>,
        message: impl Into<StatusContent>,
        options: StatusOptions,
    ) -> io::Result<Self> {
        options.live_options.refresh_interval()?;

        let display = StatusDisplay {
            state: Arc::new(Mutex::new(StatusState {
                message: message.into(),
                spinner: options.spinner,
                animation_started: Instant::now(),
                fallback_started: false,
                fallback_generation: 0,
            })),
        };
        let live = console.is_interactive().then(|| {
            Live::with_options(Arc::clone(console), options.live_options)
                .renderable(display.clone())
        });
        let status = Self {
            console: Arc::clone(console),
            display,
            live,
        };
        status.start()?;
        Ok(status)
    }

    /// Update the message without forcing a refresh or resetting the animation.
    pub fn update(&self, message: impl Into<StatusContent>) {
        let message = message.into();
        let previous = {
            let mut state = crate::sync::lock_recover(&self.display.state);
            std::mem::replace(&mut state.message, message)
        };
        // A renderable's destructor may call back into this status.
        drop(previous);
    }

    /// Replace the spinner and begin its animation at the first frame.
    pub fn set_spinner(&self, spinner: Spinner) {
        let mut state = crate::sync::lock_recover(&self.display.state);
        state.spinner = spinner;
        state.animation_started = Instant::now();
    }

    /// Change a phase's message and spinner together, without an intermediate frame.
    pub fn update_with_spinner(&self, message: impl Into<StatusContent>, spinner: Spinner) {
        let message = message.into();
        let previous = {
            let mut state = crate::sync::lock_recover(&self.display.state);
            state.spinner = spinner;
            state.animation_started = Instant::now();
            std::mem::replace(&mut state.message, message)
        };
        drop(previous);
    }

    /// Start the display if stopped. Repeated starts do not reset its animation.
    ///
    /// On a noninteractive console, this prints the current message once for the
    /// new start. A failed write leaves the status stopped and may be retried.
    pub fn start(&self) -> io::Result<()> {
        if let Some(live) = &self.live {
            return live.start(true);
        }
        let (generation, message) = {
            let mut state = crate::sync::lock_recover(&self.display.state);
            if state.fallback_started {
                return Ok(());
            }
            state.fallback_started = true;
            state.fallback_generation = state.fallback_generation.wrapping_add(1);
            (state.fallback_generation, state.message.clone())
        };
        // A custom renderer can also unwind. Leave failed starts retriable
        // without cancelling a newer start performed by a reentrant callback.
        let mut startup = StatusStart {
            state: &self.display.state,
            generation,
            completed: false,
        };
        message.print(&self.console)?;
        startup.completed = true;
        Ok(())
    }

    /// Stop this display and report any Live cleanup or output error.
    pub fn stop(&self) -> io::Result<()> {
        if let Some(live) = &self.live {
            return live.stop();
        }
        let mut state = crate::sync::lock_recover(&self.display.state);
        state.fallback_started = false;
        state.fallback_generation = state.fallback_generation.wrapping_add(1);
        Ok(())
    }

    /// Paint the current interactive snapshot, propagating output errors.
    ///
    /// Stopped and noninteractive statuses do not produce output.
    pub fn refresh(&self) -> io::Result<()> {
        if let Some(live) = &self.live
            && live.is_started()
        {
            return live.refresh();
        }
        Ok(())
    }

    /// Whether this status has been started and not subsequently stopped.
    #[must_use]
    pub fn is_started(&self) -> bool {
        self.live.as_ref().map_or_else(
            || crate::sync::lock_recover(&self.display.state).fallback_started,
            Live::is_started,
        )
    }

    /// The Console used for automatic refresh and noninteractive output.
    #[must_use]
    pub fn console(&self) -> &Arc<Console> {
        &self.console
    }
}

impl Renderable for Status {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        self.display.render(console, options)
    }
}

impl RichMeasure for Status {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        self.display.rich_measure(console, options)
    }
}

impl Drop for Status {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// Errors returned by prompt operations.
#[derive(Debug)]
pub enum PromptError {
    /// Prompt input is disabled by the console policy or automatic terminal detection.
    NotInteractive,
    /// Input stream reached EOF without yielding a value.
    Eof,
    /// Input did not pass validation.
    Validation(String),
    /// I/O error while displaying the prompt or reading input.
    Io(io::Error),
    /// Input exceeded the maximum allowed length.
    InputTooLong {
        /// Maximum allowed input length in bytes.
        limit: usize,
        /// Actual input length received (may be approximate if terminated early).
        received: usize,
    },
}

impl std::fmt::Display for PromptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotInteractive => write!(f, "prompt requires an interactive console"),
            Self::Eof => write!(f, "prompt input reached EOF"),
            Self::Validation(message) => write!(f, "{message}"),
            Self::Io(err) => write!(f, "{err}"),
            Self::InputTooLong { limit, received } => {
                write!(
                    f,
                    "input too long: received at least {received} bytes, limit is {limit} bytes"
                )
            }
        }
    }
}

impl PromptError {
    /// Returns `true` if this error indicates input was too long.
    #[must_use]
    pub const fn is_input_too_long(&self) -> bool {
        matches!(self, Self::InputTooLong { .. })
    }

    /// Returns the length limit if this is an `InputTooLong` error.
    #[must_use]
    pub const fn input_limit(&self) -> Option<usize> {
        match self {
            Self::InputTooLong { limit, .. } => Some(*limit),
            _ => None,
        }
    }
}

impl std::error::Error for PromptError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for PromptError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Settings for a single [`Console::input_with_options`] read.
#[derive(Debug, Clone, Copy)]
pub struct InputOptions {
    /// Parse markup in the prompt. `None` follows the Console setting.
    pub markup: Option<bool>,
    /// Read from terminal stdin with echo disabled. Rejects other readers.
    pub password: bool,
    /// Maximum response length in UTF-8 bytes, excluding one LF or CRLF.
    pub max_length: usize,
}

impl Default for InputOptions {
    fn default() -> Self {
        Self {
            markup: None,
            password: false,
            max_length: DEFAULT_MAX_INPUT_LENGTH,
        }
    }
}

impl Console {
    /// Print the prompt as given and read one UTF-8 line from stdin, including
    /// piped input. No punctuation, default or validation loop is added.
    /// A blank line returns an empty string. EOF before any input returns
    /// [`PromptError::Eof`]. Spaces and tabs survive on both ends.
    ///
    /// Use [`Prompt`] for validated answers with defaults and retries.
    pub fn input(&self, prompt: &str) -> Result<String, PromptError> {
        self.input_with_options(prompt, &InputOptions::default())
    }

    /// Read one line with a byte limit and optional hidden terminal input.
    /// Password mode requires terminal stdin and disables echo before showing
    /// the prompt. An empty prompt lets a pipeline read without writing a label.
    pub fn input_with_options(
        &self,
        prompt: &str,
        options: &InputOptions,
    ) -> Result<String, PromptError> {
        if options.password {
            let mut line = read_terminal_password(self, options.max_length, || {
                self.print_input_prompt(prompt, options)
            })?;
            line.truncate(trim_line_ending(&line).len());
            return Ok(line);
        }
        self.input_from_with_options(prompt, &mut io::stdin().lock(), options)
    }

    /// Like [`Self::input`] with a caller-supplied buffered reader.
    /// This works even if the console writes to a pipe or a file.
    ///
    /// ```
    /// use rich_rust::Console;
    /// let console = Console::new();
    /// let mut data = &b"  a b  \r\nnext\n"[..];
    /// assert_eq!(console.input_from("", &mut data)?, "  a b  ");
    /// assert_eq!(console.input_from("", &mut data)?, "next");
    /// # Ok::<(), rich_rust::interactive::PromptError>(())
    /// ```
    pub fn input_from<R: io::BufRead + ?Sized>(
        &self,
        prompt: &str,
        reader: &mut R,
    ) -> Result<String, PromptError> {
        self.input_from_with_options(prompt, reader, &InputOptions::default())
    }

    /// Read a single line from a buffered source, preserving all whitespace
    /// except the final LF or CRLF. Prompt output errors occur before reading.
    /// Password mode returns [`PromptError::NotInteractive`] without I/O
    /// because the console cannot suppress echo on an arbitrary reader.
    pub fn input_from_with_options<R: io::BufRead + ?Sized>(
        &self,
        prompt: &str,
        reader: &mut R,
        options: &InputOptions,
    ) -> Result<String, PromptError> {
        if options.password {
            return Err(PromptError::NotInteractive);
        }
        self.print_input_prompt(prompt, options)?;
        let mut line = read_bounded_response(reader, options.max_length)?;
        line.truncate(trim_line_ending(&line).len());
        Ok(line)
    }

    fn print_input_prompt(&self, prompt: &str, options: &InputOptions) -> io::Result<()> {
        if prompt.is_empty() {
            return Ok(());
        }
        let raw;
        let prompt = if options.password && prompt.contains('\n') {
            raw = prompt.replace("\r\n", "\n").replace('\n', "\r\n");
            &raw
        } else {
            prompt
        };
        let mut print = PrintOptions::new()
            .with_no_newline(true)
            .with_highlight(false)
            .with_soft_wrap(true);
        print.markup = options.markup;
        self.try_print_with_options(prompt, &print)
    }
}

type PromptValidator = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// Prompt configuration.
#[derive(Clone)]
pub struct Prompt {
    label: String,
    default: Option<String>,
    choices: Option<Vec<String>>,
    case_sensitive: bool,
    show_choices: bool,
    allow_empty: bool,
    show_default: bool,
    markup: bool,
    password: bool,
    validator: Option<PromptValidator>,
    max_length: usize,
}

impl std::fmt::Debug for Prompt {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut debug = f.debug_struct("Prompt");
        debug.field("label", &self.label).field(
            "default",
            &self
                .default
                .as_deref()
                .map(|value| if self.password { "<redacted>" } else { value }),
        );
        if self.password {
            debug.field("choices", &self.choices.as_ref().map(|_| "<redacted>"));
        } else {
            debug.field("choices", &self.choices);
        }
        debug
            .field("case_sensitive", &self.case_sensitive)
            .field("show_choices", &self.show_choices)
            .field("allow_empty", &self.allow_empty)
            .field("show_default", &self.show_default)
            .field("markup", &self.markup)
            .field("password", &self.password)
            .field("max_length", &self.max_length)
            .field("validator", &self.validator.as_ref().map(|_| "<validator>"))
            .finish()
    }
}

impl Prompt {
    /// Create a new prompt.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            default: None,
            choices: None,
            case_sensitive: true,
            show_choices: true,
            allow_empty: false,
            show_default: true,
            markup: true,
            password: false,
            validator: None,
            max_length: DEFAULT_MAX_INPUT_LENGTH,
        }
    }

    /// Provide a default value (used when the user enters empty input, or when not interactive).
    #[must_use]
    pub fn default(mut self, default: impl Into<String>) -> Self {
        self.default = Some(default.into());
        self
    }

    /// Restrict entered responses to these literal strings.
    ///
    /// Repeated calls add choices in order. Matching is case-sensitive by
    /// default; [`Self::case_sensitive(false)`](Self::case_sensitive) returns the
    /// first matching choice with its configured spelling. Ordinary input is
    /// trimmed at both ends for matching; passwords retain exact whitespace.
    /// Validators receive the selected choice, and rejected input re-prompts.
    ///
    /// Like Python Rich, selecting an explicit default bypasses the choices;
    /// unlike Python Rich, the configured validator still checks that default.
    /// An empty list rejects all entered responses but still permits a default.
    #[must_use]
    pub fn choices<I, C>(mut self, choices: I) -> Self
    where
        I: IntoIterator<Item = C>,
        C: Into<String>,
    {
        self.choices
            .get_or_insert_with(Vec::new)
            .extend(choices.into_iter().map(Into::into));
        self
    }

    /// Match choices with exact case (the default) or Unicode lowercase forms.
    /// Case-insensitive matches return the first configured choice's spelling.
    #[must_use]
    pub const fn case_sensitive(mut self, case_sensitive: bool) -> Self {
        self.case_sensitive = case_sensitive;
        self
    }

    /// Show literal choices beside the prompt label (enabled by default).
    /// Password prompts never display choices, regardless of this setting.
    #[must_use]
    pub const fn show_choices(mut self, show_choices: bool) -> Self {
        self.show_choices = show_choices;
        self
    }

    /// Allow empty input when no default is set.
    #[must_use]
    pub const fn allow_empty(mut self, allow_empty: bool) -> Self {
        self.allow_empty = allow_empty;
        self
    }

    /// Show the default value in the prompt (when present).
    #[must_use]
    pub const fn show_default(mut self, show_default: bool) -> Self {
        self.show_default = show_default;
        self
    }

    /// Enable/disable markup parsing for the prompt label.
    #[must_use]
    pub const fn markup(mut self, markup: bool) -> Self {
        self.markup = markup;
        self
    }

    /// Read a password without displaying the entered characters.
    ///
    /// Passwords retain their leading and trailing whitespace. Defaults are
    /// never displayed in this mode, including when `show_default(true)` is set,
    /// and are redacted from this prompt's Debug representation. Configured
    /// choices are also hidden from both the prompt and Debug output.
    ///
    /// [`Self::ask`] requires a terminal for secret input and never falls back to
    /// an echoing reader. Enter submits, Backspace removes one Unicode scalar,
    /// Ctrl-C cancels with an interrupted I/O error, and Ctrl-D submits existing
    /// text or returns [`PromptError::Eof`] when empty. The byte limit counts
    /// the password's UTF-8 bytes, excluding its line terminator. Input that
    /// exceeds the limit is discarded through the end of the line before returning
    /// [`PromptError::InputTooLong`]. Raw mode enabled by the prompt is released
    /// on return or unwind; preexisting raw mode remains enabled.
    #[must_use]
    pub const fn password(mut self, password: bool) -> Self {
        self.password = password;
        self
    }

    /// Add validation for user input. Returning `Err(message)` prints the message and re-prompts.
    /// Noninteractive defaults are also validated, returning the error without printing.
    #[must_use]
    pub fn validate<F>(mut self, validator: F) -> Self
    where
        F: Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    {
        self.validator = Some(Arc::new(validator));
        self
    }

    /// Set maximum input length in bytes.
    ///
    /// If input exceeds this limit, `ask()` returns `PromptError::InputTooLong`.
    /// Password prompts exclude the line terminator from this limit; ordinary
    /// prompts retain their newline-inclusive byte limit.
    /// Defaults to [`DEFAULT_MAX_INPUT_LENGTH`] (64 KiB).
    #[must_use]
    pub const fn max_length(mut self, max_bytes: usize) -> Self {
        self.max_length = if max_bytes == 0 { 1 } else { max_bytes };
        self
    }

    /// Ask for input using stdin.
    ///
    /// Output errors stop the prompt before reading a response or retrying
    /// validation. Partial output may already have reached the destination.
    pub fn ask(&self, console: &Console) -> Result<String, PromptError> {
        self.ask_processed(console, |value, _| Ok(value.to_owned()))
    }

    fn ask_processed<T>(
        &self,
        console: &Console,
        process: impl FnMut(&str, bool) -> Result<T, String>,
    ) -> Result<T, PromptError> {
        if self.password {
            return self.ask_with(
                console,
                || {
                    read_terminal_password(console, self.max_length, || {
                        self.print_prompt(console, true)
                    })
                },
                process,
            );
        }
        self.ask_from_processed(console, PromptInput::Stdin, process)
    }

    /// Ask for input from a provided reader (useful for tests).
    ///
    /// This method never changes terminal mode or echoes reader contents. For
    /// password prompts, the caller is responsible for the reader's echo and
    /// confidentiality; use [`Self::ask`] for protected terminal input.
    pub fn ask_from<R: io::BufRead>(
        &self,
        console: &Console,
        reader: &mut R,
    ) -> Result<String, PromptError> {
        self.ask_from_processed(console, PromptInput::Provided(reader), |value, _| {
            Ok(value.to_owned())
        })
    }

    fn ask_from_processed<T>(
        &self,
        console: &Console,
        mut input: PromptInput<'_>,
        process: impl FnMut(&str, bool) -> Result<T, String>,
    ) -> Result<T, PromptError> {
        self.ask_with(
            console,
            || {
                input.with_reader(|reader| {
                    self.print_prompt(console, false)?;
                    if self.password {
                        read_bounded_response(reader, self.max_length)
                    } else {
                        read_line_limited(reader, self.max_length)
                    }
                })
            },
            process,
        )
    }

    fn ask_with<T>(
        &self,
        console: &Console,
        mut read_line: impl FnMut() -> Result<String, PromptError>,
        mut process: impl FnMut(&str, bool) -> Result<T, String>,
    ) -> Result<T, PromptError> {
        if !console.should_prompt() {
            let default = self.default.as_deref().ok_or(PromptError::NotInteractive)?;
            return self
                .process_response(default, true, &mut process)
                .map_err(PromptError::Validation);
        }

        loop {
            let line = read_line()?;
            let input = if self.password {
                trim_line_ending(&line)
            } else {
                trim_newline(&line)
            };
            let uses_default = input.is_empty() && self.default.is_some();
            let value = if uses_default {
                self.default.as_deref().unwrap_or_default()
            } else {
                input
            };

            match self.process_response(value, uses_default, &mut process) {
                Ok(value) => return Ok(value),
                Err(message) => self.print_error(console, &message)?,
            }
        }
    }

    fn process_response<T>(
        &self,
        value: &str,
        uses_default: bool,
        process: &mut impl FnMut(&str, bool) -> Result<T, String>,
    ) -> Result<T, String> {
        // Validate exactly the value that is returned. Secret input is literal;
        // ordinary text retains its historical trailing-whitespace trimming.
        let value = if self.password {
            value
        } else {
            value.trim_end()
        };
        if value.is_empty() && !self.allow_empty && !uses_default {
            return Err("Input required.".to_string());
        }
        let value = if !uses_default && let Some(choices) = &self.choices {
            let input = if self.password { value } else { value.trim() };
            let choice = if self.case_sensitive {
                choices.iter().find(|choice| choice.as_str() == input)
            } else {
                let input_lower = input.to_lowercase();
                choices
                    .iter()
                    .find(|choice| choice.to_lowercase() == input_lower)
            };
            choice
                .map(String::as_str)
                .ok_or_else(|| "Please select one of the available options.".to_string())?
        } else {
            value
        };
        if let Some(validator) = &self.validator {
            validator(value)?;
        }
        process(value, uses_default)
    }

    fn print_prompt(&self, console: &Console, raw_mode: bool) -> io::Result<()> {
        let mut suffix = Text::new("");
        if self.show_choices
            && !self.password
            && let Some(choices) = &self.choices
            && !choices.is_empty()
        {
            suffix.append(" [");
            for (index, choice) in choices.iter().enumerate() {
                if index != 0 {
                    suffix.append("/");
                }
                suffix.append(choice);
            }
            suffix.append("]");
        }
        if self.show_default
            && !self.password
            && let Some(default) = &self.default
        {
            suffix.append(" [");
            suffix.append(default);
            suffix.append("]");
        }
        suffix.append(": ");

        // Raw mode disables newline translation. Let the terminal perform soft
        // wrapping and explicitly return to column zero at label newlines.
        let label = if raw_mode {
            self.label.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            self.label.clone()
        };
        console.try_print_items_with_options(
            &[label.as_str().into(), (&suffix).into()],
            &PrintOptions::new()
                .with_sep("")
                .with_markup(self.markup)
                .with_no_newline(true)
                .with_highlight(self.markup)
                .with_soft_wrap(raw_mode),
        )
    }

    fn print_error(&self, console: &Console, message: &str) -> io::Result<()> {
        let style = Style::parse("bold red").unwrap_or_default();
        let raw_mode = self.password && terminal::is_raw_mode_enabled().unwrap_or(false);
        let message = if raw_mode {
            message.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            message.to_string()
        };
        console.try_print_with_options(
            &message,
            &PrintOptions::new()
                .with_markup(false)
                .with_style(style)
                .with_soft_wrap(raw_mode)
                .with_end(if raw_mode { "\r\n" } else { "\n" }),
        )
    }
}

type TypedPromptValidator<T> = Arc<dyn Fn(&T) -> Result<(), String> + Send + Sync>;

struct TypedDefault<T> {
    value: T,
    clone_value: fn(&T) -> T,
}

impl<T> Clone for TypedDefault<T> {
    fn clone(&self) -> Self {
        Self {
            value: (self.clone_value)(&self.value),
            clone_value: self.clone_value,
        }
    }
}

/// A prompt that parses input once and returns a value of type T.
///
/// Uses the same bounded readers, retry loop, and password handling as [`Prompt`].
/// Ordinary responses are trimmed at both ends before [`FromStr`] parsing.
/// Password responses retain their exact whitespace. Parser errors produce a
/// generic validation message without displaying the input or parser error.
///
/// Defaults are stored as typed values and cloned directly, without parsing their
/// display text. Only setting a default requires `Clone` and `Display`; asking for
/// input requires only `FromStr`. Use [`IntPrompt`] and [`FloatPrompt`] for common
/// numeric types, or choose another type such as u16 for a port number.
pub struct TypedPrompt<T> {
    prompt: Prompt,
    default: Option<TypedDefault<T>>,
    validator: Option<TypedPromptValidator<T>>,
}

impl<T> Clone for TypedPrompt<T> {
    fn clone(&self) -> Self {
        Self {
            prompt: self.prompt.clone(),
            default: self.default.clone(),
            validator: self.validator.clone(),
        }
    }
}

impl<T> std::fmt::Debug for TypedPrompt<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TypedPrompt")
            .field("type", &std::any::type_name::<T>())
            .field("prompt", &self.prompt)
            .field("validator", &self.validator.as_ref().map(|_| "<validator>"))
            .finish_non_exhaustive()
    }
}

impl<T> TypedPrompt<T> {
    /// Create a typed prompt.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            prompt: Prompt::new(label),
            default: None,
            validator: None,
        }
    }

    /// Store a typed default for empty input and noninteractive output.
    ///
    /// The value is cloned and validated when selected. Its display text is used
    /// only in the prompt, and is hidden in password mode.
    #[must_use]
    pub fn default(mut self, value: T) -> Self
    where
        T: Clone + std::fmt::Display,
    {
        self.prompt.default = Some(value.to_string());
        self.default = Some(TypedDefault {
            value,
            clone_value: T::clone,
        });
        self
    }

    /// Restrict entered responses to literal strings, as with [`Prompt::choices`].
    ///
    /// A matching choice is parsed once through [`FromStr`], then checked by the
    /// typed validator. Case-insensitive matches parse the canonical choice's
    /// spelling, without parsing the submitted spelling first. This differs
    /// from Python Rich's parse/check/reparse order and avoids duplicate parser
    /// side effects. Choices impose no additional trait bounds on T.
    ///
    /// Selected defaults bypass choice matching and parsing. Their exact cloned
    /// values still pass through the typed validator, even when their display
    /// text is absent from the choices or cannot be parsed.
    #[must_use]
    pub fn choices<I, C>(mut self, choices: I) -> Self
    where
        I: IntoIterator<Item = C>,
        C: Into<String>,
    {
        self.prompt = self.prompt.choices(choices);
        self
    }

    /// Set the choice matching policy described by [`Prompt::case_sensitive`].
    #[must_use]
    pub const fn case_sensitive(mut self, case_sensitive: bool) -> Self {
        self.prompt.case_sensitive = case_sensitive;
        self
    }

    /// Show literal choices beside the label. Password choices stay hidden.
    #[must_use]
    pub const fn show_choices(mut self, show_choices: bool) -> Self {
        self.prompt.show_choices = show_choices;
        self
    }

    /// Allow an empty response to reach the parser when no default is set.
    #[must_use]
    pub const fn allow_empty(mut self, allow_empty: bool) -> Self {
        self.prompt.allow_empty = allow_empty;
        self
    }

    /// Show or hide a configured default. Password defaults are always hidden.
    #[must_use]
    pub const fn show_default(mut self, show_default: bool) -> Self {
        self.prompt.show_default = show_default;
        self
    }

    /// Enable markup in the prompt label. Displayed defaults remain literal.
    #[must_use]
    pub const fn markup(mut self, markup: bool) -> Self {
        self.prompt.markup = markup;
        self
    }

    /// Enable the protected terminal input mode described by [`Prompt::password`].
    ///
    /// Password input reaches the parser without whitespace trimming. Parser
    /// errors never display the input; custom validators control their messages.
    #[must_use]
    pub const fn password(mut self, password: bool) -> Self {
        self.prompt.password = password;
        self
    }

    /// Set the same byte limit as [`Prompt::max_length`].
    #[must_use]
    pub const fn max_length(mut self, max_bytes: usize) -> Self {
        self.prompt.max_length = if max_bytes == 0 { 1 } else { max_bytes };
        self
    }

    /// Validate the parsed value or the selected typed default.
    ///
    /// Returning an error prints its message and re-prompts. Noninteractive
    /// defaults return the error without printing or reading. Messages are literal
    /// text controlled by the callback, including for password prompts.
    #[must_use]
    pub fn validate<F>(mut self, validator: F) -> Self
    where
        F: Fn(&T) -> Result<(), String> + Send + Sync + 'static,
    {
        self.validator = Some(Arc::new(validator));
        self
    }
}

impl<T: FromStr> TypedPrompt<T> {
    /// Ask for a typed value using stdin.
    ///
    /// Invalid parsed values and validator failures re-prompt. EOF, input/output
    /// errors, and byte-limit failures are returned immediately.
    pub fn ask(&self, console: &Console) -> Result<T, PromptError> {
        self.prompt.ask_processed(console, |value, uses_default| {
            self.process_response(value, uses_default)
        })
    }

    /// Ask for a typed value from a provided reader.
    ///
    /// Like [`Prompt::ask_from`], this never changes the reader's terminal mode.
    /// Use [`Self::ask`] for protected password input from the terminal.
    pub fn ask_from<R: io::BufRead>(
        &self,
        console: &Console,
        reader: &mut R,
    ) -> Result<T, PromptError> {
        self.prompt.ask_from_processed(
            console,
            PromptInput::Provided(reader),
            |value, uses_default| self.process_response(value, uses_default),
        )
    }

    fn process_response(&self, input: &str, uses_default: bool) -> Result<T, String> {
        let value = if uses_default {
            let default = self.default.as_ref().expect("typed default is configured");
            (default.clone_value)(&default.value)
        } else {
            let input = if self.prompt.password {
                input
            } else {
                input.trim()
            };
            input
                .parse::<T>()
                .map_err(|_| "Please enter a valid value.".to_string())?
        };
        if let Some(validator) = &self.validator {
            validator(&value)?;
        }
        Ok(value)
    }
}

/// A signed 64-bit integer prompt. Out-of-range input re-prompts.
///
/// Use [`TypedPrompt`] with another integer type for a different numeric range.
pub type IntPrompt = TypedPrompt<i64>;

/// A floating-point prompt using Rust's f64 parsing, including nonfinite values.
///
/// Use [`TypedPrompt::validate`] to require finite values or a numeric range.
pub type FloatPrompt = TypedPrompt<f64>;

/// Allow one CRLF terminator without charging it to the response byte budget.
/// Storage remains bounded to at most limit + 2.
fn read_bounded_response<R: io::BufRead + ?Sized>(
    reader: &mut R,
    limit: usize,
) -> Result<String, PromptError> {
    let line = read_line_limited(reader, limit.saturating_add(2)).map_err(|error| match error {
        PromptError::InputTooLong { received, .. } => PromptError::InputTooLong {
            limit,
            received: received.saturating_sub(2),
        },
        error => error,
    })?;
    let received = trim_line_ending(&line).len();
    if received > limit {
        return Err(PromptError::InputTooLong { limit, received });
    }
    Ok(line)
}

/// Remove one LF or CRLF terminator, retaining all other whitespace.
fn trim_line_ending(line: &str) -> &str {
    line.strip_suffix('\n')
        .map_or(line, |line| line.strip_suffix('\r').unwrap_or(line))
}

fn read_terminal_password(
    console: &Console,
    limit: usize,
    print: impl FnOnce() -> io::Result<()>,
) -> Result<String, PromptError> {
    // Serialize the raw-mode transition and read, releasing stdin before
    // invoking any validation callback. Echo must be off before the label.
    let stdin = io::stdin();
    let _input_lock = stdin.lock();
    if !stdin.is_terminal() {
        return Err(PromptError::NotInteractive);
    }
    let mut raw_mode = PasswordRawMode::enter()?;
    let newline = if raw_mode.owned { "\n" } else { "\r\n" };
    print()?;
    let result = read_password_events(limit, event::read);
    raw_mode.restore()?;
    console.write_rendered_segments(vec![Segment::plain(newline)])?;
    result
}

/// Own only the raw-mode transition made for this password read.
struct PasswordRawMode {
    owned: bool,
}

impl PasswordRawMode {
    fn enter() -> io::Result<Self> {
        let owned = !terminal::is_raw_mode_enabled()?;
        if owned {
            terminal::enable_raw_mode()?;
        }
        Ok(Self { owned })
    }

    fn restore(&mut self) -> io::Result<()> {
        if self.owned {
            terminal::disable_raw_mode()?;
            self.owned = false;
        }
        Ok(())
    }
}

impl Drop for PasswordRawMode {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// Read a secret without writing any of its characters to the console.
fn read_password_events(
    max_bytes: usize,
    mut next_event: impl FnMut() -> io::Result<Event>,
) -> Result<String, PromptError> {
    let mut value = String::with_capacity(max_bytes.min(1024));
    let mut overflow = None;
    loop {
        let event = next_event()?;
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                let control = key.modifiers.contains(KeyModifiers::CONTROL)
                    && !key.modifiers.contains(KeyModifiers::ALT);
                match key.code {
                    KeyCode::Char('c' | 'C') if control => {
                        return Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "password input cancelled",
                        )
                        .into());
                    }
                    KeyCode::Char('d' | 'D') if control => {
                        if value.is_empty() && overflow.is_none() {
                            return Err(PromptError::Eof);
                        }
                        return finish_password_line(value, overflow, max_bytes, false);
                    }
                    KeyCode::Enter => {
                        return finish_password_line(value, overflow, max_bytes, true);
                    }
                    KeyCode::Backspace if overflow.is_none() => {
                        let _ = value.pop();
                    }
                    KeyCode::Char('h' | 'H') if control && overflow.is_none() => {
                        let _ = value.pop();
                    }
                    KeyCode::Char('u' | 'U') if control && overflow.is_none() => {
                        value.clear();
                    }
                    KeyCode::Char(character) if !control => {
                        append_password_character(&mut value, &mut overflow, max_bytes, character);
                    }
                    KeyCode::Tab => {
                        append_password_character(&mut value, &mut overflow, max_bytes, '\t');
                    }
                    _ => {}
                }
            }
            Event::Paste(paste) => {
                // Crossterm may deliver a paste event if bracketed paste was
                // enabled by the application. Do not make another copy of it.
                for character in paste.chars() {
                    if matches!(character, '\n' | '\r') {
                        return finish_password_line(value, overflow, max_bytes, true);
                    }
                    append_password_character(&mut value, &mut overflow, max_bytes, character);
                }
            }
            _ => {}
        }
    }
}

fn append_password_character(
    value: &mut String,
    overflow: &mut Option<usize>,
    max_bytes: usize,
    character: char,
) {
    let received = overflow
        .unwrap_or(value.len())
        .saturating_add(character.len_utf8());
    if overflow.is_some() || received > max_bytes {
        // Retain only the count once over limit. Continue consuming events
        // until submission so queued secret characters cannot reach a later
        // prompt after echo has been restored.
        *overflow = Some(received);
    } else {
        value.push(character);
    }
}

fn finish_password_line(
    mut value: String,
    overflow: Option<usize>,
    max_bytes: usize,
    newline: bool,
) -> Result<String, PromptError> {
    let received = overflow.unwrap_or(value.len());
    if overflow.is_some() || received > max_bytes {
        return Err(PromptError::InputTooLong {
            limit: max_bytes,
            received,
        });
    }
    if newline {
        value.push('\n');
    }
    Ok(value)
}

/// Pager support with a deterministic fallback when a pager isn't available.
///
/// On a terminal, this pipes content through `$PAGER` (or a platform default).
/// The pager uses the console's standard output or standard error destination.
/// For other writers or if the pager fails, the console receives the complete
/// original text, including its whitespace and line endings.
#[derive(Debug, Clone)]
pub struct Pager {
    command: Option<String>,
    allow_color: bool,
}

impl Default for Pager {
    fn default() -> Self {
        Self::new()
    }
}

impl Pager {
    /// Create a new pager with defaults.
    #[must_use]
    pub fn new() -> Self {
        Self {
            command: None,
            allow_color: true,
        }
    }

    /// Override the pager command.
    #[must_use]
    pub fn command(mut self, command: impl Into<String>) -> Self {
        self.command = Some(command.into());
        self
    }

    /// Allow ANSI color sequences (where supported by the pager).
    #[must_use]
    pub const fn allow_color(mut self, allow_color: bool) -> Self {
        self.allow_color = allow_color;
        self
    }

    /// Display content through the pager. A successful early exit (e.g. pressing
    /// `q`) finishes the operation. A failed pager replays the full text through
    /// the console, even if the pager had already displayed part of it.
    ///
    /// # Errors
    ///
    /// Returns the console writer's error if fallback output fails.
    pub fn show(&self, console: &Console, content: &str) -> io::Result<()> {
        if console.uses_standard_stream()
            && console.is_terminal()
            && console.should_prompt()
            && !console.is_capturing_prints()
        {
            let (command, args) = self.resolve_command();
            if spawn_pager(console, &command, &args, content).is_ok() {
                return Ok(());
            }
        }

        console.write_rendered_segments(vec![Segment::plain(content.to_owned())])
    }

    /// Page a group of Console prints as one document. Tables, panels, and
    /// other renderables receive the active console's width and theme. Cursor
    /// controls are omitted, and `allow_color` controls styles and hyperlinks.
    ///
    /// On a pipe, inside a capture, or after a pager failure, the formatted
    /// segments are written once through the console's regular output path.
    pub fn page(&self, console: &Console, print: impl FnOnce(&Console)) -> io::Result<()> {
        let mut segments = console.capture_segments(print);
        segments.retain(|segment| !segment.is_control());
        if !self.allow_color {
            for segment in &mut segments {
                segment.style = None;
            }
        }
        if console.uses_standard_stream()
            && console.is_terminal()
            && console.should_prompt()
            && !console.is_capturing_prints()
        {
            let (command, args) = self.resolve_command();
            let content = console.encode_to_string(&segments);
            if spawn_pager(console, &command, &args, &content).is_ok() {
                return Ok(());
            }
        }
        console.write_rendered_segments(segments)
    }

    fn resolve_command(&self) -> (String, Vec<String>) {
        let command = self
            .command
            .clone()
            .or_else(|| std::env::var("PAGER").ok())
            .unwrap_or_else(|| {
                #[cfg(windows)]
                {
                    "more".to_string()
                }
                #[cfg(not(windows))]
                {
                    "less".to_string()
                }
            });

        let mut parts = command.split_whitespace();
        let bin = parts.next().unwrap_or("less").to_string();

        let mut args: Vec<String> = parts.map(str::to_string).collect();

        if self.allow_color && bin == "less" && args.iter().all(|arg| arg != "-R") {
            args.push("-R".to_string());
        }

        (bin, args)
    }
}

fn spawn_pager(console: &Console, command: &str, args: &[String], content: &str) -> io::Result<()> {
    // A diagnostic console must keep the pager's displayed document off
    // stdout, which may carry machine-readable application output. Duplicate
    // the handle without changing the parent's process-wide descriptors.
    let output = if console.writes_to_stderr() {
        Stdio::from(os_pipe::dup_stderr()?)
    } else {
        Stdio::inherit()
    };
    let mut child = Command::new(command)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(output)
        .stderr(Stdio::inherit())
        .spawn()?;

    // Drop the unbuffered pipe to deliver EOF, then reap the child even when
    // writing failed. Its exit status distinguishes a normal quit from a crash.
    let write_result = child
        .stdin
        .take()
        .expect("pager stdin was configured as piped")
        .write_all(content.as_bytes());
    let status = child.wait()?;
    if !status.success() {
        return Err(io::Error::other(format!("pager exited with {status}")));
    }
    match write_result {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}

enum PromptInput<'a> {
    Stdin,
    Provided(&'a mut dyn io::BufRead),
}

impl PromptInput<'_> {
    // Serialize the displayed question and its read. Release stdin before a
    // parser or validator runs: either may ask another question. Defaults
    // returned without a read never contend for the process input lock.
    fn with_reader<T>(&mut self, read: impl FnOnce(&mut dyn io::BufRead) -> T) -> T {
        match self {
            Self::Stdin => read(&mut io::stdin().lock()),
            Self::Provided(reader) => read(*reader),
        }
    }
}

/// Read a line from input with a maximum byte length limit.
///
/// Unlike `BufRead::read_line`, this function enforces the limit *during* reading
/// rather than after, preventing memory exhaustion from extremely long input.
///
/// Returns the line as a `String` (including trailing newline if present).
/// On EOF with no data, returns `Err(PromptError::Eof)`.
/// On exceeding the limit, returns `Err(PromptError::InputTooLong)`.
fn read_line_limited<R: io::BufRead + ?Sized>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<String, PromptError> {
    let mut buf = Vec::with_capacity(max_bytes.min(1024));
    let mut total = 0usize;

    loop {
        let available = reader.fill_buf()?;

        if available.is_empty() {
            // EOF reached
            if buf.is_empty() {
                return Err(PromptError::Eof);
            }
            break;
        }

        // Look for newline in the available buffer
        if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
            let line_len = newline_pos + 1; // include the newline
            if total + line_len > max_bytes {
                return Err(PromptError::InputTooLong {
                    limit: max_bytes,
                    received: total + line_len,
                });
            }
            buf.extend_from_slice(&available[..line_len]);
            reader.consume(line_len);
            break;
        }

        // No newline yet; check running total
        if total + available.len() > max_bytes {
            return Err(PromptError::InputTooLong {
                limit: max_bytes,
                received: total + available.len(),
            });
        }

        buf.extend_from_slice(available);
        total += available.len();
        let len = available.len();
        reader.consume(len);
    }

    String::from_utf8(buf).map_err(|e| PromptError::Validation(format!("invalid UTF-8: {e}")))
}

fn trim_newline(line: &str) -> &str {
    line.trim_end_matches(&['\n', '\r'][..])
}

/// A choice for the Select prompt.
#[derive(Debug, Clone)]
pub struct Choice {
    /// The value returned when this choice is selected.
    pub value: String,
    /// Optional display label (if different from value).
    pub label: Option<String>,
}

impl Choice {
    /// Create a choice where value and label are the same.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: None,
        }
    }

    /// Create a choice with a separate display label.
    #[must_use]
    pub fn with_label(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: Some(label.into()),
        }
    }

    /// Get the display text for this choice.
    #[must_use]
    pub fn display(&self) -> &str {
        self.label.as_deref().unwrap_or(&self.value)
    }
}

impl<S: Into<String>> From<S> for Choice {
    fn from(value: S) -> Self {
        Self::new(value)
    }
}

/// Select prompt for choosing from a list of options.
///
/// Displays numbered choices and allows selection by number or by typing
/// the choice value directly.
///
/// # Examples
///
/// ```rust,ignore
/// use rich_rust::interactive::Select;
///
/// let color = Select::new("Pick a color")
///     .choices(["red", "green", "blue"])
///     .default("blue")
///     .ask(&console)?;
/// ```
#[derive(Debug, Clone)]
pub struct Select {
    label: String,
    choices: Vec<Choice>,
    default: Option<String>,
    show_default: bool,
    markup: bool,
    max_length: usize,
}

impl Select {
    /// Create a new select prompt.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            choices: Vec::new(),
            default: None,
            show_default: true,
            markup: true,
            max_length: DEFAULT_MAX_INPUT_LENGTH,
        }
    }

    /// Add choices to select from.
    #[must_use]
    pub fn choices<I, C>(mut self, choices: I) -> Self
    where
        I: IntoIterator<Item = C>,
        C: Into<Choice>,
    {
        self.choices.extend(choices.into_iter().map(Into::into));
        self
    }

    /// Add a single choice.
    #[must_use]
    pub fn choice(mut self, choice: impl Into<Choice>) -> Self {
        self.choices.push(choice.into());
        self
    }

    /// Set the default choice (used when user enters empty input or in non-interactive mode).
    ///
    /// Values and display labels match case-insensitively. The selected choice's
    /// canonical value is returned; an unknown default is a validation error.
    #[must_use]
    pub fn default(mut self, default: impl Into<String>) -> Self {
        self.default = Some(default.into());
        self
    }

    /// Show/hide the default value in the prompt.
    #[must_use]
    pub const fn show_default(mut self, show_default: bool) -> Self {
        self.show_default = show_default;
        self
    }

    /// Enable/disable markup parsing for the prompt label.
    /// Choice display text and the displayed default are always literal.
    #[must_use]
    pub const fn markup(mut self, markup: bool) -> Self {
        self.markup = markup;
        self
    }

    /// Set maximum input length in bytes.
    ///
    /// If input exceeds this limit, `ask()` returns `PromptError::InputTooLong`.
    /// Defaults to [`DEFAULT_MAX_INPUT_LENGTH`] (64 KiB).
    #[must_use]
    pub const fn max_length(mut self, max_bytes: usize) -> Self {
        self.max_length = if max_bytes == 0 { 1 } else { max_bytes };
        self
    }

    /// Ask for selection using stdin.
    pub fn ask(&self, console: &Console) -> Result<String, PromptError> {
        self.ask_with_input(console, PromptInput::Stdin)
    }

    /// Ask for selection from a provided reader (useful for tests).
    pub fn ask_from<R: io::BufRead>(
        &self,
        console: &Console,
        reader: &mut R,
    ) -> Result<String, PromptError> {
        self.ask_with_input(console, PromptInput::Provided(reader))
    }

    fn ask_with_input(
        &self,
        console: &Console,
        mut input: PromptInput<'_>,
    ) -> Result<String, PromptError> {
        if self.choices.is_empty() {
            return Err(PromptError::Validation("No choices provided".to_string()));
        }

        let default = self
            .default
            .as_deref()
            .map(|value| {
                self.find_choice(value).ok_or_else(|| {
                    PromptError::Validation(format!("Invalid default choice: {value}"))
                })
            })
            .transpose()?;

        if !console.should_prompt() {
            return default
                .map(|choice| choice.value.clone())
                .ok_or(PromptError::NotInteractive);
        }

        loop {
            let line = input.with_reader(|reader| {
                self.print_choices(console, default)?;
                self.print_prompt(console, default)?;
                read_line_limited(reader, self.max_length)
            })?;
            let input = trim_newline(&line).trim();

            // Empty input uses default
            if input.is_empty() {
                if let Some(choice) = default {
                    return Ok(choice.value.clone());
                }
                self.print_error(console, "Please select an option.")?;
                continue;
            }

            // Try as number first
            if let Ok(num) = input.parse::<usize>()
                && num >= 1
                && num <= self.choices.len()
            {
                return Ok(self.choices[num - 1].value.clone());
            }

            // Try as exact match (case insensitive)
            if let Some(choice) = self.find_choice(input) {
                return Ok(choice.value.clone());
            }

            self.print_error(console, &format!("Invalid choice: {input}"))?;
        }
    }

    fn find_choice(&self, input: &str) -> Option<&Choice> {
        let input_lower = input.to_lowercase();
        self.choices.iter().find(|c| {
            c.value.to_lowercase() == input_lower || c.display().to_lowercase() == input_lower
        })
    }

    fn print_choices(&self, console: &Console, default: Option<&Choice>) -> io::Result<()> {
        for (i, choice) in self.choices.iter().enumerate() {
            let num = i + 1;
            let is_default = default.is_some_and(|default| std::ptr::eq(default, choice));

            let number_style = if is_default && self.show_default {
                "bold cyan"
            } else {
                "cyan"
            };
            let mut line = Text::new("  ");
            line.append_styled(&format!("{num}."), console.get_style(number_style));
            line.append(" ");
            line.append(choice.display());
            if is_default && self.show_default {
                line.append_styled(" (default)", console.get_style("dim"));
            }

            console.try_print_items(&[(&line).into()])?;
        }
        Ok(())
    }

    fn print_prompt(&self, console: &Console, default: Option<&Choice>) -> io::Result<()> {
        let mut suffix = Text::new("");
        if self.show_default
            && let Some(default) = default
        {
            suffix.append(" [");
            suffix.append(default.display());
            suffix.append("]");
        }
        suffix.append(": ");

        console.try_print_items_with_options(
            &[self.label.as_str().into(), (&suffix).into()],
            &PrintOptions::new()
                .with_sep("")
                .with_markup(self.markup)
                .with_no_newline(true)
                .with_highlight(self.markup),
        )
    }

    fn print_error(&self, console: &Console, message: &str) -> io::Result<()> {
        let style = Style::parse("bold red").unwrap_or_default();
        console.try_print_with_options(
            message,
            &PrintOptions::new().with_markup(false).with_style(style),
        )
    }
}

/// Confirm prompt (yes/no question).
///
/// # Examples
///
/// ```rust,ignore
/// use rich_rust::interactive::Confirm;
///
/// let proceed = Confirm::new("Continue?")
///     .default(true)
///     .ask(&console)?;
/// ```
#[derive(Debug, Clone)]
pub struct Confirm {
    label: String,
    default: Option<bool>,
    markup: bool,
    max_length: usize,
}

impl Confirm {
    /// Create a new confirmation prompt.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            default: None,
            markup: true,
            max_length: DEFAULT_MAX_INPUT_LENGTH,
        }
    }

    /// Set the default value.
    #[must_use]
    pub const fn default(mut self, default: bool) -> Self {
        self.default = Some(default);
        self
    }

    /// Enable/disable markup parsing for the prompt label.
    #[must_use]
    pub const fn markup(mut self, markup: bool) -> Self {
        self.markup = markup;
        self
    }

    /// Set maximum input length in bytes.
    ///
    /// If input exceeds this limit, `ask()` returns `PromptError::InputTooLong`.
    /// Defaults to [`DEFAULT_MAX_INPUT_LENGTH`] (64 KiB).
    #[must_use]
    pub const fn max_length(mut self, max_bytes: usize) -> Self {
        self.max_length = if max_bytes == 0 { 1 } else { max_bytes };
        self
    }

    /// Ask for confirmation using stdin.
    pub fn ask(&self, console: &Console) -> Result<bool, PromptError> {
        self.ask_with_input(console, PromptInput::Stdin)
    }

    /// Ask for confirmation from a provided reader (useful for tests).
    pub fn ask_from<R: io::BufRead>(
        &self,
        console: &Console,
        reader: &mut R,
    ) -> Result<bool, PromptError> {
        self.ask_with_input(console, PromptInput::Provided(reader))
    }

    fn ask_with_input(
        &self,
        console: &Console,
        mut input: PromptInput<'_>,
    ) -> Result<bool, PromptError> {
        if !console.should_prompt() {
            return self.default.ok_or(PromptError::NotInteractive);
        }

        loop {
            let line = input.with_reader(|reader| {
                self.print_prompt(console)?;
                read_line_limited(reader, self.max_length)
            })?;
            let input = trim_newline(&line).trim().to_lowercase();

            if input.is_empty() {
                if let Some(default) = self.default {
                    return Ok(default);
                }
                self.print_error(console, "Please enter y or n.")?;
                continue;
            }

            match input.as_str() {
                "y" | "yes" | "true" | "1" => return Ok(true),
                "n" | "no" | "false" | "0" => return Ok(false),
                _ => {
                    self.print_error(console, "Please enter y or n.")?;
                }
            }
        }
    }

    fn print_prompt(&self, console: &Console) -> io::Result<()> {
        let choices = match self.default {
            Some(true) => "[Y/n]",
            Some(false) => "[y/N]",
            None => "[y/n]",
        };
        let suffix = Text::new(format!(" {choices}: "));

        console.try_print_items_with_options(
            &[self.label.as_str().into(), (&suffix).into()],
            &PrintOptions::new()
                .with_sep("")
                .with_markup(self.markup)
                .with_no_newline(true)
                .with_highlight(self.markup),
        )
    }

    fn print_error(&self, console: &Console, message: &str) -> io::Result<()> {
        let style = Style::parse("bold red").unwrap_or_default();
        console.try_print_with_options(
            message,
            &PrintOptions::new().with_markup(false).with_style(style),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as StdError;
    use std::io::Write;

    #[derive(Clone)]
    struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

    impl Write for SharedBuffer {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.lock().unwrap().flush()
        }
    }

    #[test]
    fn test_status_non_interactive_prints_message_once() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let _status = Status::new(&console, "Working...").expect("status");

        let out = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("Working...\n"));
    }

    #[test]
    fn test_prompt_non_interactive_uses_default() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Name").default("Alice");
        let answer = prompt.ask(&console).expect("prompt");
        assert_eq!(answer, "Alice");

        // Non-interactive prompt should not print.
        assert!(buffer.0.lock().unwrap().is_empty());
    }

    #[test]
    fn test_prompt_from_reader_validates_and_reprompts() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Age").validate(|value| {
            if value.chars().all(|c| c.is_ascii_digit()) {
                Ok(())
            } else {
                Err("digits only".to_string())
            }
        });

        let input = b"nope\n42\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = prompt.ask_from(&console, &mut reader).expect("prompt");
        assert_eq!(answer, "42");

        let out = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&out);
        // The error message may have ANSI codes around it due to the bold red style,
        // so we just check for the text content rather than a literal sequence with newline.
        assert!(
            text.contains("digits only"),
            "Expected error message 'digits only' in output, got: {text:?}"
        );
    }

    fn pager_fallback_console(terminal: bool) -> (Console, SharedBuffer) {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(terminal)
            .width(5)
            .highlight(true)
            .markup(true)
            .file(Box::new(buffer.clone()))
            .build();
        (console, buffer)
    }

    #[test]
    fn pager_fallback_preserves_literal_content_and_records_it() {
        for terminal in [false, true] {
            let (console, buffer) = pager_fallback_console(terminal);
            let pager = Pager::new().command("rich-rust-test-pager-does-not-exist");
            let content = "[bold]界  true  123[/]\t\r\n\nlast  ";

            console.begin_capture();
            pager.show(&console, content).unwrap();
            assert_eq!(*buffer.0.lock().unwrap(), content.as_bytes());
            assert_eq!(console.end_capture(), vec![Segment::plain(content)]);
        }
    }

    #[test]
    fn page_captures_renderables_filters_controls_and_replays_once() {
        use crate::renderables::Rule;
        use crate::segment::{ControlCode, ControlType};
        let (console, buffer) = pager_fallback_console(true);
        let pager = Pager::new().command("rich-rust-test-pager-does-not-exist");
        for color in [false, true] {
            let pager = pager.clone().allow_color(color);
            console.begin_capture();
            pager
                .page(&console, |c| {
                    c.print_styled("head", Style::new().bold());
                    c.print_renderable(&Rule::new().character("-"));
                    c.print_segments(&[Segment::control(vec![ControlCode::new(
                        ControlType::Bell,
                    )])]);
                })
                .unwrap();
            let recorded = console.end_capture();
            let text: String = recorded.iter().map(|s| s.text.as_ref()).collect();
            assert_eq!(text, "head\n-----\n");
            assert!(recorded.iter().all(|s| !s.is_control()));
            assert_eq!(recorded.iter().any(|s| s.style.is_some()), color);
        }
        let visible = buffer.0.lock().unwrap().clone();
        let outer = console.capture(|c| {
            Pager::new()
                .command("true")
                .allow_color(false)
                .page(c, |c| c.print("page"))
                .unwrap();
        });
        assert_eq!(outer, "page\n");
        assert_eq!(*buffer.0.lock().unwrap(), visible);
    }

    #[test]
    fn pager_reports_fallback_writer_errors() {
        let console = Console::builder()
            .force_terminal(false)
            .file(Box::new(io::Cursor::new([0_u8; 0])))
            .build();
        let err = Pager::new().show(&console, "output").unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WriteZero);
    }

    #[cfg(unix)]
    #[test]
    fn pager_reports_failure_when_child_consumes_all_input() {
        let console = Console::new();
        // grep consumes the entire input and exits 1 when the pattern is absent.
        let content = "[link]  界\t\n\ntrue";
        let error = spawn_pager(
            &console,
            "grep",
            &["-q".to_string(), "missing".to_string()],
            content,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
    }

    #[cfg(unix)]
    #[test]
    fn pager_early_close_uses_child_exit_status() {
        let content = "first\n".repeat(1_000_000);
        let console = Console::new();

        // The input exceeds pipe capacity. A pager quitting successfully
        // without reading it is a normal user dismissal.
        spawn_pager(&console, "true", &[], &content).unwrap();

        let error = spawn_pager(&console, "false", &[], &content).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
    }

    #[test]
    fn test_select_by_number() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick a color").choices(["red", "green", "blue"]);

        let input = b"2\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = select.ask_from(&console, &mut reader).expect("select");
        assert_eq!(answer, "green");
    }

    #[test]
    fn test_select_by_value() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick a color").choices(["red", "green", "blue"]);

        let input = b"blue\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = select.ask_from(&console, &mut reader).expect("select");
        assert_eq!(answer, "blue");
    }

    #[test]
    fn test_select_case_insensitive() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick").choices(["Red", "Green"]);

        let input = b"red\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = select.ask_from(&console, &mut reader).expect("select");
        assert_eq!(answer, "Red");
    }

    #[test]
    fn test_select_default() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick").choices(["a", "b", "c"]).default("b");

        let input = b"\n"; // Empty input
        let mut reader = io::Cursor::new(&input[..]);
        let answer = select.ask_from(&console, &mut reader).expect("select");
        assert_eq!(answer, "b");
    }

    #[test]
    fn test_select_non_interactive_uses_default() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick").choices(["a", "b"]).default("b");
        let answer = select.ask(&console).expect("select");
        assert_eq!(answer, "b");
    }

    #[test]
    fn test_select_with_labels() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick")
            .choice(Choice::with_label("us-east-1", "US East (N. Virginia)"))
            .choice(Choice::with_label("eu-west-1", "EU (Ireland)"));

        let input = b"1\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = select.ask_from(&console, &mut reader).expect("select");
        assert_eq!(answer, "us-east-1");
    }

    #[test]
    fn test_confirm_yes() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?");

        let input = b"y\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = confirm.ask_from(&console, &mut reader).expect("confirm");
        assert!(answer);
    }

    #[test]
    fn test_confirm_no() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?");

        let input = b"n\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = confirm.ask_from(&console, &mut reader).expect("confirm");
        assert!(!answer);
    }

    #[test]
    fn test_confirm_default_yes() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?").default(true);

        let input = b"\n"; // Empty input
        let mut reader = io::Cursor::new(&input[..]);
        let answer = confirm.ask_from(&console, &mut reader).expect("confirm");
        assert!(answer);
    }

    #[test]
    fn test_confirm_non_interactive_uses_default() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?").default(false);
        let answer = confirm.ask(&console).expect("confirm");
        assert!(!answer);
    }

    #[test]
    fn test_choice_display() {
        let simple = Choice::new("value");
        assert_eq!(simple.display(), "value");

        let labeled = Choice::with_label("value", "Display Label");
        assert_eq!(labeled.display(), "Display Label");
    }

    // ========================================================================
    // Comprehensive Prompt Tests (bd-1trs)
    // ========================================================================

    #[test]
    fn test_prompt_builder_chain() {
        // Test that all builder methods work and return Self for chaining
        let prompt = Prompt::new("Enter name")
            .default("Alice")
            .allow_empty(true)
            .show_default(false)
            .markup(false)
            .validate(|_| Ok(()));

        assert_eq!(prompt.label, "Enter name");
        assert_eq!(prompt.default, Some("Alice".to_string()));
        assert!(prompt.allow_empty);
        assert!(!prompt.show_default);
        assert!(!prompt.markup);
        assert!(prompt.validator.is_some());
    }

    #[test]
    fn test_prompt_display_shows_default() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        // Disable markup on prompt so [Bob] appears literally in output
        let prompt = Prompt::new("Name")
            .default("Bob")
            .show_default(true)
            .markup(false);
        let input = b"Alice\n";
        let mut reader = io::Cursor::new(&input[..]);
        let _ = prompt.ask_from(&console, &mut reader);

        let out = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&out);
        // Should show "Name [Bob]: " format
        assert!(text.contains("Name"), "Expected 'Name' in output: {text:?}");
        assert!(
            text.contains("[Bob]"),
            "Expected '[Bob]' in output: {text:?}"
        );
    }

    #[test]
    fn test_prompt_display_hides_default() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Name").default("Bob").show_default(false);
        let input = b"Alice\n";
        let mut reader = io::Cursor::new(&input[..]);
        let _ = prompt.ask_from(&console, &mut reader);

        let out = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&out);
        // Should show "Name: " without the default
        assert!(text.contains("Name"), "Expected 'Name' in output: {text:?}");
        assert!(
            !text.contains("[Bob]"),
            "Should NOT show '[Bob]' when show_default=false: {text:?}"
        );
    }

    #[test]
    fn test_prompt_display_escapes_markup_in_default() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(true) // Markup enabled
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        // Default contains markup-like text that should be escaped
        let prompt = Prompt::new("Name").default("[bold]text[/]").markup(true);
        let input = b"Alice\n";
        let mut reader = io::Cursor::new(&input[..]);
        let _ = prompt.ask_from(&console, &mut reader);

        // The default should be escaped so it displays literally
        let out = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(
            text.contains("Name [[bold]text[/]]: "),
            "Expected a literal default in output: {text:?}"
        );
    }

    #[test]
    fn test_prompt_empty_input_uses_default() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Name").default("DefaultName");
        let input = b"\n"; // Empty input
        let mut reader = io::Cursor::new(&input[..]);
        let answer = prompt.ask_from(&console, &mut reader).expect("prompt");
        assert_eq!(answer, "DefaultName");
    }

    #[test]
    fn test_prompt_no_default_no_allow_empty_reprompts() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Name").allow_empty(false);
        // First empty, then valid
        let input = b"\nAlice\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = prompt.ask_from(&console, &mut reader).expect("prompt");
        assert_eq!(answer, "Alice");

        let out = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(
            text.contains("Input required"),
            "Expected 'Input required' error message: {text:?}"
        );
    }

    #[test]
    fn test_prompt_allow_empty_true() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Name").allow_empty(true);
        let input = b"\n"; // Empty input
        let mut reader = io::Cursor::new(&input[..]);
        let answer = prompt.ask_from(&console, &mut reader).expect("prompt");
        assert_eq!(answer, ""); // Empty is allowed
    }

    #[test]
    fn test_prompt_validation_passes_on_valid_input() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Email").validate(|value| {
            if value.contains('@') {
                Ok(())
            } else {
                Err("must contain @".to_string())
            }
        });

        let input = b"test@example.com\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = prompt.ask_from(&console, &mut reader).expect("prompt");
        assert_eq!(answer, "test@example.com");

        // No error message should be printed
        let out = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(
            !text.contains("must contain @"),
            "Should not show error for valid input: {text:?}"
        );
    }

    #[test]
    fn test_prompt_multiple_validation_failures() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Number").validate(|value| {
            value
                .parse::<i32>()
                .map(|_| ())
                .map_err(|_| "must be a number".to_string())
        });

        // Multiple invalid inputs, then valid
        let input = b"abc\nxyz\n42\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = prompt.ask_from(&console, &mut reader).expect("prompt");
        assert_eq!(answer, "42");

        let out = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&out);
        // Should have shown the error message (at least twice)
        let error_count = text.matches("must be a number").count();
        assert!(
            error_count >= 2,
            "Expected at least 2 error messages, found {error_count}: {text:?}"
        );
    }

    #[test]
    fn test_prompt_input_whitespace_trimmed() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Name");
        let input = b"  Alice  \n"; // Whitespace around input
        let mut reader = io::Cursor::new(&input[..]);
        let answer = prompt.ask_from(&console, &mut reader).expect("prompt");
        // Trailing whitespace should be trimmed
        assert_eq!(answer, "  Alice");
    }

    #[test]
    fn test_prompt_eof_returns_error() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Name");
        let input = b""; // Empty input (EOF)
        let mut reader = io::Cursor::new(&input[..]);
        let result = prompt.ask_from(&console, &mut reader);
        assert!(matches!(result, Err(PromptError::Eof)));
    }

    #[test]
    fn test_prompt_debug_impl() {
        let prompt = Prompt::new("Name").default("Alice").validate(|_| Ok(()));

        let debug_str = format!("{prompt:?}");
        assert!(
            debug_str.contains("Prompt"),
            "Debug should contain 'Prompt': {debug_str}"
        );
        assert!(
            debug_str.contains("Name"),
            "Debug should contain label: {debug_str}"
        );
        assert!(
            debug_str.contains("Alice"),
            "Debug should contain default: {debug_str}"
        );
        assert!(
            debug_str.contains("<validator>"),
            "Debug should show validator placeholder: {debug_str}"
        );
    }

    #[test]
    fn test_prompt_error_display() {
        let not_interactive = PromptError::NotInteractive;
        assert_eq!(
            format!("{not_interactive}"),
            "prompt requires an interactive console"
        );

        let eof = PromptError::Eof;
        assert_eq!(format!("{eof}"), "prompt input reached EOF");

        let validation = PromptError::Validation("invalid input".to_string());
        assert_eq!(format!("{validation}"), "invalid input");

        let io_err = PromptError::Io(io::Error::new(io::ErrorKind::NotFound, "file not found"));
        assert!(format!("{io_err}").contains("file not found"));
    }

    #[test]
    fn test_prompt_error_source() {
        let not_interactive = PromptError::NotInteractive;
        assert!(StdError::source(&not_interactive).is_none());

        let eof = PromptError::Eof;
        assert!(StdError::source(&eof).is_none());

        let validation = PromptError::Validation("test".to_string());
        assert!(StdError::source(&validation).is_none());

        let io_err = PromptError::Io(io::Error::new(io::ErrorKind::NotFound, "test"));
        assert!(StdError::source(&io_err).is_some());
    }

    #[test]
    fn test_prompt_error_from_io_error() {
        let io_err = io::Error::new(io::ErrorKind::PermissionDenied, "access denied");
        let prompt_err: PromptError = io_err.into();
        assert!(matches!(prompt_err, PromptError::Io(_)));
        assert!(format!("{prompt_err}").contains("access denied"));
    }

    #[test]
    fn test_prompt_markup_in_label() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(true)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        // Label with markup - should be processed when markup=true
        let prompt = Prompt::new("[bold]Name[/]").markup(true);
        let input = b"Alice\n";
        let mut reader = io::Cursor::new(&input[..]);
        let _ = prompt.ask_from(&console, &mut reader);

        // The prompt label should have been printed
        let out = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("Name"), "Expected 'Name' in output: {text:?}");
    }

    #[test]
    fn test_prompt_markup_disabled_in_label() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(true)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        // Label with markup tags - should be printed literally when markup=false
        let prompt = Prompt::new("[bold]Name[/]").markup(false);
        let input = b"Alice\n";
        let mut reader = io::Cursor::new(&input[..]);
        let _ = prompt.ask_from(&console, &mut reader);

        let out = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&out);
        // With markup=false, the literal brackets should appear
        assert!(
            text.contains("[bold]Name[/]"),
            "Expected literal '[bold]Name[/]' in output: {text:?}"
        );
    }

    #[test]
    fn test_prompt_clone() {
        let prompt = Prompt::new("Name")
            .default("Alice")
            .allow_empty(true)
            .show_default(false)
            .markup(false);

        let cloned = prompt.clone();
        assert_eq!(cloned.label, prompt.label);
        assert_eq!(cloned.default, prompt.default);
        assert_eq!(cloned.allow_empty, prompt.allow_empty);
        assert_eq!(cloned.show_default, prompt.show_default);
        assert_eq!(cloned.markup, prompt.markup);
    }

    // ========================================================================
    // Additional PromptError Tests
    // ========================================================================

    #[test]
    fn test_prompt_not_interactive_error() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(false) // Not interactive
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        // No default set
        let prompt = Prompt::new("Name");
        let result = prompt.ask(&console);
        assert!(matches!(result, Err(PromptError::NotInteractive)));
    }

    // ========================================================================
    // InputTooLong variant tests (bd-2e33)
    // ========================================================================

    #[test]
    fn test_prompt_error_input_too_long_display() {
        let err = PromptError::InputTooLong {
            limit: 256,
            received: 1024,
        };
        assert_eq!(
            err.to_string(),
            "input too long: received at least 1024 bytes, limit is 256 bytes"
        );
    }

    #[test]
    fn test_prompt_error_input_too_long_source_is_none() {
        let err = PromptError::InputTooLong {
            limit: 100,
            received: 200,
        };
        assert!(StdError::source(&err).is_none());
    }

    #[test]
    fn test_prompt_error_is_input_too_long() {
        let too_long = PromptError::InputTooLong {
            limit: 100,
            received: 200,
        };
        assert!(too_long.is_input_too_long());

        let eof = PromptError::Eof;
        assert!(!eof.is_input_too_long());

        let not_interactive = PromptError::NotInteractive;
        assert!(!not_interactive.is_input_too_long());

        let validation = PromptError::Validation("test".to_string());
        assert!(!validation.is_input_too_long());

        let io_err = PromptError::Io(io::Error::other("test"));
        assert!(!io_err.is_input_too_long());
    }

    #[test]
    fn test_prompt_error_input_limit() {
        let too_long = PromptError::InputTooLong {
            limit: 100,
            received: 200,
        };
        assert_eq!(too_long.input_limit(), Some(100));

        let eof = PromptError::Eof;
        assert_eq!(eof.input_limit(), None);

        let not_interactive = PromptError::NotInteractive;
        assert_eq!(not_interactive.input_limit(), None);
    }

    #[test]
    fn test_prompt_error_input_too_long_debug() {
        let err = PromptError::InputTooLong {
            limit: 64 * 1024,
            received: 128 * 1024,
        };
        let debug_str = format!("{err:?}");
        assert!(debug_str.contains("InputTooLong"));
        assert!(debug_str.contains("65536"));
        assert!(debug_str.contains("131072"));
    }

    #[test]
    fn test_default_max_input_length_constant() {
        assert_eq!(super::DEFAULT_MAX_INPUT_LENGTH, 64 * 1024);
        assert_eq!(super::DEFAULT_MAX_INPUT_LENGTH, 65536);
    }

    // ========================================================================
    // read_line_limited tests (bd-uqdk)
    // ========================================================================

    #[test]
    fn test_read_line_limited_normal_input() {
        let mut reader = io::Cursor::new("hello world\n");
        let result = super::read_line_limited(&mut reader, 100).unwrap();
        assert_eq!(result, "hello world\n");
    }

    #[test]
    fn test_read_line_limited_exactly_at_limit() {
        let input = "ab\n"; // 3 bytes
        let mut reader = io::Cursor::new(input);
        let result = super::read_line_limited(&mut reader, 3).unwrap();
        assert_eq!(result, "ab\n");
    }

    #[test]
    fn test_read_line_limited_exceeds_limit() {
        let mut reader = io::Cursor::new("this is a long input\n");
        let result = super::read_line_limited(&mut reader, 5);
        assert!(matches!(
            result,
            Err(PromptError::InputTooLong { limit: 5, .. })
        ));
    }

    #[test]
    fn test_read_line_limited_empty_eof() {
        let mut reader = io::Cursor::new("");
        let result = super::read_line_limited(&mut reader, 100);
        assert!(matches!(result, Err(PromptError::Eof)));
    }

    #[test]
    fn test_read_line_limited_no_newline_eof() {
        let mut reader = io::Cursor::new("no newline");
        let result = super::read_line_limited(&mut reader, 100).unwrap();
        assert_eq!(result, "no newline");
    }

    #[test]
    fn test_read_line_limited_empty_line() {
        let mut reader = io::Cursor::new("\n");
        let result = super::read_line_limited(&mut reader, 100).unwrap();
        assert_eq!(result, "\n");
    }

    #[test]
    fn test_read_line_limited_unicode_input() {
        let mut reader = io::Cursor::new("héllo 世界\n");
        let result = super::read_line_limited(&mut reader, 100).unwrap();
        assert_eq!(result, "héllo 世界\n");
    }

    #[test]
    fn test_read_line_limited_invalid_utf8() {
        let invalid: Vec<u8> = vec![0xff, 0xfe, b'\n'];
        let mut reader = io::Cursor::new(invalid);
        let result = super::read_line_limited(&mut reader, 100);
        assert!(
            matches!(result, Err(PromptError::Validation(ref msg)) if msg.contains("UTF-8")),
            "Expected Validation error with UTF-8 message, got: {result:?}"
        );
    }

    #[test]
    fn test_read_line_limited_one_byte_limit() {
        // Only a single newline fits
        let mut reader = io::Cursor::new("\n");
        let result = super::read_line_limited(&mut reader, 1).unwrap();
        assert_eq!(result, "\n");

        // Anything longer fails
        let mut reader2 = io::Cursor::new("a\n");
        let result2 = super::read_line_limited(&mut reader2, 1);
        assert!(matches!(
            result2,
            Err(PromptError::InputTooLong { limit: 1, .. })
        ));
    }

    #[test]
    fn test_read_line_limited_multiple_lines_reads_first() {
        let mut reader = io::Cursor::new("line1\nline2\n");
        let result = super::read_line_limited(&mut reader, 100).unwrap();
        assert_eq!(result, "line1\n");
        // Second line is still available
        let result2 = super::read_line_limited(&mut reader, 100).unwrap();
        assert_eq!(result2, "line2\n");
    }

    #[test]
    fn test_read_line_limited_crlf_input() {
        let mut reader = io::Cursor::new("hello\r\n");
        let result = super::read_line_limited(&mut reader, 100).unwrap();
        // Reads up to and including \n; \r is part of the content
        assert_eq!(result, "hello\r\n");
    }

    // ========================================================================
    // Prompt max_length integration tests (bd-1jm0)
    // ========================================================================

    #[test]
    fn test_prompt_max_length_builder() {
        let prompt = Prompt::new("Test").max_length(100);
        assert_eq!(prompt.max_length, 100);
    }

    #[test]
    fn test_prompt_max_length_zero_clamped_to_one() {
        let prompt = Prompt::new("Test").max_length(0);
        assert_eq!(prompt.max_length, 1);
    }

    #[test]
    fn test_prompt_default_max_length() {
        let prompt = Prompt::new("Test");
        assert_eq!(prompt.max_length, super::DEFAULT_MAX_INPUT_LENGTH);
    }

    #[test]
    fn test_prompt_max_length_in_debug() {
        let prompt = Prompt::new("Test").max_length(256);
        let debug_str = format!("{prompt:?}");
        assert!(
            debug_str.contains("256"),
            "Debug should contain max_length value: {debug_str}"
        );
        assert!(
            debug_str.contains("max_length"),
            "Debug should contain 'max_length' field: {debug_str}"
        );
    }

    #[test]
    fn test_prompt_input_too_long_via_ask_from() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Name").max_length(5);
        // "this is too long\n" exceeds 5-byte limit
        let input = b"this is too long\n";
        let mut reader = io::Cursor::new(&input[..]);
        let result = prompt.ask_from(&console, &mut reader);
        assert!(
            matches!(result, Err(PromptError::InputTooLong { limit: 5, .. })),
            "Expected InputTooLong error, got: {result:?}"
        );
    }

    #[test]
    fn test_prompt_input_within_max_length() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Name").max_length(100);
        let input = b"Alice\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = prompt.ask_from(&console, &mut reader).expect("prompt");
        assert_eq!(answer, "Alice");
    }

    #[test]
    fn test_prompt_zero_max_length_still_accepts_newline_default() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let prompt = Prompt::new("Name").default("fallback").max_length(0);
        let input = b"\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = prompt.ask_from(&console, &mut reader).expect("prompt");
        assert_eq!(answer, "fallback");
    }

    #[test]
    fn test_prompt_max_length_chaining() {
        let prompt = Prompt::new("Test")
            .default("default")
            .max_length(256)
            .allow_empty(true)
            .validate(|_| Ok(()));

        assert_eq!(prompt.max_length, 256);
        assert_eq!(prompt.default, Some("default".to_string()));
        assert!(prompt.allow_empty);
    }

    // ========================================================================
    // Select and Confirm max_length tests (bd-fal7)
    // ========================================================================

    #[test]
    fn test_select_max_length_builder() {
        let select = Select::new("Pick").choices(["a", "b"]).max_length(128);
        assert_eq!(select.max_length, 128);
    }

    #[test]
    fn test_select_max_length_zero_clamped_to_one() {
        let select = Select::new("Pick").choices(["a", "b"]).max_length(0);
        assert_eq!(select.max_length, 1);
    }

    #[test]
    fn test_select_default_max_length() {
        let select = Select::new("Pick").choices(["a"]);
        assert_eq!(select.max_length, super::DEFAULT_MAX_INPUT_LENGTH);
    }

    #[test]
    fn test_select_input_too_long() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick").choices(["a", "b"]).max_length(3);
        let input = b"this exceeds limit\n";
        let mut reader = io::Cursor::new(&input[..]);
        let result = select.ask_from(&console, &mut reader);
        assert!(
            matches!(result, Err(PromptError::InputTooLong { limit: 3, .. })),
            "Expected InputTooLong, got: {result:?}"
        );
    }

    #[test]
    fn test_select_zero_max_length_still_accepts_newline_default() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick")
            .choices(["alpha", "beta"])
            .default("alpha")
            .max_length(0);
        let input = b"\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = select.ask_from(&console, &mut reader).expect("select");
        assert_eq!(answer, "alpha");
    }

    #[test]
    fn test_confirm_max_length_builder() {
        let confirm = Confirm::new("Continue?").max_length(32);
        assert_eq!(confirm.max_length, 32);
    }

    #[test]
    fn test_confirm_max_length_zero_clamped_to_one() {
        let confirm = Confirm::new("Continue?").max_length(0);
        assert_eq!(confirm.max_length, 1);
    }

    #[test]
    fn test_confirm_default_max_length() {
        let confirm = Confirm::new("Continue?");
        assert_eq!(confirm.max_length, super::DEFAULT_MAX_INPUT_LENGTH);
    }

    #[test]
    fn test_confirm_input_too_long() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?").max_length(3);
        let input = b"this exceeds limit\n";
        let mut reader = io::Cursor::new(&input[..]);
        let result = confirm.ask_from(&console, &mut reader);
        assert!(
            matches!(result, Err(PromptError::InputTooLong { limit: 3, .. })),
            "Expected InputTooLong, got: {result:?}"
        );
    }

    #[test]
    fn test_confirm_zero_max_length_still_accepts_newline_default() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?").default(true).max_length(0);
        let input = b"\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = confirm.ask_from(&console, &mut reader).expect("confirm");
        assert!(answer);
    }

    #[test]
    fn test_confirm_within_max_length() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?").max_length(100);
        let input = b"y\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = confirm.ask_from(&console, &mut reader).expect("confirm");
        assert!(answer);
    }

    // ========================================================================
    // Comprehensive unit tests for interactive.rs (bd-ic9b)
    // ========================================================================

    // --- Pager tests ---

    #[test]
    fn test_pager_builder_defaults() {
        let pager = Pager::new();
        assert!(pager.command.is_none());
        assert!(pager.allow_color);
    }

    #[test]
    fn test_pager_custom_command() {
        let pager = Pager::new().command("more -R");
        assert_eq!(pager.command.as_deref(), Some("more -R"));
    }

    #[test]
    fn test_pager_allow_color_false() {
        let pager = Pager::new().allow_color(false);
        assert!(!pager.allow_color);
    }

    #[test]
    fn test_pager_default_impl() {
        let pager = Pager::default();
        assert!(pager.command.is_none());
        assert!(pager.allow_color);
    }

    #[test]
    fn test_pager_debug_impl() {
        let pager = Pager::new().command("less");
        let debug = format!("{pager:?}");
        assert!(
            debug.contains("Pager"),
            "Debug should contain 'Pager': {debug}"
        );
        assert!(
            debug.contains("less"),
            "Debug should contain command: {debug}"
        );
    }

    #[test]
    fn test_pager_clone() {
        let pager = Pager::new().command("cat").allow_color(false);
        let cloned = pager.clone();
        assert_eq!(cloned.command, pager.command);
        assert_eq!(cloned.allow_color, pager.allow_color);
    }

    // --- Choice tests ---

    #[test]
    fn test_choice_new() {
        let choice = Choice::new("option1");
        assert_eq!(choice.value, "option1");
        assert!(choice.label.is_none());
        assert_eq!(choice.display(), "option1");
    }

    #[test]
    fn test_choice_with_label() {
        let choice = Choice::with_label("us-east-1", "US East (Virginia)");
        assert_eq!(choice.value, "us-east-1");
        assert_eq!(choice.label.as_deref(), Some("US East (Virginia)"));
        assert_eq!(choice.display(), "US East (Virginia)");
    }

    #[test]
    fn test_choice_from_string() {
        let choice: Choice = "hello".into();
        assert_eq!(choice.value, "hello");
        assert!(choice.label.is_none());
    }

    #[test]
    fn test_choice_from_owned_string() {
        let choice: Choice = String::from("world").into();
        assert_eq!(choice.value, "world");
    }

    #[test]
    fn test_choice_debug_and_clone() {
        let choice = Choice::with_label("val", "lbl");
        let debug = format!("{choice:?}");
        assert!(debug.contains("val"));
        assert!(debug.contains("lbl"));

        let cloned = choice.clone();
        assert_eq!(cloned.value, "val");
        assert_eq!(cloned.label.as_deref(), Some("lbl"));
    }

    // --- Select edge case tests ---

    #[test]
    fn test_select_empty_choices_error() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick");
        let input = b"1\n";
        let mut reader = io::Cursor::new(&input[..]);
        let result = select.ask_from(&console, &mut reader);
        assert!(
            matches!(result, Err(PromptError::Validation(ref msg)) if msg.contains("No choices")),
            "Expected Validation error about no choices, got: {result:?}"
        );
    }

    #[test]
    fn test_select_invalid_then_valid() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick").choices(["a", "b", "c"]);
        // First: invalid input, then valid number
        let input = b"999\n2\n";
        let mut reader = io::Cursor::new(&input[..]);
        let result = select.ask_from(&console, &mut reader).expect("select");
        assert_eq!(result, "b");
    }

    #[test]
    fn test_select_non_interactive_no_default_error() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick").choices(["a", "b"]);
        // No default set, non-interactive
        let result = select.ask(&console);
        assert!(matches!(result, Err(PromptError::NotInteractive)));
    }

    #[test]
    fn test_select_eof() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let select = Select::new("Pick").choices(["a", "b"]);
        let input = b"";
        let mut reader = io::Cursor::new(&input[..]);
        let result = select.ask_from(&console, &mut reader);
        assert!(matches!(result, Err(PromptError::Eof)));
    }

    #[test]
    fn test_select_builder_chaining() {
        let select = Select::new("Pick")
            .choices(["a", "b"])
            .choice("c")
            .default("b")
            .show_default(false)
            .markup(false)
            .max_length(512);

        assert_eq!(select.label, "Pick");
        assert_eq!(select.choices.len(), 3);
        assert_eq!(select.default.as_deref(), Some("b"));
        assert!(!select.show_default);
        assert!(!select.markup);
        assert_eq!(select.max_length, 512);
    }

    // --- Confirm edge case tests ---

    #[test]
    fn test_confirm_all_yes_variants() {
        let yes_inputs: &[&[u8]] = &[b"y\n", b"yes\n", b"true\n", b"1\n"];

        for input_bytes in yes_inputs {
            let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
            let console = Console::builder()
                .force_terminal(true)
                .markup(false)
                .file(Box::new(buffer.clone()))
                .build()
                .shared();

            let confirm = Confirm::new("Continue?");
            let mut reader = io::Cursor::new(*input_bytes);
            let msg = format!(
                "Failed on input: {:?}",
                String::from_utf8_lossy(input_bytes)
            );
            let answer = confirm.ask_from(&console, &mut reader).expect(&msg);
            assert!(
                answer,
                "Expected true for input {:?}",
                String::from_utf8_lossy(input_bytes)
            );
        }
    }

    #[test]
    fn test_confirm_all_no_variants() {
        let no_inputs: &[&[u8]] = &[b"n\n", b"no\n", b"false\n", b"0\n"];

        for input_bytes in no_inputs {
            let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
            let console = Console::builder()
                .force_terminal(true)
                .markup(false)
                .file(Box::new(buffer.clone()))
                .build()
                .shared();

            let confirm = Confirm::new("Continue?");
            let mut reader = io::Cursor::new(*input_bytes);
            let msg = format!(
                "Failed on input: {:?}",
                String::from_utf8_lossy(input_bytes)
            );
            let answer = confirm.ask_from(&console, &mut reader).expect(&msg);
            assert!(
                !answer,
                "Expected false for input {:?}",
                String::from_utf8_lossy(input_bytes)
            );
        }
    }

    #[test]
    fn test_confirm_invalid_then_valid() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?");
        // "maybe" is invalid, then "y" is valid
        let input = b"maybe\ny\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = confirm.ask_from(&console, &mut reader).expect("confirm");
        assert!(answer);

        let out = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&out);
        assert!(
            text.contains("Please enter y or n"),
            "Expected error prompt in output: {text:?}"
        );
    }

    #[test]
    fn test_confirm_default_false() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?").default(false);
        let input = b"\n"; // Empty = use default
        let mut reader = io::Cursor::new(&input[..]);
        let answer = confirm.ask_from(&console, &mut reader).expect("confirm");
        assert!(!answer);
    }

    #[test]
    fn test_confirm_no_default_empty_reprompts() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?"); // No default
        // First empty (reprompt), then yes
        let input = b"\ny\n";
        let mut reader = io::Cursor::new(&input[..]);
        let answer = confirm.ask_from(&console, &mut reader).expect("confirm");
        assert!(answer);
    }

    #[test]
    fn test_confirm_eof() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?");
        let input = b"";
        let mut reader = io::Cursor::new(&input[..]);
        let result = confirm.ask_from(&console, &mut reader);
        assert!(matches!(result, Err(PromptError::Eof)));
    }

    #[test]
    fn test_confirm_non_interactive_no_default_error() {
        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .force_terminal(false)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();

        let confirm = Confirm::new("Continue?"); // No default
        let result = confirm.ask(&console);
        assert!(matches!(result, Err(PromptError::NotInteractive)));
    }

    #[test]
    fn test_confirm_builder_chaining() {
        let confirm = Confirm::new("Delete?")
            .default(false)
            .markup(false)
            .max_length(64);

        assert_eq!(confirm.label, "Delete?");
        assert_eq!(confirm.default, Some(false));
        assert!(!confirm.markup);
        assert_eq!(confirm.max_length, 64);
    }

    // --- trim_newline tests ---

    #[test]
    fn test_trim_newline_lf() {
        assert_eq!(super::trim_newline("hello\n"), "hello");
    }

    #[test]
    fn test_trim_newline_crlf() {
        assert_eq!(super::trim_newline("hello\r\n"), "hello");
    }

    #[test]
    fn test_trim_newline_none() {
        assert_eq!(super::trim_newline("hello"), "hello");
    }

    #[test]
    fn test_trim_newline_empty() {
        assert_eq!(super::trim_newline(""), "");
    }

    #[test]
    fn test_trim_newline_only_newline() {
        assert_eq!(super::trim_newline("\n"), "");
    }
}
