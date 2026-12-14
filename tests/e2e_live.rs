//! End-to-end tests for the Live display system.
//!
//! This module exercises the complete Live workflow with detailed logging.
//! Run with: RUST_LOG=debug cargo test --test e2e_live -- --nocapture
//!
//! ## Test Coverage
//!
//! - Start/stop/refresh cycles
//! - Transient vs persistent rendering
//! - Auto-refresh with various intervals
//! - Context manager (scoped) usage
//! - Stdout/stderr redirection verification
//! - Terminal control code emission (cursor hide/show, alt-screen)
//! - Nested Live handling
//! - Error recovery and cleanup

mod common;

use std::io::Write;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use common::e2e_harness::AnsiParser;
use common::{init_test_logging, log_test_context, test_phase};
use rich_rust::prelude::*;
use rich_rust::renderables::progress::Progress;
use rich_rust::text::Text;

/// Shared buffer for capturing console output.
#[derive(Clone)]
struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

impl SharedBuffer {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Vec::new())))
    }

    fn contents(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).to_string()
    }

    fn clear(&self) {
        self.0.lock().unwrap().clear();
    }

    #[allow(dead_code)]
    fn len(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

impl Write for SharedBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().unwrap().flush()
    }
}

// =============================================================================
// Multi-task progress lifecycle and output routing
// =============================================================================

fn lifecycle_console(buffer: &SharedBuffer) -> Arc<Console> {
    Console::builder()
        .force_terminal(true)
        .width(60)
        .markup(false)
        .highlight(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared()
}

fn pipe_console(writer: impl Write + Send + 'static) -> Arc<Console> {
    Console::builder()
        .force_terminal(false)
        .width(60)
        .markup(false)
        .highlight(false)
        .file(Box::new(writer))
        .build()
        .shared()
}

// Run process-wide stdio replacement in a private Windows console. The
// parent enforces a deadline even if Live::stop blocks with writers retained.
#[cfg(windows)]
#[test]
fn windows_live_stop_with_retained_process_writers() {
    use std::fs::OpenOptions;
    use std::io::{self, IsTerminal, Read};
    use std::os::windows::{io::AsRawHandle, process::CommandExt};
    use std::process::Command;
    use std::time::Instant;

    const CHILD: &str = "RICH_RUST_TEST_WINDOWS_LIVE_STDIO_CHILD";
    if std::env::var_os(CHILD).is_none() {
        const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "windows_live_stop_with_retained_process_writers",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("TERM", "xterm-256color")
            .creation_flags(CREATE_NEW_CONSOLE)
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(status) = child.try_wait().unwrap() {
                assert!(status.success(), "Windows Live child exited with {status}");
                return;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                child.wait().unwrap();
                panic!("Windows Live did not stop with duplicated writers open");
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    // A console process may inherit a CI runner's redirected stdout. Bind
    // stdout to the new console's screen buffer so Live legitimately captures it.
    let screen = OpenOptions::new()
        .read(true)
        .write(true)
        .open("CONOUT$")
        .unwrap();
    let _screen = stdio_override::StdoutOverride::from_io(screen).unwrap();
    assert!(io::stdout().is_terminal());
    let stdout_before = io::stdout().as_raw_handle();
    let stderr_before = io::stderr().as_raw_handle();
    let console = Console::builder()
        .width(60)
        .markup(false)
        .highlight(false)
        .record(true)
        .build()
        .shared();
    let live = Live::with_options(
        console.clone(),
        LiveOptions {
            auto_refresh: false,
            transient: true,
            ..LiveOptions::default()
        },
    );
    live.start(false).unwrap();
    assert_ne!(io::stdout().as_raw_handle(), stdout_before);
    assert_ne!(io::stderr().as_raw_handle(), stderr_before);
    let mut retained_out = os_pipe::dup_stdout().unwrap();
    let mut retained_err = os_pipe::dup_stderr().unwrap();

    io::stdout()
        .write_all("OUT first\nOUT second\nOUT tail 界".as_bytes())
        .unwrap();
    io::stderr()
        .write_all("ERR first\nERR second\nERR tail 😀".as_bytes())
        .unwrap();
    live.stop().unwrap();

    assert_eq!(io::stdout().as_raw_handle(), stdout_before);
    assert_eq!(io::stderr().as_raw_handle(), stderr_before);
    assert!(retained_out.write_all(b"late").is_err());
    assert!(retained_err.write_all(b"late").is_err());
    let recorded = console.export_recorded_text(true, false);
    for (prefix, rows) in [
        ("OUT ", ["OUT first", "OUT second", "OUT tail 界"]),
        ("ERR ", ["ERR first", "ERR second", "ERR tail 😀"]),
    ] {
        let actual: Vec<_> = recorded
            .lines()
            .filter(|line| line.starts_with(prefix))
            .collect();
        assert_eq!(actual, rows, "recorded {recorded:?}");
    }
    // A restored standard-stream Console must follow a later stdout redirect,
    // rather than retaining the saved writer from its completed Live session.
    let (mut reader, writer) = os_pipe::pipe().unwrap();
    let capture = stdio_override::StdoutOverride::from_io(writer).unwrap();
    console.print_plain("restored Console writer");
    io::stdout().flush().unwrap();
    drop(capture);
    let mut restored = String::new();
    reader.read_to_string(&mut restored).unwrap();
    assert_eq!(restored, "restored Console writer\n");
}

fn lifecycle_options() -> LiveOptions {
    LiveOptions {
        auto_refresh: false,
        redirect_stdout: false,
        redirect_stderr: false,
        ..LiveOptions::default()
    }
}

fn plain_segments(segments: &[Segment<'_>]) -> String {
    segments
        .iter()
        .filter(|segment| !segment.is_control())
        .map(|segment| segment.text.as_ref())
        .collect()
}

#[test]
fn fallible_console_prints_keep_live_redraws_on_the_physical_destination() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    assert!(console.is_interactive());
    let calls = Arc::new(AtomicUsize::new(0));
    let factory_calls = Arc::clone(&calls);
    let live = Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
        factory_calls.fetch_add(1, Ordering::SeqCst);
        Box::new(Text::new("LIVE FRAME"))
    });
    live.start(true).unwrap();
    let initial_calls = calls.load(Ordering::SeqCst);
    console.try_print_text(&Text::new("first log")).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), initial_calls + 1);

    let physical = buffer.contents();
    let mut report = Vec::new();
    console
        .print_to(&mut report, "separate report", &PrintOptions::new())
        .unwrap();
    assert_eq!(report, b"separate report\n");
    assert_eq!(buffer.contents(), physical);
    assert_eq!(calls.load(Ordering::SeqCst), initial_calls + 1);
    let captured = console.capture(|c| c.try_print("captured report").unwrap());
    assert_eq!(captured, "captured report\n");
    assert_eq!(buffer.contents(), physical);
    assert_eq!(calls.load(Ordering::SeqCst), initial_calls + 1);

    console
        .batch(|c| {
            c.try_print("second log").unwrap();
            c.try_print_items(&["third".into(), "log".into()]).unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), initial_calls + 1);
        })
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), initial_calls + 2);
    let mut terminal = common::fake_terminal::FakeTerminal::new(60, 8);
    terminal.write_str(&buffer.contents());
    for (row, expected) in ["first log", "second log", "third log", "LIVE FRAME"]
        .into_iter()
        .enumerate()
    {
        assert_eq!(terminal.row_text(row).trim_end(), expected);
    }
    live.stop().unwrap();
}

#[test]
fn fallible_console_prints_return_live_destination_write_and_flush_errors() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    for fail_flush in [false, true] {
        let buffer = SharedBuffer::new();
        let failure = Arc::new(Mutex::new(None));
        let console = failing_live_console(&buffer, &failure);
        assert!(console.is_interactive());
        let calls = Arc::new(AtomicUsize::new(0));
        let factory_calls = Arc::clone(&calls);
        let live =
            Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
                factory_calls.fetch_add(1, Ordering::SeqCst);
                Box::new(Text::new("LIVE FRAME"))
            });
        live.start(true).unwrap();
        let initial_calls = calls.load(Ordering::SeqCst);
        *failure.lock().unwrap() = Some(if fail_flush {
            LiveWriteFailure::Flush
        } else {
            LiveWriteFailure::Text("own log")
        });

        let mut report = Vec::new();
        console
            .print_to(&mut report, "separate", &PrintOptions::new())
            .unwrap();
        assert_eq!(report, b"separate\n");
        assert!(failure.lock().unwrap().is_some());
        assert_eq!(calls.load(Ordering::SeqCst), initial_calls);

        console.begin_capture();
        let error = console.try_print("own log").unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
        assert_eq!(
            error.to_string(),
            if fail_flush {
                "injected Live flush failure"
            } else {
                "injected Live write failure"
            }
        );
        assert_eq!(calls.load(Ordering::SeqCst), initial_calls + 1);
        assert_eq!(
            plain_segments(&console.end_capture()),
            "own log\nLIVE FRAME"
        );
        assert!(failure.lock().unwrap().is_none());
        live.stop().unwrap();
    }
}

#[test]
fn fallible_error_reports_refresh_live_once_and_recover_without_replay() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    for explicit in [false, true] {
        for fail_flush in [false, true] {
            let buffer = SharedBuffer::new();
            let failure = Arc::new(Mutex::new(None));
            let console = failing_live_console(&buffer, &failure);
            let calls = Arc::new(AtomicUsize::new(0));
            let factory_calls = Arc::clone(&calls);
            let live = Live::with_options(console.clone(), lifecycle_options()).get_renderable(
                move || {
                    factory_calls.fetch_add(1, Ordering::SeqCst);
                    Box::new(Text::new("LIVE FRAME"))
                },
            );
            live.start(true).unwrap();
            let initial_calls = calls.load(Ordering::SeqCst);
            let diagnostic = std::io::Error::other("failed diagnostic");
            let report = Traceback::from_error(&diagnostic).exception_type("ReportError");
            let print = |c: &Console| {
                if explicit {
                    c.try_print_exception(&report)
                } else {
                    c.try_print_error(&diagnostic)
                }
            };
            let expected = if explicit {
                "ReportError: failed diagnostic\n"
            } else {
                "Error: failed diagnostic\n"
            };
            *failure.lock().unwrap() = Some(if fail_flush {
                LiveWriteFailure::Flush
            } else {
                LiveWriteFailure::Text("failed diagnostic")
            });
            let physical = buffer.contents();
            let captured = console.capture(|c| print(c).unwrap());
            assert_eq!(AnsiParser::strip_ansi(&captured), expected);
            assert_eq!(buffer.contents(), physical);
            assert_eq!(calls.load(Ordering::SeqCst), initial_calls);
            assert!(failure.lock().unwrap().is_some());

            console.begin_capture();
            assert_eq!(
                print(&console).unwrap_err().kind(),
                std::io::ErrorKind::BrokenPipe
            );
            assert_eq!(calls.load(Ordering::SeqCst), initial_calls + 1);
            assert!(failure.lock().unwrap().is_none());
            buffer.clear();
            console
                .try_print_error(&std::io::Error::other("recovered diagnostic"))
                .unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), initial_calls + 2);
            let recovered = AnsiParser::strip_ansi(&buffer.contents());
            assert_eq!(recovered.matches("recovered diagnostic").count(), 1);
            assert!(!recovered.contains("failed diagnostic"));
            assert_eq!(
                plain_segments(&console.end_capture()),
                format!("{expected}LIVE FRAMEError: recovered diagnostic\nLIVE FRAME")
            );
            live.stop().unwrap();
            assert!(buffer.contents().contains("\x1b[?25h"));
        }
    }
}

#[test]
fn explicit_writers_keep_live_frames_and_factories_on_the_console() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Report;
    impl RichCast for Report {
        fn rich_cast(&self) -> RichCastOutput {
            "cast".into()
        }
    }

    for screen in [false, true] {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .color_system(ColorSystem::TrueColor)
            .width(40)
            .height(6)
            .markup(false)
            .highlight(false)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        assert!(console.is_interactive());
        let calls = Arc::new(AtomicUsize::new(0));
        let factory_calls = Arc::clone(&calls);
        let live = Live::with_options(
            console.clone(),
            LiveOptions {
                screen,
                ..lifecycle_options()
            },
        )
        .get_renderable(move || {
            factory_calls.fetch_add(1, Ordering::SeqCst);
            Box::new(Text::new("LIVE FRAME"))
        });
        live.start(true).unwrap();
        let rendered = calls.load(Ordering::SeqCst);
        assert!(rendered > 0);
        let physical = buffer.contents();
        console.begin_capture();

        let mut report = Vec::new();
        let style = Style::new().bold().link("https://example.org/report");
        console
            .print_to(&mut report, "plain", &PrintOptions::new())
            .unwrap();
        console
            .print_text_to(&mut report, &Text::styled("styled", style.clone()))
            .unwrap();
        console
            .print_segments_to(&mut report, &[Segment::plain("segments\n")])
            .unwrap();
        console
            .print_items_to(
                &mut report,
                &["items".into(), "ready".into()],
                &PrintOptions::new(),
            )
            .unwrap();
        console
            .print_cast_to(&mut report, &Report, &PrintOptions::new())
            .unwrap();

        let expected = format!(
            "plain\n{}\nsegments\nitems ready\ncast\n",
            style.render("styled", ColorSystem::TrueColor)
        );
        assert_eq!(String::from_utf8(report).unwrap(), expected);
        assert_eq!(calls.load(Ordering::SeqCst), rendered);
        assert_eq!(buffer.contents(), physical);
        assert_eq!(console.export_recorded_text(false, true), expected);
        let recorded = console.end_capture();
        assert_eq!(
            plain_segments(&recorded),
            "plain\nstyled\nsegments\nitems ready\ncast\n"
        );
        assert!(
            recorded.iter().any(|segment| {
                segment.text == "styled" && segment.style.as_ref() == Some(&style)
            })
        );
        live.stop().unwrap();
    }
}

#[test]
fn explicit_writers_bypass_capture_and_pending_batches_without_refreshing_live() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    assert!(console.is_interactive());
    let calls = Arc::new(AtomicUsize::new(0));
    let factory_calls = Arc::clone(&calls);
    let live = Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
        factory_calls.fetch_add(1, Ordering::SeqCst);
        Box::new(Text::new("LIVE FRAME"))
    });
    live.start(true).unwrap();
    let rendered = calls.load(Ordering::SeqCst);
    let physical = buffer.contents();
    let mut report = Vec::new();
    console.begin_capture();
    let captured = console.capture(|c| {
        c.print_plain("captured");
        c.batch(|c| {
            c.print_plain("captured batch");
            c.print_to(&mut report, "separate batch", &PrintOptions::new())
                .unwrap();
            assert_eq!(buffer.contents(), physical);
            assert_eq!(calls.load(Ordering::SeqCst), rendered);
        })
        .unwrap();
        c.print_to(&mut report, "separate capture", &PrintOptions::new())
            .unwrap();
    });
    assert_eq!(captured, "captured\ncaptured batch\n");
    assert_eq!(report, b"separate batch\nseparate capture\n");
    assert_eq!(buffer.contents(), physical);
    assert_eq!(calls.load(Ordering::SeqCst), rendered);
    assert_eq!(
        plain_segments(&console.end_capture()),
        "separate batch\nseparate capture\n"
    );

    report.clear();
    console
        .batch(|c| {
            c.print_plain("batched before");
            assert_eq!(c.capture(|c| c.print_plain("inner")), "inner\n");
            c.print_to(&mut report, "separate pending batch", &PrintOptions::new())
                .unwrap();
            assert_eq!(report, b"separate pending batch\n");
            assert_eq!(buffer.contents(), physical);
            assert_eq!(calls.load(Ordering::SeqCst), rendered);
            c.print_plain("batched after");
        })
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), rendered + 1);
    let appended = buffer.contents();
    let appended = &appended[physical.len()..];
    assert!(appended.contains("batched before\nbatched after\n"));
    assert_eq!(appended.matches("LIVE FRAME").count(), 1);
    assert!(!appended.contains("separate"));
    live.stop().unwrap();
}

#[test]
fn separate_writer_success_and_errors_preserve_the_next_physical_redraw() {
    use std::sync::atomic::Ordering;

    for (fail_write, fail_flush) in [(false, false), (true, false), (false, true)] {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        assert!(console.is_interactive());
        console.print_plain("preceding log");
        let live = Live::with_options(console.clone(), lifecycle_options())
            .renderable(Text::new("old row"));
        live.start(true).unwrap();
        live.update(Text::new("new first\nnew second\nnew third"), false);
        let physical = buffer.contents();
        let mut report = FaultyLiveWriter::new();
        report.fail_write.store(fail_write, Ordering::SeqCst);
        report
            .fail_flush
            .store(usize::from(fail_flush), Ordering::SeqCst);
        console.begin_capture();
        let result = if fail_write {
            let mut result = None;
            assert_eq!(
                console.capture(|c| {
                    result = Some(c.print_to(&mut report, "report", &PrintOptions::new()));
                }),
                ""
            );
            result.unwrap()
        } else if fail_flush {
            console
                .batch(|c| c.print_to(&mut report, "report", &PrintOptions::new()))
                .unwrap()
        } else {
            console.print_to(&mut report, "report", &PrintOptions::new())
        };
        if fail_write || fail_flush {
            let error = result.unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::Other);
            assert_eq!(
                error.to_string(),
                if fail_write {
                    "injected live write failure"
                } else {
                    "injected live flush failure"
                }
            );
        } else {
            result.unwrap();
        }
        assert_eq!(buffer.contents(), physical);
        let recorded = console.end_capture();
        console.print_plain("ordinary log");

        let mut terminal = common::fake_terminal::FakeTerminal::new(60, 8);
        terminal.write_str(&buffer.contents());
        for (row, expected) in [
            "preceding log",
            "ordinary log",
            "new first",
            "new second",
            "new third",
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                terminal.row_text(row).trim_end(),
                expected,
                "fail_write={fail_write}, fail_flush={fail_flush}"
            );
        }
        assert_eq!(
            report.buffer.contents(),
            if fail_write { "" } else { "report\n" }
        );
        // Recording retains attempted output even when its destination fails.
        assert_eq!(plain_segments(&recorded), "report\n");
        live.stop().unwrap();
    }
}

#[derive(Clone)]
struct FaultyLiveWriter {
    buffer: SharedBuffer,
    fail_write: Arc<std::sync::atomic::AtomicBool>,
    fail_flush: Arc<std::sync::atomic::AtomicUsize>,
    flushes: Arc<std::sync::atomic::AtomicUsize>,
}

impl FaultyLiveWriter {
    fn new() -> Self {
        Self {
            buffer: SharedBuffer::new(),
            fail_write: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            fail_flush: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            flushes: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        }
    }

    fn console(&self) -> Arc<Console> {
        Console::builder()
            .force_terminal(true)
            .width(60)
            .markup(false)
            .highlight(false)
            .file(Box::new(self.clone()))
            .build()
            .shared()
    }
}

