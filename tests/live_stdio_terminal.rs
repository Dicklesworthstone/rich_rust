//! Process-wide Live redirection through a real terminal.
//!
//! Each scenario runs in its own Python-created PTY. This exercises actual
//! stdout/stderr descriptors without redirecting the integration-test runner,
//! and bounds ownership failures that can otherwise deadlock during teardown.

#![cfg(unix)]
#![forbid(unsafe_code)]

use std::io::{self, IsTerminal, Write};
use std::process::Command;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use rich_rust::Console;
use rich_rust::live::{Live, LiveOptions};
use rich_rust::text::Text;

const CHILD_SCENARIO: &str = "RICH_RUST_INTERNAL_LIVE_STDIO_PTY_SCENARIO";

#[test]
fn live_respects_independent_standard_stream_destinations() {
    const CASE: &str = "RICH_RUST_TEST_LIVE_DESTINATION";
    if let Ok(mode) = std::env::var(CASE) {
        let (destination, redirects) = mode.split_once(':').unwrap();
        let redirect_out = redirects.contains('o');
        let redirect_err = redirects.contains('e');
        let tty_out = io::stdout().is_terminal();
        let tty_err = io::stderr().is_terminal();
        let use_stderr = destination == "err";
        let terminal = if use_stderr { tty_err } else { tty_out };
        let console = Console::builder()
            .stderr(use_stderr)
            .record(true)
            .build()
            .shared();
        assert_eq!(console.is_terminal(), terminal);
        assert_eq!(console.color_system().is_some(), terminal);

        io::stdout().write_all(b"PIPE_BEGIN\n").unwrap();
        let live = Live::with_options(console.clone(), live_options(redirect_out, redirect_err))
            .renderable(Text::new("diagnostic frame"));
        live.start(true).unwrap();
        if terminal {
            let expected = std::env::var("RICH_RUST_TEST_PTY_VIEWPORT").unwrap();
            assert_eq!(
                format!("{}x{}", console.width(), console.height()),
                expected
            );
        }
        assert_eq!(
            io::stdout().is_terminal(),
            tty_out && !(terminal && redirect_out)
        );
        assert_eq!(
            io::stderr().is_terminal(),
            tty_err && !(terminal && redirect_err)
        );
        io::stdout().write_all(b"data row\n").unwrap();
        io::stderr().write_all(b"diagnostic raw\n").unwrap();
        if !tty_err && !use_stderr {
            io::stderr().write_all(b"\xff\0unformatted tail").unwrap();
        }
        console.print_plain("diagnostic message");
        live.stop().unwrap();
        assert_eq!(io::stdout().is_terminal(), tty_out);
        assert_eq!(io::stderr().is_terminal(), tty_err);
        console.print_plain("diagnostic after stop");
        if use_stderr && !tty_out && tty_err {
            let custom = Console::builder()
                .stderr(true)
                .file(Box::new(io::sink()))
                .build()
                .shared();
            let custom_live = Live::with_options(custom.clone(), live_options(true, true));
            custom_live.start(false).unwrap();
            assert!(io::stderr().is_terminal());
            custom.print_plain("custom sink only");
            custom_live.stop().unwrap();
        }
        io::stdout().write_all(b"PIPE_END\n").unwrap();
        let recorded = console.export_recorded_text(false, false);
        assert_eq!(
            recorded.contains("data row"),
            terminal && tty_out && redirect_out
        );
        assert_eq!(
            recorded.contains("diagnostic raw"),
            terminal && tty_err && redirect_err
        );
        return;
    }

    // Use independent endpoints so a frame or replay sent to the wrong
    // destination is observable. Closing each slave after the child exits
    // lets the parent collect the short terminal transcripts through EOF.
    let driver = r#"
import errno, fcntl, os, pty, struct, subprocess, sys, termios

def transcript(fd):
    result = bytearray()
    try:
        while chunk := os.read(fd, 65536):
            result.extend(chunk)
    except OSError as exc:
        if exc.errno != errno.EIO:
            raise
    finally:
        os.close(fd)
    return bytes(result).replace(b'\r\n', b'\n')

for out_tty, err_tty in [(False, True), (True, False), (True, True)]:
    cases = [(mode, (63, 19)) for mode in
             ['err:-', 'err:o', 'err:e', 'err:oe', 'out:-', 'out:o', 'out:e', 'out:oe']]
    if out_tty and err_tty:
        # stdout remains a 47x9 terminal while stderr has unset dimensions.
        cases += [('err:e', size) for size in [(0, 0), (63, 0), (0, 19)]]
    for mode, (err_cols, err_rows) in cases:
        out, out_slave = pty.openpty() if out_tty else (None, subprocess.PIPE)
        err, err_slave = pty.openpty() if err_tty else (None, subprocess.PIPE)
        if out_tty:
            fcntl.ioctl(out_slave, termios.TIOCSWINSZ, struct.pack('HHHH',9,47,0,0))
        if err_tty:
            fcntl.ioctl(err_slave, termios.TIOCSWINSZ, struct.pack('HHHH',err_rows,err_cols,0,0))
        env = dict(os.environ, RICH_RUST_TEST_LIVE_DESTINATION=mode, TERM='xterm-256color', FORCE_COLOR='0')
        env['RICH_RUST_TEST_PTY_VIEWPORT'] = (
            f'{err_cols or 80}x{err_rows or 24}' if mode.startswith('err:') else '47x9'
        )
        env.pop('NO_COLOR', None)
        proc = subprocess.run([sys.argv[1], '--exact', sys.argv[2], '--nocapture'],
            stdout=out_slave, stderr=err_slave, stdin=subprocess.DEVNULL,
            env=env, start_new_session=True, timeout=10)
        if out_tty:
            os.close(out_slave)
        if err_tty:
            os.close(err_slave)
        stdout = transcript(out) if out_tty else proc.stdout
        stderr = transcript(err) if err_tty else proc.stderr
        context = (out_tty, err_tty, mode, stdout, stderr)
        assert proc.returncode == 0, context
        destination, redirects = mode.split(':')
        terminal = err_tty if destination == 'err' else out_tty
        capture_out = terminal and out_tty and 'o' in redirects
        capture_err = terminal and err_tty and 'e' in redirects
        target = stderr if destination == 'err' else stdout
        data_sink = target if capture_out else stdout
        diag_sink = target if capture_err else stderr
        assert data_sink.count(b'data row') == 1, context
        assert diag_sink.count(b'diagnostic raw') == 1, context
        if destination == 'err':
            data = stdout.split(b'PIPE_BEGIN\n', 1)[1].split(b'PIPE_END\n', 1)[0]
            assert data == (b'' if capture_out else b'data row\n'), context
        elif not err_tty:
            assert stderr == b'diagnostic raw\n\xff\0unformatted tail', context
            assert b'diagnostic raw' not in stdout, context
        assert b'custom sink only' not in stdout + stderr, context
        for marker in [b'diagnostic message', b'diagnostic after stop']:
            assert target.count(marker) == 1, context
"#;
    let output = Command::new("python3")
        .args(["-c", driver])
        .arg(std::env::current_exe().unwrap())
        .arg("live_respects_independent_standard_stream_destinations")
        .output();
    match output {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            eprintln!("SKIP stderr console terminal regression: python3 is unavailable");
        }
        result => {
            let output = result.unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}

fn test_console() -> Arc<Console> {
    Console::builder()
        .width(80)
        .markup(false)
        .highlight(false)
        .emoji(false)
        .build()
        .shared()
}

fn live_options(stdout: bool, stderr: bool) -> LiveOptions {
    LiveOptions {
        screen: true,
        auto_refresh: false,
        transient: true,
        redirect_stdout: stdout,
        redirect_stderr: stderr,
        ..LiveOptions::default()
    }
}

fn assert_capture(mode: (bool, bool)) {
    assert_eq!(
        io::stdout().is_terminal(),
        !mode.0,
        "stdout descriptor does not match the requested capture"
    );
    assert_eq!(
        io::stderr().is_terminal(),
        !mode.1,
        "stderr descriptor does not match the requested capture"
    );
}

fn counted_live(
    console: Arc<Console>,
    mode: (bool, bool),
    label: &'static str,
) -> (Live, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let render_calls = Arc::clone(&calls);
    let live =
        Live::with_options(console, live_options(mode.0, mode.1)).get_renderable(move || {
            render_calls.fetch_add(1, Ordering::SeqCst);
            Box::new(Text::new(label))
        });
    (live, calls)
}

fn checkpoint(stage: &str, calls: Option<&AtomicUsize>) {
    let before = calls.map(|calls| calls.load(Ordering::SeqCst));
    {
        let mut stdout = io::stdout().lock();
        // Format before writing so the pipe sees one short marker, not the
        // formatter's fragments separated by asynchronous Live redraws.
        stdout
            .write_all(format!("PTY_{stage}_OUT\n").as_bytes())
            .expect("write stdout checkpoint");
        stdout.flush().expect("flush stdout checkpoint");
    }
    {
        let mut stderr = io::stderr().lock();
        stderr
            .write_all(format!("PTY_{stage}_ERR\n").as_bytes())
            .expect("write stderr checkpoint");
        stderr.flush().expect("flush stderr checkpoint");
    }
    let mut input = String::new();
    io::stdin()
        .read_line(&mut input)
        .expect("receive PTY harness control");
    assert_eq!(input.trim_end(), stage, "unexpected PTY harness control");
    if let (Some(calls), Some(before)) = (calls, before) {
        assert!(
            calls.load(Ordering::SeqCst) > before,
            "redirected stream output bypassed its owning Live display"
        );
    }
}

fn require_conflict(owner: &Live, contender: &Live) {
    match contender.start(true) {
        Err(error) => assert_eq!(
            error.kind(),
            io::ErrorKind::WouldBlock,
            "another Console must receive a nonblocking ownership error"
        ),
        Ok(()) => {
            // Preserve a diagnostic even if the broken redirection graph
            // cannot deliver stdout or stderr. Owner-first teardown exposes
            // the original out-of-order restoration / pipe-reader deadlock.
            let mut terminal = std::fs::OpenOptions::new()
                .write(true)
                .open("/dev/tty")
                .expect("open child controlling terminal");
            writeln!(terminal, "PTY_CONFLICT_ACCEPTED")
                .expect("report overlapping process-wide redirection");
            terminal.flush().expect("flush overlap diagnostic");
            let _ = owner.stop();
            let _ = contender.stop();
            panic!("independent Consoles installed overlapping Live stdio sessions");
        }
    }
}

#[derive(Clone, Default)]
struct FileOutput(Arc<Mutex<Vec<u8>>>);

impl Write for FileOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn run_noninteractive_output_child() {
    assert_capture((false, false));
    let output = FileOutput::default();
    let console = Console::builder()
        .force_terminal(false)
        .width(80)
        .file(Box::new(output.clone()))
        .build()
        .shared();
    let live = Live::with_options(
        console.clone(),
        LiveOptions {
            screen: false,
            transient: false,
            ..live_options(true, true)
        },
    )
    .renderable(Text::new("FILE_INITIAL"));
    live.start(true).unwrap();
    assert_capture((false, false));
    assert!(output.0.lock().unwrap().is_empty());
    console.print_plain("FILE_LOG");
    checkpoint("NONINTERACTIVE_READY", None);
    live.update(Text::new("FILE_FINAL"), false);
    live.stop().unwrap();
    assert_capture((false, false));
    assert_eq!(output.0.lock().unwrap().as_slice(), b"FILE_LOG\nFILE_FINAL");
    checkpoint("NONINTERACTIVE_STOPPED", None);

    let (owner, calls) = counted_live(test_console(), (true, true), "OWNER_FRAME");
    owner.start(true).unwrap();
    assert_capture((true, true));
    output.0.lock().unwrap().clear();
    // Quiet file output never reserves process stdio, including while another
    // Console owns it. Its logs and final frame stay in the configured writer.
    live.start(true).unwrap();
    console.print_plain("FILE_WHILE_OWNED");
    live.update(Text::new("FILE_AGAIN"), false);
    live.stop().unwrap();
    assert_capture((true, true));
    assert_eq!(
        output.0.lock().unwrap().as_slice(),
        b"FILE_WHILE_OWNED\nFILE_AGAIN"
    );
    checkpoint("NONINTERACTIVE_WITH_OWNER", Some(&calls));
    owner.stop().unwrap();
    assert_capture((false, false));
    checkpoint("NONINTERACTIVE_OWNER_STOPPED", None);
}

fn run_custom_output_child() {
    use rich_rust::color::ColorSystem;

    let (owner, calls) = counted_live(test_console(), (true, true), "OWNER_FRAME");
    for terminal in [false, true] {
        assert_capture((false, false));
        let output = FileOutput::default();
        let builder = Console::builder()
            .width(80)
            .highlight(false)
            .stderr(true)
            .file(Box::new(output.clone()));
        let console = if terminal {
            builder
                .force_terminal(true)
                .color_system(ColorSystem::Standard)
        } else {
            builder
        }
        .build()
        .shared();
        assert_eq!(console.is_terminal(), terminal);
        assert_eq!(
            console.color_system(),
            terminal.then_some(ColorSystem::Standard)
        );
        console.print("[bold red]CUSTOM_STYLE[/]");
        let styled = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
        assert_eq!(styled.contains('\x1b'), terminal);
        assert!(styled.contains("CUSTOM_STYLE"));
        output.0.lock().unwrap().clear();

        let live = Live::with_options(
            console.clone(),
            LiveOptions {
                screen: false,
                transient: false,
                ..live_options(true, true)
            },
        )
        .renderable(Text::new("CUSTOM_INITIAL"));
        live.start(true).unwrap();
        assert_capture((false, false));
        io::stdout()
            .write_all(b"CUSTOM_STDOUT_UNTOUCHED\n")
            .unwrap();
        io::stderr()
            .write_all(b"CUSTOM_STDERR_UNTOUCHED\n")
            .unwrap();
        console.print_plain("CUSTOM_LOG");
        live.update(Text::new("CUSTOM_FINAL"), false);
        live.stop().unwrap();
        assert_capture((false, false));
        let captured = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
        if terminal {
            assert!(captured.contains("CUSTOM_INITIAL"));
            assert_eq!(captured.matches("CUSTOM_LOG").count(), 1);
            assert_eq!(captured.matches("CUSTOM_FINAL").count(), 1);
            assert_eq!(captured.matches("\x1b[?25l").count(), 1);
            assert_eq!(captured.matches("\x1b[?25h").count(), 1);
        } else {
            assert_eq!(captured, "CUSTOM_LOG\nCUSTOM_FINAL");
        }
        assert!(!captured.contains("UNTOUCHED"));

        output.0.lock().unwrap().clear();
        owner.start(true).unwrap();
        live.start(true).unwrap();
        console.print_plain("CUSTOM_OWNED");
        live.stop().unwrap();
        assert_capture((true, true));
        let captured = String::from_utf8(output.0.lock().unwrap().clone()).unwrap();
        assert_eq!(captured.matches("CUSTOM_OWNED").count(), 1);
        assert!(!captured.contains("OWNER_FRAME"));
        let stage = if terminal {
            "CUSTOM_FORCED"
        } else {
            "CUSTOM_DEFAULT"
        };
        checkpoint(&format!("{stage}_OWNER"), Some(&calls));
        owner.stop().unwrap();
        assert_capture((false, false));
        checkpoint(&format!("{stage}_DONE"), None);
    }
}

fn run_ownership_child(scenario: &str) {
    let (owner_mode, contender_mode) = match scenario {
        "stdout_stdout" => ((true, false), (true, false)),
        "stderr_stderr" => ((false, true), (false, true)),
        "stdout_stderr" => ((true, false), (false, true)),
        "stderr_stdout" => ((false, true), (true, false)),
        "both" | "fresh_console" | "nested" => ((true, true), (true, true)),
        _ => panic!("unknown Live ownership scenario: {scenario}"),
    };
    let owner_console = test_console();
    assert!(
        owner_console.is_terminal(),
        "PTY must enable real redirection"
    );
    // Most scenarios intentionally cache terminal detection before the first
    // redirect; the late-constructed Console case checks the opposite order.
    let contender_console = (scenario != "fresh_console").then(test_console);
    if let Some(console) = &contender_console {
        assert!(console.is_terminal());
    }
    let (owner, owner_calls) = counted_live(Arc::clone(&owner_console), owner_mode, "OWNER_FRAME");
    owner.start(true).expect("start first Console's Live");
    assert_capture(owner_mode);
    let contender_console = contender_console.unwrap_or_else(|| {
        assert!(!io::stdout().is_terminal());
        let console = test_console();
        assert!(
            !console.is_terminal(),
            "captured stdout is currently a pipe"
        );
        console
    });
    let (contender, contender_calls) =
        counted_live(contender_console, contender_mode, "CONTENDER_FRAME");
    checkpoint("OWNER_READY", Some(&owner_calls));

    if scenario == "fresh_console" {
        // This Console observed a pipe at construction. Its noninteractive
        // Live never captures stdio, so it may coexist with the active owner.
        contender
            .start(true)
            .expect("start independent noninteractive Live");
    } else {
        require_conflict(&owner, &contender);
    }
    assert_capture(owner_mode);
    assert_eq!(contender_calls.load(Ordering::SeqCst), 0);
    // Stopping a refused handle must not restore somebody else's terminal.
    if scenario != "stderr_stdout" {
        contender.stop().expect("stop refused handle before owner");
    }
    checkpoint("REFUSED", Some(&owner_calls));

    if scenario == "nested" {
        let (child, child_calls) = counted_live(owner_console, (true, true), "CHILD_FRAME");
        child
            .start(true)
            .expect("same-Console child shares ownership");
        owner
            .stop()
            .expect("retire original registration before child");
        require_conflict(&child, &contender);
        assert_capture(owner_mode);
        checkpoint("OWNER_RETIRED", Some(&child_calls));
        child
            .stop()
            .expect("last same-Console child releases ownership");
    } else {
        owner.stop().expect("stop original stdio owner");
    }
    contender.stop().expect("stop refused handle after owner");
    assert_capture((false, false));
    checkpoint("OWNER_STOPPED", None);

    contender
        .start(true)
        .expect("retry refused handle after release");
    assert_capture(if scenario == "fresh_console" {
        (false, false)
    } else {
        contender_mode
    });
    // A late-created Console retains its nonterminal rendering capabilities
    // after the descriptors recover. It must still leave process stdio alone.
    let retry_calls = (scenario != "fresh_console").then_some(contender_calls.as_ref());
    checkpoint("CONTENDER_READY", retry_calls);
    contender.stop().expect("stop subsequent owner");
    assert_capture((false, false));
    checkpoint("CONTENDER_STOPPED", None);
}

struct FailFirstFlush(bool);

impl Write for FailFirstFlush {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        io::stdout().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        if std::mem::take(&mut self.0) {
            Err(io::Error::other("injected terminal setup failure"))
        } else {
            io::stdout().flush()
        }
    }
}

