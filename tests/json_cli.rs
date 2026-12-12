#![cfg(feature = "json")]

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;
use std::time::Duration;

fn viewer() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rich-json"));
    cmd.env_remove("FORCE_COLOR")
        .env_remove("CLICOLOR_FORCE")
        .env("NO_COLOR", "1")
        .env("COLUMNS", "12");
    cmd
}

fn pipe(args: &[&str], input: &[u8]) -> Output {
    let mut child = viewer()
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn file_and_stdin_produce_the_same_complete_document_on_a_narrow_pipe() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/perf_baselines.json");
    let source = std::fs::read(&path).unwrap();
    let from_file = viewer()
        .args(["--indent=4", "--"])
        .arg(path)
        .output()
        .unwrap();
    let from_pipe = pipe(&["-i", "4", "-"], &source);
    assert!(from_file.status.success() && from_pipe.status.success());
    assert!(from_file.stderr.is_empty() && from_pipe.stderr.is_empty());
    assert_eq!(from_file.stdout, from_pipe.stdout);
    assert!(from_pipe.stdout.ends_with(b"\n") && !from_pipe.stdout.contains(&0x1b));
    assert!(from_pipe.stdout.windows(6).any(|s| s == b"\n    \""));
    let decoded: serde_json::Value = serde_json::from_slice(&from_pipe.stdout).unwrap();
    assert_eq!(
        decoded,
        serde_json::from_slice::<serde_json::Value>(&source).unwrap()
    );
}

#[test]
fn compact_ascii_and_sort_apply_to_nested_values_and_keep_long_strings_intact() {
    let text = "a long string that exceeds the terminal width";
    let source = format!(r#"{{"z":"{text}","é":true,"a":{{"y":"😀","x":1}}}}"#);
    let output = pipe(
        &["--compact", "--sort-keys", "--ensure-ascii", "-"],
        source.as_bytes(),
    );
    assert!(output.status.success() && output.stderr.is_empty());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(
        stdout,
        format!(
            "{{\"a\": {{\"x\": 1, \"y\": \"\\ud83d\\ude00\"}}, \"z\": \"{text}\", \"\\u00e9\": true}}\n"
        )
    );
}

#[test]
fn stream_outputs_each_completed_value_before_eof_and_reports_a_later_parse_error() {
    check_open_stream(
        "--stream",
        b"{\n\"first\": true\n}\n",
        b"null\n[1,2] 3\n{",
        "record 5",
    );
}

#[test]
fn array_stream_prints_before_the_first_comma_and_keeps_output_on_later_failure() {
    check_open_stream(
        "--stream-array",
        b"[{\n\"first\": true\n}",
        b",null,[1,2],3,]",
        "elements read: 4",
    );
}

fn check_open_stream(mode: &str, prefix: &[u8], suffix: &[u8], diagnostic: &str) {
    let mut child = viewer()
        .args(["--compact", mode, "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        sender.send(line).unwrap();
        let mut rest = String::new();
        stdout.read_to_string(&mut rest).unwrap();
        rest
    });
    // Keep the writer open until a complete result is visible to a consumer.
    input.write_all(prefix).unwrap();
    let first = match receiver.recv_timeout(Duration::from_secs(15)) {
        Ok(first) => first,
        Err(error) => {
            let _ = child.kill();
            let _ = child.wait();
            panic!("stream did not deliver a record before EOF: {error}");
        }
    };
    assert_eq!(first, "{\"first\": true}\n");
    input.write_all(suffix).unwrap();
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert_eq!(reader.join().unwrap(), "null\n[1, 2]\n3\n");
    assert_eq!(output.status.code(), Some(1));
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(
        error.contains("standard input") && error.contains(diagnostic) && error.contains("line")
    );
}

#[test]
fn array_stream_handles_empty_and_nested_arrays_and_disallows_conflicting_modes() {
    let flags = [
        "--stream-array",
        "--compact",
        "--sort-keys",
        "--ensure-ascii",
        "-",
    ];
    let empty = pipe(&flags, b"  [\n ]\t");
    assert!(empty.status.success() && empty.stdout.is_empty() && empty.stderr.is_empty());
    let result = pipe(&flags, r#"[{"z":"é","a":1},[2, 3],null]"#.as_bytes());
    assert!(result.status.success() && result.stderr.is_empty());
    assert_eq!(
        result.stdout,
        b"{\"a\": 1, \"z\": \"\\u00e9\"}\n[2, 3]\nnull\n"
    );
    for args in [
        ["--stream", "--stream-array", "-"],
        ["--stream-array", "--stream", "-"],
    ] {
        let output = viewer().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(String::from_utf8_lossy(&output.stderr).contains("mutually exclusive"));
    }
}

#[test]
fn streaming_preserves_unbounded_numbers_and_literal_keys() {
    let source = br#"18446744073709551617
{"\u0024serde_json::private::Number":"123","id":-9223372036854775809}"#;
    let result = pipe(&["--stream", "--compact", "-"], source);
    assert!(result.status.success() && result.stderr.is_empty());
    assert_eq!(
        result.stdout,
        b"18446744073709551617\n{\"$serde_json::private::Number\": \"123\", \"id\": -9223372036854775809}\n"
    );
}

#[test]
fn strict_input_rejects_extra_values_and_stream_accepts_an_empty_sequence() {
    for source in [b"12 34".as_slice(), b""] {
        let invalid = pipe(&["-"], source);
        assert_eq!(invalid.status.code(), Some(1));
        assert!(invalid.stdout.is_empty());
        assert!(String::from_utf8_lossy(&invalid.stderr).contains("standard input"));
    }
    let empty = pipe(&["--stream", "-"], b" \n");
    assert!(empty.status.success() && empty.stdout.is_empty() && empty.stderr.is_empty());
    let missing = viewer()
        .arg("missing-rich-json-input/not-here.json")
        .output()
        .unwrap();
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("not-here.json"));
    for args in [&["--indent", "-1", "-"][..], &["--bad"], &["a", "b"]] {
        let output = viewer().args(args).output().unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty() && !output.stderr.is_empty());
    }
}

#[test]
fn overnested_live_record_fails_while_the_producer_is_still_connected() {
    let mut child = viewer()
        .args(["--stream", "--compact", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"17\n").unwrap();
    input.write_all(&[b'['; 128]).unwrap();
    input.flush().unwrap();

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() {
        if std::time::Instant::now() >= deadline {
            drop(input);
            let _ = child.kill();
            let _ = child.wait();
            panic!("reader waited for EOF after the nesting limit was exceeded");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"17\n");
    let message = String::from_utf8(output.stderr).unwrap();
    assert!(message.contains("record 2") && message.contains("recursion limit"));
}
