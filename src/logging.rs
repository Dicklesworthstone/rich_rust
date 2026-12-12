//! Logging integration similar to Python Rich's `RichHandler`.
//!
//! Records use separate time, level, message, and source columns. Wrapped message
//! lines remain aligned, and source labels retain links to their original paths.
//! Very narrow consoles stack the fields when the metadata would leave no room
//! for the message. Styles are resolved from the active console theme per record.
//!
//! Messages use [`ReprHighlighter`] by default; configure
//! [`RichLogger::highlighter`] with [`crate::highlighter::NullHighlighter`] to
//! disable representation highlighting. Keyword highlighting is controlled
//! independently by [`RichLogger::keywords`].
//!
//! Structured `log` fields are appended as literal `key=value` text in source
//! order. With rich tracebacks enabled, `ERROR` records containing `:err` fields
//! render their actual error source chains alongside the message.
//!
//! Optional tracing integration is available via `RichTracingLayer` when the
//! `tracing` feature is enabled.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::sync::lock_recover;

use log::{Level, LevelFilter, Log, Metadata, Record, SetLoggerError};
use time::{OffsetDateTime, format_description::OwnedFormatItem};

use crate::console::Console;
use crate::highlighter::{Highlighter, ReprHighlighter};
use crate::markup;
use crate::measure::RichMeasure;
use crate::renderables::Group;
use crate::renderables::table::{Column, Table};
use crate::renderables::traceback::Traceback;
use crate::style::Style;
use crate::text::Text;

#[cfg(not(feature = "backtrace"))]
use crate::renderables::traceback::TracebackFrame;

const DEFAULT_KEYWORDS: [&str; 8] = [
    "GET", "POST", "HEAD", "PUT", "DELETE", "OPTIONS", "TRACE", "PATCH",
];

/// Construct a file URI without requiring source files to exist on this host.
/// Rust's `file!()` usually supplies a relative path; its first component must
/// never become a URI authority. Records can also contain foreign absolute paths.
fn source_file_uri(path: &str, root: Option<&Path>) -> Option<String> {
    if path.is_empty()
        || path.starts_with('<') && path.ends_with('>')
        || path.split_once("://").is_some_and(|(scheme, _)| {
            !scheme.is_empty()
                && scheme
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
        })
        || path.contains('\0')
    {
        return None;
    }

    if path.starts_with(r"\\") || is_windows_drive_path(path) {
        return windows_file_uri(path);
    }
    if path.starts_with('/') && !(cfg!(windows) && path.starts_with("//")) {
        return Some(format!("file://{}", encode_file_path(path.as_bytes())));
    }
    native_file_uri(&root?.join(path))
}

/// Encode an absolute native path for OSC 8 and recorded hyperlinks.
pub(crate) fn native_file_uri(native: &Path) -> Option<String> {
    if !native.is_absolute() || native.as_os_str().as_encoded_bytes().contains(&0) {
        return None;
    }
    #[cfg(windows)]
    {
        windows_file_uri(native.to_str()?)
    }
    #[cfg(not(windows))]
    {
        Some(format!(
            "file://{}",
            encode_file_path(native.as_os_str().as_encoded_bytes())
        ))
    }
}

fn is_windows_drive_path(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

fn windows_file_uri(path: &str) -> Option<String> {
    let normalized = path.replace('\\', "/");
    let path = normalized.strip_prefix("//?/").unwrap_or(&normalized);
    if is_windows_drive_path(path) {
        return Some(format!(
            "file:///{}{}",
            &path[..2],
            encode_file_path(&path.as_bytes()[2..])
        ));
    }
    let tail = if normalized.starts_with("//?/") {
        let (prefix, share) = path.split_once('/')?;
        if !prefix.eq_ignore_ascii_case("UNC") {
            return None;
        }
        share
    } else {
        path.strip_prefix("//")?
    };
    let (host, share_path) = tail.split_once('/')?;
    if host.is_empty() || matches!(host, "." | "?") || share_path.is_empty() {
        return None;
    }
    Some(format!(
        "file://{}/{}",
        encode_file_path(host.as_bytes()),
        encode_file_path(share_path.as_bytes())
    ))
}

fn encode_file_path(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 15)]));
        }
    }
    encoded
}

/// Snapshot a record's user-provided fields before any output or logger lock.
/// Neither `count` nor `get` is used: their defaults would visit the source again.
struct RecordFields<'a> {
    message: &'a mut Text,
    capture_errors: bool,
    error_reports: Vec<Traceback>,
}

impl<'kvs> log::kv::VisitSource<'kvs> for RecordFields<'_> {
    fn visit_pair(
        &mut self,
        key: log::kv::Key<'kvs>,
        value: log::kv::Value<'kvs>,
    ) -> Result<(), log::kv::Error> {
        // Finish formatting before appending so a failing value cannot leave a
        // partial field. Values and keys never pass through the markup parser.
        let mut rendered = String::new();
        write!(&mut rendered, "{value}")?;
        if !self.message.is_empty() {
            self.message.append(" ");
        }
        self.message.append(key.as_str());
        self.message.append("=");
        self.message.append(&rendered);

        if self.capture_errors
            && let Some(error) = value.to_borrowed_error()
        {
            self.error_reports.push(
                Traceback::from_error(error).exception_type(format!("Error ({})", key.as_str())),
            );
        }
        Ok(())
    }
}

/// Rich-style logger for the `log` crate.
///
/// Provides beautifully formatted log output with timestamps, syntax highlighting,
/// and optional file path links. Integrates with the standard `log` crate.
///
/// # Thread Safety
///
/// `RichLogger` implements `Log`, which requires `Sync`. All internal state is
/// protected by mutexes with poison recovery. Multiple threads can log
/// concurrently; output ordering follows the underlying Console's behavior.
///
/// The `omit_repeated_times` feature uses internal state to track the last
/// printed timestamp, which is thread-safe but may show occasional duplicate
/// timestamps under heavy concurrent logging.
pub struct RichLogger {
    console: Arc<Console>,
    level: LevelFilter,
    show_time: bool,
    omit_repeated_times: bool,
    show_level: bool,
    show_path: bool,
    enable_link_path: bool,
    source_root: Option<PathBuf>,
    markup: bool,
    keywords: Vec<String>,
    highlighter: Arc<dyn Highlighter>,
    time_format: OwnedFormatItem,
    last_time: Mutex<Option<String>>,
    rich_tracebacks: bool,
    tracebacks_extra_lines: usize,
    tracebacks_max_frames: usize,
    tracebacks_suppress: Vec<std::path::PathBuf>,
    #[cfg(feature = "syntax")]
    tracebacks_theme: Option<String>,
}

