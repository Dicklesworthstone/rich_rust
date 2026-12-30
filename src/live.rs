//! Live display system for dynamic terminal updates.
//!
//! This module implements Rich-style Live updates with cursor control.

use std::io;
use std::io::{IsTerminal, Read, Write};
use std::panic::{self, AssertUnwindSafe};
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::ansi::AnsiStreamDecoder;
use crate::console::{Console, ConsoleOptions, RenderHook};
use crate::renderables::{Renderable, Screen, group};
use crate::segment::{ControlCode, ControlType, Segment, adjust_line_length, split_lines};
use crate::style::Style;
use crate::sync::{lock_recover, read_recover, write_recover};
use crate::text::{JustifyMethod, OverflowMethod, Text};

use os_pipe::PipeReader;

mod stdio;

use stdio::{StderrOverride, StdoutOverride};

/// Vertical overflow handling for Live renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VerticalOverflowMethod {
    Crop,
    #[default]
    Ellipsis,
    Visible,
}

/// Configuration for Live.
#[derive(Debug, Clone)]
pub struct LiveOptions {
    pub screen: bool,
    pub auto_refresh: bool,
    pub refresh_per_second: f64,
    pub transient: bool,
    /// Route terminal stdout through the display. Shell pipes and files keep their bytes.
    pub redirect_stdout: bool,
    /// Route terminal stderr through the display. Shell pipes and files keep their bytes.
    pub redirect_stderr: bool,
    pub vertical_overflow: VerticalOverflowMethod,
}

impl LiveOptions {
    pub(crate) fn refresh_interval(&self) -> io::Result<Duration> {
        Duration::try_from_secs_f64(self.refresh_per_second.recip())
            .ok()
            .filter(|interval| !interval.is_zero())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "refresh_per_second must be > 0 and produce a finite, nonzero refresh interval",
                )
            })
    }
}

impl Default for LiveOptions {
    fn default() -> Self {
        Self {
            screen: false,
            auto_refresh: true,
            refresh_per_second: 4.0,
            transient: false,
            redirect_stdout: true,
            redirect_stderr: true,
            vertical_overflow: VerticalOverflowMethod::Ellipsis,
        }
    }
}

/// Live display handle for dynamic terminal updates.
///
/// `Live` provides Rich-style live updates with cursor control, allowing
/// content to be updated in-place without scrolling.
///
/// # Thread Safety
///
/// `Live` is `Send + Sync` and can be cloned to share between threads. The
/// [`update`](Live::update) and [`refresh`](Live::refresh) methods are safe
/// to call concurrently.
///
/// Dropping a clone leaves the other handles running. The final handle stops
/// its display automatically; calling [`stop`](Live::stop) explicitly stops
/// the display shared by all its clones.
///
/// Nested displays share one terminal session. They may stop in any order;
/// the first display's screen, refresh, and transient settings remain in effect
/// until the last active display stops.
///
/// On noninteractive outputs, regular console messages pass through immediately
/// and refreshes stay silent. Stopping a persistent display writes its latest
/// content once; transient displays leave no final snapshot.
///
/// When using auto-refresh, an internal thread handles periodic updates.
/// All internal state is protected by mutexes with poison recovery.
///
/// # Example
///
/// ```rust,ignore
/// use std::sync::Arc;
/// use std::thread;
/// use rich_rust::prelude::*;
///
/// let console = Arc::new(Console::new());
/// let live = Arc::new(Live::new(Arc::clone(&console))
///     .renderable(Text::new("Initial")));
///
/// live.start(true).unwrap();
///
/// // Safe to update from multiple threads
/// let handles: Vec<_> = (0..4).map(|i| {
///     let l = Arc::clone(&live);
///     thread::spawn(move || {
///         l.update(Text::new(format!("From thread {i}")), true);
///     })
/// }).collect();
///
/// for h in handles { h.join().unwrap(); }
/// live.stop().unwrap();
/// ```
pub struct Live {
    inner: Arc<LiveInner>,
}

impl Clone for Live {
    fn clone(&self) -> Self {
        self.inner.user_handles.fetch_add(1, Ordering::Relaxed);
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

/// Write-only proxy that routes output through the Console during Live.
///
/// Complete lines are decoded and printed together; a complete partial line is
/// printed by [`Write::flush`] with a newline. A trailing incomplete UTF-8
/// character or ANSI sequence defers that whole line until more input arrives.
/// Call [`Self::finish`] at end of input to resolve any remaining incomplete tail.
/// A successful [`Write::write`] accepts all supplied
/// source bytes into the proxy. If printing those bytes fails, the error is
/// deferred until the next write (before accepting any new bytes) or flush.
/// [`Write::write_all`] reports the output error before returning, so formatted
/// writes also report failures promptly; its input may already be accepted.
/// Always finish the proxy to emit its final tail and observe pending errors.
///
/// An error may follow partial terminal output, so attempted complete lines
/// are consumed without automatic replay. An incomplete tail that has not yet
/// been printed remains buffered for a later write or flush.
#[derive(Clone)]
pub struct LiveWriter {
    console: Arc<Console>,
    decoder: AnsiStreamDecoder,
    pending_error: Option<Arc<io::Error>>,
}

impl LiveWriter {
    #[must_use]
    pub fn new(console: Arc<Console>) -> Self {
        Self {
            console,
            decoder: AnsiStreamDecoder::new(),
            pending_error: None,
        }
    }

    /// Finish the current input, emitting a final partial line with a newline.
    ///
    /// Unlike [`Write::flush`], this treats incomplete UTF-8 as malformed input
    /// and uses replacement characters. Incomplete ANSI commands are discarded
    /// with the same recovery behavior as [`AnsiStreamDecoder::finish`].
    /// A deferred output error is returned before consuming any buffered tail;
    /// call again to finish that tail after handling the error.
    pub fn finish(&mut self) -> io::Result<()> {
        self.flush_buffer(true)
    }

    fn flush_buffer(&mut self, end_of_input: bool) -> io::Result<()> {
        if let Some(error) = self.take_error() {
            return Err(error);
        }
        let decoded = if end_of_input {
            self.decoder.finish()
        } else {
            self.decoder.flush()
        };
        match decoded {
            Some(text) => self.print_text(&text),
            None => self.console.flush_output(),
        }
    }

    fn print_text(&self, text: &Text) -> io::Result<()> {
        let segments = self
            .console
            .render_text_segments(text, &self.console.options(), &text.end);
        self.console.write_rendered_segments(segments)
    }

    fn take_error(&mut self) -> Option<io::Error> {
        self.pending_error.take().map(|error| {
            Arc::try_unwrap(error).unwrap_or_else(|error| io::Error::new(error.kind(), error))
        })
    }
}

impl io::Write for LiveWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Returning Err must not consume any bytes from this call. A prior
        // batch may have failed after accepting its source input, so report
        // that failure before appending anything that the caller may retry.
        if let Some(error) = self.take_error() {
            return Err(error);
        }
        let mut lines = Vec::new();
        self.decoder.push(buf, |line| lines.push(line));

        if !lines.is_empty() {
            let sep = Text::new("\n");
            let mut joined = sep.join(lines.iter());
            joined.end = "\n".to_string();
            if let Err(error) = self.print_text(&joined) {
                // All input bytes have already been accepted. Report their
                // count now and retain the output error for the next operation.
                self.pending_error = Some(Arc::new(error));
            }
        }

        Ok(buf.len())
    }

    fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        if buf.is_empty() {
            return Ok(());
        }
        // Unlike write(), write_all() may fail after accepting input. Collect
        // a deferred error here so write!/writeln! callers learn of delivery
        // failures immediately, without retrying any already consumed bytes.
        while let Err(error) = self.write(buf) {
            // These interruptions occur before this input is accepted. Never
            // retry an error collected below after its bytes were consumed.
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        self.take_error().map_or(Ok(()), Err)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_buffer(false)
    }
}

type RenderableFactory = Arc<dyn Fn() -> Box<dyn Renderable + Send + Sync> + Send + Sync>;

struct RefreshWorker {
    handle: JoinHandle<io::Result<()>>,
    stop: Arc<AtomicBool>,
}

pub(crate) struct LiveInner {
    console: Arc<Console>,
    options: Mutex<LiveOptions>,
    refresh_interval: Duration,
    renderable: RwLock<Option<Arc<dyn Renderable + Send + Sync>>>,
    get_renderable: Mutex<Option<RenderableFactory>>,
    user_handles: AtomicUsize,
    session_generation: AtomicUsize,
    started: AtomicBool,
    lifecycle_generation: Mutex<usize>,
    alt_screen_active: AtomicBool,
    refresh_thread: Mutex<Option<RefreshWorker>>,
    live_render: Mutex<LiveRender>,
    stdio_redirect: Mutex<Option<StdioRedirect>>,
}

pub(crate) struct LiveFinish {
    pub segments: Vec<Segment<'static>>,
    pub cleanup: Vec<Segment<'static>>,
    pub unwritten_cleanup: Vec<Segment<'static>>,
}

/// Roll back only this startup attempt, including when its initial render
/// unwinds. This guard is declared outside the terminal-initialization scope
/// so transition locks are always released before rollback runs.
struct LiveStartup<'a> {
    live: &'a Live,
    generation: Option<usize>,
    stdio_lease: Option<Arc<StdioRedirectLease>>,
}

impl Drop for LiveStartup<'_> {
    fn drop(&mut self) {
        if let Some(generation) = self.generation {
            let _ = self.live.inner.stop_registration(Some(generation), false);
            // A callback may have re-registered this driver as a nested
            // display before the old attempt failed. Its deferred start still
            // needs a worker even when the generation no longer matches.
            let _ = self.live.inner.start_refresh_thread_if_current();
        }
    }
}

impl Live {
    /// Create a Live instance.
    #[must_use]
    pub fn new(console: Arc<Console>) -> Self {
        Self::with_options(console, LiveOptions::default())
    }

    /// Create a Live instance with explicit options.
    ///
    /// # Panics
    /// Panics if the refresh rate cannot produce a finite, nonzero interval.
    /// Use [`Self::try_with_options`] for user-supplied refresh rates.
    #[must_use]
    pub fn with_options(console: Arc<Console>, options: LiveOptions) -> Self {
        Self::try_with_options(console, options).unwrap_or_else(|error| panic!("{error}"))
    }

    /// Create a display, returning [`io::ErrorKind::InvalidInput`] for an invalid
    /// refresh rate. Validation happens before terminal setup or worker startup.
    pub fn try_with_options(console: Arc<Console>, mut options: LiveOptions) -> io::Result<Self> {
        let refresh_interval = options.refresh_interval()?;
        if options.screen {
            options.transient = true;
        }
        Ok(Self {
            inner: Arc::new(LiveInner {
                console,
                refresh_interval,
                options: Mutex::new(options),
                renderable: RwLock::new(None),
                get_renderable: Mutex::new(None),
                user_handles: AtomicUsize::new(1),
                session_generation: AtomicUsize::new(0),
                started: AtomicBool::new(false),
                lifecycle_generation: Mutex::new(0),
                alt_screen_active: AtomicBool::new(false),
                refresh_thread: Mutex::new(None),
                live_render: Mutex::new(LiveRender::default()),
                stdio_redirect: Mutex::new(None),
            }),
        })
    }

    /// Set a static renderable to display.
    #[must_use]
    pub fn renderable<R>(self, renderable: R) -> Self
    where
        R: Renderable + Send + Sync + 'static,
    {
        self.update(renderable, false);
        self
    }

    /// Set a callback to provide dynamic renderables.
    #[must_use]
    pub fn get_renderable<F>(self, callback: F) -> Self
    where
        F: Fn() -> Box<dyn Renderable + Send + Sync> + Send + Sync + 'static,
    {
        let previous = lock_recover(&self.inner.get_renderable).replace(Arc::new(callback));
        // Captured values may update this Live when the old factory is dropped.
        drop(previous);
        self
    }

    /// Whether this handle currently has an active display registration.
    /// Clones share this state; an enclosing Live may continue after this one stops.
    #[must_use]
    pub fn is_started(&self) -> bool {
        self.inner.started.load(Ordering::Acquire)
    }

    /// Start the Live display.
    ///
    /// Failed initialization releases this registration and attempts terminal
    /// cleanup, so the same handle may be started again. The original startup
    /// error is returned even if cleanup also encounters an I/O error.
    ///
    /// Process-wide stdout/stderr capture belongs to one Console at a time.
    /// A new root requesting capture returns [`io::ErrorKind::WouldBlock`]
    /// while another capture is active or completing shutdown, before changing
    /// the display. Reuse the active Console, disable both redirection options,
    /// or retry after its final stop completes.
    /// A [`Console::screen`] guard on this console also returns
    /// [`io::ErrorKind::WouldBlock`] until the guard is released.
    /// With `refresh = true`, a nested display immediately redraws the shared
    /// frame as well. If that redraw fails, only this startup's registration
    /// is rolled back; the enclosing display remains active.
    /// Requests made from a Live render callback join its outer frame instead
    /// of reentering that callback; the outer output call reports delivery errors.
    pub fn start(&self, refresh: bool) -> io::Result<()> {
        let mut startup = LiveStartup {
            live: self,
            generation: None,
            stdio_lease: None,
        };
        {
            // Publish a fully initialized terminal session before another
            // handle can join it. Rendering and worker joins remain outside
            // this transition; only terminal setup writes occur inside it.
            let _transition = self.inner.console.live_transition();
            let mut generation = lock_recover(&self.inner.lifecycle_generation);
            if self.inner.started.load(Ordering::SeqCst) {
                return Ok(());
            }
            self.inner.console.check_screen_guard()?;
            // An existing driver retains its original capture policy. New
            // roots reserve process stdio before registration or terminal
            // writes, so refusal cannot undo another Console's cursor state.
            startup.stdio_lease = if self.inner.console.live_driver().is_none() {
                StdioRedirectLease::reserve(&self.inner.console, &self.inner.options())?
            } else {
                None
            };
            self.inner.started.store(true, Ordering::SeqCst);
            *generation = generation.wrapping_add(1);
            startup.generation = Some(*generation);
            // Nested registrations share initialization, but still honor the
            // requested first refresh and its generation-specific rollback.
            if self.inner.console.set_live(&self.inner)
                && let Err(error) = self.inner.initialize_root(startup.stdio_lease.clone())
            {
                // Retain this lease through rollback even if redirect construction
                // fails or terminal setup returns before it can install a capture.
                self.inner.started.store(false, Ordering::SeqCst);
                *generation = generation.wrapping_add(1);
                if let Some(driver) = self.inner.console.clear_live(&self.inner) {
                    // Failed capture setup has already joined its readers,
                    // and no output pump or render callback remains. Complete
                    // terminal rollback while other starts are still excluded,
                    // without joining threads or rendering a final frame.
                    let _ = self.inner.console.finish_live(&driver, || {
                        let mut controls = vec![ControlCode::new(ControlType::ShowCursor)];
                        if self.inner.alt_screen_active.swap(false, Ordering::SeqCst) {
                            controls.push(ControlCode::new(ControlType::DisableAltScreen));
                        }
                        LiveFinish {
                            segments: Vec::new(),
                            cleanup: controls
                                .into_iter()
                                .map(|control| Segment::control(vec![control]))
                                .collect(),
                            unwritten_cleanup: Vec::new(),
                        }
                    });
                }
                startup.generation = None;
                return Err(error);
            }
        }

        // The installed redirect now owns its reservation. Do not retain an
        // extra lease across user code that may stop and restart this display.
        drop(startup.stdio_lease.take());
        if refresh {
            self.refresh()?;
        }
        // Initial rendering may have stopped or restarted this handle, or
        // left a nested display using its driver. Launch only for a driver
        // still registered on this console, and publish the worker before a
        // concurrent stop can begin its join.
        self.inner.start_refresh_thread_if_current()?;
        startup.generation = None;
        Ok(())
    }

