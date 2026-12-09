//! Traceback rendering.
//!
//! This provides Rich-style tracebacks comparable to Python Rich's `rich.traceback`.
//!
//! For deterministic tests and Python fixture conformance, you can construct
//! a [`Traceback`] from explicit frames (function name + line number, with
//! optional embedded source context). When the optional `backtrace` feature is
//! enabled, you can also capture real runtime frames via [`Traceback::capture`].
//!
//! [`Traceback::from_error`] renders a Rust error and its source chain without
//! requiring a backtrace or inventing stack frames.
//!
//! # Automatic Capture (requires `backtrace` feature)
//!
//! When the `backtrace` feature is enabled, you can capture the current
//! call stack automatically:
//!
//! ```ignore
//! use rich_rust::renderables::{Traceback, TracebackFrame};
//!
//! // Capture current backtrace
//! let traceback = Traceback::capture("MyError", "something went wrong");
//! console.print_exception(&traceback);
//! ```
//!
//! # Panic reports
//!
//! Applications can opt into formatted panic output with
//! [`install_panic_hook`]. It returns the previous hook for explicit restoration.
//! [`Traceback::from_panic`] is also available for applications that manage their
//! own hook.

use crate::console::{Console, ConsoleOptions};
use crate::markup;
use crate::renderables::Renderable;
use crate::segment::{Segment, adjust_line_length, line_length, split_lines};
use crate::style::Style;
use crate::text::Text;
use std::borrow::Cow;
use std::cell::Cell;
use std::error::Error;
use std::ops::{ControlFlow, Range, RangeInclusive};
use std::panic::PanicHookInfo;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use super::panel::Panel;

#[cfg(feature = "backtrace")]
use backtrace::Backtrace as BT;

/// A single traceback frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracebackFrame {
    /// Source path displayed in the frame header. When no snippet is supplied,
    /// regular files provide source lines through the end of the requested excerpt.
    pub filename: Option<String>,
    pub name: String,
    pub line: usize,
    /// Optional locals for this frame.
    ///
    /// Rust can't generally capture locals automatically; this is an explicit,
    /// deterministic representation for parity with Python Rich when the caller
    /// has locals available.
    pub locals: Option<Vec<(String, String)>>,
    /// Optional source code snippet for this frame.
    ///
    /// When provided, this is used instead of reading from the filesystem.
    /// This enables deterministic testing and rendering without file access.
    /// The snippet should contain lines around the error, with the error line
    /// being at position `line` (1-indexed relative to the start of the snippet's
    /// first line number, specified by `source_first_line`).
    pub source_context: Option<String>,
    /// The line number of the first line in `source_context`.
    /// Defaults to 1 if not specified.
    pub source_first_line: usize,
}

impl TracebackFrame {
    #[must_use]
    pub fn new(name: impl Into<String>, line: usize) -> Self {
        Self {
            filename: None,
            name: name.into(),
            line,
            locals: None,
            source_context: None,
            source_first_line: 1,
        }
    }

    #[must_use]
    pub fn filename(mut self, filename: impl Into<String>) -> Self {
        self.filename = Some(filename.into());
        self
    }

    /// Provide locals for this frame (key/value pairs).
    #[must_use]
    pub fn locals(mut self, locals: impl Into<Vec<(String, String)>>) -> Self {
        self.locals = Some(locals.into());
        self
    }

    /// Provide source context lines directly instead of reading from filesystem.
    ///
    /// This is useful for:
    /// - Deterministic testing without filesystem dependencies
    /// - Rendering tracebacks when source files are not available
    /// - Embedding source snippets from memory
    ///
    /// # Arguments
    /// * `source` - The source code snippet (may contain multiple lines)
    /// * `first_line` - The line number of the first line in the snippet
    ///
    /// # Example
    /// ```
    /// use rich_rust::renderables::TracebackFrame;
    ///
    /// let frame = TracebackFrame::new("my_function", 5)
    ///     .source_context("fn my_function() {\n    let x = 1;\n    return Err(\"oops\");\n}", 3);
    /// ```
    #[must_use]
    pub fn source_context(mut self, source: impl Into<String>, first_line: usize) -> Self {
        self.source_context = Some(source.into());
        self.source_first_line = first_line.max(1);
        self
    }
}

/// Optional source coordinates accompany a frame without changing its public
/// struct-literal representation.
#[derive(Debug, Clone, PartialEq, Eq)]
struct LocatedFrame {
    frame: TracebackFrame,
    /// Zero-based, half-open Unicode character offsets before tab expansion.
    columns: Option<Range<usize>>,
}

impl LocatedFrame {
    fn new(frame: TracebackFrame) -> Self {
        Self {
            frame,
            columns: None,
        }
    }

    fn set_columns(&mut self, columns: RangeInclusive<usize>) {
        if self.frame.line != 0 && !columns.is_empty() && *columns.start() > 0 {
            self.columns = Some((columns.start() - 1)..*columns.end());
        }
    }
}

/// A rendered traceback, inspired by Python Rich.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Traceback {
    frames: Vec<LocatedFrame>,
    exception_type: String,
    exception_message: String,
    title: Text,
    extra_lines: usize,
    max_frames: usize,
    suppressed_paths: Vec<PathBuf>,
    show_locals: bool,
    #[cfg(feature = "syntax")]
    source_theme: Option<String>,
    sources: Vec<String>,
    source_chain_end: Option<SourceChainEnd>,
    show_empty_stack: bool,
}

const MAX_ERROR_SOURCES: usize = 64;
pub(crate) const DEFAULT_MAX_FRAMES: usize = 100;