impl RichLogger {
    /// Create a new `RichLogger` with default settings.
    #[must_use]
    pub fn new(console: Arc<Console>) -> Self {
        let time_format = time::format_description::parse_owned::<2>("[%F %T]")
            .or_else(|_| time::format_description::parse_owned::<2>("[hour]:[minute]:[second]"))
            .unwrap_or_else(|_| OwnedFormatItem::StringLiteral(String::new().into_boxed_str()));
        Self {
            console,
            level: LevelFilter::Info,
            show_time: true,
            omit_repeated_times: true,
            show_level: true,
            show_path: true,
            enable_link_path: true,
            source_root: std::env::current_dir().ok(),
            markup: false,
            keywords: DEFAULT_KEYWORDS.iter().map(ToString::to_string).collect(),
            highlighter: Arc::new(ReprHighlighter::default()),
            time_format,
            last_time: Mutex::new(None),
            rich_tracebacks: false,
            tracebacks_extra_lines: 3,
            tracebacks_max_frames: crate::renderables::traceback::DEFAULT_MAX_FRAMES,
            tracebacks_suppress: Vec::new(),
            #[cfg(feature = "syntax")]
            tracebacks_theme: None,
        }
    }

    /// Set the minimum log level.
    #[must_use]
    pub fn level(mut self, level: LevelFilter) -> Self {
        self.level = level;
        self
    }

    /// Enable or disable timestamps.
    #[must_use]
    pub fn show_time(mut self, show: bool) -> Self {
        self.show_time = show;
        self
    }

    /// Omit repeated timestamps.
    #[must_use]
    pub fn omit_repeated_times(mut self, omit: bool) -> Self {
        self.omit_repeated_times = omit;
        self
    }

    /// Enable or disable log levels.
    #[must_use]
    pub fn show_level(mut self, show: bool) -> Self {
        self.show_level = show;
        self
    }

    /// Enable or disable path column.
    #[must_use]
    pub fn show_path(mut self, show: bool) -> Self {
        self.show_path = show;
        self
    }

    /// Enable terminal hyperlinks for paths.
    #[must_use]
    pub fn enable_link_path(mut self, enable: bool) -> Self {
        self.enable_link_path = enable;
        self
    }

    /// Resolve relative file names from log and tracing records against this
    /// source checkout. The default is the working directory at logger creation.
    /// Use `env!("CARGO_MANIFEST_DIR")` for a binary run outside its checkout
    /// when its record paths are relative to the package directory.
    #[must_use]
    pub fn source_root(mut self, directory: impl AsRef<Path>) -> Self {
        self.source_root = std::path::absolute(directory).ok();
        self
    }

    /// Enable Rich markup parsing for messages.
    #[must_use]
    pub fn markup(mut self, markup: bool) -> Self {
        self.markup = markup;
        self
    }

    /// Override keyword list.
    #[must_use]
    pub fn keywords(mut self, keywords: Vec<String>) -> Self {
        self.keywords = keywords;
        self
    }