    /// Stop the Live display.
    ///
    /// Returns errors from the final frame, terminal cleanup, captured stream
    /// flushing, captured output delivery, or Unix stdio restoration. Cleanup is
    /// attempted even if writing the frame fails. A stop that joins the automatic
    /// refresh worker reports its first I/O error, even if later refreshes succeed.
    /// A callback stopping its own worker cannot join it or return that deferred
    /// error. A restarted display starts with a fresh worker. The registration is
    /// removed so that a later start can establish a fresh session.
    /// If other displays remain, their shared frame is refreshed immediately
    /// to erase this display's rows, and any redraw error is returned.
    /// Inside a Live render callback, this redraw joins the outer frame and
    /// that output call reports delivery errors.
    /// Stopping the last display from its renderer cleans up the last written
    /// frame without invoking that renderer recursively.
    /// With panic unwinding enabled, a final renderer's panic resumes after
    /// cleanup has been attempted. An aborting panic cannot run cleanup.
    ///
    /// On Unix and Windows, capture readers drain a finite snapshot of pending pipe bytes
    /// after restoring stdout/stderr. Inherited or duplicated pipe writers do
    /// not keep those readers alive; later writes to them can return
    /// [`io::ErrorKind::BrokenPipe`]. The pump processes queued chunks and
    /// flushes partial lines before an ordinary stop returns. A stop from the
    /// pump's own callback returns before that pump finishes this work.
    /// The pump continues draining after output I/O errors, and an ordinary
    /// stop reports its first error after joining it. A stop from the pump's
    /// own callback cannot report that pump's later errors.
    /// Rendering callbacks and output writers may still take arbitrary time.
    /// Captured Rust output buffers are flushed before lifecycle or override
    /// locks are acquired. Writes concurrent with stop may cross restoration;
    /// the drain guarantee covers bytes accepted by the capture pipes.
    pub fn stop(&self) -> io::Result<()> {
        self.inner.stop_registration(None, true)
    }

    /// Update the renderable content.
    ///
    /// Without an immediate refresh, an in-flight frame may finish using its
    /// existing snapshot. The next render uses the replacement. With `refresh`
    /// enabled, older prepared frames are invalidated before the new content is
    /// rendered. A configured `get_renderable` callback still takes precedence
    /// over static content. Use [`Self::try_update`] to handle immediate I/O errors.
    pub fn update<R>(&self, renderable: R, refresh: bool)
    where
        R: Renderable + Send + Sync + 'static,
    {
        let _ = self.try_update(renderable, refresh);
    }

    /// Replace the static content and return any error from an immediate refresh.
    ///
    /// With `refresh = false` this just installs the replacement. A failed
    /// immediate refresh leaves the new content available for a later redraw.
    /// A configured render callback retains its usual precedence.
    pub fn try_update<R>(&self, renderable: R, refresh: bool) -> io::Result<()>
    where
        R: Renderable + Send + Sync + 'static,
    {
        self.inner.replace_renderable(Arc::new(renderable), refresh);
        if refresh { self.refresh() } else { Ok(()) }
    }

    /// Refresh the live display.
    pub fn refresh(&self) -> io::Result<()> {
        self.inner.refresh_display()
    }

    /// Create a stdout proxy writer that routes output through the Console.
    #[must_use]
    pub fn stdout_proxy(&self) -> LiveWriter {
        LiveWriter::new(Arc::clone(&self.inner.console))
    }

    /// Create a stderr proxy writer that routes output through the Console.
    #[must_use]
    pub fn stderr_proxy(&self) -> LiveWriter {
        LiveWriter::new(Arc::clone(&self.inner.console))
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        if self.inner.user_handles.fetch_sub(1, Ordering::AcqRel) == 1 {
            // User rendering during an existing unwind can panic again and
            // abort before the terminal state has been restored.
            let _ = self.inner.stop_registration(None, !thread::panicking());
        }
    }
}

impl LiveInner {
    fn initialize_root(
        self: &Arc<Self>,
        stdio_lease: Option<Arc<StdioRedirectLease>>,
    ) -> io::Result<()> {
        *lock_recover(&self.live_render) = LiveRender::default();
        let options = self.options();
        if options.screen {
            // A writer may report an error after partially delivering the
            // escape sequence (or while flushing). Rollback must still try to
            // leave the alternate screen in that case.
            self.alt_screen_active.store(true, Ordering::SeqCst);
            self.console.set_alt_screen(true)?;
        }

        self.console.show_cursor(false)?;

        // Process-wide redirection is enabled only for a real interactive
        // terminal, never for forced-terminal test writers or piped output.
        self.maybe_start_stdio_redirect(stdio_lease)?;
        self.console
            .push_render_hook(Arc::clone(self) as Arc<dyn RenderHook>);
        Ok(())
    }

    fn options(&self) -> LiveOptions {
        lock_recover(&self.options).clone()
    }

    fn replace_renderable(
        self: &Arc<Self>,
        replacement: Arc<dyn Renderable + Send + Sync>,
        refresh: bool,
    ) {
        let previous = {
            let mut slot = write_recover(&self.renderable);
            let previous = slot.replace(replacement);
            // An immediate refresh must not be overwritten by an older frame.
            // Deferred updates leave snapshots intact: a renderable can update
            // a later sibling without forcing the whole frame to retry forever.
            // A configured factory takes precedence over this static slot.
            if refresh
                && self.started.load(Ordering::Acquire)
                && lock_recover(&self.get_renderable).is_none()
                && let Some(driver) = self.console.live_driver()
            {
                driver.invalidate_render();
            }
            previous
        };
        // User-defined destructors may themselves update or stop this Live.
        drop(previous);
    }

    fn stop_registration(
        self: &Arc<Self>,
        expected_generation: Option<usize>,
        render_final: bool,
    ) -> io::Result<()> {
        let driver = {
            let _transition = self.console.live_transition();
            let mut generation = lock_recover(&self.lifecycle_generation);
            if expected_generation.is_some_and(|expected| expected != *generation)
                || !self.started.swap(false, Ordering::SeqCst)
            {
                return Ok(());
            }
            *generation = generation.wrapping_add(1);
            self.console.clear_live(self)
        };
        if let Some(driver) = driver {
            return driver.stop_root(self, render_final);
        }
        if render_final {
            // Keep manual-refresh sessions accurate after nested or out-of-order
            // stops. No lifecycle lock may be held while survivors render.
            self.refresh_display()?;
        } else {
            // An initial render may have started a child before failing or
            // unwinding. Preserve the original driver's refresh policy for it
            // without invoking user rendering again during rollback.
            self.start_refresh_thread_if_current()?;
        }
        Ok(())
    }

    fn start_refresh_thread_if_current(self: &Arc<Self>) -> io::Result<()> {
        let _transition = self.console.live_transition();
        if self.console.is_interactive()
            && self.options().auto_refresh
            && self
                .console
                .live_driver()
                .is_some_and(|driver| Arc::ptr_eq(self, &driver))
            && !self.console.live_stack_snapshot().is_empty()
        {
            self.start_refresh_thread()?;
        }
        Ok(())
    }

    pub(crate) fn invalidate_render(&self) {
        self.session_generation.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn render_generation(&self) -> usize {
        self.session_generation.load(Ordering::Acquire)
    }

    pub(crate) fn prepare_render_hook(
        self: &Arc<Self>,
        console: &Console,
    ) -> Arc<PreparedLiveRender> {
        let options = console.options();
        let generation = self.session_generation.load(Ordering::Acquire);
        let screen = self.alt_screen_active.load(Ordering::Acquire);
        let frame = console.is_interactive().then(|| {
            // Run callbacks and size the frame before taking the writer lock.
            // Only placement relative to the last written frame is serialized.
            let lives = console.live_stack_snapshot();
            if screen {
                let segments = if let [live] = lives.as_slice() {
                    Screen::new(live.as_ref()).render_frame(console, &options)
                } else {
                    let stack = group(lives.iter().map(Arc::as_ref));
                    Screen::new(stack).render_frame(console, &options)
                };
                (
                    segments,
                    LiveRender {
                        shape: Some((options.max_width, options.size.height)),
                    },
                )
            } else {
                let overflow = self.options().vertical_overflow;
                let raw = Self::render_stack_segments(&lives, console, &options, overflow);
                let mut render = LiveRender::default();
                let segments = Self::render_live_segments(&mut render, &options, overflow, raw);
                (segments, render)
            }
        });
        Arc::new(PreparedLiveRender {
            driver: Arc::clone(self),
            generation,
            screen,
            frame,
            previous_render: Mutex::new(None),
        })
    }

    fn stop_root(self: &Arc<Self>, final_live: &Self, render_final: bool) -> io::Result<()> {
        let refreshed = self.stop_refresh_thread();
        let options = self.options();
        let alt_screen = self.alt_screen_active.load(Ordering::SeqCst);
        let console_options = self.console.options();
        let (raw, render_panic) = if render_final
            && !self.console.is_preparing_live()
            && !alt_screen
            && (self.console.is_interactive() || !options.transient)
        {
            // The session driver may have stopped before its children. Render
            // the last active display, never the driver's retired content.
            // No Live locks are held across this user code. Complete teardown
            // before propagating an unwind, without calling the renderer again.
            match panic::catch_unwind(AssertUnwindSafe(|| {
                self.console.with_live_render(|| {
                    final_live.current_renderable(&self.console, &console_options)
                })
            })) {
                Ok(raw) => (Some(raw), None),
                Err(payload) => (None, Some(payload)),
            }
        } else {
            (None, None)
        };
        // A caller can hold StdoutLock/StderrLock while printing through this
        // Console or stopping a handle. Never wait for those standard locks
        // while owning a lifecycle, override, or Console writer lock. Readers
        // remain active while buffered output is flushed into their pipes.
        let flushed = self.flush_captured_stdio();
        let (finished, redirect) = {
            // Retiring the driver and restoring its process I/O are one
            // transition. A new root must not install redirects between them.
            // Final user rendering above and thread joins below stay outside.
            let _transition = self.console.live_transition();
            let finished = panic::catch_unwind(AssertUnwindSafe(|| {
                self.console.finish_live(self, || {
                    let mut render = lock_recover(&self.live_render);
                    let previous_render = LiveRender {
                        shape: render.shape,
                    };
                    let mut segments = Vec::new();
                    let terminal = self.console.is_terminal();
                    let final_newline = terminal && raw.is_some();
                    if let Some(mut raw) = raw {
                        if self.console.is_interactive() {
                            let controls = render.position_cursor_controls();
                            if !controls.is_empty() {
                                segments.push(Segment::control(controls));
                            }
                        }
                        if terminal {
                            // The newline pushed below ends the final frame. A
                            // renderable whose last line already ends with one
                            // (ProgressBar) would otherwise leave a blank row,
                            // which active frames drop in the same way (#2).
                            Self::drop_final_terminator(&mut raw);
                        }
                        segments.extend(Self::render_live_segments(
                            &mut render,
                            &console_options,
                            VerticalOverflowMethod::Visible,
                            raw,
                        ));
                        if terminal {
                            segments.push(Segment::line());
                        }
                    }
                    let screen = self.alt_screen_active.swap(false, Ordering::SeqCst);
                    LiveFinish {
                        segments,
                        cleanup: if terminal {
                            render.cleanup_segments(screen, options.transient, final_newline)
                        } else {
                            Vec::new()
                        },
                        // A hook can panic before any final output is written. That
                        // path must restore the frame still visible on the terminal.
                        unwritten_cleanup: if terminal {
                            previous_render.cleanup_segments(screen, options.transient, false)
                        } else {
                            Vec::new()
                        },
                    }
                })
            }));
            let redirect = if matches!(&finished, Ok(Ok(false))) {
                None
            } else {
                self.detach_stdio_redirect()
            };
            (finished, redirect)
        };
        let restored = if let Some((mut redirect, restored)) = redirect {
            // A pump callback may start another Live session. Both the slot
            // and transition locks must be released before waiting for it.
            let joined = redirect.join_threads();
            // Serialize restoration of the Console writer with other root
            // initializations. A self-stopping pump holds its own lease until
            // its remaining output reaches that writer.
            let _transition = self.console.live_transition();
            drop(redirect);
            restored.and(joined)
        } else {
            Ok(())
        };
        let resumed = if matches!(&finished, Ok(Ok(false))) {
            // A final renderer may have joined a replacement while its refresh
            // was deferred to avoid recursive application-lock acquisition.
            // Render survivors only after that callback has released its locks.
            // Restore the worker first so a replacement renderer's panic cannot
            // leave a surviving automatic display permanently without ticks.
            let resumed = self.start_refresh_thread_if_current();
            let redrawn = if render_final && render_panic.is_none() {
                self.refresh_display()
            } else {
                Ok(())
            };
            redrawn.and(resumed)
        } else {
            Ok(())
        };
        if let Some(payload) = render_panic {
            panic::resume_unwind(payload);
        }
        match finished {
            Ok(result) => refreshed
                .and(result.map(|_| ()))
                .and(flushed)
                .and(restored)
                .and(resumed),
            Err(payload) => panic::resume_unwind(payload),
        }
    }

    fn flush_captured_stdio(&self) -> io::Result<()> {
        let (stdout, stderr) = {
            let redirect = lock_recover(&self.stdio_redirect);
            redirect.as_ref().map_or((false, false), |redirect| {
                (
                    redirect.stdout_override.is_some(),
                    redirect.stderr_override.is_some(),
                )
            })
        };
        // Neither the redirect slot nor either override is locked here.
        // Attempt both enabled streams even when the first flush fails.
        let stderr = if stderr { io::stderr().flush() } else { Ok(()) };
        let stdout = if stdout { io::stdout().flush() } else { Ok(()) };
        stderr.and(stdout)
    }

    fn maybe_start_stdio_redirect(
        &self,
        stdio_lease: Option<Arc<StdioRedirectLease>>,
    ) -> io::Result<()> {
        let Some(lease) = stdio_lease else {
            return Ok(());
        };

        // Idempotent: only one redirect instance per LiveInner.
        if lock_recover(&self.stdio_redirect).is_some() {
            return Ok(());
        }

        // Even when only the *other* stream is captured, the output pump
        // needs to write without acquiring Rust's standard-stream lock.
        // Duplicate the destination before either process stream is changed.
        let bypass = if self.console.writes_to_stderr() {
            os_pipe::dup_stderr()?
        } else {
            os_pipe::dup_stdout()?
        };

        let redirect = StdioRedirect::start(&self.console, Arc::clone(&lease))?;

        // The pump waits for this startup transition, so captured output
        // cannot be replayed until its bypass writer and Live hook are ready.
        lease.install_writer(&self.console, Box::new(bypass));

        *lock_recover(&self.stdio_redirect) = Some(redirect);
        Ok(())
    }

    /// Detach while holding the Console's transition lock, then join outside it.
    fn detach_stdio_redirect(&self) -> Option<(StdioRedirect, io::Result<()>)> {
        let mut redirect = lock_recover(&self.stdio_redirect).take()?;

        // Keep using the bypass until both process streams are restored.
        // Switching Console first could feed a concurrent pump write back
        // into the retiring capture pipe.
        let restored = redirect.restore_stdio();

        Some((redirect, restored))
    }

    fn current_renderable(
        &self,
        console: &Console,
        options: &ConsoleOptions,
    ) -> Vec<Segment<'static>> {
        let callback = lock_recover(&self.get_renderable).clone();
        if let Some(callback) = callback {
            let renderable = callback();
            return renderable
                .render(console, options)
                .into_iter()
                .map(Segment::into_owned)
                .collect();
        }

        let renderable = read_recover(&self.renderable).clone();
        if let Some(renderable) = renderable {
            return renderable
                .render(console, options)
                .into_iter()
                .map(Segment::into_owned)
                .collect();
        }

        Vec::new()
    }