/// A previously installed handler, accepted directly by [`std::panic::set_hook`].
pub type PreviousPanicHook = Box<dyn Fn(&PanicHookInfo<'_>) + Send + Sync + 'static>;

/// Settings for the application's opt-in panic handler.
///
/// Panic reports use a dedicated standard-error Console. All rendering uses
/// built-in types so application render hooks, highlighters and custom writers
/// are kept out of the panic handler.
#[derive(Debug, Clone)]
pub struct PanicHookOptions {
    width: Option<usize>,
    extra_lines: usize,
    max_frames: usize,
    capture_backtrace: bool,
    suppressed_paths: Vec<PathBuf>,
    #[cfg(feature = "syntax")]
    source_theme: String,
}

impl Default for PanicHookOptions {
    fn default() -> Self {
        Self {
            width: None,
            extra_lines: 3,
            max_frames: DEFAULT_MAX_FRAMES,
            capture_backtrace: true,
            suppressed_paths: Vec::new(),
            #[cfg(feature = "syntax")]
            source_theme: String::from("python-rich-default"),
        }
    }
}

impl PanicHookOptions {
    /// Use terminal width, three context lines and at most 100 stack frames.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the report width in terminal cells, with a minimum of one.
    #[must_use]
    pub fn width(mut self, width: usize) -> Self {
        self.width = Some(width.max(1));
        self
    }

    /// Set the number of source lines shown before and after each frame.
    #[must_use]
    pub fn extra_lines(mut self, extra_lines: usize) -> Self {
        self.extra_lines = extra_lines;
        self
    }

    /// Limit the oldest and newest frames using [`Traceback::max_frames`].
    #[must_use]
    pub fn max_frames(mut self, max_frames: usize) -> Self {
        self.max_frames = max_frames;
        self
    }

    /// Capture the current stack when the `backtrace` feature is enabled.
    /// Disabling capture retains the filename and line supplied by the panic.
    #[must_use]
    pub fn capture_backtrace(mut self, capture: bool) -> Self {
        self.capture_backtrace = capture;
        self
    }

    /// Hide source excerpts for frames in this file or directory.
    /// Their locations remain visible. Repeat to suppress several paths.
    #[must_use]
    pub fn suppress_path(mut self, path: impl AsRef<Path>) -> Self {
        self.suppressed_paths.push(source_path(path.as_ref()));
        self
    }

    /// Choose the syntax theme used for source excerpts.
    #[cfg(feature = "syntax")]
    #[must_use]
    pub fn source_theme(mut self, theme: impl Into<String>) -> Self {
        self.source_theme = theme.into();
        self
    }

    fn report(&self, info: &PanicHookInfo<'_>) -> Traceback {
        let mut report = Traceback::from_panic_with_capture(info, self.capture_backtrace)
            .extra_lines(self.extra_lines)
            .max_frames(self.max_frames);
        report.suppressed_paths.clone_from(&self.suppressed_paths);
        #[cfg(feature = "syntax")]
        {
            report = report.source_theme(&self.source_theme);
        }
        report
    }
}

thread_local! {
    static RENDERING_PANIC: Cell<bool> = const { Cell::new(false) };
}

struct PanicRenderingGuard;

impl PanicRenderingGuard {
    fn enter() -> Option<Self> {
        RENDERING_PANIC
            .try_with(|active| {
                if active.get() {
                    None
                } else {
                    active.set(true);
                    Some(Self)
                }
            })
            .ok()
            .flatten()
    }
}

impl Drop for PanicRenderingGuard {
    fn drop(&mut self) {
        let _ = RENDERING_PANIC.try_with(|active| active.set(false));
    }
}

/// Install formatted panic output on standard error and return the previous hook.
///
/// The handler renders the panic payload and source location. With the
/// `backtrace` feature it also captures stack frames unless disabled in
/// `options`. Standard-error terminal detection controls ANSI styling.
/// A failed write or recursive invocation falls back to the previous hook.
///
/// Hook installation and restoration affect the whole process. Coordinate
/// them with other hook users. The returned handler has no automatic restoration
/// behavior; pass it to [`std::panic::set_hook`] when restoration is appropriate.
/// As with the standard hook, this runs for caught panics and for aborting
/// panics. Standard-error writes may block. A panic inside a hook, including
/// the previous hook, can abort the process.
///
/// # Panics
///
/// Panics if called from a panicking thread, like [`std::panic::set_hook`].
///
/// ```
/// use rich_rust::renderables::{PanicHookOptions, install_panic_hook};
///
/// let previous = install_panic_hook(PanicHookOptions::new().extra_lines(2));
/// // Run the application with formatted panic diagnostics.
/// std::panic::set_hook(previous);
/// ```
pub fn install_panic_hook(options: PanicHookOptions) -> PreviousPanicHook {
    let mut builder = Console::builder().stderr(true).highlight(false);
    if let Some(width) = options.width {
        builder = builder.width(width);
    }
    let console = builder.build();
    let previous: Arc<dyn Fn(&PanicHookInfo<'_>) + Send + Sync> =
        Arc::from(std::panic::take_hook());
    let fallback = Arc::clone(&previous);
    std::panic::set_hook(Box::new(move |info| {
        let Some(_guard) = PanicRenderingGuard::enter() else {
            fallback(info);
            return;
        };
        let report = options.report(info);
        let segments = report.render(&console, &console.options());
        let result = console.print_segments_to(&mut std::io::stderr().lock(), &segments);
        if result.is_err() {
            fallback(info);
        }
    }));
    Box::new(move |info| previous(info))
}

// Traceback paths may come from another build machine. Compare them
// lexically, including "..", without opening or canonicalizing source files.
fn source_path(path: &Path) -> PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    let mut result = PathBuf::new();
    for component in absolute.components() {
        if component == Component::ParentDir && result.file_name().is_some() {
            result.pop();
        } else if component != Component::ParentDir || !result.has_root() {
            result.push(component);
        }
    }
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceChainEnd {
    Cycle,
    Limit,
}

impl Traceback {
    /// Create a new traceback from frames and exception info.
    #[must_use]
    pub fn new(
        frames: impl Into<Vec<TracebackFrame>>,
        exception_type: impl Into<String>,
        exception_message: impl Into<String>,
    ) -> Self {
        Self {
            frames: frames.into().into_iter().map(LocatedFrame::new).collect(),
            exception_type: exception_type.into(),
            exception_message: exception_message.into(),
            title: markup::render_or_plain(
                "[bold red]Traceback [bold dim red](most recent call last)[/]",
            ),
            extra_lines: 0,
            max_frames: DEFAULT_MAX_FRAMES,
            suppressed_paths: Vec::new(),
            show_locals: false,
            #[cfg(feature = "syntax")]
            source_theme: None,
            sources: Vec::new(),
            source_chain_end: None,
            show_empty_stack: true,
        }
    }

    /// Create a report from a Rust error and its [`Error::source`] chain.
    ///
    /// Messages are copied in outer-to-inner order, so the report can outlive
    /// the error. A repeated source ends traversal with a visible cycle notice;
    /// chains longer than 64 sources end with a truncation notice.
    ///
    /// The label is `Error`: a trait object does not expose its concrete dynamic
    /// type name. Use [`Self::exception_type`] when the application knows it.
    /// This constructor does not capture the current stack, which need not be
    /// the error's origin. Explicit frames may be added with [`Self::push_frame`].
    ///
    /// ```
    /// use rich_rust::{Console, renderables::Traceback};
    ///
    /// let error = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "settings.toml");
    /// let report = Traceback::from_error(&error).exception_type("ConfigError");
    /// Console::new().print_exception(&report);
    /// ```
    #[must_use]
    pub fn from_error(error: &dyn Error) -> Self {
        let mut report = Self::new(Vec::new(), "Error", error.to_string());
        report.show_empty_stack = false;

        let mut seen = vec![error];
        let mut next = error.source();
        while let Some(source) = next {
            if seen.iter().any(|previous| std::ptr::eq(*previous, source)) {
                report.source_chain_end = Some(SourceChainEnd::Cycle);
                break;
            }
            if report.sources.len() == MAX_ERROR_SOURCES {
                report.source_chain_end = Some(SourceChainEnd::Limit);
                break;
            }
            report.sources.push(source.to_string());
            seen.push(source);
            next = source.source();
        }

        report
    }

    /// Snapshot the payload and source location delivered to a panic hook.
    ///
    /// String and `&str` payloads are retained literally. Other payloads are
    /// described as a non-string payload without invoking application formatting.
    /// With the `backtrace` feature, the current panic stack is captured. The
    /// returned report owns its data and can outlive the hook invocation.
    #[must_use]
    pub fn from_panic(info: &PanicHookInfo<'_>) -> Self {
        Self::from_panic_with_capture(info, true)
    }

    fn from_panic_with_capture(info: &PanicHookInfo<'_>, capture: bool) -> Self {
        let payload = info.payload();
        let message = payload
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
            .unwrap_or("non-string panic payload");
        let mut report = Self::new(Vec::new(), "Panic", message);
        #[cfg(feature = "backtrace")]
        if capture {
            report.frames = Self::parse_backtrace(&BT::new());
        }
        #[cfg(not(feature = "backtrace"))]
        let _ = capture;
        if let Some(location) = info.location() {
            let line = location.line() as usize;
            // Captured stacks can omit symbols or report a different inlined
            // location. Always retain the location supplied by the runtime.
            let column = location.column() as usize;
            if let Some(entry) = report.frames.last_mut().filter(|entry| {
                entry.frame.filename.as_deref() == Some(location.file()) && entry.frame.line == line
            }) {
                entry.set_columns(column..=column);
            } else {
                report.push_frame_with_columns(
                    TracebackFrame::new("panic", line).filename(location.file()),
                    column..=column,
                );
            }
        }
        report
    }

    /// Set a label supplied by the application, such as a concrete error type.
    #[must_use]
    pub fn exception_type(mut self, exception_type: impl Into<String>) -> Self {
        self.exception_type = exception_type.into();
        self
    }

    /// Override the title shown in the traceback panel.
    #[must_use]
    pub fn title(mut self, title: impl Into<Text>) -> Self {
        self.title = title.into();
        self
    }

    #[must_use]
    pub fn extra_lines(mut self, extra_lines: usize) -> Self {
        self.extra_lines = extra_lines;
        self
    }

    /// Limit long stacks to their oldest and newest frames (100 by default).
    /// Zero shows every frame. Like Python Rich, positive limits have a
    /// minimum of four and reserve half the limit, rounded down, for each end.
    #[must_use]
    pub fn max_frames(mut self, max_frames: usize) -> Self {
        self.max_frames = if max_frames == 0 {
            0
        } else {
            max_frames.max(4)
        };
        self
    }

    /// Show only the location for frames in this file or directory.
    /// Repeat to suppress several paths. Matching uses path components and
    /// does not require the source files to exist.
    #[must_use]
    pub fn suppress_path(mut self, path: impl AsRef<Path>) -> Self {
        self.suppressed_paths.push(source_path(path.as_ref()));
        self
    }

    /// Highlight frame source with the selected [`Syntax`](super::Syntax) theme.
    /// The filename and first line identify the language. Frames with no filename
    /// use Rust. Unknown themes fall back to the built-in compatibility theme.
    #[cfg(feature = "syntax")]
    #[must_use]
    pub fn source_theme(mut self, theme: impl Into<String>) -> Self {
        self.source_theme = Some(theme.into());
        self
    }

    #[must_use]
    pub fn show_locals(mut self, show: bool) -> Self {
        self.show_locals = show;
        self
    }

    /// Push a frame (builder-style).
    pub fn push_frame(&mut self, frame: TracebackFrame) {
        self.frames.push(LocatedFrame::new(frame));
    }

    /// Add a frame with an inclusive, one-based source column range on its
    /// error line. Columns count Unicode scalar values in the original source;
    /// a tab is one source character. The first column appears in the location
    /// header, including when source is unavailable. Visible characters in the
    /// range are underlined over their existing syntax colors.
    ///
    /// A zero start, reversed range, or unknown line leaves the frame unmarked.
    pub fn push_frame_with_columns(
        &mut self,
        frame: TracebackFrame,
        columns: RangeInclusive<usize>,
    ) {
        let mut entry = LocatedFrame::new(frame);
        entry.set_columns(columns);
        self.frames.push(entry);
    }

    /// Capture the current call stack and create a traceback.
    ///
    /// This is the primary way to create a Traceback from an actual runtime
    /// error. It captures the current backtrace and converts it to frames.
    ///
    /// # Arguments
    /// * `exception_type` - The type/name of the exception (e.g., `PanicError`)
    /// * `exception_message` - The error message
    ///
    /// # Example
    /// ```ignore
    /// let traceback = Traceback::capture("ConnectionError", "failed to connect");
    /// console.print_exception(&traceback);
    /// ```
    ///
    /// Requires the `backtrace` feature.
    #[cfg(feature = "backtrace")]
    #[must_use]
    pub fn capture(
        exception_type: impl Into<String>,
        exception_message: impl Into<String>,
    ) -> Self {
        let bt = BT::new();
        Self::from_backtrace(&bt, exception_type, exception_message)
    }

    /// Create a Traceback from an existing `backtrace::Backtrace`.
    ///
    /// This is useful when you have a backtrace from a panic handler or
    /// error type that provides its own backtrace.
    ///
    /// # Arguments
    /// * `bt` - The backtrace to convert
    /// * `exception_type` - The type/name of the exception
    /// * `exception_message` - The error message
    ///
    /// Requires the `backtrace` feature.
    #[cfg(feature = "backtrace")]
    #[must_use]
    pub fn from_backtrace(
        bt: &BT,
        exception_type: impl Into<String>,
        exception_message: impl Into<String>,
    ) -> Self {
        let mut report = Self::new(Vec::new(), exception_type, exception_message);
        report.frames = Self::parse_backtrace(bt);
        report
    }

    /// Parse a backtrace into `TracebackFrame` list.
    ///
    /// Filter recognized runtime frames. An unsymbolized frame still carries
    /// a useful instruction pointer, especially in stripped release builds.
    #[cfg(feature = "backtrace")]
    fn parse_backtrace(bt: &BT) -> Vec<LocatedFrame> {
        let mut frames = Vec::new();

        for frame in bt.frames() {
            let ip = frame.ip();
            if ip.is_null() {
                continue;
            }

            // Prefer the capture's symbol information. Resolve an unresolved
            // frame on a copy so callers retain the original backtrace.
            let mut resolved;
            let symbols = if frame.symbols().is_empty() {
                resolved = frame.clone();
                resolved.resolve();
                resolved.symbols()
            } else {
                frame.symbols()
            };
            if symbols.is_empty() {
                frames.push(LocatedFrame::new(TracebackFrame::new(format!("{ip:p}"), 0)));
            }

            for symbol in symbols {
                let name = if let Some(name) = symbol.name() {
                    // Alternate demangling omits Rust crate disambiguators.
                    // This also makes the runtime prefix filter work on v0 symbols.
                    let name = format!("{name:#}");
                    if Self::is_internal_frame(&name) {
                        continue;
                    }
                    Self::demangle_name(&name)
                } else {
                    format!("{ip:p}")
                };
                let mut frame = TracebackFrame::new(name, symbol.lineno().unwrap_or(0) as usize);
                if let Some(path) = symbol.filename() {
                    frame = frame.filename(path.display().to_string());
                }
                let mut entry = LocatedFrame::new(frame);
                if let Some(column) = symbol.colno() {
                    let column = column as usize;
                    entry.set_columns(column..=column);
                }
                frames.push(entry);
            }
        }

        // Reverse so most recent call is last (like Python)
        frames.reverse();
        frames
    }

    /// Check if a frame name is internal/runtime that should be filtered.
    #[cfg(feature = "backtrace")]
    fn is_internal_frame(name: &str) -> bool {
        // Filter common runtime prefixes
        let internal_prefixes = [
            "std::",
            "core::",
            "alloc::",
            "backtrace::",
            "log::",
            "tracing::",
            "tracing_subscriber::",
            "rich_rust::logging::",
            "rich_rust::renderables::traceback::",
            "<alloc::",
            "<core::",
            "<std::",
            "rust_begin_unwind",
            "__rust_",
            "_start",
            "__libc_",
            "clone",
        ];

        for prefix in internal_prefixes {
            if name.starts_with(prefix) {
                return true;
            }
        }

        // Filter Traceback's own capture functions
        name.contains("Traceback::capture") || name.contains("Traceback::from_backtrace")
    }

    /// Simplify/demangle a function name for display.
    #[cfg(feature = "backtrace")]
    fn demangle_name(name: &str) -> String {
        // The backtrace crate already demangles, but we can simplify further
        let name = name.to_string();

        // Remove hash suffixes like ::h1234567890abcdef
        if let Some(pos) = name.rfind("::h")
            && name[pos + 3..].chars().all(|c| c.is_ascii_hexdigit())
        {
            return name[..pos].to_string();
        }

        name
    }

    /// Get source for a frame, preferring provided context over filesystem.
    ///
    /// Returns `Some((source, first_line))` if source is available,
    /// `None` if no source can be obtained.
    fn get_frame_source<'a>(&self, frame: &'a TracebackFrame) -> Option<(Cow<'a, str>, usize)> {
        use std::fs::{self, File};
        use std::io::{BufRead, BufReader};

        if let Some(source) = &frame.source_context {
            return Some((Cow::Borrowed(source), frame.source_first_line));
        }

        let path = Path::new(frame.filename.as_deref()?);
        if !fs::metadata(path).ok()?.is_file() {
            return None;
        }
        #[cfg(unix)]
        let file = {
            use rustix::fs::{Mode, OFlags, open};
            // A path can be replaced with a FIFO between metadata and open.
            let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC | OFlags::NOCTTY;
            File::from(open(path, flags, Mode::empty()).ok()?)
        };
        #[cfg(not(unix))]
        let file = File::open(path).ok()?;
        if !file.metadata().ok()?.is_file() {
            return None;
        }

        let first = frame.line.saturating_sub(self.extra_lines).max(1);
        #[cfg(feature = "syntax")]
        let first = if self.source_theme.is_some() {
            // The first line selects the grammar, and earlier lines can open
            // a multiline token that is still active in the excerpt.
            1
        } else {
            first
        };
        let last = frame.line.saturating_add(self.extra_lines);
        let mut reader = BufReader::new(file);
        for _ in 1..first {
            if reader.skip_until(b'\n').ok()? == 0 {
                break;
            }
        }
        let mut source = String::new();
        for _ in first..=last {
            if reader.read_line(&mut source).ok()? == 0 {
                break;
            }
        }
        Some((Cow::Owned(source), first))
    }
}

impl Traceback {
    fn source_rows(
        &self,
        entry: &LocatedFrame,
        source: &str,
        first_line: usize,
        start: usize,
        end: usize,
    ) -> Vec<Vec<Segment<'static>>> {
        let frame = &entry.frame;
        let start_idx = start - first_line;
        let count = end - start + 1;
        #[cfg(feature = "syntax")]
        if let Some(theme) = &self.source_theme {
            use super::Syntax;

            let error_line = frame.line - first_line + 1;
            let mut syntax = if let Some(filename) = &frame.filename {
                Syntax::from_source_path(source, filename)
            } else {
                Syntax::new(source, "rust")
            }
            .theme(theme)
            .line_range(start_idx + 1..=end - first_line + 1)
            .stylize_range(
                Style::new().bold(),
                (error_line, 0)..(error_line, usize::MAX),
            );
            if (start..=end).contains(&frame.line)
                && let Some(columns) = &entry.columns
                && let Some(line) = source.lines().nth(error_line - 1)
                && let Some(columns) = syntax_columns(line, columns, error_line == 1)
            {
                syntax = syntax.stylize_range(
                    Style::new().underline(),
                    (error_line, columns.start)..(error_line, columns.end),
                );
            }
            let mut rows = split_lines(syntax.render_for_console(0).into_iter());
            // A selected range emits a line ending after its last source row.
            rows.truncate(count);
            return rows;
        }

        source
            .lines()
            .skip(start_idx)
            .take(count)
            .zip(start..=end)
            .map(|(code, line)| {
                if line == frame.line
                    && let Some(columns) = &entry.columns
                {
                    let mut text = Text::styled(code, Style::new().bold());
                    text.stylize(columns.start, columns.end, Style::new().underline());
                    return text
                        .render("")
                        .into_iter()
                        .map(Segment::into_owned)
                        .collect();
                }
                vec![Segment::new(
                    code.to_owned(),
                    (line == frame.line).then(|| Style::new().bold()),
                )]
            })
            .collect()
    }

    fn write_frames<'a>(
        &'a self,
        output: &mut DiagnosticRows<'_>,
        mut source_for: impl FnMut(&'a TracebackFrame) -> Option<(Cow<'a, str>, usize)>,
    ) -> ControlFlow<()> {
        if output.remaining == 0 {
            return ControlFlow::Break(());
        }
        // Define styles for traceback components
        let file_style = Style::parse("cyan").ok();
        let lineno_style = Style::parse("bright_blue").ok();
        let func_style = Style::parse("bright_green").ok();
        let separator_style = None;
        let dim_style = Style::parse("dim").ok();
        let exception_type_style = Style::parse("bold bright_red").ok();

        let count = self.frames.len();
        let half = self.max_frames / 2;
        let hidden = if self.max_frames == 0 {
            0
        } else {
            count.saturating_sub(2 * half)
        };
        let head = if hidden == 0 { count } else { half };
        let visible = self.frames[..head]
            .iter()
            .chain(&self.frames[head + hidden..]);
        for (index, entry) in visible.enumerate() {
            let frame = &entry.frame;
            if hidden > 0 && index == head {
                output.push_line(vec![Segment::new(
                    format!("... {hidden} frames hidden ..."),
                    dim_style.clone(),
                )])?;
            }
            let mut header = if let Some(filename) = &frame.filename {
                vec![Segment::new(filename.clone(), file_style.clone())]
            } else {
                vec![
                    Segment::new("in ", separator_style.clone()),
                    Segment::new(frame.name.clone(), func_style.clone()),
                ]
            };
            if frame.line != 0 {
                header.push(Segment::new(":", separator_style.clone()));
                header.push(Segment::new(frame.line.to_string(), lineno_style.clone()));
                if let Some(columns) = &entry.columns {
                    header.push(Segment::new(":", separator_style.clone()));
                    header.push(Segment::new(
                        (columns.start + 1).to_string(),
                        lineno_style.clone(),
                    ));
                }
            }
            if frame.filename.is_some() {
                header.push(Segment::new(" in ", separator_style.clone()));
                header.push(Segment::new(frame.name.clone(), func_style.clone()));
            }
            output.push_line(header)?;
            if !self.suppressed_paths.is_empty()
                && let Some(filename) = &frame.filename
            {
                let path = source_path(Path::new(filename));
                if self
                    .suppressed_paths
                    .iter()
                    .any(|prefix| path.starts_with(prefix))
                {
                    continue;
                }
            }

            if frame.line != 0
                && let Some((source, first_line)) = source_for(frame)
            {
                output.push_line(vec![Segment::new(String::new(), None)])?;

                // Render source context with line numbers
                let requested_end = frame.line.saturating_add(self.extra_lines);
                let needed = requested_end.saturating_sub(first_line).saturating_add(1);
                let line_count = source.lines().take(needed).count();
                let last_line = first_line.saturating_add(line_count.saturating_sub(1));

                // Calculate which lines to show based on extra_lines
                let start = frame.line.saturating_sub(self.extra_lines).max(first_line);
                let end = requested_end.min(last_line);

                if line_count != 0 && start <= end && (first_line..=last_line).contains(&frame.line)
                {
                    // Keep the original number gutter even when only its first rows fit.
                    let visible_end = end.min(start.saturating_add(output.remaining - 1));
                    let rows = self.source_rows(entry, &source, first_line, start, visible_end);
                    let line_number_width = end.to_string().len() + 5;
                    for (line_no, code) in (start..=end).zip(rows) {
                        let is_error_line = line_no == frame.line;
                        let indicator = if is_error_line { "❱" } else { " " };

                        // Style for the indicator: bold red for error line, dim otherwise
                        let indicator_style = if is_error_line {
                            exception_type_style.clone() // reuse bold red
                        } else {
                            dim_style.clone()
                        };

                        let mut line = vec![
                            Segment::new(indicator.to_string(), indicator_style),
                            Segment::new(" ", None),
                            Segment::new(
                                format!("{line_no:<line_number_width$}"),
                                lineno_style.clone(),
                            ),
                        ];
                        line.extend(code);
                        output.push_line(line)?;
                    }
                }
            }

            if self.show_locals
                && let Some(locals) = frame.locals.as_ref()
                && !locals.is_empty()
            {
                let locals_key_style = Style::parse("dim").ok();
                let locals_value_style = Style::parse("cyan").ok();
                output.push_line(vec![Segment::new(String::new(), None)])?;
                output.push_line(vec![Segment::new("locals:", dim_style.clone())])?;
                for (k, v) in locals {
                    output.push_line(vec![
                        Segment::new("  ", None),
                        Segment::new(format!("{k}="), locals_key_style.clone()),
                        Segment::new(v.clone(), locals_value_style.clone()),
                    ])?;
                }
            }
        }

        ControlFlow::Continue(())
    }
}

