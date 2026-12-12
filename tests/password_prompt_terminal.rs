//! Password input through an actual terminal, including echo and mode ownership.
//!
//! Python's standard-library PTY support drives this integration-test binary in
//! child processes. Keeping each case in its own terminal also isolates Crossterm's
//! process-wide raw-mode state from the rest of the test suite.

#![cfg(unix)]
#![forbid(unsafe_code)]

use std::io::{self, Read, Write};
use std::process::Command;

use crossterm::terminal::{disable_raw_mode, enable_raw_mode, is_raw_mode_enabled};
use rich_rust::Console;
use rich_rust::interactive::{InputOptions, Prompt, PromptError};

const CHILD_SCENARIO: &str = "RICH_RUST_INTERNAL_PASSWORD_PTY_SCENARIO";
const DEFAULT_SECRET: &str = "stored-secret-731  ";

fn test_console() -> Console {
    Console::builder()
        .force_terminal(true)
        .width(80)
        .markup(false)
        .highlight(false)
        .emoji(false)
        .build()
}

fn receive_control(expected: &str) {
    io::stdout().flush().expect("flush readiness marker");
    let mut input = String::new();
    io::stdin()
        .read_line(&mut input)
        .expect("receive harness control");
    assert!(input.trim_end() == expected, "unexpected harness control");
}

struct FailedOutput {
    fail_flush: bool,
}

impl Write for FailedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.fail_flush {
            Ok(bytes.len())
        } else {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "password output failed",
            ))
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "password output failed",
        ))
    }
}

fn run_terminal_child(scenario: &str) {
    if scenario == "pipe" {
        let hidden = InputOptions {
            password: true,
            ..InputOptions::default()
        };
        assert!(matches!(
            test_console().input_with_options("Password-input-ready: ", &hidden),
            Err(PromptError::NotInteractive)
        ));
        let result = Prompt::new("Password-input-ready")
            .password(true)
            .default(DEFAULT_SECRET)
            .markup(false)
            .ask(&test_console());
        assert!(
            matches!(result, Err(PromptError::NotInteractive)),
            "a forced terminal console must not permit plaintext password input from a pipe"
        );
        let mut remaining = String::new();
        io::stdin()
            .read_to_string(&mut remaining)
            .expect("read untouched pipe input after rejection");
        assert!(
            remaining == "pipe-secret-731\n",
            "rejecting a nonterminal password must not consume input"
        );
        println!("PTY_PIPE_OK");
        return;
    }

    println!("PTY_INITIAL_READY");
    receive_control("begin");

    let output_failure = scenario.starts_with("output_");
    let existing_raw = scenario.ends_with("existing_raw");
    if existing_raw {
        enable_raw_mode().expect("establish caller-owned raw mode");
    }
    if output_failure && existing_raw {
        println!("PTY_CALLER_RAW_READY");
        receive_control("continue");
    }
    let console = if output_failure {
        Console::builder()
            .force_terminal(true)
            .width(80)
            .no_color()
            .markup(false)
            .highlight(false)
            .emoji(false)
            .file(Box::new(FailedOutput {
                fail_flush: scenario.starts_with("output_flush"),
            }))
            .build()
    } else {
        test_console()
    };
    let limit = if matches!(scenario, "byte_limit" | "overlength") {
        4
    } else {
        64
    };
    let prompt = Prompt::new("Password-input-ready")
        .password(true)
        .default(DEFAULT_SECRET)
        .show_default(true)
        .markup(false)
        .max_length(limit);
    // The driver rejects any fixture secret in the entire transcript, so this
    // independently checks Debug redaction and prompt/default rendering.
    println!("PTY_DEBUG:{prompt:?}");

    let result = if scenario == "console_input" {
        console.input_with_options(
            "Password-input-ready: ",
            &InputOptions {
                password: true,
                max_length: limit,
                ..InputOptions::default()
            },
        )
    } else {
        prompt.ask(&console)
    };
    let matched = match (scenario, result) {
        ("unicode" | "console_input", Ok(value)) => value == "typed-secret-731🔒  ",
        ("default", Ok(value)) => value == DEFAULT_SECRET,
        ("byte_limit", Ok(value)) => value == "界a",
        ("interrupt", Err(PromptError::Io(error))) => error.kind() == io::ErrorKind::Interrupted,
        ("eof", Err(PromptError::Eof)) => true,
        ("overlength", Err(PromptError::InputTooLong { limit, received })) => {
            limit == 4 && received > limit
        }
        ("existing_raw", Ok(value)) => value == "raw-secret-731",
        (_, Err(PromptError::Io(error))) if output_failure => {
            error.kind() == io::ErrorKind::BrokenPipe
                && error.to_string() == "password output failed"
        }
        _ => false,
    };
    assert!(matched, "unexpected password result in {scenario}");
    assert_eq!(
        is_raw_mode_enabled().expect("read mode after prompt"),
        existing_raw,
        "password prompt changed caller's raw-mode ownership"
    );

    if scenario == "overlength" {
        println!("PTY_OVERFLOW_RESTORED");
        receive_control("continue");
        let next = Prompt::new("Next-password-input-ready")
            .password(true)
            .markup(false)
            .ask(&console);
        assert!(
            matches!(next, Ok(value) if value == "next-secret-731"),
            "overlong input leaked into the following prompt"
        );
        assert!(!is_raw_mode_enabled().expect("read mode after second prompt"));
    }

    println!("PTY_RESULT_READY");
    // Keep the process alive so the driver checks termios before process exit
    // or our explicit cleanup can hide a restoration error.
    receive_control("release");
    if existing_raw {
        disable_raw_mode().expect("restore caller-owned raw mode after observation");
    }
}