fn run_rollback_child(scenario: &str) {
    let next_console = test_console();
    if scenario == "setup_failure" {
        // This custom writer tests terminal-control rollback before capture.
        // Other scenarios exercise real process-stream ownership and release.
        let console = Console::builder()
            .width(80)
            .force_terminal(true)
            .file(Box::new(FailFirstFlush(true)))
            .build()
            .shared();
        let failed = Live::with_options(console, live_options(true, true));
        let error = failed.start(false).expect_err("terminal setup must fail");
        assert_eq!(error.to_string(), "injected terminal setup failure");
    } else {
        let failed = Live::with_options(test_console(), live_options(true, true))
            .get_renderable(|| std::panic::panic_any(97_u64));
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| failed.start(true)))
            .expect_err("initial renderer should unwind after installing redirects");
        assert_eq!(payload.downcast_ref::<u64>(), Some(&97));
    }
    assert_capture((false, false));
    checkpoint("ROLLBACK_READY", None);
    let (next, calls) = counted_live(next_console, (true, true), "RECOVERED_FRAME");
    next.start(true)
        .expect("failed startup releases process ownership");
    assert_capture((true, true));
    checkpoint("RECOVERED_READY", Some(&calls));
    next.stop().expect("stop recovered session");
    assert_capture((false, false));
    checkpoint("RECOVERED_STOPPED", None);
}

