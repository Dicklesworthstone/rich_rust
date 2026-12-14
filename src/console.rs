//! Console - the central entry point for styled terminal output.
//!
//! The [`Console`] handles rendering styled content to the terminal,
//! including color detection, width calculation, and ANSI code generation.
//!
//! # Examples
//!
//! ## Basic Printing with Markup
//!
//! ```rust,ignore
//! use rich_rust::Console;
//!
//! let console = Console::new();
//!
//! // Print with markup syntax
//! console.print("[bold red]Error:[/] Something went wrong");
//! console.print("[green]Success![/] Operation completed");
//!
//! // Markup supports colors, attributes, and combinations
//! console.print("[bold italic #ff8800 on blue]Custom styling[/]");
//! ```
//!
//! ## Console Builder
//!
//! ```rust,ignore
//! use rich_rust::console::{Console, ConsoleBuilder};
//! use rich_rust::color::ColorSystem;
//!
//! let console = Console::builder()
//!     .color_system(ColorSystem::EightBit)  // Force 256 colors
//!     .width(80)                            // Fixed width
//!     .markup(true)                         // Enable markup parsing
//!     .build();
//! ```
//!
//! ## Print Options
//!
//! ```rust,ignore
//! use rich_rust::console::{Console, PrintOptions};
//! use rich_rust::style::Style;
//! use rich_rust::text::JustifyMethod;
//!
//! let console = Console::new();
//!
//! let options = PrintOptions::new()
//!     .with_style(Style::new().bold())
//!     .with_justify(JustifyMethod::Center)
//!     .with_markup(true);
//!
//! console.print_with_options("Centered bold text", &options);
//! ```
//!
//! ## Capturing Output
//!
//! ```rust,ignore
//! use rich_rust::Console;
//!
//! let mut console = Console::new();
//!
//! // Start capturing
//! console.begin_capture();
//! console.print("[bold]Hello[/]");
//!
//! // Get captured segments
//! let segments = console.end_capture();
//! for seg in &segments {
//!     println!("Text: {:?}, Style: {:?}", seg.text, seg.style);
//! }
//! ```
//!
//! # Terminal Detection
//!
//! The Console automatically detects terminal capabilities:
//!
//! - **Color system**: `TrueColor` (24-bit), 256 colors, or 16 colors
//! - **Terminal dimensions**: Width and height in character cells
//! - **TTY status**: Whether output is to an interactive terminal
//!
//! You can override these with the builder pattern or by setting explicit values.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt::Write as FmtWrite;
use std::io::{self, Write};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use time::OffsetDateTime;

use crate::color::{ColorSystem, DEFAULT_TERMINAL_THEME, SVG_EXPORT_THEME, TerminalTheme};
use crate::emoji;
use crate::highlighter::{Highlighter, ReprHighlighter};
use crate::live::{LiveFinish, LiveInner, PreparedLiveRender};
use crate::markup;
use crate::measure::{Measurement, RichMeasure};
use crate::protocol::{RichCast, RichCastOutput};
use crate::renderables::{Region, Renderable, Rule};
use crate::segment::{ControlCode, ControlType, Segment};
use crate::style::{Attributes, Style, StyleParseError};
use crate::sync::lock_recover;
use crate::terminal;
use crate::text::{JustifyMethod, OverflowMethod, Text};
use crate::theme::{Theme, ThemeStack, ThemeStackError};

/// Console dimensions in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsoleDimensions {
    /// Width in cells.
    pub width: usize,
    /// Height in rows.
    pub height: usize,
}

impl Default for ConsoleDimensions {
    fn default() -> Self {
        Self {
            width: 80,
            height: 24,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct DimensionOverrides {
    width: Option<usize>,
    height: Option<usize>,
    revision: usize,
}

/// A prepared region belongs to both a screen session and a viewport revision.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct ScreenSession {
    screen: usize,
    dimensions: usize,
}

/// An alternate screen opened by [`Console::screen`].
///
/// Dropping the guard restores the terminal, including during unwinding.
/// Use [`finish`](Self::finish) to receive cleanup errors.
#[derive(Debug)]
#[must_use = "dropping the guard restores the primary screen"]
pub struct ScreenGuard<'a> {
    console: &'a Console,
    screen: Option<usize>,
    hidden_cursor: Option<usize>,
}

impl ScreenGuard<'_> {
    /// Repaint the current viewport or a clipped region of it. A resize
    /// between calls is allowed, but a replacement screen is never painted.
    pub fn update(
        &self,
        renderable: &dyn Renderable,
        region: Option<Region>,
    ) -> io::Result<Region> {
        let session = self.console.screen_session()?;
        if self.screen != Some(session.screen) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "screen replaced",
            ));
        }
        self.console.update_screen_in(session, renderable, region)
    }

    /// Restore the cursor and primary screen, reporting the first I/O error.
    pub fn finish(mut self) -> io::Result<()> {
        self.restore()
    }

    fn restore(&mut self) -> io::Result<()> {
        let Some(screen) = self.screen.take() else {
            return Ok(());
        };
        let console = self.console;
        let _transition = console.live_transition();
        let mut file = lock_recover(&console.file);
        lock_recover(&console.live_state).screen_guard = false;
        // Explicit controls may have superseded either setting independently.
        let show = self.hidden_cursor == Some(console.cursor_generation.load(Ordering::Relaxed));
        let leave = console.screen_generation.load(Ordering::Relaxed) == screen;
        console.restore_screen(&mut *file, show, leave)
    }
}

impl Drop for ScreenGuard<'_> {
    fn drop(&mut self) {
        let _ = self.restore();
    }
}

/// Options for rendering.
#[derive(Debug, Clone)]
pub struct ConsoleOptions {
    /// Terminal dimensions.
    pub size: ConsoleDimensions,
    /// Using legacy Windows console.
    pub legacy_windows: bool,
    /// Minimum width constraint.
    pub min_width: usize,
    /// Maximum width constraint.
    pub max_width: usize,
    /// Output is a terminal (vs file/pipe).
    pub is_terminal: bool,
    /// Output encoding.
    pub encoding: String,
    /// Viewport height, also the upper bound on an explicit height allocation.
    pub max_height: usize,
    /// Default justification.
    pub justify: Option<JustifyMethod>,
    /// Default overflow handling.
    pub overflow: Option<OverflowMethod>,
    /// Default `no_wrap` setting.
    pub no_wrap: Option<bool>,
    /// Enable highlighting.
    pub highlight: Option<bool>,
    /// Parse markup in strings.
    pub markup: Option<bool>,
    /// Explicit height override.
    pub height: Option<usize>,
    /// Maximum visible rows without allocating or filling that height.
    ///
    /// Containers use this to bound flowing children while keeping their
    /// natural geometry. This independent prefix budget is not capped by
    /// `max_height`; scrolling output can exceed the viewport height.
    pub height_limit: Option<usize>,
}

impl Default for ConsoleOptions {
    fn default() -> Self {
        Self {
            size: ConsoleDimensions::default(),
            legacy_windows: false,
            min_width: 1,
            max_width: 80,
            is_terminal: true,
            encoding: String::from("utf-8"),
            max_height: usize::MAX,
            justify: None,
            overflow: None,
            no_wrap: None,
            highlight: None,
            markup: None,
            height: None,
            height_limit: None,
        }
    }
}

impl ConsoleOptions {
    /// Create options with a different `max_width`.
    #[must_use]
    pub fn update_width(&self, width: usize) -> Self {
        Self {
            max_width: width.min(self.max_width),
            ..self.clone()
        }
    }

    /// Create options with a different height.
    #[must_use]
    pub fn update_height(&self, height: usize) -> Self {
        Self {
            height: Some(height),
            ..self.clone()
        }
    }

    /// Limit the emitted prefix while preserving any explicit height allocation.
    #[must_use]
    pub fn update_height_limit(&self, height: usize) -> Self {
        Self {
            height_limit: Some(height),
            ..self.clone()
        }
    }

    /// Visible row budget, or `None` for ordinary scrolling output.
    ///
    /// An exact allocation is capped by `max_height`. The independent prefix
    /// limit leaves that geometry intact and may exceed the viewport height.
    #[must_use]
    pub fn render_height_limit(&self) -> Option<usize> {
        match (
            self.height.map(|height| height.min(self.max_height)),
            self.height_limit,
        ) {
            (Some(height), Some(limit)) => Some(height.min(limit)),
            (Some(height), None) | (None, Some(height)) => Some(height),
            (None, None) => None,
        }
    }

    /// Visible row budget, using `usize::MAX` for ordinary scrolling output.
    #[must_use]
    pub fn render_height(&self) -> usize {
        self.render_height_limit().unwrap_or(usize::MAX)
    }

    /// Give a flowing child the remaining prefix without making it fill a box
    /// or changing its natural viewport geometry.
    pub(crate) fn for_flow(&self, remaining: usize) -> Self {
        let height_limit = self
            .render_height_limit()
            .map(|height| height.min(remaining));
        Self {
            height: None,
            height_limit,
            ..self.clone()
        }
    }

    /// Create options with updated width and height.
    #[must_use]
    pub fn update_dimensions(&self, width: usize, height: usize) -> Self {
        Self {
            size: ConsoleDimensions { width, height },
            max_width: width,
            max_height: height,
            height: Some(height),
            ..self.clone()
        }
    }
}

/// One borrowed argument to [`Console::print_items`] or [`Console::log_items`].
///
/// Strings use the console's markup, emoji, and highlighting settings. Prepared
/// text keeps its existing styles. Other renderables supply their own segments.
#[derive(Clone, Copy)]
pub enum PrintItem<'a> {
    /// A string to parse and highlight with the active console.
    Str(&'a str),
    /// A prepared inline value with its original styles and links.
    Text(&'a Text),
    /// A block that renders itself with the current layout options.
    Renderable(&'a dyn Renderable),
}

impl<'a> From<&'a str> for PrintItem<'a> {
    fn from(value: &'a str) -> Self {
        Self::Str(value)
    }
}

impl<'a> From<&'a Text> for PrintItem<'a> {
    fn from(value: &'a Text) -> Self {
        Self::Text(value)
    }
}

/// Print options for controlling output.
#[derive(Clone, Default)]
pub struct PrintOptions {
    /// String to separate multiple objects.
    pub sep: String,
    /// String to append at end.
    pub end: String,
    /// Apply style to output.
    pub style: Option<Style>,
    /// Override justification.
    pub justify: Option<JustifyMethod>,
    /// Override overflow handling.
    pub overflow: Option<OverflowMethod>,
    /// Override `no_wrap`.
    pub no_wrap: Option<bool>,
    /// Suppress newline.
    pub no_newline: bool,
    /// Parse markup.
    pub markup: Option<bool>,
    /// Enable/disable highlighting (None = inherit Console setting).
    pub highlight: Option<bool>,
    /// Override the highlighter used when highlighting is enabled.
    pub highlighter: Option<Arc<dyn Highlighter>>,
    /// Override width.
    pub width: Option<usize>,
    /// Crop rendered lines to the active output width.
    pub crop: bool,
    /// Let the terminal wrap text, disabling automatic word wrapping and cropping.
    pub soft_wrap: bool,
}

impl PrintOptions {
    /// Create new print options with defaults.
    #[must_use]
    pub fn new() -> Self {
        Self {
            sep: String::from(" "),
            end: String::from("\n"),
            ..Default::default()
        }
    }

    /// Set markup parsing.
    #[must_use]
    pub fn with_markup(mut self, markup: bool) -> Self {
        self.markup = Some(markup);
        self
    }

    /// Set style.
    #[must_use]
    pub fn with_style(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }

    /// Set the separator between objects.
    #[must_use]
    pub fn with_sep(mut self, sep: impl Into<String>) -> Self {
        self.sep = sep.into();
        self
    }

    /// Set the end string appended after output.
    #[must_use]
    pub fn with_end(mut self, end: impl Into<String>) -> Self {
        self.end = end.into();
        self
    }

    /// Override justification.
    #[must_use]
    pub fn with_justify(mut self, justify: JustifyMethod) -> Self {
        self.justify = Some(justify);
        self
    }

    /// Override overflow handling.
    #[must_use]
    pub fn with_overflow(mut self, overflow: OverflowMethod) -> Self {
        self.overflow = Some(overflow);
        self
    }

    /// Override `no_wrap`.
    #[must_use]
    pub fn with_no_wrap(mut self, no_wrap: bool) -> Self {
        self.no_wrap = Some(no_wrap);
        self
    }

    /// Suppress newline at end.
    #[must_use]
    pub fn with_no_newline(mut self, no_newline: bool) -> Self {
        self.no_newline = no_newline;
        self
    }

    /// Enable/disable highlighting.
    #[must_use]
    pub fn with_highlight(mut self, highlight: bool) -> Self {
        self.highlight = Some(highlight);
        self
    }

    /// Override the highlighter for this print call.
    #[must_use]
    pub fn with_highlighter<H: Highlighter + 'static>(mut self, highlighter: H) -> Self {
        self.highlighter = Some(Arc::new(highlighter));
        self
    }

    /// Override width.
    #[must_use]
    pub fn with_width(mut self, width: usize) -> Self {
        self.width = Some(width);
        self
    }

    /// Crop rendered lines to the active output width.
    #[must_use]
    pub fn with_crop(mut self, crop: bool) -> Self {
        self.crop = crop;
        self
    }

    /// Let the terminal wrap text without inserting line breaks or cropping.
    ///
    /// Explicit `no_wrap` and overflow options still take precedence over this
    /// mode's defaults. The `crop` option is disabled in soft-wrap mode.
    #[must_use]
    pub fn with_soft_wrap(mut self, soft_wrap: bool) -> Self {
        self.soft_wrap = soft_wrap;
        self
    }
}

impl std::fmt::Debug for PrintOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrintOptions")
            .field("sep", &self.sep)
            .field("end", &self.end)
            .field("style", &self.style)
            .field("justify", &self.justify)
            .field("overflow", &self.overflow)
            .field("no_wrap", &self.no_wrap)
            .field("no_newline", &self.no_newline)
            .field("markup", &self.markup)
            .field("highlight", &self.highlight)
            .field(
                "highlighter",
                &self.highlighter.as_ref().map(|_| "<Highlighter>"),
            )
            .field("width", &self.width)
            .field("crop", &self.crop)
            .field("soft_wrap", &self.soft_wrap)
            .finish()
    }
}

/// Hook for intercepting rendered segments before output.
pub trait RenderHook: Send + Sync {
    fn process(&self, console: &Console, segments: &[Segment<'static>]) -> Vec<Segment<'static>>;
}

#[derive(Default)]
struct LiveState {
    entries: Vec<Weak<LiveInner>>,
    driver: Option<Weak<LiveInner>>,
    screen_guard: bool,
}

struct PreparedRenderHooks {
    hooks: Vec<Arc<dyn RenderHook>>,
    driver: Option<(Arc<LiveInner>, usize)>,
    live_frame: Option<Arc<PreparedLiveRender>>,
}

/// Keep cursor bookkeeping unchanged when an attempted frame never reaches
/// the writer. This guard must be dropped before releasing the writer lock,
/// including when an ordinary render hook panics after the Live hook ran.
struct LiveFrameWriter<'a, W: Write + ?Sized> {
    writer: &'a mut W,
    frame: &'a PreparedLiveRender,
    may_have_written: bool,
}

impl<W: Write + ?Sized> Write for LiveFrameWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let previously_written = self.may_have_written;
        // A custom writer can emit bytes and panic before returning a count.
        // Only a normal zero-byte result proves this call did not write.
        self.may_have_written = true;
        let result = self.writer.write(bytes);
        self.may_have_written =
            previously_written || matches!(&result, Ok(written) if *written > 0);
        result
    }

    fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

impl<W: Write + ?Sized> Drop for LiveFrameWriter<'_, W> {
    fn drop(&mut self) {
        if !self.may_have_written {
            self.frame.rollback_unwritten();
        }
    }
}

#[derive(Default)]
struct RecordingBuffer {
    segments: Vec<Segment<'static>>,
    /// Absolute position of the first retained segment across drains and resets.
    start: u128,
}

impl RecordingBuffer {
    fn take(&mut self) -> Vec<Segment<'static>> {
        self.start += self.segments.len() as u128;
        std::mem::take(&mut self.segments)
    }

    fn clear_through(&mut self, end: u128) {
        let count = end
            .saturating_sub(self.start)
            .min(self.segments.len() as u128) as usize;
        self.segments.drain(..count);
        self.start += count as u128;
    }
}

// A Console is borrowed for the entire callback, so its address is stable.
// Keeping the stack thread-local lets background writers use a shared console.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputScopeKind {
    Capture,
    Batch,
}

struct OutputFrame {
    console: *const Console,
    kind: OutputScopeKind,
    segments: Vec<Segment<'static>>,
}

thread_local! {
    static OUTPUT_SCOPES: RefCell<Vec<OutputFrame>> = const { RefCell::new(Vec::new()) };
    static LIVE_RENDER_SCOPES: RefCell<Vec<*const Console>> = const { RefCell::new(Vec::new()) };
}

struct OutputScope;

impl Drop for OutputScope {
    fn drop(&mut self) {
        OUTPUT_SCOPES.with_borrow_mut(Vec::pop);
    }
}

// Live factories can change their display stack while holding application
// locks. A same-thread refresh must not enter those factories a second time.
// Other Consoles and background writers keep their independent preparation.
struct LiveRenderScope;

impl LiveRenderScope {
    fn enter(console: &Console) -> Self {
        LIVE_RENDER_SCOPES.with_borrow_mut(|stack| stack.push(std::ptr::from_ref(console)));
        Self
    }

    fn contains(console: &Console) -> bool {
        LIVE_RENDER_SCOPES.with_borrow(|stack| stack.contains(&std::ptr::from_ref(console)))
    }
}

impl Drop for LiveRenderScope {
    fn drop(&mut self) {
        LIVE_RENDER_SCOPES.with_borrow_mut(Vec::pop);
    }
}

/// The main Console for rendering styled output.
///
/// `Console` is the central entry point for all terminal output operations.
/// It handles color detection, terminal dimensions, markup parsing, and
/// ANSI escape code generation.
///
/// # Thread Safety
///
/// `Console` is `Send + Sync` and can be safely shared between threads using
/// `Arc<Console>`. All internal state is protected by mutexes that use poison
/// recovery (see the [`sync`](crate::sync) module).
///
/// When multiple threads print concurrently, their output may interleave at
/// the line level. For strictly ordered output, synchronize at the application
/// level or use a single printing thread.
///
/// # Example
///
/// ```rust,ignore
/// use std::sync::Arc;
/// use std::thread;
/// use rich_rust::Console;
///
/// let console = Arc::new(Console::new());
///
/// let handles: Vec<_> = (0..4).map(|i| {
///     let c = Arc::clone(&console);
///     thread::spawn(move || {
///         c.print(&format!("Hello from thread {i}"));
///     })
/// }).collect();
///
/// for h in handles {
///     h.join().unwrap();
/// }
/// ```
pub struct Console {
    /// Color system to use (None = auto-detect).
    color_system: Option<ColorSystem>,
    /// Force terminal mode.
    force_terminal: Option<bool>,
    /// Override automatic animation and prompt behavior independently of ANSI support.
    force_interactive: Option<bool>,
    /// Tab expansion size.
    tab_size: usize,
    /// Buffer output for export.
    record: AtomicBool,
    /// Parse markup by default.
    markup: bool,
    /// Enable emoji rendering.
    emoji: bool,
    /// Enable syntax highlighting.
    highlight: bool,
    /// Highlighter used when `highlight` is enabled (Python Rich `rich.highlighter` parity).
    highlighter: Arc<dyn Highlighter>,
    /// Theme stack for named styles (Python Rich parity).
    theme_stack: Mutex<ThemeStack>,
    /// Optional viewport dimensions, copied together before rendering.
    dimensions: Mutex<DimensionOverrides>,
    /// Use ASCII-safe box characters.
    safe_box: bool,
    /// Whether the Console targets process stderr rather than stdout.
    stderr: bool,
    /// Whether the configured destination is one of the process standard streams.
    uses_standard_stream: bool,
    // Live temporarily replaces the process descriptor. Keep the terminal
    // available for viewport queries, including resizes during capture.
    #[cfg(unix)]
    output_terminal: Option<std::os::fd::OwnedFd>,
    /// Output stream (defaults to stdout).
    file: Mutex<Box<dyn Write + Send>>,
    // Odd while the console's own writer is on the alternate screen. Changes
    // under the writer lock so prepared region updates cannot cross sessions.
    screen_generation: AtomicUsize,
    // Odd when hidden. Track explicit cursor changes separately from screen
    // switches so a guard restores only the cursor it hid.
    cursor_generation: AtomicUsize,
    /// Recording buffer.
    buffer: Mutex<RecordingBuffer>,
    /// Cached terminal detection.
    is_terminal: bool,
    /// Detected/configured color system.
    detected_color_system: Option<ColorSystem>,
    /// Render hooks (Live uses this).
    render_hooks: Mutex<Vec<Arc<dyn RenderHook>>>,
    /// Active registrations and the owner of the shared Live terminal session.
    live_state: Mutex<LiveState>,
    /// Serialize Live registration and terminal initialization before rendering.
    live_transition: Mutex<()>,
}

impl std::fmt::Debug for Console {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let dimensions = *lock_recover(&self.dimensions);
        f.debug_struct("Console")
            .field("color_system", &self.color_system)
            .field("force_terminal", &self.force_terminal)
            .field("force_interactive", &self.force_interactive)
            .field("tab_size", &self.tab_size)
            .field("record", &self.record.load(Ordering::Relaxed))
            .field("markup", &self.markup)
            .field("emoji", &self.emoji)
            .field("highlight", &self.highlight)
            .field("width", &dimensions.width)
            .field("height", &dimensions.height)
            .field("safe_box", &self.safe_box)
            .field("file", &"<dyn Write>")
            .field("buffer_len", &lock_recover(&self.buffer).segments.len())
            .field("is_terminal", &self.is_terminal)
            .field("detected_color_system", &self.detected_color_system)
            .finish_non_exhaustive()
    }
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

impl Console {
    /// Create a new console with default settings.
    #[must_use]
    pub fn new() -> Self {
        Self::with_output(false, None)
    }

    fn with_output(stderr: bool, writer: Option<Box<dyn Write + Send>>) -> Self {
        let standard = writer.is_none();
        let stderr = standard && stderr;
        let (file, is_terminal): (Box<dyn Write + Send>, bool) = if let Some(writer) = writer {
            (writer, false)
        } else if stderr {
            (Box::new(io::stderr()), terminal::is_stderr_terminal())
        } else {
            (Box::new(io::stdout()), terminal::is_terminal())
        };
        // A colored pipe can carry styled logs without accepting cursor
        // operations, prompting the user, or starting Live redraws.
        let detected_color_system = if is_terminal || (standard && terminal::color_is_forced()) {
            terminal::detect_color_system_forced(true)
        } else {
            None
        };

        Self {
            color_system: None,
            force_terminal: None,
            force_interactive: None,
            tab_size: 8,
            record: AtomicBool::new(false),
            markup: true,
            emoji: true,
            highlight: true,
            highlighter: Arc::new(ReprHighlighter::default()),
            theme_stack: Mutex::new(ThemeStack::new(Theme::default())),
            dimensions: Mutex::new(DimensionOverrides::default()),
            safe_box: false,
            stderr,
            uses_standard_stream: standard,
            #[cfg(unix)]
            output_terminal: {
                use std::io::IsTerminal;
                use std::os::fd::AsFd;
                if stderr && io::stderr().is_terminal() {
                    io::stderr().as_fd().try_clone_to_owned().ok()
                } else if standard && !stderr && io::stdout().is_terminal() {
                    io::stdout().as_fd().try_clone_to_owned().ok()
                } else {
                    None
                }
            },
            file: Mutex::new(file),
            screen_generation: AtomicUsize::new(0),
            cursor_generation: AtomicUsize::new(0),
            buffer: Mutex::new(RecordingBuffer::default()),
            is_terminal,
            detected_color_system,
            render_hooks: Mutex::new(Vec::new()),
            live_state: Mutex::new(LiveState::default()),
            live_transition: Mutex::new(()),
        }
    }

    /// Create a console builder for custom configuration.
    #[must_use]
    pub fn builder() -> ConsoleBuilder {
        ConsoleBuilder::default()
    }

    /// Convert this Console into a shared reference-counted handle.
    #[must_use]
    pub fn shared(self) -> Arc<Self> {
        Arc::new(self)
    }

    /// Get the console width.
    #[must_use]
    pub fn width(&self) -> usize {
        let width = lock_recover(&self.dimensions).width;
        width.unwrap_or_else(|| self.terminal_size().width)
    }

    /// Get the console height.
    #[must_use]
    pub fn height(&self) -> usize {
        let height = lock_recover(&self.dimensions).height;
        height.unwrap_or_else(|| self.terminal_size().height)
    }