const PTY_DRIVER: &str = r#"
import errno
import os
import pty
import select
import signal
import subprocess
import sys
import termios
import time


def global_timeout(_signal, _frame):
    raise TimeoutError('password PTY harness exceeded its 60-second deadline')


signal.signal(signal.SIGALRM, global_timeout)
signal.alarm(60)

BINARY = sys.argv[1]
SCENARIO_ENV = 'RICH_RUST_INTERNAL_PASSWORD_PTY_SCENARIO'
PROMPT = b'Password-input-ready: '
NEXT_PROMPT = b'Next-password-input-ready: '
FORBIDDEN = (b'secret-731', '界'.encode(), '😀'.encode(), '🔒'.encode())


def check_hidden(transcript):
    assert all(secret not in transcript for secret in FORBIDDEN), (
        'password bytes or the configured default escaped into terminal output'
    )


def run_case(scenario):
    pid, master = pty.fork()
    if pid == 0:
        env = os.environ.copy()
        env[SCENARIO_ENV] = scenario
        env['TERM'] = 'xterm-256color'
        env['NO_COLOR'] = '1'
        os.execve(BINARY, [BINARY, '--exact', 'password_prompt_terminal_behaviors',
                          '--nocapture', '--test-threads=1'], env)

    transcript = bytearray()
    status = None
    eof = False

    def collect(timeout):
        nonlocal eof
        if eof:
            select.select([], [], [], timeout)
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
            check_hidden(transcript)
        else:
            eof = True

    def read_until(marker):
        deadline = time.monotonic() + 8
        while marker not in transcript:
            remaining = deadline - time.monotonic()
            if remaining <= 0 or eof:
                raise AssertionError(
                    f'{scenario}: missing {marker!r}; terminal transcript={bytes(transcript)!r}'
                )
            collect(min(remaining, 0.1))

    def assert_secret_mode():
        attrs = termios.tcgetattr(master)
        assert attrs[3] & (termios.ECHO | termios.ICANON) == 0, (
            f'{scenario}: terminal echo/canonical input still active after actual prompt'
        )
        return attrs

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
                raise TimeoutError(f'{scenario}: child did not exit after release')
            collect(0.05)

    try:
        read_until(b'PTY_INITIAL_READY')
        initial_mode = termios.tcgetattr(master)
        os.write(master, b'begin\n')
        # Wait for the library's actual prompt, not merely a marker printed
        # before ask(): typing earlier can race with disabling terminal echo.
        if scenario.startswith('output_'):
            prompt_mode = initial_mode
            if scenario.endswith('existing_raw'):
                read_until(b'PTY_CALLER_RAW_READY')
                prompt_mode = assert_secret_mode()
                os.write(master, b'continue\n')
            # No answer is supplied. An ignored output error would block in
            # event::read instead of reaching PTY_RESULT_READY below.
        else:
            read_until(PROMPT)
            prompt_mode = assert_secret_mode()

        if scenario in ('unicode', 'console_input'):
            os.write(master, 'typed-secret-731界'.encode() + b'\x7f'
                     + '🔒x'.encode() + b'\x08  \r')
        elif scenario == 'default':
            os.write(master, b'\r')
        elif scenario == 'byte_limit':
            os.write(master, '界a\r'.encode())
        elif scenario == 'interrupt':
            os.write(master, b'cancel-secret-731\x03')
        elif scenario == 'eof':
            os.write(master, b'\x04')
        elif scenario == 'overlength':
            os.write(master, '界😀secret-731'.encode())
            # Exceeding the byte limit must keep echo disabled and consume the
            # rest of this line before reporting an error to its caller.
            deadline = time.monotonic() + 0.15
            while time.monotonic() < deadline:
                collect(max(0, min(0.05, deadline - time.monotonic())))
                assert b'PTY_OVERFLOW_RESTORED' not in transcript, (
                    'overlong secret returned before its Enter terminator'
                )
                assert_secret_mode()
            os.write(master, b'\r')
            read_until(b'PTY_OVERFLOW_RESTORED')
            assert termios.tcgetattr(master) == initial_mode, 'overflow did not restore termios'
            os.write(master, b'continue\n')
            read_until(NEXT_PROMPT)
            assert_secret_mode()
            os.write(master, b'next-secret-731\r')
        elif scenario == 'existing_raw':
            os.write(master, b'raw-secret-731\r')
        elif scenario.startswith('output_'):
            pass
        else:
            raise AssertionError(f'unknown scenario {scenario}')

        read_until(b'PTY_RESULT_READY')
        expected_mode = prompt_mode if scenario.endswith('existing_raw') else initial_mode
        assert termios.tcgetattr(master) == expected_mode, (
            f'{scenario}: password operation failed to restore exact terminal settings'
        )
        check_hidden(transcript)
        os.write(master, b'release\n')
        status = wait_for_exit()
        assert os.WIFEXITED(status) and os.WEXITSTATUS(status) == 0, (
            f'{scenario}: child failed; terminal transcript={bytes(transcript)!r}'
        )
        print(f'PASS password PTY {scenario}')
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