impl Write for FaultyLiveWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self
            .fail_write
            .swap(false, std::sync::atomic::Ordering::SeqCst)
        {
            return Err(std::io::Error::other("injected live write failure"));
        }
        self.buffer.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        use std::sync::atomic::Ordering;
        let call = self.flushes.fetch_add(1, Ordering::SeqCst) + 1;
        if self
            .fail_flush
            .compare_exchange(call, 0, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
        {
            return Err(std::io::Error::other("injected live flush failure"));
        }
        self.buffer.flush()
    }
}

#[test]
#[serial_test::serial]
fn test_live_failed_start_restores_terminal_and_can_retry() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Failure can follow a successful write: flush errors must restore a screen
    // that the terminal has already entered, even if start never returned Ok.
    for failed_flush in 1..=3 {
        let writer = FaultyLiveWriter::new();
        writer.fail_flush.store(failed_flush, Ordering::SeqCst);
        let console = writer.console();
        let calls = Arc::new(AtomicUsize::new(0));
        let callback_calls = Arc::clone(&calls);
        let live = Live::with_options(
            console.clone(),
            LiveOptions {
                screen: true,
                ..lifecycle_options()
            },
        )
        .get_renderable(move || {
            callback_calls.fetch_add(1, Ordering::SeqCst);
            Box::new(Text::new("retryable frame"))
        });

        let error = live.start(true).unwrap_err();
        assert_eq!(error.to_string(), "injected live flush failure");
        let output = writer.buffer.contents();
        assert!(output.contains("\x1b[?25h"), "{output:?}");
        assert!(output.contains("\x1b[?1049l"), "{output:?}");
        assert_eq!(calls.load(Ordering::SeqCst), usize::from(failed_flush == 3));

        writer.buffer.clear();
        console.print_plain("ordinary after failure");
        assert_eq!(writer.buffer.contents(), "ordinary after failure\n");
        writer.buffer.clear();
        live.start(true).unwrap();
        assert!(writer.buffer.contents().contains("retryable frame"));
        assert_eq!(writer.buffer.contents().matches("\x1b[?25l").count(), 1);
        assert_eq!(writer.buffer.contents().matches("\x1b[?1049h").count(), 1);
        live.stop().unwrap();
        assert_eq!(writer.buffer.contents().matches("\x1b[?1049l").count(), 1);
    }
}

#[test]
#[serial_test::serial]
fn test_live_failed_stop_reports_error_and_still_restores_cursor() {
    use std::sync::atomic::Ordering;

    let writer = FaultyLiveWriter::new();
    let console = writer.console();
    let live = Live::with_options(console.clone(), lifecycle_options())
        .renderable(Text::new("final frame"));
    live.start(true).unwrap();
    writer.buffer.clear();
    writer.fail_write.store(true, Ordering::SeqCst);

    let error = live.stop().unwrap_err();
    assert_eq!(error.to_string(), "injected live write failure");
    assert_eq!(writer.buffer.contents(), "\x1b[?25h");
    writer.buffer.clear();
    console.print_plain("ordinary after stop");
    assert_eq!(writer.buffer.contents(), "ordinary after stop\n");
    writer.buffer.clear();
    live.start(true).unwrap();
    assert!(writer.buffer.contents().contains("final frame"));
    assert_eq!(writer.buffer.contents().matches("\x1b[?25l").count(), 1);
    live.stop().unwrap();
}

#[test]
#[serial_test::serial]
fn test_live_failed_cursor_cleanup_still_leaves_alternate_screen() {
    use std::sync::atomic::Ordering;

    let writer = FaultyLiveWriter::new();
    let console = writer.console();
    let live = Live::with_options(
        console.clone(),
        LiveOptions {
            screen: true,
            ..lifecycle_options()
        },
    );
    live.start(false).unwrap();
    writer.buffer.clear();
    writer.fail_write.store(true, Ordering::SeqCst);
    assert_eq!(
        live.stop().unwrap_err().to_string(),
        "injected live write failure"
    );
    assert_eq!(writer.buffer.contents(), "\x1b[?1049l");
    writer.buffer.clear();
    console.print_plain("after screen");
    assert_eq!(writer.buffer.contents(), "after screen\n");
}

#[test]
#[serial_test::serial]
fn test_live_failed_start_preserves_child_joined_by_callback() {
    use std::sync::atomic::{AtomicBool, Ordering};

    progress_callback_completes(|| {
        let writer = FaultyLiveWriter::new();
        let console = writer.console();
        let child = Live::with_options(console.clone(), lifecycle_options())
            .renderable(Text::new("surviving child"));
        let callback_child = child.clone();
        let fail_write = Arc::clone(&writer.fail_write);
        let join_once = AtomicBool::new(true);
        let root =
            Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
                if join_once.swap(false, Ordering::SeqCst) {
                    callback_child.start(false).unwrap();
                    fail_write.store(true, Ordering::SeqCst);
                }
                Box::new(Text::new("failed root"))
            });

        assert_eq!(
            root.start(true).unwrap_err().to_string(),
            "injected live write failure"
        );
        assert!(!writer.buffer.contents().contains("\x1b[?25h"));
        writer.buffer.clear();
        child.refresh().unwrap();
        let output = writer.buffer.contents();
        assert!(output.contains("surviving child"), "{output:?}");
        assert!(!output.contains("failed root"), "{output:?}");
        child.stop().unwrap();
        assert_eq!(writer.buffer.contents().matches("\x1b[?25h").count(), 1);
        writer.buffer.clear();
        console.print_plain("after child");
        assert_eq!(writer.buffer.contents(), "after child\n");
    });
}

#[test]
#[serial_test::serial]
fn test_live_failed_old_start_preserves_callback_restart() {
    use std::sync::atomic::{AtomicBool, Ordering};

    progress_callback_completes(|| {
        let writer = FaultyLiveWriter::new();
        let console = writer.console();
        let handle = Arc::new(Mutex::new(None::<Live>));
        let callback_handle = Arc::clone(&handle);
        let restart_once = AtomicBool::new(true);
        let fail_write = Arc::clone(&writer.fail_write);
        let live =
            Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
                if restart_once.swap(false, Ordering::SeqCst) {
                    let live = callback_handle.lock().unwrap().take().unwrap();
                    live.stop().unwrap();
                    live.start(false).unwrap();
                    fail_write.store(true, Ordering::SeqCst);
                }
                Box::new(Text::new("restarted frame"))
            });
        *handle.lock().unwrap() = Some(live.clone());

        assert_eq!(
            live.start(true).unwrap_err().to_string(),
            "injected live write failure"
        );
        writer.buffer.clear();
        live.refresh().unwrap();
        assert!(writer.buffer.contents().contains("restarted frame"));
        assert!(!writer.buffer.contents().contains("\x1b[?25h"));
        live.stop().unwrap();
        assert_eq!(writer.buffer.contents().matches("\x1b[?25h").count(), 1);
    });
}

#[test]
#[serial_test::serial]
fn test_live_static_renderable_can_replace_itself_during_render() {
    use rich_rust::renderables::Renderable;

    struct ReplacingRenderable {
        handle: Arc<Mutex<Option<Live>>>,
    }

    impl Renderable for ReplacingRenderable {
        fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
            let live = self.handle.lock().unwrap().take().unwrap();
            live.update(Text::new("replacement frame"), true);
            vec![Segment::plain("obsolete frame")]
        }
    }

    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        let handle = Arc::new(Mutex::new(None));
        let live = Live::with_options(console.clone(), lifecycle_options()).renderable(
            ReplacingRenderable {
                handle: Arc::clone(&handle),
            },
        );
        *handle.lock().unwrap() = Some(live.clone());
        live.start(false).unwrap();
        buffer.clear();
        live.refresh().unwrap();
        let output = buffer.contents();
        assert!(output.contains("replacement frame"), "{output:?}");
        assert!(!output.contains("obsolete frame"), "{output:?}");
        live.stop().unwrap();
        buffer.clear();
        console.print_plain("after replacement");
        assert_eq!(buffer.contents(), "after replacement\n");
    });
}

#[test]
#[serial_test::serial]
fn test_live_static_renderable_destructor_can_update_display() {
    use rich_rust::renderables::Renderable;

    struct ReplacingOnDrop {
        handle: Arc<Mutex<Option<Live>>>,
    }

    impl Renderable for ReplacingOnDrop {
        fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
            vec![Segment::plain("initial frame")]
        }
    }

    impl Drop for ReplacingOnDrop {
        fn drop(&mut self) {
            let handle = self.handle.lock().unwrap().take();
            if let Some(live) = handle {
                live.update(Text::new("destructor replacement"), false);
            }
        }
    }

    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        let handle = Arc::new(Mutex::new(None));
        let live = Live::with_options(console, lifecycle_options()).renderable(ReplacingOnDrop {
            handle: Arc::clone(&handle),
        });
        *handle.lock().unwrap() = Some(live.clone());
        live.start(true).unwrap();
        buffer.clear();
        live.update(Text::new("outer replacement"), false);
        live.refresh().unwrap();
        let output = buffer.contents();
        assert!(output.contains("destructor replacement"), "{output:?}");
        assert!(!output.contains("outer replacement"), "{output:?}");
        live.stop().unwrap();
    });
}

#[test]
#[serial_test::serial]
fn test_live_static_renderable_can_update_active_sibling_without_refresh() {
    use rich_rust::renderables::Renderable;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct UpdatingSibling {
        sibling: Live,
        calls: Arc<AtomicUsize>,
    }

    impl Renderable for UpdatingSibling {
        fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
            let frame = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            self.sibling
                .update(Text::new(format!("second pane {frame}")), false);
            vec![Segment::plain("first pane")]
        }
    }

    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        let sibling = Live::with_options(console.clone(), lifecycle_options())
            .renderable(Text::new("initial second pane"));
        let calls = Arc::new(AtomicUsize::new(0));
        let first = Live::with_options(console, lifecycle_options()).renderable(UpdatingSibling {
            sibling: sibling.clone(),
            calls: Arc::clone(&calls),
        });
        first.start(false).unwrap();
        sibling.start(false).unwrap();
        for frame in 1..=2 {
            buffer.clear();
            first.refresh().unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), frame);
            let output = buffer.contents();
            assert!(output.contains("first pane"), "{output:?}");
            assert!(
                output.contains(&format!("second pane {frame}")),
                "{output:?}"
            );
        }
        first.stop().unwrap();
        sibling.stop().unwrap();
    });
}

#[test]
#[serial_test::serial]
fn test_live_factory_destructor_can_update_display() {
    struct FactoryCapture {
        handle: Arc<Mutex<Option<Live>>>,
    }

    impl Drop for FactoryCapture {
        fn drop(&mut self) {
            let handle = self.handle.lock().unwrap().take();
            if let Some(live) = handle {
                live.update(Text::new("unused static content"), true);
            }
        }
    }

    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        let handle = Arc::new(Mutex::new(None));
        let captured = FactoryCapture {
            handle: Arc::clone(&handle),
        };
        let live = Live::with_options(console, lifecycle_options()).get_renderable(move || {
            let _keep_capture = &captured;
            Box::new(Text::new("old factory"))
        });
        *handle.lock().unwrap() = Some(live.clone());
        live.start(false).unwrap();
        buffer.clear();
        let replacement = live
            .clone()
            .get_renderable(|| Box::new(Text::new("replacement factory")));
        let output = buffer.contents();
        assert!(output.contains("replacement factory"), "{output:?}");
        assert!(!output.contains("unused static content"), "{output:?}");
        assert!(!output.contains("old factory"), "{output:?}");
        drop(replacement);
        live.stop().unwrap();
    });
}

#[test]
#[serial_test::serial]
fn test_live_unused_static_updates_do_not_restart_render_factories() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    progress_callback_completes(|| {
        for update_self in [false, true] {
            let buffer = SharedBuffer::new();
            let console = lifecycle_console(&buffer);
            let target = Arc::new(Mutex::new(None::<Live>));
            let callback_target = Arc::clone(&target);
            let calls = Arc::new(AtomicUsize::new(0));
            let callback_calls = Arc::clone(&calls);
            let active = Live::with_options(console.clone(), lifecycle_options()).get_renderable(
                move || {
                    let live = callback_target.lock().unwrap().as_ref().unwrap().clone();
                    live.update(Text::new("unused static content"), false);
                    callback_calls.fetch_add(1, Ordering::SeqCst);
                    Box::new(Text::new("factory frame"))
                },
            );
            *target.lock().unwrap() = Some(if update_self {
                active.clone()
            } else {
                Live::with_options(console, lifecycle_options())
            });
            active.start(false).unwrap();
            buffer.clear();
            active.refresh().unwrap();
            assert_eq!(calls.load(Ordering::SeqCst), 1);
            let output = buffer.contents();
            assert!(output.contains("factory frame"), "{output:?}");
            assert!(!output.contains("unused static content"), "{output:?}");
            active.stop().unwrap();
            drop(target.lock().unwrap().take());
        }
    });
}

#[test]
#[serial_test::serial]
fn test_live_final_render_unwind_restores_display() {
    use std::sync::atomic::{AtomicBool, Ordering};

    progress_callback_completes(|| {
        for transient in [false, true] {
            let buffer = SharedBuffer::new();
            let console = lifecycle_console(&buffer);
            console.print_plain("preceding log");
            let fail = Arc::new(AtomicBool::new(false));
            let callback_fail = Arc::clone(&fail);
            let live = Live::with_options(
                console.clone(),
                LiveOptions {
                    transient,
                    ..lifecycle_options()
                },
            )
            .get_renderable(move || {
                if callback_fail.swap(false, Ordering::SeqCst) {
                    std::panic::panic_any(73_u64);
                }
                Box::new(Text::new("first row\nsecond row"))
            });
            live.start(true).unwrap();
            fail.store(true, Ordering::SeqCst);
            let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| live.stop()))
                .expect_err("the original final-render panic must propagate");
            assert_eq!(payload.downcast_ref::<u64>(), Some(&73));
            console.print_plain("subsequent log");

            let output = buffer.contents();
            assert_eq!(output.matches("\x1b[?25h").count(), 1);
            let mut terminal = common::fake_terminal::FakeTerminal::new(60, 8);
            terminal.write_str(&output);
            assert_eq!(terminal.row_text(0).trim_end(), "preceding log");
            if transient {
                assert_eq!(terminal.row_text(1).trim_end(), "subsequent log");
                assert_eq!(terminal.row_text(2).trim_end(), "");
                assert!(!terminal.screen_text().contains("first row"));
            } else {
                assert_eq!(terminal.row_text(1).trim_end(), "first row");
                assert_eq!(terminal.row_text(2).trim_end(), "second row");
                assert_eq!(terminal.row_text(3).trim_end(), "subsequent log");
            }
            buffer.clear();
            live.start(true).unwrap();
            assert!(buffer.contents().contains("first row"));
            live.stop().unwrap();
        }
    });
}

#[test]
#[serial_test::serial]
fn test_live_final_render_unwind_preserves_joined_sessions() {
    use std::sync::atomic::{AtomicBool, Ordering};

    progress_callback_completes(|| {
        for restart_original in [false, true] {
            let buffer = SharedBuffer::new();
            let console = lifecycle_console(&buffer);
            let child = Live::with_options(console.clone(), lifecycle_options())
                .renderable(Text::new("surviving child"));
            let callback_child = child.clone();
            let handle = Arc::new(Mutex::new(None::<Live>));
            let callback_handle = Arc::clone(&handle);
            let fail = Arc::new(AtomicBool::new(false));
            let callback_fail = Arc::clone(&fail);
            let live = Live::with_options(console.clone(), lifecycle_options()).get_renderable(
                move || {
                    if callback_fail.swap(false, Ordering::SeqCst) {
                        if restart_original {
                            let live = callback_handle.lock().unwrap().take().unwrap();
                            live.start(false).unwrap();
                        } else {
                            callback_child.start(false).unwrap();
                        }
                        std::panic::panic_any(79_u64);
                    }
                    Box::new(Text::new("original display"))
                },
            );
            *handle.lock().unwrap() = Some(live.clone());
            live.start(true).unwrap();
            buffer.clear();
            fail.store(true, Ordering::SeqCst);
            let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| live.stop()))
                .expect_err("the final callback should unwind after registering the next display");
            assert_eq!(payload.downcast_ref::<u64>(), Some(&79));
            assert_eq!(buffer.contents(), "");
            let active = if restart_original { &live } else { &child };
            active.refresh().unwrap();
            let output = buffer.contents();
            assert!(output.contains(if restart_original {
                "original display"
            } else {
                "surviving child"
            }));
            assert!(!output.contains("\x1b[?25h"));
            active.stop().unwrap();
            assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
            drop(handle.lock().unwrap().take());
            buffer.clear();
            console.print_plain("after recovery");
            assert_eq!(buffer.contents(), "after recovery\n");
        }
    });
}

#[test]
#[serial_test::serial]
fn test_live_drop_during_unwind_skips_user_rendering() {
    const CHILD_ENV: &str = "RICH_RUST_TEST_LIVE_UNWIND_CHILD";
    if std::env::var_os(CHILD_ENV).is_none() {
        // A second panic during Drop aborts the process, so isolate this
        // regression and bound it without leaving a hung child behind.
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "test_live_drop_during_unwind_skips_user_rendering",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .env("TERM", "xterm-256color")
            .env("RUST_BACKTRACE", "0")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if child.try_wait().unwrap().is_some() {
                let output = child.wait_with_output().unwrap();
                assert!(
                    output.status.success(),
                    "unwind cleanup child failed:\n{}\n{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                return;
            }
            if std::time::Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("unwind cleanup child did not finish before the deadline");
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    for screen in [false, true] {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let live = Live::with_options(
                console.clone(),
                LiveOptions {
                    screen,
                    ..lifecycle_options()
                },
            )
            .get_renderable(|| panic!("final renderer must not run during an existing unwind"));
            live.start(false).unwrap();
            std::panic::panic_any(83_u64);
        }))
        .expect_err("the original panic must survive Live's destructor");
        assert_eq!(payload.downcast_ref::<u64>(), Some(&83));
        let output = buffer.contents();
        assert_eq!(output.matches("\x1b[?25h").count(), 1);
        assert_eq!(output.contains("\x1b[?1049l"), screen);
        buffer.clear();
        console.print_plain("after unwind");
        assert_eq!(buffer.contents(), "after unwind\n");
    }
}

fn progress_callback_completes(test: impl FnOnce() + Send + 'static) {
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let worker = thread::spawn(move || {
        test();
        done_tx.send(()).unwrap();
    });
    match done_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => worker.join().unwrap(),
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            panic!("progress lifecycle callback failed to complete before the deadline");
        }
    }
}