fn run_restart_child() {
    let console = test_console();
    let next_console = test_console();
    let handle = Arc::new(Mutex::new(None::<Live>));
    let callback_handle = Arc::clone(&handle);
    let calls = Arc::new(AtomicUsize::new(0));
    let render_calls = Arc::clone(&calls);
    let live = Live::with_options(console, live_options(true, true)).get_renderable(move || {
        render_calls.fetch_add(1, Ordering::SeqCst);
        let restarting = callback_handle.lock().unwrap().take();
        if let Some(live) = restarting {
            live.stop()
                .expect("initial callback stops its first session");
            live.start(false)
                .expect("startup guard must release its obsolete ownership lease");
        }
        Box::new(Text::new("RESTARTED_FRAME"))
    });
    *handle.lock().unwrap() = Some(live.clone());
    live.start(true)
        .expect("initial callback can establish a replacement session");
    assert!(calls.load(Ordering::SeqCst) >= 2);
    assert_capture((true, true));
    checkpoint("RESTARTED_READY", Some(&calls));
    live.stop().expect("stop replacement session");
    assert_capture((false, false));
    checkpoint("RESTARTED_STOPPED", None);

    let (next, next_calls) = counted_live(next_console, (true, true), "NEXT_OWNER_FRAME");
    next.start(true)
        .expect("another Console can claim ownership after callback restart");
    assert_capture((true, true));
    checkpoint("NEXT_OWNER_READY", Some(&next_calls));
    next.stop().expect("stop next independent owner");
    assert_capture((false, false));
    checkpoint("NEXT_OWNER_STOPPED", None);
}