    fn render_stack_segments(
        lives: &[Arc<Self>],
        console: &Console,
        options: &ConsoleOptions,
        overflow: VerticalOverflowMethod,
    ) -> Vec<Segment<'static>> {
        let mut output = Vec::new();
        let mut needs_separator = false;
        let mut remaining =
            (overflow != VerticalOverflowMethod::Visible).then_some(options.size.height);
        if remaining == Some(0) {
            return output;
        }
        for live in lives {
            // Bound the child's work before it builds its segments. The extra
            // row distinguishes an exact fit (including a final terminator)
            // from overflow, without changing a Layout or Panel's allocation.
            let child_options = remaining.map(|rows| {
                let budget = rows
                    .saturating_sub(usize::from(needs_separator))
                    .saturating_add(1);
                options.update_height_limit(budget.min(options.render_height()))
            });
            let segments =
                live.current_renderable(console, child_options.as_ref().unwrap_or(options));
            // Like Group, join only unterminated visible children. A control
            // may follow the final newline, or occupy a whole child on its own.
            if let Some(last) = segments
                .iter()
                .rfind(|segment| !segment.is_control() && !segment.text.is_empty())
            {
                if needs_separator {
                    output.push(Segment::line());
                    if let Some(rows) = &mut remaining {
                        *rows -= 1;
                    }
                }
                needs_separator = !last.text.ends_with('\n');
            }
            for mut segment in segments {
                if let Some(rows) = &mut remaining
                    && !segment.is_control()
                    && !segment.text.is_empty()
                {
                    // Once another row actually exists, retain the newline
                    // after the last visible row as evidence for Ellipsis.
                    // Later factories cannot contribute to this active frame.
                    if *rows == 0 {
                        return output;
                    }
                    for (index, _) in segment.text.match_indices('\n') {
                        *rows -= 1;
                        if *rows == 0 {
                            let end = index + 1;
                            if end < segment.text.len() {
                                segment.text = segment.text[..end].to_owned().into();
                                output.push(segment);
                                return output;
                            }
                            break;
                        }
                    }
                }
                output.push(segment);
            }
        }
        // A complete frame ending in a newline fits its last row. Unlike
        // the overflow case above this terminator does not add a blank row.
        Self::drop_final_terminator(&mut output);
        output
    }

    /// Removes the newline that ends the last visible line, if there is one.
    /// It terminates that line rather than opening another row. Controls after
    /// it and blank rows before it are kept.
    fn drop_final_terminator(segments: &mut [Segment<'static>]) {
        if let Some(segment) = segments
            .iter_mut()
            .rfind(|segment| !segment.is_control() && !segment.text.is_empty())
            && segment.text.ends_with('\n')
        {
            segment.text.to_mut().pop();
        }
    }

    fn render_live_segments(
        render: &mut LiveRender,
        options: &ConsoleOptions,
        vertical_overflow: VerticalOverflowMethod,
        raw_segments: Vec<Segment<'static>>,
    ) -> Vec<Segment<'static>> {
        let mut lines = split_lines(raw_segments.into_iter());

        let max_height = options.size.height;
        let mut needs_ellipsis = false;
        if lines.len() > max_height {
            match vertical_overflow {
                VerticalOverflowMethod::Crop => {
                    lines.truncate(max_height);
                }
                VerticalOverflowMethod::Ellipsis => {
                    lines.truncate(max_height.saturating_sub(1));
                    needs_ellipsis = max_height > 0;
                }
                VerticalOverflowMethod::Visible => {}
            }
        }

        if needs_ellipsis {
            let width = options.max_width;
            let mut ellipsis = Text::styled("...", Style::new().dim());
            ellipsis.overflow = OverflowMethod::Crop;
            ellipsis.justify = JustifyMethod::Center;
            ellipsis.pad(width, JustifyMethod::Center);
            let ellipsis_segments = ellipsis
                .render("")
                .into_iter()
                .map(Segment::into_owned)
                .collect();
            lines.push(ellipsis_segments);
        }

        let mut max_width = 0usize;
        let mut flattened = Vec::new();
        let height = lines.len();
        let last_index = height.saturating_sub(1);
        for (idx, line) in lines.into_iter().enumerate() {
            let width: usize = line.iter().map(Segment::cell_length).sum();
            max_width = max_width.max(width.min(options.max_width));
            if width > options.max_width {
                // An unbounded custom child must not wrap the terminal onto
                // extra rows that cursor cleanup would fail to account for.
                flattened.extend(adjust_line_length(line, options.max_width, None, false));
            } else {
                flattened.extend(line);
            }
            if idx < last_index {
                flattened.push(Segment::line());
            }
        }
        render.shape = Some((max_width, height));
        flattened
    }

    fn start_refresh_thread(self: &Arc<Self>) -> io::Result<()> {
        // Publish the thread handle before a stop can try to wake/join it.
        let mut refresh_thread = lock_recover(&self.refresh_thread);
        if refresh_thread.is_some() {
            return Ok(());
        }

        let inner = Arc::clone(self);
        let interval = self.refresh_interval;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);

        let handle = thread::Builder::new().spawn(move || {
            let mut result = Ok(());
            while !worker_stop.load(Ordering::Relaxed) {
                // An unpark token is retained if stop runs immediately before
                // this wait, so shutdown cannot lose its wakeup.
                thread::park_timeout(interval);
                if !worker_stop.load(Ordering::Relaxed) {
                    // Keep drawing after a transient error and retain the first
                    // failed tick for whoever joins this particular worker.
                    result = result.and(inner.refresh_display());
                }
            }
            result
        })?;

        *refresh_thread = Some(RefreshWorker { handle, stop });
        Ok(())
    }

    fn stop_refresh_thread(&self) -> io::Result<()> {
        let worker = lock_recover(&self.refresh_thread).take();
        if let Some(worker) = worker {
            worker.stop.store(true, Ordering::Relaxed);
            worker.handle.thread().unpark();
            if worker.handle.thread().id() != thread::current().id() {
                return worker
                    .handle
                    .join()
                    .unwrap_or_else(|_| Err(io::Error::other("Live refresh worker panicked")));
            }
        }
        Ok(())
    }

    fn refresh_display(&self) -> io::Result<()> {
        if let Some(driver) = self.console.live_driver()
            && !std::ptr::eq(self, driver.as_ref())
        {
            return driver.refresh_display();
        }

        if self.console.is_interactive() {
            return self.console.refresh_live();
        }
        Ok(())
    }
}

static STDIO_REDIRECT_OWNED: Mutex<bool> = Mutex::new(false);

/// A shared startup/session reservation, never a lock held across user code.
struct StdioRedirectLease {
    stdout: bool,
    stderr: bool,
    original_writer: Mutex<Option<SavedConsoleWriter>>,
}

struct SavedConsoleWriter {
    console: Arc<Console>,
    writer: Box<dyn Write + Send>,
}

impl StdioRedirectLease {
    fn new(stdout: bool, stderr: bool) -> Self {
        Self {
            stdout,
            stderr,
            original_writer: Mutex::new(None),
        }
    }

    fn install_writer(&self, console: &Arc<Console>, bypass: Box<dyn Write + Send>) {
        let writer = console.swap_file(bypass);
        *lock_recover(&self.original_writer) = Some(SavedConsoleWriter {
            console: Arc::clone(console),
            writer,
        });
    }

    fn reserve(console: &Console, options: &LiveOptions) -> io::Result<Option<Arc<Self>>> {
        if (!options.redirect_stdout && !options.redirect_stderr)
            || !console.is_interactive()
            || !console.is_terminal()
            || !console.uses_standard_stream()
        {
            return Ok(None);
        }

        // Check ownership before probing stdio: an owner's pipe is not a
        // terminal, including for Consoles constructed while capture is active.
        // Serialize this short probe so concurrent non-TTY starts never see a
        // temporary reservation as a real owner. No writes or callbacks occur
        // under this mutex.
        let mut owned = lock_recover(&STDIO_REDIRECT_OWNED);
        if *owned {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "Live stdout/stderr capture is active or completing shutdown; reuse the active Console, disable redirection, or retry after its final stop",
            ));
        }
        let stdout_is_terminal = io::stdout().is_terminal();
        let stderr_is_terminal = io::stderr().is_terminal();
        let destination_is_terminal = if console.writes_to_stderr() {
            stderr_is_terminal
        } else {
            stdout_is_terminal
        };
        // Capture only terminal streams. A shell may independently redirect
        // stdout to a pipeline or stderr to an error log.
        let stdout = options.redirect_stdout && stdout_is_terminal;
        let stderr = options.redirect_stderr && stderr_is_terminal;
        if !destination_is_terminal || (!stdout && !stderr) {
            return Ok(None);
        }
        *owned = true;
        Ok(Some(Arc::new(Self::new(stdout, stderr))))
    }
}

impl Drop for StdioRedirectLease {
    fn drop(&mut self) {
        // The session and its pump share this lease. Even a pump that stops
        // itself keeps its independent destination until its tails finish.
        // Restore the ordinary writer before admitting another capture.
        if let Some(saved) = lock_recover(&self.original_writer).take() {
            let _ = saved.console.swap_file(saved.writer);
        }
        if self.stdout || self.stderr {
            *lock_recover(&STDIO_REDIRECT_OWNED) = false;
        }
    }
}

#[derive(Clone, Copy)]
enum StdioStream {
    Stdout,
    Stderr,
}

/// Prepared before replacing either process stream, so an allocation or pipe
/// configuration failure does not change process stdout/stderr.
struct CaptureReader {
    pipe: PipeReader,
    #[cfg(unix)]
    cancellation: (PipeReader, os_pipe::PipeWriter),
}

impl CaptureReader {
    fn pipe() -> io::Result<(Self, os_pipe::PipeWriter)> {
        let (pipe, writer) = os_pipe::pipe()?;
        #[cfg(windows)]
        win_pipes_sys::peek_named_pipe(&pipe, None)?;
        #[cfg(unix)]
        let cancellation = {
            rustix::io::ioctl_fionbio(&pipe, true)?;
            // Validate that this platform supports the finite shutdown
            // snapshot before taking ownership of process stdout/stderr.
            rustix::io::retry_on_intr(|| rustix::io::ioctl_fionread(&pipe))?;
            let (reader, writer) = os_pipe::pipe()?;
            rustix::io::ioctl_fionbio(&writer, true)?;
            (reader, writer)
        };
        Ok((
            Self {
                pipe,
                #[cfg(unix)]
                cancellation,
            },
            writer,
        ))
    }
}

struct ReaderThread {
    handle: JoinHandle<()>,
    #[cfg(unix)]
    cancellation: Option<os_pipe::PipeWriter>,
}

impl ReaderThread {
    fn cancel(&mut self) {
        // A nonblocking byte wakes poll even if a fork retained a copy of
        // this private writer. A full pipe is already readable; dropping the
        // writer also wakes readers when no other copy remains.
        #[cfg(unix)]
        if let Some(mut writer) = self.cancellation.take() {
            let _ = writer.write_all(&[1]);
        }
        #[cfg(windows)]
        self.handle.thread().unpark();
    }
}

struct StdioRedirect {
    stop: Arc<AtomicBool>,
    stdout_override: Option<StdoutOverride>,
    stderr_override: Option<StderrOverride>,
    stdout_reader: Option<ReaderThread>,
    stderr_reader: Option<ReaderThread>,
    pump: Option<JoinHandle<io::Result<()>>>,
    // Release only after overrides, writers and joined workers are finished.
    // Startup also retains a clone until terminal rollback has completed.
    _lease: Option<Arc<StdioRedirectLease>>,
}

impl StdioRedirect {
    fn start(console: &Arc<Console>, lease: Arc<StdioRedirectLease>) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stdout_pipe = lease.stdout.then(CaptureReader::pipe).transpose()?;
        let stderr_pipe = lease.stderr.then(CaptureReader::pipe).transpose()?;
        let (stdout, stdout_writer) = stdout_pipe.unzip();
        let (stderr, stderr_writer) = stderr_pipe.unzip();
        let mut redirect = Self {
            stop,
            stdout_override: None,
            stderr_override: None,
            stdout_reader: None,
            stderr_reader: None,
            pump: None,
            _lease: Some(Arc::clone(&lease)),
        };
        let (tx, rx) = std::sync::mpsc::channel::<(StdioStream, Vec<u8>)>();
        let started: io::Result<()> = (|| {
            // Start readers before replacing process descriptors so concurrent
            // writers can make progress throughout the remaining setup.
            redirect.stdout_reader = stdout
                .map(|reader| {
                    Self::start_reader_thread(
                        reader,
                        tx.clone(),
                        Arc::clone(&redirect.stop),
                        StdioStream::Stdout,
                    )
                })
                .transpose()?;
            redirect.stderr_reader = stderr
                .map(|reader| {
                    Self::start_reader_thread(
                        reader,
                        tx.clone(),
                        Arc::clone(&redirect.stop),
                        StdioStream::Stderr,
                    )
                })
                .transpose()?;
            if let Some(writer) = stdout_writer {
                redirect.stdout_override = Some(StdoutOverride::from_io(writer)?);
            }
            if let Some(writer) = stderr_writer {
                redirect.stderr_override = Some(StderrOverride::from_io(writer)?);
            }
            let pump_console = Arc::clone(console);
            redirect.pump = Some(thread::Builder::new().spawn(move || {
                // A callback can stop Live from this worker, where teardown
                // cannot join itself. Retain capture ownership until its last
                // output and buffered tails reach the retiring console.
                let _lease = lease;
                // The caller installs the bypass writer and Live hook before
                // releasing this transition. Never hold it across callbacks.
                drop(pump_console.live_transition());
                Self::pump_output(pump_console, &rx)
            })?);
            Ok(())
        })();
        drop(tx);
        if let Err(error) = started {
            // The pump is launched last, so failure can only leave readers.
            // They invoke no user callbacks and can be cancelled and joined
            // safely while the caller still holds the startup transition.
            // Console has not acquired an override writer yet. Preserve the
            // startup error while still attempting both stream restorations.
            let _ = redirect.restore_stdio();
            let _ = redirect.join_threads();
            return Err(error);
        }
        Ok(redirect)
    }

    fn pump_output(
        console: Arc<Console>,
        rx: &std::sync::mpsc::Receiver<(StdioStream, Vec<u8>)>,
    ) -> io::Result<()> {
        // Pipe reads can split characters, ANSI sequences or lines, and may
        // contain several lines at once. Keep each stream's byte buffering and
        // ANSI state independent, using the same proxy behavior as LiveWriter.
        let mut stdout = LiveWriter::new(Arc::clone(&console));
        let mut stderr = LiveWriter::new(console);
        let mut result = Ok(());
        // Readers close their senders only after their final pipe drain. An
        // empty queue during teardown is not EOF: a reader may still be
        // delivering bytes already accepted by the captured descriptor.
        while let Ok((stream, chunk)) = rx.recv() {
            let writer = match stream {
                StdioStream::Stdout => &mut stdout,
                StdioStream::Stderr => &mut stderr,
            };
            // Retain the first failure but continue consuming the channel.
            // Readers must be able to finish, and the other stream may still
            // have buffered output to deliver after a transient writer error.
            result = result.and(writer.write_all(&chunk));
        }
        // Flush bytes already received, including a final unterminated line.
        // Complete batches already flushed their destination. Avoid redundant
        // empty flushes after restoration: a stopping caller may still hold a
        // standard-stream lock while waiting for this pump to finish.
        let stdout = if stdout.decoder.has_buffered_line() {
            stdout.finish()
        } else {
            Ok(())
        };
        let stderr = if stderr.decoder.has_buffered_line() {
            stderr.finish()
        } else {
            Ok(())
        };
        result.and(stdout).and(stderr)
    }

    fn start_reader_thread(
        reader: CaptureReader,
        tx: std::sync::mpsc::Sender<(StdioStream, Vec<u8>)>,
        stop: Arc<AtomicBool>,
        stream: StdioStream,
    ) -> io::Result<ReaderThread> {
        #[cfg(unix)]
        {
            let CaptureReader {
                pipe,
                cancellation: (cancel_reader, cancel_writer),
            } = reader;
            let handle = thread::Builder::new().spawn(move || {
                Self::read_captured_pipe(pipe, &cancel_reader, &tx, &stop, stream);
            })?;
            Ok(ReaderThread {
                handle,
                cancellation: Some(cancel_writer),
            })
        }
        #[cfg(windows)]
        {
            let handle = thread::Builder::new().spawn(move || {
                Self::read_captured_pipe(reader.pipe, &tx, &stop, stream);
            })?;
            Ok(ReaderThread { handle })
        }
    }

    #[cfg(windows)]
    fn read_captured_pipe(
        mut reader: PipeReader,
        tx: &std::sync::mpsc::Sender<(StdioStream, Vec<u8>)>,
        stop: &AtomicBool,
        stream: StdioStream,
    ) {
        let mut buf = [0u8; 8192];
        loop {
            // Take the final snapshot only after observing restoration. The
            // read handle belongs exclusively to this worker, so these bytes
            // cannot disappear between the peek and the synchronous reads.
            let stopping = stop.load(Ordering::Acquire);
            let Ok(snapshot) = win_pipes_sys::peek_named_pipe(&reader, None) else {
                return;
            };
            let mut remaining = snapshot.total_bytes_available as usize;
            while remaining != 0 {
                let limit = remaining.min(buf.len());
                match reader.read(&mut buf[..limit]) {
                    Ok(0) => return,
                    Ok(n) => {
                        if tx.send((stream, buf[..n].to_vec())).is_err() {
                            return;
                        }
                        remaining -= n;
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => return,
                }
            }
            if stopping {
                return;
            }
            if snapshot.total_bytes_available == 0 {
                // Anonymous pipes have synchronous handles. Poll an idle
                // pipe without ever parking in ReadFile waiting for EOF.
                // unpark() also covers cancellation racing this wait.
                thread::park_timeout(Duration::from_millis(10));
            }
        }
    }

    #[cfg(unix)]
    fn read_captured_pipe(
        mut reader: PipeReader,
        cancellation: &PipeReader,
        tx: &std::sync::mpsc::Sender<(StdioStream, Vec<u8>)>,
        stop: &AtomicBool,
        stream: StdioStream,
    ) {
        use rustix::event::{PollFd, PollFlags, poll};

        let mut remaining = None;
        let mut cancelled = false;
        let mut buf = [0u8; 8192];
        loop {
            if remaining.is_none() && (cancelled || stop.load(Ordering::Acquire)) {
                // Restore process stdio first, then retain the bytes already
                // pending when this reader observes shutdown. Taking one
                // finite snapshot prevents a surviving writer from extending
                // shutdown forever. Already-queued chunks are retained too.
                remaining = Some(
                    rustix::io::retry_on_intr(|| rustix::io::ioctl_fionread(&reader)).unwrap_or(0),
                );
            }
            let limit = match remaining {
                Some(0) => break,
                Some(pending) => usize::try_from(pending)
                    .unwrap_or(usize::MAX)
                    .min(buf.len()),
                None => buf.len(),
            };
            match reader.read(&mut buf[..limit]) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send((stream, buf[..n].to_vec())).is_err() {
                        break;
                    }
                    if let Some(pending) = &mut remaining {
                        *pending -= n as u64;
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if remaining.is_some() {
                        break;
                    }
                    let mut fds = [
                        PollFd::new(&reader, PollFlags::IN),
                        PollFd::new(cancellation, PollFlags::IN),
                    ];
                    match poll(&mut fds, None) {
                        Ok(_) => cancelled = !fds[1].revents().is_empty(),
                        Err(rustix::io::Errno::INTR) => {}
                        Err(_) => break,
                    }
                }
                Err(_) => break,
            }
        }
    }

    fn restore_stdio(&mut self) -> io::Result<()> {
        #[cfg(unix)]
        let restored = {
            let stderr = self
                .stderr_override
                .as_mut()
                .map_or(Ok(()), StderrOverride::restore);
            let stdout = self
                .stdout_override
                .as_mut()
                .map_or(Ok(()), StdoutOverride::restore);
            // Attempt both streams even when the first restoration fails.
            stderr.and(stdout)
        };
        #[cfg(not(unix))]
        let restored = Ok(());

        // Non-Unix guards restore on drop. Preserve their creation order.
        // Unix guards are idempotent; Console may still own a saved writer.
        self.stderr_override.take();
        self.stdout_override.take();
        // Readers snapshot the remaining pipe bytes only after process stdio
        // is restored, so the final pre-restoration writes are included.
        self.stop.store(true, Ordering::Release);
        // Wake quiet readers even if a stream restoration reported an error.
        if let Some(reader) = &mut self.stdout_reader {
            reader.cancel();
        }
        if let Some(reader) = &mut self.stderr_reader {
            reader.cancel();
        }
        restored
    }

    fn join_threads(&mut self) -> io::Result<()> {
        // A render callback reached from redirected output may stop the final
        // Live display on the pump itself. Let that thread finish after this
        // cleanup returns rather than attempting to join itself.
        let current_thread = thread::current().id();
        if let Some(h) = self.stdout_reader.take()
            && h.handle.thread().id() != current_thread
        {
            let _ = h.handle.join();
        }
        if let Some(h) = self.stderr_reader.take()
            && h.handle.thread().id() != current_thread
        {
            let _ = h.handle.join();
        }

        // All reader senders have closed, so the pump consumes their complete
        // queued prefix and flushes its tails before releasing capture ownership.
        if let Some(h) = self.pump.take()
            && h.thread().id() != current_thread
        {
            return h
                .join()
                .unwrap_or_else(|_| Err(io::Error::other("Live captured output worker panicked")));
        }
        Ok(())
    }
}