#[derive(Clone, Copy)]
enum LiveWriteFailure {
    Text(&'static str),
    Flush,
}

struct FailingLiveWriter {
    buffer: SharedBuffer,
    failure: Arc<Mutex<Option<LiveWriteFailure>>>,
}

impl Write for FailingLiveWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut failure = self.failure.lock().unwrap();
        if let Some(LiveWriteFailure::Text(text)) = *failure
            && String::from_utf8_lossy(bytes).contains(text)
        {
            *failure = None;
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "injected Live write failure",
            ));
        }
        self.buffer.write(bytes)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let mut failure = self.failure.lock().unwrap();
        if matches!(*failure, Some(LiveWriteFailure::Flush)) {
            *failure = None;
            return Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "injected Live flush failure",
            ));
        }
        self.buffer.flush()
    }
}

fn failing_live_console(
    buffer: &SharedBuffer,
    failure: &Arc<Mutex<Option<LiveWriteFailure>>>,
) -> Arc<Console> {
    Console::builder()
        .force_terminal(true)
        .width(60)
        .markup(false)
        .highlight(false)
        .file(Box::new(FailingLiveWriter {
            buffer: buffer.clone(),
            failure: failure.clone(),
        }))
        .build()
        .shared()
}

#[test]
fn screen_guard_repaints_resized_frames_and_restores_on_unwind() {
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    console.set_size(Some(rich_rust::console::ConsoleDimensions {
        width: 4,
        height: 2,
    }));
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let screen = console.screen(true).unwrap();
        assert_eq!(
            screen.update(&Text::new("界"), None).unwrap(),
            Region::new(0, 0, 4, 2)
        );
        console.set_width(Some(3));
        let region = Region::new(1, 1, 9, 4);
        assert_eq!(
            screen.update(&Text::new("x"), Some(region)).unwrap(),
            Region::new(1, 1, 2, 1)
        );
        panic!("dashboard interrupted");
    }));
    assert!(unwound.is_err());
    assert_eq!(
        buffer.contents(),
        "\x1b[?1049h\x1b[?25l\x1b[1;1H界  \x1b[2;1H    \x1b[2;2Hx \x1b[?25h\x1b[?1049l"
    );
    assert_eq!(
        console
            .update_screen(&Text::new("late"), None)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::Unsupported
    );
}

#[test]
fn screen_guard_excludes_live_and_other_screen_owners_until_finish() {
    use std::io::ErrorKind::WouldBlock;
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let live = Live::with_options(console.clone(), lifecycle_options());
    let screen = console.screen(false).unwrap();
    assert_eq!(console.screen(true).unwrap_err().kind(), WouldBlock);
    thread::scope(|scope| {
        let blocked = scope.spawn(|| live.start(false)).join().unwrap();
        assert_eq!(blocked.unwrap_err().kind(), WouldBlock);
    });
    assert!(!live.is_started());
    assert_eq!(buffer.contents(), "\x1b[?1049h");
    // A capture cannot intercept cleanup of an already active screen.
    assert!(console.capture(|_| screen.finish().unwrap()).is_empty());
    assert_eq!(buffer.contents(), "\x1b[?1049h\x1b[?1049l");
    live.start(false).unwrap();
    assert_eq!(console.screen(false).unwrap_err().kind(), WouldBlock);
    live.stop().unwrap();
    console.set_alt_screen(true).unwrap();
    assert_eq!(console.screen(false).unwrap_err().kind(), WouldBlock);
    console.set_alt_screen(false).unwrap();
    console.screen(true).unwrap().finish().unwrap();
}

#[test]
fn screen_guard_preserves_explicit_cursor_and_screen_replacements() {
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    console.show_cursor(false).unwrap();
    buffer.clear();
    console.screen(true).unwrap().finish().unwrap();
    assert_eq!(buffer.contents(), "\x1b[?1049h\x1b[?1049l");
    console.show_cursor(true).unwrap();
    let screen = console.screen(true).unwrap();
    console.set_alt_screen(false).unwrap();
    console.set_alt_screen(true).unwrap();
    console.show_cursor(false).unwrap();
    buffer.clear();
    assert_eq!(
        screen.update(&Text::new("stale"), None).unwrap_err().kind(),
        std::io::ErrorKind::Interrupted
    );
    drop(screen);
    assert!(buffer.contents().is_empty());
    console.show_cursor(true).unwrap();
    console.set_alt_screen(false).unwrap();
}

#[test]
fn screen_guard_rejects_pipes_and_captures_without_control_output() {
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let pipe = pipe_console(buffer.clone());
    assert_eq!(
        pipe.screen(true).unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
    let captured = console.capture(|c| {
        assert_eq!(
            c.screen(true).unwrap_err().kind(),
            std::io::ErrorKind::Unsupported
        );
    });
    assert!(captured.is_empty());
    assert!(buffer.contents().is_empty());
}

#[test]
fn screen_guard_rolls_back_failed_entry_and_attempts_both_exit_commands() {
    use std::io::ErrorKind::BrokenPipe;
    let buffer = SharedBuffer::new();
    let failure = Arc::new(Mutex::new(Some(LiveWriteFailure::Flush)));
    let console = failing_live_console(&buffer, &failure);
    assert_eq!(console.screen(true).unwrap_err().kind(), BrokenPipe);
    assert_eq!(
        buffer.contents(),
        "\x1b[?1049h\x1b[?25l\x1b[?25h\x1b[?1049l"
    );
    buffer.clear();
    let screen = console.screen(true).unwrap();
    *failure.lock().unwrap() = Some(LiveWriteFailure::Text("\x1b[?25h"));
    assert_eq!(screen.finish().unwrap_err().kind(), BrokenPipe);
    assert_eq!(buffer.contents(), "\x1b[?1049h\x1b[?25l\x1b[?1049l");
    console.show_cursor(true).unwrap();
    console.screen(true).unwrap().finish().unwrap();
}

#[test]
fn screen_guard_attempts_exit_after_panicking_cursor_writer() {
    struct PanicOnShow(SharedBuffer);
    impl Write for PanicOnShow {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            assert_ne!(bytes, b"\x1b[?25h", "cursor writer panicked");
            self.0.write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }
    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .file(Box::new(PanicOnShow(buffer.clone())))
        .build();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _screen = console.screen(true).unwrap();
        panic!("original panic");
    }));
    assert_eq!(
        result.unwrap_err().downcast_ref::<&str>(),
        Some(&"original panic")
    );
    assert!(buffer.contents().ends_with("\x1b[?1049l"));
    console.screen(false).unwrap().finish().unwrap();
}

#[test]
fn test_live_failed_cursor_start_rolls_back_and_same_handle_retries() {
    let buffer = SharedBuffer::new();
    let failure = Arc::new(Mutex::new(Some(LiveWriteFailure::Text("\x1b[?25l"))));
    let console = failing_live_console(&buffer, &failure);
    let live = Live::with_options(console.clone(), lifecycle_options())
        .renderable(Text::new("retry content"));

    assert_eq!(
        live.start(true).unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
    assert!(!buffer.contents().contains("retry content"));
    assert!(buffer.contents().contains("\x1b[?25h"));
    buffer.clear();
    console.print_plain("ordinary after failed startup");
    assert_eq!(buffer.contents(), "ordinary after failed startup\n");

    buffer.clear();
    live.start(true).unwrap();
    assert!(buffer.contents().contains("retry content"));
    assert!(buffer.contents().contains("\x1b[?25l"));
    live.stop().unwrap();
    assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
}

#[test]
fn test_live_failed_screen_flush_restores_terminal_and_retries() {
    let buffer = SharedBuffer::new();
    let failure = Arc::new(Mutex::new(Some(LiveWriteFailure::Flush)));
    let console = failing_live_console(&buffer, &failure);
    let live = Live::with_options(
        console.clone(),
        LiveOptions {
            screen: true,
            ..lifecycle_options()
        },
    );
    assert_eq!(
        live.start(false).unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
    let output = buffer.contents();
    assert!(output.starts_with("\x1b[?1049h"));
    assert!(output.ends_with("\x1b[?25h\x1b[?1049l"));
    let layout = Layout::from_renderable(Text::new("pane")).name("pane");
    assert_eq!(
        layout.refresh_screen(&console, "pane").unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );

    buffer.clear();
    live.start(false).unwrap();
    layout.refresh_screen(&console, "pane").unwrap();
    live.stop().unwrap();
    assert_eq!(buffer.contents().matches("\x1b[?1049h").count(), 1);
    assert_eq!(buffer.contents().matches("\x1b[?1049l").count(), 1);
}

#[test]
fn test_live_failed_initial_render_does_not_repeat_callback_during_cleanup() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let buffer = SharedBuffer::new();
    let failure = Arc::new(Mutex::new(Some(LiveWriteFailure::Text("initial frame"))));
    let console = failing_live_console(&buffer, &failure);
    let renders = Arc::new(AtomicUsize::new(0));
    let callback_renders = Arc::clone(&renders);
    let live = Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
        callback_renders.fetch_add(1, Ordering::SeqCst);
        Box::new(Text::new("initial frame"))
    });

    assert_eq!(
        live.start(true).unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
    assert_eq!(renders.load(Ordering::SeqCst), 1);
    buffer.clear();
    console.print_plain("ordinary");
    assert_eq!(buffer.contents(), "ordinary\n");
    assert_eq!(renders.load(Ordering::SeqCst), 1);
    live.start(true).unwrap();
    assert_eq!(renders.load(Ordering::SeqCst), 2);
    live.stop().unwrap();
}

#[test]
fn test_live_initial_render_unwind_rolls_back_and_can_retry() {
    use std::sync::atomic::{AtomicBool, Ordering};

    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        let panic_once = AtomicBool::new(true);
        let live =
            Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
                assert!(
                    !panic_once.swap(false, Ordering::SeqCst),
                    "initial render panic"
                );
                Box::new(Text::new("frame after retry"))
            });
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| live.start(true)));
        assert!(result.is_err());
        assert!(buffer.contents().contains("\x1b[?25h"));
        buffer.clear();
        console.print_plain("ordinary after panic");
        assert_eq!(buffer.contents(), "ordinary after panic\n");
        buffer.clear();
        live.start(true).unwrap();
        assert!(buffer.contents().contains("frame after retry"));
        live.stop().unwrap();
    });
}

#[test]
fn test_live_failed_initial_render_preserves_newer_callback_restart() {
    use std::sync::atomic::{AtomicBool, Ordering};

    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let failure = Arc::new(Mutex::new(None));
        let console = failing_live_console(&buffer, &failure);
        let handle = Arc::new(Mutex::new(None::<Live>));
        let callback_handle = Arc::clone(&handle);
        let callback_failure = Arc::clone(&failure);
        let restart = AtomicBool::new(true);
        let live =
            Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
                if restart.swap(false, Ordering::SeqCst) {
                    let live = callback_handle.lock().unwrap().take().unwrap();
                    live.stop().unwrap();
                    live.start(false).unwrap();
                    *callback_failure.lock().unwrap() = Some(LiveWriteFailure::Flush);
                }
                Box::new(Text::new("restarted frame"))
            });
        *handle.lock().unwrap() = Some(live.clone());

        assert_eq!(
            live.start(true).unwrap_err().kind(),
            std::io::ErrorKind::BrokenPipe
        );
        assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
        buffer.clear();
        console.print_plain("ordinary");
        assert!(buffer.contents().contains("ordinary\n"));
        assert!(buffer.contents().contains("restarted frame"));
        live.stop().unwrap();
        assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
    });
}

#[test]
fn test_live_failed_initial_render_preserves_joined_child() {
    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let failure = Arc::new(Mutex::new(Some(LiveWriteFailure::Text("failed root"))));
        let console = failing_live_console(&buffer, &failure);
        let child = Live::with_options(console.clone(), lifecycle_options())
            .renderable(Text::new("active child"));
        let callback_child = child.clone();
        let root =
            Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
                callback_child.start(false).unwrap();
                Box::new(Text::new("failed root"))
            });

        assert_eq!(
            root.start(true).unwrap_err().kind(),
            std::io::ErrorKind::BrokenPipe
        );
        assert!(!buffer.contents().contains("\x1b[?25h"));
        buffer.clear();
        console.print_plain("ordinary");
        let output = buffer.contents();
        assert!(output.contains("ordinary\n"));
        assert!(output.contains("active child"));
        assert!(!output.contains("failed root"));
        child.stop().unwrap();
        assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
    });
}

#[test]
fn test_live_concurrent_start_waits_for_failed_terminal_setup_rollback() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    struct BlockFirstHide {
        buffer: SharedBuffer,
        block: AtomicBool,
        entered: mpsc::Sender<()>,
        release: mpsc::Receiver<()>,
    }
    impl Write for BlockFirstHide {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes == b"\x1b[?25l" && self.block.swap(false, Ordering::SeqCst) {
                self.entered.send(()).unwrap();
                self.release.recv_timeout(Duration::from_secs(5)).unwrap();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "initial terminal setup failed",
                ));
            }
            self.buffer.write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.buffer.flush()
        }
    }

    let buffer = SharedBuffer::new();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let console = Console::builder()
        .force_terminal(true)
        .width(60)
        .file(Box::new(BlockFirstHide {
            buffer: buffer.clone(),
            block: AtomicBool::new(true),
            entered: entered_tx,
            release: release_rx,
        }))
        .build()
        .shared();
    let root = Live::with_options(console.clone(), lifecycle_options());
    let starting_root = root.clone();
    let (root_done_tx, root_done_rx) = mpsc::channel();
    let root_thread = thread::spawn(move || {
        root_done_tx.send(starting_root.start(false)).unwrap();
    });
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    let child = Live::with_options(console.clone(), lifecycle_options())
        .renderable(Text::new("independent child"));
    let starting_child = child.clone();
    let (attempt_tx, attempt_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let child_thread = thread::spawn(move || {
        attempt_tx.send(()).unwrap();
        done_tx.send(starting_child.start(false)).unwrap();
    });
    attempt_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let early_result = done_rx.recv_timeout(Duration::from_millis(50));
    release_tx.send(()).unwrap();
    assert_eq!(
        root_done_rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::BrokenPipe
    );
    root_thread.join().unwrap();
    assert!(matches!(early_result, Err(mpsc::RecvTimeoutError::Timeout)));
    done_rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    child_thread.join().unwrap();

    child.refresh().unwrap();
    assert!(buffer.contents().contains("independent child"));
    assert_eq!(buffer.contents().matches("\x1b[?25l").count(), 1);
    child.stop().unwrap();
    assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 2);
    buffer.clear();
    console.print_plain("ordinary");
    assert_eq!(buffer.contents(), "ordinary\n");
}

#[test]
fn test_live_stop_reports_output_failure_and_releases_registration() {
    let buffer = SharedBuffer::new();
    let failure = Arc::new(Mutex::new(None));
    let console = failing_live_console(&buffer, &failure);
    let live = Live::with_options(console.clone(), lifecycle_options())
        .renderable(Text::new("final frame"));
    live.start(false).unwrap();
    *failure.lock().unwrap() = Some(LiveWriteFailure::Text("final frame"));
    assert_eq!(
        live.stop().unwrap_err().kind(),
        std::io::ErrorKind::BrokenPipe
    );
    assert!(buffer.contents().ends_with("\x1b[?25h"));

    buffer.clear();
    console.print_plain("ordinary after failed shutdown");
    assert_eq!(buffer.contents(), "ordinary after failed shutdown\n");
    live.start(true).unwrap();
    live.stop().unwrap();
}

#[test]
fn test_live_renderable_can_replace_itself_without_locking_its_callback() {
    use rich_rust::renderables::Renderable;

    struct ReplaceSelf(Arc<Mutex<Option<Live>>>);
    impl Renderable for ReplaceSelf {
        fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
            let live = self.0.lock().unwrap().take().unwrap();
            live.update(Text::new("replacement frame"), false);
            vec![Segment::plain("original frame")]
        }
    }

    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        let handle = Arc::new(Mutex::new(None));
        let live = Live::with_options(console, lifecycle_options())
            .renderable(ReplaceSelf(Arc::clone(&handle)));
        *handle.lock().unwrap() = Some(live.clone());
        live.start(true).unwrap();
        buffer.clear();
        live.refresh().unwrap();
        assert!(buffer.contents().contains("replacement frame"));
        assert!(!buffer.contents().contains("original frame"));
        live.stop().unwrap();
    });
}

#[test]
fn test_live_replacing_renderable_drops_old_value_outside_slot_lock() {
    use rich_rust::renderables::Renderable;

    struct UpdateOnDrop(Arc<Mutex<Option<Live>>>);
    impl Renderable for UpdateOnDrop {
        fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
            vec![Segment::plain("old frame")]
        }
    }
    impl Drop for UpdateOnDrop {
        fn drop(&mut self) {
            if let Some(live) = self.0.lock().unwrap().take() {
                live.update(Text::new("destructor update"), false);
            }
        }
    }

    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        let handle = Arc::new(Mutex::new(None));
        let live = Live::with_options(console, lifecycle_options())
            .renderable(UpdateOnDrop(Arc::clone(&handle)));
        *handle.lock().unwrap() = Some(live.clone());
        live.update(Text::new("replacement"), false);
        live.start(true).unwrap();
        assert!(buffer.contents().contains("destructor update"));
        live.stop().unwrap();
    });
}

#[test]
fn named_layout_refresh_writes_only_the_requested_rectangle() {
    use rich_rust::renderables::Renderable;
    struct UnrelatedPane;
    impl Renderable for UnrelatedPane {
        fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
            panic!("partial refresh rendered an unrelated pane");
        }
    }
    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .width(8)
        .height(3)
        .force_terminal(true)
        .file(Box::new(buffer.clone()))
        .build();
    let mut right = Layout::new().name("right");
    right.split_column(vec![
        Layout::new().size(1),
        Layout::from_renderable(Text::new("old")).name("detail"),
    ]);
    let mut root = Layout::new();
    root.split_row(vec![
        Layout::from_renderable(UnrelatedPane).size(3),
        Layout::new().name("hidden").visible(false),
        right,
    ]);
    assert_eq!(
        root.refresh_screen(&console, "detail").unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
    console.set_alt_screen(true).unwrap();
    buffer.clear();
    root["detail"].update(Text::new("界"));
    assert_eq!(
        root.refresh_screen(&console, "detail").unwrap(),
        Region::new(3, 1, 5, 2)
    );
    assert_eq!(buffer.contents(), "\x1b[2;4H界   \x1b[3;4H     ");
    buffer.clear();
    for name in ["missing", "hidden"] {
        assert_eq!(
            root.refresh_screen(&console, name).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
    }
    assert!(buffer.contents().is_empty());
}

#[test]
fn named_layout_refresh_rejects_frame_from_retired_screen() {
    use rich_rust::renderables::Renderable;
    struct SwitchScreen;
    impl Renderable for SwitchScreen {
        fn render<'a>(&'a self, console: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
            console.set_alt_screen(false).unwrap();
            console.set_alt_screen(true).unwrap();
            vec![Segment::plain("stale")]
        }
    }
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let root = Layout::from_renderable(SwitchScreen).name("root");
    let live = Live::with_options(
        console.clone(),
        LiveOptions {
            screen: true,
            ..lifecycle_options()
        },
    );
    live.start(false).unwrap();
    buffer.clear();
    assert_eq!(
        root.refresh_screen(&console, "root").unwrap_err().kind(),
        std::io::ErrorKind::Interrupted
    );
    assert_eq!(buffer.contents(), "\x1b[?1049l\x1b[?1049h");
    live.stop().unwrap();
    assert_eq!(
        root.refresh_screen(&console, "root").unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
}

#[test]
fn test_live_worker_clone_drop_preserves_owner_and_final_drop_cleans_up() {
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let live =
        Live::with_options(console.clone(), lifecycle_options()).renderable(Text::new("initial"));
    live.start(true).unwrap();

    buffer.clear();
    let worker = live.clone();
    worker.update(Text::new("worker update"), true);
    drop(worker);
    assert!(!buffer.contents().contains("\x1b[?25h"));

    buffer.clear();
    live.update(Text::new("owner update"), true);
    assert!(buffer.contents().contains("owner update"));
    assert!(!buffer.contents().contains("\x1b[?25h"));
    drop(live);
    assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);

    buffer.clear();
    console.print_plain("ordinary");
    assert_eq!(buffer.contents(), "ordinary\n");
}

