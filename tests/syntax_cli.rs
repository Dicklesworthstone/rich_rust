#![cfg(feature = "syntax")]

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn viewer() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_rich-syntax"));
    command
        .env_remove("NO_COLOR")
        .env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .env("TERM", "xterm-256color");
    command
}

fn pipe(args: &[&str], input: &[u8]) -> Output {
    pipe_to(viewer().args(args), input)
}

fn pipe_to(command: &mut Command, input: &[u8]) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn local_viewer() -> Command {
    let mut command = viewer();
    command.env("COLORTERM", "truecolor").args([
        "--theme",
        "Pulse",
        "--syntax-dir",
        "tests/fixtures/syntax",
        "--theme-dir=tests/fixtures/syntax",
        "-c",
        "-s",
    ]);
    command
}

#[test]
fn custom_files_override_bundled_extensions_and_keep_explicit_language_selection() {
    let path = "examples/basic.rs";
    let source = std::fs::read(path).unwrap();
    let excerpt = "--line-range=1:10";
    let detected = stdout(local_viewer().args([excerpt, path]).output().unwrap());
    assert!(detected.contains("38;2;17;119;221"), "{detected:?}");
    for token in ["pulse", "Pulse DSL"] {
        let explicit = stdout(pipe_to(
            local_viewer().args([excerpt, "-x", token, "-"]),
            &source,
        ));
        assert_eq!(explicit, detected);
    }
    let ordinary = stdout(
        local_viewer()
            .args([excerpt, "-x", "rust", path])
            .output()
            .unwrap(),
    );
    assert!(!ordinary.contains("38;2;17;119;221"));
    assert!(ordinary.contains("main"));
}

#[test]
fn streamed_first_line_detection_keeps_custom_multiline_scopes_before_an_excerpt() {
    let source = b"#!pulse\nBEGIN\ninside\nEND\n";
    let excerpt = "--line-range=3:3";
    let expected = stdout(pipe_to(
        local_viewer().args([excerpt, "-x", "pulse", "-"]),
        source,
    ));
    assert!(expected.contains("38;2;51;187;255"), "{expected:?}");
    assert!(expected.contains("inside") && !expected.contains("BEGIN"));
    for args in [vec![excerpt, "-"], vec![excerpt, "--stream", "-"]] {
        assert_eq!(stdout(pipe_to(local_viewer().args(args), source)), expected);
    }
}

#[test]
fn local_catalogs_keep_both_bundled_registries_and_theme_fallbacks() {
    for (args, required) in [
        (
            ["--list-languages", "--syntax-dir", "tests/fixtures/syntax"],
            ["Pulse DSL", "Rust", "TOML"],
        ),
        (
            ["--theme-dir", "tests/fixtures/syntax", "--list-themes"],
            ["Pulse", "Nord", "ansi_dark"],
        ),
    ] {
        let catalog = stdout(viewer().args(args).output().unwrap());
        let lines: Vec<_> = catalog.lines().collect();
        assert!(lines.windows(2).all(|pair| pair[0] < pair[1]));
        for name in required {
            assert!(lines.contains(&name), "missing {name}");
        }
    }
    for language in ["python", "toml"] {
        let source = b"value = 42\n";
        let args = ["-c", "-s", "-x", language, "-t", "Nord", "-"];
        let expected = stdout(pipe(&args, source));
        let mut command = viewer();
        command.args([
            "--syntax-dir",
            "tests/fixtures/syntax",
            "--theme-dir",
            "tests/fixtures/syntax",
        ]);
        assert_eq!(stdout(pipe_to(command.args(args), source)), expected);
    }
}

fn stdout(result: Output) -> String {
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(result.stderr.is_empty());
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn detects_file_lexer_and_matches_explicit_stdin_with_real_terminal_styles() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/basic.rs");
    let source = std::fs::read(&path).unwrap();
    let common = [
        "--force-color",
        "--theme",
        "Nord",
        "--width",
        "50",
        "--line-range",
        "1:10",
    ];
    let file = stdout(viewer().args(common).arg(path).output().unwrap());
    let mut args = common.to_vec();
    args.extend(["--lexer", "rs", "-"]);
    let stdin = stdout(pipe(&args, &source));
    assert!(file.contains("\x1b["));
    assert_eq!(stdin, file);
}

#[test]
fn excerpt_marks_original_line_numbers_and_wraps_without_dropping_source() {
    let text = stdout(pipe(
        &[
            "-x",
            "text",
            "-t",
            "ansi_dark",
            "-w",
            "10",
            "-r",
            "--line-range=2:3",
            "--highlight-line",
            "3",
            "-",
        ],
        b"first\nabcdefghijkz\nthird\nlast",
    ));
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines, ["  2 abcdef", "    ghijkz", "❱ 3 third"]);
    assert!(!text.contains('\x1b'));
}

#[test]
fn soft_wrap_preserves_long_lines_and_word_wrap_reports_each_row() {
    let common = ["--lexer", "plain", "--theme", "ansi_dark", "-w", "5"];
    let source = b"123456789";
    let output = |extra: &[&str]| {
        let mut args = common.to_vec();
        args.extend_from_slice(extra);
        args.push("-");
        stdout(pipe(&args, source))
    };
    assert_eq!(output(&[]), "12345\n");
    assert_eq!(output(&["--soft-wrap"]), "123456789\n");
    assert_eq!(output(&["--wrap"]), "12345\n6789\n");
}

