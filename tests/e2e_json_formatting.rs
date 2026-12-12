//! End-to-end tests for JSON formatting and rendering.
//!
//! Tests the `Json` renderable with Console integration: simple objects,
//! nested structures, arrays, null/bool/numbers, Unicode strings, large
//! documents, theme customization, and indent settings.

#![cfg(feature = "json")]

use std::io::Write;
use std::sync::{Arc, Mutex};

use rich_rust::color::ColorSystem;
use rich_rust::measure::RichMeasure;
use rich_rust::prelude::*;
use rich_rust::renderables::json::{Json, JsonTheme};
use rich_rust::renderables::{Group, Renderable};
use rich_rust::sync::lock_recover;

#[test]
fn exact_numbers_and_literal_reserved_keys_survive_all_source_inputs() {
    use rich_rust::renderables::json::{JsonIndent, JsonOptions};
    use std::io::BufReader;

    let options = JsonOptions {
        indent: JsonIndent::None,
        ..JsonOptions::default()
    };
    let source = r#"{"\u0024serde_json::private::Number":"123","z":[18446744073709551617,-9223372036854775809,0.12345678901234567890123456789,1e999],"nested":{"$serde_json::private::RawValue":"not JSON"},"a":0}"#;
    let expected = r#"{"$serde_json::private::Number": "123", "z": [18446744073709551617, -9223372036854775809, 0.12345678901234567890123456789, 1e+999], "nested": {"$serde_json::private::RawValue": "not JSON"}, "a": 0}"#;

    for json in [
        Json::from_str(source).unwrap().compact(),
        Json::from_str_with_options(source, options.clone()).unwrap(),
        Json::from_reader(BufReader::with_capacity(3, source.as_bytes()))
            .unwrap()
            .compact(),
    ] {
        assert_eq!(json.to_plain_string(), expected);
    }
    let stream = format!("18446744073709551617\n{source}\n-9223372036854775809");
    let records = Json::stream(BufReader::with_capacity(2, stream.as_bytes()), options)
        .map(|doc| doc.unwrap().to_plain_string())
        .collect::<Vec<_>>();
    assert_eq!(
        records,
        ["18446744073709551617", expected, "-9223372036854775809"]
    );

    // A literal marker with one field must remain an object, including when its
    // string payload happens to be a perfectly valid number.
    for (src, output) in [
        (
            r#"{"$serde_json::private::Number":"42"}"#,
            r#"{"$serde_json::private::Number": "42"}"#,
        ),
        (
            r#"{"$serde_json::pr\u0069vate::Number":"123"}"#,
            r#"{"$serde_json::private::Number": "123"}"#,
        ),
        (
            r#"{"$serde_json::private::RawValue":"true"}"#,
            r#"{"$serde_json::private::RawValue": "true"}"#,
        ),
        (r#"{"z":"\u1234","a":1,"z":2}"#, r#"{"z": 2, "a": 1}"#),
    ] {
        assert_eq!(
            Json::from_str(src).unwrap().compact().to_plain_string(),
            output
        );
    }
    assert_eq!(
        Json::from_data(&u128::MAX).unwrap().to_plain_string(),
        u128::MAX.to_string()
    );
    assert_eq!(
        Json::from_data(&i128::MIN).unwrap().to_plain_string(),
        i128::MIN.to_string()
    );
}

#[test]
fn exact_json_readers_keep_the_document_depth_limit_and_stop_on_bad_records() {
    use rich_rust::renderables::json::JsonOptions;
    for (open, close, leaf) in [
        ("[", "]", "18446744073709551617"),
        ("[", "]", r#""\u0024example""#),
        (r#"{"$serde_json::private::Number":"#, "}", "true"),
    ] {
        let nest = |count| format!("{}{leaf}{}", open.repeat(count), close.repeat(count));
        let accepted = nest(127);
        assert!(Json::from_reader(accepted.as_bytes()).is_ok());
        let rejected = nest(128);
        assert!(Json::from_str(&rejected).is_err());
        assert!(Json::from_reader(rejected.as_bytes()).is_err());
        let stream = format!("1\n{rejected}\n2");
        let mut records = Json::stream(stream.as_bytes(), JsonOptions::default());
        assert!(records.next().unwrap().is_ok());
        assert!(records.next().unwrap().is_err());
        assert!(records.next().is_none());
    }
    for invalid in [
        r#"{"$serde_json::private::Number":}"#,
        r#"{"a":"\uD800"}"#,
        r#"{"a":"\u0041"} []"#,
    ] {
        assert!(Json::from_str(invalid).is_err());
        assert!(Json::from_reader(invalid.as_bytes()).is_err());
    }
}

#[test]
fn buffered_json_streams_emit_complete_documents_and_stop_at_bad_input() {
    use rich_rust::renderables::json::{JsonIndent, JsonOptions};
    use std::io::BufReader;

    let input = b"{\"z\":1,\n\"a\":2}\n[false, null]\n 42 \n{broken}\ntrue";
    let options = JsonOptions {
        indent: JsonIndent::None,
        sort_keys: true,
        ..JsonOptions::default()
    };
    let mut records = Json::stream(BufReader::with_capacity(1, &input[..]), options);
    for expected in [r#"{"a": 2, "z": 1}"#, "[false, null]", "42"] {
        assert_eq!(records.next().unwrap().unwrap().to_plain_string(), expected);
    }
    assert!(records.next().unwrap().is_err());
    assert!(records.next().is_none());
    assert!(Json::from_reader(&b"false true"[..]).is_err());
    assert_eq!(
        Json::from_reader(&b"\nfalse\n"[..])
            .unwrap()
            .to_plain_string(),
        "false"
    );
}

#[test]
fn array_stream_keeps_nested_documents_and_exact_source_values_with_one_byte_reads() {
    use rich_rust::renderables::json::{JsonIndent, JsonOptions};
    use std::io::BufReader;

    let source = r#" [
        {"z":-9223372036854775809,"a":["é", {"]": "a\",b\\[c"}]},
        {"\u0024serde_json::private::Number":"123"},
        [1e999, 0.12345678901234567890123456789], true, null
    ] "#;
    let options = JsonOptions {
        indent: JsonIndent::None,
        sort_keys: true,
        ensure_ascii: true,
        highlight: false,
    };
    let mut records = Vec::new();
    let count = Json::stream_array(
        BufReader::with_capacity(1, source.as_bytes()),
        options,
        |doc| {
            assert!(doc.render().iter().all(|segment| segment.style.is_none()));
            records.push(doc.to_plain_string());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(count, 5);
    assert_eq!(
        records,
        [
            r#"{"a": ["\u00e9", {"]": "a\",b\\[c"}], "z": -9223372036854775809}"#,
            r#"{"$serde_json::private::Number": "123"}"#,
            "[1e+999, 0.12345678901234567890123456789]",
            "true",
            "null"
        ]
    );
}

#[test]
fn array_stream_validates_the_envelope_separators_elements_and_whole_document_depth() {
    use rich_rust::renderables::json::JsonOptions;
    use std::io::ErrorKind::{InvalidData, UnexpectedEof};

    for (source, delivered, expected) in [
        ("", 0, UnexpectedEof),
        ("{}", 0, InvalidData),
        ("42", 0, InvalidData),
        ("[", 0, UnexpectedEof),
        ("[,true]", 0, InvalidData),
        ("[true false]", 1, InvalidData),
        ("[true,,null]", 1, InvalidData),
        ("[true,]", 1, InvalidData),
        ("[true, \"bad", 1, UnexpectedEof),
        (r#"[true, "\uD800"]"#, 1, InvalidData),
        ("[true", 1, UnexpectedEof),
        ("[true] []", 1, InvalidData),
        ("[] trailing", 0, InvalidData),
    ] {
        let mut count = 0;
        let err = Json::stream_array(source.as_bytes(), JsonOptions::default(), |_| {
            count += 1;
            Ok(())
        })
        .unwrap_err();
        assert_eq!(err.kind(), expected, "{source:?}: {err}");
        assert_eq!(count, delivered, "{source:?}");
    }
    for depth in [127, 128] {
        let source = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let result = Json::stream_array(source.as_bytes(), JsonOptions::default(), |_| Ok(()));
        if depth == 127 {
            assert_eq!(result.unwrap(), 1);
        } else {
            assert!(result.unwrap_err().to_string().contains("recursion limit"));
        }
    }
}

#[test]
fn array_stream_returns_the_original_consumer_error_without_reading_the_next_delimiter() {
    use rich_rust::renderables::json::JsonOptions;
    use std::io::{Error, ErrorKind};

    let mut input = &b"[false,{},true]"[..];
    let mut delivered = Vec::new();
    let failure = Json::stream_array(&mut input, JsonOptions::default(), |doc| {
        delivered.push(doc.to_plain_string());
        if delivered.len() == 2 {
            return Err(Error::new(ErrorKind::BrokenPipe, "sink closed"));
        }
        Ok(())
    })
    .unwrap_err();
    assert_eq!(failure.kind(), ErrorKind::BrokenPipe);
    assert_eq!(failure.to_string(), "sink closed");
    assert_eq!(delivered, ["false", "{}"]);
    assert_eq!(input, b",true]");
}

#[test]
fn narrow_console_can_print_parseable_json_records_and_retain_their_styles() {
    use rich_rust::console::{PrintItem, PrintOptions};

    let buffer = Arc::new(Mutex::new(Vec::new()));
    let console = Console::builder()
        .file(Box::new(BufferWriter(Arc::clone(&buffer))))
        .width(3)
        .force_terminal(false)
        .record(true)
        .build();
    let value = serde_json::json!({"wide key": "界  wide\nstring with \"quotes\""});
    let json = Json::new(value.clone()).compact();
    console.try_print_json(&json).unwrap();
    console.print_json(&Json::new(serde_json::Value::Bool(false)));
    let output = String::from_utf8(buffer.lock().unwrap().clone()).unwrap();
    assert_eq!(output, format!("{}\nfalse\n", json.to_plain_string()));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(output.lines().next().unwrap()).unwrap(),
        value
    );
    assert_eq!(console.export_recorded_text(false, false), output);
    assert!(console.export_html(false).contains("class=\"r"));

    let printed = console.capture(|console| {
        console.print_items_with_options(
            &[PrintItem::Renderable(&json)],
            &PrintOptions::new().with_soft_wrap(true),
        );
    });
    assert_eq!(printed, json.to_plain_string());
    let mut options = console.options();
    options.no_wrap = Some(true);
    options.overflow = Some(rich_rust::text::OverflowMethod::Ignore);
    options.height_limit = Some(2);
    let pretty = Json::new(value);
    let visible: String = Renderable::render(&pretty, &console, &options)
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(
        visible,
        pretty
            .to_plain_string()
            .lines()
            .take(2)
            .collect::<Vec<_>>()
            .join("\n")
    );
}

// ============================================================================
// Helpers
// ============================================================================

struct BufferWriter(Arc<Mutex<Vec<u8>>>);

impl Write for BufferWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.lock().unwrap().flush()
    }
}

fn render_json_plain(json: &Json) -> String {
    json.to_plain_string()
}

fn render_json_via_console(json: &Json) -> String {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let writer = BufferWriter(Arc::clone(&buf));
    let console = Console::builder()
        .color_system(ColorSystem::TrueColor)
        .force_terminal(true)
        .width(120)
        .file(Box::new(writer))
        .build();
    console.print_renderable(json);
    let guard = lock_recover(&buf);
    String::from_utf8_lossy(&guard).into_owned()
}

fn render_json_via_console_custom_tab_size(json: &Json, tab_size: usize) -> String {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let writer = BufferWriter(Arc::clone(&buf));
    let console = Console::builder()
        .force_terminal(false)
        .width(120)
        .tab_size(tab_size)
        .file(Box::new(writer))
        .build();
    console.print_renderable(json);
    let guard = lock_recover(&buf);
    String::from_utf8_lossy(&guard).into_owned()
}

fn render_json_no_color(json: &Json) -> String {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let writer = BufferWriter(Arc::clone(&buf));
    let console = Console::builder()
        .force_terminal(false)
        .width(120)
        .file(Box::new(writer))
        .build();
    console.print_renderable(json);
    let guard = lock_recover(&buf);
    String::from_utf8_lossy(&guard).into_owned()
}

#[test]
fn json_measurement_counts_formatted_words_and_natural_lines() {
    let console = Console::builder().width(80).build();
    for (json, expected) in [
        (Json::new(serde_json::Value::Null), Measurement::exact(4)),
        (Json::new(serde_json::json!([])), Measurement::exact(2)),
        (Json::new(serde_json::json!({})), Measurement::exact(2)),
        (Json::new(serde_json::json!("a bb")), Measurement::new(3, 6)),
        (
            Json::new(serde_json::json!({"a": "x"})),
            Measurement::new(4, 10),
        ),
        (
            Json::new(serde_json::json!(["界 x"])).compact(),
            Measurement::new(4, 8),
        ),
        (Json::new(serde_json::json!("界")), Measurement::exact(4)),
        (
            Json::new(serde_json::json!("界")).ensure_ascii(true),
            Measurement::exact(8),
        ),
        (
            Json::new(serde_json::json!("😀")).ensure_ascii(true),
            Measurement::exact(14),
        ),
        (Json::new(serde_json::json!("a\nb")), Measurement::exact(6)),
        (
            Json::new(serde_json::json!("\"\\\u{7}")),
            Measurement::exact(12),
        ),
        (
            Json::from_str(r#"{"z":"longvalue","a":1}"#).unwrap(),
            Measurement::new(12, 19),
        ),
        (
            Json::from_str(r#"{"z":"longvalue","a":1}"#)
                .unwrap()
                .sort_keys(true),
            Measurement::new(11, 18),
        ),
    ] {
        for width in [0, 1, 3, 80, usize::MAX] {
            for height in [0, 1, 2] {
                assert_eq!(
                    json.rich_measure(
                        &console,
                        &console.options().update_dimensions(width, height)
                    ),
                    expected.with_maximum(width),
                    "width {width}, height {height}: {json:?}"
                );
            }
        }
    }
}

#[test]
fn json_measurement_uses_console_tab_stops_and_bounds_extreme_indentation() {
    for tab_size in [4, 8] {
        let console = Console::builder().tab_size(tab_size).width(80).build();
        for (json, expected) in [
            (
                Json::new(serde_json::json!([0])).indent_str("\t"),
                Measurement::new(1, tab_size + 1),
            ),
            (
                Json::new(serde_json::json!([[1]])).indent_str("\t."),
                Measurement::new(2, tab_size * 2 + 2),
            ),
            (
                Json::new(serde_json::json!([[1]])).indent_str("界\t"),
                Measurement::new(2, tab_size * 2 + 1),
            ),
            (
                Json::new(serde_json::json!([[1]])).indent_str("\n."),
                Measurement::exact(2),
            ),
        ] {
            assert_eq!(json.rich_measure(&console, &console.options()), expected);
        }
    }

    let console = Console::builder()
        .tab_size(usize::MAX)
        .width(usize::MAX)
        .build();
    for json in [
        Json::new(serde_json::json!([false])).indent(usize::MAX),
        Json::new(serde_json::json!([[false]])).indent_str("\t"),
    ] {
        assert_eq!(
            json.rich_measure(&console, &console.options().update_width(40)),
            Measurement::new(5, 40)
        );
        assert_eq!(
            json.rich_measure(&console, &console.options().update_width(usize::MAX)),
            Measurement::new(5, usize::MAX)
        );
    }
}

#[test]
fn measured_json_reports_fit_panels_and_reflow_columns_and_groups() {
    let console = Console::builder().width(40).build();
    let json = Json::new(serde_json::json!("界 x")).theme(JsonTheme {
        string: Style::new().bold().link("https://example.org/value"),
        ..JsonTheme::default()
    });
    let group = Group::new()
        .push_measurable(json.clone())
        .push_measurable(Text::new("ready"));
    assert_eq!(console.measure(&group, None), Measurement::new(5, 6));
    let panel = Panel::default()
        .padding(0)
        .box_style(&rich_rust::r#box::ASCII)
        .expand(false)
        .with_measurable(group);
    assert_eq!(console.measure(&panel, None), Measurement::exact(8));
    assert_eq!(
        console.export_renderable_text(&panel),
        "+------+\n|\"界 x\"|\n|ready |\n+------+\n"
    );

    let table = Table::grid().with_row_cells([
        TableEntry::measurable(json.clone()),
        TableEntry::from(Text::new("OK")),
    ]);
    assert_eq!(console.measure(&table, None), Measurement::new(5, 8));
    assert_eq!(console.export_renderable_text(&table), "\"界 x\"OK\n");

    let columns = Columns::default()
        .expand(false)
        .gutter(1)
        .push_measurable(json)
        .push_measurable(Text::new("OK"));
    for width in [9, 8, 9] {
        let segments =
            Renderable::render(&columns, &console, &console.options().update_width(width));
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain.lines().count(), if width == 9 { 1 } else { 2 });
        if width == 9 {
            assert_eq!(plain, "\"界 x\" OK");
        }
        let linked: String = segments
            .iter()
            .filter(|segment| {
                segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.link.as_deref() == Some("https://example.org/value"))
            })
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(linked, "\"界 x\"");
    }
}

#[test]
fn wrapped_json_preserves_keys_values_and_token_styles() {
    let console = Console::builder().width(80).build();
    let key = "  name  界  ";
    let value = "  café  🦀  a\\b  \"quoted\"  ";
    let theme = JsonTheme {
        key: Style::new().link("https://example.org/key"),
        string: Style::new().link("https://example.org/value"),
        ..JsonTheme::default()
    };
    let data = serde_json::json!({(key): value});
    let json = Json::new(data.clone()).theme(theme).compact();
    for width in 1..=20 {
        let segments = Renderable::render(&json, &console, &console.options().update_width(width));
        let output: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(
            output
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) <= width)
        );
        let joined = output.replace('\n', "");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&joined).unwrap(),
            data,
            "width {width}"
        );
        if width >= 2 {
            assert_eq!(joined, json.to_plain_string(), "width {width}");
        }
        for (link, expected) in [
            ("https://example.org/key", key),
            ("https://example.org/value", value),
        ] {
            let quoted: String = segments
                .iter()
                .filter(|segment| {
                    segment
                        .style
                        .as_ref()
                        .and_then(|style| style.link.as_deref())
                        == Some(link)
                })
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(
                serde_json::from_str::<String>(&quoted).unwrap(),
                expected,
                "width {width}"
            );
        }
    }
}