#[test]
fn test_live_simultaneous_last_clone_drops_stop_once() {
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let first = Live::with_options(console.clone(), lifecycle_options());
    first.start(false).unwrap();
    let second = first.clone();
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let handles: Vec<_> = [first, second]
        .into_iter()
        .map(|live| {
            let barrier = Arc::clone(&barrier);
            thread::spawn(move || {
                barrier.wait();
                drop(live);
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }

    assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
    buffer.clear();
    console.print_plain("ordinary");
    assert_eq!(buffer.contents(), "ordinary\n");
}

#[test]
fn nested_live_start_and_stop_update_the_visible_frame_without_another_tick() {
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    console.print_plain("preceding log");
    let root =
        Live::with_options(console.clone(), lifecycle_options()).renderable(Text::new("ROOT"));
    let child = Live::with_options(console, lifecycle_options())
        .renderable(Text::new("CHILD first\nCHILD second"));
    let assert_rows = |expected: &[&str]| {
        let mut terminal = common::fake_terminal::FakeTerminal::new(60, 8);
        terminal.write_str(&buffer.contents());
        for (row, expected) in expected.iter().enumerate() {
            assert_eq!(terminal.row_text(row).trim_end(), *expected);
        }
    };

    root.start(true).unwrap();
    let before = buffer.contents();
    child.start(false).unwrap();
    assert_eq!(
        buffer.contents(),
        before,
        "deferred starts must stay deferred"
    );
    child.stop().unwrap();
    child.start(true).unwrap();
    assert_rows(&["preceding log", "ROOT", "CHILD first", "CHILD second"]);
    assert_eq!(buffer.contents().matches("\x1b[?25l").count(), 1);

    child.stop().unwrap();
    assert_rows(&["preceding log", "ROOT", "", ""]);
    assert!(!buffer.contents().contains("\x1b[?25h"));
    root.stop().unwrap();
    assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
}

#[test]
fn nested_live_initial_redraw_failure_rolls_back_only_the_child_and_can_retry() {
    use std::sync::atomic::Ordering;

    let writer = FaultyLiveWriter::new();
    let console = writer.console();
    let root = Live::with_options(console.clone(), lifecycle_options())
        .renderable(Text::new("surviving root"));
    let child =
        Live::with_options(console, lifecycle_options()).renderable(Text::new("retryable child"));
    root.start(true).unwrap();
    writer.buffer.clear();
    writer.fail_write.store(true, Ordering::SeqCst);

    assert_eq!(
        child.start(true).unwrap_err().to_string(),
        "injected live write failure"
    );
    assert!(!child.is_started());
    assert!(root.is_started());
    assert!(!writer.buffer.contents().contains("\x1b[?25h"));
    root.refresh().unwrap();
    let output = writer.buffer.contents();
    assert!(output.contains("surviving root"));
    assert!(!output.contains("retryable child"));

    writer.buffer.clear();
    child.start(true).unwrap();
    assert!(child.is_started());
    let output = writer.buffer.contents();
    assert!(output.contains("surviving root\nretryable child"));
    assert!(!output.contains("\x1b[?25l"));
    child.stop().unwrap();
    root.stop().unwrap();
    assert_eq!(writer.buffer.contents().matches("\x1b[?25h").count(), 1);
}

#[test]
fn nested_live_stop_reports_redraw_errors_without_restoring_the_registration() {
    use std::sync::atomic::Ordering;

    let writer = FaultyLiveWriter::new();
    let console = writer.console();
    let root = Live::with_options(console.clone(), lifecycle_options())
        .renderable(Text::new("surviving root"));
    let child =
        Live::with_options(console, lifecycle_options()).renderable(Text::new("removed child"));
    root.start(false).unwrap();
    child.start(true).unwrap();
    writer.buffer.clear();
    writer.fail_write.store(true, Ordering::SeqCst);

    assert_eq!(
        child.stop().unwrap_err().to_string(),
        "injected live write failure"
    );
    assert!(!child.is_started());
    assert!(root.is_started());
    child.stop().unwrap();
    root.refresh().unwrap();
    let output = writer.buffer.contents();
    assert!(output.contains("surviving root"));
    assert!(!output.contains("removed child"));
    assert!(!output.contains("\x1b[?25h"));
    root.stop().unwrap();
}

#[test]
fn nested_live_lifecycle_changes_do_not_reenter_locked_parent_renderers() {
    for start_child in [true, false] {
        progress_callback_completes(move || {
            let buffer = SharedBuffer::new();
            let console = lifecycle_console(&buffer);
            console.print_plain("preceding log");
            let child = Live::with_options(console.clone(), lifecycle_options())
                .renderable(Text::new("CHILD"));
            let change = Arc::new(Mutex::new(false));
            let callback_change = Arc::clone(&change);
            let callback_child = child.clone();
            let root = Live::with_options(console, lifecycle_options()).get_renderable(move || {
                let mut change = callback_change.lock().unwrap();
                if *change {
                    if start_child {
                        callback_child.start(true).unwrap();
                    } else {
                        callback_child.stop().unwrap();
                    }
                    // Keep this real application lock across the lifecycle call.
                    // Reentering the root factory there would deadlock.
                    *change = false;
                }
                Box::new(Text::new("ROOT"))
            });
            root.start(true).unwrap();
            if !start_child {
                child.start(true).unwrap();
            }
            *change.lock().unwrap() = true;
            root.refresh().unwrap();

            let mut terminal = common::fake_terminal::FakeTerminal::new(60, 8);
            terminal.write_str(&buffer.contents());
            assert_eq!(terminal.row_text(0).trim_end(), "preceding log");
            assert_eq!(terminal.row_text(1).trim_end(), "ROOT");
            assert_eq!(
                terminal.row_text(2).trim_end(),
                if start_child { "CHILD" } else { "" }
            );
            assert_eq!(child.is_started(), start_child);
            child.stop().unwrap();
            root.stop().unwrap();
            assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
        });
    }
}

#[test]
fn live_renderer_can_stop_its_last_display_while_holding_application_state() {
    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        console.print_plain("preceding log");
        let stop = Arc::new(Mutex::new(false));
        let callback_stop = Arc::clone(&stop);
        let handle = Arc::new(Mutex::new(None::<Live>));
        let callback_handle = Arc::clone(&handle);
        let live =
            Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
                let mut stop = callback_stop.lock().unwrap();
                if *stop {
                    let live = callback_handle.lock().unwrap().take().unwrap();
                    live.stop().unwrap();
                    *stop = false;
                }
                Box::new(Text::new("last visible frame"))
            });
        *handle.lock().unwrap() = Some(live.clone());
        live.start(true).unwrap();
        *stop.lock().unwrap() = true;
        live.refresh().unwrap();
        assert!(!live.is_started());
        console.print_plain("after stop");

        let output = buffer.contents();
        assert_eq!(output.matches("\x1b[?25h").count(), 1);
        let mut terminal = common::fake_terminal::FakeTerminal::new(60, 8);
        terminal.write_str(&output);
        assert_eq!(terminal.row_text(0).trim_end(), "preceding log");
        assert_eq!(terminal.row_text(1).trim_end(), "last visible frame");
        assert_eq!(terminal.row_text(2).trim_end(), "after stop");
    });
}

#[test]
fn final_live_renderer_can_start_a_replacement_sharing_its_application_lock() {
    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        console.print_plain("preceding log");
        let replace = Arc::new(Mutex::new(false));
        let replacement_state = Arc::clone(&replace);
        let replacement =
            Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
                let state = replacement_state.lock().unwrap();
                assert!(
                    !*state,
                    "replacement renderer entered before the old one returned"
                );
                Box::new(Text::new("replacement frame"))
            });
        let callback_replacement = replacement.clone();
        let callback_replace = Arc::clone(&replace);
        let root = Live::with_options(console, lifecycle_options()).get_renderable(move || {
            let mut replace = callback_replace.lock().unwrap();
            if *replace {
                callback_replacement.start(true).unwrap();
                *replace = false;
            }
            Box::new(Text::new("retired frame"))
        });
        root.start(true).unwrap();
        *replace.lock().unwrap() = true;
        root.stop().unwrap();
        assert!(!root.is_started());
        assert!(replacement.is_started());

        let output = buffer.contents();
        assert!(!output.contains("\x1b[?25h"));
        let mut terminal = common::fake_terminal::FakeTerminal::new(60, 8);
        terminal.write_str(&output);
        assert_eq!(terminal.row_text(0).trim_end(), "preceding log");
        assert_eq!(terminal.row_text(1).trim_end(), "replacement frame");
        assert_eq!(terminal.row_text(2).trim_end(), "");
        replacement.stop().unwrap();
        assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
    });
}

#[test]
fn live_render_callback_can_refresh_an_independent_console_immediately() {
    progress_callback_completes(|| {
        let first_buffer = SharedBuffer::new();
        let second_buffer = SharedBuffer::new();
        let first_console = lifecycle_console(&first_buffer);
        let second_console = lifecycle_console(&second_buffer);
        let second = Live::with_options(second_console, lifecycle_options())
            .renderable(Text::new("independent frame"));
        let callback_second = second.clone();
        let callback_buffer = second_buffer.clone();
        let first =
            Live::with_options(first_console, lifecycle_options()).get_renderable(move || {
                callback_second.start(true).unwrap();
                assert!(callback_buffer.contents().contains("independent frame"));
                Box::new(Text::new("first frame"))
            });

        first.start(true).unwrap();
        assert!(first_buffer.contents().contains("first frame"));
        first.stop().unwrap();
        second.stop().unwrap();
    });
}

#[test]
fn failed_nested_live_start_preserves_a_restart_from_its_renderer() {
    use std::sync::atomic::{AtomicBool, Ordering};

    progress_callback_completes(|| {
        let writer = FaultyLiveWriter::new();
        let console = writer.console();
        let root = Live::with_options(console.clone(), lifecycle_options())
            .renderable(Text::new("surviving root"));
        let handle = Arc::new(Mutex::new(None::<Live>));
        let callback_handle = Arc::clone(&handle);
        let restart_once = AtomicBool::new(true);
        let fail_write = Arc::clone(&writer.fail_write);
        let child = Live::with_options(console, lifecycle_options()).get_renderable(move || {
            if restart_once.swap(false, Ordering::SeqCst) {
                let live = callback_handle.lock().unwrap().take().unwrap();
                live.stop().unwrap();
                live.start(false).unwrap();
                fail_write.store(true, Ordering::SeqCst);
            }
            Box::new(Text::new("restarted child"))
        });
        *handle.lock().unwrap() = Some(child.clone());
        root.start(false).unwrap();

        assert_eq!(
            child.start(true).unwrap_err().to_string(),
            "injected live write failure"
        );
        assert!(child.is_started());
        assert!(root.is_started());
        writer.buffer.clear();
        root.refresh().unwrap();
        let output = writer.buffer.contents();
        assert!(output.contains("surviving root\nrestarted child"));
        assert!(!output.contains("\x1b[?25h"));
        child.stop().unwrap();
        root.stop().unwrap();
        assert_eq!(writer.buffer.contents().matches("\x1b[?25h").count(), 1);
    });
}

#[test]
fn test_live_stopping_middle_registration_preserves_root_and_leaf() {
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let root =
        Live::with_options(console.clone(), lifecycle_options()).renderable(Text::new("ROOT"));
    let middle =
        Live::with_options(console.clone(), lifecycle_options()).renderable(Text::new("MIDDLE"));
    let leaf = Live::with_options(console, lifecycle_options()).renderable(Text::new("LEAF"));
    root.start(true).unwrap();
    middle.start(false).unwrap();
    leaf.start(false).unwrap();
    leaf.refresh().unwrap();

    buffer.clear();
    middle.stop().unwrap();
    let output = buffer.contents();
    assert!(output.contains("ROOT"));
    assert!(output.contains("LEAF"));
    assert!(!output.contains("MIDDLE"));
    assert!(!output.contains("\x1b[?25h"));

    buffer.clear();
    leaf.stop().unwrap();
    let output = buffer.contents();
    assert!(output.contains("ROOT"));
    assert!(!output.contains("LEAF"));
    root.stop().unwrap();
}

#[test]
fn test_live_root_can_stop_first_without_losing_children_or_resurrecting_content() {
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let root = Live::with_options(console.clone(), lifecycle_options())
        .renderable(Text::new("retired root"));
    let child = Live::with_options(console.clone(), lifecycle_options())
        .renderable(Text::new("active child"));
    root.start(true).unwrap();
    child.start(false).unwrap();

    buffer.clear();
    root.stop().unwrap();
    let output = buffer.contents();
    assert!(output.contains("active child"));
    assert!(!output.contains("retired root"));
    assert!(!output.contains("\x1b[?25h"));

    buffer.clear();
    child.stop().unwrap();
    let output = buffer.contents();
    assert_eq!(output.matches("active child").count(), 1);
    assert!(!output.contains("retired root"));
    assert_eq!(output.matches("\x1b[?25h").count(), 1);

    buffer.clear();
    console.print_plain("ordinary");
    assert_eq!(buffer.contents(), "ordinary\n");
}

#[test]
fn test_live_stopped_driver_can_register_again_while_child_runs() {
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let root =
        Live::with_options(console.clone(), lifecycle_options()).renderable(Text::new("ROOT"));
    let child = Live::with_options(console, lifecycle_options()).renderable(Text::new("CHILD"));
    root.start(false).unwrap();
    child.start(false).unwrap();
    root.stop().unwrap();
    root.start(false).unwrap();
    child.refresh().unwrap();
    let output = buffer.contents();
    assert!(output.contains("CHILD\nROOT"));
    assert_eq!(output.matches("\x1b[?25l").count(), 1);
    assert_eq!(output.matches("\x1b[?25h").count(), 0);

    root.stop().unwrap();
    child.stop().unwrap();
    assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
}

#[test]
fn test_live_root_screen_settings_last_until_final_child_stops() {
    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let root = Live::with_options(
        console.clone(),
        LiveOptions {
            screen: true,
            ..lifecycle_options()
        },
    )
    .renderable(Text::new("root"));
    let child = Live::with_options(console, lifecycle_options()).renderable(Text::new("child"));
    root.start(true).unwrap();
    child.start(false).unwrap();
    root.stop().unwrap();
    child.refresh().unwrap();
    assert_eq!(buffer.contents().matches("\x1b[?1049h").count(), 1);
    assert_eq!(buffer.contents().matches("\x1b[?1049l").count(), 0);
    assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 0);

    child.stop().unwrap();
    let output = buffer.contents();
    assert_eq!(output.matches("\x1b[?1049l").count(), 1);
    assert_eq!(output.matches("\x1b[?25h").count(), 1);
    assert!(
        output.ends_with("\x1b[?1049l"),
        "cleanup must not erase lines on the restored main screen"
    );
}

#[test]
fn test_live_retired_root_worker_can_stop_its_final_child() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let root = Live::with_options(
        console.clone(),
        LiveOptions {
            auto_refresh: true,
            refresh_per_second: 100.0,
            ..lifecycle_options()
        },
    )
    .renderable(Text::new("retired root"));
    let active_child = Arc::new(Mutex::new(None::<Live>));
    let callback_child = Arc::clone(&active_child);
    let armed = Arc::new(AtomicBool::new(false));
    let callback_armed = Arc::clone(&armed);
    let (done_tx, done_rx) = mpsc::channel();
    let child =
        Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
            if callback_armed.swap(false, Ordering::SeqCst) {
                let child = callback_child.lock().unwrap().take().unwrap();
                child.stop().unwrap();
                done_tx.send(()).unwrap();
                Box::new(Text::new("stale callback frame"))
            } else {
                Box::new(Text::new("final child"))
            }
        });
    *active_child.lock().unwrap() = Some(child.clone());
    root.start(false).unwrap();
    child.start(false).unwrap();
    root.stop().unwrap();
    let before_stop = buffer.contents().len();
    armed.store(true, Ordering::SeqCst);

    done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("refresh callback must stop without joining itself or holding the console writer");
    let complete_output = buffer.contents();
    let output = &complete_output[before_stop..];
    let mut terminal = common::fake_terminal::FakeTerminal::new(60, 8);
    terminal.write_str(&complete_output);
    assert_eq!(terminal.row_text(0).trim_end(), "final child");
    assert!(!output.contains("retired root"));
    assert!(!output.contains("stale callback frame"));
    assert_eq!(output.matches("\x1b[?25h").count(), 1);

    buffer.clear();
    console.print_plain("ordinary");
    assert_eq!(buffer.contents(), "ordinary\n");
}

#[test]
fn test_live_transient_dumb_terminal_stays_quiet_on_stop() {
    const CHILD_ENV: &str = "RICH_RUST_TEST_LIVE_DUMB_CHILD";
    if std::env::var_os(CHILD_ENV).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "test_live_transient_dumb_terminal_stays_quiet_on_stop",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .env("TERM", "dumb")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "dumb-terminal subprocess failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    assert!(console.is_terminal());
    assert!(!console.is_interactive());
    let live = Live::with_options(
        console,
        LiveOptions {
            transient: true,
            ..lifecycle_options()
        },
    )
    .renderable(Text::new("hidden transient content"));
    live.start(true).unwrap();
    live.refresh().unwrap();
    live.stop().unwrap();
    assert!(!buffer.contents().contains("hidden transient content"));
    assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
}