/// Syntax marks are applied after removing a leading BOM and expanding tabs
/// at four-cell stops. Project the source range through those same operations.
#[cfg(feature = "syntax")]
fn syntax_columns(line: &str, columns: &Range<usize>, first_line: bool) -> Option<Range<usize>> {
    let mut columns = columns.clone();
    let mut line = line;
    if first_line && let Some(rest) = line.strip_prefix('\u{feff}') {
        line = rest;
        columns = columns.start.saturating_sub(1)..columns.end.saturating_sub(1);
    }
    if !line.contains('\t') {
        return Some(columns);
    }
    let mut marked = Text::new(line);
    marked.stylize(columns.start, columns.end, Style::new().underline());
    let expanded = marked.expand_tabs(4);
    expanded.spans().first().map(|span| span.start..span.end)
}

/// Render frame text only after the enclosing panel allocates its inner width.
struct FrameContent<'a> {
    report: &'a Traceback,
    max_rows: usize,
}

impl Renderable for FrameContent<'_> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let mut rows = DiagnosticRows::new(
            console,
            options.max_width,
            self.max_rows.min(options.render_height()),
        );
        let _ = self
            .report
            .write_frames(&mut rows, |frame| self.report.get_frame_source(frame));
        rows.segments
    }
}

/// Physical terminal rows remaining in the report or in its stack panel.
struct DiagnosticRows<'a> {
    console: &'a Console,
    width: usize,
    remaining: usize,
    segments: Vec<Segment<'static>>,
}