for scenario in ('unicode', 'console_input', 'default', 'byte_limit', 'interrupt', 'eof',
                 'overlength', 'existing_raw', 'output_write', 'output_flush',
                 'output_write_existing_raw', 'output_flush_existing_raw'):
    run_case(scenario)

env = os.environ.copy()
env[SCENARIO_ENV] = 'pipe'
env['TERM'] = 'xterm-256color'
env['NO_COLOR'] = '1'
pipe_child = subprocess.run(
    [BINARY, '--exact', 'password_prompt_terminal_behaviors', '--nocapture', '--test-threads=1'],
    input=b'pipe-secret-731\n', capture_output=True, timeout=8, env=env
)
pipe_output = pipe_child.stdout + pipe_child.stderr
check_hidden(pipe_output)
assert pipe_child.returncode == 0, f'pipe child failed: {pipe_output!r}'
assert PROMPT not in pipe_output, 'nonterminal password attempted to print an input prompt'
assert b'PTY_PIPE_OK' in pipe_output, 'nonterminal password probe did not complete'
print('PASS password pipe rejects input before printing or reading')
"#;

#[test]
fn password_prompt_terminal_behaviors() {
    if let Ok(scenario) = std::env::var(CHILD_SCENARIO) {
        run_terminal_child(&scenario);
        return;
    }

    let binary = std::env::current_exe().expect("locate integration-test executable");
    let output = match Command::new("python3")
        .args(["-c", PTY_DRIVER])
        .arg(binary)
        .output()
    {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            eprintln!("SKIP password terminal regression: python3 is unavailable");
            return;
        }
        Err(error) => panic!("could not launch password terminal regression: {error}"),
    };
    assert!(
        output.status.success(),
        "password terminal regression failed:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