    /// Set the highlighter applied to messages after markup parsing.
    ///
    /// This is independent of the console's highlighter and runs before keyword
    /// highlighting. Use [`crate::highlighter::NullHighlighter`] for plain
    /// messages, or combine it with an empty [`Self::keywords`] list to disable
    /// both forms of automatic highlighting.
    #[must_use]
    pub fn highlighter<H: Highlighter + 'static>(mut self, highlighter: H) -> Self {
        self.highlighter = Arc::new(highlighter);
        self
    }

    /// Override time format.
    #[must_use]
    pub fn time_format(mut self, format: &str) -> Self {
        if let Ok(parsed) = time::format_description::parse_owned::<2>(format) {
            self.time_format = parsed;
        }
        self
    }

    /// Enable Rich-style tracebacks for error logs.
    ///
    /// When enabled, typed errors in `ERROR`-level records render their real
    /// [`std::error::Error::source`] chains, labeled by field name. Capture
    /// errors with `log::error!(error:err = error; "operation failed")`.
    /// Other structured fields remain literal message text. Source cycles and
    /// depth are bounded by [`Traceback::from_error`].
    ///
    /// Records without typed error fields retain the callsite [`Traceback`]
    /// (captured backtrace when `backtrace` is enabled, otherwise a single frame).
    ///
    /// With `RichTracingLayer`, typed error fields instead render their real
    /// [`std::error::Error::source`] chains, labeled by field name. Record an
    /// error as `error = &error as &dyn std::error::Error`; `%error` and `?error`
    /// expose only formatted text and retain the callsite traceback behavior.
    #[must_use]
    pub fn rich_tracebacks(mut self, enable: bool) -> Self {
        self.rich_tracebacks = enable;
        self
    }

    /// How many source context lines to render around the error line.
    #[must_use]
    pub fn tracebacks_extra_lines(mut self, extra_lines: usize) -> Self {
        self.tracebacks_extra_lines = extra_lines;
        self
    }

    /// Limit the stack displayed with an error log. See [`Traceback::max_frames`].
    #[must_use]
    pub fn tracebacks_max_frames(mut self, max_frames: usize) -> Self {
        self.tracebacks_max_frames = max_frames;
        self
    }

    /// Omit source and locals for this file or directory in logged tracebacks.
    #[must_use]
    pub fn tracebacks_suppress_path(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.tracebacks_suppress.push(path.into());
        self
    }

    /// Enable syntax highlighting for source excerpts in error logs.
    /// Uses the same theme names as [`Traceback::source_theme`].
    #[cfg(feature = "syntax")]
    #[must_use]
    pub fn tracebacks_theme(mut self, theme: impl Into<String>) -> Self {
        self.tracebacks_theme = Some(theme.into());
        self
    }

    /// Install as the global logger.
    pub fn init(self) -> Result<(), SetLoggerError> {
        log::set_max_level(self.level);
        log::set_boxed_logger(Box::new(self))
    }

    fn format_time(&self) -> String {
        let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());
        now.format(&self.time_format)
            .unwrap_or_else(|_| now.to_string())
    }

    fn level_style(&self, level: Level) -> Style {
        let name = match level {
            Level::Trace => "logging.level.trace",
            Level::Debug => "logging.level.debug",
            Level::Info => "logging.level.info",
            Level::Warn => "logging.level.warning",
            Level::Error => "logging.level.error",
        };
        // Python has no TRACE level. Allow a Rust-specific theme override and
        // otherwise use its lowest-severity style.
        self.console
            .try_get_style(name)
            .unwrap_or_else(|_| self.console.get_style("logging.level.notset"))
    }

    fn format_message(&self, record: &Record<'_>) -> (Text, Vec<Traceback>) {
        let mut message = if self.markup {
            markup::render_or_plain_with_style_resolver(&record.args().to_string(), |name| {
                self.console.get_style(name)
            })
        } else {
            Text::new(record.args().to_string())
        };
        let error_reports = {
            let mut fields = RecordFields {
                message: &mut message,
                capture_errors: self.rich_tracebacks && record.level() == Level::Error,
                error_reports: Vec::new(),
            };
            if let Err(error) = record.key_values().visit(&mut fields) {
                // Preserve the message and any fields already obtained. The
                // facade cannot return this error, so make missing data visible.
                if !fields.message.is_empty() {
                    fields.message.append(" ");
                }
                fields
                    .message
                    .append(&format!("[log fields unavailable: {error}]"));
            }
            fields.error_reports
        };
        self.highlight_message(&mut message);
        (message, error_reports)
    }

    fn highlight_message(&self, message: &mut Text) {
        message.set_style(self.console.get_style("log.message"));
        message.tab_size = self.console.tab_size();
        self.highlighter.highlight(&self.console, message);

        if !self.keywords.is_empty() {
            let keywords: Vec<&str> = self.keywords.iter().map(String::as_str).collect();
            message.highlight_words(&keywords, &self.console.get_style("logging.keyword"), false);
        }
    }

    fn format_path(&self, record: &Record<'_>) -> Option<Text> {
        let path = record
            .file()
            .filter(|path| self.show_path && !path.is_empty())?;
        // Log records can originate on another platform, so recognize both
        // path separators while preserving the original path in hyperlinks.
        let label = path.rsplit(['/', '\\']).next().unwrap_or(path);
        let mut text = Text::styled("", self.console.get_style("log.path"));
        text.tab_size = self.console.tab_size();
        let uri = if self.enable_link_path {
            source_file_uri(path, self.source_root.as_deref())
        } else {
            None
        };
        if let Some(uri) = &uri {
            text.append_styled(label, Style::new().link(uri.clone()));
        } else {
            text.append(label);
        }
        if let Some(line_no) = record.line() {
            text.append(":");
            let number = line_no.to_string();
            if let Some(uri) = uri {
                text.append_styled(&number, Style::new().link(format!("{uri}#{number}")));
            } else {
                text.append(&number);
            }
        }
        Some(text)
    }

    fn format_record(&self, record: &Record<'_>) -> (Table<'static>, Vec<Traceback>) {
        let (message, error_reports) = self.format_message(record);
        (
            self.format_record_with_message(record, message),
            error_reports,
        )
    }

    fn format_record_with_message(&self, record: &Record<'_>, message: Text) -> Table<'static> {
        let options = self.console.options();
        let mut row = Vec::new();
        let mut widths = Vec::new();

        if self.show_time {
            let time_str = self.format_time();
            let mut display = Text::styled(&time_str, self.console.get_style("log.time"));
            display.tab_size = self.console.tab_size();
            let width = display.rich_measure(&self.console, &options).maximum;
            if self.omit_repeated_times {
                let mut last = lock_recover(&self.last_time);
                if last.as_ref() == Some(&time_str) {
                    display = Text::styled(
                        " ".repeat(width.min(options.max_width)),
                        self.console.get_style("log.time"),
                    );
                } else {
                    *last = Some(time_str);
                }
            }
            widths.push(width);
            row.push(display);
        }

        if self.show_level {
            row.push(Text::styled(
                record.level().to_string(),
                self.console
                    .get_style("log.level")
                    .combine(&self.level_style(record.level())),
            ));
            widths.push(8);
        }

        let path = self.format_path(record);
        let column_count = row.len() + 1 + usize::from(path.is_some());
        let overhead = widths.iter().fold(column_count - 1, |total, &width| {
            total.saturating_add(width)
        });
        let available = options.max_width.saturating_sub(overhead);

        if available < 1 + usize::from(path.is_some()) {
            // No column may erase the log message when metadata cannot fit.
            // Stack fields at the available width instead of cropping them.
            let mut grid = Table::grid().expand(true).with_column(Column::new(""));
            for field in row {
                if !field.plain().trim().is_empty() {
                    grid.add_row_cells([field]);
                }
            }
            grid.add_row_cells([message]);
            if let Some(path) = path {
                grid.add_row_cells([path]);
            }
            return grid;
        }

        let mut grid = Table::grid().padding(1, 0).expand(true);
        for width in widths {
            grid.add_column(Column::new("").width(width));
        }
        grid.add_column(Column::new("").ratio(1));
        row.push(message);
        if let Some(path) = path {
            let path_width = path
                .rich_measure(&self.console, &options)
                .maximum
                .min(available - 1);
            grid.add_column(Column::new("").width(path_width));
            row.push(path);
        }
        grid.add_row_cells(row);
        grid
    }

    fn print_formatted_record(
        &self,
        record: &Record<'_>,
        grid: &Table<'_>,
        error_reports: &[Traceback],
    ) {
        if self.rich_tracebacks && record.level() == Level::Error {
            let fallback = error_reports
                .is_empty()
                .then(|| self.build_traceback_for_record(record));
            let mut group = Group::new().push(grid);
            for report in error_reports.iter().chain(fallback.iter()) {
                group = group.push(report);
            }
            // Keep the message and all causes in one output transaction. Live
            // hooks, recording, and concurrent logging see one complete record.
            self.console.print_renderable(&group);
        } else {
            self.console.print_renderable(grid);
        }
    }

    fn build_traceback_for_record(&self, record: &Record<'_>) -> Traceback {
        let exception_type = "Error";
        let exception_message = record.args().to_string();

        #[cfg(feature = "backtrace")]
        let report = Traceback::capture(exception_type, exception_message);

        #[cfg(not(feature = "backtrace"))]
        let report = {
            let name = record.module_path().unwrap_or(record.target()).to_string();

            let line = record.line().unwrap_or(0) as usize;
            let mut frame = TracebackFrame::new(name, line);
            if let Some(file) = record.file() {
                frame = frame.filename(file);
            }

            Traceback::new(vec![frame], exception_type, exception_message)
        };
        let mut report = report
            .extra_lines(self.tracebacks_extra_lines)
            .max_frames(self.tracebacks_max_frames);
        for path in &self.tracebacks_suppress {
            report = report.suppress_path(path);
        }
        #[cfg(feature = "syntax")]
        if let Some(theme) = &self.tracebacks_theme {
            return report.source_theme(theme);
        }
        report
    }
}

impl Log for RichLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.level() <= self.level
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }

        let (grid, error_reports) = self.format_record(record);
        self.print_formatted_record(record, &grid, &error_reports);
    }

    fn flush(&self) {}
}

#[cfg(feature = "tracing")]
mod tracing_integration {
    use super::{Console, RichLogger, Text, Traceback, markup};
    use log::Level;
    use std::fmt::Debug;
    use std::sync::Arc;

    use tracing::field::{Field, Visit};
    use tracing::span::{Attributes, Id, Record};
    use tracing::{Event, Level as TracingLevel, Subscriber};
    use tracing_subscriber::{Layer, layer::Context, registry::LookupSpan};