#[test]
fn test_live_callback_can_stop_during_ordinary_console_prints() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    for print_path in 0..5 {
        let buffer = SharedBuffer::new();
        let console = lifecycle_console(&buffer);
        let root = Live::with_options(console.clone(), lifecycle_options())
            .renderable(Text::new("retired root"));
        let active_child = Arc::new(Mutex::new(None::<Live>));
        let callback_child = Arc::clone(&active_child);
        let armed = Arc::new(AtomicBool::new(false));
        let callback_armed = Arc::clone(&armed);
        let child =
            Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
                if callback_armed.swap(false, Ordering::SeqCst) {
                    let child = callback_child.lock().unwrap().take().unwrap();
                    child.stop().unwrap();
                    Box::new(Text::new("stale callback frame"))
                } else {
                    Box::new(Text::new("final child"))
                }
            });
        *active_child.lock().unwrap() = Some(child.clone());
        root.start(false).unwrap();
        child.start(false).unwrap();
        root.stop().unwrap();
        let before_stop = buffer.contents().len();
        armed.store(true, Ordering::SeqCst);

        let printing_console = Arc::clone(&console);
        let (done_tx, done_rx) = mpsc::channel();
        let printer = thread::spawn(move || {
            match print_path {
                0 => printing_console.print_plain("ordinary"),
                1 => printing_console.print_text(&Text::new("ordinary")),
                2 => printing_console.print_segments(&[Segment::plain("ordinary\n")]),
                3 => printing_console.print_renderable(&Text::new("ordinary")),
                _ => printing_console.log("ordinary", LogLevel::Info),
            }
            done_tx.send(()).unwrap();
        });
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("ordinary console printing must allow its Live callback to stop");
        printer.join().unwrap();

        let complete_output = buffer.contents();
        let output = &complete_output[before_stop..];
        assert_eq!(output.matches("ordinary").count(), 1);
        let mut terminal = common::fake_terminal::FakeTerminal::new(60, 8);
        terminal.write_str(&complete_output);
        assert_eq!(terminal.row_text(0).trim_end(), "final child");
        assert!(terminal.row_text(1).contains("ordinary"));
        assert!(!output.contains("retired root"));
        assert!(!output.contains("stale callback frame"));
        assert_eq!(output.matches("\x1b[?25h").count(), 1);
        buffer.clear();
        console.print_plain("after");
        assert_eq!(buffer.contents(), "after\n");
    }
}

#[test]
fn test_live_final_frame_keeps_logs_printed_during_final_render() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;

    const CHILD_ENV: &str = "RICH_RUST_TEST_LIVE_FINAL_FRAME_CHILD";
    if std::env::var_os(CHILD_ENV).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "test_live_final_frame_keeps_logs_printed_during_final_render",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .env("TERM", "xterm-256color")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "final-frame subprocess failed:\n{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }

    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let block_final = Arc::new(AtomicBool::new(false));
    let callback_block = Arc::clone(&block_final);
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(Some(release_rx));
    let live = Live::with_options(console.clone(), lifecycle_options()).get_renderable(move || {
        if callback_block.swap(false, Ordering::SeqCst) {
            entered_tx.send(()).unwrap();
            release_rx
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .recv_timeout(Duration::from_secs(2))
                .expect("the test must release final rendering");
            Box::new(Text::new("final child"))
        } else {
            Box::new(Text::new("active line"))
        }
    });
    live.start(true).unwrap();
    block_final.store(true, Ordering::SeqCst);
    let stopping = live.clone();
    let stopper = thread::spawn(move || stopping.stop().unwrap());
    entered_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("stop must enter final rendering");
    console.print_plain("log during stop");
    release_tx.send(()).unwrap();
    stopper.join().unwrap();

    let mut terminal = common::fake_terminal::FakeTerminal::new(60, 8);
    terminal.write_str(&buffer.contents());
    assert_eq!(terminal.row_text(0).trim_end(), "log during stop");
    assert_eq!(terminal.row_text(1).trim_end(), "final child");
    assert!(!terminal.screen_text().contains("active line"));
    assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
}

#[test]
fn test_live_registration_during_final_render_keeps_session_running() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let buffer = SharedBuffer::new();
    let console = lifecycle_console(&buffer);
    let child =
        Live::with_options(console.clone(), lifecycle_options()).renderable(Text::new("new child"));
    let callback_child = child.clone();
    let start_child = AtomicBool::new(true);
    let root = Live::with_options(console, lifecycle_options()).get_renderable(move || {
        if start_child.swap(false, Ordering::SeqCst) {
            callback_child.start(false).unwrap();
        }
        Box::new(Text::new("retired root"))
    });
    root.start(false).unwrap();
    root.stop().unwrap();
    child.refresh().unwrap();
    let output = buffer.contents();
    assert!(output.contains("new child"));
    assert!(!output.contains("retired root"));
    assert!(!output.contains("\x1b[?25h"));
    child.stop().unwrap();
    assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
}

#[test]
fn test_live_pipe_defers_frames_and_records_latest_final_snapshot_once() {
    for final_content in ["final", "final\n", "final\n\n", "", "\n", "one\ntwo\nthree"] {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(false)
            .width(60)
            .height(1)
            .record(true)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let live = Live::with_options(console.clone(), lifecycle_options())
            .renderable(Text::new("initial"));
        live.start(true).unwrap();
        live.update(Text::new("intermediate"), true);
        live.refresh().unwrap();
        assert_eq!(buffer.contents(), "");

        console.print_plain("log");
        assert_eq!(buffer.contents(), "log\n");
        live.update(
            Text::styled(
                final_content,
                Style::new().bold().link("https://example.com/final"),
            ),
            false,
        );
        live.stop().unwrap();
        let expected = format!("log\n{final_content}");
        assert_eq!(buffer.contents(), expected);
        assert_eq!(console.export_recorded_text(false, false), expected);
        if final_content.contains("final") {
            let styled = console.export_recorded_text(false, true);
            assert!(styled.contains("https://example.com/final"));
            assert!(styled.contains("\x1b[1m"));
        }
        live.stop().unwrap();
        drop(live);
        assert_eq!(buffer.contents(), expected);
        assert_eq!(console.export_recorded_text(false, false), expected);
    }
}

#[test]
fn test_live_pipe_transient_and_screen_sessions_only_emit_logs() {
    for screen in [false, true] {
        let buffer = SharedBuffer::new();
        let console = pipe_console(buffer.clone());
        let live = Live::with_options(
            console.clone(),
            LiveOptions {
                screen,
                transient: true,
                auto_refresh: true,
                ..lifecycle_options()
            },
        )
        .get_renderable(|| panic!("transient pipe output must not prepare a frame"));
        live.start(true).unwrap();
        live.refresh().unwrap();
        console.print_plain("log");
        live.stop().unwrap();
        live.stop().unwrap();
        drop(live);
        assert_eq!(buffer.contents(), "log\n");
    }
}

#[test]
fn test_live_pipe_nested_handles_keep_driver_policy_and_final_owner() {
    for transient in [false, true] {
        for root_stops_first in [false, true] {
            let buffer = SharedBuffer::new();
            let console = pipe_console(buffer.clone());
            let root = Live::with_options(
                console.clone(),
                LiveOptions {
                    transient,
                    ..lifecycle_options()
                },
            )
            .renderable(Text::new("root"));
            let child = Live::with_options(
                console.clone(),
                LiveOptions {
                    transient: !transient,
                    ..lifecycle_options()
                },
            )
            .renderable(Text::new("child"));
            root.start(true).unwrap();
            child.start(true).unwrap();
            console.print_plain("log");
            let (first, last) = if root_stops_first {
                (&root, &child)
            } else {
                (&child, &root)
            };
            first.stop().unwrap();
            assert_eq!(buffer.contents(), "log\n");
            last.update(Text::new("last active"), false);
            last.stop().unwrap();
            let expected = if transient {
                "log\n"
            } else {
                "log\nlast active"
            };
            assert_eq!(buffer.contents(), expected);

            buffer.clear();
            let replacement = Live::with_options(console, lifecycle_options())
                .renderable(Text::new("replacement"));
            replacement.start(true).unwrap();
            replacement.stop().unwrap();
            assert_eq!(buffer.contents(), "replacement");
        }
    }
}

#[test]
fn test_live_pipe_final_callback_can_start_replacement_without_stale_output() {
    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let console = pipe_console(buffer.clone());
        let replacement = Live::with_options(console.clone(), lifecycle_options())
            .renderable(Text::new("replacement"));
        let callback_replacement = replacement.clone();
        let root = Live::with_options(console, lifecycle_options()).get_renderable(move || {
            callback_replacement.start(true).unwrap();
            Box::new(Text::new("retired root"))
        });
        root.start(true).unwrap();
        root.stop().unwrap();
        assert_eq!(buffer.contents(), "");
        replacement.update(Text::new("latest replacement"), false);
        replacement.stop().unwrap();
        assert_eq!(buffer.contents(), "latest replacement");
    });
}

#[test]
fn test_live_pipe_final_renderer_panic_releases_session() {
    let buffer = SharedBuffer::new();
    let console = pipe_console(buffer.clone());
    let live = Live::with_options(console.clone(), lifecycle_options())
        .get_renderable(|| std::panic::panic_any(71_u64));
    live.start(true).unwrap();
    let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| live.stop()))
        .expect_err("stopping must propagate the final renderer's panic");
    assert_eq!(payload.downcast_ref::<u64>(), Some(&71));
    live.stop().unwrap();
    console.print_plain("after panic");
    let replacement =
        Live::with_options(console, lifecycle_options()).renderable(Text::new("replacement"));
    replacement.start(true).unwrap();
    replacement.stop().unwrap();
    assert_eq!(buffer.contents(), "after panic\nreplacement");
}

#[test]
fn test_live_pipe_final_output_errors_are_reported_without_replay() {
    use std::sync::atomic::Ordering;

    for fail_flush in [false, true] {
        let writer = FaultyLiveWriter::new();
        writer.fail_write.store(!fail_flush, Ordering::SeqCst);
        writer
            .fail_flush
            .store(usize::from(fail_flush), Ordering::SeqCst);
        let live = Live::with_options(pipe_console(writer.clone()), lifecycle_options())
            .renderable(Text::new("first snapshot"));
        live.start(true).unwrap();
        live.refresh().unwrap();
        assert_eq!(writer.flushes.load(Ordering::SeqCst), 0);
        let error = live.stop().unwrap_err();
        assert_eq!(
            error.to_string(),
            if fail_flush {
                "injected live flush failure"
            } else {
                "injected live write failure"
            }
        );
        let first = if fail_flush { "first snapshot" } else { "" };
        assert_eq!(writer.buffer.contents(), first);
        live.stop().unwrap();
        assert_eq!(writer.buffer.contents(), first);

        live.update(Text::new("recovered"), false);
        live.start(true).unwrap();
        live.stop().unwrap();
        assert_eq!(writer.buffer.contents(), format!("{first}recovered"));
    }
}

#[test]
fn test_progress_pipe_final_output_errors_are_reported_without_replay() {
    use std::sync::atomic::Ordering;

    for fail_flush in [false, true] {
        let writer = FaultyLiveWriter::new();
        writer.fail_write.store(!fail_flush, Ordering::SeqCst);
        writer
            .fail_flush
            .store(usize::from(fail_flush), Ordering::SeqCst);
        let progress = Progress::with_options(pipe_console(writer.clone()), lifecycle_options());
        progress.set_columns(vec![Arc::new(|_: &TaskSnapshot| Text::new("snapshot"))]);
        progress.add_task("job", Some(1));
        progress.start().unwrap();
        progress.refresh().unwrap();
        assert_eq!(writer.flushes.load(Ordering::SeqCst), 0);
        let error = progress.stop().unwrap_err();
        assert_eq!(
            error.to_string(),
            if fail_flush {
                "injected live flush failure"
            } else {
                "injected live write failure"
            }
        );
        assert!(!progress.is_started());
        let first = writer.buffer.contents();
        assert_eq!(first.matches("snapshot").count(), usize::from(fail_flush));
        progress.stop().unwrap();
        assert_eq!(writer.buffer.contents(), first);

        progress.start().unwrap();
        progress.stop().unwrap();
        assert_eq!(
            writer.buffer.contents().matches("snapshot").count(),
            usize::from(fail_flush) + 1
        );
    }
}

#[test]
fn test_progress_pipe_emits_one_final_snapshot_and_no_refresh_flood() {
    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(false)
        .width(60)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();
    let progress = Progress::new(console.clone());
    let first = progress.add_task("download", Some(20));
    let hidden = progress.add_task("hidden", Some(3));
    progress.set_visible(hidden, false).unwrap();
    progress.start().unwrap();
    for _ in 0..20 {
        progress.advance(first, 1).unwrap();
        progress.refresh().unwrap();
    }
    assert_eq!(buffer.contents(), "");
    console.print_plain("unrelated output");
    assert!(!buffer.contents().contains("download"));
    progress.stop().unwrap();
    let output = buffer.contents();
    assert_eq!(output.matches("download").count(), 1);
    assert!(output.contains("20/20 100%"));
    assert!(!output.contains("hidden"));
    assert!(!output.contains('\u{1b}'));
    progress.stop().unwrap();
    drop(progress);
    assert_eq!(
        buffer.contents(),
        output,
        "stop and final drop must be idempotent"
    );
}

#[test]
fn test_progress_pipe_final_column_can_reenter_stop() {
    progress_callback_completes(|| {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(false)
            .width(60)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let progress = Arc::new(Progress::with_options(console, lifecycle_options()));
        let callback_progress = Arc::downgrade(&progress);
        progress.set_columns(vec![Arc::new(move |_: &TaskSnapshot| {
            let handle = callback_progress.upgrade().unwrap();
            assert!(!handle.is_started());
            handle.stop().unwrap();
            handle.refresh().unwrap();
            Text::new("completed work")
        })]);
        progress.add_task("job", Some(1));
        progress.start().unwrap();
        assert!(buffer.contents().is_empty());
        progress.stop().unwrap();
        assert!(!progress.is_started());
        let output = buffer.contents();
        assert_eq!(output.matches("completed work").count(), 1);
        assert!(!output.contains('\x1b'));
        progress.stop().unwrap();
        let ownership = Arc::downgrade(&progress);
        drop(progress);
        assert!(ownership.upgrade().is_none());
        assert_eq!(buffer.contents(), output);
    });
}

#[test]
#[serial_test::serial]
fn test_progress_render_columns_can_refresh_and_stop_the_display() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    progress_callback_completes(|| {
        for stop_initial in [true, false] {
            let buffer = SharedBuffer::new();
            let console = lifecycle_console(&buffer);
            assert!(console.is_interactive());
            let progress = Arc::new(Progress::with_options(console.clone(), lifecycle_options()));
            let callback_progress = Arc::downgrade(&progress);
            let stop_next = Arc::new(AtomicBool::new(stop_initial));
            let callback_stop = Arc::clone(&stop_next);
            let calls = Arc::new(AtomicUsize::new(0));
            let callback_calls = Arc::clone(&calls);
            progress.set_columns(vec![Arc::new(move |_: &TaskSnapshot| {
                callback_calls.fetch_add(1, Ordering::SeqCst);
                let handle = callback_progress.upgrade().unwrap();
                handle.refresh().unwrap();
                if callback_stop.swap(false, Ordering::SeqCst) {
                    assert!(handle.is_started());
                    handle.stop().unwrap();
                }
                Text::new("final work")
            })]);
            progress.add_task("job", Some(1));
            progress.start().unwrap();
            if !stop_initial {
                stop_next.store(true, Ordering::SeqCst);
                progress.refresh().unwrap();
            }
            assert!(!progress.is_started());
            assert_eq!(
                calls.load(Ordering::SeqCst),
                if stop_initial { 2 } else { 3 }
            );
            assert!(buffer.contents().contains("final work"));
            assert_eq!(buffer.contents().matches("\x1b[?25l").count(), 1);
            assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
            let ownership = Arc::downgrade(&progress);
            drop(progress);
            assert!(ownership.upgrade().is_none());
            buffer.clear();
            console.print_plain("after");
            assert_eq!(buffer.contents(), "after\n");
        }
    });
}

#[test]
#[serial_test::serial]
fn test_progress_final_column_restart_survives_outer_stop() {
    use std::sync::atomic::{AtomicBool, Ordering};

    progress_callback_completes(|| {
        for interactive in [false, true] {
            let buffer = SharedBuffer::new();
            let console = Console::builder()
                .force_terminal(interactive)
                .width(60)
                .file(Box::new(buffer.clone()))
                .build()
                .shared();
            let progress = Arc::new(Progress::with_options(console.clone(), lifecycle_options()));
            let callback_progress = Arc::downgrade(&progress);
            let restart_once = AtomicBool::new(true);
            progress.set_columns(vec![Arc::new(move |_: &TaskSnapshot| {
                let handle = callback_progress.upgrade().unwrap();
                if !handle.is_started() && restart_once.swap(false, Ordering::SeqCst) {
                    handle.start().unwrap();
                    handle.refresh().unwrap();
                }
                Text::new("restartable work")
            })]);
            progress.add_task("job", Some(1));
            progress.start().unwrap();
            progress.stop().unwrap();
            assert!(progress.is_started(), "the final column's restart was lost");
            if interactive {
                assert_eq!(buffer.contents().matches("\x1b[?25l").count(), 2);
                assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 1);
            } else {
                assert_eq!(buffer.contents().matches("restartable work").count(), 1);
            }
            progress.stop().unwrap();
            assert!(!progress.is_started());
            if interactive {
                assert_eq!(buffer.contents().matches("\x1b[?25h").count(), 2);
            } else {
                assert_eq!(buffer.contents().matches("restartable work").count(), 2);
            }
            let ownership = Arc::downgrade(&progress);
            drop(progress);
            assert!(ownership.upgrade().is_none());
            buffer.clear();
            console.print_plain("after");
            assert_eq!(buffer.contents(), "after\n");
        }
    });
}

#[test]
fn test_progress_custom_columns_follow_live_reconfiguration_and_pipe_completion() {
    for interactive in [false, true] {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(interactive)
            .width(60)
            .file(Box::new(buffer.clone()))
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
        )
        .with_columns(vec![
            Arc::new(DescriptionColumn),
            Arc::new(TaskFieldColumn::new("phase")),
        ]);
        let id = progress.add_task("transfer", Some(3));
        progress.set_field(id, "phase", "queued").unwrap();
        progress.start().unwrap();
        if interactive {
            assert!(buffer.contents().contains("queued"));
        } else {
            assert!(buffer.contents().is_empty());
        }
        progress.set_columns(vec![
            Arc::new(DescriptionColumn),
            Arc::new(MofNCompleteColumn),
            Arc::new(TaskFieldColumn::new("phase")),
        ]);
        let worker = progress.clone();
        worker.set_field(id, "phase", "complete").unwrap();
        let mut writer = worker.wrap_write(Vec::new(), id).unwrap();
        writer.write_all(b"abc").unwrap();
        assert_eq!(writer.get_ref(), b"abc");
        drop(writer);
        drop(worker);
        buffer.clear();
        progress.refresh().unwrap();
        if interactive {
            let output = buffer.contents();
            assert!(
                output.contains("3/3") && output.contains("complete"),
                "{output:?}"
            );
            assert!(!output.contains("queued"));
        } else {
            assert!(
                buffer.contents().is_empty(),
                "pipes must not emit refresh output"
            );
        }
        progress.stop().unwrap();
        let output = buffer.contents();
        if !interactive {
            assert_eq!(output.matches("transfer").count(), 1);
            assert!(
                output.contains("3/3") && output.contains("complete"),
                "{output:?}"
            );
            assert!(!output.contains('\u{1b}'));
        }
        progress.stop().unwrap();
        drop(progress);
        assert_eq!(
            buffer.contents(),
            output,
            "custom final output must be emitted once"
        );
    }
}