#[test]
fn bounded_source_excerpts_finish_while_the_producer_is_still_running() {
    use std::time::{Duration, Instant};

    let mut child = viewer()
        .args([
            "--line-range",
            "2:2",
            "--line-numbers",
            "-x",
            "text",
            "-t",
            "ansi_dark",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut producer = child.stdin.take().unwrap();
    producer
        .write_all("first\r\nselected 界\r".as_bytes())
        .unwrap();
    producer.flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("the viewer waited on an open pipe after a complete excerpt");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        stdout(child.wait_with_output().unwrap()),
        "  2 selected 界\n"
    );
}

#[test]
fn streams_each_complete_line_on_an_open_pipe_and_reports_later_input_errors() {
    use std::io::{BufRead, BufReader};
    use std::sync::mpsc;
    use std::time::Duration;

    let mut child = viewer()
        .args(["--stream", "-l", "-x", "text", "-t", "ansi_dark", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    let (sender, receiver) = mpsc::channel();
    let consumer = std::thread::spawn(move || {
        for line in output.lines() {
            sender.send(line.unwrap()).unwrap();
        }
    });
    for (bytes, expected) in [("first 界\r", "  1 first 界"), ("\nsecond\n", "  2 second")] {
        input.write_all(bytes.as_bytes()).unwrap();
        match receiver.recv_timeout(Duration::from_secs(10)) {
            Ok(line) => assert_eq!(line, expected),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("stream waited beyond a complete physical line: {error}");
            }
        }
    }
    input.write_all(b"\xff\n").unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    consumer.join().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("standard input"));
    assert!(receiver.try_recv().is_err());
}

#[test]
fn streamed_excerpts_keep_lexer_context_and_emit_one_terminal_newline() {
    let source = b"/* begin\ncomment\n*/ fn main() {}";
    let common = ["--line-range=2:3", "-x", "rust", "-c", "--soft-wrap", "-"];
    let expected = stdout(pipe(&common, source));
    assert_eq!(
        stdout(pipe(&[&["--stream"][..], &common].concat(), source)),
        expected
    );
    assert_eq!(
        stdout(pipe(&["--stream", "-s", "-x", "text", "-"], b"one\ntwo")),
        "one\ntwo\n"
    );
}

#[test]
fn reader_excerpts_preserve_multiline_lexer_state_and_validate_only_the_prefix() {
    use rich_rust::renderables::Syntax;
    use std::io::{self, BufReader, Cursor};

    let prefix = "\u{feff}/* start\r\ninside 界\r\nstill inside\r";
    let mut bytes = prefix.as_bytes().to_vec();
    bytes.extend([b'\n', 0xff]);
    let whole = Syntax::from_source_path(format!("{prefix}\n*/ end"), "code.rs").line_range(2..=3);
    for buffer_size in [1, 3, 8, 32, 512] {
        let input = BufReader::with_capacity(buffer_size, Cursor::new(&bytes));
        let excerpt = Syntax::from_reader_range(input, "code.rs", 2..=3).unwrap();
        assert_eq!(
            excerpt.render(Some(30)).unwrap(),
            whole.render(Some(30)).unwrap()
        );
    }
    let error = Syntax::from_reader_range(Cursor::new(bytes), "code.rs", 2..).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn viewers_reject_unknown_highlighting_options_while_stdin_stays_open() {
    use std::time::{Duration, Instant};
    const SYNTAX: &str = env!("CARGO_BIN_EXE_rich-syntax");
    for (binary, option) in [
        (SYNTAX, "--lexer"),
        (SYNTAX, "--theme"),
        (SYNTAX, "--syntax-dir"),
        (SYNTAX, "--theme-dir"),
        #[cfg(feature = "markdown")]
        (env!("CARGO_BIN_EXE_rich-markdown"), "--inline-code-lexer"),
        #[cfg(feature = "markdown")]
        (env!("CARGO_BIN_EXE_rich-markdown"), "--syntax-dir"),
        #[cfg(feature = "markdown")]
        (env!("CARGO_BIN_EXE_rich-markdown"), "--theme-dir"),
    ] {
        let mut child = Command::new(binary)
            .args([option, "no-such-choice", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _writer = child.stdin.take().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("{binary} waited on stdin despite invalid {option}");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let diagnostic = String::from_utf8(output.stderr).unwrap();
        assert!(
            diagnostic.contains(option) && diagnostic.contains("no-such-choice"),
            "{diagnostic}"
        );
    }
}

#[test]
fn catalogs_and_errors_use_the_correct_output_stream() {
    for (arg, expected) in [("--list-languages", "Rust"), ("--list-themes", "Nord")] {
        let listing = stdout(viewer().arg(arg).output().unwrap());
        assert!(listing.lines().any(|line| line == expected));
    }
    for (args, message) in [
        (&["--line-range", "3:1", "-"][..], "line range"),
        (
            &["--lexer", "no-such-rich-lexer", "missing-input/file.rs"],
            "no-such-rich-lexer",
        ),
        (
            &["--theme", "no-such-rich-theme", "missing-input/file.rs"],
            "no-such-rich-theme",
        ),
    ] {
        let output = viewer().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains(message));
    }
    let file = viewer()
        .arg("missing-rich-syntax-input/not-here.rs")
        .output()
        .unwrap();
    assert_eq!(file.status.code(), Some(1));
    assert!(
        file.stdout.is_empty() && String::from_utf8_lossy(&file.stderr).contains("not-here.rs")
    );
    let invalid = pipe(&["-"], &[0xff]);
    assert_eq!(invalid.status.code(), Some(1));
    assert!(
        invalid.stdout.is_empty()
            && String::from_utf8_lossy(&invalid.stderr).contains("standard input")
    );
}