    /// Tracing layer that formats events using `RichLogger` styling.
    ///
    /// Each event includes its parent spans, from root to leaf, with the latest
    /// recorded field values: `request{id=42}: query{table=users}: completed`.
    /// Explicit event parents and events with `parent: None` are respected.
    /// Only the event message is parsed as markup when enabled on the logger;
    /// span names and structured fields are always literal text.
    /// With [`RichLogger::rich_tracebacks`] enabled, typed errors on `ERROR`
    /// events are followed by their bounded source chains. These reports use
    /// the actual error values, without capturing the logging stack. Error
    /// fields on spans remain contextual field text.
    ///
    /// Use with a subscriber that supports span lookup, such as
    /// `tracing_subscriber::registry()`.
    pub struct RichTracingLayer {
        logger: RichLogger,
    }

    impl RichTracingLayer {
        /// Create a tracing layer backed by a `RichLogger`.
        #[must_use]
        pub fn new(console: Arc<Console>) -> Self {
            Self {
                logger: RichLogger::new(console),
            }
        }

        /// Use an existing logger configuration.
        #[must_use]
        pub fn with_logger(logger: RichLogger) -> Self {
            Self { logger }
        }

        /// Install as the global tracing subscriber.
        pub fn init(self) -> Result<(), tracing::subscriber::SetGlobalDefaultError> {
            use tracing_subscriber::prelude::*;

            let subscriber = tracing_subscriber::registry().with(self);
            tracing::subscriber::set_global_default(subscriber)
        }
    }

    #[derive(Default)]
    struct EventVisitor {
        message: Option<String>,
        message_is_literal: bool,
        fields: Vec<(String, String)>,
        capture_errors: bool,
        error_reports: Vec<Traceback>,
    }

    impl Visit for EventVisitor {
        fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
            let rendered = format!("{value:?}");
            self.record_str(field, &rendered);
        }

        fn record_str(&mut self, field: &Field, value: &str) {
            if field.name() == "message" {
                self.message = Some(value.to_string());
                self.message_is_literal = false;
            } else {
                self.fields
                    .push((field.name().to_string(), value.to_string()));
            }
        }

        fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
            self.record_str(field, &value.to_string());
            if field.name() == "message" {
                self.message_is_literal = true;
            }
            if self.capture_errors {
                self.error_reports.push(
                    Traceback::from_error(value)
                        .exception_type(format!("Error ({})", field.name())),
                );
            }
        }
    }

    #[derive(Default)]
    struct SpanFields {
        fields: Vec<(String, String)>,
    }

    impl SpanFields {
        fn merge(&mut self, updates: Self) {
            for (name, value) in updates.fields {
                if let Some((_, stored)) = self.fields.iter_mut().find(|(key, _)| *key == name) {
                    *stored = value;
                } else {
                    self.fields.push((name, value));
                }
            }
        }
    }

    impl Visit for SpanFields {
        fn record_debug(&mut self, field: &Field, value: &dyn Debug) {
            let rendered = format!("{value:?}");
            self.record_str(field, &rendered);
        }

        fn record_str(&mut self, field: &Field, value: &str) {
            self.fields
                .push((field.name().to_string(), value.to_string()));
        }
    }

    fn store_span_fields<S>(ctx: &Context<'_, S>, id: &Id, fields: SpanFields)
    where
        S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    {
        if let Some(span) = ctx.span(id) {
            let mut extensions = span.extensions_mut();
            if let Some(stored) = extensions.get_mut::<SpanFields>() {
                // Multiple RichTracingLayer instances may share this registry.
                stored.merge(fields);
            } else {
                extensions.insert(fields);
            }
        }
    }

    fn append_fields(text: &mut Text, fields: &[(String, String)]) {
        for (index, (name, value)) in fields.iter().enumerate() {
            if index > 0 {
                text.append(" ");
            }
            text.append(name);
            text.append("=");
            text.append(value);
        }
    }

    impl<S> Layer<S> for RichTracingLayer
    where
        S: Subscriber + for<'lookup> LookupSpan<'lookup>,
    {
        fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
            let mut fields = SpanFields::default();
            // User Debug implementations may log, so format before locking extensions.
            attrs.record(&mut fields);
            store_span_fields(&ctx, id, fields);
        }

        fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
            let mut fields = SpanFields::default();
            values.record(&mut fields);
            store_span_fields(&ctx, id, fields);
        }

        fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
            let metadata = event.metadata();
            let level = map_tracing_level(*metadata.level());
            if level > self.logger.level {
                return;
            }

            let mut visitor = EventVisitor {
                capture_errors: self.logger.rich_tracebacks && level == Level::Error,
                ..EventVisitor::default()
            };
            event.record(&mut visitor);

            let mut message = Text::new("");
            if let Some(scope) = ctx.event_scope(event) {
                for span in scope.from_root() {
                    message.append(span.name());
                    let extensions = span.extensions();
                    if let Some(fields) = extensions.get::<SpanFields>()
                        && !fields.fields.is_empty()
                    {
                        message.append("{");
                        append_fields(&mut message, &fields.fields);
                        message.append("}");
                    }
                    message.append(": ");
                }
            }

            let event_message = visitor.message.unwrap_or_default();
            let mut event_text = if self.logger.markup && !visitor.message_is_literal {
                markup::render_or_plain_with_style_resolver(&event_message, |name| {
                    self.logger.console.get_style(name)
                })
            } else {
                Text::new(event_message)
            };
            if !visitor.fields.is_empty() {
                if !event_text.plain().is_empty() {
                    event_text.append(" ");
                }
                append_fields(&mut event_text, &visitor.fields);
            }
            message.append_text(&event_text);

            let message_plain = message.plain().to_string();
            let args = format_args!("{message_plain}");
            let record = log::Record::builder()
                .args(args)
                .level(level)
                .target(metadata.target())
                .file(metadata.file())
                .line(metadata.line())
                .module_path(metadata.module_path())
                .build();

            self.logger.highlight_message(&mut message);
            let grid = self.logger.format_record_with_message(&record, message);
            self.logger
                .print_formatted_record(&record, &grid, &visitor.error_reports);
        }
    }

    fn map_tracing_level(level: TracingLevel) -> Level {
        match level {
            TracingLevel::TRACE => Level::Trace,
            TracingLevel::DEBUG => Level::Debug,
            TracingLevel::INFO => Level::Info,
            TracingLevel::WARN => Level::Warn,
            TracingLevel::ERROR => Level::Error,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn test_rich_tracing_layer_new() {
            let console = Arc::new(Console::builder().force_terminal(true).build());
            let layer = RichTracingLayer::new(console);
            // Layer is created without panic
            let _ = layer;
        }

        #[test]
        fn test_rich_tracing_layer_with_logger() {
            let console = Arc::new(Console::builder().force_terminal(true).build());
            let logger = RichLogger::new(console)
                .level(log::LevelFilter::Debug)
                .show_time(false);
            let layer = RichTracingLayer::with_logger(logger);
            // Layer is created without panic
            let _ = layer;
        }

        #[test]
        fn test_map_tracing_level_trace() {
            assert_eq!(map_tracing_level(TracingLevel::TRACE), Level::Trace);
        }

        #[test]
        fn test_map_tracing_level_debug() {
            assert_eq!(map_tracing_level(TracingLevel::DEBUG), Level::Debug);
        }

        #[test]
        fn test_map_tracing_level_info() {
            assert_eq!(map_tracing_level(TracingLevel::INFO), Level::Info);
        }

        #[test]
        fn test_map_tracing_level_warn() {
            assert_eq!(map_tracing_level(TracingLevel::WARN), Level::Warn);
        }

        #[test]
        fn test_map_tracing_level_error() {
            assert_eq!(map_tracing_level(TracingLevel::ERROR), Level::Error);
        }

        #[test]
        fn test_event_visitor_default() {
            let visitor = EventVisitor::default();
            assert!(visitor.message.is_none());
            assert_eq!(visitor.fields.len(), 0);
        }

        #[test]
        fn test_event_visitor_record_debug_message() {
            let visitor = EventVisitor::default();
            // Simulate recording a message field
            // Note: Field is internal to tracing, we test indirectly
            assert!(visitor.message.is_none());
        }
    }
}