#[test]
fn test_progress_clone_drop_keeps_display_and_final_drop_restores_cursor() {
    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .width(60)
        .file(Box::new(buffer.clone()))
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
    let id = progress.add_task("worker", Some(10));
    progress.start().unwrap();
    let worker = progress.clone();
    worker.advance(id, 4).unwrap();
    drop(worker);
    assert!(progress.is_started());
    assert!(
        !buffer.contents().contains("\x1b[?25h"),
        "worker clone stopped shared display"
    );
    progress.update(id, 10).unwrap();
    progress.refresh().unwrap();
    let output = buffer.contents();
    assert!(
        AnsiParser::strip_ansi(&output).contains("10/10 100%"),
        "completed task was not rendered: {output:?}"
    );
    drop(progress);
    assert!(
        buffer.contents().contains("\x1b[?25h"),
        "final owner must restore cursor"
    );
}

#[test]
fn test_progress_transient_pipe_and_restart() {
    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();
    let progress = Progress::with_options(
        console,
        LiveOptions {
            transient: true,
            ..LiveOptions::default()
        },
    );
    let id = progress.add_task("quiet", Some(2));
    progress.start().unwrap();
    progress.advance(id, 1).unwrap();
    progress.stop().unwrap();
    progress.start().unwrap();
    progress.advance(id, 1).unwrap();
    progress.stop().unwrap();
    assert!(progress.finished());
    assert_eq!(buffer.contents(), "");
}

#[test]
fn test_progress_auto_refresh_observes_worker_updates() {
    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .width(60)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();
    let progress = Progress::with_options(
        console,
        LiveOptions {
            refresh_per_second: 50.0,
            redirect_stdout: false,
            redirect_stderr: false,
            ..LiveOptions::default()
        },
    );
    let id = progress.add_task("background", Some(10));
    progress.start().unwrap();
    progress.update(id, 7).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while !AnsiParser::strip_ansi(&buffer.contents()).contains("7/10  70%")
        && std::time::Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(10));
    }
    let output = buffer.contents();
    progress.stop().unwrap();
    assert!(
        AnsiParser::strip_ansi(&output).contains("7/10  70%"),
        "auto-refresh did not observe task updates: {output:?}"
    );
}

// =============================================================================
// Start/Stop/Refresh Cycle Tests
// =============================================================================

#[test]
fn test_live_start_stop_cycle() {
    init_test_logging();
    log_test_context("test_live_start_stop_cycle", "Basic start/stop lifecycle");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    let options = LiveOptions {
        auto_refresh: false,
        transient: false,
        ..Default::default()
    };

    {
        let _setup = test_phase("create_live");
        tracing::debug!("Creating Live instance with auto_refresh=false");
    }

    let live = Live::with_options(console.clone(), options).renderable(Text::new("Hello Live"));

    {
        let _start = test_phase("start");
        tracing::debug!(state = "starting", "Transitioning to started state");
        live.start(true).expect("start should succeed");
        tracing::debug!(state = "started", "Live display started");
    }

    {
        let _verify = test_phase("verify_output");
        let output = buffer.contents();
        tracing::debug!(output_len = output.len(), "Checking output after start");
        assert!(
            output.contains("Hello Live"),
            "Output should contain renderable text"
        );
    }

    {
        let _stop = test_phase("stop");
        tracing::debug!(state = "stopping", "Transitioning to stopped state");
        live.stop().expect("stop should succeed");
        tracing::debug!(state = "stopped", "Live display stopped");
    }

    tracing::info!("Start/stop cycle completed successfully");
}

#[test]
fn test_live_multiple_refresh_cycles() {
    init_test_logging();
    log_test_context(
        "test_live_multiple_refresh_cycles",
        "Multiple manual refreshes",
    );

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    let options = LiveOptions {
        auto_refresh: false,
        transient: false,
        ..Default::default()
    };

    let live = Live::with_options(console.clone(), options).renderable(Text::new("Initial"));
    live.start(true).expect("start");

    {
        let _refresh = test_phase("manual_refreshes");

        for i in 1..=5 {
            tracing::debug!(refresh_count = i, "Manual refresh");
            live.refresh().expect("refresh should succeed");
            let output = buffer.contents();
            tracing::debug!(
                output_len = output.len(),
                refresh = i,
                "Output after refresh"
            );
        }
    }

    live.stop().expect("stop");
    tracing::info!("Multiple refresh cycles completed");
}

#[test]
fn test_live_update_renderable() {
    init_test_logging();
    log_test_context("test_live_update_renderable", "Updating renderable content");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    let options = LiveOptions {
        auto_refresh: false,
        transient: false,
        ..Default::default()
    };

    let live = Live::with_options(console.clone(), options).renderable(Text::new("Version 1"));
    live.start(true).expect("start");

    {
        let _update = test_phase("update_content");

        // Check initial content
        let output = buffer.contents();
        assert!(
            output.contains("Version 1"),
            "Initial content should be present"
        );
        tracing::debug!("Initial content verified");

        // Update to new content
        tracing::debug!(new_content = "Version 2", "Updating renderable");
        live.update(Text::new("Version 2"), true);

        let output = buffer.contents();
        assert!(
            output.contains("Version 2"),
            "Updated content should be present"
        );
        tracing::debug!("Updated content verified");
    }

    live.stop().expect("stop");
}

// =============================================================================
// Transient vs Persistent Rendering Tests
// =============================================================================

#[test]
fn test_live_transient_mode() {
    init_test_logging();
    log_test_context("test_live_transient_mode", "Transient rendering behavior");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    let options = LiveOptions {
        auto_refresh: false,
        transient: true,
        ..Default::default()
    };

    {
        let _transient = test_phase("transient_mode");
        tracing::debug!(transient = true, "Creating Live with transient mode");

        let live = Live::with_options(console.clone(), options).renderable(Text::new("Transient"));
        live.start(true).expect("start");

        let output_during = buffer.contents();
        tracing::debug!(output_len = output_during.len(), "Output during Live");

        live.stop().expect("stop");

        let output_after = buffer.contents();
        tracing::debug!(
            output_len_after = output_after.len(),
            "Output after stop (transient should clear)"
        );
    }

    tracing::info!("Transient mode test completed");
}

#[test]
fn test_live_persistent_mode() {
    init_test_logging();
    log_test_context("test_live_persistent_mode", "Persistent rendering behavior");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    let options = LiveOptions {
        auto_refresh: false,
        transient: false,
        ..Default::default()
    };

    {
        let _persistent = test_phase("persistent_mode");
        tracing::debug!(transient = false, "Creating Live with persistent mode");

        let live = Live::with_options(console.clone(), options).renderable(Text::new("Persistent"));
        live.start(true).expect("start");
        live.stop().expect("stop");

        let output = buffer.contents();
        tracing::debug!(output_len = output.len(), "Output after stop");
        assert!(
            output.contains("Persistent"),
            "Persistent content should remain"
        );
    }

    tracing::info!("Persistent mode test completed");
}

// =============================================================================
// Auto-Refresh Tests
// =============================================================================

#[test]
fn test_live_auto_refresh_default_rate() {
    init_test_logging();
    log_test_context(
        "test_live_auto_refresh_default_rate",
        "Auto-refresh at default 4Hz",
    );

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
        refresh_per_second: 4.0,
        transient: false,
        ..Default::default()
    };

    {
        let _auto = test_phase("auto_refresh");
        tracing::debug!(refresh_per_second = 4.0, "Starting auto-refresh test");

        let live = Live::with_options(console.clone(), options).get_renderable(move || {
            let mut count = counter_clone.lock().unwrap();
            *count += 1;
            tracing::trace!(count = *count, "Renderable callback invoked");
            Box::new(Text::new(format!("Count: {}", *count)))
        });

        live.start(true).expect("start");

        // Wait for auto-refresh to fire a few times
        tracing::debug!("Waiting for auto-refresh cycles...");
        thread::sleep(Duration::from_millis(600));

        live.stop().expect("stop");

        let final_count = *counter.lock().unwrap();
        tracing::info!(final_count = final_count, "Auto-refresh completed");

        // Should have refreshed at least twice in 600ms at 4Hz
        assert!(
            final_count >= 2,
            "Expected at least 2 refreshes, got {}",
            final_count
        );
    }
}

#[test]
fn test_live_auto_refresh_high_rate() {
    init_test_logging();
    log_test_context("test_live_auto_refresh_high_rate", "Auto-refresh at 10Hz");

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
        refresh_per_second: 10.0,
        transient: false,
        ..Default::default()
    };

    {
        let _high_rate = test_phase("high_rate_refresh");
        tracing::debug!(refresh_per_second = 10.0, "Testing high refresh rate");

        let live = Live::with_options(console.clone(), options).get_renderable(move || {
            let mut count = counter_clone.lock().unwrap();
            *count += 1;
            Box::new(Text::new(format!("High rate: {}", *count)))
        });

        live.start(true).expect("start");
        thread::sleep(Duration::from_millis(500));
        live.stop().expect("stop");

        let final_count = *counter.lock().unwrap();
        tracing::info!(
            final_count = final_count,
            refresh_rate = 10.0,
            "High rate test completed"
        );

        // At 10Hz over 500ms, should have at least 4 refreshes
        assert!(
            final_count >= 4,
            "Expected at least 4 refreshes at 10Hz, got {}",
            final_count
        );
    }
}

#[test]
fn test_live_auto_refresh_disabled() {
    init_test_logging();
    log_test_context("test_live_auto_refresh_disabled", "Auto-refresh disabled");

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
        auto_refresh: false,
        transient: false,
        ..Default::default()
    };

    {
        let _disabled = test_phase("disabled_refresh");
        tracing::debug!(auto_refresh = false, "Testing with auto-refresh disabled");

        let live = Live::with_options(console.clone(), options).get_renderable(move || {
            let mut count = counter_clone.lock().unwrap();
            *count += 1;
            Box::new(Text::new(format!("Manual only: {}", *count)))
        });

        live.start(true).expect("start");
        let count_after_start = *counter.lock().unwrap();

        thread::sleep(Duration::from_millis(300));

        let count_after_wait = *counter.lock().unwrap();
        live.stop().expect("stop");

        tracing::info!(
            count_after_start = count_after_start,
            count_after_wait = count_after_wait,
            "Disabled auto-refresh test completed"
        );

        // Count should not increase without manual refresh
        assert_eq!(
            count_after_start, count_after_wait,
            "Count should not change without auto-refresh"
        );
    }
}

// =============================================================================
// Context Manager (Scoped) Usage Tests
// =============================================================================

#[test]
fn test_live_drop_cleanup() {
    init_test_logging();
    log_test_context("test_live_drop_cleanup", "RAII cleanup on drop");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _scope = test_phase("scoped_live");
        tracing::debug!("Creating scoped Live");

        let options = LiveOptions {
            auto_refresh: false,
            transient: false,
            ..Default::default()
        };

        {
            let live = Live::with_options(console.clone(), options).renderable(Text::new("Scoped"));
            live.start(true).expect("start");
            tracing::debug!(state = "active", "Live is active in scope");
            // Live will be dropped here, triggering cleanup
        }

        tracing::debug!(state = "dropped", "Live has been dropped");
    }

    // Verify cursor is restored (cursor show sequence appears in output if broken)
    let output = buffer.contents();
    tracing::info!(output_len = output.len(), "Scoped test completed");
}

#[test]
fn test_live_explicit_stop_before_drop() {
    init_test_logging();
    log_test_context(
        "test_live_explicit_stop_before_drop",
        "Explicit stop before drop",
    );

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _explicit = test_phase("explicit_stop");

        let options = LiveOptions {
            auto_refresh: false,
            transient: false,
            ..Default::default()
        };

        let live = Live::with_options(console.clone(), options).renderable(Text::new("Explicit"));
        live.start(true).expect("start");

        tracing::debug!("Calling explicit stop");
        live.stop().expect("explicit stop");
        tracing::debug!("Explicit stop completed");

        // Double stop should be safe
        tracing::debug!("Calling stop again (should be no-op)");
        live.stop().expect("second stop should be no-op");
    }

    tracing::info!("Explicit stop test completed");
}

// =============================================================================
// Stdout/Stderr Redirection Tests
// =============================================================================

#[test]
fn test_live_stdout_proxy() {
    init_test_logging();
    log_test_context("test_live_stdout_proxy", "Stdout proxy writer");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _proxy = test_phase("stdout_proxy");

        let live = Live::new(console.clone());
        let mut writer = live.stdout_proxy();

        tracing::debug!("Writing through stdout proxy");
        writer.write_all(b"Proxied stdout output").expect("write");
        writer.flush().expect("flush");

        let output = buffer.contents();
        tracing::debug!(output_len = output.len(), "Checking proxied output");
        assert!(
            output.contains("Proxied stdout output"),
            "Proxy output should appear"
        );
    }

    tracing::info!("Stdout proxy test completed");
}

#[test]
fn test_live_stderr_proxy() {
    init_test_logging();
    log_test_context("test_live_stderr_proxy", "Stderr proxy writer");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _proxy = test_phase("stderr_proxy");

        let live = Live::new(console.clone());
        let mut writer = live.stderr_proxy();

        tracing::debug!("Writing through stderr proxy");
        writer.write_all(b"Proxied stderr output").expect("write");
        writer.flush().expect("flush");

        let output = buffer.contents();
        assert!(
            output.contains("Proxied stderr output"),
            "Stderr proxy output should appear"
        );
    }

    tracing::info!("Stderr proxy test completed");
}

#[test]
fn test_live_proxies_propagate_complete_line_write_errors() {
    use std::sync::atomic::Ordering;

    let output = FaultyLiveWriter::new();
    let live = Live::with_options(output.console(), lifecycle_options());
    for mut proxy in [live.stdout_proxy(), live.stderr_proxy()] {
        proxy.write_all(b"buffered ").unwrap();
        output.fail_write.store(true, Ordering::SeqCst);
        let error = proxy.write_all(b"line\n").unwrap_err();
        assert_eq!(error.to_string(), "injected live write failure");
        assert!(output.buffer.contents().is_empty());

        // A failed batch must not be replayed by a later flush or write.
        proxy.flush().unwrap();
        proxy.write_all(b"recovered\n").unwrap();
        assert_eq!(output.buffer.contents(), "recovered\n");
        output.buffer.clear();

        output.fail_write.store(true, Ordering::SeqCst);
        assert_eq!(
            writeln!(proxy, "formatted {}", 7).unwrap_err().to_string(),
            "injected live write failure"
        );
        proxy.flush().unwrap();
        assert!(output.buffer.contents().is_empty());
    }
}

#[test]
fn test_live_proxy_direct_write_failure_preserves_source_byte_accounting() {
    struct PartialFailureWriter {
        buffer: SharedBuffer,
        bytes_before_failure: Option<usize>,
    }

    impl Write for PartialFailureWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            match self.bytes_before_failure {
                Some(0) => {
                    self.bytes_before_failure = None;
                    Err(std::io::Error::new(
                        std::io::ErrorKind::WouldBlock,
                        "injected failure after partial output",
                    ))
                }
                Some(remaining) => {
                    let written = bytes.len().min(remaining);
                    self.bytes_before_failure = Some(remaining - written);
                    self.buffer.write(&bytes[..written])
                }
                None => self.buffer.write(bytes),
            }
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.buffer.flush()
        }
    }

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(false)
        .width(40)
        .file(Box::new(PartialFailureWriter {
            buffer: buffer.clone(),
            bytes_before_failure: Some(4),
        }))
        .build()
        .shared();
    let live = Live::with_options(console, lifecycle_options());
    let mut proxy = live.stdout_proxy();
    proxy.write_all(b"pending ").unwrap();

    let accepted = b"line\nretained tail";
    assert_eq!(proxy.write(accepted).unwrap(), accepted.len());
    assert_eq!(buffer.contents(), "pend");
    let retry = b" + completion\n";
    let error = proxy.write(retry).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    assert_eq!(buffer.contents(), "pend");
    // The rejected direct write consumed nothing. Retrying exactly that input
    // must complete the previously accepted tail once, without duplication.
    assert_eq!(proxy.write(retry).unwrap(), retry.len());
    proxy.flush().unwrap();
    proxy.flush().unwrap();
    proxy.write_all(b"recovered\n").unwrap();
    assert_eq!(
        buffer.contents(),
        "pendretained tail + completion\nrecovered\n"
    );
}

#[test]
fn test_live_proxy_flush_errors_do_not_replay_delivered_output() {
    use std::sync::atomic::Ordering;

    let output = FaultyLiveWriter::new();
    let live = Live::with_options(output.console(), lifecycle_options());
    let mut proxy = live.stderr_proxy();
    output.fail_flush.store(1, Ordering::SeqCst);
    let error = proxy.write_all(b"complete line\n").unwrap_err();
    assert_eq!(error.to_string(), "injected live flush failure");
    assert_eq!(output.buffer.contents(), "complete line\n");
    proxy.flush().unwrap();
    assert_eq!(output.buffer.contents(), "complete line\n");

    proxy.write_all(b"partial tail").unwrap();
    output
        .fail_flush
        .store(output.flushes.load(Ordering::SeqCst) + 1, Ordering::SeqCst);
    let error = proxy.flush().unwrap_err();
    assert_eq!(error.to_string(), "injected live flush failure");
    proxy.flush().unwrap();
    proxy.write_all(b"recovered\n").unwrap();
    assert_eq!(
        output.buffer.contents(),
        "complete line\npartial tail\nrecovered\n"
    );
}

#[test]
fn test_live_proxy_empty_write_all_preserves_pending_errors_and_flush_retries_sink() {
    use std::sync::atomic::Ordering;

    let output = FaultyLiveWriter::new();
    let live = Live::with_options(output.console(), lifecycle_options());
    let mut proxy = live.stdout_proxy();
    output.fail_write.store(true, Ordering::SeqCst);
    assert_eq!(proxy.write(b"pending\n").unwrap(), 8);
    proxy.write_all(b"").unwrap();
    assert_eq!(
        proxy.flush().unwrap_err().to_string(),
        "injected live write failure"
    );
    assert_eq!(output.flushes.load(Ordering::SeqCst), 0);
    output.fail_flush.store(1, Ordering::SeqCst);
    assert_eq!(
        proxy.flush().unwrap_err().to_string(),
        "injected live flush failure"
    );
    assert_eq!(output.flushes.load(Ordering::SeqCst), 1);
    proxy.flush().unwrap();
    assert_eq!(output.flushes.load(Ordering::SeqCst), 2);
    assert!(output.buffer.contents().is_empty());
}