impl<'a> DiagnosticRows<'a> {
    fn new(console: &'a Console, width: usize, remaining: usize) -> Self {
        Self {
            console,
            width,
            remaining,
            segments: Vec::new(),
        }
    }

    fn push_line(&mut self, line: Vec<Segment<'static>>) -> ControlFlow<()> {
        let segments = wrap_diagnostic_line(line, self.console, self.width, self.remaining);
        self.append(segments)
    }

    // Panels and wrapped diagnostic lines both include a final line terminator.
    fn append(&mut self, segments: Vec<Segment<'static>>) -> ControlFlow<()> {
        if self.remaining == usize::MAX {
            self.segments.extend(segments);
            return ControlFlow::Continue(());
        }
        let mut lines = split_lines(segments.into_iter());
        if lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
        for line in lines.into_iter().take(self.remaining) {
            self.segments.extend(line);
            self.segments.push(Segment::line());
            self.remaining -= 1;
        }
        if self.remaining == 0 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }
}

/// Wrap diagnostic text without treating error messages as markup.
fn wrap_diagnostic_line(
    mut line: Vec<Segment<'static>>,
    console: &Console,
    width: usize,
    height: usize,
) -> Vec<Segment<'static>> {
    if width == 0 || height == 0 {
        return Vec::new();
    }

    if line_length(&line) <= width
        && line
            .iter()
            .all(|segment| !segment.text.contains(['\n', '\t']))
    {
        // Keep the established wide-terminal segment stream unchanged.
        line.push(Segment::line());
        return line;
    }

    let mut text = Text::new("");
    text.tab_size = console.tab_size();
    for segment in line {
        if let Some(style) = segment.style {
            text.append_styled(&segment.text, style);
        } else {
            text.append(&segment.text);
        }
    }

    let rows = if height == usize::MAX {
        text.wrap(width)
    } else {
        text.wrap_visible(width, height, text.justify, text.overflow, text.no_wrap)
    };
    rows.into_iter()
        .flat_map(|line| {
            let segments = line
                .render("")
                .into_iter()
                .map(Segment::into_owned)
                .collect();
            let mut segments = adjust_line_length(segments, width, None, false);
            segments.push(Segment::line());
            segments
        })
        .collect()
}

impl Renderable for Traceback {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let width = options.max_width;
        let height = options.render_height_limit();
        if width == 0 || height == Some(0) {
            return Vec::new();
        }

        let mut rows = DiagnosticRows::new(console, width, height.unwrap_or(usize::MAX));
        if self.show_empty_stack || !self.frames.is_empty() {
            let panel = Panel::default()
                .title(self.title.clone())
                .border_style(Style::parse("red").unwrap_or_default())
                .width(width);
            let max_rows = height.map_or(usize::MAX, |height| {
                // Most titles occupy a single border row. A custom multiline
                // title may wrap the border across rows even before the body.
                let title_rows = if self.title.plain().contains('\n') {
                    Renderable::render(&panel, console, &options.update_height(1))
                        .iter()
                        .map(|s| s.text.bytes().filter(|&b| b == b'\n').count())
                        .sum()
                } else {
                    1
                };
                height.saturating_sub(title_rows)
            });
            let panel = panel.with_renderable(FrameContent {
                report: self,
                max_rows,
            });
            // Height belongs to the complete report, including the error chain.
            let panel_options = options.for_flow(height.unwrap_or(usize::MAX));
            if rows
                .append(
                    Renderable::render(&panel, console, &panel_options)
                        .into_iter()
                        .map(Segment::into_owned)
                        .collect(),
                )
                .is_break()
            {
                return rows.segments;
            }
        }

        if rows
            .push_line(vec![
                Segment::new(
                    format!("{}: ", self.exception_type),
                    Style::parse("bold bright_red").ok(),
                ),
                Segment::new(self.exception_message.clone(), None),
            ])
            .is_break()
        {
            return rows.segments;
        }
        for source in &self.sources {
            if rows
                .push_line(vec![
                    Segment::new("Caused by: ", Style::parse("bold").ok()),
                    Segment::new(source.clone(), None),
                ])
                .is_break()
            {
                return rows.segments;
            }
        }
        if let Some(end) = self.source_chain_end {
            let message = match end {
                SourceChainEnd::Cycle => "[error source cycle detected]".to_string(),
                SourceChainEnd::Limit => {
                    format!("[error source chain truncated after {MAX_ERROR_SOURCES} sources]")
                }
            };
            let _ = rows.push_line(vec![Segment::new(message, Style::parse("dim").ok())]);
        }

        rows.segments
    }
}