fn receive_stream_control(expected: &str) {
    let mut input = String::new();
    io::stdin()
        .read_line(&mut input)
        .expect("receive stream test control");
    assert_eq!(input.trim_end(), expected);
}

fn write_capture(stdout: bool, bytes: &[u8]) {
    // Bypass Stdout's line buffer so a complete handshake and its incomplete
    // next line reach the pipe in one short atomic write. Drop the duplicated
    // descriptor before returning, so it cannot keep a stopped pipe open.
    let mut stream = if stdout {
        os_pipe::dup_stdout()
    } else {
        os_pipe::dup_stderr()
    }
    .expect("duplicate the currently captured descriptor");
    stream
        .write_all(bytes)
        .expect("write captured stream bytes");
}

fn run_stream_child(scenario: &str) {
    let live = Live::with_options(
        test_console(),
        LiveOptions {
            screen: false,
            ..live_options(true, true)
        },
    )
    .renderable(Text::new("PTY_STREAM_FRAME"));
    live.start(true).expect("start stream-fidelity display");
    assert_capture((true, true));
    receive_stream_control("begin");

    match scenario {
        "stream_lines" => {
            write_capture(true, b"PTY_LINES_PREFIX\nfragment-one");
            receive_stream_control("line_prefix");
            write_capture(true, b" fragment-two\r\n");
            receive_stream_control("line_complete");
            write_capture(false, b"\x1b[31mANSI_RED\x1b[0m\r\n");
            receive_stream_control("ansi_complete");
        }
        "stream_unicode" => {
            write_capture(true, b"PTY_STDOUT_PREFIX\n\xe7");
            receive_stream_control("stdout_prefix");
            write_capture(false, b"PTY_STDERR_PREFIX\n\xf0\x9f");
            receive_stream_control("stderr_prefix");
            write_capture(true, b"\x95\x8c STDOUT_COMPLETE\n");
            receive_stream_control("stdout_complete");
            write_capture(false, b"\x98\x80 STDERR_COMPLETE\n");
            receive_stream_control("stderr_complete");
        }
        "stream_invalid" => {
            write_capture(
                true,
                b"PTY_INVALID_PREFIX\ninvalid:\xff\nPTY_AFTER_INVALID\n",
            );
            receive_stream_control("invalid_complete");
            write_capture(false, b"PTY_AFTER_INVALID_STDERR\n");
            receive_stream_control("invalid_stderr");
        }
        _ => panic!("unknown stream-fidelity scenario: {scenario}"),
    }

    live.stop().expect("stop stream-fidelity display");
    assert_capture((false, false));
    checkpoint("STREAM_STOPPED", None);
}

fn run_self_stop_child() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let console = test_console();
    let next_console = test_console();
    let handle = Arc::new(Mutex::new(None::<Live>));
    let callback_handle = Arc::clone(&handle);
    let (paused_tx, paused_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let live = Live::with_options(console, live_options(true, true)).get_renderable(move || {
        let stopping = callback_handle.lock().unwrap().take();
        if let Some(live) = stopping {
            live.stop().expect("capture callback can stop its own Live");
            paused_tx.send(()).expect("report self-stop completion");
            release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(8))
                .expect("release paused capture callback");
        }
        Box::new(Text::new("retired frame"))
    });
    *handle.lock().unwrap() = Some(live.clone());
    let (contender, calls) = counted_live(next_console, (true, true), "SUCCESSOR_FRAME");
    live.start(false)
        .expect("start capture without invoking its callback");
    assert_capture((true, true));

    // LiveWriter receives its partial tail before printing the completed line,
    // which is what invokes the callback paused below.
    write_capture(true, b"PTY_SELF_STOP_LINE\nPTY_SELF_STOP_TAIL");
    paused_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("capture callback stopped its session and paused");
    assert_capture((false, false));
    let refusal = contender.start(true);
    if refusal.is_ok() {
        contender
            .stop()
            .expect("clean up unexpectedly admitted contender");
        let _ = release_tx.send(());
        panic!("self-stop released capture ownership before pending pump output finished");
    }
    assert_eq!(refusal.unwrap_err().kind(), io::ErrorKind::WouldBlock);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    checkpoint("PUMP_PAUSED", None);

    release_tx
        .send(())
        .expect("let the old pump finish its output");
    receive_stream_control("old_tail_seen");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match contender.start(true) {
            Ok(()) => break,
            Err(error) => {
                assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
                assert!(
                    Instant::now() < deadline,
                    "completed pump retained stdio ownership"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
    assert_capture((true, true));
    checkpoint("PUMP_SUCCESSOR_READY", Some(&calls));
    contender.stop().expect("stop the next independent owner");
    assert_capture((false, false));
    checkpoint("PUMP_SUCCESSOR_STOPPED", None);
}

#[cfg(target_os = "linux")]
fn run_descriptor_cycles_child() {
    fn descriptor_count() -> usize {
        std::fs::read_dir("/proc/self/fd")
            .expect("inspect this isolated child's descriptors")
            .count()
    }

    let console = test_console();
    let baseline = descriptor_count();
    checkpoint("DESCRIPTORS_BASELINE", None);
    for cycle in 0..18 {
        let mode = match cycle % 3 {
            0 => (true, false),
            1 => (false, true),
            _ => (true, true),
        };
        let live = Live::with_options(Arc::clone(&console), live_options(mode.0, mode.1))
            .renderable(Text::new("DESCRIPTOR_CYCLE_FRAME"));
        live.start(true).expect("start repeated capture");
        assert_capture(mode);
        live.stop().expect("stop repeated capture");
        assert_capture((false, false));
        assert_eq!(
            descriptor_count(),
            baseline,
            "capture cycle {cycle} leaked saved terminal or pipe descriptors"
        );
    }
    checkpoint("DESCRIPTORS_STOPPED", None);
}

#[cfg(target_os = "linux")]
fn run_descriptor_rollback_child() {
    let descriptor_count = || {
        std::fs::read_dir("/proc/self/fd")
            .expect("enumerate child descriptors")
            .fold(0, |count, entry| {
                entry.expect("read child descriptor");
                count + 1
            })
    };
    let console = test_console();
    let warmup = Live::with_options(console.clone(), live_options(true, true));
    warmup.start(false).expect("warm up capture");
    warmup.stop().expect("stop warmup capture");
    let baseline = descriptor_count();

    for mode in [(true, false), (false, true), (true, true)] {
        let calls = AtomicUsize::new(0);
        let failed = Live::with_options(console.clone(), live_options(mode.0, mode.1))
            .get_renderable(move || {
                if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                    std::panic::panic_any(73_u64);
                }
                Box::new(Text::new("startup rollback"))
            });
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| failed.start(true)))
            .expect_err("initial render must fail after installing capture");
        assert_eq!(payload.downcast_ref::<u64>(), Some(&73));
        assert_capture((false, false));
        assert_eq!(
            descriptor_count(),
            baseline,
            "failed {mode:?} startup retained a descriptor"
        );
    }
    checkpoint("DESCRIPTORS_ROLLBACK", None);
}