#[test]
fn test_live_proxy_interrupted_flush_does_not_replay_the_line() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct InterruptedFlushWriter {
        buffer: SharedBuffer,
        flushes: Arc<AtomicUsize>,
    }

    impl Write for InterruptedFlushWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.buffer.write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            if self.flushes.fetch_add(1, Ordering::SeqCst) < 2 {
                Err(std::io::Error::from(std::io::ErrorKind::Interrupted))
            } else {
                self.buffer.flush()
            }
        }
    }

    let buffer = SharedBuffer::new();
    let flushes = Arc::new(AtomicUsize::new(0));
    let console = Console::builder()
        .force_terminal(false)
        .file(Box::new(InterruptedFlushWriter {
            buffer: buffer.clone(),
            flushes: Arc::clone(&flushes),
        }))
        .build()
        .shared();
    let live = Live::with_options(console, lifecycle_options());
    let mut proxy = live.stdout_proxy();
    proxy.write_all(b"exactly once\n").unwrap();
    assert_eq!(buffer.contents(), "exactly once\n");
    assert_eq!(flushes.load(Ordering::SeqCst), 3);
    proxy.flush().unwrap();
    assert_eq!(buffer.contents(), "exactly once\n");
    assert_eq!(flushes.load(Ordering::SeqCst), 4);
}

#[test]
fn test_live_proxy_capture_preserves_wrapped_styles_without_touching_the_sink() {
    use std::sync::atomic::Ordering;

    let output = FaultyLiveWriter::new();
    output.fail_write.store(true, Ordering::SeqCst);
    output.fail_flush.store(1, Ordering::SeqCst);
    let console = Console::builder()
        .force_terminal(true)
        .width(6)
        .markup(false)
        .highlight(false)
        .file(Box::new(output.clone()))
        .build()
        .shared();
    let live = Live::with_options(console.clone(), lifecycle_options());
    let mut proxy = live.stdout_proxy();

    let segments = console.capture_segments(|_| {
        proxy
            .write_all(b"\x1b]8;;https://example.com\x1b\\\x1b[31m")
            .unwrap();
        proxy.write_all("界ab界cd\n".as_bytes()).unwrap();
        proxy.flush().unwrap();
        proxy.write_all(b"\x1b]8;;\x1b\\tail").unwrap();
        proxy.flush().unwrap();
    });
    let plain: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(plain, "界ab界\ncd\ntail\n");
    for segment in segments
        .iter()
        .filter(|segment| !segment.text.trim().is_empty())
    {
        let style = segment
            .style
            .as_ref()
            .expect("ANSI style must survive capture");
        assert_eq!(style.color, Some(Color::from_ansi(1)));
        assert_eq!(
            style.link.as_deref(),
            (segment.text != "tail").then_some("https://example.com")
        );
    }
    assert!(output.buffer.contents().is_empty());
    assert!(output.fail_write.load(Ordering::SeqCst));
    assert_eq!(output.flushes.load(Ordering::SeqCst), 0);
    assert_eq!(output.fail_flush.load(Ordering::SeqCst), 1);

    // Leaving capture restores ordinary destination flush/error behavior.
    assert_eq!(
        proxy.flush().unwrap_err().to_string(),
        "injected live flush failure"
    );
}

#[test]
fn live_proxies_preserve_progress_styles_and_links_through_wrapping_and_capture() {
    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(false)
        .width(8)
        .markup(false)
        .highlight(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();
    let live = Live::with_options(Arc::clone(&console), lifecycle_options());
    let source = "\x1b]8;;https://example.org/progress\x07\x1b[31m0%\r界abcdef\x1b[32m%\nnext\n\x1b]8;;\x1b\\\x1b[0mold\rplain";
    for mut proxy in [live.stdout_proxy(), live.stderr_proxy()] {
        let segments = console.capture_segments(|_| {
            for byte in source.as_bytes().chunks(1) {
                proxy.write_all(byte).unwrap();
            }
            proxy.flush().unwrap();
            proxy.write_all(b"tail\n").unwrap();
            proxy.finish().unwrap();
        });
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "界abcdef\n%\nnext\nplain\ntail\n");
        for segment in segments
            .iter()
            .filter(|segment| !segment.text.trim().is_empty())
        {
            let style = segment.style.as_ref();
            let expected_color = match segment.text.as_ref() {
                "界abcdef" => Some(Color::from_ansi(1)),
                "%" | "next" => Some(Color::from_ansi(2)),
                "plain" | "tail" => None,
                unexpected => panic!("unexpected visible segment {unexpected:?}"),
            };
            assert_eq!(style.and_then(|style| style.color.clone()), expected_color);
            assert_eq!(
                style.and_then(|style| style.link.as_deref()),
                expected_color
                    .as_ref()
                    .map(|_| "https://example.org/progress")
            );
        }
    }
    assert!(buffer.contents().is_empty());
}

// =============================================================================
// Terminal Control Code Emission Tests
// =============================================================================

#[test]
fn test_live_cursor_hide_show() {
    init_test_logging();
    log_test_context("test_live_cursor_hide_show", "Cursor control sequences");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _cursor = test_phase("cursor_control");

        let options = LiveOptions {
            auto_refresh: false,
            transient: false,
            ..Default::default()
        };

        let live =
            Live::with_options(console.clone(), options).renderable(Text::new("Cursor test"));

        buffer.clear();
        live.start(true).expect("start");

        let output_start = buffer.contents();
        tracing::debug!(
            has_hide = output_start.contains("\x1b[?25l"),
            output = %output_start.escape_debug(),
            "Checking for cursor hide on start"
        );

        live.stop().expect("stop");

        let output_stop = buffer.contents();
        tracing::debug!(
            has_show = output_stop.contains("\x1b[?25h"),
            output = %output_stop.escape_debug(),
            "Checking for cursor show on stop"
        );
    }

    tracing::info!("Cursor control test completed");
}

#[test]
fn test_live_alt_screen_mode() {
    init_test_logging();
    log_test_context("test_live_alt_screen_mode", "Alternate screen buffer");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _alt_screen = test_phase("alt_screen");

        let options = LiveOptions {
            auto_refresh: false,
            screen: true,    // Enable alt-screen
            transient: true, // screen implies transient
            ..Default::default()
        };

        tracing::debug!(screen = true, "Testing with alt-screen mode");

        let live = Live::with_options(console.clone(), options).renderable(Text::new("Alt screen"));

        buffer.clear();
        live.start(true).expect("start");

        let output = buffer.contents();
        tracing::debug!(
            has_alt_enter = output.contains("\x1b[?1049h"),
            output_escaped = %output.escape_debug(),
            "Checking for alt-screen enter"
        );

        live.stop().expect("stop");

        let final_output = buffer.contents();
        tracing::debug!(
            has_alt_exit = final_output.contains("\x1b[?1049l"),
            "Checking for alt-screen exit"
        );
    }

    tracing::info!("Alt-screen test completed");
}

// =============================================================================
// Vertical Overflow Tests
// =============================================================================

#[test]
fn test_live_vertical_overflow_crop() {
    init_test_logging();
    log_test_context(
        "test_live_vertical_overflow_crop",
        "Vertical overflow crop mode",
    );

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .width(20)
        .height(3)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _crop = test_phase("crop_overflow");

        // Note: With transient=true, output is cleared on stop (no final visible render).
        // With transient=false, stop() changes vertical_overflow to Visible for the final
        // render, so all content will appear after stop. We test with transient=true to
        // verify crop behavior during active display.
        let options = LiveOptions {
            auto_refresh: false,
            transient: true, // transient to avoid final visible render
            vertical_overflow: VerticalOverflowMethod::Crop,
            ..Default::default()
        };

        let content = "Line 1\nLine 2\nLine 3\nLine 4\nLine 5";
        tracing::debug!(lines = 5, max_height = 3, "Testing crop overflow");

        let live = Live::with_options(console.clone(), options).renderable(Text::new(content));
        live.start(true).expect("start");

        // Capture output during active display (before stop clears it)
        let output_during = buffer.contents();
        tracing::debug!(output = %output_during.escape_debug(), "Crop output during active display");

        live.stop().expect("stop");

        // During active display, lines 4 and 5 should be cropped
        // (final output may be cleared due to transient mode)
        assert!(
            !output_during.contains("Line 5"),
            "Line 5 should be cropped during active display"
        );
    }

    tracing::info!("Crop overflow test completed");
}

#[test]
fn test_live_vertical_overflow_ellipsis() {
    init_test_logging();
    log_test_context(
        "test_live_vertical_overflow_ellipsis",
        "Vertical overflow ellipsis mode",
    );

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .width(20)
        .height(3)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _ellipsis = test_phase("ellipsis_overflow");

        let options = LiveOptions {
            auto_refresh: false,
            transient: false,
            vertical_overflow: VerticalOverflowMethod::Ellipsis,
            ..Default::default()
        };

        let content = "Line 1\nLine 2\nLine 3\nLine 4";
        tracing::debug!(lines = 4, max_height = 3, "Testing ellipsis overflow");

        let live = Live::with_options(console.clone(), options).renderable(Text::new(content));
        live.start(true).expect("start");
        live.stop().expect("stop");

        let output = buffer.contents();
        tracing::debug!(output = %output.escape_debug(), "Ellipsis output");

        assert!(output.contains("..."), "Should contain ellipsis indicator");
    }

    tracing::info!("Ellipsis overflow test completed");
}

#[test]
fn test_live_vertical_overflow_visible() {
    init_test_logging();
    log_test_context(
        "test_live_vertical_overflow_visible",
        "Vertical overflow visible mode",
    );

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .width(20)
        .height(2)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _visible = test_phase("visible_overflow");

        let options = LiveOptions {
            auto_refresh: false,
            transient: false,
            vertical_overflow: VerticalOverflowMethod::Visible,
            ..Default::default()
        };

        let content = "Line A\nLine B\nLine C\nLine D";
        tracing::debug!(
            lines = 4,
            max_height = 2,
            "Testing visible overflow (no truncation)"
        );

        let live = Live::with_options(console.clone(), options).renderable(Text::new(content));
        live.start(true).expect("start");
        live.stop().expect("stop");

        let output = buffer.contents();
        tracing::debug!(output = %output.escape_debug(), "Visible output");

        // All lines should be visible
        assert!(output.contains("Line A"), "Line A should be visible");
        assert!(
            output.contains("Line D"),
            "Line D should be visible (no truncation)"
        );
    }

    tracing::info!("Visible overflow test completed");
}

// =============================================================================
// Error Recovery and Edge Cases
// =============================================================================

#[test]
fn test_live_start_already_started() {
    init_test_logging();
    log_test_context(
        "test_live_start_already_started",
        "Double start is idempotent",
    );

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _idempotent = test_phase("idempotent_start");

        let options = LiveOptions {
            auto_refresh: false,
            transient: false,
            ..Default::default()
        };

        let live = Live::with_options(console.clone(), options).renderable(Text::new("Idempotent"));

        tracing::debug!("First start");
        live.start(true).expect("first start");

        tracing::debug!("Second start (should be no-op)");
        live.start(true).expect("second start should succeed");

        tracing::debug!("Third start (should be no-op)");
        live.start(true).expect("third start should succeed");

        live.stop().expect("stop");
    }

    tracing::info!("Idempotent start test completed");
}

#[test]
fn test_live_stop_not_started() {
    init_test_logging();
    log_test_context("test_live_stop_not_started", "Stop without start is safe");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _safe_stop = test_phase("safe_stop");

        let options = LiveOptions {
            auto_refresh: false,
            transient: false,
            ..Default::default()
        };

        let live =
            Live::with_options(console.clone(), options).renderable(Text::new("Never started"));

        tracing::debug!("Stop without start");
        live.stop().expect("stop without start should succeed");

        tracing::debug!("Another stop");
        live.stop().expect("second stop should succeed");
    }

    tracing::info!("Safe stop test completed");
}

#[test]
fn test_live_clone_behavior() {
    init_test_logging();
    log_test_context("test_live_clone_behavior", "Clone shares state via Arc");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _clone = test_phase("clone_state");

        let options = LiveOptions {
            auto_refresh: false,
            transient: false,
            ..Default::default()
        };

        let live1 = Live::with_options(console.clone(), options).renderable(Text::new("Shared"));
        let live2 = live1.clone();

        tracing::debug!("Start via clone 1");
        live1.start(true).expect("start via clone 1");

        tracing::debug!("Refresh via clone 2");
        live2.refresh().expect("refresh via clone 2");

        tracing::debug!("Stop via clone 2");
        live2.stop().expect("stop via clone 2");

        // Clone 1 should also see stopped state
        tracing::debug!("Check clone 1 state");
    }

    tracing::info!("Clone behavior test completed");
}

#[test]
fn test_live_rapid_updates() {
    init_test_logging();
    log_test_context("test_live_rapid_updates", "Rapid content updates");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _rapid = test_phase("rapid_updates");

        let options = LiveOptions {
            auto_refresh: false,
            transient: false,
            ..Default::default()
        };

        let live = Live::with_options(console.clone(), options).renderable(Text::new("Update 0"));
        live.start(true).expect("start");

        tracing::debug!("Performing 100 rapid updates");
        for i in 1..=100 {
            live.update(Text::new(format!("Update {}", i)), false);
            if i % 25 == 0 {
                tracing::trace!(update = i, "Progress");
            }
        }

        // Final refresh
        live.refresh().expect("final refresh");
        live.stop().expect("stop");

        let output = buffer.contents();
        tracing::debug!(output_len = output.len(), "Rapid updates completed");
    }

    tracing::info!("Rapid updates test completed");
}

// =============================================================================
// Non-TTY Behavior Tests
// =============================================================================

#[test]
fn test_live_non_tty_mode() {
    init_test_logging();
    log_test_context("test_live_non_tty_mode", "Behavior in non-TTY environment");

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(false) // Non-TTY
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _non_tty = test_phase("non_tty");
        tracing::debug!(is_terminal = false, "Testing non-TTY mode");

        let options = LiveOptions {
            auto_refresh: false,
            transient: false,
            ..Default::default()
        };

        let live =
            Live::with_options(console.clone(), options).renderable(Text::new("Non-TTY content"));
        live.start(true).expect("start");
        live.refresh().expect("refresh");
        live.stop().expect("stop");

        let output = buffer.contents();
        tracing::debug!(
            output = %output.escape_debug(),
            has_escape = output.contains("\x1b["),
            "Non-TTY output"
        );

        // Non-TTY should have minimal or no control codes
    }

    tracing::info!("Non-TTY mode test completed");
}

// =============================================================================
// Dynamic Renderable (get_renderable) Tests
// =============================================================================

#[test]
fn test_live_get_renderable_callback() {
    init_test_logging();
    log_test_context(
        "test_live_get_renderable_callback",
        "Dynamic renderable via callback",
    );

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    let state = Arc::new(Mutex::new(String::from("Initial")));
    let state_clone = Arc::clone(&state);

    {
        let _callback = test_phase("callback_renderable");

        let options = LiveOptions {
            auto_refresh: false,
            transient: false,
            ..Default::default()
        };

        let live = Live::with_options(console.clone(), options).get_renderable(move || {
            let current = state_clone.lock().unwrap().clone();
            tracing::trace!(state = %current, "Callback invoked");
            Box::new(Text::new(current))
        });

        live.start(true).expect("start");

        // Update state and refresh
        {
            let mut s = state.lock().unwrap();
            *s = String::from("Updated");
            tracing::debug!("State updated to 'Updated'");
        }

        live.refresh().expect("refresh after state change");

        let output = buffer.contents();
        tracing::debug!(output = %output, "Callback output");
        assert!(output.contains("Updated"), "Should reflect updated state");

        live.stop().expect("stop");
    }

    tracing::info!("Callback renderable test completed");
}

// =============================================================================
// Summary Test
// =============================================================================

#[test]
fn test_live_comprehensive_workflow() {
    init_test_logging();
    log_test_context(
        "test_live_comprehensive_workflow",
        "Complete workflow exercise",
    );

    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .width(40)
        .height(10)
        .markup(false)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();

    {
        let _workflow = test_phase("comprehensive");

        // Phase 1: Basic lifecycle
        tracing::info!("Phase 1: Basic lifecycle");
        {
            let options = LiveOptions {
                auto_refresh: false,
                transient: false,
                ..Default::default()
            };
            let live =
                Live::with_options(console.clone(), options).renderable(Text::new("Phase 1"));
            live.start(true).expect("phase 1 start");
            live.refresh().expect("phase 1 refresh");
            live.stop().expect("phase 1 stop");
        }

        // Phase 2: Content updates
        tracing::info!("Phase 2: Content updates");
        buffer.clear();
        {
            let options = LiveOptions {
                auto_refresh: false,
                transient: false,
                ..Default::default()
            };
            let live = Live::with_options(console.clone(), options).renderable(Text::new("V1"));
            live.start(true).expect("phase 2 start");
            live.update(Text::new("V2"), true);
            live.update(Text::new("V3"), true);
            live.stop().expect("phase 2 stop");
        }

        // Phase 3: Auto-refresh
        tracing::info!("Phase 3: Auto-refresh");
        buffer.clear();
        {
            let counter = Arc::new(Mutex::new(0));
            let counter_clone = Arc::clone(&counter);

            let options = LiveOptions {
                auto_refresh: true,
                refresh_per_second: 20.0,
                transient: false,
                ..Default::default()
            };
            let live = Live::with_options(console.clone(), options).get_renderable(move || {
                let mut c = counter_clone.lock().unwrap();
                *c += 1;
                Box::new(Text::new(format!("Auto: {}", *c)))
            });
            live.start(true).expect("phase 3 start");
            thread::sleep(Duration::from_millis(200));
            live.stop().expect("phase 3 stop");

            let final_count = *counter.lock().unwrap();
            tracing::debug!(auto_refresh_count = final_count, "Phase 3 complete");
        }

        // Phase 4: Transient mode
        tracing::info!("Phase 4: Transient mode");
        buffer.clear();
        {
            let options = LiveOptions {
                auto_refresh: false,
                transient: true,
                ..Default::default()
            };
            let live =
                Live::with_options(console.clone(), options).renderable(Text::new("Transient"));
            live.start(true).expect("phase 4 start");
            live.stop().expect("phase 4 stop");
        }
    }

    tracing::info!("Comprehensive workflow completed successfully");
}

#[test]
fn test_nested_live_can_restart_as_root_and_restore_cursor() {
    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .width(40)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();
    let options = LiveOptions {
        auto_refresh: false,
        redirect_stdout: false,
        redirect_stderr: false,
        ..LiveOptions::default()
    };
    let outer = Live::with_options(console.clone(), options.clone()).renderable(Text::new("outer"));
    let inner = Live::with_options(console.clone(), options).renderable(Text::new("inner"));
    outer.start(true).unwrap();
    inner.start(true).unwrap();
    inner.stop().unwrap();
    outer.stop().unwrap();

    buffer.clear();
    inner.start(true).unwrap();
    assert!(buffer.contents().contains("\x1b[?25l"));
    inner.stop().unwrap();
    let stopped = buffer.contents();
    assert!(
        stopped.contains("\x1b[?25h"),
        "a formerly nested Live must restore the cursor when restarted as root"
    );
    console.print_plain("after stop");
    assert_eq!(
        buffer.contents().matches("inner").count(),
        stopped.matches("inner").count(),
        "stopped Live output must not remain attached to the console"
    );
}