#[test]
fn json_allocated_height_clips_wrapped_rows_and_leaves_scrolling_output_complete() {
    let console = Console::builder().width(6).build();
    let json = Json::from_str(r#"{"a": ["long   string", false], "b": null}"#).unwrap();
    let mut options = console.options();
    options.max_height = 2;
    let plain = |options: &ConsoleOptions| -> String {
        Renderable::render(&json, &console, options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect()
    };
    let full = plain(&options);
    assert!(full.lines().count() > options.max_height);
    assert!(full.ends_with('}'));
    for height in [1, 2, 3] {
        assert_eq!(
            plain(&options.update_height(height)),
            full.lines()
                .take(height.min(2))
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
    options.max_height = 0;
    assert!(Renderable::render(&json, &console, &options.update_height(3)).is_empty());

    // Empty viewports must be recognized before expanding the indentation.
    let huge_indent = json.indent(usize::MAX);
    for options in [
        console.options().update_width(0),
        console.options().update_height(0),
    ] {
        assert!(Renderable::render(&huge_indent, &console, &options).is_empty());
    }
}

// ============================================================================
// 1. Simple objects
// ============================================================================

#[test]
fn simple_object_renders_key_value() {
    let json = Json::from_str(r#"{"name": "Alice"}"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains(r#""name""#), "should contain key: {plain}");
    assert!(
        plain.contains(r#""Alice""#),
        "should contain value: {plain}"
    );
}

#[test]
fn simple_object_has_braces() {
    let json = Json::from_str(r#"{"key": "value"}"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.starts_with('{'), "should start with brace: {plain}");
    assert!(plain.ends_with('}'), "should end with brace: {plain}");
}

#[test]
fn simple_object_multiple_keys() {
    let json = Json::from_str(r#"{"a": 1, "b": 2, "c": 3}"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains(r#""a""#));
    assert!(plain.contains(r#""b""#));
    assert!(plain.contains(r#""c""#));
    assert!(plain.contains("1"));
    assert!(plain.contains("2"));
    assert!(plain.contains("3"));
}

#[test]
fn empty_object_renders_compact() {
    let json = Json::from_str(r#"{}"#).unwrap();
    let plain = render_json_plain(&json);
    assert_eq!(plain, "{}");
}

// ============================================================================
// 2. Nested structures
// ============================================================================

#[test]
fn nested_object_renders_indented() {
    let json = Json::from_str(r#"{"outer": {"inner": "value"}}"#).unwrap();
    let plain = render_json_plain(&json);
    // Should have indentation for nested object
    assert!(plain.contains("  "), "should contain indentation: {plain}");
    assert!(plain.contains(r#""outer""#));
    assert!(plain.contains(r#""inner""#));
    assert!(plain.contains(r#""value""#));
}

#[test]
fn deeply_nested_structures() {
    let json = Json::from_str(r#"{"a": {"b": {"c": {"d": {"e": "deep"}}}}}"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains(r#""deep""#));
    // Each level adds 2 spaces of indentation (default)
    assert!(
        plain.contains("        "),
        "should have 8+ spaces for depth 4"
    );
}

#[test]
fn object_with_nested_array() {
    let json = Json::from_str(r#"{"items": [1, 2, 3]}"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains(r#""items""#));
    assert!(plain.contains("["));
    assert!(plain.contains("1"));
    assert!(plain.contains("2"));
    assert!(plain.contains("3"));
    assert!(plain.contains("]"));
}

#[test]
fn array_of_objects() {
    let json = Json::from_str(r#"[{"name": "Alice"}, {"name": "Bob"}]"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains(r#""Alice""#));
    assert!(plain.contains(r#""Bob""#));
}

// ============================================================================
// 3. Arrays
// ============================================================================

#[test]
fn simple_array() {
    let json = Json::from_str(r#"[1, 2, 3, 4, 5]"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains("["));
    assert!(plain.contains("]"));
    for i in 1..=5 {
        assert!(plain.contains(&i.to_string()), "missing {i}");
    }
}

#[test]
fn empty_array() {
    let json = Json::from_str("[]").unwrap();
    let plain = render_json_plain(&json);
    assert_eq!(plain, "[]");
}

#[test]
fn nested_arrays() {
    let json = Json::from_str(r#"[[1, 2], [3, 4], [5, 6]]"#).unwrap();
    let plain = render_json_plain(&json);
    for i in 1..=6 {
        assert!(plain.contains(&i.to_string()));
    }
}

#[test]
fn mixed_type_array() {
    let json = Json::from_str(r#"[1, "hello", true, null, 3.14]"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains("1"));
    assert!(plain.contains(r#""hello""#));
    assert!(plain.contains("true"));
    assert!(plain.contains("null"));
    assert!(plain.contains("3.14"));
}

// ============================================================================
// 4. Null, booleans, and numbers
// ============================================================================

#[test]
fn null_value() {
    let json = Json::from_str("null").unwrap();
    let plain = render_json_plain(&json);
    assert_eq!(plain, "null");
}

#[test]
fn boolean_true() {
    let json = Json::from_str("true").unwrap();
    let plain = render_json_plain(&json);
    assert_eq!(plain, "true");
}

#[test]
fn boolean_false() {
    let json = Json::from_str("false").unwrap();
    let plain = render_json_plain(&json);
    assert_eq!(plain, "false");
}

#[test]
fn integer_number() {
    let json = Json::from_str("42").unwrap();
    let plain = render_json_plain(&json);
    assert_eq!(plain, "42");
}

#[test]
fn float_number() {
    let json = Json::from_str("3.14159").unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains("3.14159"));
}

#[test]
fn negative_number() {
    let json = Json::from_str("-273").unwrap();
    let plain = render_json_plain(&json);
    assert_eq!(plain, "-273");
}

#[test]
fn scientific_notation() {
    // serde_json parses scientific notation; output may vary
    let json = Json::from_str("1.5e10").unwrap();
    let plain = render_json_plain(&json);
    // Should contain the number in some form
    assert!(!plain.is_empty());
}

#[test]
fn object_with_all_value_types() {
    let input = r#"{
        "string": "hello",
        "number": 42,
        "float": 3.14,
        "bool_t": true,
        "bool_f": false,
        "null_v": null,
        "array": [1, 2],
        "object": {"nested": true}
    }"#;
    let json = Json::from_str(input).unwrap().sort_keys(true);
    let plain = render_json_plain(&json);
    assert!(plain.contains(r#""hello""#));
    assert!(plain.contains("42"));
    assert!(plain.contains("3.14"));
    assert!(plain.contains("true"));
    assert!(plain.contains("false"));
    assert!(plain.contains("null"));
}

// ============================================================================
// 5. Unicode strings
// ============================================================================

#[test]
fn unicode_string_values() {
    let json = Json::from_str(r#"{"greeting": "こんにちは"}"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains("こんにちは"));
}

#[test]
fn emoji_string_values() {
    let json = Json::from_str(r#"{"emoji": "🎉🎊🚀"}"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains("🎉🎊🚀"));
}

#[test]
fn unicode_keys() {
    let json = Json::from_str(r#"{"名前": "太郎"}"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains("名前"));
    assert!(plain.contains("太郎"));
}

#[test]
fn string_with_escapes() {
    let json = Json::from_str(r#"{"text": "line1\nline2\ttab"}"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains(r#"\n"#), "should contain escaped newline");
    assert!(plain.contains(r#"\t"#), "should contain escaped tab");
}

#[test]
fn string_with_quotes() {
    let json = Json::from_str(r#"{"text": "he said \"hello\""}"#).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains(r#"\""#), "should contain escaped quotes");
}

// ============================================================================
// 6. Large documents
// ============================================================================

#[test]
fn large_array_1000_elements() {
    let arr: Vec<u32> = (0..1000).collect();
    let json_str = serde_json::to_string(&arr).unwrap();
    let json = Json::from_str(&json_str).unwrap();
    let plain = render_json_plain(&json);
    assert!(plain.contains("0"));
    assert!(plain.contains("999"));
}

#[test]
fn large_object_100_keys() {
    let mut obj = serde_json::Map::new();
    for i in 0..100 {
        obj.insert(format!("key_{i:03}"), serde_json::Value::Number(i.into()));
    }
    let json = Json::new(serde_json::Value::Object(obj));
    let plain = render_json_plain(&json);
    assert!(plain.contains(r#""key_000""#));
    assert!(plain.contains(r#""key_099""#));
}

#[test]
fn deeply_nested_objects_preserve_every_value() {
    // This is valid input well below serde_json's parsing limit, but beyond
    // the renderer's former, undocumented depth-20 truncation point.
    let mut value = serde_json::json!("leaf");
    for _ in 0..64 {
        value = serde_json::json!({"nested": value});
    }
    let source = serde_json::to_string(&value).unwrap();
    let json = Json::from_str(&source).unwrap();
    for formatted in [json.clone().indent(2), json.clone().compact()] {
        let plain = render_json_plain(&formatted);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&plain).unwrap(),
            value
        );
    }
}

#[test]
fn deeply_nested_arrays_preserve_every_value() {
    let mut value = serde_json::json!("leaf");
    for _ in 0..64 {
        value = serde_json::json!([value]);
    }
    let source = serde_json::to_string(&value).unwrap();
    let json = Json::from_str(&source).unwrap();
    for formatted in [json.clone().indent(0), json.clone().compact()] {
        let plain = render_json_plain(&formatted);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&plain).unwrap(),
            value
        );
    }
}

#[test]
fn deeply_nested_mixed_data_round_trips_through_console() {
    let mut value = serde_json::json!({
        "quoted\"key": "line\n界 😀",
        "empty_object": {},
        "empty_array": [],
        "boolean": true,
        "null": null,
        "number": -42.5
    });
    for _ in 0..24 {
        value = serde_json::json!({"nested": [false, value, null], "sibling": []});
    }
    let json = Json::new(value.clone())
        .indent(0)
        .ensure_ascii(true)
        .sort_keys(true);
    for plain in [json.to_plain_string(), render_json_no_color(&json)] {
        assert!(plain.is_ascii());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&plain).unwrap(),
            value
        );
    }
}

#[test]
fn deeply_nested_json_renders_on_a_small_call_stack() {
    let depth = 512;
    let mut value = serde_json::Value::Bool(true);
    for level in 0..depth {
        value = if level % 2 == 0 {
            serde_json::Value::Array(vec![value])
        } else {
            serde_json::Value::Object(serde_json::Map::from_iter([("k".to_string(), value)]))
        };
    }
    let json = Json::new(value).compact();
    let console = Arc::new(Console::builder().width(usize::MAX).build());
    let options = console.options();
    let thread_console = Arc::clone(&console);

    // Construct the fixture and Console on the caller's stack. Only JSON
    // rendering and measurement run on the constrained stack; return the
    // fixture for destruction because serde_json's Value destructor is recursive.
    let (_json, rendered, measured) = std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let rendered = json.to_plain_string();
            let measured = json.rich_measure(&thread_console, &options);
            (json, rendered, measured)
        })
        .unwrap()
        .join()
        .unwrap();

    let mut expected = String::new();
    for level in (0..depth).rev() {
        expected.push_str(if level % 2 == 0 { "[" } else { "{\"k\": " });
    }
    expected.push_str("true");
    for level in 0..depth {
        expected.push(if level % 2 == 0 { ']' } else { '}' });
    }
    assert_eq!(rendered, expected);
    assert_eq!(measured, Measurement::new(depth + 5, expected.len()));
}

// ============================================================================
// 7. Theme customization
// ============================================================================

#[test]
fn custom_theme_applies_to_output() {
    let theme = JsonTheme {
        key: Style::parse("#ff0000").unwrap().bold(),
        string: Style::parse("#00ff00").unwrap(),
        number: Style::parse("#0000ff").unwrap(),
        bool_true: Style::parse("#ffff00").unwrap(),
        bool_false: Style::parse("#ffff00").unwrap(),
        null: Style::parse("#ff00ff").unwrap(),
        bracket: Style::parse("#00ffff").unwrap(),
        punctuation: Style::new(),
    };
    let json = Json::from_str(r#"{"key": "value", "num": 42}"#)
        .unwrap()
        .theme(theme);

    let output = render_json_via_console(&json);
    // With TrueColor console, should contain ANSI escape codes
    assert!(
        output.contains("\x1b["),
        "themed output should have ANSI codes: {output}"
    );
    // Content should be present
    assert!(output.contains("key"));
    assert!(output.contains("value"));
    assert!(output.contains("42"));
}

#[test]
fn default_theme_produces_colored_output() {
    let json = Json::from_str(r#"{"name": "test"}"#).unwrap();
    let output = render_json_via_console(&json);
    assert!(
        output.contains("\x1b["),
        "default theme should produce ANSI codes: {output}"
    );
}

#[test]
fn no_highlight_produces_plain_output() {
    let json = Json::from_str(r#"{"name": "test"}"#)
        .unwrap()
        .highlight(false);
    let output = render_json_via_console(&json);
    // Even via colored console, highlight(false) should produce no style segments
    // (the console may still add minimal formatting, but JSON segments are unstyled)
    assert!(output.contains("name"));
    assert!(output.contains("test"));
}

#[test]
fn non_tty_console_degrades_gracefully() {
    let json = Json::from_str(r#"{"name": "test", "count": 5}"#).unwrap();
    let output = render_json_no_color(&json);
    assert!(
        !output.contains("\x1b["),
        "non-TTY should not have ANSI codes: {output}"
    );
    assert!(output.contains("name"));
    assert!(output.contains("test"));
    assert!(output.contains("5"));
}

// ============================================================================
// 8. Indent settings
// ============================================================================

#[test]
fn default_indent_is_2_spaces() {
    let json = Json::from_str(r#"{"key": "value"}"#).unwrap();
    let plain = render_json_plain(&json);
    // With default 2-space indent, the key line should start with 2 spaces
    let lines: Vec<&str> = plain.lines().collect();
    assert!(
        lines.len() >= 3,
        "should have at least 3 lines (open, content, close)"
    );
    assert!(
        lines[1].starts_with("  "),
        "content line should start with 2 spaces: {:?}",
        lines[1]
    );
    assert!(
        !lines[1].starts_with("    "),
        "content line should NOT start with 4 spaces (default is 2): {:?}",
        lines[1]
    );
}

#[test]
fn custom_indent_4_spaces() {
    let json = Json::from_str(r#"{"key": "value"}"#).unwrap().indent(4);
    let plain = render_json_plain(&json);
    let lines: Vec<&str> = plain.lines().collect();
    assert!(lines.len() >= 3);
    assert!(
        lines[1].starts_with("    "),
        "content line should start with 4 spaces: {:?}",
        lines[1]
    );
}

#[test]
fn indent_0_still_has_newlines() {
    let json = Json::from_str(r#"{"key": "value"}"#).unwrap().indent(0);
    let plain = render_json_plain(&json);
    // Even with indent 0, pretty-printing adds newlines
    assert!(
        plain.contains('\n'),
        "should contain newlines even with indent 0"
    );
}

#[test]
fn indent_affects_nested_levels() {
    let json = Json::from_str(r#"{"a": {"b": "c"}}"#).unwrap().indent(3);
    let plain = render_json_plain(&json);
    let lines: Vec<&str> = plain.lines().collect();
    // Depth 1: 3 spaces, depth 2: 6 spaces
    let has_3_space = lines
        .iter()
        .any(|l| l.starts_with("   ") && !l.starts_with("      "));
    let has_6_space = lines.iter().any(|l| l.starts_with("      "));
    assert!(has_3_space, "should have 3-space indented lines: {plain}");
    assert!(has_6_space, "should have 6-space indented lines: {plain}");
}

#[test]
fn compact_mode_has_no_newlines_and_has_spaces() {
    let json = Json::from_str(r#"{"age": 30, "name": "Alice"}"#)
        .unwrap()
        .compact();
    let plain = render_json_plain(&json);
    assert!(
        !plain.contains('\n'),
        "compact output should be one line: {plain}"
    );
    assert!(plain.starts_with('{') && plain.ends_with('}'));
    assert!(
        plain.contains(": "),
        "compact output should have ': ': {plain}"
    );
    assert!(
        plain.contains(", "),
        "compact output should have ', ': {plain}"
    );
}

#[test]
fn ensure_ascii_escapes_non_ascii_characters() {
    let json = Json::from_str(r#"{"greeting": "こんにちは"}"#)
        .unwrap()
        .ensure_ascii(true);
    let plain = render_json_plain(&json);
    assert!(
        !plain.contains("こんにちは"),
        "ensure_ascii should escape unicode: {plain}"
    );
    assert!(
        plain.contains("\\u"),
        "ensure_ascii should contain unicode escapes: {plain}"
    );
}

#[test]
fn indent_str_tab_expands_using_console_tab_size() {
    let json = Json::from_str(r#"{"key": "value"}"#)
        .unwrap()
        .indent_str("\t");
    let out = render_json_via_console_custom_tab_size(&json, 4);
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines.len() >= 3);
    assert!(
        lines[1].starts_with("    "),
        "tab indent should expand to 4 spaces with tab_size=4: {:?}",
        lines[1]
    );
}

#[test]
fn json_indent_respects_tab_stops_and_the_visible_space_budget() {
    let console = Console::builder().width(4).tab_size(usize::MAX).build();
    let options = console.options().update_height(3);
    let data = serde_json::json!([1]);
    for json in [
        Json::new(data.clone()).indent(usize::MAX),
        Json::new(data).indent_str(" \t"),
    ] {
        let text: String = Renderable::render(&json, &console, &options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(text, "[\n    \n    ");
    }

    let json = Json::new(serde_json::json!([[1]])).indent_str(" \t");
    let text: String = json
        .render_with_tab_size(4)
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(text, "[\n    [\n        1\n    ]\n]");
}

#[test]
fn mixed_tab_indentation_uses_the_next_tab_stop_at_every_depth() {
    let json = Json::from_str(r#"{"outer":{"inner":[1]}}"#)
        .unwrap()
        .indent_str(" \t");
    let output = render_json_via_console_custom_tab_size(&json, 4);
    assert_eq!(
        output.trim_end_matches('\n'),
        "{\n    \"outer\": {\n        \"inner\": [\n            1\n        ]\n    }\n}"
    );
}

#[test]
fn unicode_indent_tab_stops_count_terminal_cells() {
    for (indent, expanded) in [("界\t", "界  "), ("e\u{301}\t", "e\u{301}   ")] {
        let json = Json::from_str(r#"{"outer":{"inner":1}}"#)
            .unwrap()
            .indent_str(indent);
        let output = render_json_via_console_custom_tab_size(&json, 4);
        assert_eq!(
            output.trim_end_matches('\n'),
            format!(
                "{{\n{expanded}\"outer\": {{\n{expanded}{expanded}\"inner\": 1\n{expanded}}}\n}}"
            )
        );
    }
}

#[test]
fn booleans_and_null_have_distinct_styles_in_ansi_output() {
    let json = Json::from_str(r#"{"t": true, "f": false, "n": null}"#).unwrap();
    let out = render_json_via_console(&json);
    // True should be bright green italic (91/92) and False should be bright red italic.
    // Style code ordering can vary, so allow both `3;92` and `92;3` forms.
    let true_ok = out.contains("\x1b[3;92mtrue") || out.contains("\x1b[92;3mtrue");
    let false_ok = out.contains("\x1b[3;91mfalse") || out.contains("\x1b[91;3mfalse");
    let null_ok = out.contains("\x1b[3;35mnull") || out.contains("\x1b[35;3mnull");
    assert!(true_ok, "expected styled true, got: {out}");
    assert!(false_ok, "expected styled false, got: {out}");
    assert!(null_ok, "expected styled null, got: {out}");
}

// ============================================================================
// 9. Sort keys
// ============================================================================

#[test]
fn sort_keys_alphabetical() {
    let json = Json::from_str(r#"{"zebra": 1, "apple": 2, "mango": 3}"#)
        .unwrap()
        .sort_keys(true);
    let plain = render_json_plain(&json);
    let apple_pos = plain.find(r#""apple""#).unwrap();
    let mango_pos = plain.find(r#""mango""#).unwrap();
    let zebra_pos = plain.find(r#""zebra""#).unwrap();
    assert!(apple_pos < mango_pos, "apple should come before mango");
    assert!(mango_pos < zebra_pos, "mango should come before zebra");
}

#[test]
fn unsorted_preserves_source_key_order() {
    let json = Json::from_str(r#"{"zebra": 1, "apple": 2, "mango": 3}"#)
        .unwrap()
        .compact();
    let expected = r#"{"zebra": 1, "apple": 2, "mango": 3}"#;
    assert_eq!(json.to_plain_string(), expected);
    assert_eq!(json.sort_keys(false).to_plain_string(), expected);
}

#[test]
fn new_preserves_map_insertion_order_unless_sorting_is_requested() {
    let mut object = serde_json::Map::new();
    object.insert("zebra".to_string(), serde_json::json!(1));
    object.insert("apple".to_string(), serde_json::json!(2));
    object.insert("mango".to_string(), serde_json::json!(3));
    let json = Json::new(serde_json::Value::Object(object)).compact();
    assert_eq!(
        json.to_plain_string(),
        r#"{"zebra": 1, "apple": 2, "mango": 3}"#
    );
    assert_eq!(
        json.sort_keys(true).to_plain_string(),
        r#"{"apple": 2, "mango": 3, "zebra": 1}"#
    );
}

#[test]
fn from_data_preserves_struct_field_order_unless_sorting_is_requested() {
    #[derive(serde::Serialize)]
    struct Record {
        zebra: u32,
        apple: u32,
        mango: u32,
    }
    let json = Json::from_data(&Record {
        zebra: 1,
        apple: 2,
        mango: 3,
    })
    .unwrap()
    .compact();
    assert_eq!(
        json.to_plain_string(),
        r#"{"zebra": 1, "apple": 2, "mango": 3}"#
    );
    assert_eq!(
        json.sort_keys(true).to_plain_string(),
        r#"{"apple": 2, "mango": 3, "zebra": 1}"#
    );
}

#[test]
fn sorting_applies_to_nested_objects_without_mutating_source_order() {
    let source = r#"{"z": {"second": 2, "first": 1}, "a": [{"y": true, "x": false}]}"#;
    let json = Json::from_str(source).unwrap().compact();
    assert_eq!(json.to_plain_string(), source);
    assert_eq!(
        json.clone().sort_keys(true).to_plain_string(),
        r#"{"a": [{"x": false, "y": true}], "z": {"first": 1, "second": 2}}"#
    );
    assert_eq!(json.to_plain_string(), source);
}

// ============================================================================
// 10. Error handling
// ============================================================================

#[test]
fn invalid_json_returns_error() {
    let result = Json::from_str("not valid json");
    assert!(result.is_err());
}

#[test]
fn invalid_json_error_display() {
    let err = Json::from_str("{invalid}").unwrap_err();
    let msg = format!("{err}");
    assert!(
        msg.contains("JSON parse error"),
        "error message should mention JSON: {msg}"
    );
}

#[test]
fn trailing_comma_is_invalid() {
    let result = Json::from_str(r#"{"key": "value",}"#);
    assert!(result.is_err(), "trailing comma should be invalid JSON");
}

#[test]
fn single_quotes_are_invalid() {
    let result = Json::from_str("{'key': 'value'}");
    assert!(result.is_err(), "single quotes should be invalid JSON");
}

// ============================================================================
// 11. Console integration: full rendering pipeline
// ============================================================================

#[test]
fn console_renders_json_with_ansi() {
    let json = Json::from_str(r#"{"status": "ok", "code": 200, "active": true}"#)
        .unwrap()
        .sort_keys(true);
    let output = render_json_via_console(&json);

    // Should contain ANSI codes from styling
    assert!(output.contains("\x1b["), "should have ANSI codes");
    // Should contain all values
    assert!(output.contains("ok"));
    assert!(output.contains("200"));
    assert!(output.contains("true"));
    // Should contain structural elements
    assert!(output.contains("{"));
    assert!(output.contains("}"));
}

#[test]
fn console_renders_json_array_with_nulls() {
    let json = Json::from_str(r#"[null, null, null]"#).unwrap();
    let output = render_json_via_console(&json);
    // Count occurrences of "null" in the output
    let null_count = output.matches("null").count();
    assert!(
        null_count >= 3,
        "should contain 3 nulls, found {null_count}: {output}"
    );
}

#[test]
fn json_segments_can_be_collected() {
    // Verify JSON renders to valid segments that can be composed
    let json = Json::from_str(r#"{"api": "v2", "healthy": true}"#).unwrap();
    let segments = json.render();
    assert!(!segments.is_empty(), "should produce segments");

    // Collect plain text from segments
    let plain: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(plain.contains("api"));
    assert!(plain.contains("v2"));
    assert!(plain.contains("true"));
}

// ============================================================================
// 12. Complex real-world documents
// ============================================================================

#[test]
fn api_response_like_document() {
    let input = r#"{
        "status": "success",
        "data": {
            "users": [
                {"id": 1, "name": "Alice", "email": "alice@example.com", "active": true},
                {"id": 2, "name": "Bob", "email": "bob@example.com", "active": false}
            ],
            "total": 2,
            "page": 1,
            "per_page": 10
        },
        "metadata": {
            "version": "2.0",
            "timestamp": "2025-01-01T00:00:00Z",
            "request_id": null
        }
    }"#;
    let json = Json::from_str(input).unwrap().sort_keys(true);
    let plain = render_json_plain(&json);

    // Verify structure is preserved
    assert!(plain.contains(r#""Alice""#));
    assert!(plain.contains(r#""Bob""#));
    assert!(plain.contains(r#""success""#));
    assert!(plain.contains("null"));
    assert!(plain.contains("true"));
    assert!(plain.contains("false"));
    assert!(plain.contains("10"));

    // Also render via console to verify no panics in the full pipeline
    let output = render_json_via_console(&json);
    assert!(output.contains("Alice"));
    assert!(output.contains("success"));
}

#[test]
fn config_file_like_document() {
    let input = r#"{
        "database": {
            "host": "localhost",
            "port": 5432,
            "name": "myapp",
            "ssl": true,
            "pool_size": 10
        },
        "redis": {
            "url": "redis://localhost:6379",
            "ttl": 3600
        },
        "features": ["auth", "logging", "metrics"]
    }"#;
    let json = Json::from_str(input).unwrap().indent(4).sort_keys(true);
    let plain = render_json_plain(&json);
    assert!(plain.contains(r#""localhost""#));
    assert!(plain.contains("5432"));
    assert!(plain.contains(r#""auth""#));
    assert!(plain.contains(r#""logging""#));
}