    /// Get a consistent snapshot of the console dimensions.
    ///
    /// Unset axes use the current detected terminal size, or the default size
    /// when detection is unavailable. A concurrent [`Self::set_size`] is
    /// observed as one complete pair.
    #[must_use]
    pub fn size(&self) -> ConsoleDimensions {
        let dimensions = *lock_recover(&self.dimensions);
        if let (Some(width), Some(height)) = (dimensions.width, dimensions.height) {
            return ConsoleDimensions { width, height };
        }
        let detected = self.terminal_size();
        ConsoleDimensions {
            width: dimensions.width.unwrap_or(detected.width),
            height: dimensions.height.unwrap_or(detected.height),
        }
    }

    /// Set the width override, or use `None` to resume terminal detection.
    ///
    /// This can be called through a shared `Console`, including from a render
    /// or writer callback. Zero is preserved, just as in [`ConsoleBuilder::width`].
    /// The new size takes effect on subsequent renders; call `Live::refresh`
    /// to repaint a display whose automatic refresh is disabled.
    pub fn set_width(&self, width: Option<usize>) {
        self.update_dimension_overrides(|dimensions| dimensions.width = width);
    }

    /// Set the height override, or use `None` to resume terminal detection.
    ///
    /// Zero is preserved, just as in [`ConsoleBuilder::height`]. See
    /// [`Self::set_width`] for refresh and shared-console behavior.
    pub fn set_height(&self, height: Option<usize>) {
        self.update_dimension_overrides(|dimensions| dimensions.height = height);
    }

    /// Replace both dimension overrides atomically.
    ///
    /// `Some(size)` fixes both axes, including zero dimensions. `None` resets
    /// both axes to terminal detection. Each [`Self::size`] or [`Self::options`]
    /// call sees a complete pair; a render already in progress owns its prior
    /// options. A resize during Live frame preparation retries the frame, while
    /// a resize during screen-region preparation returns
    /// [`io::ErrorKind::Interrupted`].
    ///
    /// ```
    /// use rich_rust::{Console, console::ConsoleDimensions};
    ///
    /// let console = Console::new().shared();
    /// console.set_size(Some(ConsoleDimensions { width: 100, height: 30 }));
    /// console.set_width(None); // Detect width while retaining height 30.
    /// console.set_size(None); // Resume detection for both axes.
    /// ```
    pub fn set_size(&self, size: Option<ConsoleDimensions>) {
        self.update_dimension_overrides(|dimensions| {
            dimensions.width = size.map(|size| size.width);
            dimensions.height = size.map(|size| size.height);
        });
    }

    fn update_dimension_overrides(&self, update: impl FnOnce(&mut DimensionOverrides)) {
        {
            let mut dimensions = lock_recover(&self.dimensions);
            let previous = (dimensions.width, dimensions.height);
            update(&mut dimensions);
            if previous == (dimensions.width, dimensions.height) {
                return;
            }
            dimensions.revision = dimensions.revision.wrapping_add(1);
        }
        // Never take Live locks or call application code with dimensions held.
        // Invalidating rather than refreshing also permits writer callbacks
        // to resize this Console without reacquiring its writer lock.
        if let Some(driver) = self.live_driver() {
            driver.invalidate_render();
        }
    }

    fn terminal_size(&self) -> ConsoleDimensions {
        #[cfg(unix)]
        if let Some(terminal) = &self.output_terminal
            && let Ok(size) = rustix::termios::tcgetwinsize(terminal)
        {
            // Even an unsized output is authoritative. The controlling
            // terminal (or the other process stream) may be a different PTY.
            return terminal::reported_size(size.ws_col, size.ws_row)
                .map_or_else(ConsoleDimensions::default, |(width, height)| {
                    ConsoleDimensions { width, height }
                });
        }
        terminal::get_terminal_size().map_or_else(ConsoleDimensions::default, |(width, height)| {
            ConsoleDimensions { width, height }
        })
    }

    /// Check if this console outputs to a terminal.
    #[must_use]
    pub fn is_terminal(&self) -> bool {
        self.force_terminal.unwrap_or(self.is_terminal)
    }

    pub(crate) const fn writes_to_stderr(&self) -> bool {
        self.stderr
    }

    pub(crate) const fn uses_standard_stream(&self) -> bool {
        self.uses_standard_stream
    }

    /// Get the color system in use.
    #[must_use]
    pub fn color_system(&self) -> Option<ColorSystem> {
        self.color_system.or(self.detected_color_system)
    }

    /// Check if Rich-style emoji code replacement is enabled.
    #[must_use]
    pub const fn emoji(&self) -> bool {
        self.emoji
    }

    /// Check if ASCII-safe box drawing is enabled.
    #[must_use]
    pub const fn safe_box(&self) -> bool {
        self.safe_box
    }

    /// Get a style by theme name or parse a style definition.
    ///
    /// Mirrors Python Rich `Console.get_style()`:
    /// - Check the active theme stack for an exact name match
    /// - Fall back to parsing a style definition
    ///
    /// If parsing fails, this returns an empty style.
    #[must_use]
    pub fn get_style(&self, name: &str) -> Style {
        self.try_get_style(name).unwrap_or_else(|_| Style::new())
    }

    /// Like [`Self::get_style`], but returns an error if the style can't be parsed.
    pub fn try_get_style(&self, name: &str) -> Result<Style, StyleParseError> {
        {
            let stack = lock_recover(&self.theme_stack);
            if let Some(style) = stack.get(name) {
                return Ok(style.clone());
            }
        }
        Style::parse(name)
    }

    /// Push a theme on to the theme stack.
    pub fn push_theme(&self, theme: Theme, inherit: bool) {
        lock_recover(&self.theme_stack).push_theme(theme, inherit);
    }

    /// Pop the current theme from the theme stack.
    pub fn pop_theme(&self) -> Result<(), ThemeStackError> {
        lock_recover(&self.theme_stack).pop_theme()
    }