#[cfg(feature = "tracing")]
pub use tracing_integration::RichTracingLayer;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cells::cell_len;
    use crate::highlighter::NullHighlighter;
    use crate::renderables::Renderable;
    use crate::segment::Segment;
    use crate::style::Attributes;
    use crate::theme::Theme;

    fn formatted_text(logger: &RichLogger, record: &Record<'_>) -> Text {
        let (grid, _) = logger.format_record(record);
        let mut text = Text::new("");
        for segment in Renderable::render(&grid, &logger.console, &logger.console.options()) {
            if let Some(style) = segment.style {
                text.append_styled(&segment.text, style);
            } else {
                text.append(&segment.text);
            }
        }
        text
    }

    fn captured_segments(logger: &RichLogger, record: &Record<'_>) -> Vec<Segment<'static>> {
        logger.console.begin_capture();
        logger.log(record);
        logger.console.end_capture()
    }

    fn plain_segments(segments: &[Segment<'_>]) -> String {
        segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect()
    }

    #[test]
    fn logger_columns_match_python_rich_13_9_4() {
        // Independently obtained with RichHandler(show_time=False,
        // highlighter=NullHighlighter(), keywords=[]) and the same record.
        let cases = [
            (
                40,
                "INFO     one two three       worker.rs:7\n         four five six seven            \n",
            ),
            (
                32,
                "INFO     one two     worker.rs:7\n         three                  \n         four five              \n         six seven              \n",
            ),
            (
                28,
                "INFO     one two worker.rs:7\n         three              \n         four               \n         five               \n         six                \n         seven              \n",
            ),
        ];
        let record = Record::builder()
            .args(format_args!("one two three\nfour five six seven"))
            .level(Level::Info)
            .file(Some("/src/worker.rs"))
            .line(Some(7))
            .build();

        for (width, expected) in cases {
            let console = Arc::new(
                Console::builder()
                    .width(width)
                    .file(Box::new(std::io::sink()))
                    .build(),
            );
            let logger = RichLogger::new(console)
                .show_time(false)
                .highlighter(NullHighlighter)
                .keywords(Vec::new());
            assert_eq!(
                plain_segments(&captured_segments(&logger, &record)),
                expected,
                "width {width}"
            );
        }
    }

    #[test]
    fn logger_narrow_columns_keep_message_and_source_content() {
        let message_style = Style::parse("on #010203").unwrap();
        let theme = Theme::new(
            Some(std::collections::HashMap::from([(
                "log.message".to_string(),
                message_style.clone(),
            )])),
            true,
        );
        let record = Record::builder()
            .args(format_args!("first\n\nlast"))
            .level(Level::Info)
            .file(Some("/a/very/long/source/directory/file.rs"))
            .line(Some(9))
            .build();

        for width in [1, 2, 4, 8, 14, 15, 20, 40] {
            let console = Arc::new(
                Console::builder()
                    .width(width)
                    .theme(theme.clone())
                    .file(Box::new(std::io::sink()))
                    .build(),
            );
            let logger = RichLogger::new(console)
                .time_format("T")
                .highlighter(NullHighlighter);
            let segments = captured_segments(&logger, &record);
            let plain = plain_segments(&segments);
            assert!(plain.lines().all(|line| cell_len(line) <= width));
            let message: String = segments
                .iter()
                .filter(|segment| {
                    segment
                        .style
                        .as_ref()
                        .is_some_and(|style| style.bgcolor == message_style.bgcolor)
                })
                .flat_map(|segment| segment.text.chars())
                .filter(|ch| !ch.is_whitespace())
                .collect();
            assert_eq!(message, "firstlast", "message at width {width}");
            let path: String = segments
                .iter()
                .filter(|segment| {
                    segment.style.as_ref().is_some_and(|style| {
                        style.link.as_deref()
                            == Some("file:///a/very/long/source/directory/file.rs")
                    })
                })
                .flat_map(|segment| segment.text.chars())
                .filter(|ch| !ch.is_whitespace())
                .collect();
            assert_eq!(path, "file.rs", "source at width {width}");
        }
    }

    #[test]
    fn logger_resolves_active_themes_for_every_column_and_markup() {
        let console = Arc::new(
            Console::builder()
                .width(48)
                .file(Box::new(std::io::sink()))
                .build(),
        );
        let logger = RichLogger::new(Arc::clone(&console))
            .time_format("T")
            .omit_repeated_times(false)
            .markup(true)
            .highlighter(NullHighlighter);
        console.push_theme(
            Theme::from_style_definitions(
                [
                    ("log.time", "green"),
                    ("log.level", "italic"),
                    ("logging.level.info", "bold red"),
                    ("log.message", "on blue"),
                    ("log.path", "underline cyan"),
                    ("logging.keyword", "yellow"),
                    ("notice", "bold magenta"),
                ],
                true,
            )
            .unwrap(),
            true,
        );
        let record = Record::builder()
            .args(format_args!(
                "[notice][link=https://example.com/log]linked[/][/] GET"
            ))
            .level(Level::Info)
            .file(Some("/src/worker.rs"))
            .line(Some(7))
            .build();
        let segments = captured_segments(&logger, &record);
        let style_for = |word: &str| {
            segments
                .iter()
                .find(|segment| segment.text.contains(word))
                .and_then(|segment| segment.style.as_ref())
                .unwrap()
        };
        assert_eq!(style_for("T").color, console.get_style("log.time").color);
        let level = style_for("INFO");
        assert_eq!(level.color, console.get_style("logging.level.info").color);
        assert!(
            level
                .attributes
                .contains(Attributes::BOLD | Attributes::ITALIC)
        );
        let linked = style_for("linked");
        assert_eq!(linked.color, console.get_style("notice").color);
        assert_eq!(linked.bgcolor, console.get_style("log.message").bgcolor);
        assert_eq!(linked.link.as_deref(), Some("https://example.com/log"));
        assert_eq!(
            style_for("GET").color,
            console.get_style("logging.keyword").color
        );
        let path = style_for("worker.rs");
        assert!(path.attributes.contains(Attributes::UNDERLINE));
        assert_eq!(path.color, console.get_style("log.path").color);
        assert_eq!(path.link.as_deref(), Some("file:///src/worker.rs"));

        console.push_theme(
            Theme::from_style_definitions([("logging.level.info", "bold green")], false).unwrap(),
            true,
        );
        let segments = captured_segments(&logger, &record);
        let level = segments
            .iter()
            .find(|segment| segment.text.contains("INFO"))
            .and_then(|segment| segment.style.as_ref())
            .unwrap();
        assert_eq!(level.color, console.get_style("logging.level.info").color);
    }

    #[test]
    fn logger_message_highlighter_runs_once_before_keywords() {
        struct RecordingHighlighter(Arc<Mutex<Vec<String>>>);

        impl Highlighter for RecordingHighlighter {
            fn highlight(&self, console: &Console, text: &mut Text) {
                self.0.lock().unwrap().push(text.plain().to_string());
                text.stylize(0, text.len(), console.get_style("red"));
            }
        }

        let observed = Arc::new(Mutex::new(Vec::new()));
        let console = Arc::new(
            Console::builder()
                .width(32)
                .highlight(false)
                .file(Box::new(std::io::sink()))
                .build(),
        );
        let logger = RichLogger::new(Arc::clone(&console))
            .show_time(false)
            .show_path(false)
            .markup(true)
            .highlighter(RecordingHighlighter(Arc::clone(&observed)));
        let record = Record::builder()
            .args(format_args!("[italic]abc[/] GET"))
            .level(Level::Info)
            .build();
        let segments = captured_segments(&logger, &record);
        assert_eq!(*observed.lock().unwrap(), ["abc GET"]);
        let abc = segments
            .iter()
            .find(|segment| segment.text.contains("abc"))
            .unwrap();
        let abc = abc.style.as_ref().unwrap();
        assert_eq!(abc.color, console.get_style("red").color);
        assert!(abc.attributes.contains(Attributes::ITALIC));
        let keyword = segments
            .iter()
            .find(|segment| segment.text.contains("GET"))
            .unwrap();
        assert_eq!(
            keyword.style.as_ref().unwrap().color,
            console.get_style("logging.keyword").color
        );

        let filtered = Record::builder()
            .args(format_args!("filtered"))
            .level(Level::Debug)
            .build();
        assert_eq!(captured_segments(&logger, &filtered).len(), 0);
        assert_eq!(*observed.lock().unwrap(), ["abc GET"]);
    }

    #[test]
    fn logger_default_highlighting_can_be_disabled_independently() {
        let console = Arc::new(
            Console::builder()
                .width(24)
                .highlight(false)
                .file(Box::new(std::io::sink()))
                .build(),
        );
        let record = Record::builder()
            .args(format_args!("value=123"))
            .level(Level::Info)
            .build();
        let logger = RichLogger::new(Arc::clone(&console))
            .show_time(false)
            .show_level(false)
            .show_path(false)
            .keywords(Vec::new());
        let segments = captured_segments(&logger, &record);
        assert!(segments.iter().any(|segment| {
            segment.text.contains("123")
                && segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.color == console.get_style("repr.number").color)
        }));

        let logger = logger.highlighter(NullHighlighter);
        let segments = captured_segments(&logger, &record);
        assert!(plain_segments(&segments).contains("value=123"));
        assert!(segments.iter().all(|segment| {
            segment
                .style
                .as_ref()
                .is_none_or(|style| style.color.is_none())
        }));
    }

    #[test]
    fn logger_repeated_unicode_time_keeps_message_column_alignment() {
        let console = Arc::new(
            Console::builder()
                .width(16)
                .file(Box::new(std::io::sink()))
                .build(),
        );
        let logger = RichLogger::new(console)
            .time_format("界")
            .show_level(false)
            .show_path(false)
            .highlighter(NullHighlighter);
        let first = Record::builder()
            .args(format_args!("first"))
            .level(Level::Info)
            .build();
        let second = Record::builder()
            .args(format_args!("second"))
            .level(Level::Info)
            .build();
        assert_eq!(
            plain_segments(&captured_segments(&logger, &first)),
            "界 first        \n"
        );
        assert_eq!(
            plain_segments(&captured_segments(&logger, &second)),
            "   second       \n"
        );
    }

    #[test]
    fn logger_record_passes_through_console_hooks_and_capture_once() {
        use crate::console::RenderHook;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingHook(Arc<AtomicUsize>);

        impl RenderHook for CountingHook {
            fn process(&self, _: &Console, segments: &[Segment<'static>]) -> Vec<Segment<'static>> {
                self.0.fetch_add(1, Ordering::SeqCst);
                let mut result = segments.to_vec();
                result.push(Segment::plain("hooked\n"));
                result
            }
        }

        let console = Arc::new(
            Console::builder()
                .width(16)
                .file(Box::new(std::io::sink()))
                .build(),
        );
        let calls = Arc::new(AtomicUsize::new(0));
        console.push_render_hook(Arc::new(CountingHook(Arc::clone(&calls))));
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_path(false)
            .highlighter(NullHighlighter);
        let record = Record::builder()
            .args(format_args!("one\ntwo"))
            .level(Level::Info)
            .build();
        assert_eq!(
            plain_segments(&captured_segments(&logger, &record)),
            "INFO     one    \n         two    \nhooked\n"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[cfg(feature = "tracing")]
    #[test]
    fn tracing_events_use_the_same_message_columns() {
        use tracing_subscriber::prelude::*;

        let console = Arc::new(
            Console::builder()
                .width(24)
                .file(Box::new(std::io::sink()))
                .build(),
        );
        let logger = RichLogger::new(Arc::clone(&console))
            .show_time(false)
            .show_path(false)
            .highlighter(NullHighlighter);
        let subscriber = tracing_subscriber::registry().with(RichTracingLayer::with_logger(logger));
        console.begin_capture();
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(payload = 42, "line one\nline two");
        });
        let output = plain_segments(&console.end_capture());
        assert_eq!(
            output.lines().map(str::trim_end).collect::<Vec<_>>(),
            [
                "INFO     line one",
                "         line two",
                "         payload=42"
            ]
        );
    }

    #[cfg(feature = "tracing")]
    #[test]
    fn tracing_error_message_and_sources_pass_through_hooks_together() {
        use crate::console::RenderHook;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tracing_subscriber::prelude::*;

        struct CompleteRecordHook(Arc<AtomicUsize>);

        impl RenderHook for CompleteRecordHook {
            fn process(&self, _: &Console, segments: &[Segment<'static>]) -> Vec<Segment<'static>> {
                let output = plain_segments(segments);
                assert!(output.contains("operation failed"));
                assert!(output.contains("Error (error): permission denied"));
                self.0.fetch_add(1, Ordering::SeqCst);
                segments.to_vec()
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let console = Arc::new(
            Console::builder()
                .width(60)
                .file(Box::new(std::io::sink()))
                .build(),
        );
        console.push_render_hook(Arc::new(CompleteRecordHook(Arc::clone(&calls))));
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_path(false)
            .highlighter(NullHighlighter)
            .rich_tracebacks(true);
        let subscriber = tracing_subscriber::registry().with(RichTracingLayer::with_logger(logger));
        tracing::subscriber::with_default(subscriber, || {
            let error =
                std::io::Error::new(std::io::ErrorKind::PermissionDenied, "permission denied");
            tracing::error!(error = &error as &dyn std::error::Error, "operation failed");
        });
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    // =========================================================================
    // RichLogger Initialization Tests
    // =========================================================================

    #[test]
    fn test_rich_logger_new_default() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console.clone());

        // Verify default settings
        assert_eq!(logger.level, LevelFilter::Info);
        assert!(logger.show_time);
        assert!(logger.omit_repeated_times);
        assert!(logger.show_level);
        assert!(logger.show_path);
        assert!(logger.enable_link_path);
        assert!(!logger.markup);
        assert_eq!(logger.keywords.len(), 8); // DEFAULT_KEYWORDS
        assert!(logger.keywords.contains(&"GET".to_string()));
        assert!(logger.keywords.contains(&"POST".to_string()));
    }

    #[test]
    fn test_rich_logger_builder_chain() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .level(LevelFilter::Debug)
            .show_time(false)
            .omit_repeated_times(false)
            .show_level(true)
            .show_path(false)
            .enable_link_path(false)
            .markup(true)
            .keywords(vec!["CUSTOM".to_string()]);

        assert_eq!(logger.level, LevelFilter::Debug);
        assert!(!logger.show_time);
        assert!(!logger.omit_repeated_times);
        assert!(logger.show_level);
        assert!(!logger.show_path);
        assert!(!logger.enable_link_path);
        assert!(logger.markup);
        assert_eq!(logger.keywords, vec!["CUSTOM".to_string()]);
    }

    #[test]
    fn test_rich_logger_time_format() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console).time_format("[hour]:[minute]");
        // Time format is successfully parsed (no panic)
        let _ = logger.format_time();
    }

    #[test]
    fn test_rich_logger_time_format_invalid() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        // Invalid format should not crash, just keeps the existing format
        let logger = RichLogger::new(console).time_format("invalid format spec");
        let _ = logger.format_time();
    }

    // =========================================================================
    // Log Level Filtering Tests
    // =========================================================================

    #[test]
    fn test_log_enabled_info_level() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console).level(LevelFilter::Info);

        // Info level: Info, Warn, Error enabled; Debug, Trace disabled
        let info_meta = log::Metadata::builder().level(Level::Info).build();
        let warn_meta = log::Metadata::builder().level(Level::Warn).build();
        let error_meta = log::Metadata::builder().level(Level::Error).build();
        let debug_meta = log::Metadata::builder().level(Level::Debug).build();
        let trace_meta = log::Metadata::builder().level(Level::Trace).build();

        assert!(logger.enabled(&info_meta));
        assert!(logger.enabled(&warn_meta));
        assert!(logger.enabled(&error_meta));
        assert!(!logger.enabled(&debug_meta));
        assert!(!logger.enabled(&trace_meta));
    }

    #[test]
    fn test_log_enabled_trace_level() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console).level(LevelFilter::Trace);

        // Trace level: all enabled
        let trace_meta = log::Metadata::builder().level(Level::Trace).build();
        let debug_meta = log::Metadata::builder().level(Level::Debug).build();
        let info_meta = log::Metadata::builder().level(Level::Info).build();

        assert!(logger.enabled(&trace_meta));
        assert!(logger.enabled(&debug_meta));
        assert!(logger.enabled(&info_meta));
    }

    #[test]
    fn test_log_enabled_error_only() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console).level(LevelFilter::Error);

        let error_meta = log::Metadata::builder().level(Level::Error).build();
        let warn_meta = log::Metadata::builder().level(Level::Warn).build();

        assert!(logger.enabled(&error_meta));
        assert!(!logger.enabled(&warn_meta));
    }

    // =========================================================================
    // Log Output Formatting Tests
    // =========================================================================

    #[test]
    fn test_format_record_includes_message_and_path() {
        let console = Arc::new(Console::builder().markup(false).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(true)
            .enable_link_path(false);

        let record = log::Record::builder()
            .args(format_args!("Hello"))
            .level(Level::Info)
            .file(Some("main.rs"))
            .line(Some(42))
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        assert!(plain.contains("Hello"));
        assert!(plain.contains("main.rs:42"));
    }

    #[test]
    fn test_format_record_with_time() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(true)
            .show_level(false)
            .show_path(false);

        let record = log::Record::builder()
            .args(format_args!("Test message"))
            .level(Level::Info)
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        // Time should be present (has some pattern with colons or brackets)
        // The exact format depends on time_format, but we check message is there
        assert!(plain.contains("Test message"));
    }

    #[test]
    fn test_format_record_without_time() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(false);

        let record = log::Record::builder()
            .args(format_args!("No time"))
            .level(Level::Info)
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        // Should only contain the message
        assert_eq!(plain.trim(), "No time");
    }

    #[test]
    fn test_format_record_with_level() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(true)
            .show_path(false);

        let record = log::Record::builder()
            .args(format_args!("Leveled"))
            .level(Level::Warn)
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        assert!(plain.contains("WARN"));
        assert!(plain.contains("Leveled"));
    }

    #[test]
    fn test_format_record_level_styles() {
        // Test that each level gets a consistent style
        let logger = RichLogger::new(Arc::new(Console::new()));
        let _trace_style = logger.level_style(Level::Trace);
        let _debug_style = logger.level_style(Level::Debug);
        let info_style = logger.level_style(Level::Info);
        let warn_style = logger.level_style(Level::Warn);
        let error_style = logger.level_style(Level::Error);

        // Each call with the same level should return the same style
        assert_eq!(
            logger.level_style(Level::Info),
            info_style,
            "Style should be consistent"
        );

        // Different levels should have different styles (at least some of them)
        // The default theme gives distinct info, warning, and error styles.
        assert_ne!(
            info_style, error_style,
            "Info and Error should have different styles"
        );
        assert_ne!(
            warn_style, error_style,
            "Warn and Error should have different styles"
        );
    }

    #[test]
    fn test_format_record_without_path() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(false);

        let record = log::Record::builder()
            .args(format_args!("No path"))
            .level(Level::Info)
            .file(Some("should_not_appear.rs"))
            .line(Some(99))
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        assert!(!plain.contains("should_not_appear.rs"));
        assert!(!plain.contains("99"));
    }

    #[test]
    fn test_format_record_with_link_path() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(true)
            .enable_link_path(true);

        let record = log::Record::builder()
            .args(format_args!("Linked"))
            .level(Level::Info)
            .file(Some("linked.rs"))
            .line(Some(10))
            .build();

        let text = formatted_text(&logger, &record);
        // The text should contain the path (link is in the style)
        let plain = text.plain();
        assert!(plain.contains("linked.rs:10"));
    }

    // =========================================================================
    // Keyword Highlighting Tests
    // =========================================================================

    #[test]
    fn test_format_record_keyword_highlighting() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(false)
            .keywords(vec!["KEYWORD".to_string()]);

        let record = log::Record::builder()
            .args(format_args!("This has KEYWORD inside"))
            .level(Level::Info)
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        assert!(plain.contains("KEYWORD"));
    }

    #[test]
    fn test_format_record_http_keywords() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(false);

        // Default keywords include HTTP methods
        let record = log::Record::builder()
            .args(format_args!("GET /api/users POST /api/login"))
            .level(Level::Info)
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        assert!(plain.contains("GET"));
        assert!(plain.contains("POST"));
    }

    #[test]
    fn test_format_record_empty_keywords() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(false)
            .keywords(vec![]); // No keywords

        let record = log::Record::builder()
            .args(format_args!("GET should not be highlighted"))
            .level(Level::Info)
            .build();

        // Should not crash with empty keywords
        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        assert!(plain.contains("GET"));
    }

    // =========================================================================
    // Markup Tests
    // =========================================================================

    #[test]
    fn test_format_record_with_markup() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(false)
            .markup(true);

        let record = log::Record::builder()
            .args(format_args!("[bold]Bold text[/bold]"))
            .level(Level::Info)
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        // Markup should be parsed, not shown as literal
        assert!(plain.contains("Bold text"));
        assert!(!plain.contains("[bold]"));
    }

    #[test]
    fn test_format_record_without_markup() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(false)
            .markup(false);

        let record = log::Record::builder()
            .args(format_args!("[bold]Not parsed[/bold]"))
            .level(Level::Info)
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        // Markup tags should appear as literal text
        assert!(plain.contains("[bold]"));
    }

    // =========================================================================
    // Omit Repeated Times Tests
    // =========================================================================

    #[test]
    fn test_format_record_omit_repeated_times() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(true)
            .omit_repeated_times(true)
            .show_level(false)
            .show_path(false);

        // First record should have time
        let record1 = log::Record::builder()
            .args(format_args!("First"))
            .level(Level::Info)
            .build();
        let text1 = formatted_text(&logger, &record1);
        let plain1 = text1.plain();

        // Second record within same second should have blank time
        let record2 = log::Record::builder()
            .args(format_args!("Second"))
            .level(Level::Info)
            .build();
        let text2 = formatted_text(&logger, &record2);
        let plain2 = text2.plain();

        // Both should contain their messages
        assert!(plain1.contains("First"));
        assert!(plain2.contains("Second"));
        // Second should have spaces where time was (if within same second)
    }

    #[test]
    fn test_format_record_no_omit_repeated_times() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(true)
            .omit_repeated_times(false)
            .show_level(false)
            .show_path(false);

        let record1 = log::Record::builder()
            .args(format_args!("First"))
            .level(Level::Info)
            .build();
        let _ = formatted_text(&logger, &record1);

        let record2 = log::Record::builder()
            .args(format_args!("Second"))
            .level(Level::Info)
            .build();
        let text2 = formatted_text(&logger, &record2);

        // Second record should still show time (not omitted)
        let plain2 = text2.plain();
        assert!(plain2.contains("Second"));
    }

    // =========================================================================
    // Thread Safety Tests
    // =========================================================================

    #[test]
    fn test_logger_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<RichLogger>();
    }

    #[test]
    fn test_logger_multithreaded_enabled() {
        use std::thread;

        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = Arc::new(RichLogger::new(console).level(LevelFilter::Info));

        // Test that enabled() can be called from multiple threads safely
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let logger = Arc::clone(&logger);
                thread::spawn(move || {
                    for _ in 0..100 {
                        let level = match i % 5 {
                            0 => Level::Trace,
                            1 => Level::Debug,
                            2 => Level::Info,
                            3 => Level::Warn,
                            _ => Level::Error,
                        };
                        let meta = log::Metadata::builder().level(level).build();
                        let _ = logger.enabled(&meta);
                    }
                })
            })
            .collect();

        for handle in handles {
            handle.join().expect("Thread should not panic");
        }
    }

    // =========================================================================
    // Flush Behavior Tests
    // =========================================================================

    #[test]
    fn test_logger_flush_is_noop() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console);
        // flush() should not panic and is a no-op
        logger.flush();
    }

    // =========================================================================
    // Edge Cases
    // =========================================================================

    #[test]
    fn test_format_record_empty_message() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(false);

        let record = log::Record::builder()
            .args(format_args!(""))
            .level(Level::Info)
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        assert_eq!(plain.trim(), "");
    }

    #[test]
    fn test_format_record_no_file_no_line() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(true)
            .enable_link_path(false);

        let record = log::Record::builder()
            .args(format_args!("No file info"))
            .level(Level::Info)
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        // Should just have the message, no path
        assert!(plain.contains("No file info"));
    }

    #[test]
    fn test_format_record_file_no_line() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(true)
            .enable_link_path(false);

        let record = log::Record::builder()
            .args(format_args!("Has file"))
            .level(Level::Info)
            .file(Some("nolineno.rs"))
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        assert!(plain.contains("nolineno.rs"));
        // No line number, so no colon after filename
    }

    #[test]
    fn test_format_record_unicode_message() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(false);

        let record = log::Record::builder()
            .args(format_args!("Unicode: \u{1F600} \u{1F4BB} \u{2764}"))
            .level(Level::Info)
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        assert!(plain.contains("\u{1F600}"));
        assert!(plain.contains("\u{1F4BB}"));
    }

    #[test]
    fn test_format_record_multiline_message() {
        let console = Arc::new(Console::builder().force_terminal(true).build());
        let logger = RichLogger::new(console)
            .show_time(false)
            .show_level(false)
            .show_path(false);

        let record = log::Record::builder()
            .args(format_args!("Line 1\nLine 2\nLine 3"))
            .level(Level::Info)
            .build();

        let text = formatted_text(&logger, &record);
        let plain = text.plain();
        assert!(plain.contains("Line 1"));
        assert!(plain.contains("Line 2"));
        assert!(plain.contains("Line 3"));
    }
}