impl Drop for StdioRedirect {
    fn drop(&mut self) {
        // Failed worker startup may leave a pipe with no active reader. The
        // guard's fallback restores without flushing into that pipe; normal
        // teardown explicitly flushes while both readers are still running.
        self.stderr_override.take();
        self.stdout_override.take();
        self.stop.store(true, Ordering::Release);
        // Normal teardown joins explicitly outside lifecycle locks. During
        // failed startup, wake detached readers and let them close their
        // senders; the pump's lease outlives its final queued output.
        for reader in [&mut self.stdout_reader, &mut self.stderr_reader]
            .into_iter()
            .flatten()
        {
            reader.cancel();
        }
    }
}

impl RenderHook for LiveInner {
    fn process(&self, _console: &Console, segments: &[Segment<'static>]) -> Vec<Segment<'static>> {
        // Only output to Console's own writer replaces the current driver
        // with a prepared hook. Separate writers and retired drivers keep this
        // inert hook, leaving factories and physical cursor state untouched.
        segments.to_vec()
    }
}

impl Renderable for LiveInner {
    fn render(&self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'_>> {
        self.current_renderable(console, options)
    }
}

pub(crate) struct PreparedLiveRender {
    driver: Arc<LiveInner>,
    generation: usize,
    screen: bool,
    frame: Option<(Vec<Segment<'static>>, LiveRender)>,
    previous_render: Mutex<Option<LiveRender>>,
}

impl PreparedLiveRender {
    /// Undo only the frame mutation made by this installed hook. Console must
    /// still hold its writer lock, and no output from the attempt may have
    /// reached the writer. Registration changes alone do not invalidate the
    /// checkpoint: they have not changed the physical terminal either.
    pub(crate) fn rollback_unwritten(&self) {
        let previous = lock_recover(&self.previous_render).take();
        if let Some(previous) = previous {
            *lock_recover(&self.driver.live_render) = previous;
        }
    }
}

impl RenderHook for PreparedLiveRender {
    fn process(&self, console: &Console, segments: &[Segment<'static>]) -> Vec<Segment<'static>> {
        let Some((frame, next_render)) = &self.frame else {
            return segments.to_vec();
        };
        if self.driver.session_generation.load(Ordering::Acquire) != self.generation
            || console
                .live_driver()
                .is_none_or(|driver| !Arc::ptr_eq(&self.driver, &driver))
        {
            // Check again under Console's writer lock, immediately before
            // calculating cursor movement and writing this prepared frame.
            return segments.to_vec();
        }
        let mut render = lock_recover(&self.driver.live_render);
        let mut output = Vec::new();
        if self.screen {
            output.push(Segment::control(vec![ControlCode::new(ControlType::Home)]));
        } else {
            let controls = render.position_cursor_controls();
            if !controls.is_empty() {
                output.push(Segment::control(controls));
            }
        }
        output.extend_from_slice(segments);
        output.extend_from_slice(frame);
        *lock_recover(&self.previous_render) = Some(*render);
        render.shape = next_render.shape;
        output
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct LiveRender {
    shape: Option<(usize, usize)>,
}

impl LiveRender {
    fn cleanup_segments(
        &self,
        screen: bool,
        transient: bool,
        final_newline: bool,
    ) -> Vec<Segment<'static>> {
        let mut segments = Vec::new();
        if !final_newline
            && !screen
            && !transient
            && self.shape.is_some_and(|(_, height)| height > 0)
        {
            // Keep subsequent output off the last displayed row without
            // invoking user hooks while unwinding.
            segments.push(Segment::line());
        }
        let mut controls = vec![ControlCode::new(ControlType::ShowCursor)];
        if screen {
            controls.push(ControlCode::new(ControlType::DisableAltScreen));
        } else if transient {
            controls.extend(if final_newline {
                self.restore_cursor_controls()
            } else {
                // Without a final newline, erase the current row first. Moving
                // up immediately would erase the log above the display.
                self.position_cursor_controls()
            });
        }
        segments.extend(
            controls
                .into_iter()
                .map(|control| Segment::control(vec![control])),
        );
        segments
    }

    fn position_cursor_controls(&self) -> Vec<ControlCode> {
        let Some((_, height)) = self.shape else {
            return Vec::new();
        };
        if height == 0 {
            return Vec::new();
        }

        let mut controls = Vec::new();
        controls.push(ControlCode::new(ControlType::CarriageReturn));
        controls.push(ControlCode::with_params_vec(
            ControlType::EraseInLine,
            vec![2],
        ));

        if height > 1 {
            for _ in 0..(height - 1) {
                controls.push(ControlCode::with_params_vec(ControlType::CursorUp, vec![1]));
                controls.push(ControlCode::with_params_vec(
                    ControlType::EraseInLine,
                    vec![2],
                ));
            }
        }

        controls
    }

    fn restore_cursor_controls(&self) -> Vec<ControlCode> {
        let Some((_, height)) = self.shape else {
            return Vec::new();
        };
        if height == 0 {
            return Vec::new();
        }

        let mut controls = Vec::new();
        controls.push(ControlCode::new(ControlType::CarriageReturn));
        for _ in 0..height {
            controls.push(ControlCode::with_params_vec(ControlType::CursorUp, vec![1]));
            controls.push(ControlCode::with_params_vec(
                ControlType::EraseInLine,
                vec![2],
            ));
        }
        controls
    }
}

#[cfg(test)]
#[path = "../tests/common/fake_terminal.rs"]
mod fake_terminal;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::ColorSystem;
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    #[derive(Clone)]
    struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

    impl SharedBuffer {
        fn new() -> Self {
            Self(Arc::new(Mutex::new(Vec::new())))
        }

        fn text(&self) -> String {
            let buf = self.0.lock().unwrap();
            String::from_utf8_lossy(&buf).to_string()
        }

        #[allow(dead_code)]
        fn clear(&self) {
            self.0.lock().unwrap().clear();
        }
    }

    impl Write for SharedBuffer {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.lock().unwrap().flush()
        }
    }

    fn make_test_console(buffer: SharedBuffer) -> Arc<Console> {
        Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer))
            .build()
            .shared()
    }

    // =========================================================================
    // LiveOptions Tests
    // =========================================================================

    #[test]
    fn test_live_options_default() {
        let options = LiveOptions::default();
        assert!(!options.screen);
        assert!(options.auto_refresh);
        assert!((options.refresh_per_second - 4.0).abs() < f64::EPSILON);
        assert!(!options.transient);
        assert!(options.redirect_stdout);
        assert!(options.redirect_stderr);
        assert_eq!(options.vertical_overflow, VerticalOverflowMethod::Ellipsis);
    }

    #[test]
    fn test_live_options_custom() {
        let options = LiveOptions {
            screen: true,
            auto_refresh: false,
            refresh_per_second: 10.0,
            transient: true,
            redirect_stdout: false,
            redirect_stderr: false,
            vertical_overflow: VerticalOverflowMethod::Crop,
        };
        assert!(options.screen);
        assert!(!options.auto_refresh);
        assert!((options.refresh_per_second - 10.0).abs() < f64::EPSILON);
        assert!(options.transient);
        assert!(!options.redirect_stdout);
        assert!(!options.redirect_stderr);
        assert_eq!(options.vertical_overflow, VerticalOverflowMethod::Crop);
    }

    // =========================================================================
    // VerticalOverflowMethod Tests
    // =========================================================================

    #[test]
    fn test_vertical_overflow_default() {
        let method = VerticalOverflowMethod::default();
        assert_eq!(method, VerticalOverflowMethod::Ellipsis);
    }

    #[test]
    fn test_vertical_overflow_variants() {
        let crop = VerticalOverflowMethod::Crop;
        let ellipsis = VerticalOverflowMethod::Ellipsis;
        let visible = VerticalOverflowMethod::Visible;

        assert_ne!(crop, ellipsis);
        assert_ne!(ellipsis, visible);
        assert_ne!(crop, visible);
    }

    // =========================================================================
    // Live Creation Tests
    // =========================================================================

    #[test]
    fn test_live_new() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let live = Live::new(console);
        // Should create without panic
        assert!(!live.inner.started.load(Ordering::SeqCst));
    }

    #[test]
    fn test_live_with_options() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let options = LiveOptions {
            auto_refresh: false,
            refresh_per_second: 2.0,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options);
        // Check options were applied
        let stored = live.inner.options();
        assert!(!stored.auto_refresh);
        assert!((stored.refresh_per_second - 2.0).abs() < f64::EPSILON);
    }

    #[test]
    fn test_live_pipe_skips_refresh_worker_and_frame_preparation() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let calls = Arc::new(AtomicUsize::new(0));
        let render_calls = Arc::clone(&calls);
        let live = Live::with_options(
            console.clone(),
            LiveOptions {
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            },
        )
        .get_renderable(move || {
            render_calls.fetch_add(1, Ordering::SeqCst);
            Box::new(Text::new("final"))
        });
        live.start(true).unwrap();
        live.refresh().unwrap();
        console.print_plain("log");
        assert!(lock_recover(&live.inner.refresh_thread).is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(buffer.text(), "log\n");

        live.stop().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(buffer.text(), "log\nfinal");
    }

    #[test]
    fn test_forced_interactivity_on_nonterminal_never_reserves_stdio() {
        use std::process::{Command, Stdio};

        const CHILD: &str = "RICH_RUST_TEST_NONTERMINAL_INTERACTIVE_CAPTURE";
        if std::env::var_os(CHILD).is_none() {
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "live::tests::test_forced_interactivity_on_nonterminal_never_reserves_stdio",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .stdin(Stdio::null())
                .output()
                .unwrap();
            assert!(
                child.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&child.stdout),
                String::from_utf8_lossy(&child.stderr)
            );
            return;
        }