/// Convenience helper mirroring Python Rich's `Console.print_exception`.
///
/// Rust doesn't have a standardized structured backtrace API across error
/// types, so this helper prints a provided [`Traceback`] renderable. For automatic
/// capture, use [`Traceback::capture`] (feature `backtrace`).
pub fn print_exception(console: &Console, traceback: &Traceback) {
    console.print_exception(traceback);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::cell_len;
    use crate::style::Attributes;
    use std::fmt;

    #[derive(Debug)]
    struct ContextError {
        message: &'static str,
        source: Box<dyn Error>,
    }

    impl fmt::Display for ContextError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(self.message)
        }
    }

    impl Error for ContextError {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(self.source.as_ref())
        }
    }

    fn render_to_text(traceback: &Traceback, width: usize) -> String {
        let console = Console::new();
        let options = ConsoleOptions {
            max_width: width,
            ..Default::default()
        };
        let segments = traceback.render(&console, &options);
        segments.iter().map(|s| s.text.as_ref()).collect()
    }

    #[test]
    fn frame_limit_keeps_both_ends_and_the_exception() {
        let frames: Vec<_> = (0..7)
            .map(|n| TracebackFrame::new(format!("call_{n}"), n + 1))
            .collect();
        let report = Traceback::new(frames, "Failure", "unexpected EOF");
        for limit in [1, 4, 5] {
            let output = render_to_text(&report.clone().max_frames(limit), 80);
            let visible = [
                "call_0",
                "call_1",
                "3 frames hidden",
                "call_5",
                "call_6",
                "unexpected EOF",
            ];
            assert!(
                visible
                    .iter()
                    .map(|word| output.find(word).unwrap())
                    .is_sorted()
            );
            for name in ["call_2", "call_3", "call_4"] {
                assert!(!output.contains(name));
            }
        }
        for limit in [0, 8, usize::MAX] {
            let output = render_to_text(&report.clone().max_frames(limit), 80);
            assert!(output.contains("call_3"));
            assert!(!output.contains("frames hidden"));
        }
        let deep = Traceback::new(
            (0..102)
                .map(|i| TracebackFrame::new("f", i))
                .collect::<Vec<_>>(),
            "Error",
            "deep",
        );
        assert!(render_to_text(&deep, 80).contains("2 frames hidden"));
    }

    #[test]
    fn suppressed_frames_keep_locations_and_skip_embedded_source_and_locals() {
        let frame = |filename: &str, name: &str| {
            TracebackFrame::new(name, 1)
                .filename(filename)
                .source_context(format!("code_{name}"), 1)
                .locals(vec![("local".to_owned(), format!("value_{name}"))])
        };
        let report = Traceback::new(
            vec![
                frame("vendor/lib.rs", "library"),
                frame("vendor/../app/main.rs", "app"),
                frame("vendor-extra/lib.rs", "other"),
                frame("generated.rs", "generated"),
            ],
            "Error",
            "broken",
        )
        .suppress_path("./vendor")
        .suppress_path("generated.rs")
        .show_locals(true);
        let output = render_to_text(&report, 80);
        for name in ["library", "generated"] {
            assert!(output.contains(&format!("in {name}")));
            assert!(!output.contains(&format!("code_{name}")));
            assert!(!output.contains(&format!("value_{name}")));
        }
        for name in ["app", "other"] {
            assert!(output.contains(&format!("code_{name}")));
            assert!(output.contains(&format!("value_{name}")));
        }
        assert!(output.contains("broken"));
    }

    #[test]
    fn from_error_preserves_real_sources_without_inventing_a_stack() {
        let report = {
            let error = ContextError {
                message: "loading configuration",
                source: Box::new(ContextError {
                    message: "reading settings.toml",
                    source: Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "permission denied",
                    )),
                }),
            };
            Traceback::from_error(&error)
        };
        let expected = concat!(
            "Error: loading configuration\n",
            "Caused by: reading settings.toml\n",
            "Caused by: permission denied\n",
        );
        assert_eq!(render_to_text(&report, 80), expected);
        assert_eq!(
            render_to_text(&report, 80),
            expected,
            "rendering is repeatable"
        );
        assert_eq!(
            render_to_text(&report.exception_type("ConfigError"), 80),
            expected.replacen("Error:", "ConfigError:", 1)
        );
    }

    #[test]
    fn from_error_accepts_borrowed_error_messages_and_copies_them() {
        #[derive(Debug)]
        struct BorrowedError<'a>(&'a str);
        impl fmt::Display for BorrowedError<'_> {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str(self.0)
            }
        }
        impl Error for BorrowedError<'_> {}

        let report = {
            let message = String::from("[literal] cannot connect");
            Traceback::from_error(&BorrowedError(&message))
        };
        assert_eq!(
            render_to_text(&report, 80),
            "Error: [literal] cannot connect\n"
        );
    }

    #[test]
    fn cyclic_sources_stop_with_a_visible_notice() {
        #[derive(Debug)]
        struct CyclicError(u8);
        impl fmt::Display for CyclicError {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "cycle {}", self.0)
            }
        }
        impl Error for CyclicError {
            fn source(&self) -> Option<&(dyn Error + 'static)> {
                Some(self)
            }
        }

        let report = Traceback::from_error(&CyclicError(1));
        let output = render_to_text(&report, 80);
        assert!(output.starts_with("Error: cycle 1\n"));
        assert!(output.ends_with("[error source cycle detected]\n"));
        // A compiler may emit separate vtables for the initial coercion and source().
        assert!(output.lines().count() <= 3);
    }

    #[test]
    fn identical_messages_from_distinct_sources_are_retained() {
        let error = ContextError {
            message: "same message",
            source: Box::new(ContextError {
                message: "same message",
                source: Box::new(std::io::Error::other("same message")),
            }),
        };
        assert_eq!(
            render_to_text(&Traceback::from_error(&error), 80),
            "Error: same message\nCaused by: same message\nCaused by: same message\n"
        );
    }

    #[test]
    fn inline_sources_with_shared_addresses_are_not_mistaken_for_cycles() {
        #[derive(Debug)]
        struct RootError(u8);
        impl fmt::Display for RootError {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "root failure {}", self.0)
            }
        }
        impl Error for RootError {}

        #[derive(Debug)]
        #[repr(transparent)]
        struct Wrapper(RootError);
        impl fmt::Display for Wrapper {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("outer context")
            }
        }
        impl Error for Wrapper {
            fn source(&self) -> Option<&(dyn Error + 'static)> {
                Some(&self.0)
            }
        }

        let error = Wrapper(RootError(7));
        assert_eq!(
            render_to_text(&Traceback::from_error(&error), 80),
            "Error: outer context\nCaused by: root failure 7\n"
        );
    }

    #[test]
    fn deep_error_chains_are_bounded_and_report_the_omission() {
        #[derive(Debug)]
        struct Chain {
            number: usize,
            next: Option<Box<Self>>,
        }
        impl fmt::Display for Chain {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "stage {}", self.number)
            }
        }
        impl Error for Chain {
            fn source(&self) -> Option<&(dyn Error + 'static)> {
                self.next.as_deref().map(|next| next as &dyn Error)
            }
        }

        let mut error = Chain {
            number: 80,
            next: None,
        };
        for number in (0..80).rev() {
            error = Chain {
                number,
                next: Some(Box::new(error)),
            };
        }
        let output = render_to_text(&Traceback::from_error(&error), 80);
        assert!(output.starts_with("Error: stage 0\nCaused by: stage 1\n"));
        assert!(output.contains("Caused by: stage 64\n"));
        assert!(!output.contains("stage 65\n"));
        assert!(output.ends_with("[error source chain truncated after 64 sources]\n"));
        assert_eq!(output.lines().count(), 66);
    }

    #[test]
    fn missing_source_locations_and_wrapped_function_names_are_preserved() {
        let path = "/missing/build/source/configuration.rs";
        let function = "load_configuration_with_a_meaningful_tail";
        let report = Traceback::new(
            vec![TracebackFrame::new(function, 42).filename(path)],
            "ConfigError",
            "failed",
        );
        let console = Console::builder().width(24).safe_box(true).build();
        let segments = report.render(&console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(plain.lines().all(|line| cell_len(line) <= 24));
        assert!(
            plain.starts_with('+'),
            "active console must select ASCII borders"
        );
        let colored_text = |color: &str| {
            let color = Style::parse(color).unwrap().color;
            segments
                .iter()
                .filter(|segment| {
                    segment
                        .style
                        .as_ref()
                        .is_some_and(|style| style.color == color)
                })
                .map(|segment| segment.text.as_ref())
                .collect::<String>()
        };
        assert_eq!(colored_text("cyan"), path);
        assert_eq!(colored_text("bright_green"), function);
        assert_eq!(colored_text("bright_blue"), "42");
    }

    #[test]
    fn error_chains_wrap_inside_panels_without_losing_unicode_or_styles() {
        let error = ContextError {
            message: "配置失敗しました",
            source: Box::new(std::io::Error::other("根本原因です")),
        };
        let report = Traceback::from_error(&error);
        let panel = Panel::default().with_renderable(&report);
        let console = Console::builder().width(16).build();
        let segments = Renderable::render(&panel, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(plain.lines().all(|line| cell_len(line) <= 16), "{plain:?}");
        let japanese: String = plain
            .chars()
            .filter(|character| {
                !character.is_ascii() && !matches!(character, '╭' | '╮' | '╰' | '╯' | '│' | '─')
            })
            .collect();
        assert_eq!(japanese, "配置失敗しました根本原因です");
        assert!(segments.iter().any(|segment| {
            segment.text.contains("Error:")
                && segment.style.as_ref().is_some_and(|style| {
                    style.attributes.contains(Attributes::BOLD)
                        && style.color == Style::parse("bright_red").unwrap().color
                })
        }));
        for width in 0..=12 {
            let output = render_to_text(&report, width);
            assert!(output.lines().all(|line| cell_len(line) <= width));
            if width == 0 {
                assert_eq!(output, "");
            }
        }
    }

    #[test]
    fn explicit_frames_can_be_attached_to_error_reports() {
        let error = std::io::Error::other("connection failed");
        let mut report = Traceback::from_error(&error);
        report.push_frame(TracebackFrame::new("connect", 7).filename("missing/client.rs"));
        let output = render_to_text(&report, 80);
        assert!(output.contains("Traceback"));
        assert!(output.contains("missing/client.rs:7 in connect"));
        assert!(output.ends_with("Error: connection failed\n"));
    }

    #[test]
    fn viewport_stops_source_lookup_as_soon_as_a_frame_fills_it() {
        let report = Traceback::new(
            vec![
                TracebackFrame::new("first", 1),
                TracebackFrame::new("hidden", 2),
            ],
            "Error",
            "failed",
        );
        let console = Console::new();
        let mut rows = DiagnosticRows::new(&console, 40, 1);
        let result = report.write_frames(&mut rows, |_| panic!("offscreen source read"));
        assert!(result.is_break());
        assert_eq!(
            rows.segments
                .iter()
                .map(|s| s.text.as_ref())
                .collect::<String>(),
            "in first:1\n"
        );

        let mut rows = DiagnosticRows::new(&console, 40, 2);
        let mut reads = Vec::new();
        let result = report.write_frames(&mut rows, |frame| {
            reads.push(frame.name.as_str());
            Some((Cow::Borrowed("code"), 1))
        });
        assert!(result.is_break());
        assert_eq!(reads, ["first"]);
    }

    #[test]
    fn bounded_tracebacks_match_the_styled_scrolling_prefix() {
        let source = (90..=102)
            .map(|line| format!("call_界({line});"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut report = Traceback::from_error(&ContextError {
            message: "outer context",
            source: Box::new(std::io::Error::other("root cause")),
        })
        .extra_lines(5)
        .show_locals(true);
        report.push_frame(
            TracebackFrame::new("long_function_name", 98)
                .filename("embedded.rs")
                .source_context(source, 90)
                .locals(vec![("wide".to_owned(), "a\tb\nc".to_owned())]),
        );
        report.push_frame(TracebackFrame::new("last", 2));
        let report = report.title("First title row\nsecond title row");
        let console = Console::builder().width(80).tab_size(4).build();
        for width in [1, 2, 5, 11, 24, 80] {
            let options = console.options().update_width(width);
            let mut full = split_lines(report.render(&console, &options).into_iter());
            full.pop(); // The final line terminator ends the preceding row.
            for height in 0..=full.len() + 1 {
                let visible = report.render(&console, &options.update_dimensions(width, height));
                let mut lines = split_lines(visible.into_iter());
                lines.pop();
                assert_eq!(lines, full[..height.min(full.len())], "{width} x {height}");
            }
        }
    }

    #[test]
    fn diagnostic_height_limits_clip_only_when_explicitly_requested() {
        let error = ContextError {
            message: "outer context",
            source: Box::new(std::io::Error::other("root cause")),
        };
        let report = Traceback::from_error(&error);
        let console = Console::new();
        let mut options = console.options().update_width(80);
        options.max_height = 1;
        let full: String = report
            .render(&console, &options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(full.lines().count(), 2, "ordinary output must scroll");
        options.height = Some(10);
        let clipped: String = report
            .render(&console, &options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(clipped, "Error: outer context\n");
        options.height = Some(0);
        assert_eq!(report.render(&console, &options), [] as [Segment<'_>; 0]);
    }

    #[test]
    fn unknown_source_lines_preserve_frame_headers_and_locals_without_lookup() {
        let report = Traceback::new(
            vec![
                TracebackFrame::new("0xabcdef", 0).locals(vec![("key".into(), "value".into())]),
                TracebackFrame::new("named", 0).filename("app.rs"),
            ],
            "Error",
            "diagnostic",
        )
        .show_locals(true);
        let console = Console::new();
        let mut rows = DiagnosticRows::new(&console, 80, usize::MAX);
        let _ = report.write_frames(&mut rows, |_| panic!("unknown line has no source excerpt"));
        let text: String = rows.segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("in 0xabcdef\n"));
        assert!(text.contains("app.rs in named\n"));
        assert!(text.contains("key=value"));
        assert!(!text.contains(":0"));
    }

    #[test]
    fn source_context_bounds_do_not_overflow_during_error_reporting() {
        let report = Traceback::new(
            vec![
                TracebackFrame::new("last", usize::MAX)
                    .source_context("last line\nbeyond", usize::MAX),
            ],
            "Error",
            "failure",
        )
        .extra_lines(usize::MAX);
        let output = render_to_text(&report, 80);
        assert!(output.contains("last line"));
        assert!(!output.contains("beyond"));
        assert!(output.ends_with("Error: failure\n"));
    }

    #[test]
    fn frame_without_source_shows_minimal_info() {
        let frame = TracebackFrame::new("my_func", 42);
        let traceback = Traceback::new(vec![frame], "Error", "something went wrong");

        let output = render_to_text(&traceback, 80);
        assert!(output.contains("my_func"));
        assert!(output.contains("42"));
        assert!(output.contains("Error: something went wrong"));
    }

    #[test]
    fn frame_with_source_context_renders_code() {
        let source = "fn main() {\n    let x = 1;\n    return Err(\"oops\");\n    let y = 2;\n}";
        let frame = TracebackFrame::new("main", 3).source_context(source, 1);
        let traceback = Traceback::new(vec![frame], "PanicError", "oops").extra_lines(1);

        let output = render_to_text(&traceback, 80);

        // Should show the error line with indicator
        assert!(output.contains("❱"));
        assert!(output.contains("return Err"));

        // Should show context lines (extra_lines=1)
        assert!(output.contains("let x = 1"));
        assert!(output.contains("let y = 2"));

        // Should show exception info
        assert!(output.contains("PanicError: oops"));
    }

    #[cfg(feature = "syntax")]
    #[test]
    fn themed_frame_source_preserves_lexer_state_and_original_numbers() {
        use crate::color::Color;
        use crate::style::Attributes;

        let frame = TracebackFrame::new("report", 52)
            .filename("embedded.rs")
            .source_context("let x = r#\"open\n  still inside\n\"#; 42;", 51);
        let report =
            Traceback::new(vec![frame], "Error", "message").source_theme("python-rich-default");
        let console = Console::new();
        let mut output = DiagnosticRows::new(&console, 80, usize::MAX);
        let _ = report.write_frames(&mut output, |frame| report.get_frame_source(frame));
        let rows = split_lines(output.segments.into_iter());
        let row = rows
            .iter()
            .find(|row| row.iter().any(|s| s.text.contains("still inside")))
            .unwrap();
        let code = row
            .iter()
            .find(|s| s.text.contains("still inside"))
            .unwrap();
        let style = code.style.as_ref().unwrap();
        assert_eq!(style.color, Some(Color::from_rgb(230, 219, 116)));
        assert!(style.attributes.contains(Attributes::BOLD));
        assert!(row.iter().any(|s| s.text.trim() == "52"));
        assert!(row.iter().any(|s| s.text == "❱"));
        assert!(rows.iter().flatten().all(|s| !s.text.contains("let x")));
    }

    #[test]
    fn file_excerpts_ignore_unrequested_bytes_and_match_embedded_context() {
        use std::io::Write;

        let path = std::env::temp_dir().join(format!("rich-excerpt-{}.rs", std::process::id()));
        let mut file = std::fs::File::create_new(&path).unwrap();
        let prefix = "let s = r#\"start\r\n\r\nraw contents\r\n\"#;\r\n";
        file.write_all(prefix.as_bytes()).unwrap();
        file.write_all(&[0xff]).unwrap();
        drop(file);
        let frame = TracebackFrame::new("report", 3).filename(path.to_string_lossy());
        let file_report = Traceback::new(vec![frame.clone()], "Error", "failure").extra_lines(1);
        let embedded = Traceback::new(vec![frame.source_context(prefix, 1)], "Error", "failure")
            .extra_lines(1);
        let check = |report: &Traceback, reference: &Traceback| {
            let console = Console::new();
            let options = console.options().update_width(80);
            assert_eq!(
                report.render(&console, &options),
                reference.render(&console, &options)
            );
            assert!(render_to_text(report, 80).contains("raw contents"));
        };
        check(&file_report, &embedded);
        #[cfg(feature = "syntax")]
        check(
            &file_report.source_theme("python-rich-default"),
            &embedded.source_theme("python-rich-default"),
        );
        std::fs::remove_file(path).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn traceback_skips_unopened_named_pipe_source() {
        use rustix::fs::{CWD, Mode, mkfifoat};
        use std::sync::mpsc;
        use std::time::Duration;

        let path = std::env::temp_dir().join(format!("rich-traceback-{}.fifo", std::process::id()));
        mkfifoat(CWD, &path, Mode::RUSR | Mode::WUSR).unwrap();
        let frame = TracebackFrame::new("report", 2).filename(path.to_string_lossy());
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            let report = Traceback::new(vec![frame], "Error", "failure");
            let _ = tx.send(render_to_text(&report, 80));
        });
        let result = rx.recv_timeout(Duration::from_secs(5));
        std::fs::remove_file(path).unwrap();
        let text = result.expect("traceback waited for a writer on a named pipe");
        worker.join().unwrap();
        assert!(text.contains("report"));
        assert!(text.contains("Error: failure"));
    }

    #[test]
    fn source_context_with_offset_first_line() {
        // Simulating a snippet from lines 10-14 of a larger file
        let source = "    fn helper() {\n        do_thing();\n        crash_here();\n    }\n";
        let frame = TracebackFrame::new("helper", 12).source_context(source, 10);
        let traceback = Traceback::new(vec![frame], "Error", "crashed").extra_lines(1);

        let output = render_to_text(&traceback, 80);

        // Should show line 12 with indicator
        assert!(output.contains("❱"));
        assert!(output.contains("12"));
        assert!(output.contains("crash_here"));

        // Should show context (lines 11 and 13)
        assert!(output.contains("11"));
        assert!(output.contains("do_thing"));
    }

    #[test]
    fn source_context_takes_priority_over_filename() {
        // Even if filename is set, source_context should be used
        let source = "custom source line";
        let frame = TracebackFrame::new("func", 1)
            .filename("/nonexistent/file.rs")
            .source_context(source, 1);
        let traceback = Traceback::new(vec![frame], "Error", "test");

        let output = render_to_text(&traceback, 80);

        // Should render the provided source, not try to read file
        assert!(output.contains("custom source line"));
        // Should still show filename in header
        assert!(output.contains("/nonexistent/file.rs"));
    }

    #[test]
    fn extra_lines_zero_shows_only_error_line() {
        let source = "line1\nline2\nline3\nline4\nline5";
        let frame = TracebackFrame::new("func", 3).source_context(source, 1);
        let traceback = Traceback::new(vec![frame], "Error", "test").extra_lines(0);

        let output = render_to_text(&traceback, 80);

        // Should show only line 3
        assert!(output.contains("line3"));
        assert!(output.contains("❱"));
        // Should not show other lines
        assert!(!output.contains("line1"));
        assert!(!output.contains("line5"));
    }

    #[test]
    fn multiple_frames_with_source_context() {
        let frame1 =
            TracebackFrame::new("outer", 2).source_context("fn outer() {\n    inner();\n}", 1);
        let frame2 =
            TracebackFrame::new("inner", 2).source_context("fn inner() {\n    fail();\n}", 1);

        let traceback = Traceback::new(vec![frame1, frame2], "PanicError", "boom");

        let output = render_to_text(&traceback, 80);

        // Both frames should be rendered
        assert!(output.contains("outer"));
        assert!(output.contains("inner"));
        assert!(output.contains("PanicError: boom"));
    }

    #[test]
    fn frame_builder_methods() {
        let frame = TracebackFrame::new("test", 10)
            .filename("src/lib.rs")
            .source_context("test code", 5);

        assert_eq!(frame.name, "test");
        assert_eq!(frame.line, 10);
        assert_eq!(frame.filename, Some("src/lib.rs".to_string()));
        assert_eq!(frame.source_context, Some("test code".to_string()));
        assert_eq!(frame.source_first_line, 5);
    }

    #[test]
    fn frame_locals_builder_and_rendering() {
        let frame = TracebackFrame::new("func", 1)
            .source_context("line1\nline2\nline3", 1)
            .locals(vec![
                ("user".to_string(), "\"alice\"".to_string()),
                ("retries".to_string(), "3".to_string()),
            ]);

        let traceback = Traceback::new(vec![frame], "Error", "msg")
            .extra_lines(0)
            .show_locals(true);

        let output = render_to_text(&traceback, 80);
        assert!(output.contains("locals:"));
        assert!(output.contains("user="));
        assert!(output.contains("alice"));
        assert!(output.contains("retries="));
    }

    #[test]
    fn source_first_line_minimum_is_one() {
        let frame = TracebackFrame::new("test", 1).source_context("code", 0);
        assert_eq!(frame.source_first_line, 1);
    }

    // =========================================================================
    // TracebackFrame Creation Tests (bd-201u)
    // =========================================================================

    #[test]
    fn test_frame_new_basic() {
        let frame = TracebackFrame::new("my_function", 42);
        assert_eq!(frame.name, "my_function");
        assert_eq!(frame.line, 42);
        assert!(frame.filename.is_none());
        assert!(frame.source_context.is_none());
        assert_eq!(frame.source_first_line, 1);
    }

    #[test]
    fn test_frame_new_with_string_type() {
        let name = String::from("owned_name");
        let frame = TracebackFrame::new(name, 100);
        assert_eq!(frame.name, "owned_name");
        assert_eq!(frame.line, 100);
    }

    #[test]
    fn test_frame_filename_builder() {
        let frame = TracebackFrame::new("func", 1).filename("src/main.rs");
        assert_eq!(frame.filename, Some("src/main.rs".to_string()));
    }

    #[test]
    fn test_frame_filename_with_owned_string() {
        let path = String::from("/path/to/file.rs");
        let frame = TracebackFrame::new("func", 1).filename(path);
        assert_eq!(frame.filename, Some("/path/to/file.rs".to_string()));
    }

    #[test]
    fn test_frame_source_context_builder() {
        let frame = TracebackFrame::new("func", 5).source_context("let x = 1;", 5);
        assert_eq!(frame.source_context, Some("let x = 1;".to_string()));
        assert_eq!(frame.source_first_line, 5);
    }

    #[test]
    fn test_frame_source_context_multiline() {
        let source = "fn foo() {\n    bar();\n}";
        let frame = TracebackFrame::new("foo", 2).source_context(source, 1);
        assert!(frame.source_context.unwrap().contains("bar()"));
    }

    #[test]
    fn test_frame_clone() {
        let frame = TracebackFrame::new("func", 10)
            .filename("test.rs")
            .source_context("code", 5);
        let cloned = frame.clone();
        assert_eq!(frame, cloned);
    }

    #[test]
    fn test_frame_eq() {
        let frame1 = TracebackFrame::new("func", 10);
        let frame2 = TracebackFrame::new("func", 10);
        assert_eq!(frame1, frame2);
    }

    #[test]
    fn test_frame_ne_different_name() {
        let frame1 = TracebackFrame::new("func_a", 10);
        let frame2 = TracebackFrame::new("func_b", 10);
        assert_ne!(frame1, frame2);
    }

    #[test]
    fn test_frame_ne_different_line() {
        let frame1 = TracebackFrame::new("func", 10);
        let frame2 = TracebackFrame::new("func", 20);
        assert_ne!(frame1, frame2);
    }

    #[test]
    fn test_frame_debug() {
        let frame = TracebackFrame::new("test", 1);
        let debug = format!("{frame:?}");
        assert!(debug.contains("TracebackFrame"));
        assert!(debug.contains("test"));
    }

    #[test]
    fn test_frame_chain_builder_pattern() {
        let frame = TracebackFrame::new("handler", 50)
            .filename("src/handlers/api.rs")
            .source_context("async fn handler() -> Result<()>", 50);

        assert_eq!(frame.name, "handler");
        assert_eq!(frame.line, 50);
        assert_eq!(frame.filename, Some("src/handlers/api.rs".to_string()));
        assert!(frame.source_context.is_some());
    }

    #[test]
    fn test_frame_empty_source_context() {
        let frame = TracebackFrame::new("func", 1).source_context("", 1);
        assert_eq!(frame.source_context, Some(String::new()));
    }

    // =========================================================================
    // Traceback Creation Tests
    // =========================================================================

    #[test]
    fn test_traceback_new_empty_frames() {
        let traceback = Traceback::new(Vec::new(), "Error", "message");
        assert_eq!(traceback.frames.len(), 0);
        assert_eq!(traceback.exception_type, "Error");
        assert_eq!(traceback.exception_message, "message");
    }

    #[test]
    fn test_traceback_new_from_vec() {
        let frames = vec![
            TracebackFrame::new("a", 1),
            TracebackFrame::new("b", 2),
            TracebackFrame::new("c", 3),
        ];
        let traceback = Traceback::new(frames, "TestError", "test");
        assert_eq!(traceback.frames.len(), 3);
    }

    #[test]
    fn test_traceback_title_builder() {
        let traceback = Traceback::new(vec![], "Error", "msg").title("Custom Title");
        // Just verify the method doesn't panic; title is stored internally
        let output = render_to_text(&traceback, 80);
        assert!(output.contains("Custom Title"));
    }

    #[test]
    fn test_traceback_extra_lines_builder() {
        let source = "a\nb\nc\nd\ne";
        let frame = TracebackFrame::new("func", 3).source_context(source, 1);
        let traceback = Traceback::new(vec![frame], "Error", "test").extra_lines(2);

        let output = render_to_text(&traceback, 80);
        // With extra_lines=2, should show lines 1-5 (all of them)
        assert!(output.contains('a'));
        assert!(output.contains('e'));
    }

    #[test]
    fn test_traceback_push_frame() {
        let mut traceback = Traceback::new(vec![], "Error", "test");
        assert_eq!(traceback.frames.len(), 0);

        traceback.push_frame(TracebackFrame::new("added", 1));
        assert_eq!(traceback.frames.len(), 1);
        assert_eq!(traceback.frames[0].frame.name, "added");
    }

    #[test]
    fn test_traceback_clone() {
        let traceback = Traceback::new(vec![TracebackFrame::new("func", 1)], "Error", "message");
        let cloned = traceback.clone();
        assert_eq!(traceback.exception_type, cloned.exception_type);
        assert_eq!(traceback.exception_message, cloned.exception_message);
        assert_eq!(traceback.frames.len(), cloned.frames.len());
    }

    #[test]
    fn test_traceback_eq() {
        let tb1 = Traceback::new(vec![TracebackFrame::new("f", 1)], "E", "m");
        let tb2 = Traceback::new(vec![TracebackFrame::new("f", 1)], "E", "m");
        assert_eq!(tb1, tb2);
    }

    // =========================================================================
    // Rendering Tests (bd-21eb)
    // =========================================================================

    #[test]
    fn test_render_single_frame_no_source() {
        let traceback = Traceback::new(
            vec![TracebackFrame::new("single_func", 99)],
            "SingleError",
            "single message",
        );
        let output = render_to_text(&traceback, 80);

        assert!(output.contains("single_func"));
        assert!(output.contains("99"));
        assert!(output.contains("SingleError: single message"));
    }

    #[test]
    fn test_render_multi_frame_order() {
        let traceback = Traceback::new(
            vec![
                TracebackFrame::new("first", 1),
                TracebackFrame::new("second", 2),
                TracebackFrame::new("third", 3),
            ],
            "Error",
            "test",
        );
        let output = render_to_text(&traceback, 80);

        // All frames should appear
        assert!(output.contains("first"));
        assert!(output.contains("second"));
        assert!(output.contains("third"));
    }

    #[test]
    fn test_render_exception_display_bold_red() {
        let traceback = Traceback::new(vec![], "ValueError", "invalid value");
        let console = Console::new();
        let options = ConsoleOptions {
            max_width: 80,
            ..Default::default()
        };
        let segments = traceback.render(&console, &options);

        // Find the exception type segment
        let exception_seg = segments.iter().find(|s| s.text.contains("ValueError"));
        assert!(exception_seg.is_some());
    }

    #[test]
    fn test_render_source_context_line_numbers() {
        let source = "line1\nline2\nline3";
        let frame = TracebackFrame::new("func", 2).source_context(source, 1);
        let traceback = Traceback::new(vec![frame], "Error", "test").extra_lines(1);

        let output = render_to_text(&traceback, 80);

        // Should show line numbers
        assert!(output.contains('1'));
        assert!(output.contains('2'));
        assert!(output.contains('3'));
    }

    #[test]
    fn test_render_error_line_indicator() {
        let source = "before\nerror_line\nafter";
        let frame = TracebackFrame::new("func", 2).source_context(source, 1);
        let traceback = Traceback::new(vec![frame], "Error", "test").extra_lines(1);

        let output = render_to_text(&traceback, 80);

        // Error indicator should be present
        assert!(output.contains("❱"));
        // Error line content should be shown
        assert!(output.contains("error_line"));
    }

    #[test]
    fn test_render_width_constraint_narrow() {
        let traceback = Traceback::new(
            vec![TracebackFrame::new(
                "very_long_function_name_that_might_wrap",
                123_456,
            )],
            "LongError",
            "a very long error message that might need to be handled",
        );

        // Narrow width should still render without panic
        let output = render_to_text(&traceback, 40);
        assert!(output.contains("LongError"));
    }

    #[test]
    fn test_render_width_constraint_minimum() {
        let traceback = Traceback::new(vec![], "Error", "msg");

        // Even width=1 should work (max(1) in implementation)
        let output = render_to_text(&traceback, 1);
        assert_ne!(output, "");
    }

    #[test]
    fn test_render_with_filename_in_header() {
        let frame = TracebackFrame::new("main", 10)
            .filename("src/main.rs")
            .source_context("fn main() { }", 10);
        let traceback = Traceback::new(vec![frame], "Error", "test");

        let output = render_to_text(&traceback, 80);
        assert!(output.contains("src/main.rs"));
        assert!(output.contains("main"));
        assert!(output.contains("10"));
    }

    #[test]
    fn test_render_without_filename_fallback() {
        let frame = TracebackFrame::new("anonymous", 5).source_context("some_code()", 5);
        let traceback = Traceback::new(vec![frame], "Error", "test");

        let output = render_to_text(&traceback, 80);
        // Should render with "in func:line" format when no filename
        assert!(output.contains("anonymous"));
        assert!(output.contains('5'));
    }

    #[test]
    fn test_render_default_title() {
        let traceback = Traceback::new(vec![], "Error", "test");
        let output = render_to_text(&traceback, 80);

        assert!(output.contains("Traceback"));
    }

    #[test]
    fn test_render_custom_title() {
        let traceback = Traceback::new(vec![], "Error", "test").title("Exception occurred!");
        let output = render_to_text(&traceback, 80);

        assert!(output.contains("Exception occurred!"));
    }

    #[test]
    fn test_render_long_source_line_truncation() {
        let long_line = "x".repeat(200);
        let frame = TracebackFrame::new("func", 1).source_context(&long_line, 1);
        let traceback = Traceback::new(vec![frame], "Error", "test");

        // Should render without panic even with very long lines
        let output = render_to_text(&traceback, 60);
        assert_ne!(output, "");
    }

    #[test]
    fn test_render_unicode_in_source() {
        let source = "let emoji = '🚀';";
        let frame = TracebackFrame::new("func", 1).source_context(source, 1);
        let traceback = Traceback::new(vec![frame], "Error", "test");

        let output = render_to_text(&traceback, 80);
        assert!(output.contains("🚀"));
    }

    #[test]
    fn test_render_empty_exception_message() {
        let traceback = Traceback::new(vec![], "Error", "");
        let output = render_to_text(&traceback, 80);

        assert!(output.contains("Error:"));
    }

    #[test]
    fn test_render_special_chars_in_exception() {
        let traceback = Traceback::new(vec![], "Error<T>", "msg with \"quotes\" & <brackets>");
        let output = render_to_text(&traceback, 80);

        assert!(output.contains("Error<T>"));
        assert!(output.contains("quotes"));
    }

    #[cfg(feature = "backtrace")]
    mod backtrace_tests {
        use super::*;

        fn inner_function() -> Traceback {
            Traceback::capture("TestError", "test message")
        }

        fn outer_function() -> Traceback {
            inner_function()
        }

        #[test]
        fn capture_creates_traceback_with_frames() {
            let traceback = outer_function();

            // Should have at least some frames (our functions)
            assert!(!traceback.frames.is_empty(), "should capture frames");

            // Exception info should be set
            assert_eq!(traceback.exception_type, "TestError");
            assert_eq!(traceback.exception_message, "test message");
        }

        #[test]
        fn capture_filters_internal_frames() {
            let traceback = Traceback::capture("Error", "test");

            // Should not contain std/core frames
            for entry in &traceback.frames {
                let frame = &entry.frame;
                assert!(
                    !frame.name.starts_with("std::"),
                    "should filter std:: frames: {}",
                    frame.name
                );
                assert!(
                    !frame.name.starts_with("core::"),
                    "should filter core:: frames: {}",
                    frame.name
                );
            }
        }

        #[test]
        fn is_internal_frame_detects_runtime() {
            assert!(Traceback::is_internal_frame("std::rt::lang_start"));
            assert!(Traceback::is_internal_frame("core::ops::function::FnOnce"));
            assert!(Traceback::is_internal_frame("__libc_start_main"));
            assert!(!Traceback::is_internal_frame("main"));
            assert!(!Traceback::is_internal_frame("my_crate::my_function"));
            assert!(!Traceback::is_internal_frame("app::handler::process"));
        }

        #[test]
        fn demangle_removes_hash_suffix() {
            assert_eq!(
                Traceback::demangle_name("my_crate::func::h1234567890abcdef"),
                "my_crate::func"
            );
            assert_eq!(Traceback::demangle_name("my_crate::func"), "my_crate::func");
        }

        #[test]
        fn capture_renders_without_panic() {
            let traceback = Traceback::capture("PanicError", "something went wrong");
            let output = render_to_text(&traceback, 100);

            assert!(output.contains("PanicError: something went wrong"));
            assert!(output.contains("Traceback"));
        }

        #[test]
        fn is_internal_frame_detects_backtrace_frames() {
            assert!(Traceback::is_internal_frame("backtrace::capture"));
            assert!(Traceback::is_internal_frame("backtrace::Backtrace::new"));
        }

        #[test]
        fn is_internal_frame_detects_alloc_frames() {
            assert!(Traceback::is_internal_frame("<alloc::boxed::Box<F,A>"));
            assert!(Traceback::is_internal_frame("alloc::vec::Vec::push"));
        }

        #[test]
        fn is_internal_frame_detects_rust_internals() {
            assert!(Traceback::is_internal_frame("rust_begin_unwind"));
            assert!(Traceback::is_internal_frame("__rust_start_panic"));
            assert!(Traceback::is_internal_frame("_start"));
            assert!(Traceback::is_internal_frame("clone"));
        }

        #[test]
        fn is_internal_frame_filters_own_capture() {
            assert!(Traceback::is_internal_frame(
                "rich_rust::renderables::traceback::Traceback::capture"
            ));
            assert!(Traceback::is_internal_frame(
                "rich_rust::renderables::traceback::Traceback::from_backtrace"
            ));
        }

        #[test]
        fn demangle_preserves_non_hash_suffix() {
            assert_eq!(
                Traceback::demangle_name("module::func::inner"),
                "module::func::inner"
            );
            assert_eq!(
                Traceback::demangle_name("crate::module::Type::method"),
                "crate::module::Type::method"
            );
        }

        #[test]
        fn demangle_handles_various_suffixes() {
            // Short hex suffix also gets removed (behavior of implementation)
            assert_eq!(Traceback::demangle_name("func::habcd"), "func");
            // Non-hex suffix preserved
            assert_eq!(Traceback::demangle_name("func::hnotahex"), "func::hnotahex");
        }

        #[test]
        fn unresolved_and_resolved_captures_preserve_the_same_stack() {
            let mut capture = BT::new_unresolved();
            let unresolved = Traceback::parse_backtrace(&capture);
            assert!(
                capture
                    .frames()
                    .iter()
                    .all(|frame| frame.symbols().is_empty())
            );
            capture.resolve();
            let resolved = Traceback::parse_backtrace(&capture);
            assert_ne!(resolved, []);
            assert_eq!(unresolved, resolved);
            // Stripped executables may have no names at all. Keep each
            // unknown PC in caller order, excluding the null sentinel.
            let unknown: Vec<_> = capture
                .frames()
                .iter()
                .rev()
                .filter(|frame| !frame.ip().is_null() && frame.symbols().is_empty())
                .map(|frame| format!("{:p}", frame.ip()))
                .collect();
            let mut frames = resolved.iter();
            for address in unknown {
                assert!(frames.any(|entry| entry.frame.name == address));
            }
        }

        #[test]
        fn from_backtrace_creates_traceback() {
            let bt = backtrace::Backtrace::new();
            let traceback = Traceback::from_backtrace(&bt, "BTError", "from backtrace");

            assert_eq!(traceback.exception_type, "BTError");
            assert_eq!(traceback.exception_message, "from backtrace");
        }
    }
}