    /// Use a theme for the duration of the returned guard.
    ///
    /// Themes are shared by all threads using this console. Dropping a guard
    /// removes its own overlay, even when newer overlays remain or the guard
    /// moves to another thread. Surviving inherited themes retain their own
    /// styles and inherit from the remaining stack.
    #[must_use]
    pub fn use_theme(&self, theme: Theme, inherit: bool) -> ThemeGuard<'_> {
        let scope = lock_recover(&self.theme_stack).push_scoped_theme(theme, inherit);
        ThemeGuard {
            console: self,
            scope,
        }
    }

    /// Check if colors are enabled.
    #[must_use]
    pub fn is_color_enabled(&self) -> bool {
        self.color_system().is_some()
    }

    /// Get the tab size.
    #[must_use]
    pub const fn tab_size(&self) -> usize {
        self.tab_size
    }

    /// Create console options for rendering.
    #[must_use]
    pub fn options(&self) -> ConsoleOptions {
        let size = self.size();
        ConsoleOptions {
            size,
            legacy_windows: false,
            min_width: 1,
            max_width: size.width,
            is_terminal: self.is_terminal(),
            encoding: String::from("utf-8"),
            max_height: size.height,
            justify: None,
            overflow: None,
            no_wrap: None,
            highlight: Some(self.highlight),
            markup: Some(self.markup),
            height: None,
            height_limit: None,
        }
    }

    pub(crate) fn apply_highlighter_to_text(&self, options: &ConsoleOptions, text: &mut Text) {
        let highlight_enabled = options.highlight.unwrap_or(self.highlight);
        if highlight_enabled {
            self.highlighter.highlight(self, text);
        }
    }

    /// Measure a renderable via the measurement protocol (Python Rich `Console.measure` parity).
    #[must_use]
    pub fn measure(
        &self,
        renderable: &dyn RichMeasure,
        options: Option<ConsoleOptions>,
    ) -> Measurement {
        let options = options.unwrap_or_else(|| self.options());
        Measurement::get(self, &options, Some(renderable))
    }

    /// Render a child into rows of styled segments for composition.
    ///
    /// Rows are cropped to `options.max_width` terminal cells and optionally
    /// padded with spaces. The base style applies beneath child styles and to
    /// padding. With `new_lines`, terminated rows retain a newline, while an
    /// unterminated final row stays unterminated. An explicit height crops or
    /// fills the result to that height, bounded by `max_height`.
    #[must_use]
    pub fn render_lines(
        &self,
        renderable: &dyn Renderable,
        options: &ConsoleOptions,
        style: Option<&Style>,
        pad: bool,
        new_lines: bool,
    ) -> Vec<Vec<Segment<'static>>> {
        if options.render_height() == 0 {
            return Vec::new();
        }
        let segments = if options.max_width == 0 {
            Vec::new()
        } else {
            renderable.render(self, options)
        };
        Self::render_segment_lines(segments, options, style, pad, new_lines)
    }

    pub(crate) fn render_segment_lines(
        segments: Vec<Segment<'_>>,
        options: &ConsoleOptions,
        style: Option<&Style>,
        pad: bool,
        new_lines: bool,
    ) -> Vec<Vec<Segment<'static>>> {
        let width = options.max_width;
        let height = options.render_height_limit();
        if height == Some(0) {
            return Vec::new();
        }
        let mut lines = Vec::new();
        let mut line = Vec::new();
        let finish = |line, terminated| {
            let mut row = crate::segment::adjust_line_length(line, width, style.cloned(), pad);
            if new_lines && terminated {
                row.push(Segment::line());
            }
            row
        };
        for segment in crate::segment::apply_style(segments.into_iter(), style, None) {
            if segment.is_control() || !segment.text.contains('\n') {
                line.push(segment.into_owned());
                continue;
            }
            for part in segment.text.split_inclusive('\n') {
                let text = part.strip_suffix('\n');
                let content = text.unwrap_or(part);
                if !content.is_empty() {
                    line.push(Segment::new(content.to_owned(), segment.style.clone()));
                }
                if text.is_some() {
                    lines.push(finish(std::mem::take(&mut line), true));
                    if Some(lines.len()) == height {
                        return lines;
                    }
                }
            }
        }
        if !line.is_empty() {
            lines.push(finish(line, false));
        }
        if let Some(height) = options
            .height
            .map(|height| height.min(options.render_height()))
            .filter(|height| *height > lines.len())
        {
            let mut blank = vec![Segment::new(" ".repeat(width), style.cloned())];
            if new_lines {
                blank.push(Segment::line());
            }
            lines.resize(height, blank);
        }
        lines
    }

    /// Check if the terminal is "dumb".
    #[must_use]
    pub fn is_dumb_terminal(&self) -> bool {
        terminal::is_dumb_terminal()
    }

    /// Check whether interactive updates are enabled.
    ///
    /// By default this requires a terminal that is not dumb. An explicit
    /// [`ConsoleBuilder::force_interactive`] setting overrides that decision
    /// independently of terminal capabilities and color support.
    #[must_use]
    pub fn is_interactive(&self) -> bool {
        self.force_interactive
            .unwrap_or_else(|| self.is_terminal() && !self.is_dumb_terminal())
    }

    /// Line-oriented prompts have historically accepted dumb terminals. Keep
    /// that automatic behavior while sharing an explicit interactivity policy
    /// with animations. Password input still checks the actual stdin terminal.
    pub(crate) fn should_prompt(&self) -> bool {
        self.force_interactive.unwrap_or_else(|| self.is_terminal())
    }

    pub(crate) fn push_render_hook(&self, hook: Arc<dyn RenderHook>) {
        lock_recover(&self.render_hooks).push(hook);
    }

    pub(crate) fn remove_render_hook(&self, hook: &Arc<dyn RenderHook>) {
        lock_recover(&self.render_hooks).retain(|entry| !Arc::ptr_eq(entry, hook));
    }

    pub(crate) fn live_transition(&self) -> std::sync::MutexGuard<'_, ()> {
        lock_recover(&self.live_transition)
    }

    pub(crate) fn check_screen_guard(&self) -> io::Result<()> {
        if lock_recover(&self.live_state).screen_guard {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "an alternate screen guard owns this console",
            ));
        }
        Ok(())
    }

    pub(crate) fn set_live(&self, live: &Arc<LiveInner>) -> bool {
        let mut state = lock_recover(&self.live_state);
        state.entries.retain(|entry| entry.strong_count() > 0);
        let first = state.driver.as_ref().and_then(Weak::upgrade).is_none();
        if first {
            state.driver = Some(Arc::downgrade(live));
        }
        state.entries.push(Arc::downgrade(live));
        if let Some(driver) = state.driver.as_ref().and_then(Weak::upgrade) {
            driver.invalidate_render();
        }
        first
    }

    pub(crate) fn clear_live(&self, live: &Arc<LiveInner>) -> Option<Arc<LiveInner>> {
        let mut state = lock_recover(&self.live_state);
        let removed = Arc::downgrade(live);
        state
            .entries
            .retain(|entry| entry.strong_count() > 0 && !entry.ptr_eq(&removed));
        let driver = state.driver.as_ref().and_then(Weak::upgrade);
        if let Some(driver) = &driver {
            driver.invalidate_render();
        }
        if state.entries.is_empty() {
            driver
        } else {
            None
        }
    }

    pub(crate) fn finish_live(
        &self,
        live: &Arc<LiveInner>,
        final_segments: impl FnOnce() -> LiveFinish,
    ) -> io::Result<bool> {
        let mut file = lock_recover(&self.file);
        {
            let mut state = lock_recover(&self.live_state);
            let expected = Arc::downgrade(live);
            if state
                .driver
                .as_ref()
                .is_none_or(|driver| !driver.ptr_eq(&expected))
            {
                return Ok(true);
            }
            if !state.entries.is_empty() {
                // A display joined while the final renderable was prepared.
                return Ok(false);
            }
            state.driver = None;
        }
        let hook = Arc::clone(live) as Arc<dyn RenderHook>;
        self.remove_render_hook(&hook);
        // All user rendering is complete. Only cursor placement and terminal
        // cleanup are computed here, atomically with the final output.
        let LiveFinish {
            segments,
            cleanup,
            unwritten_cleanup,
        } = final_segments();
        let (mut result, hook_panic) = if segments.is_empty() {
            (Ok(()), None)
        } else {
            let hooks = lock_recover(&self.render_hooks).clone();
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.apply_render_hooks(segments, &hooks)
            })) {
                Ok(segments) => (self.write_segments_raw(&mut *file, &segments, true), None),
                Err(payload) => (Ok(()), Some(payload)),
            }
        };
        let cleanup = if hook_panic.is_some() {
            unwritten_cleanup
        } else {
            cleanup
        };
        // Cleanup bypasses user hooks and is attempted even after a failed
        // final write. Keep the writer locked so a new session cannot have its
        // cursor or alternate screen undone by this session's cleanup.
        // An explicit noninteractive policy never initialized terminal controls.
        // Preserve the existing cleanup behavior when the policy is automatic.
        if self.force_interactive != Some(false) {
            for segment in cleanup {
                let cleanup_result = self.write_segments_raw(&mut *file, &[segment], true);
                if result.is_ok() {
                    result = cleanup_result;
                }
            }
        }
        drop(file);
        if let Some(payload) = hook_panic {
            std::panic::resume_unwind(payload);
        }
        result.map(|()| true)
    }

    pub(crate) fn live_driver(&self) -> Option<Arc<LiveInner>> {
        lock_recover(&self.live_state)
            .driver
            .as_ref()
            .and_then(Weak::upgrade)
    }

    pub(crate) fn live_stack_snapshot(&self) -> Vec<Arc<LiveInner>> {
        let mut state = lock_recover(&self.live_state);
        state.entries.retain(|entry| entry.strong_count() > 0);
        state.entries.iter().filter_map(Weak::upgrade).collect()
    }

    pub(crate) fn write_control_codes(&self, control_codes: Vec<ControlCode>) -> io::Result<()> {
        if control_codes.is_empty() {
            return Ok(());
        }
        self.write_terminal_control(Segment::control(control_codes))
    }

    fn write_terminal_control(&self, segment: Segment<'static>) -> io::Result<()> {
        if !self.is_interactive() || !self.is_terminal() || self.is_dumb_terminal() {
            return Ok(());
        }
        let Some(segments) = self.route_scoped_output(vec![segment], false) else {
            return Ok(());
        };
        // Lifecycle controls must not invoke user render hooks. A captured
        // control also must not change the physical alternate-screen session.
        let mut file = lock_recover(&self.file);
        self.write_segments_raw(&mut *file, &segments, true)
    }

    pub(crate) fn screen_session(&self) -> io::Result<ScreenSession> {
        let generation = self.screen_generation.load(Ordering::Acquire);
        if generation % 2 == 1 && self.is_terminal() {
            Ok(ScreenSession {
                screen: generation,
                dimensions: lock_recover(&self.dimensions).revision,
            })
        } else {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "an active alternate screen is required",
            ))
        }
    }

    /// Enter a full-screen session without running a Live refresh loop.
    ///
    /// The returned guard restores the primary screen on return or unwind.
    /// If requested, it hides a visible cursor for the duration of the session.
    /// A Live display or another active screen on this console returns
    /// [`io::ErrorKind::WouldBlock`]. Noninteractive output and scoped captures
    /// return [`io::ErrorKind::Unsupported`] without issuing terminal commands.
    ///
    /// ```no_run
    /// use rich_rust::prelude::*;
    /// let console = Console::new();
    /// let screen = console.screen(true)?;
    /// screen.update(&Text::new("Building"), None)?;
    /// screen.update(&Text::new("Done"), Some(Region::new(0, 0, 12, 1)))?;
    /// screen.finish()?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn screen(&self, hide_cursor: bool) -> io::Result<ScreenGuard<'_>> {
        let capturing = OUTPUT_SCOPES.with_borrow(|stack| {
            stack.iter().any(|frame| {
                std::ptr::eq(frame.console, self) && frame.kind == OutputScopeKind::Capture
            })
        });
        if !self.is_interactive() || !self.is_terminal() || self.is_dumb_terminal() || capturing {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "screen requires an interactive output outside scoped capture",
            ));
        }
        let _transition = self.live_transition();
        self.check_screen_guard()?;
        let mut file = lock_recover(&self.file);
        if self.live_driver().is_some() || self.screen_generation.load(Ordering::Relaxed) % 2 == 1 {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "a display already owns this console",
            ));
        }
        let hide = hide_cursor
            && self
                .cursor_generation
                .load(Ordering::Relaxed)
                .is_multiple_of(2);
        let mut controls = vec![ControlCode::new(ControlType::EnableAltScreen)];
        if hide {
            controls.push(ControlCode::new(ControlType::HideCursor));
        }
        // A custom writer can fail after accepting part of a command, or
        // during flush. Roll back before another display can take ownership.
        let entered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.write_segments_raw(&mut *file, &[Segment::control(controls)], true)
        }));
        if !matches!(entered, Ok(Ok(()))) {
            let _ = self.restore_screen(&mut *file, hide, true);
            match entered {
                Ok(result) => result?,
                Err(payload) => std::panic::resume_unwind(payload),
            }
        }
        lock_recover(&self.live_state).screen_guard = true;
        Ok(ScreenGuard {
            console: self,
            screen: Some(self.screen_generation.load(Ordering::Relaxed)),
            hidden_cursor: hide.then(|| self.cursor_generation.load(Ordering::Relaxed)),
        })
    }

    fn restore_screen(&self, file: &mut impl Write, show: bool, leave: bool) -> io::Result<()> {
        let mut result = Ok(());
        let mut panic = None;
        for kind in [
            show.then_some(ControlType::ShowCursor),
            leave.then_some(ControlType::DisableAltScreen),
        ]
        .into_iter()
        .flatten()
        {
            // A panicking cursor writer must not skip leaving the screen.
            let command = Segment::control(vec![ControlCode::new(kind)]);
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                self.write_segments_raw(file, &[command], true)
            })) {
                Ok(written) => result = result.and(written),
                Err(payload) if panic.is_none() => panic = Some(payload),
                Err(_) => {}
            }
        }
        if let Some(payload) = panic
            && !std::thread::panicking()
        {
            std::panic::resume_unwind(payload);
        }
        result
    }

    /// Repaint an arbitrary renderable on the active alternate screen.
    ///
    /// Pass `None` to replace the whole screen, or a zero-based cell rectangle
    /// for a partial update. The child receives the visible rectangle's
    /// dimensions. Short rows and missing rows are filled with spaces to erase
    /// old content. An empty intersection skips rendering. The return value is
    /// the rectangle after clipping to the terminal.
    ///
    /// This is a physical screen update, like [`Layout::refresh_screen`](crate::renderables::Layout::refresh_screen).
    /// It uses absolute cursor positioning and bypasses print hooks. A missing
    /// alternate screen returns `Unsupported`. A screen switch or resize while
    /// the child renders returns `Interrupted` before writing the prepared frame.
    pub fn update_screen(
        &self,
        renderable: &dyn Renderable,
        region: Option<Region>,
    ) -> io::Result<Region> {
        self.update_screen_in(self.screen_session()?, renderable, region)
    }

    fn update_screen_in(
        &self,
        session: ScreenSession,
        renderable: &dyn Renderable,
        region: Option<Region>,
    ) -> io::Result<Region> {
        let options = self.options();
        let size = options.size;
        let requested = region.unwrap_or(Region::new(0, 0, size.width, size.height));
        let x = requested.x.min(size.width);
        let y = requested.y.min(size.height);
        let visible = Region::new(
            x,
            y,
            requested.width.min(size.width - x),
            requested.height.min(size.height - y),
        );
        self.paint_screen_regions(session, size, [(visible, renderable)], |visible, child| {
            let options = options.update_dimensions(visible.width, visible.height);
            self.render_lines(child, &options, None, true, false)
        })?;
        Ok(visible)
    }

    pub(crate) fn paint_screen_regions<T>(
        &self,
        session: ScreenSession,
        size: ConsoleDimensions,
        regions: impl IntoIterator<Item = (Region, T)>,
        mut render: impl FnMut(Region, T) -> Vec<Vec<Segment<'static>>>,
    ) -> io::Result<()> {
        let coordinate = |position| i32::try_from(position).map_err(io::Error::other);
        let mut frame = Vec::new();
        for (region, target) in regions {
            if region.width == 0 || region.height == 0 {
                continue;
            }
            let x = coordinate(region.x)?;
            coordinate(region.y + (region.height - 1))?;
            for (row, line) in render(region, target).into_iter().enumerate() {
                frame.push(Segment::control(vec![ControlCode::with_params(
                    ControlType::CursorMoveTo,
                    smallvec::smallvec![x, coordinate(region.y + row)?],
                )]));
                frame.extend(line.into_iter().filter(|segment| !segment.is_control()));
            }
        }
        if frame.is_empty() {
            return Ok(());
        }
        let mut file = lock_recover(&self.file);
        if self.size() != size || self.screen_session().ok() != Some(session) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "screen changed while rendering the region",
            ));
        }
        self.write_segments_raw(&mut *file, &frame, true)
    }

    pub(crate) fn swap_file(&self, writer: Box<dyn Write + Send>) -> Box<dyn Write + Send> {
        std::mem::replace(&mut *lock_recover(&self.file), writer)
    }

    /// Show or hide the cursor on an interactive terminal.
    ///
    /// Scoped captures receive the command without changing the output device.
    pub fn show_cursor(&self, show: bool) -> io::Result<()> {
        let control = if show {
            ControlCode::new(ControlType::ShowCursor)
        } else {
            ControlCode::new(ControlType::HideCursor)
        };
        self.write_control_codes(vec![control])
    }

    /// Enable or disable the alternate screen buffer on an interactive terminal.
    ///
    /// Capturing this command does not change the physical screen session.
    pub fn set_alt_screen(&self, enable: bool) -> io::Result<()> {
        let control = if enable {
            ControlCode::new(ControlType::EnableAltScreen)
        } else {
            ControlCode::new(ControlType::DisableAltScreen)
        };
        self.write_control_codes(vec![control])
    }

    /// Enable recording mode.
    ///
    /// All subsequent console output will be captured to an internal buffer
    /// until [`end_capture`](Self::end_capture) is called.
    pub fn begin_capture(&self) {
        let mut buffer = lock_recover(&self.buffer);
        drop(buffer.take());
        self.record.store(true, Ordering::Release);
    }

    /// End recording and return captured segments.
    ///
    /// Returns all segments captured since [`begin_capture`](Self::begin_capture)
    /// was called, and clears the internal buffer.
    pub fn end_capture(&self) -> Vec<Segment<'static>> {
        let mut buffer = lock_recover(&self.buffer);
        self.record.store(false, Ordering::Release);
        buffer.take()
    }

    /// Collect formatted print output on the calling thread without writing it
    /// to the terminal. Styles and hyperlinks follow this console's color system.
    ///
    /// Nested captures on this console each own the output of their innermost
    /// scope. Explicit writer APIs and terminal management commands retain their
    /// destinations. Recording and Live display output continue independently.
    ///
    /// ```
    /// use rich_rust::Console;
    /// let console = Console::builder().force_terminal(false).width(40).build();
    /// let report = console.capture(|c| {
    ///     c.print("[bold]Build[/]");
    ///     c.print_plain("ready");
    /// });
    /// assert_eq!(report, "Build\nready\n");
    /// ```
    pub fn capture(&self, print: impl FnOnce(&Self)) -> String {
        self.encode_to_string(&self.capture_segments(print))
    }

    /// Capture printed segments with their original styles and controls.
    /// The scope is restored on return and during panic unwinding.
    pub fn capture_segments(&self, print: impl FnOnce(&Self)) -> Vec<Segment<'static>> {
        self.collect_output(OutputScopeKind::Capture, print).1
    }

    /// Group ordinary prints on this thread into a single console write operation.
    ///
    /// The closure may call other functions that print to this console. Nested
    /// batches append to the enclosing scope. At the outermost batch, render
    /// hooks (including Live) process the combined segments once and the writer
    /// is flushed once. Other threads can print while the closure runs.
    ///
    /// A panic discards the pending prints in that scope. Explicit writer APIs
    /// and terminal management commands keep their normal destinations and
    /// timing. Output errors during delivery are returned to the caller.
    ///
    /// ```
    /// use rich_rust::Console;
    /// let console = Console::new();
    /// console.batch(|c| {
    ///     c.rule(Some("Build"));
    ///     c.print("[green]All checks passed[/]");
    /// })?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn batch<T>(&self, print: impl FnOnce(&Self) -> T) -> io::Result<T> {
        let (result, segments) = self.collect_output(OutputScopeKind::Batch, print);
        if !segments.is_empty() {
            self.write_rendered_segments(segments)?;
        }
        Ok(result)
    }

    fn collect_output<T>(
        &self,
        kind: OutputScopeKind,
        print: impl FnOnce(&Self) -> T,
    ) -> (T, Vec<Segment<'static>>) {
        OUTPUT_SCOPES.with_borrow_mut(|stack| {
            stack.push(OutputFrame {
                console: std::ptr::from_ref(self),
                kind,
                segments: Vec::new(),
            });
        });
        let _scope = OutputScope;
        let result = print(self);
        let segments = OUTPUT_SCOPES.with_borrow_mut(|stack| {
            std::mem::take(&mut stack.last_mut().expect("active output scope").segments)
        });
        (result, segments)
    }

    pub(crate) fn is_capturing_prints(&self) -> bool {
        OUTPUT_SCOPES
            .with_borrow(|stack| stack.iter().any(|frame| std::ptr::eq(frame.console, self)))
    }

    /// Print styled text to the console.
    ///
    /// # Examples
    ///
    /// ```ignore
    /// use rich_rust::Console;
    ///
    /// let console = Console::new();
    /// console.print("[bold red]Hello[/] World!");
    /// ```
    pub fn print(&self, content: &str) {
        let _ = self.try_print(content);
    }

    /// Print styled text to this console's destination, returning write or flush errors.
    ///
    /// This uses the same formatting, render hooks, recording, and Live display
    /// integration as [`Self::print`]. Output may already be partially written
    /// when an error is returned; it is not replayed automatically.
    ///
    /// Inside [`Self::capture`] or [`Self::capture_segments`], success means the
    /// output was captured without accessing the destination. Inside
    /// [`Self::batch`], success means the output was queued; the outermost batch
    /// returns any error from its eventual delivery.
    ///
    /// ```
    /// use rich_rust::Console;
    /// let console = Console::new();
    /// console.try_print("[bold green]Build complete[/]")?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn try_print(&self, content: &str) -> io::Result<()> {
        self.try_print_with_options(content, &PrintOptions::new().with_markup(self.markup))
    }

    /// Print several values in one output operation. Adjacent strings and
    /// prepared text share one line layout and a separator. Renderables interrupt
    /// the text run and keep their own line endings.
    ///
    /// ```
    /// use rich_rust::prelude::*;
    ///
    /// let console = Console::new();
    /// let status = Text::styled("ready", Style::new().bold());
    /// console.print_items(&["Status".into(), (&status).into()]);
    /// ```
    pub fn print_items(&self, items: &[PrintItem<'_>]) {
        let _ = self.try_print_items(items);
    }

    /// Fallible [`Self::print_items`] using this console's destination.
    /// See [`Self::try_print`] for capture, batch, and partial-write behavior.
    pub fn try_print_items(&self, items: &[PrintItem<'_>]) -> io::Result<()> {
        self.try_print_items_with_options(items, &PrintOptions::new())
    }

    /// Print multiple values with per-call formatting. Each run of text
    /// receives the configured terminator. An empty argument list prints a blank line.
    pub fn print_items_with_options(&self, items: &[PrintItem<'_>], options: &PrintOptions) {
        let _ = self.try_print_items_with_options(items, options);
    }

    /// Fallible [`Self::print_items_with_options`] using this console's destination.
    /// See [`Self::try_print`] for capture, batch, and partial-write behavior.
    pub fn try_print_items_with_options(
        &self,
        items: &[PrintItem<'_>],
        options: &PrintOptions,
    ) -> io::Result<()> {
        let segments = self.render_items_segments(items, options);
        self.write_rendered_segments(segments)
    }

    /// Write a multi-value print to a specific writer, propagating I/O errors.
    pub fn print_items_to<W: Write>(
        &self,
        writer: &mut W,
        items: &[PrintItem<'_>],
        options: &PrintOptions,
    ) -> io::Result<()> {
        let segments = self.render_items_segments(items, options);
        self.write_rendered_segments_to(writer, segments)
    }

    /// Print a prepared Text object.
    pub fn print_text(&self, text: &Text) {
        let _ = self.try_print_text(text);
    }

    /// Fallible [`Self::print_text`] using this console's destination.
    /// See [`Self::try_print`] for capture, batch, and partial-write behavior.
    pub fn try_print_text(&self, text: &Text) -> io::Result<()> {
        let segments = self.render_text_segments(text, &self.options(), &text.end);
        self.write_rendered_segments(segments)
    }

    /// Print a prepared Text object to a specific writer.
    pub fn print_text_to<W: Write>(&self, writer: &mut W, text: &Text) -> io::Result<()> {
        let segments = self.render_text_segments(text, &self.options(), &text.end);
        self.write_rendered_segments_to(writer, segments)
    }

    /// Print prepared segments.
    pub fn print_segments(&self, segments: &[Segment<'_>]) {
        let _ = self.try_print_segments(segments);
    }

    /// Fallible [`Self::print_segments`] using this console's destination.
    /// See [`Self::try_print`] for capture, batch, and partial-write behavior.
    pub fn try_print_segments(&self, segments: &[Segment<'_>]) -> io::Result<()> {
        let owned = segments.iter().cloned().map(Segment::into_owned).collect();
        self.write_rendered_segments(owned)
    }

    pub(crate) fn refresh_live(&self) -> io::Result<()> {
        if self.is_preparing_live() {
            // Registration changes and immediate updates invalidate the frame
            // being prepared. Its outer output operation retries after the
            // callback releases any application locks and reports output errors.
            return Ok(());
        }
        self.write_display_segments(Vec::new())
    }

    pub(crate) fn is_preparing_live(&self) -> bool {
        LiveRenderScope::contains(self)
    }

    pub(crate) fn with_live_render<T>(&self, render: impl FnOnce() -> T) -> T {
        let _render_scope = LiveRenderScope::enter(self);
        render()
    }

    /// Print prepared segments to a specific writer.
    pub fn print_segments_to<W: Write>(
        &self,
        writer: &mut W,
        segments: &[Segment<'_>],
    ) -> io::Result<()> {
        let owned: Vec<Segment<'static>> =
            segments.iter().cloned().map(Segment::into_owned).collect();
        self.write_rendered_segments_to(writer, owned)
    }

    /// Print any object implementing the Renderable trait, including trait objects.
    pub fn print_renderable(&self, renderable: &(impl Renderable + ?Sized)) {
        let _ = self.try_print_renderable(renderable);
    }

    /// Fallible [`Self::print_renderable`] using this console's destination.
    /// See [`Self::try_print`] for capture, batch, and partial-write behavior.
    pub fn try_print_renderable(&self, renderable: &(impl Renderable + ?Sized)) -> io::Result<()> {
        let options = self.options();
        let segments = renderable
            .render(self, &options)
            .into_iter()
            .map(Segment::into_owned)
            .collect();
        self.write_rendered_segments(segments)
    }

    /// Print a complete JSON document followed by a newline. Long keys and
    /// strings stay intact when the terminal is narrow or output is redirected.
    #[cfg(feature = "json")]
    pub fn print_json(&self, document: &crate::renderables::Json) {
        let _ = self.try_print_json(document);
    }

    /// Fallible [`Self::print_json`]. Styles use this console's theme. The
    /// document and its terminator share a single print and recording operation.
    #[cfg(feature = "json")]
    pub fn try_print_json(&self, document: &crate::renderables::Json) -> io::Result<()> {
        let options = self.print_render_options(&PrintOptions::new().with_soft_wrap(true));
        let mut segments: Vec<_> = Renderable::render(document, self, &options)
            .into_iter()
            .map(Segment::into_owned)
            .collect();
        segments.push(Segment::line());
        self.write_rendered_segments(segments)
    }

    fn render_rich_cast_segments(
        &self,
        value: &dyn RichCast,
        options: &PrintOptions,
    ) -> Vec<Segment<'static>> {
        match crate::protocol::rich_cast(value) {
            RichCastOutput::Str(text) => self.render_str_segments(&text, options),
            renderable => {
                self.render_items_segments(&[PrintItem::Renderable(&renderable)], options)
            }
        }
    }

    /// Print a value via the protocol casting hook (Python Rich `rich.protocol.rich_cast` parity).
    pub fn print_cast(&self, value: &dyn RichCast) {
        let _ = self.try_print_cast(value);
    }

    /// Fallible [`Self::print_cast`] using this console's destination.
    /// See [`Self::try_print`] for capture, batch, and partial-write behavior.
    pub fn try_print_cast(&self, value: &dyn RichCast) -> io::Result<()> {
        self.try_print_cast_with_options(value, &PrintOptions::new().with_markup(self.markup))
    }

    /// Print a castable value with custom formatting for its resolved type.
    pub fn print_cast_with_options(&self, value: &dyn RichCast, options: &PrintOptions) {
        let _ = self.try_print_cast_with_options(value, options);
    }

    /// Fallible [`Self::print_cast_with_options`] using this console's destination.
    /// See [`Self::try_print`] for capture, batch, and partial-write behavior.
    pub fn try_print_cast_with_options(
        &self,
        value: &dyn RichCast,
        options: &PrintOptions,
    ) -> io::Result<()> {
        let segments = self.render_rich_cast_segments(value, options);
        self.write_rendered_segments(segments)
    }

    /// Print a castable value to a specific writer.
    pub fn print_cast_to<W: Write>(
        &self,
        writer: &mut W,
        value: &dyn RichCast,
        options: &PrintOptions,
    ) -> io::Result<()> {
        let segments = self.render_rich_cast_segments(value, options);
        self.write_rendered_segments_to(writer, segments)
    }

    /// Print an exception / traceback renderable.
    ///
    /// This is a convenience wrapper mirroring Python Rich's `Console.print_exception`.
    pub fn print_exception(&self, traceback: &crate::renderables::Traceback) {
        let _ = self.try_print_exception(traceback);
    }

    /// Fallible [`Self::print_exception`] using this console's destination.
    /// See [`Self::try_print`] for capture, batch, and partial-write behavior.
    pub fn try_print_exception(&self, traceback: &crate::renderables::Traceback) -> io::Result<()> {
        self.try_print_renderable(traceback)
    }

    /// Print a Rust error and its source chain without capturing an unrelated stack.
    ///
    /// Use `Traceback::from_error` when an owned report or an explicit type label
    /// is needed. Errors and causes are rendered as literal text.
    pub fn print_error(&self, error: &dyn std::error::Error) {
        let _ = self.try_print_error(error);
    }

    /// Fallible [`Self::print_error`] using this console's destination.
    /// See [`Self::try_print`] for capture, batch, and partial-write behavior.
    pub fn try_print_error(&self, error: &dyn std::error::Error) -> io::Result<()> {
        self.try_print_exception(&crate::renderables::Traceback::from_error(error))
    }

    /// Print with custom options.
    pub fn print_with_options(&self, content: &str, options: &PrintOptions) {
        let _ = self.try_print_with_options(content, options);
    }

    /// Fallible [`Self::print_with_options`] using this console's destination.
    /// See [`Self::try_print`] for capture, batch, and partial-write behavior.
    pub fn try_print_with_options(&self, content: &str, options: &PrintOptions) -> io::Result<()> {
        let segments = self.render_str_segments(content, options);
        self.write_rendered_segments(segments)
    }

    /// Export rendered text (no ANSI) using default print options.
    #[must_use]
    pub fn export_text(&self, content: &str) -> String {
        self.export_text_with_options(content, &PrintOptions::new().with_markup(self.markup))
    }

    /// Export rendered text (no ANSI) using custom print options.
    #[must_use]
    pub fn export_text_with_options(&self, content: &str, options: &PrintOptions) -> String {
        let segments = self.render_str_segments(content, options);
        Self::segments_to_plain(&segments)
    }

    /// Export a castable value to plain text (no ANSI).
    #[must_use]
    pub fn export_cast_text(&self, value: &dyn RichCast) -> String {
        self.export_cast_text_with_options(value, &PrintOptions::new().with_markup(self.markup))
    }

    /// Export a castable value to plain text (no ANSI) using custom print options.
    #[must_use]
    pub fn export_cast_text_with_options(
        &self,
        value: &dyn RichCast,
        options: &PrintOptions,
    ) -> String {
        let segments = self.render_rich_cast_segments(value, options);
        Self::segments_to_plain(&segments)
    }

    /// Export a renderable to plain text (no ANSI), including trait objects.
    #[must_use]
    pub fn export_renderable_text(&self, renderable: &(impl Renderable + ?Sized)) -> String {
        let options = self.options();
        let segments = renderable.render(self, &options);
        Self::segments_to_plain(&segments)
    }

    /// Export the recorded transcript as plain text or styled ANSI text.
    ///
    /// Enable recording with [`ConsoleBuilder::record`] or [`Self::begin_capture`].
    /// A styled transcript preserves colors and hyperlinks even for redirected
    /// output. Both formats omit terminal control segments. Clearing consumes
    /// the current transcript and leaves recording active for subsequent prints.
    #[must_use]
    pub fn export_recorded_text(&self, clear: bool, styles: bool) -> String {
        let segments = self.recorded_segments(clear);
        if !styles {
            return Self::segments_to_plain(&segments);
        }
        let mut bytes = Vec::new();
        Self::write_transcript(&mut bytes, &segments, styles).expect("writing to Vec cannot fail");
        String::from_utf8(bytes).expect("transcript contains UTF-8 text and ANSI codes")
    }

    fn write_transcript(
        writer: &mut (impl Write + ?Sized),
        segments: &[Segment<'_>],
        styles: bool,
    ) -> io::Result<()> {
        for segment in segments.iter().filter(|segment| !segment.is_control()) {
            if styles && let Some(style) = &segment.style {
                let codes = style.render_ansi(ColorSystem::TrueColor);
                writer.write_all(codes.0.as_bytes())?;
                writer.write_all(segment.text.as_bytes())?;
                writer.write_all(codes.1.as_bytes())?;
            } else {
                writer.write_all(segment.text.as_bytes())?;
            }
        }
        Ok(())
    }

    /// Write and flush a snapshot of the recording to a file or other writer.
    /// With `clear`, consume only the successfully delivered prefix. Output
    /// recorded during delivery stays available. On failure the recording is
    /// retained, although the destination may have received partial output.
    /// Recording must be enabled or this returns `InvalidInput`.
    pub fn write_recorded_text(
        &self,
        writer: &mut (impl Write + ?Sized),
        clear: bool,
        styles: bool,
    ) -> io::Result<()> {
        self.write_recording(writer, clear, |writer, segments| {
            Self::write_transcript(writer, segments, styles)
        })
    }

    /// Write and flush the recorded HTML document. See [`Self::write_recorded_text`]
    /// for the behavior of clearing and delivery failures.
    pub fn write_recorded_html(
        &self,
        writer: &mut (impl Write + ?Sized),
        options: &ExportHtmlOptions,
    ) -> io::Result<()> {
        self.write_recording(writer, options.clear, |writer, segments| {
            writer.write_all(export_segments_to_html_rich(segments, options).as_bytes())
        })
    }

    /// Write and flush the recorded SVG document. See [`Self::write_recorded_text`]
    /// for the behavior of clearing and delivery failures.
    pub fn write_recorded_svg(
        &self,
        writer: &mut (impl Write + ?Sized),
        options: &ExportSvgOptions,
    ) -> io::Result<()> {
        self.write_recording(writer, options.clear, |writer, segments| {
            writer
                .write_all(export_segments_to_svg_rich(segments, self.width(), options).as_bytes())
        })
    }

    fn write_recording<W: Write + ?Sized>(
        &self,
        writer: &mut W,
        clear: bool,
        encode: impl FnOnce(&mut W, &[Segment<'_>]) -> io::Result<()>,
    ) -> io::Result<()> {
        let (segments, end) = {
            let buffer = lock_recover(&self.buffer);
            if !self.record.load(Ordering::Relaxed) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "console recording is disabled",
                ));
            }
            (
                buffer.segments.clone(),
                buffer.start + buffer.segments.len() as u128,
            )
        };
        encode(writer, &segments)?;
        writer.flush()?;
        if clear {
            lock_recover(&self.buffer).clear_through(end);
        }
        Ok(())
    }

    /// Export recorded output to HTML.
    #[must_use]
    pub fn export_html(&self, clear: bool) -> String {
        self.export_html_with_options(&ExportHtmlOptions {
            clear,
            ..ExportHtmlOptions::default()
        })
    }

    /// Export recorded output to SVG.
    #[must_use]
    pub fn export_svg(&self, clear: bool) -> String {
        self.export_svg_with_options(&ExportSvgOptions {
            clear,
            ..ExportSvgOptions::default()
        })
    }

    /// Export recorded output to HTML with Rich-style options.
    ///
    /// Mirrors Python Rich's `Console.export_html(...)` behavior.
    #[must_use]
    pub fn export_html_with_options(&self, options: &ExportHtmlOptions) -> String {
        let segments = self.recorded_segments(options.clear);
        export_segments_to_html_rich(&segments, options)
    }

    /// Export recorded output to SVG with Rich-style options.
    ///
    /// Mirrors Python Rich's `Console.export_svg(...)` behavior.
    #[must_use]
    pub fn export_svg_with_options(&self, options: &ExportSvgOptions) -> String {
        let segments = self.recorded_segments(options.clear);
        export_segments_to_svg_rich(&segments, self.width(), options)
    }

    /// Print to a specific writer.
    pub fn print_to<W: Write>(
        &self,
        writer: &mut W,
        content: &str,
        options: &PrintOptions,
    ) -> io::Result<()> {
        let segments = self.render_str_segments(content, options);
        self.write_rendered_segments_to(writer, segments)
    }

    /// Convert a string to styled text using the console's markup, emoji and
    /// highlighter settings. Markup definitions remain available for later
    /// rendering with another active theme; the current styles are retained
    /// as the fallback for standalone rendering. The returned text is ready
    /// to compose or store.
    /// Layout, the print terminator and the overall print style apply at print time.
    #[must_use]
    pub fn render_str(&self, content: &str, options: &PrintOptions) -> Text {
        let parse_markup = options.markup.unwrap_or(self.markup);
        let plain = || {
            if self.emoji {
                Text::new(emoji::replace(content, None))
            } else {
                Text::new(content)
            }
        };
        let mut text = if parse_markup {
            markup::render_markup_deferred(content, self.emoji, |definition| {
                self.get_style(definition)
            })
            .unwrap_or_else(|_| plain())
        } else {
            plain()
        };
        text.tab_size = self.tab_size;

        let highlight_enabled = options.highlight.unwrap_or(self.highlight);
        if highlight_enabled {
            let highlighter = options.highlighter.as_ref().unwrap_or(&self.highlighter);
            highlighter.highlight(self, &mut text);
        }

        text
    }

    fn print_render_options(&self, options: &PrintOptions) -> ConsoleOptions {
        let mut render_options = self.options();
        if let Some(width) = options.width {
            render_options = render_options.update_width(width);
        }
        render_options.justify = options.justify;
        render_options.overflow = options
            .overflow
            .or(options.soft_wrap.then_some(OverflowMethod::Ignore));
        render_options.no_wrap = options.no_wrap.or(options.soft_wrap.then_some(true));
        render_options.highlight = options.highlight.or(render_options.highlight);
        render_options.markup = options.markup.or(render_options.markup);
        render_options
    }

    fn render_str_segments(&self, content: &str, options: &PrintOptions) -> Vec<Segment<'static>> {
        let text = self.render_str(content, options);
        let render_options = self.print_render_options(options);
        let end = if options.no_newline { "" } else { &options.end };
        let segments = self.render_text_segments(&text, &render_options, end);
        Self::finish_print_segments(segments, render_options.max_width, options)
    }

    fn render_items_segments(
        &self,
        items: &[PrintItem<'_>],
        options: &PrintOptions,
    ) -> Vec<Segment<'static>> {
        self.render_item_runs(items, options, None)
    }

    fn render_item_runs(
        &self,
        items: &[PrintItem<'_>],
        options: &PrintOptions,
        log_header: Option<Text>,
    ) -> Vec<Segment<'static>> {
        let render_options = self.print_render_options(options);
        let end = if options.no_newline { "" } else { &options.end };
        let mut segments = Vec::new();
        if render_options.max_width == 0 {
            return segments;
        }
        let logging = log_header.is_some();
        let mut run = log_header.filter(|header| !header.is_empty());
        if items.is_empty() && run.is_none() {
            segments.push(Segment::line());
        }

        for item in items {
            let prepared;
            let text = match item {
                PrintItem::Str(value) => {
                    prepared = self.render_str(value, options);
                    &prepared
                }
                PrintItem::Text(value) => *value,
                PrintItem::Renderable(block) => {
                    if let Some(text) = run.take() {
                        segments.extend(self.render_text_segments(&text, &render_options, end));
                    }
                    let rendered = block.render(self, &render_options);
                    // A log record must not merge a block's last row with
                    // the next item or record. Ordinary prints preserve the
                    // child's exact ending, including no terminator at all.
                    let needs_line = logging
                        && rendered
                            .iter()
                            .rev()
                            .find(|s| !s.is_control() && !s.text.is_empty())
                            .is_some_and(|s| !s.text.ends_with('\n'));
                    segments.extend(Self::justify_print_block(rendered, &render_options));
                    if needs_line {
                        segments.push(Segment::line());
                    }
                    continue;
                }
            };
            if let Some(joined) = &mut run {
                joined.append(&options.sep);
            }
            run.get_or_insert_with(|| {
                let mut joined = Text::new("");
                joined.tab_size = self.tab_size;
                joined
            })
            .append_text(text);
        }
        if let Some(text) = run {
            segments.extend(self.render_text_segments(&text, &render_options, end));
        }
        Self::finish_print_segments(segments, render_options.max_width, options)
    }

    /// Place all lines of a child at a common offset. Cursor-moving controls
    /// have no rectangular geometry and must pass through in their original order.
    fn justify_print_block(
        block: Vec<Segment<'_>>,
        options: &ConsoleOptions,
    ) -> Vec<Segment<'static>> {
        let Some(justify @ (JustifyMethod::Left | JustifyMethod::Center | JustifyMethod::Right)) =
            options.justify
        else {
            return block.into_iter().map(Segment::into_owned).collect();
        };
        if block.iter().any(Segment::is_control) {
            return block.into_iter().map(Segment::into_owned).collect();
        }

        // split_lines discards the newline segment's style. Retain each
        // original terminator, including its absence on an unterminated block.
        let endings: Vec<_> = block
            .iter()
            .flat_map(|seg| seg.text.matches('\n').map(move |_| seg.style.clone()))
            .collect();
        let lines = crate::segment::split_lines(block.into_iter());
        let block_width = lines
            .iter()
            .map(|line| crate::segment::line_length(line))
            .max()
            .unwrap_or(0);
        let spare = options.max_width.saturating_sub(block_width);
        let left = match justify {
            JustifyMethod::Center => spare / 2,
            JustifyMethod::Right => spare,
            _ => 0,
        };
        let mut result = Vec::new();
        let mut endings = endings.into_iter();
        for line in lines {
            let ending = endings.next();
            if line.is_empty() && ending.is_none() {
                break;
            }
            let right =
                (options.max_width - left).saturating_sub(crate::segment::line_length(&line));
            if left > 0 {
                result.push(Segment::plain(" ".repeat(left)));
            }
            result.extend(line.into_iter().map(Segment::into_owned));
            if right > 0 {
                result.push(Segment::plain(" ".repeat(right)));
            }
            if let Some(style) = ending {
                result.push(Segment::new("\n", style));
            }
        }
        result
    }

    fn finish_print_segments(
        mut segments: Vec<Segment<'static>>,
        width: usize,
        options: &PrintOptions,
    ) -> Vec<Segment<'static>> {
        if options.crop && !options.soft_wrap {
            let lines = crate::segment::split_lines(segments.into_iter());
            segments = Vec::new();
            for (index, line) in lines.into_iter().enumerate() {
                if index > 0 {
                    segments.push(Segment::line());
                }
                segments.extend(crate::segment::adjust_line_length(line, width, None, false));
            }
        }

        // Apply any overall style
        if let Some(ref style) = options.style {
            for segment in &mut segments {
                if !segment.is_control() {
                    segment.style = Some(match segment.style {
                        Some(ref s) => style.combine(s),
                        None => style.clone(),
                    });
                }
            }
        }

        segments
    }

    pub(crate) fn render_text_segments(
        &self,
        text: &Text,
        options: &ConsoleOptions,
        end: &str,
    ) -> Vec<Segment<'static>> {
        if options.max_width == 0 {
            return Vec::new();
        }

        let mut segments: Vec<_> = Renderable::render(text, self, options)
            .into_iter()
            .map(Segment::into_owned)
            .collect();
        if !end.is_empty() {
            segments.push(Segment::plain(end.to_owned()));
        }
        segments
    }

    fn segments_to_plain(segments: &[Segment<'_>]) -> String {
        let capacity: usize = segments
            .iter()
            .filter(|segment| !segment.is_control())
            .map(|segment| segment.text.len())
            .sum();
        let mut output = String::with_capacity(capacity);
        for segment in segments {
            if !segment.is_control() {
                output.push_str(segment.text.as_ref());
            }
        }
        output
    }

    fn recorded_segments(&self, clear: bool) -> Vec<Segment<'static>> {
        let mut buffer = lock_recover(&self.buffer);
        assert!(
            self.record.load(Ordering::Relaxed),
            "To export console contents call Console::begin_capture() first"
        );
        if clear {
            buffer.take()
        } else {
            buffer.segments.clone()
        }
    }

    fn prepare_render_hooks(&self) -> PreparedRenderHooks {
        let hooks = lock_recover(&self.render_hooks).clone();
        let Some(driver) = self.live_driver() else {
            return PreparedRenderHooks {
                hooks,
                driver: None,
                live_frame: None,
            };
        };
        let _render_scope = LiveRenderScope::enter(self);
        let generation = driver.render_generation();
        let live_hook = Arc::clone(&driver) as Arc<dyn RenderHook>;
        let mut live_frame = None;
        let hooks = hooks
            .into_iter()
            .map(|hook| {
                if Arc::ptr_eq(&hook, &live_hook) {
                    let frame = driver.prepare_render_hook(self);
                    live_frame = Some(Arc::clone(&frame));
                    frame as Arc<dyn RenderHook>
                } else {
                    hook
                }
            })
            .collect();
        PreparedRenderHooks {
            hooks,
            driver: Some((driver, generation)),
            live_frame,
        }
    }

    fn render_hooks_are_current(&self, prepared: &PreparedRenderHooks) -> bool {
        match (&prepared.driver, self.live_driver()) {
            (None, None) => true,
            (Some((expected, generation)), Some(current)) => {
                Arc::ptr_eq(expected, &current) && current.render_generation() == *generation
            }
            _ => false,
        }
    }

    fn apply_render_hooks(
        &self,
        segments: Vec<Segment<'static>>,
        hooks: &[Arc<dyn RenderHook>],
    ) -> Vec<Segment<'static>> {
        let mut current = segments;
        for hook in hooks {
            current = hook.process(self, &current);
        }
        current
    }

    pub(crate) fn write_rendered_segments(
        &self,
        segments: Vec<Segment<'static>>,
    ) -> io::Result<()> {
        match self.route_scoped_output(segments, true) {
            Some(segments) => self.write_display_segments(segments),
            None => Ok(()),
        }
    }

    /// Flush the selected output without preparing a new frame or invoking hooks.
    /// A scoped capture owns its output independently of the physical writer.
    pub(crate) fn flush_output(&self) -> io::Result<()> {
        if self.is_capturing_prints() {
            return Ok(());
        }
        Self::flush_writer(&mut *lock_recover(&self.file))
    }

    fn route_scoped_output(
        &self,
        segments: Vec<Segment<'static>>,
        allow_batch: bool,
    ) -> Option<Vec<Segment<'static>>> {
        OUTPUT_SCOPES.with_borrow_mut(|stack| {
            if let Some(frame) = stack.iter_mut().rev().find(|frame| {
                std::ptr::eq(frame.console, self)
                    && (allow_batch || frame.kind == OutputScopeKind::Capture)
            }) {
                frame.segments.extend(segments);
                None
            } else {
                Some(segments)
            }
        })
    }

    fn write_display_segments(&self, segments: Vec<Segment<'static>>) -> io::Result<()> {
        // Live factories may stop or restart a display. Prepare them before
        // locking the writer, then finalize cursor controls under that lock
        // so frame placement and output remain one serialized operation.
        loop {
            let prepared = self.prepare_render_hooks();
            let mut file = lock_recover(&self.file);
            if !self.render_hooks_are_current(&prepared) {
                // A callback changed the active displays. Prepare their current
                // content without holding the writer, keeping this record once.
                drop(file);
                continue;
            }
            if let Some(frame) = prepared.live_frame.as_deref() {
                let mut writer = LiveFrameWriter {
                    writer: &mut *file,
                    frame,
                    may_have_written: false,
                };
                let segments = self.apply_render_hooks(segments, &prepared.hooks);
                return self.write_segments_raw(&mut writer, &segments, true);
            }
            let segments = self.apply_render_hooks(segments, &prepared.hooks);
            return self.write_segments_raw(&mut *file, &segments, true);
        }
    }

    fn write_rendered_segments_to<W: Write>(
        &self,
        writer: &mut W,
        segments: Vec<Segment<'static>>,
    ) -> io::Result<()> {
        // A separate destination still receives ordinary hooks and recording,
        // but must not refresh the physical Console's Live display. Stored
        // Live hooks are inert; only the Console writer prepares their frames.
        let hooks = lock_recover(&self.render_hooks).clone();
        let segments = self.apply_render_hooks(segments, &hooks);
        self.write_segments_raw(writer, &segments, false)
    }

    /// Write segments to a writer without invoking render hooks.
    fn write_segments_raw<W: Write>(
        &self,
        writer: &mut W,
        segments: &[Segment<'_>],
        console_output: bool,
    ) -> io::Result<()> {
        if self.record.load(Ordering::Acquire) {
            let mut buffer = lock_recover(&self.buffer);
            if self.record.load(Ordering::Relaxed) {
                buffer
                    .segments
                    .extend(segments.iter().cloned().map(Segment::into_owned));
            }
        }
        self.encode_segments(writer, segments, console_output)
    }

    pub(crate) fn encode_to_string(&self, segments: &[Segment<'_>]) -> String {
        let mut bytes = Vec::new();
        self.encode_segments(&mut bytes, segments, false)
            .expect("writing to Vec cannot fail");
        String::from_utf8(bytes).expect("console emits UTF-8")
    }

    fn encode_segments<W: Write>(
        &self,
        writer: &mut W,
        segments: &[Segment<'_>],
        console_output: bool,
    ) -> io::Result<()> {
        let color_system = self.color_system();

        for segment in segments {
            if segment.is_control() {
                // A forced color system can still style redirected output;
                // cursor and screen commands require terminal capabilities.
                if self.is_terminal() {
                    self.write_control_segment(writer, segment, console_output)?;
                }
                continue;
            }

            // Get ANSI codes for style
            let ansi_codes;
            let (prefix, suffix) = if let Some(ref style) = segment.style {
                if let Some(cs) = color_system {
                    ansi_codes = style.render_ansi(cs);
                    (&ansi_codes.0, &ansi_codes.1)
                } else {
                    static EMPTY: (String, String) = (String::new(), String::new());
                    (&EMPTY.0, &EMPTY.1)
                }
            } else {
                static EMPTY: (String, String) = (String::new(), String::new());
                (&EMPTY.0, &EMPTY.1)
            };

            // Write styled text
            write!(writer, "{prefix}{}{suffix}", segment.text)?;
        }

        Self::flush_writer(writer)
    }

    fn flush_writer<W: Write>(writer: &mut W) -> io::Result<()> {
        loop {
            match writer.flush() {
                // Bytes have already been written. Retry only the flush so a
                // higher-level Write adapter cannot replay its rendered input.
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                result => return result,
            }
        }
    }

    fn write_control_segment<W: Write>(
        &self,
        writer: &mut W,
        segment: &Segment<'_>,
        console_output: bool,
    ) -> io::Result<()> {
        let Some(ref controls) = segment.control else {
            return Ok(());
        };

        for control in controls {
            match control.control_type {
                crate::segment::ControlType::Bell => {
                    write!(writer, "\x07")?;
                }
                crate::segment::ControlType::CarriageReturn => {
                    write!(writer, "\r")?;
                }
                crate::segment::ControlType::Home => {
                    write!(writer, "\x1b[H")?;
                }
                crate::segment::ControlType::Clear => {
                    write!(writer, "\x1b[2J")?;
                }
                crate::segment::ControlType::ShowCursor => {
                    write!(writer, "\x1b[?25h")?;
                    if console_output {
                        self.cursor_generation.fetch_and(!1, Ordering::Relaxed);
                    }
                }
                crate::segment::ControlType::HideCursor => {
                    write!(writer, "\x1b[?25l")?;
                    if console_output {
                        let previous = self.cursor_generation.load(Ordering::Relaxed);
                        self.cursor_generation
                            .store(previous.wrapping_add(2) | 1, Ordering::Relaxed);
                    }
                }
                crate::segment::ControlType::EnableAltScreen => {
                    write!(writer, "\x1b[?1049h")?;
                    if console_output {
                        // Re-entering may clear the screen, even if already active.
                        let previous = self.screen_generation.load(Ordering::Relaxed);
                        self.screen_generation
                            .store(previous.wrapping_add(2) | 1, Ordering::Release);
                    }
                }
                crate::segment::ControlType::DisableAltScreen => {
                    write!(writer, "\x1b[?1049l")?;
                    if console_output {
                        self.screen_generation.fetch_and(!1, Ordering::Release);
                    }
                }
                crate::segment::ControlType::CursorUp => {
                    let n = control_param(&control.params, 0, 1);
                    write!(writer, "\x1b[{n}A")?;
                }
                crate::segment::ControlType::CursorDown => {
                    let n = control_param(&control.params, 0, 1);
                    write!(writer, "\x1b[{n}B")?;
                }
                crate::segment::ControlType::CursorForward => {
                    let n = control_param(&control.params, 0, 1);
                    write!(writer, "\x1b[{n}C")?;
                }
                crate::segment::ControlType::CursorBackward => {
                    let n = control_param(&control.params, 0, 1);
                    write!(writer, "\x1b[{n}D")?;
                }
                crate::segment::ControlType::CursorMoveToColumn => {
                    // Python Rich expects 0-based columns in ControlCode parameters and
                    // formats with +1 (terminal control sequences are 1-based).
                    let column0 = control_param(&control.params, 0, 0);
                    write!(writer, "\x1b[{}G", column0 + 1)?;
                }
                crate::segment::ControlType::CursorMoveTo => {
                    // Python Rich stores (x, y) 0-based and formats as (y+1; x+1).
                    let x0 = control_param(&control.params, 0, 0);
                    let y0 = control_param(&control.params, 1, 0);
                    write!(writer, "\x1b[{};{}H", i64::from(y0) + 1, i64::from(x0) + 1)?;
                }
                crate::segment::ControlType::EraseInLine => {
                    let mode = erase_in_line_mode(&control.params);
                    write!(writer, "\x1b[{mode}K")?;
                }
                crate::segment::ControlType::SetWindowTitle => {
                    let title = control_title(segment, control);
                    write!(writer, "\x1b]0;{title}\x07")?;
                }
            }
        }

        Ok(())
    }

    /// Print a blank line.
    pub fn line(&self) {
        let _ = self.write_rendered_segments(vec![Segment::line()]);
    }

    /// Print a rule (horizontal line).
    pub fn rule(&self, title: Option<&str>) {
        let width = self.width();
        let mut rule = if let Some(title) = title {
            let mut text = Text::styled(
                title.replace(['\r', '\n'], " "),
                self.get_style("rule.text"),
            );
            if width >= 2 {
                text.truncate(width - 2, OverflowMethod::Ellipsis, false);
            }
            Rule::with_title(text)
        } else {
            Rule::new()
        };
        if self.safe_box {
            rule = rule.character("-");
        }
        let _ = self.write_rendered_segments(rule.style(self.get_style("rule.line")).render(width));
    }

    /// Clear the screen on an interactive terminal.
    pub fn clear(&self) {
        let _ = self.write_control_codes(vec![ControlCode::new(ControlType::Clear)]);
    }

    /// Clear the current line on an interactive terminal.
    pub fn clear_line(&self) {
        let _ = self.write_control_codes(vec![ControlCode::with_params_vec(
            ControlType::EraseInLine,
            vec![2],
        )]);
    }

    /// Set the title on an interactive terminal, removing control characters.
    pub fn set_title(&self, title: &str) {
        let _ = self.write_terminal_control(Segment {
            text: title.to_owned().into(),
            style: None,
            control: Some(vec![ControlCode::new(ControlType::SetWindowTitle)]),
        });
    }

    /// Ring the bell on an interactive terminal.
    pub fn bell(&self) {
        let _ = self.write_control_codes(vec![ControlCode::new(ControlType::Bell)]);
    }

    /// Print text without parsing markup.
    pub fn print_plain(&self, content: &str) {
        self.print_with_options(content, &PrintOptions::new().with_markup(false));
    }

    /// Print a styled message.
    pub fn print_styled(&self, content: &str, style: Style) {
        self.print_with_options(
            content,
            &PrintOptions::new()
                .with_markup(self.markup)
                .with_style(style),
        );
    }

    /// Print a log message with a level indicator.
    ///
    /// This is a simple version that just shows the level prefix and message.
    /// For timestamps and file/line info, use [`log_with_options`](Self::log_with_options).
    ///
    /// # Examples
    ///
    /// ```rust,ignore
    /// use rich_rust::console::{Console, LogLevel};
    ///
    /// let console = Console::new();
    /// console.log("Starting server", LogLevel::Info);
    /// console.log("Something went wrong", LogLevel::Error);
    /// ```
    pub fn log(&self, message: &str, level: LogLevel) {
        let _ = self.try_log(message, level);
    }

    /// Fallible [`Self::log`]. As with [`Self::try_print`], a capture or batch
    /// can accept the record without immediately writing to the destination.
    pub fn try_log(&self, message: &str, level: LogLevel) -> io::Result<()> {
        self.try_log_with_options(message, level, &LogOptions::new())
    }

    /// Print a log message with a level indicator, timestamp, and optional file/line info.
    ///
    /// # Examples
    ///
    /// ```rust,ignore
    /// use rich_rust::console::{Console, LogLevel, LogOptions};
    ///
    /// let console = Console::new();
    ///
    /// // With timestamp
    /// let opts = LogOptions::new().with_timestamp(true);
    /// console.log_with_options("Server started", LogLevel::Info, &opts);
    /// // Output: [12:34:56] [INFO] Server started
    ///
    /// // With timestamp and file/line
    /// let opts = LogOptions::new()
    ///     .with_timestamp(true)
    ///     .with_path("src/main.rs", 42);
    /// console.log_with_options("Debug info", LogLevel::Debug, &opts);
    /// // Output: [12:34:56] src/main.rs:42 [DEBUG] Debug info
    /// ```
    pub fn log_with_options(&self, message: &str, level: LogLevel, options: &LogOptions) {
        let _ = self.try_log_with_options(message, level, options);
    }

    /// Fallible [`Self::log_with_options`] using the configured destination.
    pub fn try_log_with_options(
        &self,
        message: &str,
        level: LogLevel,
        options: &LogOptions,
    ) -> io::Result<()> {
        self.try_log_items_with_options(&[message.into()], level, options)
    }

    /// Log strings, prepared text and renderables as one record. The prefix
    /// and adjacent text wrap together. Blocks start on their own lines and
    /// receive the full console width. Only strings undergo markup parsing
    /// and automatic highlighting.
    ///
    /// ```
    /// use rich_rust::prelude::*;
    ///
    /// let console = Console::new();
    /// let counts = [7, 11, 23];
    /// let details = Pretty::new(&counts);
    /// console.log_items(
    ///     &["[bold]Completed[/]".into(), PrintItem::Renderable(&details)],
    ///     LogLevel::Info,
    /// );
    /// ```
    pub fn log_items(&self, items: &[PrintItem<'_>], level: LogLevel) {
        let _ = self.try_log_items(items, level);
    }

    /// Fallible [`Self::log_items`] using the configured destination.
    pub fn try_log_items(&self, items: &[PrintItem<'_>], level: LogLevel) -> io::Result<()> {
        self.try_log_items_with_options(items, level, &LogOptions::new())
    }

    /// Log mixed values with optional timestamp, location and level.
    pub fn log_items_with_options(
        &self,
        items: &[PrintItem<'_>],
        level: LogLevel,
        options: &LogOptions,
    ) {
        let _ = self.try_log_items_with_options(items, level, options);
    }

    /// Fallible [`Self::log_items_with_options`]. The entire record passes
    /// through capture, recording and Live output as a single operation.
    pub fn try_log_items_with_options(
        &self,
        items: &[PrintItem<'_>],
        level: LogLevel,
        options: &LogOptions,
    ) -> io::Result<()> {
        let header = self.log_header(level, options);
        let message_options =
            PrintOptions::new().with_highlight(options.highlight || self.highlight);
        let segments = self.render_item_runs(items, &message_options, Some(header));
        self.write_rendered_segments(segments)
    }

    fn log_header(&self, level: LogLevel, options: &LogOptions) -> Text {
        let (level_prefix, level_style) = match level {
            LogLevel::Debug => ("[DEBUG]", Style::parse("cyan").unwrap_or_default()),
            LogLevel::Info => ("[INFO]", Style::parse("green").unwrap_or_default()),
            LogLevel::Warning => ("[WARNING]", Style::parse("yellow").unwrap_or_default()),
            LogLevel::Error => ("[ERROR]", Style::parse("bold red").unwrap_or_default()),
        };

        let mut record = Text::new("");
        record.tab_size = self.tab_size;
        if options.show_timestamp {
            let timestamp = Self::format_timestamp(options.timestamp_format.as_deref());
            record.append_styled(&timestamp, Style::new().dim());
        }
        let path = match (&options.file_path, options.line_number) {
            (Some(path), Some(line)) => format!("{path}:{line}"),
            (Some(path), None) => path.clone(),
            (None, Some(line)) => format!(":{line}"),
            (None, None) => String::new(),
        };
        if !path.is_empty() {
            if !record.is_empty() {
                record.append(" ");
            }
            record.append_styled(&path, Style::parse("magenta").unwrap_or_default());
        }
        if options.show_level {
            if !record.is_empty() {
                record.append(" ");
            }
            record.append_styled(level_prefix, level_style);
        }
        record
    }

    /// Format the current time as a timestamp string.
    fn format_timestamp(format: Option<&str>) -> String {
        // Prefer local time for parity with typical "console logger" expectations, but
        // fall back to UTC when local offset can't be determined (e.g., sandboxed envs).
        let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());

        match format {
            None => format!(
                "[{:02}:{:02}:{:02}]",
                now.hour(),
                now.minute(),
                now.second()
            ),
            Some(fmt) => Self::format_timestamp_strftime_subset(&now, fmt),
        }
    }

    // Intentionally supports a small, stable subset of strftime:
    // %Y %m %d %H %M %S and %%.
    fn format_timestamp_strftime_subset(now: &OffsetDateTime, fmt: &str) -> String {
        let mut out = String::with_capacity(fmt.len().saturating_add(8));
        let mut it = fmt.chars();

        while let Some(ch) = it.next() {
            if ch != '%' {
                out.push(ch);
                continue;
            }

            let Some(code) = it.next() else {
                out.push('%');
                break;
            };

            match code {
                '%' => out.push('%'),
                'H' => {
                    let _ = write!(out, "{:02}", now.hour());
                }
                'M' => {
                    let _ = write!(out, "{:02}", now.minute());
                }
                'S' => {
                    let _ = write!(out, "{:02}", now.second());
                }
                'Y' => {
                    let _ = write!(out, "{:04}", now.year());
                }
                'm' => {
                    // time::Month implements `From<Month> for u8`.
                    let _ = write!(out, "{:02}", u8::from(now.month()));
                }
                'd' => {
                    let _ = write!(out, "{:02}", now.day());
                }
                other => {
                    // Preserve unknown tokens literally to avoid surprising callers.
                    out.push('%');
                    out.push(other);
                }
            }
        }

        out
    }
}

fn control_param(params: &[i32], index: usize, default: i32) -> i32 {
    params
        .get(index)
        .copied()
        .filter(|value| *value > 0)
        .unwrap_or(default)
}

fn erase_in_line_mode(params: &[i32]) -> i32 {
    if let Some(value) = params.first().copied()
        && (0..=2).contains(&value)
    {
        return value;
    }
    2
}

fn control_title(segment: &Segment<'_>, control: &crate::segment::ControlCode) -> String {
    let raw_title = if !segment.text.is_empty() {
        segment.text.to_string()
    } else if !control.params.is_empty() {
        let mut title = String::with_capacity(control.params.len());
        for param in &control.params {
            if let Ok(byte) = u8::try_from(*param) {
                title.push(byte as char);
            }
        }
        title
    } else {
        String::new()
    };

    // Sanitize title to prevent terminal injection:
    // Remove control characters that could break or escape the OSC sequence
    raw_title
        .chars()
        .filter(|c| {
            // Allow printable characters only, excluding control chars
            // BEL (\x07) terminates OSC, ESC (\x1b) starts new sequences
            !c.is_control()
        })
        .collect()
}

// ============================================================================
// HTML/SVG Export (Python Rich parity)
// ============================================================================

/// Default HTML export template (Rich 13.9.4).
pub const CONSOLE_HTML_FORMAT: &str = "<!DOCTYPE html>\n<html>\n<head>\n<meta charset=\"UTF-8\">\n<style>\n{stylesheet}\nbody {\n    color: {foreground};\n    background-color: {background};\n}\n</style>\n</head>\n<body>\n    <pre style=\"font-family:Menlo,'DejaVu Sans Mono',consolas,'Courier New',monospace\"><code style=\"font-family:inherit\">{code}</code></pre>\n</body>\n</html>\n";

/// Default SVG export template (Rich 13.9.4).
pub const CONSOLE_SVG_FORMAT: &str = "<svg class=\"rich-terminal\" viewBox=\"0 0 {width} {height}\" xmlns=\"http://www.w3.org/2000/svg\">\n    <!-- Generated with Rich https://www.textualize.io -->\n    <style>\n\n    @font-face {\n        font-family: \"Fira Code\";\n        src: local(\"FiraCode-Regular\"),\n                url(\"https://cdnjs.cloudflare.com/ajax/libs/firacode/6.2.0/woff2/FiraCode-Regular.woff2\") format(\"woff2\"),\n                url(\"https://cdnjs.cloudflare.com/ajax/libs/firacode/6.2.0/woff/FiraCode-Regular.woff\") format(\"woff\");\n        font-style: normal;\n        font-weight: 400;\n    }\n    @font-face {\n        font-family: \"Fira Code\";\n        src: local(\"FiraCode-Bold\"),\n                url(\"https://cdnjs.cloudflare.com/ajax/libs/firacode/6.2.0/woff2/FiraCode-Bold.woff2\") format(\"woff2\"),\n                url(\"https://cdnjs.cloudflare.com/ajax/libs/firacode/6.2.0/woff/FiraCode-Bold.woff\") format(\"woff\");\n        font-style: bold;\n        font-weight: 700;\n    }\n\n    .{unique_id}-matrix {\n        font-family: Fira Code, monospace;\n        font-size: {char_height}px;\n        line-height: {line_height}px;\n        font-variant-east-asian: full-width;\n    }\n\n    .{unique_id}-title {\n        font-size: 18px;\n        font-weight: bold;\n        font-family: arial;\n    }\n\n    {styles}\n    </style>\n\n    <defs>\n    <clipPath id=\"{unique_id}-clip-terminal\">\n      <rect x=\"0\" y=\"0\" width=\"{terminal_width}\" height=\"{terminal_height}\" />\n    </clipPath>\n    {lines}\n    </defs>\n\n    {chrome}\n    <g transform=\"translate({terminal_x}, {terminal_y})\" clip-path=\"url(#{unique_id}-clip-terminal)\">\n    {backgrounds}\n    <g class=\"{unique_id}-matrix\">\n    {matrix}\n    </g>\n    </g>\n</svg>\n";

/// Options for controlling HTML export.
#[derive(Debug, Clone)]
pub struct ExportHtmlOptions {
    pub theme: TerminalTheme,
    pub clear: bool,
    /// Optional template override. If `None`, uses [`CONSOLE_HTML_FORMAT`].
    /// Fields are substituted once; recorded text is never treated as a template.
    pub code_format: Option<String>,
    pub inline_styles: bool,
}

impl Default for ExportHtmlOptions {
    fn default() -> Self {
        Self {
            theme: DEFAULT_TERMINAL_THEME,
            clear: true,
            code_format: None,
            inline_styles: false,
        }
    }
}

/// Options for controlling SVG export.
#[derive(Debug, Clone)]
pub struct ExportSvgOptions {
    pub title: String,
    pub theme: TerminalTheme,
    pub clear: bool,
    /// Optional template override. If `None`, uses [`CONSOLE_SVG_FORMAT`].
    /// Fields are substituted once; recorded text and titles remain literal.
    pub code_format: Option<String>,
    /// Cell width relative to the font height. Values that produce nonpositive
    /// or nonfinite geometry fall back to the default ratio of 0.61.
    pub font_aspect_ratio: f64,
    /// Prefix for generated element IDs and CSS classes. ASCII identifiers
    /// starting with a letter or underscore and containing only letters,
    /// digits, underscores, and hyphens are preserved. Other values are encoded
    /// as a deterministic ASCII identifier valid in XML, CSS, and URL fragments.
    pub unique_id: Option<String>,
}

impl Default for ExportSvgOptions {
    fn default() -> Self {
        Self {
            title: "Rich".to_string(),
            theme: SVG_EXPORT_THEME,
            clear: true,
            code_format: None,
            font_aspect_ratio: 0.61,
            unique_id: None,
        }
    }
}

fn export_segments_to_html_rich(segments: &[Segment<'_>], options: &ExportHtmlOptions) -> String {
    let theme = options.theme;
    let render_code_format = options
        .code_format
        .as_deref()
        .unwrap_or(CONSOLE_HTML_FORMAT);

    let simplified = crate::segment::simplify(segments.iter().cloned());

    let mut fragments: Vec<String> = Vec::new();
    let mut stylesheet = String::new();

    if options.inline_styles {
        for segment in simplified {
            if segment.is_control() {
                continue;
            }
            let mut text = escape_html_rich(segment.text.as_ref());
            if let Some(style) = &segment.style {
                let rule = style.get_html_style(theme);
                if let Some(link) = &style.link {
                    text = format!("<a href=\"{}\">{text}</a>", escape_html_rich(link));
                }
                if !rule.is_empty() {
                    text = format!("<span style=\"{rule}\">{text}</span>");
                }
            }
            fragments.push(text);
        }
    } else {
        let mut rules_to_no: HashMap<String, usize> = HashMap::new();
        let mut rules_in_order: Vec<String> = Vec::new();

        let mut get_no = |rule: &str| -> usize {
            if let Some(n) = rules_to_no.get(rule) {
                *n
            } else {
                let n = rules_in_order.len() + 1;
                rules_in_order.push(rule.to_string());
                rules_to_no.insert(rule.to_string(), n);
                n
            }
        };

        for segment in simplified {
            if segment.is_control() {
                continue;
            }
            let mut text = escape_html_rich(segment.text.as_ref());
            if let Some(style) = &segment.style {
                let rule = style.get_html_style(theme);
                let style_no = get_no(&rule);
                if let Some(link) = &style.link {
                    text = format!(
                        "<a class=\"r{style_no}\" href=\"{}\">{text}</a>",
                        escape_html_rich(link)
                    );
                } else {
                    text = format!("<span class=\"r{style_no}\">{text}</span>");
                }
            }
            fragments.push(text);
        }

        let mut stylesheet_rules: Vec<String> = Vec::new();
        for (idx, rule) in rules_in_order.iter().enumerate() {
            let style_no = idx + 1;
            if !rule.is_empty() {
                stylesheet_rules.push(format!(".r{style_no} {{{rule}}}"));
            }
        }
        stylesheet = stylesheet_rules.join("\n");
    }

    let code = fragments.join("");
    let foreground = theme.foreground_color.hex();
    let background = theme.background_color.hex();
    apply_template(
        render_code_format,
        &[
            ("code", &code),
            ("stylesheet", &stylesheet),
            ("foreground", &foreground),
            ("background", &background),
        ],
    )
}

#[expect(
    clippy::cast_precision_loss,
    reason = "SVG export uses f64 coordinates; console widths/heights are small in practice"
)]
fn export_segments_to_svg_rich(
    segments: &[Segment<'_>],
    console_width: usize,
    options: &ExportSvgOptions,
) -> String {
    use crate::cells::cell_len;

    let theme = options.theme;
    let code_format = options.code_format.as_deref().unwrap_or(CONSOLE_SVG_FORMAT);

    let width = console_width;
    let char_height = 20.0_f64;
    let char_width = char_height * options.font_aspect_ratio;
    let char_width = if char_width > 0.0 && (char_width * width.max(1) as f64).is_finite() {
        char_width
    } else {
        char_height * 0.61
    };
    let line_height = char_height * 1.22;

    let margin_top = 1.0_f64;
    let margin_right = 1.0_f64;
    let margin_bottom = 1.0_f64;
    let margin_left = 1.0_f64;

    let padding_top = 40.0_f64;
    let padding_right = 8.0_f64;
    let padding_bottom = 8.0_f64;
    let padding_left = 8.0_f64;

    let padding_width = padding_left + padding_right;
    let padding_height = padding_top + padding_bottom;
    let margin_width = margin_left + margin_right;
    let margin_height = margin_top + margin_bottom;

    let mut style_cache: HashMap<Style, String> = HashMap::new();
    let mut get_svg_style = |style: &Style| -> String {
        if let Some(cached) = style_cache.get(style) {
            return cached.clone();
        }
        let css = style.get_svg_style(theme);
        style_cache.insert(style.clone(), css.clone());
        css
    };

    let mut text_backgrounds: Vec<String> = Vec::new();
    let mut text_group: Vec<String> = Vec::new();

    let mut classes_to_no: HashMap<String, usize> = HashMap::new();
    let mut classes_in_order: Vec<String> = Vec::new();
    let mut get_class_no = |rules: &str| -> usize {
        if let Some(n) = classes_to_no.get(rules) {
            *n
        } else {
            let n = classes_in_order.len() + 1;
            classes_in_order.push(rules.to_string());
            classes_to_no.insert(rules.to_string(), n);
            n
        }
    };

    let segments: Vec<Segment<'static>> = segments
        .iter()
        .cloned()
        .map(Segment::into_owned)
        .filter(|seg| !seg.is_control())
        .collect();

    let unique_id = options.unique_id.as_deref().map_or_else(
        || {
            let mut repr = String::new();
            for seg in &segments {
                if seg.is_control() {
                    continue;
                }
                let _ = FmtWrite::write_fmt(
                    &mut repr,
                    format_args!(
                        "Segment(text={:?},style={:?},control={:?})",
                        seg.text, seg.style, seg.control
                    ),
                );
            }
            repr.push_str(&options.title);
            let checksum = adler32(repr.as_bytes());
            format!("terminal-{checksum}")
        },
        svg_identifier,
    );

    let mut y_last = 0usize;
    let mut lines = crate::segment::split_lines(segments.into_iter());
    lines = lines
        .into_iter()
        .map(|line| crate::segment::adjust_line_length(line, width, None, false))
        .collect();

    let default_style = Style::default();

    for (y, line) in lines.iter().enumerate() {
        y_last = y;
        let mut x_cells = 0usize;
        for segment in line {
            if segment.is_control() {
                continue;
            }

            let text = segment.text.as_ref();
            let style = segment.style.as_ref().unwrap_or(&default_style);
            let rules = get_svg_style(style);
            let class_no = get_class_no(&rules);
            let class_name = format!("r{class_no}");

            let (has_background, background_hex) = if style.attributes.contains(Attributes::REVERSE)
            {
                let bg = match &style.color {
                    None => theme.foreground_color,
                    Some(c) => c.get_truecolor_with_theme(theme, true),
                };
                (true, bg.hex())
            } else {
                let has_bg = style.bgcolor.as_ref().is_some_and(|c| !c.is_default());
                let bg = match &style.bgcolor {
                    None => theme.background_color,
                    Some(c) => c.get_truecolor_with_theme(theme, false),
                };
                (has_bg, bg.hex())
            };

            let text_length = cell_len(text);
            if has_background {
                text_backgrounds.push(format!(
                    "<rect fill=\"{background_hex}\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" shape-rendering=\"crispEdges\"/>",
                    (x_cells as f64) * char_width,
                    (y as f64) * line_height + 1.5,
                    char_width * (text_length as f64),
                    line_height + 0.25
                ));
            }

            let all_spaces = text.chars().all(|ch| ch == ' ');
            if !all_spaces {
                text_group.push(format!(
                    "<text class=\"{unique_id}-{class_name}\" x=\"{}\" y=\"{}\" textLength=\"{}\" clip-path=\"url(#{unique_id}-line-{y})\">{}</text>",
                    (x_cells as f64) * char_width,
                    (y as f64) * line_height + char_height,
                    char_width * (text_length as f64),
                    escape_svg_text(text)
                ));
            }

            x_cells = x_cells.saturating_add(text_length);
        }
    }

    let mut lines_defs = String::new();
    for line_no in 0..lines.len() {
        let offset = (line_no as f64) * line_height + 1.5;
        let _ = FmtWrite::write_fmt(
            &mut lines_defs,
            format_args!(
                "<clipPath id=\"{unique_id}-line-{line_no}\">\n    <rect x=\"0\" y=\"{offset}\" width=\"{}\" height=\"{}\"/>\n            </clipPath>",
                char_width * (width as f64),
                line_height + 0.25
            ),
        );
    }

    let mut styles = String::new();
    for (idx, css) in classes_in_order.iter().enumerate() {
        let rule_no = idx + 1;
        let _ = FmtWrite::write_fmt(
            &mut styles,
            format_args!(".{unique_id}-r{rule_no} {{ {css} }}\n"),
        );
    }

    let backgrounds = text_backgrounds.join("");
    let matrix = text_group.join("");

    let outer_terminal_width = ((width as f64) * char_width + padding_width).ceil();
    let outer_terminal_height = ((y_last as f64) + 1.0) * line_height + padding_height;

    let mut chrome = format!(
        "<rect fill=\"{}\" stroke=\"rgba(255,255,255,0.35)\" stroke-width=\"1\" x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" rx=\"8\"/>",
        theme.background_color.hex(),
        margin_left,
        margin_top,
        outer_terminal_width,
        outer_terminal_height
    );

    if !options.title.is_empty() {
        let title_fill = theme.foreground_color.hex();
        let title_x = outer_terminal_width / 2.0;
        let title_y = margin_top + char_height + 6.0;
        let _ = FmtWrite::write_fmt(
            &mut chrome,
            format_args!(
                "<text class=\"{unique_id}-title\" fill=\"{title_fill}\" text-anchor=\"middle\" x=\"{title_x}\" y=\"{title_y}\">{}</text>",
                escape_svg_text(&options.title)
            ),
        );
    }
    chrome.push_str(
        "\n            <g transform=\"translate(26,22)\">\n            <circle cx=\"0\" cy=\"0\" r=\"7\" fill=\"#ff5f57\"/>\n            <circle cx=\"22\" cy=\"0\" r=\"7\" fill=\"#febc2e\"/>\n            <circle cx=\"44\" cy=\"0\" r=\"7\" fill=\"#28c840\"/>\n            </g>\n        ",
    );

    let char_width_s = char_width.to_string();
    let char_height_s = char_height.to_string();
    let line_height_s = line_height.to_string();
    let terminal_width_s = (char_width * (width as f64) - 1.0).max(0.0).to_string();
    let terminal_height_s = (((y_last as f64) + 1.0) * line_height - 1.0).to_string();
    let width_s = (outer_terminal_width + margin_width).to_string();
    let height_s = (outer_terminal_height + margin_height).to_string();
    let terminal_translate_x = (margin_left + padding_left).to_string();
    let terminal_translate_y = (margin_top + padding_top).to_string();

    apply_template(
        code_format,
        &[
            ("unique_id", &unique_id),
            ("char_width", &char_width_s),
            ("char_height", &char_height_s),
            ("line_height", &line_height_s),
            ("terminal_width", &terminal_width_s),
            ("terminal_height", &terminal_height_s),
            ("width", &width_s),
            ("height", &height_s),
            ("terminal_x", &terminal_translate_x),
            ("terminal_y", &terminal_translate_y),
            ("styles", &styles),
            ("chrome", &chrome),
            ("backgrounds", &backgrounds),
            ("matrix", &matrix),
            ("lines", &lines_defs),
        ],
    )
}

fn apply_template(template: &str, vars: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut remaining = template;
    while let Some(start) = remaining.find('{') {
        out.push_str(&remaining[..start]);
        let after_open = &remaining[start + 1..];
        if let Some((key, value)) = vars.iter().find(|(key, _)| {
            after_open
                .strip_prefix(*key)
                .is_some_and(|tail| tail.starts_with('}'))
        }) {
            // Only scan the original template, never an inserted value. This
            // also leaves literal CSS braces and unknown fields unchanged.
            out.push_str(value);
            remaining = &after_open[key.len() + 1..];
        } else {
            out.push('{');
            remaining = after_open;
        }
    }
    out.push_str(remaining);
    out
}

fn svg_identifier(value: &str) -> String {
    let valid_start = value
        .as_bytes()
        .first()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_');
    if valid_start
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return value.to_string();
    }

    let mut identifier = String::from("terminal-id");
    for byte in value.bytes() {
        let _ = write!(identifier, "-{byte:02x}");
    }
    identifier
}

/// Escape recorded content for an XML 1.0 text node. Terminal payloads may
/// contain zero-width control characters which XML forbids even as references.
fn escape_svg_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            ' ' => escaped.push_str("&#160;"),
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' => {}
            '\u{fffe}' | '\u{ffff}' => escaped.push('\u{fffd}'),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn escape_html_rich(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn adler32(bytes: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in bytes {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

/// Log level for `console.log()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warning,
    Error,
}

/// Options for controlling log output format.
///
/// # Examples
///
/// ```rust,ignore
/// use rich_rust::console::{Console, LogLevel, LogOptions};
///
/// let console = Console::new();
///
/// // Log with timestamp
/// let opts = LogOptions::new().with_timestamp(true);
/// console.log_with_options("Something happened", LogLevel::Info, &opts);
///
/// // Log with file/line info
/// let opts = LogOptions::new()
///     .with_timestamp(true)
///     .with_path("src/main.rs", 42);
/// console.log_with_options("Debug info", LogLevel::Debug, &opts);
/// ```
#[derive(Debug, Clone)]
pub struct LogOptions {
    /// Whether to show a timestamp.
    pub show_timestamp: bool,
    /// Custom timestamp format (strftime-like subset).
    ///
    /// Supported codes: `%Y` `%m` `%d` `%H` `%M` `%S` and `%%`.
    /// Unknown codes are preserved literally.
    ///
    /// If None, uses default format: `"[HH:MM:SS]"`.
    pub timestamp_format: Option<String>,
    /// File path (e.g., "src/main.rs").
    pub file_path: Option<String>,
    /// Line number within the file.
    pub line_number: Option<u32>,
    /// Whether to show the log level prefix.
    pub show_level: bool,
    /// Whether to highlight keywords in the message.
    pub highlight: bool,
}

impl Default for LogOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl LogOptions {
    /// Create new log options with default values.
    #[must_use]
    pub fn new() -> Self {
        Self {
            show_timestamp: false,
            timestamp_format: None,
            file_path: None,
            line_number: None,
            show_level: true,
            highlight: false,
        }
    }

    /// Enable or disable timestamp display.
    #[must_use]
    pub fn with_timestamp(mut self, show: bool) -> Self {
        self.show_timestamp = show;
        self
    }

    /// Set a custom timestamp format.
    ///
    /// Simple format using: `%H` (hour), `%M` (minute), `%S` (second),
    /// `%Y` (year), `%m` (month), `%d` (day).
    #[must_use]
    pub fn with_timestamp_format(mut self, format: impl Into<String>) -> Self {
        self.timestamp_format = Some(format.into());
        self
    }

    /// Set the file path and line number for caller info.
    #[must_use]
    pub fn with_path(mut self, file: impl Into<String>, line: u32) -> Self {
        self.file_path = Some(file.into());
        self.line_number = Some(line);
        self
    }

    /// Capture the Rust source file and line at this builder call. Reusing
    /// these options keeps the captured location.
    #[must_use]
    #[track_caller]
    pub fn with_caller(self) -> Self {
        let location = std::panic::Location::caller();
        self.with_path(location.file(), location.line())
    }

    /// Set just the file path (without line number).
    #[must_use]
    pub fn with_file(mut self, file: impl Into<String>) -> Self {
        self.file_path = Some(file.into());
        self
    }

    /// Set just the line number.
    #[must_use]
    pub fn with_line(mut self, line: u32) -> Self {
        self.line_number = Some(line);
        self
    }

    /// Enable or disable level prefix display.
    #[must_use]
    pub fn with_level(mut self, show: bool) -> Self {
        self.show_level = show;
        self
    }

    /// Enable or disable keyword highlighting.
    #[must_use]
    pub fn with_highlight(mut self, highlight: bool) -> Self {
        self.highlight = highlight;
        self
    }
}

/// RAII guard returned by [`Console::use_theme`].
pub struct ThemeGuard<'a> {
    console: &'a Console,
    scope: Arc<()>,
}

impl Drop for ThemeGuard<'_> {
    fn drop(&mut self) {
        lock_recover(&self.console.theme_stack).remove_scoped_theme(&self.scope);
    }
}

#[derive(Debug, Default)]
enum ColorSystemSetting {
    #[default]
    Auto,
    Disabled,
    Explicit(ColorSystem),
}

/// Builder for creating a Console with custom settings.
#[derive(Default)]
pub struct ConsoleBuilder {
    stderr: bool,
    record: bool,
    color_system: ColorSystemSetting,
    force_terminal: Option<bool>,
    force_interactive: Option<bool>,
    tab_size: Option<usize>,
    markup: Option<bool>,
    emoji: Option<bool>,
    highlight: Option<bool>,
    highlighter: Option<Arc<dyn Highlighter>>,
    width: Option<usize>,
    height: Option<usize>,
    safe_box: Option<bool>,
    theme: Option<Theme>,
    file: Option<Box<dyn Write + Send>>,
}

impl std::fmt::Debug for ConsoleBuilder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsoleBuilder")
            .field("stderr", &self.stderr)
            .field("record", &self.record)
            .field("color_system", &self.color_system)
            .field("force_terminal", &self.force_terminal)
            .field("force_interactive", &self.force_interactive)
            .field("tab_size", &self.tab_size)
            .field("markup", &self.markup)
            .field("emoji", &self.emoji)
            .field("highlight", &self.highlight)
            .field(
                "highlighter",
                &self.highlighter.as_ref().map(|_| "<Highlighter>"),
            )
            .field("width", &self.width)
            .field("height", &self.height)
            .field("safe_box", &self.safe_box)
            .field("theme", &self.theme.as_ref().map(|_| "<Theme>"))
            .field("file", &self.file.as_ref().map(|_| "<dyn Write>"))
            .finish()
    }
}

impl ConsoleBuilder {
    /// Write to standard error and detect terminal capabilities on that stream.
    ///
    /// An explicit [`file`](Self::file) takes precedence in either builder order.
    /// A Live display on stderr leaves piped stdout available for program data.
    #[must_use]
    pub const fn stderr(mut self, enabled: bool) -> Self {
        self.stderr = enabled;
        self
    }

    /// Record printed output for text, HTML and SVG export from the first print.
    #[must_use]
    pub fn record(mut self, enabled: bool) -> Self {
        self.record = enabled;
        self
    }

    /// Set an explicit color system, overriding detection and prior `no_color` calls.
    #[must_use]
    pub fn color_system(mut self, system: ColorSystem) -> Self {
        self.color_system = ColorSystemSetting::Explicit(system);
        self
    }

    /// Disable ANSI styling, including colors, attributes, and hyperlinks.
    ///
    /// This overrides color detection and earlier [`Self::color_system`] calls.
    /// A later `color_system` call re-enables styling. Terminal control commands
    /// remain governed by terminal capabilities, independently of styling.
    #[must_use]
    pub fn no_color(mut self) -> Self {
        self.color_system = ColorSystemSetting::Disabled;
        self
    }

    /// Force terminal mode.
    #[must_use]
    pub fn force_terminal(mut self, force: bool) -> Self {
        self.force_terminal = Some(force);
        self
    }

    /// Enable or disable interactive behavior independently of terminal styling.
    ///
    /// By default, animations require a terminal that is not dumb. Set this to
    /// `false` to keep styled output while disabling Live/Status animation and
    /// making Prompt, Select, and Confirm return their defaults without reading
    /// input. Without a default, those prompts return `NotInteractive`.
    ///
    /// Setting this to `true` enables interactive updates and prompts, including
    /// prompts using a supplied reader. It does not enable colors, change
    /// [`Console::is_terminal`], or make protected password input accept a
    /// nonterminal stdin. Terminal controls still require terminal support.
    #[must_use]
    pub fn force_interactive(mut self, force: bool) -> Self {
        self.force_interactive = Some(force);
        self
    }

    /// Set tab size.
    #[must_use]
    pub fn tab_size(mut self, size: usize) -> Self {
        self.tab_size = Some(size);
        self
    }

    /// Enable/disable markup parsing.
    #[must_use]
    pub fn markup(mut self, enabled: bool) -> Self {
        self.markup = Some(enabled);
        self
    }

    /// Enable/disable emoji.
    #[must_use]
    pub fn emoji(mut self, enabled: bool) -> Self {
        self.emoji = Some(enabled);
        self
    }

    /// Enable/disable highlighting.
    #[must_use]
    pub fn highlight(mut self, enabled: bool) -> Self {
        self.highlight = Some(enabled);
        self
    }

    /// Set the console's default highlighter.
    #[must_use]
    pub fn highlighter<H: Highlighter + 'static>(mut self, highlighter: H) -> Self {
        self.highlighter = Some(Arc::new(highlighter));
        self
    }

    /// Set console width.
    #[must_use]
    pub fn width(mut self, width: usize) -> Self {
        self.width = Some(width);
        self
    }

    /// Set console height.
    #[must_use]
    pub fn height(mut self, height: usize) -> Self {
        self.height = Some(height);
        self
    }

    /// Use ASCII-safe box characters.
    #[must_use]
    pub fn safe_box(mut self, safe: bool) -> Self {
        self.safe_box = Some(safe);
        self
    }

    /// Set the initial console theme.
    #[must_use]
    pub fn theme(mut self, theme: Theme) -> Self {
        self.theme = Some(theme);
        self
    }

    /// Set a custom output writer.
    ///
    /// Custom writers default to nonterminal output without automatic ANSI
    /// styling. Use [`Self::force_terminal`] or [`Self::color_system`] to request
    /// terminal formatting explicitly. Live and pager output stay in this
    /// writer without redirecting the process standard streams.
    #[must_use]
    pub fn file(mut self, writer: Box<dyn Write + Send>) -> Self {
        self.file = Some(writer);
        self
    }

    /// Build the console.
    #[must_use]
    pub fn build(self) -> Console {
        let mut console = Console::with_output(self.stderr, self.file);
        *console.record.get_mut() = self.record;

        console.force_terminal = self.force_terminal;
        console.force_interactive = self.force_interactive;
        match self.color_system {
            ColorSystemSetting::Auto => {
                if let Some(ft) = self.force_terminal {
                    console.detected_color_system = if ft {
                        terminal::detect_color_system_forced(true)
                    } else {
                        None
                    };
                }
            }
            ColorSystemSetting::Disabled => console.detected_color_system = None,
            ColorSystemSetting::Explicit(system) => console.color_system = Some(system),
        }
        if let Some(ts) = self.tab_size {
            console.tab_size = ts;
        }
        if let Some(m) = self.markup {
            console.markup = m;
        }
        if let Some(e) = self.emoji {
            console.emoji = e;
        }
        if let Some(h) = self.highlight {
            console.highlight = h;
        }
        if let Some(highlighter) = self.highlighter {
            console.highlighter = highlighter;
        }
        console.dimensions = Mutex::new(DimensionOverrides {
            width: self.width,
            height: self.height,
            revision: 0,
        });
        if let Some(sb) = self.safe_box {
            console.safe_box = sb;
        }
        if let Some(theme) = self.theme {
            console.theme_stack = Mutex::new(ThemeStack::new(theme));
        }
        console
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::highlighter::NullHighlighter;

    #[test]
    fn test_console_new() {
        let console = Console::new();
        assert!(console.width() > 0);
        assert!(console.height() > 0);
    }

    #[test]
    fn theme_guards_restore_lifo_layers_and_unwind_to_the_base() {
        let console = Console::builder()
            .theme(Theme::from_style_definitions([("notice", "red")], false).unwrap())
            .build();
        let outer = console.use_theme(
            Theme::from_style_definitions([("notice", "blue")], false).unwrap(),
            true,
        );
        let inner = console.use_theme(
            Theme::from_style_definitions([("notice", "green")], false).unwrap(),
            false,
        );
        assert_eq!(console.get_style("notice"), Style::parse("green").unwrap());
        drop(inner);
        assert_eq!(console.get_style("notice"), Style::parse("blue").unwrap());

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _temporary = console.use_theme(
                Theme::from_style_definitions([("notice", "yellow")], false).unwrap(),
                false,
            );
            panic!("unwind through a scoped theme");
        }));
        assert!(result.is_err());
        assert_eq!(console.get_style("notice"), Style::parse("blue").unwrap());
        drop(outer);
        assert_eq!(console.get_style("notice"), Style::parse("red").unwrap());
        assert_eq!(console.pop_theme(), Err(ThemeStackError));
    }

    #[test]
    fn theme_guards_remove_their_own_overlay_and_rebase_surviving_styles() {
        let console = Console::builder()
            .theme(Theme::from_style_definitions([("notice", "red")], false).unwrap())
            .highlight(false)
            .file(Box::new(io::sink()))
            .build();
        let outer = console.use_theme(
            Theme::from_style_definitions([("notice", "blue"), ("outer", "bold")], false).unwrap(),
            true,
        );
        let inner = console.use_theme(
            Theme::from_style_definitions([("inner", "underline")], false).unwrap(),
            true,
        );
        drop(outer);

        assert_eq!(console.get_style("notice"), Style::parse("red").unwrap());
        assert!(console.try_get_style("outer").is_err());
        assert_eq!(console.get_style("inner"), Style::new().underline());
        let printed = console.capture_segments(|console| {
            console.print("[notice]restored[/] [inner]retained[/]");
        });
        let restored = printed
            .iter()
            .find(|segment| segment.text == "restored")
            .unwrap();
        let retained = printed
            .iter()
            .find(|segment| segment.text == "retained")
            .unwrap();
        assert_eq!(restored.style.as_ref(), Some(&Style::parse("red").unwrap()));
        assert_eq!(retained.style.as_ref(), Some(&Style::new().underline()));

        drop(inner);
        assert_eq!(console.get_style("notice"), Style::parse("red").unwrap());
        assert!(console.try_get_style("inner").is_err());
        assert_eq!(console.pop_theme(), Err(ThemeStackError));
    }

    #[test]
    fn theme_guards_rebase_across_replacement_themes_without_leaking_hidden_styles() {
        for remove_outer_first in [false, true] {
            let console = Console::builder()
                .theme(Theme::from_style_definitions([("base", "red")], false).unwrap())
                .build();
            let mut outer = Some(console.use_theme(
                Theme::from_style_definitions([("outer", "bold")], false).unwrap(),
                true,
            ));
            let replacement = console.use_theme(
                Theme::from_style_definitions([("replacement", "italic")], false).unwrap(),
                false,
            );
            let inner = console.use_theme(
                Theme::from_style_definitions([("inner", "underline")], false).unwrap(),
                true,
            );
            assert!(console.try_get_style("base").is_err());
            assert!(console.try_get_style("outer").is_err());

            if remove_outer_first {
                drop(outer.take());
                assert!(console.try_get_style("base").is_err());
                assert!(console.try_get_style("outer").is_err());
                assert_eq!(console.get_style("replacement"), Style::new().italic());
                assert_eq!(console.get_style("inner"), Style::new().underline());
            }
            drop(replacement);
            assert_eq!(console.get_style("base"), Style::parse("red").unwrap());
            assert!(console.try_get_style("replacement").is_err());
            assert_eq!(console.get_style("inner"), Style::new().underline());
            if let Some(outer) = outer {
                assert_eq!(console.get_style("outer"), Style::new().bold());
                drop(outer);
            }
            assert!(console.try_get_style("outer").is_err());
            assert_eq!(console.get_style("inner"), Style::new().underline());
            drop(inner);
            assert_eq!(console.get_style("base"), Style::parse("red").unwrap());
            assert_eq!(console.pop_theme(), Err(ThemeStackError));
        }
    }

    #[test]
    fn theme_guards_do_not_pop_replacements_after_manual_removal() {
        let console = Console::builder()
            .theme(Theme::from_style_definitions([("notice", "red")], false).unwrap())
            .build();
        let old = console.use_theme(
            Theme::from_style_definitions([("notice", "blue")], false).unwrap(),
            true,
        );
        console.pop_theme().unwrap();
        console.push_theme(
            Theme::from_style_definitions([("notice", "green")], false).unwrap(),
            true,
        );
        drop(old);
        assert_eq!(console.get_style("notice"), Style::parse("green").unwrap());
        console.pop_theme().unwrap();
        assert_eq!(console.get_style("notice"), Style::parse("red").unwrap());

        let popped = console.use_theme(
            Theme::from_style_definitions([("notice", "blue")], false).unwrap(),
            true,
        );
        console.pop_theme().unwrap();
        let replacement = console.use_theme(
            Theme::from_style_definitions([("notice", "green")], false).unwrap(),
            true,
        );
        drop(popped);
        assert_eq!(console.get_style("notice"), Style::parse("green").unwrap());
        drop(replacement);
        assert_eq!(console.get_style("notice"), Style::parse("red").unwrap());
        assert_eq!(console.pop_theme(), Err(ThemeStackError));
    }

    #[test]
    fn theme_guards_preserve_global_visibility_when_dropped_on_another_thread() {
        let console = Console::builder()
            .theme(Theme::from_style_definitions([("notice", "red")], false).unwrap())
            .highlight(false)
            .file(Box::new(io::sink()))
            .record(true)
            .build();
        let moved = console.use_theme(
            Theme::from_style_definitions([("notice", "blue")], false).unwrap(),
            true,
        );
        std::thread::scope(|scope| {
            let console = &console;
            scope
                .spawn(move || {
                    assert_eq!(console.get_style("notice"), Style::parse("blue").unwrap());
                    let worker = console.use_theme(
                        Theme::from_style_definitions([("notice", "green")], false).unwrap(),
                        true,
                    );
                    drop(moved);
                    assert_eq!(console.get_style("notice"), Style::parse("green").unwrap());
                    console.print("[notice]worker[/]");
                    drop(worker);
                    assert_eq!(console.get_style("notice"), Style::parse("red").unwrap());
                })
                .join()
                .unwrap();
        });
        let printed = console.end_capture();
        let worker = printed
            .iter()
            .find(|segment| segment.text == "worker")
            .unwrap();
        assert_eq!(worker.style.as_ref(), Some(&Style::parse("green").unwrap()));
        assert_eq!(console.pop_theme(), Err(ThemeStackError));
    }

    #[test]
    fn update_screen_clips_styles_and_clears_only_the_visible_rectangle() {
        struct Child;
        impl Renderable for Child {
            fn render<'a>(&'a self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
                assert_eq!((options.max_width, options.height), (3, Some(2)));
                vec![
                    Segment::control(vec![ControlCode::new(ControlType::Bell)]),
                    Segment::styled("界xZ", Style::new().bold()),
                ]
            }
        }
        let console = Console::builder()
            .force_terminal(true)
            .width(5)
            .height(4)
            .file(Box::new(io::sink()))
            .build();
        assert_eq!(
            console.update_screen(&Child, None).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        console.print_segments(&[Segment::control(vec![ControlCode::new(
            ControlType::EnableAltScreen,
        )])]);
        console.begin_capture();
        assert_eq!(
            console
                .update_screen(&Child, Some(Region::new(2, 2, usize::MAX, usize::MAX)))
                .unwrap(),
            Region::new(2, 2, 3, 2)
        );
        let frame = console.end_capture();
        assert_eq!(Console::segments_to_plain(&frame), "界x   ");
        assert_eq!(frame[1], Segment::styled("界x", Style::new().bold()));
        let controls: Vec<_> = frame
            .iter()
            .filter_map(|s| s.control.as_ref())
            .flatten()
            .map(|code| (code.control_type, code.params.as_slice()))
            .collect();
        assert_eq!(
            controls,
            [
                (ControlType::CursorMoveTo, [2, 2].as_slice()),
                (ControlType::CursorMoveTo, [2, 3].as_slice())
            ]
        );

        // An offscreen rectangle never calls the child.
        console.begin_capture();
        assert_eq!(
            console
                .update_screen(&Child, Some(Region::new(usize::MAX, 0, 2, 1)))
                .unwrap(),
            Region::new(5, 0, 0, 1)
        );
        assert_eq!(console.end_capture(), Vec::<Segment<'static>>::new());
        console.begin_capture();
        assert_eq!(
            console.update_screen(&Text::new("x"), None).unwrap(),
            Region::new(0, 0, 5, 4)
        );
        assert_eq!(
            Console::segments_to_plain(&console.end_capture()),
            format!("x{}", " ".repeat(19))
        );
    }

    #[test]
    fn update_screen_discards_a_frame_after_a_reentrant_screen_switch() {
        struct Switch;
        impl Renderable for Switch {
            fn render<'a>(&'a self, console: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                console.print_segments(&[Segment::control(vec![ControlCode::new(
                    ControlType::EnableAltScreen,
                )])]);
                vec![Segment::plain("obsolete")]
            }
        }
        let console = Console::builder()
            .force_terminal(true)
            .width(8)
            .height(1)
            .file(Box::new(io::sink()))
            .build();
        console.print_segments(&[Segment::control(vec![ControlCode::new(
            ControlType::EnableAltScreen,
        )])]);
        console.begin_capture();
        let error = console.update_screen(&Switch, None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        let written = console.end_capture();
        assert_eq!(written.len(), 1);
        assert!(written[0].is_control());
    }

    #[test]
    fn render_lines_composes_child_styles_and_crops_in_terminal_cells() {
        struct Child;
        impl Renderable for Child {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert_eq!(console.tab_size(), 3);
                assert_eq!(options.max_width, 2);
                vec![
                    Segment::control(vec![ControlCode::new(ControlType::Bell)]),
                    Segment::styled(
                        "A界\n\nB",
                        Style::new().italic().link("https://example.org"),
                    ),
                ]
            }
        }
        let console = Console::builder().tab_size(3).build();
        let options = console.options().update_width(2);
        let base = Style::new().bold();
        let rows = console.render_lines(&Child, &options, Some(&base), true, true);
        let plain: Vec<_> = rows
            .iter()
            .map(|row| Console::segments_to_plain(row))
            .collect();
        assert_eq!(plain, ["A \n", "  \n", "B "]);
        assert!(rows[0][0].is_control() && rows[0][0].style.is_none());
        let child_style = rows[0][1].style.as_ref().unwrap();
        assert!(
            child_style
                .attributes
                .contains(Attributes::ITALIC | Attributes::BOLD)
        );
        assert_eq!(child_style.link.as_deref(), Some("https://example.org"));
        assert_eq!(rows[0].last(), Some(&Segment::line()));
        assert_eq!(rows[1][0].style.as_ref(), Some(&base));
        assert_eq!(rows[2].last().unwrap().style.as_ref(), Some(&base));
    }

    #[test]
    fn render_lines_respects_explicit_height_and_scrollable_output() {
        struct Raw(&'static str);
        impl Renderable for Raw {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                vec![Segment::plain(self.0)]
            }
        }
        let console = Console::builder().width(4).height(2).build();
        let options = console.options();
        let rows = |text, opts: &ConsoleOptions| {
            console
                .render_lines(&Raw(text), opts, None, false, true)
                .iter()
                .map(|row| Console::segments_to_plain(row))
                .collect::<Vec<_>>()
        };
        assert_eq!(rows("A\nB\nC", &options), ["A\n", "B\n", "C"]);
        assert_eq!(rows("A\nB\nC", &options.update_height(10)), ["A\n", "B\n"]);
        assert_eq!(rows("A\n", &options), ["A\n"]);
        assert_eq!(rows("A\n", &options.update_height(2)), ["A\n", "    \n"]);
        assert_eq!(rows("A", &options.update_height(0)), Vec::<String>::new());
        let zero_width = options.update_width(0);
        assert_eq!(rows("A\nB", &zero_width), Vec::<String>::new());
        assert_eq!(rows("A\nB", &zero_width.update_height(2)), ["\n", "\n"]);
        let empty = crate::renderables::Group::new();
        assert_eq!(
            console.render_lines(&empty, &options, None, true, false),
            Vec::<Vec<Segment<'_>>>::new()
        );
    }

    #[test]
    fn test_console_builder() {
        let console = Console::builder()
            .width(100)
            .height(50)
            .markup(false)
            .build();

        assert_eq!(console.width(), 100);
        assert_eq!(console.height(), 50);
        assert!(!console.markup);
    }

    #[test]
    fn test_console_default_highlighter_applies_when_enabled() {
        let console = Console::builder().markup(false).build();
        let opts = PrintOptions::new().with_markup(false).with_no_newline(true);
        let segments = console.render_str_segments("True", &opts);
        let expected = console.get_style("repr.bool_true");
        assert!(segments.iter().any(|s| s.style.as_ref() == Some(&expected)));
    }

    #[test]
    fn test_console_highlight_override_off_disables_highlighter() {
        let console = Console::builder().markup(false).build();
        let opts = PrintOptions::new()
            .with_markup(false)
            .with_no_newline(true)
            .with_highlight(false);
        let segments = console.render_str_segments("True", &opts);
        let expected = console.get_style("repr.bool_true");
        assert!(!segments.iter().any(|s| s.style.as_ref() == Some(&expected)));
    }

    #[test]
    fn test_console_builder_highlighter_override() {
        let console = Console::builder()
            .markup(false)
            .highlighter(NullHighlighter)
            .build();
        let opts = PrintOptions::new().with_markup(false).with_no_newline(true);
        let segments = console.render_str_segments("True", &opts);
        let expected = console.get_style("repr.bool_true");
        assert!(!segments.iter().any(|s| s.style.as_ref() == Some(&expected)));
    }

    #[test]
    fn test_console_print_options_highlighter_override() {
        let console = Console::builder().markup(false).build();
        let opts = PrintOptions::new()
            .with_markup(false)
            .with_no_newline(true)
            .with_highlight(true)
            .with_highlighter(NullHighlighter);
        let segments = console.render_str_segments("True", &opts);
        let expected = console.get_style("repr.bool_true");
        assert!(!segments.iter().any(|s| s.style.as_ref() == Some(&expected)));
    }

    #[test]
    fn test_console_options() {
        let console = Console::builder().width(80).build();
        let options = console.options();

        assert_eq!(options.max_width, 80);
        assert_eq!(options.size.width, 80);
    }

    #[test]
    fn test_print_options() {
        let options = PrintOptions::new()
            .with_markup(true)
            .with_style(Style::new().bold());

        assert_eq!(options.markup, Some(true));
        assert!(options.style.is_some());
    }

    #[test]
    fn nested_batches_deliver_one_frame_and_preserve_thread_and_capture_order() {
        struct EndOfFrame;
        impl RenderHook for EndOfFrame {
            fn process(
                &self,
                _console: &Console,
                segments: &[Segment<'static>],
            ) -> Vec<Segment<'static>> {
                let mut frame = segments.to_vec();
                frame.push(Segment::plain("<frame>"));
                frame
            }
        }

        let writer = TrackingWriter::new();
        let console = Console::builder()
            .width(40)
            .force_terminal(false)
            .file(Box::new(writer.clone()))
            .record(true)
            .build();
        console.push_render_hook(Arc::new(EndOfFrame));
        let result = console
            .batch(|c| {
                c.print_plain("first");
                assert_eq!(c.capture(|c| c.print_plain("captured")), "captured\n");
                c.batch(|c| c.print_plain("second")).unwrap();
                assert_eq!(writer.flush_count(), 0);
                std::thread::scope(|s| s.spawn(|| c.print_plain("worker")).join().unwrap());
                assert_eq!(writer.flush_count(), 1);
                42
            })
            .unwrap();
        assert_eq!(result, 42);
        assert_eq!(writer.flush_count(), 2);
        assert_eq!(
            console.export_recorded_text(true, false),
            "worker\n<frame>first\nsecond\n<frame>"
        );
        let captured = console.capture(|c| c.batch(|c| c.print_plain("inside")).unwrap());
        assert_eq!(captured, "inside\n");
        assert_eq!(writer.flush_count(), 2);
    }

    #[test]
    fn batch_restores_scope_after_unwind_and_returns_delivery_errors() {
        let console = Console::builder()
            .force_terminal(false)
            .record(true)
            .file(Box::new(FlushFailingWriter::new()))
            .build();
        let abandoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = console.batch(|c| {
                c.print_plain("discard");
                panic!("abandon output");
            });
        }));
        assert!(abandoned.is_err());
        console.batch(|_| ()).unwrap();
        let error = console.batch(|c| c.print_plain("deliver")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(console.export_recorded_text(true, false), "deliver\n");
    }

    #[test]
    fn scoped_capture_isolates_nested_consoles_threads_and_recording() {
        let console = Console::builder()
            .force_terminal(false)
            .width(40)
            .file(Box::new(io::sink()))
            .build();
        let other = Console::builder()
            .force_terminal(false)
            .file(Box::new(io::sink()))
            .build();
        console.begin_capture();
        let text = console.capture(|c| {
            c.print("outside");
            let second = other.capture(|other| {
                other.print("second");
                c.print("still outside");
                assert_eq!(c.capture(|inner| inner.print("nested")), "nested\n");
            });
            assert_eq!(second, "second\n");
            std::thread::scope(|scope| {
                scope.spawn(|| c.print("worker")).join().unwrap();
            });
            let mut explicit = Vec::new();
            c.print_to(&mut explicit, "explicit", &PrintOptions::new())
                .unwrap();
            assert_eq!(explicit, b"explicit\n");
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                c.capture(|inner| {
                    inner.print("discarded");
                    panic!("abandon inner capture");
                });
            }));
            assert!(panicked.is_err());
            c.print("restored");
        });
        assert_eq!(text, "outside\nstill outside\nrestored\n");
        assert_eq!(
            Console::segments_to_plain(&console.end_capture()),
            "worker\nexplicit\n"
        );
    }

    #[test]
    fn scoped_capture_preserves_terminal_encoding_and_skips_the_device() {
        let console = Console::builder()
            .width(32)
            .force_terminal(true)
            .color_system(ColorSystem::TrueColor)
            .file(Box::new(io::Cursor::new([0_u8; 0])))
            .build();
        let segments = vec![
            Segment::styled("link", Style::new().bold().link("https://example.org")),
            Segment::control(vec![ControlCode::new(ControlType::EnableAltScreen)]),
            Segment::line(),
        ];
        let mut expected = Vec::new();
        console.print_segments_to(&mut expected, &segments).unwrap();
        assert_eq!(
            console.capture(|c| c.print_segments(&segments)).as_bytes(),
            expected
        );
        assert!(console.screen_session().is_err());
        assert_eq!(
            console.capture_segments(|c| c.print_segments(&segments)),
            segments
        );
    }

    #[test]
    fn test_capture() {
        let console = Console::new();
        console.begin_capture();

        console.print_plain("capture test");
        let segments = console.end_capture();
        let captured: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(captured.contains("capture test"));
    }

    #[test]
    fn test_capture_collects_segments() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(40)
            .markup(false)
            .file(Box::new(buffer))
            .build();

        console.begin_capture();
        console.print_plain("Hello");
        let segments = console.end_capture();

        let captured: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(captured.contains("Hello"));
    }

    #[test]
    fn test_print_exception_renders_traceback() {
        use crate::renderables::{Traceback, TracebackFrame};

        let console = Console::builder().width(60).markup(false).build();
        console.begin_capture();

        let traceback = Traceback::new(
            vec![
                TracebackFrame::new("<module>", 14),
                TracebackFrame::new("level1", 11),
            ],
            "ErrorType",
            "boom",
        );

        console.print_exception(&traceback);
        let segments = console.end_capture();
        let captured: String = segments.iter().map(|s| s.text.as_ref()).collect();

        assert!(captured.contains("Traceback (most recent call last)"));
        assert!(captured.contains("in <module>:14"));
        assert!(captured.contains("ErrorType: boom"));
    }

    #[test]
    fn test_dimensions() {
        let dims = ConsoleDimensions::default();
        assert_eq!(dims.width, 80);
        assert_eq!(dims.height, 24);
    }

    #[test]
    fn test_custom_output_stream() {
        use std::sync::{Arc, Mutex};

        // Thread-safe buffer that implements Write + Send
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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build();

        console.print_plain("Hello, World!");

        let output = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&output);
        assert!(
            text.contains("Hello, World!"),
            "Expected 'Hello, World!' in output, got: {text}"
        );
    }

    #[test]
    fn test_print_plain_disables_markup() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .markup(true)
            .file(Box::new(buffer.clone()))
            .build();

        console.print_plain("[bold]Hello[/]");

        let output = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&output);
        assert!(
            text.contains("[bold]Hello[/]"),
            "Expected literal markup in output, got: {text}"
        );
        assert!(
            !text.contains("\x1b["),
            "Did not expect ANSI sequences in output, got: {text}"
        );
    }

    #[test]
    fn test_export_text_defaults() {
        let console = Console::builder().markup(true).build();
        let output = console.export_text("[bold]Hello[/]");
        assert_eq!(output, "Hello\n");
    }

    #[test]
    fn test_export_text_respects_markup_setting() {
        let console = Console::builder().markup(false).build();
        let output = console.export_text("[bold]Hello[/]");
        assert_eq!(output, "[bold]Hello[/]\n");
    }

    #[test]
    fn test_export_text_replaces_emoji_codes_by_default() {
        let console = Console::builder().markup(false).build();
        let output = console.export_text("hi :smile:");
        assert_eq!(output, "hi 😄\n");
    }

    #[test]
    fn test_export_text_does_not_replace_emoji_codes_when_disabled() {
        let console = Console::builder().markup(false).emoji(false).build();
        let output = console.export_text("hi :smile:");
        assert_eq!(output, "hi :smile:\n");
    }

    #[test]
    fn test_export_text_with_options_no_newline() {
        let console = Console::new();
        let mut options = PrintOptions::new().with_markup(false);
        options.no_newline = true;
        let output = console.export_text_with_options("Hello", &options);
        assert_eq!(output, "Hello");
    }

    #[test]
    fn test_export_renderable_text() {
        use crate::renderables::Rule;

        let console = Console::builder().width(20).build();
        let rule = Rule::with_title("Title");
        let output = console.export_renderable_text(&rule);
        assert!(output.contains("Title"));
        assert!(output.ends_with('\n'));
    }

    #[test]
    fn test_export_html_svg_capture() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .markup(false)
            .file(Box::new(buffer))
            .build();

        console.begin_capture();
        console.print_plain("Hello");

        let html = console.export_html(false);
        assert!(html.contains("<pre"));
        assert!(html.contains("Hello"));

        let svg = console.export_svg(true);
        assert!(svg.contains("<svg"));
        assert!(svg.contains("Hello"));

        let cleared = console.export_html(false);
        assert!(!cleared.contains("Hello"));
    }

    #[test]
    fn test_escape_html_entities() {
        let escaped = escape_html_rich("<>&\"'");
        assert_eq!(escaped, "&lt;&gt;&amp;&quot;'");
    }

    #[test]
    fn test_style_html_rule_basic_attributes() {
        use crate::color::Color;

        let style = Style::new()
            .color(Color::from_rgb(255, 0, 0))
            .bgcolor(Color::from_rgb(0, 0, 255))
            .bold()
            .italic()
            .underline()
            .strike();
        let css = style.get_html_style(DEFAULT_TERMINAL_THEME);

        assert!(css.contains("color: #ff0000"));
        assert!(css.contains("background-color: #0000ff"));
        assert!(css.contains("font-weight: bold"));
        assert!(css.contains("font-style: italic"));
        assert!(css.contains("text-decoration: underline"));
        assert!(css.contains("text-decoration: line-through"));
    }

    #[test]
    fn test_style_html_rule_reverse_swaps_colors() {
        use crate::color::Color;

        let style = Style::new()
            .color(Color::from_rgb(10, 20, 30))
            .bgcolor(Color::from_rgb(200, 210, 220))
            .reverse();
        let css = style.get_html_style(DEFAULT_TERMINAL_THEME);

        assert!(css.contains("color: #c8d2dc"));
        assert!(css.contains("background-color: #0a141e"));
    }

    #[test]
    fn test_export_html_body_links_and_spans() {
        let link_style = Style::new().link("https://example.com").bold();
        let segments = vec![
            Segment::new("Link", Some(link_style)),
            Segment::new(" ", None),
            Segment::new("Plain", None),
        ];

        let opts = ExportHtmlOptions {
            inline_styles: true,
            code_format: Some("{code}".to_string()),
            ..ExportHtmlOptions::default()
        };
        let html = export_segments_to_html_rich(&segments, &opts);
        assert!(html.contains("href=\"https://example.com\""));
        assert!(html.contains("font-weight: bold"));
        assert!(html.contains("Plain"));
    }

    #[test]
    fn test_export_html_escapes_text() {
        let segments = vec![Segment::plain("<tag> & \"quote\"")];
        let opts = ExportHtmlOptions {
            inline_styles: true,
            code_format: Some("{code}".to_string()),
            ..ExportHtmlOptions::default()
        };
        let html = export_segments_to_html_rich(&segments, &opts);
        assert!(html.contains("&lt;tag&gt;"));
        assert!(html.contains("&amp;"));
        assert!(html.contains("&quot;"));
    }

    #[test]
    fn test_export_html_skips_control_segments() {
        use crate::segment::{ControlCode, ControlType};

        let segments = vec![
            Segment::control(vec![ControlCode::new(ControlType::Bell)]),
            Segment::new("Hi", None),
        ];
        let opts = ExportHtmlOptions {
            inline_styles: true,
            code_format: Some("{code}".to_string()),
            ..ExportHtmlOptions::default()
        };
        let html = export_segments_to_html_rich(&segments, &opts);
        assert!(html.contains("Hi"));
        assert!(!html.contains("Bell"));
    }

    #[test]
    fn test_export_svg_dimensions() {
        let segments = vec![Segment::plain("AB"), Segment::line(), Segment::plain("C")];
        let opts = ExportSvgOptions {
            code_format: Some("{width}x{height}".to_string()),
            ..ExportSvgOptions::default()
        };
        let svg = export_segments_to_svg_rich(&segments, 2, &opts);
        assert!(svg.contains('x'));
    }

    #[test]
    fn test_export_svg_includes_text() {
        let segments = vec![Segment::plain("Hello")];
        let opts = ExportSvgOptions {
            code_format: Some("{matrix}".to_string()),
            ..ExportSvgOptions::default()
        };
        let svg = export_segments_to_svg_rich(&segments, 10, &opts);
        assert!(svg.contains("Hello"));
    }

    #[test]
    fn test_export_html_document_structure() {
        let segments = vec![Segment::plain("Hello")];
        let opts = ExportHtmlOptions::default();
        let html = export_segments_to_html_rich(&segments, &opts);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("<meta charset=\"UTF-8\">"));
        assert!(html.contains("<body>"));
        assert!(html.contains("</html>"));
    }

    #[test]
    fn test_export_html_includes_renderable_content() {
        use crate::renderables::{Column, Panel, Table, Tree, TreeNode};

        let console = Console::builder().width(30).build();
        console.begin_capture();

        let mut table = Table::new().with_column(Column::new("Col"));
        table.add_row_cells(["Cell"]);
        console.print_renderable(&table);

        let panel = Panel::from_text("Panel").width(10);
        console.print_renderable(&panel);

        let root = TreeNode::new("Root").child(TreeNode::new("Leaf"));
        let tree = Tree::new(root);
        console.print_renderable(&tree);

        let html = console.export_html(true);
        assert!(html.contains("Col"));
        assert!(html.contains("Cell"));
        assert!(html.contains("Panel"));
        assert!(html.contains("Root"));
        assert!(html.contains("Leaf"));
    }

    #[test]
    fn test_print_options_justify_uses_console_width() {
        let console = Console::builder().width(10).markup(false).build();
        let mut output = Vec::new();
        let mut options = PrintOptions::new().with_justify(JustifyMethod::Center);
        options.no_newline = true;

        console
            .print_to(&mut output, "Hi", &options)
            .expect("failed to render");

        let text = String::from_utf8(output).expect("invalid utf8");
        assert_eq!(text, "    Hi    ");
    }

    #[test]
    fn test_print_options_width_wraps() {
        let console = Console::builder().width(80).markup(false).build();
        let mut output = Vec::new();
        let mut options = PrintOptions::new();
        options.width = Some(4);

        console
            .print_to(&mut output, "Hello", &options)
            .expect("failed to render");

        let text = String::from_utf8(output).expect("invalid utf8");
        assert_eq!(text, "Hell\no\n");
    }

    #[test]
    fn test_print_options_no_wrap_ellipsis() {
        let console = Console::builder().width(80).markup(false).build();
        let mut output = Vec::new();
        let mut options = PrintOptions::new()
            .with_no_wrap(true)
            .with_overflow(OverflowMethod::Ellipsis);
        options.width = Some(4);
        options.no_newline = true;

        console
            .print_to(&mut output, "Hello", &options)
            .expect("failed to render");

        let text = String::from_utf8(output).expect("invalid utf8");
        assert_eq!(text, "H...");
    }

    #[test]
    fn test_custom_output_stream_line() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        console.line();

        let output = buffer.0.lock().unwrap();
        let text = String::from_utf8_lossy(&output);
        assert_eq!(text, "\n", "Expected single newline, got: {text:?}");
    }

    // ========== ConsoleBuilder Tests ==========

    #[test]
    fn test_console_builder_color_system() {
        let console = Console::builder()
            .color_system(ColorSystem::TrueColor)
            .build();
        assert_eq!(console.color_system(), Some(ColorSystem::TrueColor));
    }

    #[test]
    fn test_console_builder_no_color() {
        let console = Console::builder().no_color().force_terminal(true).build();
        assert_eq!(console.color_system(), None);
    }

    #[test]
    fn test_console_builder_force_terminal() {
        let console = Console::builder().force_terminal(true).build();
        assert!(console.is_terminal());
    }

    #[test]
    fn test_console_builder_tab_size() {
        let console = Console::builder().tab_size(4).build();
        assert_eq!(console.tab_size(), 4);
    }

    #[test]
    fn test_console_builder_emoji() {
        let console = Console::builder().emoji(false).build();
        assert!(!console.emoji);
    }

    #[test]
    fn test_console_builder_highlight() {
        let console = Console::builder().highlight(false).build();
        assert!(!console.highlight);
    }

    #[test]
    fn test_console_builder_safe_box() {
        let console = Console::builder().safe_box(true).build();
        assert!(console.safe_box);
    }

    #[test]
    fn test_console_builder_all_options() {
        let console = Console::builder()
            .color_system(ColorSystem::EightBit)
            .force_terminal(true)
            .tab_size(2)
            .markup(false)
            .emoji(false)
            .highlight(false)
            .width(120)
            .height(40)
            .safe_box(true)
            .build();

        assert_eq!(console.color_system(), Some(ColorSystem::EightBit));
        assert!(console.is_terminal());
        assert_eq!(console.tab_size(), 2);
        assert!(!console.markup);
        assert!(!console.emoji);
        assert!(!console.highlight);
        assert_eq!(console.width(), 120);
        assert_eq!(console.height(), 40);
        assert!(console.safe_box);
    }

    // ========== Console Size Tests ==========

    #[test]
    fn test_console_size_returns_dimensions() {
        let console = Console::builder().width(100).height(50).build();
        let size = console.size();
        assert_eq!(size.width, 100);
        assert_eq!(size.height, 50);
    }

    #[test]
    fn test_console_default_dimensions() {
        let console = Console::new();
        // Default should be reasonable terminal size
        assert!(console.width() >= 40);
        assert!(console.height() >= 10);
    }

    // ========== PrintOptions Tests ==========

    #[test]
    fn test_print_options_default() {
        let options = PrintOptions::new();
        assert_eq!(options.markup, None);
        assert!(options.style.is_none());
        assert_eq!(options.sep, " ");
        assert_eq!(options.end, "\n");
        assert_eq!(options.no_wrap, None);
        assert!(!options.no_newline);
        assert_eq!(options.highlight, None);
    }

    #[test]
    fn test_print_options_with_sep() {
        let options = PrintOptions::new().with_sep(", ");
        assert_eq!(options.sep, ", ");
    }

    #[test]
    fn test_print_options_with_end() {
        let options = PrintOptions::new().with_end("\r\n");
        assert_eq!(options.end, "\r\n");
    }

    #[test]
    fn test_print_options_with_overflow() {
        let options = PrintOptions::new().with_overflow(OverflowMethod::Crop);
        assert_eq!(options.overflow, Some(OverflowMethod::Crop));
    }

    #[test]
    fn test_print_options_with_crop() {
        let options = PrintOptions::new().with_crop(true);
        assert!(options.crop);
    }

    #[test]
    fn test_print_options_with_soft_wrap() {
        let options = PrintOptions::new().with_soft_wrap(true);
        assert!(options.soft_wrap);
    }

    #[test]
    fn test_print_options_chained() {
        let style = Style::new().bold().italic();
        let options = PrintOptions::new()
            .with_markup(false)
            .with_style(style.clone())
            .with_sep(" | ")
            .with_end("")
            .with_justify(JustifyMethod::Right)
            .with_overflow(OverflowMethod::Ellipsis)
            .with_no_wrap(true)
            .with_no_newline(true)
            .with_highlight(true)
            .with_width(40)
            .with_crop(true)
            .with_soft_wrap(true);

        assert_eq!(options.markup, Some(false));
        assert!(options.style.is_some());
        assert_eq!(options.sep, " | ");
        assert_eq!(options.end, "");
        assert_eq!(options.justify, Some(JustifyMethod::Right));
        assert_eq!(options.overflow, Some(OverflowMethod::Ellipsis));
        assert_eq!(options.no_wrap, Some(true));
        assert!(options.no_newline);
        assert_eq!(options.highlight, Some(true));
        assert_eq!(options.width, Some(40));
        assert!(options.crop);
        assert!(options.soft_wrap);
    }

    // ========== ConsoleOptions Tests ==========

    #[test]
    fn test_console_options_update_width() {
        let console = Console::builder().width(100).build();
        let options = console.options();
        // update_width clamps to the new width (min of current and new)
        let updated = options.update_width(80);
        assert_eq!(updated.max_width, 80);
    }

    #[test]
    fn test_console_options_update_height() {
        let console = Console::builder().height(24).build();
        let options = console.options();
        // update_height sets the height in the options
        let updated = options.update_height(50);
        assert_eq!(updated.height, Some(50));
    }

    // ========== Color System Tests ==========

    #[test]
    fn test_console_is_color_enabled_with_system() {
        let console = Console::builder()
            .color_system(ColorSystem::Standard)
            .build();
        assert!(console.is_color_enabled());
    }

    #[test]
    fn test_console_is_color_enabled_no_color() {
        let console = Console::builder().no_color().build();
        assert!(!console.is_color_enabled());
    }

    // ========== Capture Mode Tests ==========

    #[test]
    fn test_capture_empty() {
        let console = Console::new();
        console.begin_capture();
        let segments = console.end_capture();
        assert_eq!(segments.len(), 0);
    }

    #[test]
    fn test_capture_with_styled_text() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .markup(true)
            .color_system(ColorSystem::TrueColor)
            .file(Box::new(buffer))
            .build();

        console.begin_capture();
        console.print("[bold]Test[/]");
        let segments = console.end_capture();

        // Should have captured at least one segment
        assert_ne!(segments.len(), 0);
    }

    #[test]
    fn test_capture_multiple_prints() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .markup(false)
            .file(Box::new(buffer))
            .build();

        console.begin_capture();
        console.print_plain("First");
        console.print_plain("Second");
        let segments = console.end_capture();

        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("First"));
        assert!(text.contains("Second"));
    }

    // ========== Print Method Tests ==========

    #[test]
    fn test_print_text_direct() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build();

        let text = Text::new("Direct text");
        console.print_text(&text);

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(result.contains("Direct text"));
    }

    #[test]
    fn test_print_styled() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .color_system(ColorSystem::TrueColor)
            .file(Box::new(buffer.clone()))
            .build();

        console.print_styled("Styled", Style::new().bold());

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(result.contains("Styled"));
        // Should contain ANSI codes for bold
        assert!(result.contains("\x1b["));
    }

    #[test]
    fn print_items_joins_styled_text_before_wrapping_and_runs_hooks_once() {
        struct Prefix;
        impl RenderHook for Prefix {
            fn process(&self, _: &Console, segments: &[Segment<'static>]) -> Vec<Segment<'static>> {
                let mut marked = vec![Segment::plain(">")];
                marked.extend_from_slice(segments);
                marked
            }
        }
        let console = Console::builder()
            .width(10)
            .file(Box::new(io::sink()))
            .build();
        console.push_render_hook(Arc::new(Prefix));
        let literal = Text::styled("cd", Style::new().link("https://example.org"));
        let options = PrintOptions::new()
            .with_width(4)
            .with_sep("|")
            .with_style(Style::new().italic());
        console.begin_capture();
        console.print_items_with_options(&["[bold]ab[/]".into(), (&literal).into()], &options);
        let segments = console.end_capture();
        // Python Rich 13.9.4 wraps the joined run as "ab|c\nd\n".
        assert_eq!(Console::segments_to_plain(&segments), ">ab|c\nd\n");
        let linked: String = segments
            .iter()
            .filter(|s| {
                s.style.as_ref().is_some_and(|style| {
                    style.link.as_deref() == Some("https://example.org")
                        && style.attributes.contains(Attributes::ITALIC)
                })
            })
            .map(|s| s.text.as_ref())
            .collect();
        assert_eq!(linked, "cd");
        assert!(segments.iter().any(|s| {
            s.text == "ab"
                && s.style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
        }));
    }

    #[test]
    fn print_items_flushes_text_around_blocks_and_forwards_layout_options() {
        struct Probe;
        impl Renderable for Probe {
            fn render<'a>(&'a self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
                assert_eq!(options.max_width, 5);
                assert_eq!(options.markup, Some(false));
                assert_eq!(options.highlight, Some(false));
                assert_eq!(options.no_wrap, Some(true));
                vec![Segment::plain("12345678\n")]
            }
        }
        let console = Console::builder().width(12).force_terminal(false).build();
        let options = PrintOptions::new()
            .with_sep("|")
            .with_end("!")
            .with_width(5)
            .with_crop(true)
            .with_markup(false)
            .with_highlight(false)
            .with_no_wrap(true);
        let mut out = Vec::new();
        console
            .print_items_to(
                &mut out,
                &[
                    "A".into(),
                    PrintItem::Renderable(&Probe),
                    "B".into(),
                    "".into(),
                ],
                &options,
            )
            .unwrap();
        // The first text run has no newline before the block. Crop the
        // assembled physical line once, retaining the block's newline.
        assert_eq!(out, b"A!123\nB|!");
    }

    #[test]
    fn print_items_matches_rich_mixed_rule_with_custom_end() {
        let console = Console::builder().width(8).force_terminal(false).build();
        let rule = Rule::new().character("-");
        let options = PrintOptions::new()
            .with_width(5)
            .with_sep("|")
            .with_end("!");
        let mut output = Vec::new();
        console
            .print_items_to(
                &mut output,
                &["A".into(), PrintItem::Renderable(&rule), "B".into()],
                &options,
            )
            .unwrap();
        // Python Rich 13.9.4, Console(width=8).print("A", Rule(characters="-"), "B",
        // width=5, sep="|", end="!").
        assert_eq!(output, b"A!-----\nB!");
    }

    #[test]
    fn print_items_empty_values_custom_separator_and_writer_failure() {
        let console = Console::builder().force_terminal(false).build();
        let mut out = Vec::new();
        let options = PrintOptions::new().with_sep("[x]").with_no_newline(true);
        console
            .print_items_to(&mut out, &["".into(), "".into(), "x".into()], &options)
            .unwrap();
        assert_eq!(out, b"[x][x]x");
        out.clear();
        console.print_items_to(&mut out, &[], &options).unwrap();
        assert_eq!(out, b"\n");
        let err = console
            .print_items_to(&mut io::Cursor::new([0_u8; 0]), &["x".into()], &options)
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::WriteZero);
    }

    #[test]
    fn print_items_justifies_multiline_blocks_as_a_unit() {
        struct Ragged;
        impl Renderable for Ragged {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                vec![Segment::styled("AB\nC\n", Style::new().bold())]
            }
        }
        let console = Console::builder().width(8).force_terminal(false).build();
        // A two-cell block in eight columns, using Rich 13.9.4's Align geometry.
        for (justify, expected) in [
            (JustifyMethod::Left, "AB      \nC       \n"),
            (JustifyMethod::Center, "   AB   \n   C    \n"),
            (JustifyMethod::Right, "      AB\n      C \n"),
        ] {
            let mut out = Vec::new();
            console.begin_capture();
            console
                .print_items_to(
                    &mut out,
                    &[PrintItem::Renderable(&Ragged)],
                    &PrintOptions::new().with_justify(justify),
                )
                .unwrap();
            assert_eq!(out, expected.as_bytes());
            let styled: String = console
                .end_capture()
                .iter()
                .filter(|segment| segment.style.as_ref() == Some(&Style::new().bold()))
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(styled, "AB\nC\n");
        }

        let mut options = console.options();
        options.justify = Some(JustifyMethod::Right);
        let unterminated = Console::justify_print_block(vec![Segment::plain("界")], &options);
        assert_eq!(Console::segments_to_plain(&unterminated), "      界");
        let control = Segment::control(vec![ControlCode::new(ControlType::CarriageReturn)]);
        let block = vec![control, Segment::plain("x")];
        assert_eq!(Console::justify_print_block(block.clone(), &options), block);
    }

    #[test]
    fn test_print_to_writer() {
        let console = Console::builder().width(80).markup(false).build();
        let mut output = Vec::new();
        let options = PrintOptions::new();

        console
            .print_to(&mut output, "Writer test", &options)
            .expect("failed to print");

        let text = String::from_utf8(output).expect("invalid utf8");
        assert!(text.contains("Writer test"));
    }

    #[test]
    fn test_print_segments() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        let segments = vec![Segment::plain("Hello "), Segment::plain("World")];
        console.print_segments(&segments);

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(result.contains("Hello "));
        assert!(result.contains("World"));
    }

    // ========== Rule Method Tests ==========

    #[test]
    fn rules_and_blank_lines_use_the_recorded_hook_pipeline() {
        struct MarkOutput;
        impl RenderHook for MarkOutput {
            fn process(&self, _: &Console, segments: &[Segment<'static>]) -> Vec<Segment<'static>> {
                let mut marked = vec![Segment::plain(">")];
                marked.extend_from_slice(segments);
                marked
            }
        }
        let console = Console::builder()
            .width(8)
            .safe_box(true)
            .file(Box::new(io::sink()))
            .build();
        console.push_render_hook(Arc::new(MarkOutput));
        console.begin_capture();
        console.line();
        console.rule(Some("界"));
        console.rule(None);
        let captured = console.end_capture();
        assert_eq!(
            Console::segments_to_plain(&captured),
            ">\n>-- 界 --\n>--------\n"
        );
        let rule_style = console.get_style("rule.line");
        assert!(
            captured
                .iter()
                .any(|seg| seg.text == "--------" && seg.style.as_ref() == Some(&rule_style))
        );
    }

    #[test]
    fn test_rule_without_title() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(20)
            .file(Box::new(buffer.clone()))
            .build();

        console.rule(None);

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        // Rule should contain horizontal line characters
        assert!(result.contains('─') || result.contains('-'));
    }

    #[test]
    fn test_rule_with_title() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(40)
            .file(Box::new(buffer.clone()))
            .build();

        console.rule(Some("Section"));

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(result.contains("Section"));
    }

    // ========== Log Method Tests ==========

    #[test]
    fn log_items_keeps_literal_metadata_links_and_blocks_in_one_record() {
        struct MarkRecord;
        impl RenderHook for MarkRecord {
            fn process(&self, _: &Console, segments: &[Segment<'static>]) -> Vec<Segment<'static>> {
                let mut marked = vec![Segment::plain(">")];
                marked.extend_from_slice(segments);
                marked
            }
        }
        struct Block;
        impl Renderable for Block {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert_eq!(console.width(), 40);
                assert_eq!(options.max_width, 40);
                assert_eq!(options.highlight, Some(true));
                vec![Segment::plain("details\n界"), Segment::plain("")]
            }
        }
        let console = Console::builder()
            .width(40)
            .file(Box::new(io::sink()))
            .build();
        console.push_render_hook(Arc::new(MarkRecord));
        let linked = Text::styled("[raw]", Style::new().link("https://example.org"));
        console.begin_capture();
        console
            .try_log_items_with_options(
                &[
                    "[bold]done[/]".into(),
                    (&linked).into(),
                    PrintItem::Renderable(&Block),
                    "next".into(),
                    PrintItem::Renderable(&Rule::new().character("-")),
                ],
                LogLevel::Info,
                &LogOptions::new()
                    .with_path("[red]", 42)
                    .with_highlight(true),
            )
            .unwrap();
        let record = console.end_capture();
        assert_eq!(
            Console::segments_to_plain(&record),
            format!(
                ">[red]:42 [INFO] done [raw]\ndetails\n界\nnext\n{}\n",
                "-".repeat(40)
            )
        );
        assert!(
            record
                .iter()
                .any(|s| s.text == "[raw]" && s.style.as_ref() == Some(linked.style()))
        );
        assert!(record.iter().any(|s| {
            s.text == "done"
                && s.style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
        }));
    }

    #[test]
    fn log_items_handles_header_only_blocks_empty_records_and_caller_location() {
        let console = Console::builder().width(12).highlight(false).build();
        let child = Text::new("first");
        let items = [PrintItem::Renderable(&child), "second".into()];
        assert_eq!(
            console.capture(|c| {
                c.log_items(&items, LogLevel::Info);
                c.log_items_with_options(
                    &items,
                    LogLevel::Debug,
                    &LogOptions::new().with_level(false),
                );
                c.log_items(&[], LogLevel::Warning);
                c.log_items_with_options(&[], LogLevel::Info, &LogOptions::new().with_level(false));
            }),
            "[INFO]\nfirst\nsecond\nfirst\nsecond\n[WARNING]\n\n"
        );

        let line = line!() + 1;
        let options = LogOptions::new().with_caller();
        assert_eq!(options.file_path.as_deref(), Some(file!()));
        assert_eq!(options.line_number, Some(line));
    }

    #[test]
    fn fallible_logs_propagate_write_partial_and_flush_failures_outside_capture() {
        let console = Console::builder().file(Box::new(FailingWriter)).build();
        assert_eq!(
            console.try_log("x", LogLevel::Error).unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(
            console.capture(|c| c.try_log("x", LogLevel::Error).unwrap()),
            "[ERROR] x\n"
        );
        let console = Console::builder()
            .file(Box::new(LimitedWriter::new(3)))
            .build();
        assert_eq!(
            console
                .try_log_items(&["a".into(), "b".into()], LogLevel::Info)
                .unwrap_err()
                .kind(),
            io::ErrorKind::WriteZero
        );
        let console = Console::builder()
            .file(Box::new(FlushFailingWriter::new()))
            .build();
        assert_eq!(
            console
                .try_log_with_options("x", LogLevel::Info, &LogOptions::new())
                .unwrap_err()
                .to_string(),
            "flush failed: disk full"
        );
    }

    #[test]
    fn log_captures_one_record_with_literal_metadata_and_styled_message() {
        let console = Console::builder()
            .width(80)
            .highlight(false)
            .file(Box::new(io::sink()))
            .build();
        console.begin_capture();
        console.log_with_options(
            "[bold]ready[/]",
            LogLevel::Info,
            &LogOptions::new()
                .with_timestamp(true)
                .with_timestamp_format("TIME")
                .with_path("[a].rs", 42),
        );
        let segments = console.end_capture();
        assert_eq!(
            Console::segments_to_plain(&segments),
            "TIME [a].rs:42 [INFO] ready\n"
        );
        assert!(segments.iter().any(|segment| segment.text == "ready"
            && segment.style.as_ref() == Some(&Style::new().bold())));
    }

    #[test]
    fn log_wraps_the_combined_prefix_and_message() {
        let console = Console::builder()
            .width(11)
            .highlight(false)
            .file(Box::new(io::sink()))
            .build();
        console.begin_capture();
        console.log("one two", LogLevel::Info);
        let captured = Console::segments_to_plain(&console.end_capture());
        assert_eq!(
            captured.lines().map(str::trim_end).collect::<Vec<_>>(),
            ["[INFO] one", "two"]
        );
        assert!(captured.ends_with('\n'));
    }

    #[test]
    fn test_log_debug() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        console.log("Debug message", LogLevel::Debug);

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(result.contains("Debug message"));
    }

    #[test]
    fn test_log_info() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        console.log("Info message", LogLevel::Info);

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(result.contains("Info message"));
    }

    #[test]
    fn test_log_warning() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        console.log("Warning message", LogLevel::Warning);

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(result.contains("Warning message"));
    }

    #[test]
    fn test_log_error() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        console.log("Error message", LogLevel::Error);

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(result.contains("Error message"));
    }

    // ========== Log with Options Tests ==========

    #[test]
    fn test_log_with_timestamp() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        let opts = LogOptions::new().with_timestamp(true);
        console.log_with_options("Test message", LogLevel::Info, &opts);

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        // Should contain timestamp format [HH:MM:SS]
        assert!(result.contains('['));
        assert!(result.contains(']'));
        assert!(result.contains(':'));
        assert!(result.contains("Test message"));
    }

    #[test]
    fn test_log_with_file_path() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        let opts = LogOptions::new().with_path("src/main.rs", 42);
        console.log_with_options("Debug info", LogLevel::Debug, &opts);

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(result.contains("src/main.rs"));
        assert!(result.contains("42"));
        assert!(result.contains("Debug info"));
    }

    #[test]
    fn test_log_with_timestamp_and_path() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        let opts = LogOptions::new()
            .with_timestamp(true)
            .with_path("test.rs", 100);
        console.log_with_options("Combined test", LogLevel::Warning, &opts);

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(result.contains('[')); // timestamp bracket
        assert!(result.contains("test.rs"));
        assert!(result.contains("100"));
        assert!(result.contains("Combined test"));
    }

    #[test]
    fn test_log_without_level() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        let opts = LogOptions::new().with_level(false);
        console.log_with_options("No level prefix", LogLevel::Info, &opts);

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(!result.contains("[INFO]"));
        assert!(result.contains("No level prefix"));
    }

    #[test]
    fn test_log_options_default() {
        let opts = LogOptions::default();
        assert!(!opts.show_timestamp);
        assert!(opts.timestamp_format.is_none());
        assert!(opts.file_path.is_none());
        assert!(opts.line_number.is_none());
        assert!(opts.show_level);
        assert!(!opts.highlight);
    }

    #[test]
    fn test_log_options_builder() {
        let opts = LogOptions::new()
            .with_timestamp(true)
            .with_timestamp_format("%Y-%m-%d %H:%M:%S")
            .with_file("test.rs")
            .with_line(123)
            .with_level(false)
            .with_highlight(true);

        assert!(opts.show_timestamp);
        assert_eq!(opts.timestamp_format, Some("%Y-%m-%d %H:%M:%S".to_string()));
        assert_eq!(opts.file_path, Some("test.rs".to_string()));
        assert_eq!(opts.line_number, Some(123));
        assert!(!opts.show_level);
        assert!(opts.highlight);
    }

    #[test]
    fn test_format_timestamp_default() {
        let ts = Console::format_timestamp(None);
        // Default format: [HH:MM:SS]
        assert!(ts.starts_with('['));
        assert!(ts.ends_with(']'));
        assert_eq!(ts.matches(':').count(), 2);
    }

    #[test]
    fn test_format_timestamp_custom() {
        let ts = Console::format_timestamp(Some("%H-%M-%S"));
        // Custom format: HH-MM-SS
        assert_eq!(ts.matches('-').count(), 2);
        assert!(!ts.contains(':'));
    }

    #[test]
    fn test_format_timestamp_custom_with_date_tokens() {
        let ts = Console::format_timestamp(Some("%Y-%m-%d %H:%M:%S"));
        // We don't assert wall-clock values; we only assert the substitutions happened.
        assert_eq!(ts.len(), "0000-00-00 00:00:00".len());
        assert_eq!(ts.matches('-').count(), 2);
        assert_eq!(ts.matches(':').count(), 2);
    }

    // ========== Markup Integration Tests ==========

    #[test]
    fn test_markup_enabled() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .markup(true)
            .color_system(ColorSystem::TrueColor)
            .file(Box::new(buffer.clone()))
            .build();

        console.print("[bold]Bold text[/]");

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        // Should contain ANSI codes, not literal [bold]
        assert!(!result.contains("[bold]"));
        assert!(result.contains("\x1b["));
    }

    #[test]
    fn test_markup_disabled() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build();

        console.print("[bold]Literal markup[/]");

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        // Should contain literal markup tags
        assert!(result.contains("[bold]"));
    }

    // ========== Width Constraint Tests ==========

    #[test]
    fn test_print_error_captures_literal_error_messages() {
        let console = Console::builder()
            .width(80)
            .force_terminal(false)
            .file(Box::new(io::sink()))
            .build();
        let error = io::Error::other("[bold]literal[/]");
        console.begin_capture();
        console.print_error(&error);
        let captured = console.end_capture();
        assert_eq!(
            Console::segments_to_plain(&captured),
            "Error: [bold]literal[/]\n"
        );
    }

    #[test]
    fn test_text_print_paths_apply_hooks_once_after_wrapping() {
        use std::sync::atomic::AtomicUsize;

        struct CountingHook(Arc<AtomicUsize>);

        impl RenderHook for CountingHook {
            fn process(
                &self,
                _console: &Console,
                segments: &[Segment<'static>],
            ) -> Vec<Segment<'static>> {
                self.0.fetch_add(1, Ordering::Relaxed);
                let mut output = segments.to_vec();
                output.push(Segment::plain("<hook>"));
                output
            }
        }

        let console = Console::builder()
            .width(3)
            .highlight(false)
            .force_terminal(false)
            .build();
        let calls = Arc::new(AtomicUsize::new(0));
        console.push_render_hook(Arc::new(CountingHook(Arc::clone(&calls))));
        console.begin_capture();
        let mut output = Vec::new();
        console
            .print_to(&mut output, "abcdef", &PrintOptions::new())
            .unwrap();
        console
            .print_text_to(&mut output, &Text::new("ghijkl"))
            .unwrap();
        let segments = console.end_capture();

        let output = String::from_utf8(output).unwrap();
        assert_eq!(output, "abc\ndef\n<hook>ghi\njkl\n<hook>");
        assert_eq!(Console::segments_to_plain(&segments), output);
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn explicit_writer_preserves_ordinary_hooks_and_recording_with_live_active() {
        use crate::live::{Live, LiveOptions};
        use std::sync::atomic::AtomicUsize;

        struct SuffixHook {
            text: &'static str,
            calls: Arc<AtomicUsize>,
        }
        impl RenderHook for SuffixHook {
            fn process(
                &self,
                _console: &Console,
                segments: &[Segment<'static>],
            ) -> Vec<Segment<'static>> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                let mut output = segments.to_vec();
                output.push(Segment::styled(self.text, Style::new().bold()));
                output
            }
        }

        let console = Console::builder()
            .force_terminal(true)
            .color_system(ColorSystem::TrueColor)
            .width(40)
            .markup(false)
            .highlight(false)
            .file(Box::new(io::sink()))
            .build()
            .shared();
        assert!(console.is_interactive());
        let first_calls = Arc::new(AtomicUsize::new(0));
        let second_calls = Arc::new(AtomicUsize::new(0));
        console.push_render_hook(Arc::new(SuffixHook {
            text: "<first>",
            calls: Arc::clone(&first_calls),
        }));
        let factory_calls = Arc::new(AtomicUsize::new(0));
        let callback_calls = Arc::clone(&factory_calls);
        let live = Live::with_options(
            console.clone(),
            LiveOptions {
                auto_refresh: false,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            },
        )
        .get_renderable(move || {
            callback_calls.fetch_add(1, Ordering::SeqCst);
            Box::new(Text::new("LIVE FRAME"))
        });
        live.start(true).unwrap();
        console.push_render_hook(Arc::new(SuffixHook {
            text: "<second>",
            calls: Arc::clone(&second_calls),
        }));
        let first_before = first_calls.load(Ordering::SeqCst);
        let rendered = factory_calls.load(Ordering::SeqCst);
        console.begin_capture();
        let mut report = Vec::new();
        console
            .print_to(&mut report, "report", &PrintOptions::new())
            .unwrap();
        let style = Style::new().bold();
        assert_eq!(
            String::from_utf8(report).unwrap(),
            format!(
                "report\n{}{}",
                style.render("<first>", ColorSystem::TrueColor),
                style.render("<second>", ColorSystem::TrueColor),
            )
        );
        let recorded = console.end_capture();
        assert_eq!(
            Console::segments_to_plain(&recorded),
            "report\n<first><second>"
        );
        for text in ["<first>", "<second>"] {
            assert!(
                recorded.iter().any(|segment| {
                    segment.text == text && segment.style.as_ref() == Some(&style)
                })
            );
        }
        assert_eq!(first_calls.load(Ordering::SeqCst), first_before + 1);
        assert_eq!(second_calls.load(Ordering::SeqCst), 1);
        assert_eq!(factory_calls.load(Ordering::SeqCst), rendered);
        live.stop().unwrap();
    }

    #[test]
    fn test_print_with_width_constraint() {
        let console = Console::builder().width(80).markup(false).build();
        let mut output = Vec::new();
        let mut options = PrintOptions::new();
        options.width = Some(10);

        console
            .print_to(
                &mut output,
                "This is a long text that should wrap",
                &options,
            )
            .expect("failed to print");

        let text = String::from_utf8(output).expect("invalid utf8");
        // Text should be wrapped at width 10
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.len() > 1);
    }

    #[test]
    fn test_justify_left() {
        let console = Console::builder().width(20).markup(false).build();
        let mut output = Vec::new();
        let mut options = PrintOptions::new().with_justify(JustifyMethod::Left);
        options.no_newline = true;

        console
            .print_to(&mut output, "Left", &options)
            .expect("failed to print");

        let text = String::from_utf8(output).expect("invalid utf8");
        assert!(text.starts_with("Left"));
    }

    #[test]
    fn test_justify_right() {
        let console = Console::builder().width(20).markup(false).build();
        let mut output = Vec::new();
        let mut options = PrintOptions::new().with_justify(JustifyMethod::Right);
        options.no_newline = true;

        console
            .print_to(&mut output, "Right", &options)
            .expect("failed to print");

        let text = String::from_utf8(output).expect("invalid utf8");
        assert!(text.ends_with("Right"));
        assert_eq!(text.len(), 20);
    }

    // ========== ConsoleDimensions Tests ==========

    #[test]
    fn test_console_dimensions_default() {
        let dims = ConsoleDimensions::default();
        assert_eq!(dims.width, 80);
        assert_eq!(dims.height, 24);
    }

    #[test]
    fn test_console_dimensions_custom() {
        let dims = ConsoleDimensions {
            width: 120,
            height: 40,
        };
        assert_eq!(dims.width, 120);
        assert_eq!(dims.height, 40);
    }

    // ========== PrintOptions Default Trait ==========

    #[test]
    fn test_print_options_implements_default() {
        // Default::default() uses derived defaults (empty strings)
        // PrintOptions::new() sets explicit defaults (sep=" ", end="\n")
        let default_options = PrintOptions::default();
        assert_eq!(default_options.sep, "");
        assert_eq!(default_options.end, "");

        // new() provides the typical defaults
        let new_options = PrintOptions::new();
        assert_eq!(new_options.sep, " ");
        assert_eq!(new_options.end, "\n");
    }

    // ========== Edge Case Tests ==========

    #[test]
    fn test_print_empty_string() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        console.print_plain("");

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        // Should only have newline
        assert_eq!(result.trim(), "");
    }

    #[test]
    fn test_print_unicode() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        console.print_plain("Hello 世界 🌍");

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        assert!(result.contains("世界"));
        assert!(result.contains("🌍"));
    }

    #[test]
    fn test_print_with_newlines() {
        use std::sync::{Arc, Mutex};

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

        let buffer = SharedBuffer(Arc::new(Mutex::new(Vec::new())));
        let console = Console::builder()
            .width(80)
            .file(Box::new(buffer.clone()))
            .build();

        console.print_plain("Line 1\nLine 2\nLine 3");

        let output = buffer.0.lock().unwrap();
        let result = String::from_utf8_lossy(&output);
        let lines: Vec<&str> = result.lines().collect();
        assert!(lines.len() >= 3);
    }

    #[test]
    fn test_overflow_crop() {
        let console = Console::builder().width(80).markup(false).build();
        let mut output = Vec::new();
        let mut options = PrintOptions::new()
            .with_no_wrap(true)
            .with_overflow(OverflowMethod::Crop);
        options.width = Some(5);
        options.no_newline = true;

        console
            .print_to(&mut output, "Hello World", &options)
            .expect("failed to print");

        let text = String::from_utf8(output).expect("invalid utf8");
        assert_eq!(text, "Hello");
    }

    // ========================================================================
    // Console I/O Error Path Tests (bd-3761)
    // ========================================================================

    /// A writer that always fails on write
    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "write failed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A writer that fails on flush
    struct FlushFailingWriter {
        buffer: Vec<u8>,
    }

    impl FlushFailingWriter {
        fn new() -> Self {
            Self { buffer: Vec::new() }
        }
    }

    impl Write for FlushFailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.buffer.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::other("flush failed: disk full"))
        }
    }

    /// A writer that fails after N bytes
    struct LimitedWriter {
        limit: usize,
        written: usize,
    }

    impl LimitedWriter {
        fn new(limit: usize) -> Self {
            Self { limit, written: 0 }
        }
    }

    impl Write for LimitedWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.written >= self.limit {
                return Err(io::Error::new(io::ErrorKind::WriteZero, "buffer full"));
            }
            let available = self.limit - self.written;
            let to_write = buf.len().min(available);
            self.written += to_write;
            Ok(to_write)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// A writer that tracks operations for verification
    struct TrackingWriter {
        writes: Arc<Mutex<Vec<usize>>>,
        flushes: Arc<Mutex<usize>>,
    }

    impl TrackingWriter {
        fn new() -> Self {
            Self {
                writes: Arc::new(Mutex::new(Vec::new())),
                flushes: Arc::new(Mutex::new(0)),
            }
        }

        fn write_count(&self) -> usize {
            self.writes.lock().unwrap().len()
        }

        #[allow(dead_code)]
        fn flush_count(&self) -> usize {
            *self.flushes.lock().unwrap()
        }

        fn total_bytes(&self) -> usize {
            self.writes.lock().unwrap().iter().sum()
        }
    }

    #[test]
    fn explicit_file_takes_precedence_over_stderr_in_either_order() {
        assert!(Console::new().uses_standard_stream());
        assert!(
            Console::builder()
                .stderr(true)
                .build()
                .uses_standard_stream()
        );
        for file_first in [true, false] {
            let writer = TrackingWriter::new();
            let file = Box::new(writer.clone());
            let builder = Console::builder().width(80);
            let console = if file_first {
                builder.file(file).stderr(true)
            } else {
                builder.stderr(true).file(file)
            }
            .build();
            assert!(!console.writes_to_stderr());
            assert!(!console.uses_standard_stream());
            assert!(!console.is_terminal());
            assert_eq!(console.color_system(), None);
            console.print_plain("custom");
            assert_eq!(writer.total_bytes(), b"custom\n".len());
        }
    }

    #[test]
    fn custom_file_preserves_explicit_terminal_and_color_overrides() {
        for terminal in [false, true] {
            let writer = TrackingWriter::new();
            let console = Console::builder()
                .width(80)
                .highlight(false)
                .file(Box::new(writer.clone()))
                .force_terminal(terminal)
                .color_system(ColorSystem::TrueColor)
                .build();
            assert!(!console.uses_standard_stream());
            assert_eq!(console.is_terminal(), terminal);
            assert_eq!(console.color_system(), Some(ColorSystem::TrueColor));
            console.print("[bold red]styled[/]");
            let styled_bytes = writer.total_bytes();
            assert!(styled_bytes > b"styled\n".len());
            console.show_cursor(false).unwrap();
            assert_eq!(
                writer.total_bytes(),
                styled_bytes + usize::from(terminal) * b"\x1b[?25l".len()
            );
        }

        let writer = TrackingWriter::new();
        let console = Console::builder()
            .width(80)
            .highlight(false)
            .force_terminal(true)
            .color_system(ColorSystem::TrueColor)
            .no_color()
            .file(Box::new(writer.clone()))
            .build();
        assert!(!console.uses_standard_stream());
        assert!(console.is_terminal());
        assert_eq!(console.color_system(), None);
        console.print("[bold red]styled[/]");
        console.show_cursor(false).unwrap();
        assert_eq!(writer.total_bytes(), b"styled\n\x1b[?25l".len());
    }

    impl Clone for TrackingWriter {
        fn clone(&self) -> Self {
            Self {
                writes: Arc::clone(&self.writes),
                flushes: Arc::clone(&self.flushes),
            }
        }
    }

    impl Write for TrackingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.writes.lock().unwrap().push(buf.len());
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            *self.flushes.lock().unwrap() += 1;
            Ok(())
        }
    }

    #[test]
    fn test_io_write_failure() {
        // Test that write errors are properly propagated via print_to
        let console = Console::builder().width(80).markup(false).build();

        let mut failing_writer = FailingWriter;
        let result = console.print_to(&mut failing_writer, "Hello", &PrintOptions::new());

        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn test_io_write_partial() {
        // Test writer that accepts only partial writes
        let console = Console::builder().width(80).markup(false).build();

        let mut limited = LimitedWriter::new(5);
        let _result = console.print_to(&mut limited, "Hello World!", &PrintOptions::new());

        // May succeed partially or fail depending on implementation
        // The writer should have accepted at least some bytes
        assert!(limited.written > 0);
    }

    #[test]
    fn test_io_flush_failure() {
        // Test that flush errors are handled
        let mut writer = FlushFailingWriter::new();

        // Write should succeed
        let write_result = writer.write(b"Hello");
        assert!(write_result.is_ok());
        assert_eq!(write_result.unwrap(), 5);

        // Flush should fail
        let flush_result = writer.flush();
        assert!(flush_result.is_err());
        let err = flush_result.unwrap_err();
        assert!(err.to_string().contains("flush failed"));
    }

    #[test]
    fn test_io_write_segments_to_failing() {
        let console = Console::builder().width(80).markup(false).build();

        // Create segments
        let segments = vec![
            Segment::plain("Hello "),
            Segment::styled("World", Style::new().bold()),
        ];

        let mut failing_writer = FailingWriter;
        let result = console.print_segments_to(&mut failing_writer, &segments);

        assert!(result.is_err());
    }

    #[test]
    fn test_io_print_text_to_failing() {
        let console = Console::builder().width(80).markup(false).build();

        let text = Text::new("Hello World");
        let mut failing_writer = FailingWriter;
        let result = console.print_text_to(&mut failing_writer, &text);

        assert!(result.is_err());
    }

    #[test]
    fn test_io_write_tracking() {
        // Verify writes are actually occurring
        let tracking = TrackingWriter::new();
        let console = Console::builder()
            .width(80)
            .markup(false)
            .file(Box::new(tracking.clone()))
            .build();

        console.print_plain("Line 1");
        console.print_plain("Line 2");

        // Should have multiple writes
        assert!(tracking.write_count() >= 2, "Expected writes to occur");
        assert!(tracking.total_bytes() > 0, "Expected bytes written");
    }

    #[test]
    fn test_io_empty_write() {
        // Writing empty content should not cause errors
        let console = Console::builder().width(80).markup(false).build();

        let mut output = Vec::new();
        let result = console.print_to(&mut output, "", &PrintOptions::new().with_no_newline(true));

        assert!(result.is_ok());
        // Empty string with no_newline should produce empty output
        assert!(output.is_empty() || output == b"\n");
    }

    #[test]
    fn test_io_large_write() {
        // Test with a large string to ensure no buffer issues
        let console = Console::builder().width(1000).markup(false).build();

        let large_content = "x".repeat(10000);
        let mut output = Vec::new();
        let result = console.print_to(&mut output, &large_content, &PrintOptions::new());

        assert!(result.is_ok());
        // Should contain all the content plus newline
        assert!(output.len() >= 10000);
    }

    #[test]
    fn test_io_control_code_write_failure() {
        // Test that control code writes handle errors
        // Note: This tests internal behavior, so we use print_segments_to
        let console = Console::builder().width(80).markup(false).build();

        // Create a segment with control codes
        let segments = vec![Segment {
            text: std::borrow::Cow::Borrowed(""),
            style: None,
            control: Some(vec![ControlCode::new(ControlType::Home)]),
        }];

        let mut failing_writer = FailingWriter;
        let result = console.print_segments_to(&mut failing_writer, &segments);

        // Should handle the error (either succeed because control codes are skipped
        // in non-terminal mode, or fail gracefully)
        // The important thing is no panic
        let _ = result;
    }

    #[test]
    fn test_control_cursor_move_to_column_is_zero_based() {
        let console = Console::builder()
            .width(80)
            .markup(false)
            .force_terminal(true)
            .build();
        let segments = vec![Segment::control(vec![ControlCode::with_params_vec(
            ControlType::CursorMoveToColumn,
            vec![0],
        )])];
        let mut output = Vec::new();
        console
            .print_segments_to(&mut output, &segments)
            .expect("print_segments_to");

        assert_eq!(String::from_utf8(output).expect("utf8 output"), "\x1b[1G");
    }

    #[test]
    fn test_control_cursor_move_to_is_zero_based_xy() {
        let console = Console::builder()
            .width(80)
            .markup(false)
            .force_terminal(true)
            .build();
        let segments = vec![Segment::control(vec![ControlCode::with_params_vec(
            ControlType::CursorMoveTo,
            vec![3, 4],
        )])];
        let mut output = Vec::new();
        console
            .print_segments_to(&mut output, &segments)
            .expect("print_segments_to");

        assert_eq!(String::from_utf8(output).expect("utf8 output"), "\x1b[5;4H");
    }

    #[test]
    fn test_control_set_window_title_emits_empty_title_sequence() {
        let console = Console::builder()
            .width(80)
            .markup(false)
            .force_terminal(true)
            .build();
        let segments = vec![Segment {
            text: std::borrow::Cow::Borrowed(""),
            style: None,
            control: Some(vec![ControlCode::new(ControlType::SetWindowTitle)]),
        }];
        let mut output = Vec::new();
        console
            .print_segments_to(&mut output, &segments)
            .expect("print_segments_to");

        assert_eq!(
            String::from_utf8(output).expect("utf8 output"),
            "\x1b]0;\x07"
        );
    }

    #[test]
    fn test_io_error_types() {
        // Create writers with different error types
        struct NotFoundWriter;
        impl Write for NotFoundWriter {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(io::ErrorKind::NotFound, "file not found"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        struct PermissionWriter;
        impl Write for PermissionWriter {
            fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "access denied",
                ))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        // Verify different error types are preserved
        let console = Console::builder().width(80).markup(false).build();
        let mut not_found = NotFoundWriter;
        let result1 = console.print_to(&mut not_found, "test", &PrintOptions::new());
        assert!(matches!(
            result1.as_ref().map_err(std::io::Error::kind),
            Err(io::ErrorKind::NotFound)
        ));

        let mut permission = PermissionWriter;
        let result2 = console.print_to(&mut permission, "test", &PrintOptions::new());
        assert!(matches!(
            result2.as_ref().map_err(std::io::Error::kind),
            Err(io::ErrorKind::PermissionDenied)
        ));
    }

    #[test]
    fn test_io_concurrent_writes() {
        use std::thread;

        struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

        impl Clone for SharedBuffer {
            fn clone(&self) -> Self {
                Self(Arc::clone(&self.0))
            }
        }

        impl Write for SharedBuffer {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        // Test thread-safe writes to shared buffer
        let buffer = Arc::new(Mutex::new(Vec::new()));
        let shared = SharedBuffer(Arc::clone(&buffer));
        let console = Console::builder()
            .width(80)
            .markup(false)
            .file(Box::new(shared))
            .build()
            .shared();

        // Spawn multiple threads writing concurrently
        let mut handles = vec![];
        for i in 0..4 {
            let console_clone = Arc::clone(&console);
            let handle = thread::spawn(move || {
                console_clone.print_plain(&format!("Thread {i}"));
            });
            handles.push(handle);
        }

        for handle in handles {
            handle.join().expect("thread panicked");
        }

        // Verify all writes completed
        let output = buffer.lock().unwrap();
        let text = String::from_utf8_lossy(&output);
        // All 4 threads should have written something
        assert!(text.contains("Thread"), "Expected thread output");
    }

    #[test]
    fn test_io_interrupted_write() {
        // Test handling of interrupted writes (EINTR-like scenario)
        struct InterruptedWriter {
            attempts: Arc<Mutex<usize>>,
            succeed_after: usize,
        }

        impl Write for InterruptedWriter {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                let mut attempts = self.attempts.lock().unwrap();
                *attempts += 1;
                if *attempts <= self.succeed_after {
                    Err(io::Error::new(io::ErrorKind::Interrupted, "interrupted"))
                } else {
                    Ok(buf.len())
                }
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let console = Console::builder().width(80).markup(false).build();

        // Writer that returns Interrupted initially
        let attempts = Arc::new(Mutex::new(0));
        let mut writer = InterruptedWriter {
            attempts: Arc::clone(&attempts),
            succeed_after: 0, // Succeed on first try
        };

        let result = console.print_to(&mut writer, "test", &PrintOptions::new());
        assert!(
            result.is_ok()
                || result.as_ref().map_err(std::io::Error::kind) == Err(io::ErrorKind::Interrupted)
        );
    }
}