#[test]
fn test_live_stop_wakes_a_slow_refresh_worker() {
    // Cover both immediate stop (before the worker parks) and an already
    // waiting worker. Neither shutdown should wait for its 60-second tick.
    for settle in [Duration::ZERO, Duration::from_millis(20)] {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let live = Live::with_options(
            console,
            LiveOptions {
                refresh_per_second: 1.0 / 60.0,
                redirect_stdout: false,
                redirect_stderr: false,
                ..LiveOptions::default()
            },
        )
        .renderable(Text::new("slow tick"));
        live.start(false).unwrap();
        thread::sleep(settle);

        let (sender, receiver) = std::sync::mpsc::channel();
        let stopper = thread::spawn(move || {
            let result = live.stop();
            let _ = sender.send(result);
        });
        receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("stopping Live waited for the refresh interval")
            .unwrap();
        stopper.join().expect("stop worker panicked");
        assert!(buffer.contents().contains("\x1b[?25h"));
    }
}

#[test]
fn alternate_screen_refresh_replaces_shortened_frames_and_clips_nested_rows() {
    let buf = SharedBuffer::new();
    let console = Console::builder()
        .width(8)
        .height(3)
        .force_terminal(true)
        .no_color()
        .file(Box::new(buf.clone()))
        .build()
        .shared();
    let root = Live::with_options(
        console.clone(),
        LiveOptions {
            screen: true,
            ..lifecycle_options()
        },
    )
    .renderable(Text::new("previous\nsecond\nthird\nexcess"));
    root.start(true).unwrap();
    assert!(
        buf.contents()
            .ends_with("\x1b[Hprevious\nsecond  \nthird   ")
    );
    buf.clear();
    root.update(Text::new("x"), true);
    assert_eq!(buf.contents(), "\x1b[Hx       \n        \n        ");
    let child = Live::with_options(console.clone(), lifecycle_options())
        .renderable(Text::new("child\nend\noutside"));
    child.start(false).unwrap();
    buf.clear();
    child.refresh().unwrap();
    assert_eq!(buf.contents(), "\x1b[Hx       \nchild   \nend     ");
    child.stop().unwrap();
    buf.clear();
    root.refresh().unwrap();
    assert_eq!(buf.contents(), "\x1b[Hx       \n        \n        ");
    root.stop().unwrap();
    assert!(buf.contents().ends_with("\x1b[?1049l"));
}

#[test]
fn live_crops_unbounded_children_and_one_row_overflow_markers_to_cell_width() {
    struct Raw(&'static str);
    impl rich_rust::renderables::Renderable for Raw {
        fn render(&self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'_>> {
            vec![Segment::plain(self.0)]
        }
    }
    let buf = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .width(2)
        .height(1)
        .no_color()
        .file(Box::new(buf.clone()))
        .build()
        .shared();
    let live = Live::with_options(console.clone(), lifecycle_options()).renderable(Raw("a界z"));
    live.start(true).unwrap();
    assert!(buf.contents().ends_with("a "));
    buf.clear();
    live.update(Raw("a\nb\nc"), true);
    assert!(buf.contents().ends_with(".."), "{:?}", buf.contents());
    assert!(!buf.contents().contains("..."));
    live.stop().unwrap();
}

#[test]
fn active_live_frames_ignore_one_final_terminator_and_preserve_blank_rows() {
    struct Raw(&'static str);
    impl rich_rust::renderables::Renderable for Raw {
        fn render(&self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'_>> {
            vec![
                Segment::styled(self.0, Style::new().bold()),
                Segment::control(vec![ControlCode::new(ControlType::Bell)]),
            ]
        }
    }
    for (source, height, expected) in [
        ("ok\n", 1, "ok\x07"),
        ("ok\n", 2, "ok\x07"),
        ("ok\n\n", 2, "ok\n\x07"),
        ("ok\n\n\n", 3, "ok\n\n\x07"),
        ("\n", 1, "\x07"),
        ("\n\n", 2, "\n\x07"),
        ("ok\nextra\n", 1, " ... "),
    ] {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .width(5)
            .height(height)
            .no_color()
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let live = Live::with_options(console, lifecycle_options()).renderable(Raw(source));
        live.start(true).unwrap();
        assert_eq!(
            buffer.contents(),
            format!("\x1b[?25l{expected}"),
            "{source:?}"
        );
        live.stop().unwrap();
    }
}

#[test]
fn nested_live_children_share_group_row_boundaries_without_hiding_visible_rows() {
    use rich_rust::renderables::{Group, Renderable};

    struct Raw(&'static str);
    impl Renderable for Raw {
        fn render(&self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'_>> {
            vec![
                Segment::plain(self.0),
                Segment::control(vec![ControlCode::new(ControlType::Bell)]),
            ]
        }
    }

    for (first, second, height, expected) in [
        ("", "leaf", 1, "\x07leaf\x07"),
        ("root", "", 1, "root\x07\x07"),
        ("one", "two", 2, "one\x07\ntwo\x07"),
        ("one\n", "two\n", 2, "one\n\x07two\x07"),
        ("one\n\n", "two", 3, "one\n\n\x07two\x07"),
    ] {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .width(10)
            .height(height)
            .no_color()
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let grouped = Live::with_options(console.clone(), lifecycle_options())
            .renderable(Group::new().push(Raw(first)).push(Raw(second)));
        grouped.start(false).unwrap();
        buffer.clear();
        grouped.refresh().unwrap();
        let reference = buffer.contents();
        assert_eq!(reference, expected);
        grouped.stop().unwrap();

        let parent =
            Live::with_options(console.clone(), lifecycle_options()).renderable(Raw(first));
        let child = Live::with_options(console, lifecycle_options()).renderable(Raw(second));
        parent.start(false).unwrap();
        child.start(false).unwrap();
        buffer.clear();
        parent.refresh().unwrap();
        assert_eq!(buffer.contents(), reference);
        child.stop().unwrap();
        parent.stop().unwrap();
    }
}

#[test]
fn try_update_reports_delivery_failure_and_keeps_the_replacement() {
    let buffer = SharedBuffer::new();
    let failure = Arc::new(Mutex::new(None));
    let console = failing_live_console(&buffer, &failure);
    let live = Live::with_options(console, lifecycle_options());
    live.start(false).unwrap();
    buffer.clear();

    *failure.lock().unwrap() = Some(LiveWriteFailure::Text("replacement"));
    live.try_update(Text::new("deferred"), false).unwrap();
    assert!(buffer.contents().is_empty());
    let error = live.try_update(Text::new("replacement"), true).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    assert_eq!(error.to_string(), "injected Live write failure");
    live.refresh().unwrap();
    assert!(buffer.contents().contains("replacement"));
    live.stop().unwrap();
}

#[test]
fn automatic_refresh_reports_first_failure_after_recovery_and_resets_on_restart() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    let buffer = SharedBuffer::new();
    let failure = Arc::new(Mutex::new(None));
    let console = failing_live_console(&buffer, &failure);
    let ticks = AtomicUsize::new(0);
    let (recovered, observed) = mpsc::channel();
    let live = Live::with_options(
        console,
        LiveOptions {
            auto_refresh: true,
            refresh_per_second: 120.0,
            ..lifecycle_options()
        },
    )
    .get_renderable(move || {
        let tick = ticks.fetch_add(1, Ordering::SeqCst);
        match tick {
            0 => *failure.lock().unwrap() = Some(LiveWriteFailure::Text("tick 0")),
            1 => *failure.lock().unwrap() = Some(LiveWriteFailure::Flush),
            // The previous tick completed, including its write and flush.
            3 => recovered.send(()).unwrap(),
            _ => {}
        }
        Box::new(Text::new(format!("tick {tick}")))
    });
    live.start(false).unwrap();
    observed.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(buffer.contents().contains("tick 2"));

    let error = live.stop().unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    assert_eq!(error.to_string(), "injected Live write failure");
    assert!(buffer.contents().ends_with("\x1b[?25h"));
    assert!(!live.is_started());

    live.start(true).unwrap();
    live.stop().unwrap();
}

#[test]
fn user_supplied_live_rates_fail_before_owning_a_terminal_or_starting_a_worker() {
    let buffer = SharedBuffer::new();
    let console = Console::builder()
        .force_terminal(true)
        .file(Box::new(buffer.clone()))
        .build()
        .shared();
    for rate in [
        f64::NAN,
        -1.0,
        0.0,
        f64::INFINITY,
        f64::MAX,
        f64::MIN_POSITIVE,
    ] {
        let error = Live::try_with_options(
            console.clone(),
            LiveOptions {
                refresh_per_second: rate,
                ..lifecycle_options()
            },
        )
        .err()
        .expect("unrepresentable refresh interval");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
    assert!(buffer.contents().is_empty());
    let live = Live::try_with_options(
        console,
        LiveOptions {
            auto_refresh: true,
            refresh_per_second: 0.01,
            ..lifecycle_options()
        },
    )
    .unwrap()
    .renderable(Text::new("valid display"));
    live.start(true).unwrap();
    live.stop().unwrap();
    assert!(buffer.contents().contains("valid display"));
}

#[test]
fn nested_live_refresh_stops_dispatching_factories_after_viewport_overflow() {
    use rich_rust::live::VerticalOverflowMethod::{Crop, Ellipsis, Visible};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Raw(&'static str);
    impl rich_rust::renderables::Renderable for Raw {
        fn render(&self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'_>> {
            vec![Segment::plain(self.0)]
        }
    }

    for mode in [Crop, Ellipsis, Visible] {
        let buffer = SharedBuffer::new();
        let console = Console::builder()
            .force_terminal(true)
            .width(9)
            .height(2)
            .no_color()
            .file(Box::new(buffer.clone()))
            .build()
            .shared();
        let options = LiveOptions {
            vertical_overflow: mode,
            ..lifecycle_options()
        };
        let root = Live::with_options(console.clone(), options.clone())
            .renderable(Raw("top\nsecond\nthird\n"));
        let calls = Arc::new(AtomicUsize::new(0));
        let observed = calls.clone();
        let child = Live::with_options(console.clone(), options).get_renderable(move || {
            observed.fetch_add(1, Ordering::Relaxed);
            Box::new(Raw("child"))
        });
        root.start(false).unwrap();
        child.start(false).unwrap();
        buffer.clear();
        root.refresh().unwrap();
        let frame = buffer.contents();
        match mode {
            Crop => assert_eq!(frame, "top\nsecond"),
            Ellipsis => assert_eq!(frame, "top\n   ...   "),
            Visible => assert_eq!(frame, "top\nsecond\nthird\nchild"),
        }
        assert_eq!(calls.load(Ordering::Relaxed), usize::from(mode == Visible));

        console.set_height(Some(4));
        buffer.clear();
        root.refresh().unwrap();
        assert!(buffer.contents().ends_with("top\nsecond\nthird\nchild"));
        assert_eq!(
            calls.load(Ordering::Relaxed),
            1 + usize::from(mode == Visible)
        );
        child.stop().unwrap();
        root.stop().unwrap();
    }
}

// Retain the original child-rendering input as an independent transcript
// reference while Live applies its ordinary cursor and overflow handling.
struct UnboundedLiveContent<R>(R);

impl<R: rich_rust::renderables::Renderable> rich_rust::renderables::Renderable
    for UnboundedLiveContent<R>
{
    fn render(&self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'_>> {
        let mut options = options.clone();
        options.height_limit = None;
        self.0.render(console, &options)
    }
}

#[test]
fn live_prefix_budget_bounds_group_callbacks_and_preserves_resizes_and_final_output() {
    use rich_rust::live::VerticalOverflowMethod::{Crop, Ellipsis, Visible};
    use rich_rust::renderables::{Group, Renderable};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const ROWS: usize = 32;

    struct CountedRow {
        index: usize,
        calls: Arc<AtomicUsize>,
    }
    impl Renderable for CountedRow {
        fn render(&self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'_>> {
            self.calls.fetch_add(1, Ordering::Relaxed);
            vec![Segment::styled(
                format!("row {} 界", self.index),
                Style::parse("bold cyan")
                    .unwrap()
                    .link("https://example.com/row"),
            )]
        }
    }

    let content = |calls: &Arc<AtomicUsize>| {
        (0..ROWS).fold(Group::new(), |group, index| {
            group.push(CountedRow {
                index,
                calls: Arc::clone(calls),
            })
        })
    };
    let make_console = |buffer: &SharedBuffer| {
        Console::builder()
            .force_terminal(true)
            .color_system(ColorSystem::TrueColor)
            .width(12)
            .height(2)
            .file(Box::new(buffer.clone()))
            .build()
            .shared()
    };

    for mode in [Crop, Ellipsis, Visible] {
        let output = SharedBuffer::new();
        let reference = SharedBuffer::new();
        let console = make_console(&output);
        let reference_console = make_console(&reference);
        let calls = Arc::new(AtomicUsize::new(0));
        let reference_calls = Arc::new(AtomicUsize::new(0));
        let options = LiveOptions {
            vertical_overflow: mode,
            ..lifecycle_options()
        };
        let live = Live::with_options(console.clone(), options.clone()).renderable(content(&calls));
        let unbounded = Live::with_options(reference_console.clone(), options)
            .renderable(UnboundedLiveContent(content(&reference_calls)));
        live.start(false).unwrap();
        unbounded.start(false).unwrap();

        for height in [2usize, 4, 0, ROWS, 3] {
            console.set_height(Some(height));
            reference_console.set_height(Some(height));
            output.clear();
            reference.clear();
            calls.store(0, Ordering::Relaxed);
            reference_calls.store(0, Ordering::Relaxed);
            live.refresh().unwrap();
            unbounded.refresh().unwrap();
            assert_eq!(
                output.contents(),
                reference.contents(),
                "{mode:?}, height {height}"
            );
            let expected = if mode == Visible {
                ROWS
            } else if height == 0 {
                0
            } else {
                (height + 1).min(ROWS)
            };
            assert_eq!(
                calls.load(Ordering::Relaxed),
                expected,
                "{mode:?}, height {height}"
            );
            assert_eq!(
                reference_calls.load(Ordering::Relaxed),
                if height == 0 && mode != Visible {
                    0
                } else {
                    ROWS
                }
            );
        }

        output.clear();
        reference.clear();
        calls.store(0, Ordering::Relaxed);
        live.stop().unwrap();
        unbounded.stop().unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), ROWS);
        assert_eq!(output.contents(), reference.contents(), "final {mode:?}");
        assert!(output.contents().contains("row 31 界"));
    }
}

#[test]
fn live_prefix_budget_preserves_nested_terminators_controls_and_container_geometry() {
    use rich_rust::live::VerticalOverflowMethod::{Crop, Ellipsis, Visible};
    use rich_rust::renderables::{Group, Layout, Panel, Renderable};

    struct Raw(&'static str);
    impl Renderable for Raw {
        fn render(&self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'_>> {
            vec![
                Segment::styled(
                    self.0,
                    Style::new().italic().link("https://example.com/content"),
                ),
                Segment::control(vec![ControlCode::new(ControlType::Bell)]),
            ]
        }
    }

    fn body(case: usize) -> Box<dyn Renderable + Send + Sync> {
        match case {
            0 => Box::new(
                Group::new()
                    .push(Raw("one"))
                    .push(Raw(""))
                    .push(Raw("\n"))
                    .push(Raw("three\n\n"))
                    .push(Raw("tail")),
            ),
            1 => Box::new(Group::new()),
            2 => Box::new(Group::new().push(Raw("")).push(Raw(""))),
            3 => Box::new(Panel::default().height(8).with_renderable(Text::styled(
                "alpha\nbeta\n\ngamma\ndelta\nomega",
                Style::new().bold().link("https://example.com/panel"),
            ))),
            4 => {
                let mut layout = Layout::new();
                layout.split_column(vec![
                    Layout::from_renderable(Raw("header\nsecond")).size(2),
                    Layout::from_renderable(Raw("body\n\ntail")).ratio(1),
                ]);
                Box::new(layout)
            }
            _ => unreachable!(),
        }
    }

    let make_console = |output: &SharedBuffer| {
        Console::builder()
            .force_terminal(true)
            .color_system(ColorSystem::TrueColor)
            .width(14)
            .height(1)
            .file(Box::new(output.clone()))
            .build()
            .shared()
    };
    let output = SharedBuffer::new();
    let reference = SharedBuffer::new();
    let console = make_console(&output);
    let reference_console = make_console(&reference);
    let frame =
        |console: &Arc<Console>, output: &SharedBuffer, prefix, case, mode, height, unbounded| {
            output.clear();
            console.set_height(Some(height));
            let options = LiveOptions {
                vertical_overflow: mode,
                ..lifecycle_options()
            };
            let parent =
                Live::with_options(Arc::clone(console), options.clone()).renderable(Raw(prefix));
            let content: Box<dyn Renderable + Send + Sync> = if unbounded {
                Box::new(UnboundedLiveContent(body(case)))
            } else {
                body(case)
            };
            let child = Live::with_options(Arc::clone(console), options).renderable(content);
            parent.start(false).unwrap();
            child.start(false).unwrap();
            output.clear();
            parent.refresh().unwrap();
            let rendered = output.contents();
            child.stop().unwrap();
            parent.stop().unwrap();
            rendered
        };

    for mode in [Crop, Ellipsis, Visible] {
        for prefix in ["", "lead", "lead\n", "lead\n\n"] {
            for case in 0..5 {
                for height in [1, 2, 4, 8] {
                    assert_eq!(
                        frame(&console, &output, prefix, case, mode, height, false),
                        frame(
                            &reference_console,
                            &reference,
                            prefix,
                            case,
                            mode,
                            height,
                            true
                        ),
                        "{mode:?}, prefix {prefix:?}, case {case}, height {height}"
                    );
                }
            }
        }
    }
}

#[test]
fn fragmented_live_writer_consumes_only_completed_lines_and_retains_the_next_prefix() {
    use rich_rust::live::LiveWriter;

    let sink = SharedBuffer::new();
    let console = Console::builder()
        .width(16384)
        .highlight(false)
        .force_terminal(false)
        .file(Box::new(sink.clone()))
        .build()
        .shared();
    let mut writer = LiveWriter::new(console);
    let prefix = "abcd".repeat(2048);
    for chunk in prefix.as_bytes().chunks(3) {
        writer.write_all(chunk).unwrap();
    }
    writer.write_all(b"\x1bPgraphics\n").unwrap();
    writer.write_all(b"\x1b\\\xf0\x9f").unwrap();
    writer.flush().unwrap();
    assert!(sink.contents().is_empty());
    writer.write_all(b"\x90\xb1\nnext\npartial").unwrap();
    assert_eq!(sink.contents(), format!("{prefix}🐱\nnext\n"));
    writer.write_all(b" line\n").unwrap();
    assert!(sink.contents().ends_with("next\npartial line\n"));
}