fn run_retained_writer_child(scenario: &str) {
    use std::process::Stdio;

    let mode = match scenario {
        "retained_stdout" => (true, false),
        "retained_stderr" => (false, true),
        "retained_both" | "inherited_writers" => (true, true),
        _ => panic!("unknown retained-writer scenario: {scenario}"),
    };
    let console = test_console();
    let successor_console = test_console();
    #[cfg(target_os = "linux")]
    let baseline_threads = std::fs::read_dir("/proc/self/task").unwrap().count();
    let live = Live::with_options(console, live_options(mode.0, mode.1))
        .renderable(Text::new("RETAINED_WRITER_FRAME"));
    live.start(true)
        .expect("start capture with retained writers");
    assert_capture(mode);

    // Keep captured writer references alive through stop and a later capture.
    // An inherited child waits on its private stdin, independently of either
    // captured stream and of the PTY harness's control channel.
    let held_stdout = mode
        .0
        .then(|| os_pipe::dup_stdout().expect("retain captured stdout"));
    let held_stderr = mode
        .1
        .then(|| os_pipe::dup_stderr().expect("retain captured stderr"));
    let mut child = (scenario == "inherited_writers").then(|| {
        Command::new("python3")
            .args([
                "-c",
                "import sys; print('PTY_INHERITED_WRITER_READY', flush=True); sys.stdin.buffer.read(1)",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn child retaining captured standard streams")
    });
    checkpoint("RETAINED_READY", None);
    live.stop()
        .expect("stop must not wait for retained writer EOF");
    assert_capture((false, false));
    #[cfg(target_os = "linux")]
    assert_eq!(
        std::fs::read_dir("/proc/self/task").unwrap().count(),
        baseline_threads,
        "stop detached a reader or pump instead of retiring its workers"
    );
    if let Some(child) = &mut child {
        assert!(
            child.try_wait().unwrap().is_none(),
            "the inherited writer must still be alive when stop returns"
        );
    }
    checkpoint("RETAINED_STOPPED", None);

    let successor = Live::with_options(successor_console, live_options(true, true))
        .renderable(Text::new("RETAINED_SUCCESSOR_FRAME"));
    successor
        .start(true)
        .expect("retired readers release capture ownership");
    assert_capture((true, true));
    successor.stop().expect("stop successor capture");
    assert_capture((false, false));

    drop((held_stdout, held_stderr));
    if let Some(mut child) = child {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"x")
            .expect("release child after both capture sessions stop");
        assert!(child.wait().expect("reap inherited writer child").success());
    }
    checkpoint("RETAINED_SUCCESSOR_STOPPED", None);
}

fn run_pending_output_child() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let (paused_tx, paused_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let release_rx = Mutex::new(release_rx);
    let callbacks = AtomicUsize::new(0);
    let live = Live::with_options(
        test_console(),
        LiveOptions {
            screen: false,
            ..live_options(true, true)
        },
    )
    .get_renderable(move || {
        if callbacks.fetch_add(1, Ordering::SeqCst) == 0 {
            paused_tx.send(()).expect("report paused pump callback");
            release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(8))
                .expect("release pending-output callback");
        }
        Box::new(Text::new("PENDING_OUTPUT_FRAME"))
    });
    live.start(false).expect("start without invoking callback");
    write_capture(true, b"PTY_PENDING_PRIME\n");
    paused_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("pump paused before pending data was written");
    for index in 0..512 {
        write_capture(true, format!("PTY_PENDING_OUT_{index:04}\n").as_bytes());
        write_capture(false, format!("PTY_PENDING_ERR_{index:04}\n").as_bytes());
    }
    write_capture(true, "PTY_PENDING_OUT_TAIL_界".as_bytes());
    write_capture(false, "PTY_PENDING_ERR_TAIL_😀".as_bytes());

    let (done_tx, done_rx) = mpsc::channel();
    let stopping = live.clone();
    let stopper = std::thread::spawn(move || {
        done_tx.send(stopping.stop()).unwrap();
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !io::stdout().is_terminal() || !io::stderr().is_terminal() {
        assert!(Instant::now() < deadline, "stop did not restore stdio");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        matches!(done_rx.try_recv(), Err(mpsc::TryRecvError::Empty)),
        "stop returned before the paused pump and pending output finished"
    );
    release_tx.send(()).expect("let pending output drain");
    done_rx
        .recv_timeout(Duration::from_secs(8))
        .expect("pending-output stop completes")
        .expect("pending-output stop succeeds");
    stopper.join().unwrap();
    assert_capture((false, false));
    checkpoint("PENDING_STOPPED", None);
}

const PTY_DRIVER: &str = r#"
import errno
import os
import pty
import select
import signal
import sys
import time


def global_timeout(_signal, _frame):
    raise TimeoutError('Live stdio PTY harness exceeded its 90-second deadline')


signal.signal(signal.SIGALRM, global_timeout)
signal.alarm(90)
BINARY = sys.argv[1]
TEST_NAME = sys.argv[2]
SCENARIOS = sys.argv[3].split()
SCENARIO_ENV = 'RICH_RUST_INTERNAL_LIVE_STDIO_PTY_SCENARIO'
CONTROLS = (b'\x1b[?25l', b'\x1b[?25h', b'\x1b[?1049h', b'\x1b[?1049l')


def run_case(scenario):
    pid, master = pty.fork()
    if pid == 0:
        env = os.environ.copy()
        env[SCENARIO_ENV] = scenario
        env['TERM'] = 'xterm-256color'
        env['NO_COLOR'] = '1'
        env['RUST_BACKTRACE'] = '0'
        if scenario == 'custom_output':
            env.pop('NO_COLOR', None)
            env['FORCE_COLOR'] = '0'
        os.execve(BINARY, [BINARY, '--exact', TEST_NAME,
                          '--nocapture', '--test-threads=1'], env)

    transcript = bytearray()
    status = None
    eof = False

    def collect(timeout):
        nonlocal eof
        if eof:
            return
        ready, _, _ = select.select([master], [], [], timeout)
        if not ready:
            return
        try:
            chunk = os.read(master, 65536)
        except OSError as error:
            if error.errno != errno.EIO:
                raise
            chunk = b''
        if chunk:
            transcript.extend(chunk)
        else:
            eof = True

    def read_until(marker, start=0):
        deadline = time.monotonic() + 8
        while marker not in transcript[start:]:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or eof:
                raise AssertionError(
                    f'{scenario}: missing {marker!r}; terminal transcript={bytes(transcript)!r}'
                )
            collect(min(remaining, 0.1))
        return transcript.index(marker, start) + len(marker)

    def checkpoint(stage, expected_controls):
        read_until(f'PTY_{stage}_OUT'.encode())
        read_until(f'PTY_{stage}_ERR'.encode())
        counts = tuple(transcript.count(control) for control in CONTROLS)
        assert counts == expected_controls, (
            f'{scenario}/{stage}: changed terminal ownership; '
            f'cursor-hide/show and alternate-enter/leave counts {counts}, '
            f'expected {expected_controls}; transcript={bytes(transcript)!r}'
        )
        os.write(master, stage.encode() + b'\n')

    def wait_for_exit():
        nonlocal status
        deadline = time.monotonic() + 8
        while True:
            done, child_status = os.waitpid(pid, os.WNOHANG)
            if done:
                status = child_status
                while not eof and select.select([master], [], [], 0)[0]:
                    collect(0)
                return child_status
            if time.monotonic() >= deadline:
                raise TimeoutError(f'{scenario}: child did not exit after final checkpoint')
            collect(0.05)

    try:
        if scenario == 'custom_output':
            checkpoint('CUSTOM_DEFAULT_OWNER', (1, 0, 1, 0))
            checkpoint('CUSTOM_DEFAULT_DONE', (1, 1, 1, 1))
            checkpoint('CUSTOM_FORCED_OWNER', (2, 1, 2, 1))
            checkpoint('CUSTOM_FORCED_DONE', (2, 2, 2, 2))
            for marker in [b'CUSTOM_STYLE', b'CUSTOM_INITIAL', b'CUSTOM_LOG', b'CUSTOM_FINAL', b'CUSTOM_OWNED']:
                assert marker not in transcript, f'custom output escaped into process stdio: {marker!r}'
            for marker in [b'CUSTOM_STDOUT_UNTOUCHED\r\n', b'CUSTOM_STDERR_UNTOUCHED\r\n']:
                assert transcript.count(marker) == 2, f'process output changed destination: {marker!r}'
        elif scenario == 'noninteractive_output':
            checkpoint('NONINTERACTIVE_READY', (0, 0, 0, 0))
            checkpoint('NONINTERACTIVE_STOPPED', (0, 0, 0, 0))
            checkpoint('NONINTERACTIVE_WITH_OWNER', (1, 0, 1, 0))
            checkpoint('NONINTERACTIVE_OWNER_STOPPED', (1, 1, 1, 1))
            for marker in [b'FILE_INITIAL', b'FILE_LOG', b'FILE_FINAL', b'FILE_WHILE_OWNED', b'FILE_AGAIN']:
                assert marker not in transcript, f'file output escaped into process stdio: {marker!r}'
        elif scenario == 'descriptor_cycles':
            checkpoint('DESCRIPTORS_BASELINE', (0, 0, 0, 0))
            checkpoint('DESCRIPTORS_STOPPED', (18, 18, 18, 18))
        elif scenario == 'descriptor_rollback':
            # One warmup and three failed initial renders.
            checkpoint('DESCRIPTORS_ROLLBACK', (4, 4, 4, 4))
        elif scenario.startswith('lock_'):
            read_until(b'PTY_LOCK_OPERATION_COMPLETE\r\n')
            checkpoint('LOCK_ORDER_STOPPED', (1, 1, 0, 0))
            assert transcript.count(b'PTY_LOCK_BUFFERED_TAIL\r\n') == 1, (
                f'{scenario}: buffered standard output was lost or duplicated'
            )
        elif scenario.startswith('retained_') or scenario == 'inherited_writers':
            if scenario == 'inherited_writers':
                read_until(b'PTY_INHERITED_WRITER_READY\r\n')
            checkpoint('RETAINED_READY', (1, 0, 1, 0))
            checkpoint('RETAINED_STOPPED', (1, 1, 1, 1))
            checkpoint('RETAINED_SUCCESSOR_STOPPED', (2, 2, 2, 2))
        elif scenario == 'pending_output':
            checkpoint('PENDING_STOPPED', (1, 1, 0, 0))
            for stream in ('OUT', 'ERR'):
                for index in range(512):
                    marker = f'PTY_PENDING_{stream}_{index:04}\r\n'.encode()
                    assert transcript.count(marker) == 1, (
                        f'{scenario}: lost or duplicated pending output {marker!r}'
                    )
            for marker in ('PTY_PENDING_PRIME', 'PTY_PENDING_OUT_TAIL_界',
                           'PTY_PENDING_ERR_TAIL_😀'):
                assert transcript.count((marker + '\r\n').encode()) == 1, (
                    f'{scenario}: lost or duplicated complete line or Unicode tail {marker!r}'
                )
        elif scenario == 'pump_self_stop':
            checkpoint('PUMP_PAUSED', (1, 1, 1, 1))
            read_until(b'PTY_SELF_STOP_LINE\r\n')
            read_until(b'PTY_SELF_STOP_TAIL\r\n')
            assert transcript.count(b'PTY_SELF_STOP_LINE') == 1, 'completed line was duplicated'
            assert transcript.count(b'PTY_SELF_STOP_TAIL') == 1, 'pending tail was duplicated'
            os.write(master, b'old_tail_seen\n')
            checkpoint('PUMP_SUCCESSOR_READY', (2, 1, 2, 1))
            checkpoint('PUMP_SUCCESSOR_STOPPED', (2, 2, 2, 2))
        elif scenario.startswith('stream_'):
            frame = b'PTY_STREAM_FRAME'
            read_until(frame)
            os.write(master, b'begin\n')
            if scenario == 'stream_lines':
                prefix_end = read_until(b'PTY_LINES_PREFIX\r\n')
                frame_end = read_until(frame, prefix_end)
                assert b'fragment-one' not in transcript[prefix_end:frame_end], (
                    'a partial line was printed before its newline'
                )
                os.write(master, b'line_prefix\n')
                line_end = read_until(b'fragment-one fragment-two\r\n')
                read_until(frame, line_end)
                os.write(master, b'line_complete\n')
                ansi_start = len(transcript)
                ansi_end = read_until(b'ANSI_RED\r\n', ansi_start)
                read_until(frame, ansi_end)
                assert b'\x1b[31m' not in transcript[ansi_start:], (
                    'captured ANSI bypassed Console color policy'
                )
                assert b'\r\r\n' not in transcript, 'CRLF was not normalized before output'
                os.write(master, b'ansi_complete\n')
            elif scenario == 'stream_unicode':
                prefix_end = read_until(b'PTY_STDOUT_PREFIX\r\n')
                read_until(frame, prefix_end)
                os.write(master, b'stdout_prefix\n')
                prefix_end = read_until(b'PTY_STDERR_PREFIX\r\n')
                read_until(frame, prefix_end)
                os.write(master, b'stderr_prefix\n')
                line_end = read_until('界 STDOUT_COMPLETE\r\n'.encode())
                read_until(frame, line_end)
                os.write(master, b'stdout_complete\n')
                line_end = read_until('😀 STDERR_COMPLETE\r\n'.encode())
                read_until(frame, line_end)
                assert '�'.encode() not in transcript, 'independent UTF-8 tails were corrupted'
                os.write(master, b'stderr_complete\n')
            else:
                line_end = read_until(b'PTY_AFTER_INVALID\r\n')
                read_until(frame, line_end)
                assert 'invalid:�\r\n'.encode() in transcript, (
                    'invalid UTF-8 was not replaced within its own line'
                )
                os.write(master, b'invalid_complete\n')
                line_end = read_until(b'PTY_AFTER_INVALID_STDERR\r\n')
                read_until(frame, line_end)
                os.write(master, b'invalid_stderr\n')
            checkpoint('STREAM_STOPPED', (1, 1, 0, 0))
        elif scenario.startswith('shutdown_'):
            checkpoint('SHUTDOWN_READY', (1, 0, 1, 0))
            checkpoint('SHUTDOWN_STOPPED', (1, 1, 1, 1))
            for stream in ('OUT', 'ERR'):
                for index in range(512):
                    marker = f'PTY_DRAIN_{stream}_{index:04}\r\n'.encode()
                    assert transcript.count(marker) == 1, (
                        f'{scenario}: lost or duplicated pending output {marker!r}'
                    )
                tail = f'PTY_DRAIN_{stream}_TAIL_�\r\n'.encode()
                assert transcript.count(tail) == 1, (
                    f'{scenario}: incomplete UTF-8 tail was not flushed exactly once'
                )
            checkpoint('SHUTDOWN_SUCCESSOR_READY', (2, 1, 2, 1))
            checkpoint('SHUTDOWN_SUCCESSOR_STOPPED', (2, 2, 2, 2))
        elif scenario == 'initial_restart':
            checkpoint('RESTARTED_READY', (2, 1, 2, 1))
            checkpoint('RESTARTED_STOPPED', (2, 2, 2, 2))
            checkpoint('NEXT_OWNER_READY', (3, 2, 3, 2))
            checkpoint('NEXT_OWNER_STOPPED', (3, 3, 3, 3))
        elif scenario in ('setup_failure', 'initial_panic'):
            hides = 0 if scenario == 'setup_failure' else 1
            checkpoint('ROLLBACK_READY', (hides, 1, 1, 1))
            checkpoint('RECOVERED_READY', (hides + 1, 1, 2, 1))
            checkpoint('RECOVERED_STOPPED', (hides + 1, 2, 2, 2))
        else:
            checkpoint('OWNER_READY', (1, 0, 1, 0))
            checkpoint('REFUSED', (1, 0, 1, 0))
            if scenario == 'nested':
                checkpoint('OWNER_RETIRED', (1, 0, 1, 0))
            checkpoint('OWNER_STOPPED', (1, 1, 1, 1))
            if scenario == 'fresh_console':
                # This Console cached nonterminal capabilities while stdout was
                # redirected, so neither session may capture or change the screen.
                checkpoint('CONTENDER_READY', (1, 1, 1, 1))
                checkpoint('CONTENDER_STOPPED', (1, 1, 1, 1))
            else:
                checkpoint('CONTENDER_READY', (2, 1, 2, 1))
                checkpoint('CONTENDER_STOPPED', (2, 2, 2, 2))
        status = wait_for_exit()
        assert os.WIFEXITED(status) and os.WEXITSTATUS(status) == 0, (
            f'{scenario}: child failed; terminal transcript={bytes(transcript)!r}'
        )
        print(f'PASS Live stdio PTY {scenario}')
    finally:
        if status is None:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                os.waitpid(pid, 0)
            except ChildProcessError:
                pass
        os.close(master)


for scenario in SCENARIOS:
    run_case(scenario)
"#;

fn run_pty_harness(test_name: &str, scenarios: &str) {
    let binary = std::env::current_exe().expect("locate Live terminal integration-test executable");
    let output = match Command::new("python3")
        .args(["-c", PTY_DRIVER])
        .arg(binary)
        .args([test_name, scenarios])
        .output()
    {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            eprintln!("SKIP Live stdio terminal regression: python3 is unavailable");
            return;
        }
        Err(error) => panic!("could not launch Live stdio terminal regression: {error}"),
    };
    assert!(
        output.status.success(),
        "Live stdio terminal regression failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn live_custom_writer_preserves_destination_and_explicit_formatting() {
    if std::env::var_os(CHILD_SCENARIO).is_some() {
        run_custom_output_child();
    } else {
        run_pty_harness(
            "live_custom_writer_preserves_destination_and_explicit_formatting",
            "custom_output",
        );
    }
}

#[test]
fn live_noninteractive_output_does_not_capture_terminal() {
    if std::env::var_os(CHILD_SCENARIO).is_some() {
        run_noninteractive_output_child();
    } else {
        run_pty_harness(
            "live_noninteractive_output_does_not_capture_terminal",
            "noninteractive_output",
        );
    }
}

#[test]
fn live_stdio_terminal_ownership() {
    if let Ok(scenario) = std::env::var(CHILD_SCENARIO) {
        match scenario.as_str() {
            "setup_failure" | "initial_panic" => run_rollback_child(&scenario),
            "initial_restart" => run_restart_child(),
            _ => run_ownership_child(&scenario),
        }
        return;
    }
    run_pty_harness(
        "live_stdio_terminal_ownership",
        "both stdout_stdout stderr_stderr stdout_stderr stderr_stdout fresh_console nested setup_failure initial_panic initial_restart",
    );
}

fn run_stream_test(test_name: &str, scenario: &str) {
    if std::env::var_os(CHILD_SCENARIO).is_some() {
        run_stream_child(scenario);
    } else {
        run_pty_harness(test_name, scenario);
    }
}

#[test]
fn live_stdio_stream_lines() {
    run_stream_test("live_stdio_stream_lines", "stream_lines");
}

#[test]
fn live_stdio_stream_unicode() {
    run_stream_test("live_stdio_stream_unicode", "stream_unicode");
}

#[test]
fn live_stdio_stream_invalid() {
    run_stream_test("live_stdio_stream_invalid", "stream_invalid");
}

#[test]
fn live_stdio_self_stop_retains_ownership_until_pump_finishes() {
    if std::env::var_os(CHILD_SCENARIO).is_some() {
        run_self_stop_child();
    } else {
        run_pty_harness(
            "live_stdio_self_stop_retains_ownership_until_pump_finishes",
            "pump_self_stop",
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn live_stdio_repeated_cycles_release_descriptors() {
    if std::env::var_os(CHILD_SCENARIO).is_some() {
        run_descriptor_cycles_child();
    } else {
        run_pty_harness(
            "live_stdio_repeated_cycles_release_descriptors",
            "descriptor_cycles",
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn live_stdio_failed_start_releases_saved_descriptors() {
    if std::env::var_os(CHILD_SCENARIO).is_some() {
        run_descriptor_rollback_child();
    } else {
        run_pty_harness(
            "live_stdio_failed_start_releases_saved_descriptors",
            "descriptor_rollback",
        );
    }
}

fn run_shutdown_child(scenario: &str) {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let next_console = test_console();
    let live = Live::with_options(test_console(), live_options(true, true))
        .renderable(Text::new("SHUTDOWN_FRAME"));
    live.start(true).expect("start shutdown regression capture");
    assert_capture((true, true));

    let (mut stdout_copy, mut stderr_copy, mut child) = match scenario {
        "shutdown_duplicate" => (
            Some(os_pipe::dup_stdout().expect("retain a captured stdout writer")),
            Some(os_pipe::dup_stderr().expect("retain a captured stderr writer")),
            None,
        ),
        "shutdown_inherited" => {
            let child = Command::new("python3")
                .args([
                    "-c",
                    concat!(
                        "import os, sys\n",
                        "sys.stdin.buffer.read(1)\n",
                        "for fd in (1, 2):\n",
                        "    try:\n",
                        "        os.write(fd, b'late inherited output')\n",
                        "    except BrokenPipeError:\n",
                        "        pass\n",
                        "    else:\n",
                        "        sys.exit(1)\n",
                    ),
                ])
                .stdin(Stdio::piped())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit())
                .spawn()
                .expect("spawn a quiet child inheriting both captured writers");
            (None, None, Some(child))
        }
        _ => panic!("unknown shutdown regression scenario: {scenario}"),
    };
    checkpoint("SHUTDOWN_READY", None);
    if let Some(child) = &mut child {
        assert!(child.try_wait().unwrap().is_none());
    }

    // More than a reader buffer, with no handshake between
    // the final write and stop. The drain must retain queued chunks, pending
    // kernel bytes and the independently buffered incomplete Unicode tails.
    for (stdout, label, tail) in [
        (true, "OUT", b"\xe2\x82".as_slice()),
        (false, "ERR", b"\xf0\x9f".as_slice()),
    ] {
        let mut bytes = Vec::new();
        for index in 0..512 {
            writeln!(&mut bytes, "PTY_DRAIN_{label}_{index:04}").unwrap();
        }
        write!(&mut bytes, "PTY_DRAIN_{label}_TAIL_").unwrap();
        bytes.extend_from_slice(tail);
        write_capture(stdout, &bytes);
    }

    let started = Instant::now();
    live.stop()
        .expect("shutdown must not require retained captured writers to close");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "shutdown waited for writer EOF instead of cancelling its readers"
    );
    assert_capture((false, false));
    for writer in [&mut stdout_copy, &mut stderr_copy].into_iter().flatten() {
        assert_eq!(
            writer.write(b"late duplicate output").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe,
            "completed shutdown left a pipe reader alive"
        );
    }
    if let Some(child) = &mut child {
        assert!(
            child.try_wait().unwrap().is_none(),
            "inherited-writer child must remain alive throughout shutdown"
        );
    }
    checkpoint("SHUTDOWN_STOPPED", None);

    // A successor must acquire ownership while the old writers still exist.
    // No detached reader or pump may keep the old capture session alive.
    let (successor, calls) = counted_live(next_console, (true, true), "SUCCESSOR_FRAME");
    successor
        .start(true)
        .expect("shutdown released ownership without waiting for inherited writers");
    checkpoint("SHUTDOWN_SUCCESSOR_READY", Some(&calls));
    successor.stop().expect("stop successor capture");
    assert_capture((false, false));
    checkpoint("SHUTDOWN_SUCCESSOR_STOPPED", None);

    drop(stdout_copy);
    drop(stderr_copy);
    if let Some(mut child) = child {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"x")
            .expect("release inherited-writer child after both captures stop");
        assert!(child.wait().unwrap().success());
    }
}

#[test]
fn live_stdio_shutdown_drains_and_releases_readers() {
    if let Ok(scenario) = std::env::var(CHILD_SCENARIO) {
        run_shutdown_child(&scenario);
    } else {
        run_pty_harness(
            "live_stdio_shutdown_drains_and_releases_readers",
            "shutdown_duplicate shutdown_inherited",
        );
    }
}

fn run_lock_order_child(scenario: &str) {
    use std::sync::mpsc;
    use std::time::Duration;

    if let Some(destination) = scenario.strip_prefix("lock_stopper_") {
        let stderr = destination.starts_with("stderr");
        let both = destination.ends_with("both");
        let console = Console::builder().stderr(stderr).build().shared();
        let live = Live::with_options(
            console,
            LiveOptions {
                screen: false,
                ..live_options(both || stderr, both || !stderr)
            },
        );
        live.start(false).unwrap();
        // A tail is delivered only when the reader and pump finish draining.
        // Hold the destination lock on the very thread which joins the pump.
        if stderr {
            let lock = io::stderr().lock();
            io::stdout().write_all(b"PTY_LOCK_BUFFERED_TAIL").unwrap();
            live.stop().unwrap();
            drop(lock);
        } else {
            let lock = io::stdout().lock();
            io::stderr().write_all(b"PTY_LOCK_BUFFERED_TAIL").unwrap();
            live.stop().unwrap();
            drop(lock);
        }
        println!("PTY_LOCK_OPERATION_COMPLETE");
        checkpoint("LOCK_ORDER_STOPPED", None);
        return;
    }

    fn exercise_locked_stream(
        mut stream: impl Write,
        console: Arc<Console>,
        live: Live,
        rendered: mpsc::Receiver<()>,
        print: bool,
    ) {
        // Stdout retains this unterminated text in its Rust line buffer.
        // Stderr delivers it to the capture pipe's independent partial line.
        stream.write_all(b"PTY_LOCK_BUFFERED_TAIL").unwrap();
        let stopping = live.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let stopper = std::thread::spawn(move || {
            done_tx.send(stopping.stop()).unwrap();
        });
        rendered
            .recv_timeout(Duration::from_secs(2))
            .expect("stop must reach its final renderer");
        // The stopper has retired its registration and must wait for our
        // standard-stream lock before it can flush. While waiting it must not
        // retain either the override mutex or the Live transition mutex.
        assert!(matches!(
            done_rx.recv_timeout(Duration::from_millis(100)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        if print {
            console.print_plain("PTY_LOCK_OPERATION_COMPLETE");
        } else {
            live.stop()
                .expect("a retired handle remains stoppable while its stream is locked");
            console.print_plain("PTY_LOCK_OPERATION_COMPLETE");
        }
        drop(stream);
        done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("stop must finish after the standard-stream lock is released")
            .expect("captured stdio restoration succeeds");
        stopper.join().unwrap();
        assert_capture((false, false));
        checkpoint("LOCK_ORDER_STOPPED", None);
    }

    let console = test_console();
    let (rendered_tx, rendered_rx) = mpsc::channel();
    let calls = AtomicUsize::new(0);
    let live = Live::with_options(
        Arc::clone(&console),
        LiveOptions {
            screen: false,
            ..live_options(true, true)
        },
    )
    .get_renderable(move || {
        if calls.fetch_add(1, Ordering::SeqCst) == 0 {
            rendered_tx.send(()).unwrap();
        }
        Box::new(Text::new("LOCK_ORDER_FRAME"))
    });
    live.start(false).expect("start lock-order capture");
    match scenario {
        "lock_stdout_console" | "lock_stdout_live" => exercise_locked_stream(
            io::stdout().lock(),
            console,
            live,
            rendered_rx,
            scenario == "lock_stdout_console",
        ),
        "lock_stderr_live" => {
            exercise_locked_stream(io::stderr().lock(), console, live, rendered_rx, false);
        }
        _ => panic!("unknown standard-stream lock scenario: {scenario}"),
    }
}

#[test]
fn live_stdio_shutdown_retires_readers_with_retained_writers() {
    if let Ok(scenario) = std::env::var(CHILD_SCENARIO) {
        run_retained_writer_child(&scenario);
    } else {
        run_pty_harness(
            "live_stdio_shutdown_retires_readers_with_retained_writers",
            "retained_stdout retained_stderr retained_both inherited_writers",
        );
    }
}

#[test]
fn live_stdio_stop_does_not_invert_standard_stream_locks() {
    if let Ok(scenario) = std::env::var(CHILD_SCENARIO) {
        run_lock_order_child(&scenario);
    } else {
        run_pty_harness(
            "live_stdio_stop_does_not_invert_standard_stream_locks",
            "lock_stdout_console lock_stdout_live lock_stderr_live lock_stopper_stdout_both lock_stopper_stderr_both lock_stopper_stdout_other lock_stopper_stderr_other",
        );
    }
}

#[test]
fn live_stdio_shutdown_drains_pending_output_and_unicode_tails() {
    if std::env::var_os(CHILD_SCENARIO).is_some() {
        run_pending_output_child();
    } else {
        run_pty_harness(
            "live_stdio_shutdown_drains_pending_output_and_unicode_tails",
            "pending_output",
        );
    }
}