        // Isolate the process-wide reservation from parallel tests. An active
        // owner exercises the policy before physical terminal probes, which
        // must otherwise report that its capture pipes are not terminals.
        for owned in [false, true] {
            *lock_recover(&STDIO_REDIRECT_OWNED) = owned;
            for stderr in [false, true] {
                let console = Console::builder()
                    .stderr(stderr)
                    .force_terminal(false)
                    .force_interactive(true)
                    .no_color()
                    .build();
                assert!(console.is_interactive());
                assert!(!console.is_terminal());
                assert!(console.uses_standard_stream());
                assert!(matches!(
                    StdioRedirectLease::reserve(&console, &LiveOptions::default()),
                    Ok(None)
                ));
                assert_eq!(*lock_recover(&STDIO_REDIRECT_OWNED), owned);
            }
        }
        *lock_recover(&STDIO_REDIRECT_OWNED) = false;
    }

    #[test]
    fn test_live_screen_enables_transient() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let options = LiveOptions {
            screen: true,
            transient: false, // Should be set to true when screen is true
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options);
        let stored = live.inner.options();
        assert!(
            stored.transient,
            "transient should be true when screen is true"
        );
    }

    #[test]
    #[should_panic(expected = "refresh_per_second must be > 0")]
    fn test_live_zero_refresh_rate_panics() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let options = LiveOptions {
            refresh_per_second: 0.0,
            ..LiveOptions::default()
        };
        let _live = Live::with_options(console, options);
    }

    #[test]
    #[should_panic(expected = "refresh_per_second must be > 0")]
    fn test_live_negative_refresh_rate_panics() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let options = LiveOptions {
            refresh_per_second: -1.0,
            ..LiveOptions::default()
        };
        let _live = Live::with_options(console, options);
    }

    // =========================================================================
    // Live Renderable Tests
    // =========================================================================

    #[test]
    fn test_live_renderable_builder() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let live = Live::new(console).renderable(Text::new("Content"));
        // Check that renderable was set
        let slot = live.inner.renderable.read().unwrap();
        assert!(slot.is_some());
    }

    #[test]
    fn test_live_get_renderable_callback() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let counter = Arc::new(Mutex::new(0));
        let counter_clone = Arc::clone(&counter);

        let live = Live::new(console).get_renderable(move || {
            let mut c = counter_clone.lock().unwrap();
            *c += 1;
            Box::new(Text::new(format!("Count: {}", *c)))
        });

        // Check that callback was set
        let slot = live.inner.get_renderable.lock().unwrap();
        assert!(slot.is_some());
    }

    #[test]
    fn test_live_refresh_outputs_renderable() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let options = LiveOptions {
            auto_refresh: false,
            screen: false,
            transient: false,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options).renderable(Text::new("Hello"));
        live.start(true).expect("start");
        let _ = live.refresh();
        live.stop().expect("stop");

        let text = buffer.text();
        assert!(text.contains("Hello"), "output missing: {text}");
    }

    // =========================================================================
    // Live Start/Stop Lifecycle Tests
    // =========================================================================

    #[test]
    fn test_live_start_stop() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let options = LiveOptions {
            auto_refresh: false,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options);

        assert!(!live.inner.started.load(Ordering::SeqCst));
        live.start(false).expect("start should succeed");
        assert!(live.inner.started.load(Ordering::SeqCst));
        live.stop().expect("stop should succeed");
        assert!(!live.inner.started.load(Ordering::SeqCst));
    }

    #[test]
    fn test_live_start_idempotent() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let options = LiveOptions {
            auto_refresh: false,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options);

        live.start(false).expect("first start");
        live.start(false).expect("second start should be no-op");
        live.start(false).expect("third start should be no-op");
        assert!(live.inner.started.load(Ordering::SeqCst));
        live.stop().expect("stop");
    }

    #[test]
    fn test_live_stop_idempotent() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let options = LiveOptions {
            auto_refresh: false,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options);

        live.start(false).expect("start");
        live.stop().expect("first stop");
        live.stop().expect("second stop should be no-op");
        live.stop().expect("third stop should be no-op");
        assert!(!live.inner.started.load(Ordering::SeqCst));
    }

    #[test]
    fn test_live_drop_stops() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let options = LiveOptions {
            auto_refresh: false,
            ..LiveOptions::default()
        };

        {
            let live = Live::with_options(console.clone(), options);
            live.start(false).expect("start");
            assert!(live.inner.started.load(Ordering::SeqCst));
            // Drop live here
        }
        // After drop, the Live should have stopped
    }

    // =========================================================================
    // Live Update Tests
    // =========================================================================

    #[test]
    fn test_live_update_renderable() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let options = LiveOptions {
            auto_refresh: false,
            screen: false,
            transient: false,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options).renderable(Text::new("First"));
        live.start(true).expect("start");

        // Update to new content
        live.update(Text::new("Second"), true);

        live.stop().expect("stop");

        let text = buffer.text();
        assert!(
            text.contains("Second"),
            "should contain updated content: {text}"
        );
    }

    #[test]
    fn test_live_update_without_refresh() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let options = LiveOptions {
            auto_refresh: false,
            screen: false,
            transient: false,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options).renderable(Text::new("Initial"));
        live.start(false).expect("start");

        // Update without refresh
        live.update(Text::new("Updated"), false);

        // Manually refresh
        let _ = live.refresh();

        live.stop().expect("stop");
    }

    // =========================================================================
    // Vertical Overflow Tests
    // =========================================================================

    /// Visible text of terminal output: CSI sequences and carriage returns removed.
    fn visible_text(text: &str) -> String {
        let mut out = String::new();
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            match c {
                '\x1b' => {
                    if chars.next() == Some('[') {
                        for c in chars.by_ref() {
                            if ('@'..='~').contains(&c) {
                                break;
                            }
                        }
                    }
                }
                '\r' => {}
                c => out.push(c),
            }
        }
        out
    }

    /// Stopping leaves the final frame followed by exactly one newline, whether
    /// or not the renderable ends its last line with one (#2).
    #[test]
    fn test_live_stop_leaves_no_blank_line_after_the_final_frame() {
        use crate::renderables::progress::ProgressBar;

        fn shown_after_stop<R: Renderable + Send + Sync + 'static>(renderable: R) -> String {
            let buffer = SharedBuffer::new();
            let console = Console::builder()
                .force_terminal(true)
                .width(60)
                .markup(false)
                .file(Box::new(buffer.clone()))
                .build()
                .shared();
            let options = LiveOptions {
                auto_refresh: false,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            };
            let live = Live::with_options(console, options).renderable(renderable);
            live.start(true).expect("start");
            live.stop().expect("stop");
            visible_text(&buffer.text())
        }

        /// Renders its text as is, trailing newlines included.
        struct Raw(&'static str);
        impl Renderable for Raw {
            fn render(&self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'_>> {
                vec![Segment::plain(self.0)]
            }
        }

        let mut bar = ProgressBar::with_total(1).description("progress");
        bar.update(1);
        let shown = shown_after_stop(bar);
        assert!(shown.ends_with('\n'), "{shown:?}");
        assert!(
            !shown.ends_with("\n\n"),
            "blank line after the bar: {shown:?}"
        );
        assert!(
            shown
                .lines()
                .last()
                .is_some_and(|line| line.contains("100%")),
            "{shown:?}"
        );

        let shown = shown_after_stop(Text::new("done"));
        assert!(shown.ends_with("done\n"), "{shown:?}");
        assert!(!shown.ends_with("\n\n"), "{shown:?}");

        // Only the terminator goes: a blank row the renderable asks for stays.
        let shown = shown_after_stop(Raw("ok\n\n"));
        assert!(shown.ends_with("ok\n\n"), "{shown:?}");
        assert!(!shown.ends_with("\n\n\n"), "{shown:?}");
    }

    #[test]
    fn test_live_vertical_overflow_ellipsis() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .width(10)
            .height(2)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let options = LiveOptions {
            auto_refresh: false,
            screen: false,
            transient: false,
            vertical_overflow: VerticalOverflowMethod::Ellipsis,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options).renderable(Text::new("a\nb\nc"));
        live.start(true).expect("start");
        let _ = live.refresh();
        live.stop().expect("stop");

        let text = buffer.text();
        assert!(text.contains("..."), "expected ellipsis, got: {text}");
    }

    #[test]
    fn test_live_vertical_overflow_crop() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .width(20)
            .height(2)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let options = LiveOptions {
            auto_refresh: false,
            screen: false,
            transient: false,
            vertical_overflow: VerticalOverflowMethod::Crop,
            ..LiveOptions::default()
        };
        let live =
            Live::with_options(console, options).renderable(Text::new("line1\nline2\nline3"));
        live.start(true).expect("start");
        let _ = live.refresh();
        live.stop().expect("stop");

        let text = buffer.text();
        // With crop, should not have ellipsis
        assert!(
            !text.contains("..."),
            "crop should not add ellipsis: {text}"
        );
    }

    #[test]
    fn test_live_vertical_overflow_visible() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .width(20)
            .height(2)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let options = LiveOptions {
            auto_refresh: false,
            screen: false,
            transient: false,
            vertical_overflow: VerticalOverflowMethod::Visible,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options)
            .renderable(Text::new("visible1\nvisible2\nvisible3"));
        live.start(true).expect("start");
        let _ = live.refresh();
        live.stop().expect("stop");

        // All lines should be visible
        let text = buffer.text();
        // No truncation or ellipsis
        assert!(
            !text.contains("..."),
            "visible should not add ellipsis: {text}"
        );
    }

    // =========================================================================
    // LiveWriter Tests
    // =========================================================================

    #[test]
    fn test_live_writer_proxy() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let live = Live::new(console.clone());
        let mut writer = live.stdout_proxy();
        let _ = writer.write_all(b"proxy output");

        let text = buffer.text();
        assert!(
            !text.contains("proxy output"),
            "LiveWriter should buffer until newline or flush"
        );

        let _ = writer.write_all(b"\n");
        let text = buffer.text();
        assert!(text.contains("proxy output"));
    }

    #[test]
    fn test_live_writer_stderr_proxy() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let live = Live::new(console.clone());
        let mut writer = live.stderr_proxy();
        let _ = writer.write_all(b"stderr content");

        let text = buffer.text();
        assert!(
            !text.contains("stderr content"),
            "LiveWriter should buffer until newline or flush"
        );

        let _ = writer.write_all(b"\n");
        let text = buffer.text();
        assert!(text.contains("stderr content"));
    }

    #[test]
    fn test_live_writer_decodes_ansi_sgr() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .color_system(ColorSystem::Standard)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let live = Live::new(console.clone());
        let mut writer = live.stdout_proxy();
        let _ = writer.write_all(b"\x1b[31mred\x1b[0m\n");

        let text = buffer.text();
        assert!(text.contains("red"));
        assert!(
            text.contains("\x1b["),
            "expected ANSI output when terminal is forced"
        );
    }

    #[test]
    fn test_live_writer_flush() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let live = Live::new(console);
        let mut writer = live.stdout_proxy();

        // Flush should not panic
        writer.flush().expect("flush should succeed");
    }

    #[test]
    fn test_live_writer_write_returns_length() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let live = Live::new(console);
        let mut writer = live.stdout_proxy();

        let data = b"test data";
        let written = writer.write(data).expect("write");
        assert_eq!(written, data.len());
    }

    #[test]
    fn test_live_writer_batches_many_lines_and_retains_partial_tail() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        let mut writer = LiveWriter::new(console);
        let lines = "x\n".repeat(4096);

        writer.write_all(format!("{lines}par").as_bytes()).unwrap();
        assert_eq!(buffer.text(), lines);
        writer.write_all(b"tial\nleft").unwrap();
        assert_eq!(buffer.text(), format!("{lines}partial\n"));
        writer.flush().unwrap();
        assert_eq!(buffer.text(), format!("{lines}partial\nleft\n"));
    }

    #[test]
    fn test_live_writer_crlf_newline_preserves_text() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        let live = Live::new(console);
        let mut writer = live.stdout_proxy();

        writer
            .write_all(b"crlf content\r\n")
            .expect("write_all should succeed");

        let text = buffer.text();
        assert!(text.contains("crlf content"));
    }

    #[test]
    fn test_live_writer_flush_with_trailing_cr_preserves_text() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        let live = Live::new(console);
        let mut writer = live.stdout_proxy();

        writer
            .write_all(b"flush content\r")
            .expect("write_all should succeed");
        writer.flush().expect("flush should succeed");

        let text = buffer.text();
        assert!(text.contains("flush content"));
    }

    #[test]
    fn test_live_writer_empty_flush_does_not_render_hooks_again() {
        struct CountingHook(Arc<AtomicUsize>);

        impl RenderHook for CountingHook {
            fn process(&self, _: &Console, segments: &[Segment<'static>]) -> Vec<Segment<'static>> {
                self.0.fetch_add(1, Ordering::SeqCst);
                segments.to_vec()
            }
        }

        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        let calls = Arc::new(AtomicUsize::new(0));
        console.push_render_hook(Arc::new(CountingHook(Arc::clone(&calls))));
        let mut writer = LiveWriter::new(console);
        writer.write_all(b"one\ntwo\n").unwrap();
        writer.flush().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        writer.write_all(b"tail").unwrap();
        writer.flush().unwrap();
        writer.flush().unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert_eq!(buffer.text(), "one\ntwo\ntail\n");
    }

    #[test]
    fn test_live_writer_flush_preserves_every_split_utf8_character() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(false)
            .width(80)
            .highlight(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let source = "café界🐱\n";
        for split in (1..source.len()).filter(|&split| !source.is_char_boundary(split)) {
            buffer.clear();
            let mut writer = LiveWriter::new(Arc::clone(&console));
            writer.write_all(&source.as_bytes()[..split]).unwrap();
            writer.flush().unwrap();
            writer.flush().unwrap();
            assert_eq!(buffer.text(), "", "flush at byte {split}");
            writer.write_all(&source.as_bytes()[split..]).unwrap();
            writer.flush().unwrap();
            assert_eq!(buffer.text(), source, "split at byte {split}");
        }

        // Known malformed bytes before an incomplete character must not hide
        // that later boundary or cause the valid continuation to be replaced.
        buffer.clear();
        let mut writer = LiveWriter::new(console);
        writer.write_all(b"bad \xff caf\xc3").unwrap();
        writer.flush().unwrap();
        assert_eq!(buffer.text(), "");
        writer.write_all(b"\xa9\n").unwrap();
        writer.flush().unwrap();
        assert_eq!(buffer.text(), "bad \u{fffd} café\n");
    }

    #[test]
    fn test_live_writer_flush_preserves_split_ansi_styles_and_links() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(false)
            .width(80)
            .highlight(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let link = "https://example.test";
        let cases = [
            ("\x1b[31m", "\x1b[0m", 1, None, None),
            (
                "\x1b]8;;https://example.test\x07",
                "\x1b]8;;\x07",
                4,
                Some(link),
                Some(4),
            ),
            (
                "\x1b]8;;https://example.test\x1b\\",
                "\x1b]8;;\x1b\\",
                4,
                Some(link),
                Some(4),
            ),
            ("\x1b(B", "\x1b(B", 4, None, Some(4)),
        ];
        for (open, close, body_color, body_link, suffix_color) in cases {
            let source = format!("prefix {open}value{close} suffix\n");
            let splits = (1..open.len())
                .map(|offset| 7 + offset)
                .chain((1..close.len()).map(|offset| 12 + open.len() + offset));
            for split in splits {
                let mut writer = LiveWriter::new(Arc::clone(&console));
                writer.write_all(b"\x1b[34mprior\n").unwrap();
                buffer.clear();
                console.begin_capture();
                writer.write_all(&source.as_bytes()[..split]).unwrap();
                writer.flush().unwrap();
                writer.flush().unwrap();
                assert_eq!(buffer.text(), "", "sequence {open:?}, byte {split}");
                writer.write_all(&source.as_bytes()[split..]).unwrap();
                writer.flush().unwrap();
                assert_eq!(buffer.text(), "prefix value suffix\n");
                let segments = console.end_capture();
                let style_for = |needle: &str| {
                    segments
                        .iter()
                        .find(|segment| segment.text.contains(needle))
                        .expect("visible text must survive fragmented commands")
                        .style
                        .as_ref()
                };
                let prefix = style_for("prefix").unwrap();
                assert_eq!(prefix.color, Some(crate::color::Color::from_ansi(4)));
                assert!(prefix.link.is_none());
                let body = style_for("value").unwrap();
                assert_eq!(body.color, Some(crate::color::Color::from_ansi(body_color)));
                assert_eq!(body.link.as_deref(), body_link);
                let suffix = style_for("suffix");
                assert_eq!(
                    suffix.and_then(|style| style.color.clone()),
                    suffix_color.map(crate::color::Color::from_ansi)
                );
                assert!(suffix.and_then(|style| style.link.as_deref()).is_none());
            }
        }
    }

    #[test]
    fn live_writer_skips_fragmented_graphics_without_buffering_payloads() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(false)
            .width(80)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        for control in [
            b"\x1b_Ga=T;encoded\n\r\x1b[31mdata\x1b\\".as_slice(),
            b"\x1b]1337;File=inline:YWJj\r\nZGVm\x07",
            b"\x1b]52;c;YWJj\nZGVm\x1b\\",
        ] {
            for split in 1..control.len() {
                buffer.clear();
                let mut writer = LiveWriter::new(Arc::clone(&console));
                writer.write_all(b"before").unwrap();
                writer.write_all(&control[..split]).unwrap();
                writer.flush().unwrap();
                assert_eq!(buffer.text(), "", "split {split}");
                writer.write_all(&control[split..]).unwrap();
                writer.write_all("after界\n".as_bytes()).unwrap();
                assert_eq!(buffer.text(), "beforeafter界\n", "split {split}");
            }
        }

        let payload = vec![b'q'; 16 * 1024];
        for command in [
            b"\x1bP".as_slice(),
            b"\x1b]1337;File=inline:",
            b"\x1b]52;c;",
        ] {
            buffer.clear();
            let mut writer = LiveWriter::new(Arc::clone(&console));
            writer.write_all(command).unwrap();
            for _ in 0..32 {
                writer.write_all(&payload).unwrap();
            }
            assert!(!writer.decoder.has_buffered_line());
            writer.finish().unwrap();
            writer.write_all(b"next\n").unwrap();
            assert_eq!(buffer.text(), "next\n");
        }
    }

    #[test]
    fn test_live_writer_finish_recovers_incomplete_input_once() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(false)
            .width(80)
            .highlight(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let cases: &[(&[u8], &str)] = &[
            (b"utf8 \xf0\x9f", "utf8 \u{fffd}\n"),
            (b"\x1b[31mansi \x1b[", "ansi \n"),
            (b"osc \x1b]8;;https://example.test\x1b", "osc \n"),
        ];
        for &(source, expected) in cases {
            buffer.clear();
            let mut writer = LiveWriter::new(Arc::clone(&console));
            writer.write_all(source).unwrap();
            writer.flush().unwrap();
            assert_eq!(buffer.text(), "");
            writer.finish().unwrap();
            assert_eq!(buffer.text(), expected);
            writer.finish().unwrap();
            assert_eq!(buffer.text(), expected, "finish must not replay output");
        }

        // Complete partial lines, including known malformed UTF-8, retain
        // the established flush behavior: print once and append a newline.
        buffer.clear();
        let mut writer = LiveWriter::new(console);
        writer.write_all(b"known \xff").unwrap();
        writer.flush().unwrap();
        assert_eq!(buffer.text(), "known \u{fffd}\n");
        writer.write_all(b"complete").unwrap();
        writer.flush().unwrap();
        writer.finish().unwrap();
        assert_eq!(buffer.text(), "known \u{fffd}\ncomplete\n");
    }

    #[test]
    fn test_live_writer_failed_flush_retains_incomplete_source() {
        struct FailFlush {
            buffer: SharedBuffer,
            fail: Arc<AtomicBool>,
        }

        impl Write for FailFlush {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.buffer.write(bytes)
            }

            fn flush(&mut self) -> io::Result<()> {
                if self.fail.swap(false, Ordering::SeqCst) {
                    Err(io::Error::new(io::ErrorKind::BrokenPipe, "flush failure"))
                } else {
                    self.buffer.flush()
                }
            }
        }

        let buffer = SharedBuffer::new();
        let fail = Arc::new(AtomicBool::new(false));
        let console = Console::builder()
            .force_terminal(false)
            .width(80)
            .highlight(false)
            .file(Box::new(FailFlush {
                buffer: buffer.clone(),
                fail: Arc::clone(&fail),
            }))
            .build()
            .shared();
        let mut writer = LiveWriter::new(console);
        writer.write_all(b"prefix \x1b[31mcaf\xc3").unwrap();
        fail.store(true, Ordering::SeqCst);
        assert_eq!(
            writer.flush().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(buffer.text(), "");
        writer.write_all(b"\xa9\x1b[0m\n").unwrap();
        writer.finish().unwrap();
        assert_eq!(buffer.text(), "prefix café\n");
    }

    #[test]
    fn test_stdio_pump_finishes_incomplete_utf8_and_ansi_at_eof() {
        let (output, _) = pump_chunks(&[
            (StdioStream::Stdout, b"out \xf0\x9f"),
            (StdioStream::Stderr, b"err \x1b[31"),
        ]);
        assert_eq!(output, "out \u{fffd}\nerr \n");
    }

    fn pump_chunks(chunks: &[(StdioStream, &[u8])]) -> (String, Vec<Segment<'static>>) {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        console.begin_capture();
        let (tx, rx) = std::sync::mpsc::channel();
        for (stream, bytes) in chunks {
            tx.send((*stream, bytes.to_vec())).unwrap();
        }
        drop(tx);
        StdioRedirect::pump_output(console.clone(), &rx).unwrap();
        (buffer.text(), console.end_capture())
    }

    fn failing_pump_console(buffer: SharedBuffer) -> Arc<Console> {
        struct FailedMessages(SharedBuffer);

        impl Write for FailedMessages {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if bytes.starts_with(b"bad out") {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "stdout delivery"));
                }
                if bytes.starts_with(b"bad err") {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "stderr delivery",
                    ));
                }
                self.0.write(bytes)
            }

            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }

        Console::builder()
            .force_terminal(false)
            .width(80)
            .file(Box::new(FailedMessages(buffer)))
            .build()
            .shared()
    }

    #[test]
    fn test_stdio_pump_reports_first_error_after_draining_lines_and_tails() {
        let buffer = SharedBuffer::new();
        let console = failing_pump_console(buffer.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        let chunks: &[(StdioStream, &[u8])] = &[
            (StdioStream::Stdout, b"bad out\nout "),
            (StdioStream::Stderr, b"bad err\nerr "),
            (StdioStream::Stdout, b"later\nlast out"),
            (StdioStream::Stderr, b"later\nlast err"),
        ];
        for &(stream, bytes) in chunks {
            tx.send((stream, bytes.to_vec())).unwrap();
        }
        drop(tx);

        let error = StdioRedirect::pump_output(console, &rx).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(error.to_string(), "stdout delivery");
        assert_eq!(buffer.text(), "out later\nerr later\nlast out\nlast err\n");
    }

    #[test]
    fn test_stdio_pump_flushes_stderr_tail_after_stdout_tail_error() {
        let buffer = SharedBuffer::new();
        let console = failing_pump_console(buffer.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send((StdioStream::Stdout, b"bad out".to_vec())).unwrap();
        tx.send((StdioStream::Stderr, b"retained stderr".to_vec()))
            .unwrap();
        drop(tx);

        let error = StdioRedirect::pump_output(console, &rx).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(buffer.text(), "retained stderr\n");
    }

    #[test]
    fn test_stdio_pump_does_not_flush_empty_streams() {
        struct NoOutput;

        impl Write for NoOutput {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                panic!("empty streams must not write after restoration");
            }

            fn flush(&mut self) -> io::Result<()> {
                panic!("empty streams must not flush after restoration");
            }
        }

        let console = Console::builder().file(Box::new(NoOutput)).build().shared();
        let (tx, rx) = std::sync::mpsc::channel();
        drop(tx);
        StdioRedirect::pump_output(console, &rx).unwrap();
    }

    #[test]
    fn test_stdio_pump_preserves_fragmented_lines_and_crlf() {
        let (output, _) = pump_chunks(&[
            (StdioStream::Stdout, b"fir"),
            (StdioStream::Stdout, b"st\nsecond\r"),
            (StdioStream::Stdout, b"\nthird\n"),
            (StdioStream::Stderr, b"fourth\n"),
        ]);
        assert_eq!(output, "first\nsecond\nthird\nfourth\n");
    }

    #[test]
    fn test_stdio_pump_keeps_interleaved_utf8_streams_separate() {
        let (output, _) = pump_chunks(&[
            (StdioStream::Stdout, b"\xe2"),
            (StdioStream::Stderr, b"error\n"),
            (StdioStream::Stdout, b"\x82"),
            (StdioStream::Stderr, b"another\n"),
            (StdioStream::Stdout, b"\xac\n"),
        ]);
        assert_eq!(output, "error\nanother\n\u{20ac}\n");
    }

    #[test]
    fn test_stdio_pump_drains_through_reader_completion() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send((StdioStream::Stdout, b"queued one\npartial".to_vec()))
            .unwrap();
        tx.send((StdioStream::Stderr, b"queued error\n".to_vec()))
            .unwrap();
        tx.send((StdioStream::Stdout, b" tail\nlast".to_vec()))
            .unwrap();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            StdioRedirect::pump_output(console, &rx).unwrap();
            done_tx.send(()).unwrap();
        });

        // A reader can finish draining its pipe after the pump empties its
        // current queue. It must deliver that final chunk before dropping the
        // sender; only disconnection permits the pump to flush partial tails.
        let premature = done_rx.recv_timeout(Duration::from_millis(50));
        let late_send = tx.send((StdioStream::Stdout, b" late tail".to_vec()));
        drop(tx);
        assert!(matches!(
            premature,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        late_send.expect("pump must still accept the reader's final chunk");
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("pump must finish when all readers have completed");
        worker.join().unwrap();
        assert_eq!(
            buffer.text(),
            "queued one\nqueued error\npartial tail\nlast late tail\n"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_capture_restores_both_handles_while_console_still_uses_bypass() {
        use std::os::windows::io::AsRawHandle;
        use std::process::{Command, Stdio};

        const TEST: &str =
            "live::tests::windows_capture_restores_both_handles_while_console_still_uses_bypass";
        const WRITER: &str = "RICH_RUST_TEST_WINDOWS_INHERITED_WRITER";
        const READY: &str = "windows inherited stderr";
        if std::env::var_os(WRITER).is_some() {
            let mut out = os_pipe::dup_stdout().unwrap();
            let mut err = os_pipe::dup_stderr().unwrap();
            out.write_all(b"windows inherited stdout\n").unwrap();
            writeln!(err, "{READY}").unwrap();
            // Losing the controller closes stdin, including if its watchdog
            // terminates it. Never leave a descendant waiting for a signal.
            let mut release = [0];
            if io::stdin().read_exact(&mut release).is_err() || release != [1] {
                std::process::exit(2);
            }
            let out_closed = out.write_all(b"unexpected late child stdout").is_err();
            let err_closed = err.write_all(b"unexpected late child stderr").is_err();
            // libtest would otherwise write its own trailer to a closed pipe.
            std::process::exit(if out_closed && err_closed { 0 } else { 3 });
        }

        struct WaitForWriter(std::sync::mpsc::Sender<()>);
        impl RenderHook for WaitForWriter {
            fn process(&self, _: &Console, segments: &[Segment<'static>]) -> Vec<Segment<'static>> {
                if segments.iter().any(|segment| segment.text.contains(READY)) {
                    let _ = self.0.send(());
                }
                segments.to_vec()
            }
        }

        const CHILD: &str = "RICH_RUST_TEST_WINDOWS_RESTORE_DESTINATION";
        if let Ok(destination) = std::env::var(CHILD) {
            // A blocking EOF wait must fail the isolated child even while the
            // parent is draining its stdout and stderr.
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let watchdog = thread::spawn(move || {
                if matches!(
                    wait.recv_timeout(Duration::from_secs(15)),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout)
                ) {
                    std::process::exit(124);
                }
            });
            let stdout = io::stdout().as_raw_handle();
            let stderr = io::stderr().as_raw_handle();
            let console = Console::builder()
                .stderr(destination == "stderr")
                .force_terminal(false)
                .width(160)
                .build()
                .shared();
            let live = Live::new(Arc::clone(&console));
            // Exercise the real capture installation with subprocess pipes as
            // the original destinations. This avoids requiring an attached
            // console on the Windows test runner.
            {
                let _transition = console.live_transition();
                live.inner
                    .maybe_start_stdio_redirect(Some(Arc::new(StdioRedirectLease::new(true, true))))
                    .unwrap();
            }
            let mut out = os_pipe::dup_stdout().unwrap();
            let mut err = os_pipe::dup_stderr().unwrap();
            out.write_all(b"windows captured stdout").unwrap();
            err.write_all(b"windows captured stderr").unwrap();

            let (seen, ready) = std::sync::mpsc::channel();
            console.push_render_hook(Arc::new(WaitForWriter(seen)));
            let mut writer = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env(WRITER, "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap();
            ready
                .recv_timeout(Duration::from_secs(10))
                .expect("inherited stderr did not reach the capture pump");

            let mut redirect = lock_recover(&live.inner.stdio_redirect).take().unwrap();
            redirect.restore_stdio().unwrap();
            let restored = (io::stdout().as_raw_handle(), io::stderr().as_raw_handle());
            console.print_plain("windows bypass marker");
            redirect.join_threads().unwrap();
            drop(redirect);
            assert_eq!(restored, (stdout, stderr));
            // Keeping duplicate writers open cannot extend shutdown.
            assert!(out.write_all(b"late").is_err());
            assert!(err.write_all(b"late").is_err());
            assert!(
                writer.try_wait().unwrap().is_none(),
                "shutdown must finish with the inherited writer alive"
            );
            writer.stdin.take().unwrap().write_all(&[1]).unwrap();
            assert!(
                writer.wait().unwrap().success(),
                "a late write through an inherited pipe succeeded"
            );
            console.print_plain("windows restored marker");
            drop(done);
            watchdog.join().unwrap();
            return;
        }

        for destination in ["stdout", "stderr"] {
            let output = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env(CHILD, destination)
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{destination}: {stdout} {stderr}");
            let (selected, other) = if destination == "stderr" {
                (&stderr, &stdout)
            } else {
                (&stdout, &stderr)
            };
            for marker in [
                "windows captured stdout",
                "windows captured stderr",
                "windows bypass marker",
                "windows restored marker",
                "windows inherited stdout",
                READY,
            ] {
                assert_eq!(selected.matches(marker).count(), 1, "{selected}");
                assert!(!other.contains(marker), "{other}");
            }
        }
    }

    #[test]
    fn test_stdio_reader_drains_pending_pipe_bytes_without_writer_eof() {
        let (reader, mut writer) = CaptureReader::pipe().unwrap();
        let pending = "pending \u{754c} bytes\n".repeat(16).into_bytes();
        writer.write_all(&pending).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = StdioRedirect::start_reader_thread(
            reader,
            tx,
            Arc::new(AtomicBool::new(true)),
            StdioStream::Stdout,
        )
        .unwrap();

        // Keep the writer open until after the reader has exited. No EOF can
        // rescue either a blocking read or a drain that waits for new writes.
        let mut drained = Vec::new();
        loop {
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok((StdioStream::Stdout, bytes)) => drained.extend(bytes),
                Ok((StdioStream::Stderr, _)) => panic!("reader changed its stream identity"),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(error) => panic!("reader waited for a retained writer: {error}"),
            }
        }
        worker.handle.join().unwrap();
        drop(writer);
        assert_eq!(drained, pending);
    }

    #[test]
    fn test_stdio_reader_cancels_while_writer_stays_quiet_and_open() {
        let (reader, mut writer) = CaptureReader::pipe().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let mut worker =
            StdioRedirect::start_reader_thread(reader, tx, Arc::clone(&stop), StdioStream::Stderr)
                .unwrap();
        writer.write_all(b"reader ready\n").unwrap();
        let (stream, bytes) = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(matches!(stream, StdioStream::Stderr));
        assert_eq!(bytes, b"reader ready\n");

        stop.store(true, Ordering::Release);
        worker.cancel();
        assert!(matches!(
            rx.recv_timeout(Duration::from_secs(2)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
        worker.handle.join().unwrap();
        drop(writer);
    }

    #[cfg(unix)]
    #[test]
    fn test_stdio_reader_cancellation_wakes_a_quiet_pipe_with_duplicate_writer() {
        let (reader, mut writer) = CaptureReader::pipe().unwrap();
        let duplicate = writer.try_clone().unwrap();
        let inherited_cancellation_writer = reader.cancellation.1.try_clone().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let mut worker =
            StdioRedirect::start_reader_thread(reader, tx, Arc::clone(&stop), StdioStream::Stdout)
                .unwrap();
        writer.write_all(b"ready\n").unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap().1,
            b"ready\n"
        );
        assert!(matches!(
            rx.recv_timeout(Duration::from_millis(50)),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        stop.store(true, Ordering::Release);
        worker.cancel();
        let finished = rx.recv_timeout(Duration::from_secs(2));
        // Always release held writers before reporting a regression, so the
        // failure itself cannot strand a blocked reader in the test process.
        drop(writer);
        drop(duplicate);
        drop(inherited_cancellation_writer);
        worker.handle.join().unwrap();
        assert!(matches!(
            finished,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
    }

    #[test]
    fn test_stdio_reader_drains_pending_bytes_with_an_open_writer_on_stop() {
        let (reader, mut writer) = CaptureReader::pipe().unwrap();
        let expected = "\u{20ac} pending \x1b[31mred\x1b[0m\n".repeat(8);
        writer.write_all(expected.as_bytes()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        // All bytes are still in the kernel when shutdown is observed.
        let mut worker = StdioRedirect::start_reader_thread(
            reader,
            tx,
            Arc::new(AtomicBool::new(true)),
            StdioStream::Stderr,
        )
        .unwrap();
        worker.cancel();
        let mut actual = Vec::new();
        let outcome = loop {
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok((stream, chunk)) => {
                    assert!(matches!(stream, StdioStream::Stderr));
                    actual.extend(chunk);
                }
                Err(error) => break error,
            }
        };
        drop(writer);
        worker.handle.join().unwrap();
        assert!(matches!(
            outcome,
            std::sync::mpsc::RecvTimeoutError::Disconnected
        ));
        assert_eq!(actual, expected.as_bytes());
    }

    #[test]
    fn test_stdio_reader_shutdown_does_not_wait_for_continued_writes() {
        let (reader, mut writer) = CaptureReader::pipe().unwrap();
        #[cfg(unix)]
        rustix::io::ioctl_fionbio(&writer, true).unwrap();
        let retained_writer = writer.try_clone().unwrap();
        let stop_writing = Arc::new(AtomicBool::new(false));
        let writing = Arc::clone(&stop_writing);
        let producer = thread::spawn(move || {
            let chunk = [b'x'; 4096];
            while !writing.load(Ordering::Acquire) {
                match writer.write(&chunk) {
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => thread::yield_now(),
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) if error.kind() == io::ErrorKind::BrokenPipe => break,
                    Err(error) => panic!("unexpected pipe write error: {error}"),
                }
            }
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let mut worker =
            StdioRedirect::start_reader_thread(reader, tx, Arc::clone(&stop), StdioStream::Stdout)
                .unwrap();
        let initial = rx.recv_timeout(Duration::from_secs(2));
        stop.store(true, Ordering::Release);
        worker.cancel();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let disconnected = loop {
            let Some(timeout) = deadline.checked_duration_since(std::time::Instant::now()) else {
                break false;
            };
            match rx.recv_timeout(timeout) {
                Ok(_) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break true,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => break false,
            }
        };
        // Stop the producer and release its additional writer even on a
        // regression, so a failed assertion cannot leave it running forever.
        stop_writing.store(true, Ordering::Release);
        producer.join().unwrap();
        drop(retained_writer);
        worker.handle.join().unwrap();
        initial.expect("producer must write before cancellation is requested");
        assert!(disconnected, "continuous writes extended reader shutdown");
    }

    #[test]
    fn test_stdio_pump_keeps_ansi_state_per_stream() {
        let (_, segments) = pump_chunks(&[
            (StdioStream::Stdout, b"\x1b[3"),
            (StdioStream::Stderr, b"plain error\n"),
            (StdioStream::Stdout, b"1mred out\nstill red\n"),
            (StdioStream::Stderr, b"\x1b[34mblue err\n"),
            (StdioStream::Stdout, b"\x1b[0mnormal out\n"),
            (StdioStream::Stderr, b"still blue\x1b[0m\n"),
        ]);
        let color_for = |text: &str| {
            segments
                .iter()
                .find(|segment| segment.text.contains(text))
                .expect("captured output is present")
                .style
                .as_ref()
                .and_then(|style| style.color.clone())
        };
        assert_eq!(color_for("plain error"), None);
        assert_eq!(
            color_for("red out"),
            Some(crate::color::Color::from_ansi(1))
        );
        assert_eq!(
            color_for("still red"),
            Some(crate::color::Color::from_ansi(1))
        );
        assert_eq!(
            color_for("blue err"),
            Some(crate::color::Color::from_ansi(4))
        );
        assert_eq!(color_for("normal out"), None);
        assert_eq!(
            color_for("still blue"),
            Some(crate::color::Color::from_ansi(4))
        );
    }

    #[test]
    fn test_stdio_pump_emits_invalid_utf8_without_blocking_later_lines() {
        let (output, _) = pump_chunks(&[
            (StdioStream::Stdout, b"a\xff\n"),
            (StdioStream::Stderr, b"\xfeoops\n"),
            (StdioStream::Stdout, b"valid\n"),
        ]);
        assert_eq!(output, "a\u{fffd}\n\u{fffd}oops\nvalid\n");
    }

    #[test]
    fn test_stdio_pump_flushes_each_unterminated_tail_once() {
        let (output, _) = pump_chunks(&[
            (StdioStream::Stdout, b"out \xf0\x9f"),
            (StdioStream::Stderr, b"err "),
            (StdioStream::Stdout, b"\x98\x80"),
            (StdioStream::Stderr, b"tail"),
        ]);
        assert_eq!(output, "out \u{1f600}\nerr tail\n");
    }

    // =========================================================================
    // LiveRender Tests
    // =========================================================================

    #[test]
    fn test_live_render_default() {
        let render = LiveRender::default();
        assert!(render.shape.is_none());
    }

    #[test]
    fn test_live_render_position_cursor_no_shape() {
        let render = LiveRender::default();
        let controls = render.position_cursor_controls();
        assert_eq!(controls.len(), 0);
    }

    #[test]
    fn test_live_render_position_cursor_zero_height() {
        let render = LiveRender {
            shape: Some((10, 0)),
        };
        let controls = render.position_cursor_controls();
        assert_eq!(controls.len(), 0);
    }

    #[test]
    fn test_live_render_position_cursor_single_line() {
        let render = LiveRender {
            shape: Some((10, 1)),
        };
        let controls = render.position_cursor_controls();
        // Should have CarriageReturn and EraseInLine
        assert_ne!(controls.len(), 0);
        assert_eq!(controls.len(), 2);
    }

    #[test]
    fn test_live_render_position_cursor_multiple_lines() {
        let render = LiveRender {
            shape: Some((10, 3)),
        };
        let controls = render.position_cursor_controls();
        // CR + EraseLine + (CursorUp + EraseLine) * 2
        // Total: 2 + 2*2 = 6
        assert_eq!(controls.len(), 6);
    }

    #[test]
    fn test_live_render_restore_cursor_no_shape() {
        let render = LiveRender::default();
        let controls = render.restore_cursor_controls();
        assert_eq!(controls.len(), 0);
    }

    #[test]
    fn test_live_render_restore_cursor_zero_height() {
        let render = LiveRender {
            shape: Some((10, 0)),
        };
        let controls = render.restore_cursor_controls();
        assert_eq!(controls.len(), 0);
    }

    #[test]
    fn test_live_render_restore_cursor_with_height() {
        let render = LiveRender {
            shape: Some((10, 2)),
        };
        let controls = render.restore_cursor_controls();
        // CR + (CursorUp + EraseLine) * height
        // Total: 1 + 2*2 = 5
        assert_eq!(controls.len(), 5);
    }

    // =========================================================================
    // Thread Safety Tests
    // =========================================================================

    #[test]
    fn test_failed_old_start_keeps_nested_restart_auto_refreshing() {
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let worker = thread::spawn(move || {
            struct FailNextWrite {
                buffer: SharedBuffer,
                fail: Arc<AtomicBool>,
            }
            impl Write for FailNextWrite {
                fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                    if self.fail.swap(false, Ordering::SeqCst) {
                        return Err(io::Error::other("initial frame failed"));
                    }
                    self.buffer.write(bytes)
                }

                fn flush(&mut self) -> io::Result<()> {
                    self.buffer.flush()
                }
            }

            let fail = Arc::new(AtomicBool::new(false));
            let console = Console::builder()
                .force_terminal(true)
                .file(Box::new(FailNextWrite {
                    buffer: SharedBuffer::new(),
                    fail: Arc::clone(&fail),
                }))
                .build()
                .shared();
            let options = LiveOptions {
                auto_refresh: false,
                refresh_per_second: 1.0 / 60.0,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            };
            let child = Live::with_options(console.clone(), options.clone())
                .renderable(Text::new("surviving child"));
            let callback_child = child.clone();
            let handle = Arc::new(Mutex::new(None::<Live>));
            let callback_handle = Arc::clone(&handle);
            let live = Live::with_options(
                console,
                LiveOptions {
                    auto_refresh: true,
                    ..options
                },
            )
            .get_renderable(move || {
                let restart = lock_recover(&callback_handle).take();
                if let Some(live) = restart {
                    callback_child.start(false).unwrap();
                    live.stop().unwrap();
                    live.start(false).unwrap();
                    fail.store(true, Ordering::SeqCst);
                }
                Box::new(Text::new("restarted root"))
            });
            *lock_recover(&handle) = Some(live.clone());
            assert_eq!(
                live.start(true).unwrap_err().to_string(),
                "initial frame failed"
            );
            assert!(live.inner.started.load(Ordering::SeqCst));
            assert!(lock_recover(&live.inner.refresh_thread).is_some());
            live.stop().unwrap();
            child.stop().unwrap();
            assert!(lock_recover(&live.inner.refresh_thread).is_none());
            done_tx.send(()).unwrap();
        });
        done_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("nested restart did not reconcile its refresh worker");
        worker.join().unwrap();
    }

    #[test]
    fn test_start_finishing_during_final_stop_does_not_spawn_orphan_worker() {
        let console = make_test_console(SharedBuffer::new());
        let (initial_tx, initial_rx) = std::sync::mpsc::channel();
        let (release_initial_tx, release_initial_rx) = std::sync::mpsc::channel();
        let (final_tx, final_rx) = std::sync::mpsc::channel();
        let (release_final_tx, release_final_rx) = std::sync::mpsc::channel();
        let release_initial = Mutex::new(Some(release_initial_rx));
        let release_final = Mutex::new(Some(release_final_rx));
        let calls = AtomicUsize::new(0);
        let live = Live::with_options(
            console.clone(),
            LiveOptions {
                refresh_per_second: 1.0 / 60.0,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            },
        )
        .get_renderable(move || {
            match calls.fetch_add(1, Ordering::SeqCst) {
                0 => {
                    initial_tx.send(()).unwrap();
                    lock_recover(&release_initial)
                        .take()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(3))
                        .unwrap();
                }
                1 => {
                    final_tx.send(()).unwrap();
                    lock_recover(&release_final)
                        .take()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(3))
                        .unwrap();
                }
                _ => {}
            }
            Box::new(Text::new("frame"))
        });
        let starting = live.clone();
        let (start_tx, start_rx) = std::sync::mpsc::channel();
        let starter = thread::spawn(move || start_tx.send(starting.start(true)).unwrap());
        initial_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let stopping = live.clone();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel();
        let stopper = thread::spawn(move || stop_tx.send(stopping.stop()).unwrap());
        final_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        release_initial_tx.send(()).unwrap();
        start_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        starter.join().unwrap();
        assert!(lock_recover(&live.inner.refresh_thread).is_none());
        release_final_tx.send(()).unwrap();
        stop_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        stopper.join().unwrap();
        assert!(console.live_driver().is_none());
        assert!(lock_recover(&live.inner.refresh_thread).is_none());
    }

    #[test]
    fn test_stdio_redirect_can_stop_from_its_own_pump() {
        let (handle_tx, handle_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let pump = thread::spawn(move || {
            let mut redirect = StdioRedirect {
                stop: Arc::new(AtomicBool::new(false)),
                stdout_override: None,
                stderr_override: None,
                stdout_reader: Some(ReaderThread {
                    handle: thread::spawn(|| {}),
                    #[cfg(unix)]
                    cancellation: None,
                }),
                stderr_reader: Some(ReaderThread {
                    handle: thread::spawn(|| {}),
                    #[cfg(unix)]
                    cancellation: None,
                }),
                pump: Some(handle_rx.recv().unwrap()),
                _lease: None,
            };

            redirect.restore_stdio().unwrap();
            redirect.join_threads().unwrap();

            assert!(redirect.stop.load(Ordering::Relaxed));
            assert!(redirect.stdout_reader.is_none());
            assert!(redirect.stderr_reader.is_none());
            assert!(redirect.pump.is_none());
            done_tx.send(()).unwrap();
            Ok(())
        });
        handle_tx.send(pump).unwrap();
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("stdio redirect cleanup must not join its own pump");
    }

    #[test]
    fn test_stdio_stop_reports_pump_error_after_restoring_writer_and_terminal() {
        let original_output = SharedBuffer::new();
        let retiring_output = SharedBuffer::new();
        let console = make_test_console(original_output.clone());
        let live = Live::with_options(
            console.clone(),
            LiveOptions {
                screen: true,
                auto_refresh: false,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            },
        );
        live.start(false).unwrap();
        original_output.clear();
        let lease = Arc::new(StdioRedirectLease::new(false, false));
        lease.install_writer(&console, Box::new(retiring_output.clone()));
        let stop = Arc::new(AtomicBool::new(false));
        let pump_stop = Arc::clone(&stop);
        let pump_console = Arc::clone(&console);
        let pump = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while !pump_stop.load(Ordering::Acquire) {
                assert!(std::time::Instant::now() < deadline, "teardown never began");
                thread::sleep(Duration::from_millis(1));
            }
            // Wait until restoration releases the transition. Joining this
            // worker while holding it would deadlock, even on an error path.
            drop(pump_console.live_transition());
            assert!(pump_console.live_driver().is_none());
            pump_console.write_rendered_segments(vec![Segment::plain("queued after stop\n")])?;
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "captured delivery",
            ))
        });
        *lock_recover(&live.inner.stdio_redirect) = Some(StdioRedirect {
            stop,
            stdout_override: None,
            stderr_override: None,
            stdout_reader: None,
            stderr_reader: None,
            pump: Some(pump),
            _lease: Some(lease),
        });

        let stopping = live.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let stopper = thread::spawn(move || {
            done_tx.send(stopping.stop()).unwrap();
        });
        let error = done_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("cleanup must finish before returning the pump error")
            .unwrap_err();
        stopper.join().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(error.to_string(), "captured delivery");
        assert!(retiring_output.text().contains("\x1b[?25h"));
        assert!(retiring_output.text().contains("\x1b[?1049l"));
        assert!(retiring_output.text().ends_with("queued after stop\n"));
        console.print_plain("restored after drain");
        assert_eq!(original_output.text(), "restored after drain\n");
        assert!(console.live_driver().is_none());
        assert!(lock_recover(&live.inner.stdio_redirect).is_none());
        assert!(!live.inner.started.load(Ordering::SeqCst));

        live.start(false).unwrap();
        live.stop().unwrap();
    }

    #[test]
    fn test_stdio_teardown_releases_locks_before_joining_reentrant_pump() {
        let console = make_test_console(SharedBuffer::new());
        let live = Live::with_options(
            console,
            LiveOptions {
                auto_refresh: false,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            },
        );
        live.start(false).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let pump_stop = Arc::clone(&stop);
        let restarting = live.clone();
        let pump = thread::spawn(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            while !pump_stop.load(Ordering::Acquire) {
                assert!(std::time::Instant::now() < deadline, "teardown never began");
                thread::sleep(Duration::from_millis(1));
            }
            // Model a pump callback inspecting/reinitializing its own slot.
            // No actual process stdio is changed by this synthetic redirect.
            assert!(lock_recover(&restarting.inner.stdio_redirect).is_none());
            restarting.start(false).unwrap();
            Ok(())
        });
        *lock_recover(&live.inner.stdio_redirect) = Some(StdioRedirect {
            stop,
            stdout_override: None,
            stderr_override: None,
            stdout_reader: None,
            stderr_reader: None,
            pump: Some(pump),
            _lease: None,
        });

        let stopping = live.clone();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let stopper = thread::spawn(move || {
            done_tx.send(stopping.stop()).unwrap();
        });
        done_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("teardown joined its pump while retaining a lifecycle lock")
            .unwrap();
        stopper.join().unwrap();
        assert!(live.inner.started.load(Ordering::SeqCst));
        assert!(lock_recover(&live.inner.stdio_redirect).is_none());
        live.stop().unwrap();
    }

    #[test]
    fn test_stdio_teardown_restores_writer_before_new_root_can_start() {
        struct RestoreBarrierWriter {
            buffer: SharedBuffer,
            restoring: std::sync::mpsc::Sender<()>,
            resume: std::sync::mpsc::Receiver<()>,
        }

        impl Write for RestoreBarrierWriter {
            fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
                self.buffer.write(buffer)
            }

            fn flush(&mut self) -> io::Result<()> {
                self.buffer.flush()
            }
        }

        impl Drop for RestoreBarrierWriter {
            fn drop(&mut self) {
                let _ = self.restoring.send(());
                // Dropping the sender also releases cleanup if the test fails.
                let _ = self.resume.recv();
            }
        }

        let original = SharedBuffer::new();
        let redirected = SharedBuffer::new();
        let replacement = SharedBuffer::new();
        let console = make_test_console(original.clone());
        let options = LiveOptions {
            auto_refresh: false,
            redirect_stdout: false,
            redirect_stderr: false,
            ..LiveOptions::default()
        };
        let root = Live::with_options(console.clone(), options.clone());
        root.start(false).unwrap();
        let (restoring_tx, restoring_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let lease = Arc::new(StdioRedirectLease::new(false, false));
        lease.install_writer(
            &console,
            Box::new(RestoreBarrierWriter {
                buffer: redirected,
                restoring: restoring_tx,
                resume: resume_rx,
            }),
        );
        *lock_recover(&root.inner.stdio_redirect) = Some(StdioRedirect {
            stop: Arc::new(AtomicBool::new(false)),
            stdout_override: None,
            stderr_override: None,
            stdout_reader: None,
            stderr_reader: None,
            pump: None,
            _lease: Some(lease),
        });

        // Pause cleanup while it drops the replaced writer, after retiring
        // its driver and without holding Console's file mutex. New startup
        // must wait for the entire restoration to finish.
        let stopping = root.clone();
        let (stop_tx, stop_rx) = std::sync::mpsc::channel();
        let stopper = thread::spawn(move || {
            stop_tx.send(stopping.stop()).unwrap();
        });
        restoring_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("Console writer restoration did not begin");
        assert!(console.live_driver().is_none(), "driver was not retired");

        let child = Live::with_options(console.clone(), options);
        let starting = child.clone();
        let new_writer = replacement.clone();
        let (attempt_tx, attempt_rx) = std::sync::mpsc::channel();
        let (start_tx, start_rx) = std::sync::mpsc::channel();
        let starter = thread::spawn(move || {
            attempt_tx.send(()).unwrap();
            starting.start(false).unwrap();
            let lease = Arc::new(StdioRedirectLease::new(false, false));
            lease.install_writer(&starting.inner.console, Box::new(new_writer));
            *lock_recover(&starting.inner.stdio_redirect) = Some(StdioRedirect {
                stop: Arc::new(AtomicBool::new(false)),
                stdout_override: None,
                stderr_override: None,
                stdout_reader: None,
                stderr_reader: None,
                pump: None,
                _lease: Some(lease),
            });
            start_tx.send(()).unwrap();
        });
        attempt_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let early_start = start_rx.recv_timeout(Duration::from_millis(50));
        resume_tx.send(()).unwrap();
        stop_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .unwrap();
        stopper.join().unwrap();
        assert!(matches!(
            early_start,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ));
        start_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        starter.join().unwrap();

        console.print_plain("new session output");
        assert!(replacement.text().contains("new session output"));
        assert!(!original.text().contains("new session output"));
        child.stop().unwrap();
        console.print_plain("restored original");
        assert!(original.text().contains("restored original"));
    }

    #[test]
    fn test_live_is_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Live>();
    }

    #[test]
    fn test_live_clone() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let live = Live::new(console);
        let _cloned = live.clone();
        // Should not panic, clones share inner state
    }

    #[test]
    fn test_last_user_handle_stops_despite_internal_arc_owners() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        let options = LiveOptions {
            auto_refresh: true,
            redirect_stdout: false,
            redirect_stderr: false,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console.clone(), options);
        let inner = Arc::clone(&live.inner);
        live.start(false).unwrap();
        let worker = live.clone();
        drop(worker);
        assert!(inner.started.load(Ordering::SeqCst));
        assert!(lock_recover(&inner.refresh_thread).is_some());

        drop(live);
        assert_eq!(inner.user_handles.load(Ordering::SeqCst), 0);
        assert!(!inner.started.load(Ordering::SeqCst));
        assert!(lock_recover(&inner.refresh_thread).is_none());
        assert!(console.live_driver().is_none());
        assert_eq!(console.live_stack_snapshot().len(), 0);
        assert_eq!(buffer.text().matches("\x1b[?25h").count(), 1);
    }

    #[test]
    fn test_root_worker_remains_until_last_nested_display_stops() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let options = LiveOptions {
            auto_refresh: true,
            redirect_stdout: false,
            redirect_stderr: false,
            ..LiveOptions::default()
        };
        let root = Live::with_options(console.clone(), options.clone());
        let child = Live::with_options(console.clone(), options);
        let driver = Arc::clone(&root.inner);
        root.start(false).unwrap();
        child.start(false).unwrap();
        drop(root);

        assert_eq!(driver.user_handles.load(Ordering::SeqCst), 0);
        assert!(Arc::ptr_eq(&console.live_driver().unwrap(), &driver));
        assert!(lock_recover(&driver.refresh_thread).is_some());
        child.refresh().unwrap();
        child.stop().unwrap();
        assert!(lock_recover(&driver.refresh_thread).is_none());
        assert!(console.live_driver().is_none());
    }

    #[test]
    fn test_refresh_restart_uses_an_independent_stop_token() {
        let console = make_test_console(SharedBuffer::new());
        let options = LiveOptions {
            auto_refresh: true,
            redirect_stdout: false,
            redirect_stderr: false,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options);
        live.start(false).unwrap();
        let old_stop = Arc::clone(
            &lock_recover(&live.inner.refresh_thread)
                .as_ref()
                .unwrap()
                .stop,
        );
        live.stop().unwrap();
        live.start(false).unwrap();
        let new_stop = Arc::clone(
            &lock_recover(&live.inner.refresh_thread)
                .as_ref()
                .unwrap()
                .stop,
        );
        assert!(!Arc::ptr_eq(&old_stop, &new_stop));
        assert!(old_stop.load(Ordering::Relaxed));
        assert!(!new_stop.load(Ordering::Relaxed));
        live.stop().unwrap();
    }

    #[test]
    fn test_live_final_replacement_panic_preserves_refresh_worker() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        let options = LiveOptions {
            auto_refresh: true,
            refresh_per_second: 1.0 / 60.0,
            redirect_stdout: false,
            redirect_stderr: false,
            ..LiveOptions::default()
        };
        let panic_once = AtomicBool::new(true);
        let child =
            Live::with_options(console.clone(), options.clone()).get_renderable(move || {
                assert!(
                    !panic_once.swap(false, Ordering::SeqCst),
                    "replacement renderer failed"
                );
                Box::new(Text::new("surviving replacement"))
            });
        let replacement = child.clone();
        let root = Live::with_options(console, options).get_renderable(move || {
            replacement.start(true).unwrap();
            Box::new(Text::new("retired root"))
        });
        root.start(false).unwrap();
        let payload = panic::catch_unwind(AssertUnwindSafe(|| root.stop()));
        assert!(payload.is_err());
        assert!(!root.is_started());
        assert!(child.is_started());
        assert!(lock_recover(&root.inner.refresh_thread).is_some());
        assert!(!buffer.text().contains("\x1b[?25h"));

        child.refresh().unwrap();
        assert!(buffer.text().contains("surviving replacement"));
        child.stop().unwrap();
        assert!(lock_recover(&root.inner.refresh_thread).is_none());
        assert_eq!(buffer.text().matches("\x1b[?25h").count(), 1);
    }

    #[test]
    fn test_unwritten_live_frames_preserve_previous_terminal_geometry() {
        struct RejectNextWrite {
            buffer: SharedBuffer,
            reject: Arc<AtomicBool>,
            zero: bool,
        }
        impl Write for RejectNextWrite {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                if self.reject.swap(false, Ordering::SeqCst) {
                    return if self.zero {
                        Ok(0)
                    } else {
                        Err(io::Error::other("frame rejected"))
                    };
                }
                self.buffer.write(bytes)
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        for zero in [false, true] {
            for operation in ["start", "stop", "refresh"] {
                let buffer = SharedBuffer::new();
                let reject = Arc::new(AtomicBool::new(false));
                let console = Console::builder()
                    .force_terminal(true)
                    .highlight(false)
                    .width(60)
                    .file(Box::new(RejectNextWrite {
                        buffer: buffer.clone(),
                        reject: Arc::clone(&reject),
                        zero,
                    }))
                    .build()
                    .shared();
                let options = LiveOptions {
                    auto_refresh: false,
                    redirect_stdout: false,
                    redirect_stderr: false,
                    ..LiveOptions::default()
                };
                console.print_plain("preceding log");
                let root = Live::with_options(console.clone(), options.clone())
                    .renderable(Text::new("surviving root"));
                let child = Live::with_options(console, options)
                    .renderable(Text::new("child first\nchild second"));
                root.start(true).unwrap();
                if operation == "stop" {
                    child.start(true).unwrap();
                } else if operation == "refresh" {
                    root.update(Text::new("new first\nnew second\nnew third"), false);
                }
                let before = buffer.text();
                reject.store(true, Ordering::SeqCst);
                let error = match operation {
                    "start" => child.start(true),
                    "stop" => child.stop(),
                    _ => root.refresh(),
                }
                .unwrap_err();
                assert_eq!(
                    error.kind(),
                    if zero {
                        io::ErrorKind::WriteZero
                    } else {
                        io::ErrorKind::Other
                    }
                );
                assert_eq!(buffer.text(), before, "the writer accepted no frame bytes");
                assert!(!child.is_started());
                assert!(root.is_started());

                root.update(Text::new("surviving root"), false);
                root.refresh().unwrap();
                let mut terminal = super::fake_terminal::FakeTerminal::new(60, 8);
                terminal.write_str(&buffer.text());
                for (row, expected) in ["preceding log", "surviving root", "", ""]
                    .into_iter()
                    .enumerate()
                {
                    assert_eq!(
                        terminal.row_text(row).trim_end(),
                        expected,
                        "{operation}, zero={zero}"
                    );
                }
                root.stop().unwrap();
            }
        }
    }

    #[test]
    fn test_live_flush_failure_keeps_the_delivered_frame_geometry() {
        struct FailNextFlush {
            buffer: SharedBuffer,
            fail: Arc<AtomicBool>,
        }
        impl Write for FailNextFlush {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.buffer.write(bytes)
            }

            fn flush(&mut self) -> io::Result<()> {
                if self.fail.swap(false, Ordering::SeqCst) {
                    Err(io::Error::other("frame flush failed"))
                } else {
                    Ok(())
                }
            }
        }

        let buffer = SharedBuffer::new();
        let fail = Arc::new(AtomicBool::new(false));
        let console = Console::builder()
            .force_terminal(true)
            .highlight(false)
            .width(60)
            .file(Box::new(FailNextFlush {
                buffer: buffer.clone(),
                fail: Arc::clone(&fail),
            }))
            .build()
            .shared();
        console.print_plain("preceding log");
        let root = Live::with_options(
            console,
            LiveOptions {
                auto_refresh: false,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            },
        )
        .renderable(Text::new("old row"));
        root.start(true).unwrap();
        root.update(Text::new("first\nsecond\nthird"), false);
        fail.store(true, Ordering::SeqCst);
        assert_eq!(
            root.refresh().unwrap_err().to_string(),
            "frame flush failed"
        );
        root.update(Text::new("final row"), false);
        root.refresh().unwrap();

        let mut terminal = super::fake_terminal::FakeTerminal::new(60, 8);
        terminal.write_str(&buffer.text());
        assert_eq!(terminal.row_text(0).trim_end(), "preceding log");
        assert_eq!(terminal.row_text(1).trim_end(), "final row");
        assert_eq!(terminal.row_text(2).trim_end(), "");
        assert_eq!(terminal.row_text(3).trim_end(), "");
        root.stop().unwrap();
    }

    #[test]
    fn test_live_hook_panic_preserves_the_unwritten_frame_geometry() {
        struct PanicHook;
        impl RenderHook for PanicHook {
            fn process(&self, _: &Console, _: &[Segment<'static>]) -> Vec<Segment<'static>> {
                panic::panic_any(93_u64);
            }
        }

        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        console.print_plain("preceding log");
        let live = Live::with_options(
            console.clone(),
            LiveOptions {
                auto_refresh: false,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            },
        )
        .renderable(Text::new("old row"));
        live.start(true).unwrap();
        live.update(Text::new("first\nsecond\nthird"), false);
        let before = buffer.text();
        let hook: Arc<dyn RenderHook> = Arc::new(PanicHook);
        console.push_render_hook(Arc::clone(&hook));
        let payload = panic::catch_unwind(AssertUnwindSafe(|| live.refresh()))
            .expect_err("the hook panic must propagate");
        assert_eq!(payload.downcast_ref::<u64>(), Some(&93));
        assert_eq!(buffer.text(), before);
        console.remove_render_hook(&hook);
        live.refresh().unwrap();

        let mut terminal = super::fake_terminal::FakeTerminal::new(80, 8);
        terminal.write_str(&buffer.text());
        for (row, expected) in ["preceding log", "first", "second", "third"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(terminal.row_text(row).trim_end(), expected);
        }
        live.stop().unwrap();
    }

    #[test]
    fn test_live_stop_preserves_other_render_hooks() {
        struct SuffixHook;

        impl RenderHook for SuffixHook {
            fn process(
                &self,
                _console: &Console,
                segments: &[Segment<'static>],
            ) -> Vec<Segment<'static>> {
                let mut output = segments.to_vec();
                output.push(Segment::plain("<other hook>"));
                output
            }
        }

        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        let options = LiveOptions {
            auto_refresh: false,
            redirect_stdout: false,
            redirect_stderr: false,
            ..LiveOptions::default()
        };
        let live =
            Live::with_options(console.clone(), options).renderable(Text::new("live content"));
        live.start(false).unwrap();
        console.push_render_hook(Arc::new(SuffixHook));
        live.stop().unwrap();
        buffer.clear();
        console.print_plain("ordinary");
        assert_eq!(buffer.text(), "ordinary\n<other hook>");
    }

    #[test]
    #[serial_test::serial]
    fn test_live_final_hook_unwind_preserves_terminal_rows() {
        struct PanicHook;
        impl RenderHook for PanicHook {
            fn process(&self, _: &Console, _: &[Segment<'static>]) -> Vec<Segment<'static>> {
                panic::panic_any(89_u64);
            }
        }

        for transient in [false, true] {
            let buffer = SharedBuffer::new();
            let console = make_test_console(buffer.clone());
            console.print_plain("preceding log");
            let live = Live::with_options(
                console.clone(),
                LiveOptions {
                    transient,
                    auto_refresh: false,
                    redirect_stdout: false,
                    redirect_stderr: false,
                    ..LiveOptions::default()
                },
            )
            .renderable(Text::new("first row\nsecond row"));
            live.start(true).unwrap();
            live.update(
                Text::new("unwritten one\nunwritten two\nunwritten three"),
                false,
            );
            let hook: Arc<dyn RenderHook> = Arc::new(PanicHook);
            console.push_render_hook(Arc::clone(&hook));
            let payload = panic::catch_unwind(AssertUnwindSafe(|| live.stop()))
                .expect_err("the output hook's original panic must propagate");
            assert_eq!(payload.downcast_ref::<u64>(), Some(&89));
            console.remove_render_hook(&hook);
            console.print_plain("subsequent log");

            let output = buffer.text();
            assert_eq!(output.matches("\x1b[?25h").count(), 1);
            let mut terminal = super::fake_terminal::FakeTerminal::new(80, 8);
            terminal.write_str(&output);
            assert_eq!(terminal.row_text(0).trim_end(), "preceding log");
            if transient {
                assert_eq!(terminal.row_text(1).trim_end(), "subsequent log");
                assert_eq!(terminal.row_text(2).trim_end(), "");
            } else {
                assert_eq!(terminal.row_text(1).trim_end(), "first row");
                assert_eq!(terminal.row_text(2).trim_end(), "second row");
                assert_eq!(terminal.row_text(3).trim_end(), "subsequent log");
            }
            assert!(!terminal.screen_text().contains("unwritten"));
        }
    }

    #[test]
    fn test_live_concurrent_updates() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let options = LiveOptions {
            auto_refresh: false,
            screen: false,
            transient: false,
            ..LiveOptions::default()
        };
        let live = Arc::new(Live::with_options(console, options));
        live.start(false).expect("start");

        let handles: Vec<_> = (0..4)
            .map(|i| {
                let live = Arc::clone(&live);
                thread::spawn(move || {
                    for j in 0..10 {
                        live.update(Text::new(format!("Thread {i} update {j}")), false);
                    }
                })
            })
            .collect();

        for handle in handles {
            handle.join().expect("thread should not panic");
        }

        live.stop().expect("stop");
    }

    // =========================================================================
    // Auto-refresh Tests
    // =========================================================================

    #[test]
    fn test_live_auto_refresh_disabled() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        let options = LiveOptions {
            auto_refresh: false,
            refresh_per_second: 100.0, // High rate to detect if running
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options).renderable(Text::new("Static"));
        live.start(true).expect("start");

        // Sleep a bit
        thread::sleep(Duration::from_millis(50));

        let _text_before = buffer.text();
        thread::sleep(Duration::from_millis(50));
        // With auto_refresh disabled, no background thread should be running
        // (Content should be the same unless manually refreshed)

        live.stop().expect("stop");
    }

    #[test]
    fn test_live_auto_refresh_enabled() {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .markup(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let counter = Arc::new(Mutex::new(0));
        let counter_clone = Arc::clone(&counter);

        let options = LiveOptions {
            auto_refresh: true,
            refresh_per_second: 20.0, // 50ms intervals
            screen: false,
            transient: false,
            ..LiveOptions::default()
        };

        let live = Live::with_options(console, options).get_renderable(move || {
            let mut c = counter_clone.lock().unwrap();
            *c += 1;
            Box::new(Text::new(format!("Refresh count: {}", *c)))
        });

        live.start(true).expect("start");
        thread::sleep(Duration::from_millis(200)); // Should trigger several refreshes
        live.stop().expect("stop");

        // Counter should have been incremented multiple times
        let final_count = *counter.lock().unwrap();
        assert!(
            final_count >= 2,
            "expected multiple refreshes, got {final_count}",
        );
    }

    // =========================================================================
    // Edge Cases
    // =========================================================================

    #[test]
    fn test_live_empty_renderable() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer.clone());
        let options = LiveOptions {
            auto_refresh: false,
            screen: false,
            transient: false,
            ..LiveOptions::default()
        };
        // No renderable set
        let live = Live::with_options(console, options);
        live.start(true).expect("start");
        let _ = live.refresh();
        live.stop().expect("stop");
        // Should not panic with no renderable
    }

    #[test]
    fn test_live_refresh_before_start() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let live = Live::new(console).renderable(Text::new("Content"));

        // Refresh before start should not panic
        let _ = live.refresh();
    }

    #[test]
    fn test_live_refresh_after_stop() {
        let buffer = SharedBuffer::new();
        let console = make_test_console(buffer);
        let options = LiveOptions {
            auto_refresh: false,
            ..LiveOptions::default()
        };
        let live = Live::with_options(console, options).renderable(Text::new("Content"));
        live.start(false).expect("start");
        live.stop().expect("stop");

        // Refresh after stop should not panic
        let _ = live.refresh();
    }
}
