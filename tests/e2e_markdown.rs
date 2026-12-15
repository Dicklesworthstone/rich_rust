//! End-to-end tests for Markdown rendering (requires `markdown` feature).
//!
//! Verifies markdown rendering across headers, lists, code blocks, links,
//! tables, blockquotes, inline formatting, and complex documents.

#![cfg(feature = "markdown")]

mod common;

use common::init_test_logging;
use rich_rust::prelude::*;
use rich_rust::renderables::{Markdown, Renderable};
use rich_rust::style::Attributes;
use rich_rust::text::JustifyMethod;

// =============================================================================
// Helper: render Markdown to collected text
// =============================================================================

fn render_md_text(source: &str, width: usize) -> String {
    let md = Markdown::new(source);
    let segments = md.render(width);
    segments.iter().map(|s| s.text.as_ref()).collect()
}

fn render_md_to_html(source: &str, width: usize) -> String {
    let md = Markdown::new(source);
    let console = Console::builder()
        .width(width)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(false)
        .build();

    console.begin_capture();
    console.print_renderable(&md);
    console.export_html(true)
}

fn console_export_text(source: &str, width: usize) -> String {
    let md = Markdown::new(source);
    let console = Console::builder()
        .width(width)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(false)
        .build();

    console.export_renderable_text(&md)
}

#[test]
fn markdown_measurement_uses_visible_inline_content_and_container_gutters() {
    let console = Console::builder().width(80).tab_size(4).build();
    for (source, minimum, maximum) in [
        ("", 0, 0),
        ("<!-- hidden -->", 0, 0),
        (
            "he**llo** [world](https://example.com/long-hidden-target)",
            5,
            11,
        ),
        ("a*bc*def", 6, 6),
        ("a\t[界](target)", 2, 6),
        ("a\u{7}b", 2, 2),
        ("one&NewLine;three", 5, 5),
        ("`a b`", 1, 5),
        ("![alt](logo.png)", 3, 6),
        ("![](folder/logo.svg)", 8, 11),
        ("[![a](img)](docs)", 2, 4),
        ("> - alpha beta", 11, 16),
        ("9. a\n10. bb", 8, 8),
        ("- outer\n  - inner", 13, 13),
        ("- [x] alpha beta", 9, 16),
        ("- ", 4, 4),
        ("see[^n]\n\n[^n]: alpha beta", 9, 14),
    ] {
        let markdown = Markdown::new(source);
        assert_eq!(
            console.measure(&markdown, None),
            Measurement::new(minimum, maximum),
            "{source:?}"
        );
        assert_eq!(markdown.source(), source);
    }
    for (source, minimum, maximum) in [
        ("[go](docs)", 6, 9),
        ("[go](<Read me.md>)", 14, 17),
        ("[![a](img)](docs)", 6, 11),
        ("[![a](img)]()", 2, 4),
    ] {
        let markdown = Markdown::new(source).hyperlinks(false);
        assert_eq!(
            console.measure(&markdown, None),
            Measurement::new(minimum, maximum),
            "{source:?}"
        );
    }
    assert_eq!(
        console.measure(&Markdown::new("- a").list_indent(0).bullet_char('界'), None),
        Measurement::exact(4)
    );
}

#[test]
fn markdown_measurement_includes_heading_code_and_table_geometry() {
    let console = Console::builder().width(80).tab_size(4).build();
    for (source, minimum, maximum) in [
        ("# hello world", 9, 15),
        ("# x", 5, 6),
        ("#", 4, 6),
        ("## hi there", 5, 8),
        ("> # title", 11, 11),
        ("---", 1, 80),
        ("> ---", 3, 80),
        ("```\na\tb\n```", 0, 7),
        ("```rust\na\tb\n```", 0, 7),
        ("    a\tb", 0, 7),
        ("```\nx\n```", 0, 4),
        ("```\n```", 0, 4),
        ("> ```\n> a\tb\n> ```", 2, 9),
        ("| A | B |\n|---|---|\n|hello world|界|", 14, 20),
        ("> | A | B |\n> |---|---|\n> |hello world|界|", 16, 22),
        ("| `ab` |\n|---|\n|[cd](url)|", 6, 6),
        ("| X |\n|---|\n|a\tb|", 5, 9),
    ] {
        assert_eq!(
            console.measure(&Markdown::new(source), None),
            Measurement::new(minimum, maximum),
            "{source:?}"
        );
    }
    assert_eq!(
        console.measure(
            &Markdown::new("| `ab` |\n|---|\n|[cd](url)|").hyperlinks(false),
            None
        ),
        Measurement::new(9, 12)
    );
    assert_eq!(
        console.measure(
            &Markdown::new("# hello world"),
            Some(console.options().update_width(5))
        ),
        Measurement::exact(5)
    );
}

#[test]
fn markdown_measurement_retains_inline_code_tab_policy_in_each_feature_mode() {
    let console = Console::builder().width(80).tab_size(8).build();
    let prose = Markdown::new("a `b\tc` z");
    assert_eq!(console.measure(&prose, None), Measurement::new(1, 12));
    let highlighted = prose.inline_code_lexer("text");
    #[cfg(feature = "syntax")]
    let expected = Measurement::new(1, 11);
    #[cfg(not(feature = "syntax"))]
    let expected = Measurement::new(1, 12);
    assert_eq!(console.measure(&highlighted, None), expected);

    let table = Markdown::new("| `b\tc` |\n|---|").inline_code_lexer("text");
    #[cfg(feature = "syntax")]
    let expected = Measurement::new(5, 9);
    #[cfg(not(feature = "syntax"))]
    let expected = Measurement::new(5, 13);
    assert_eq!(console.measure(&table, None), expected);
}

#[test]
fn markdown_measures_without_expanding_tabs_and_ignores_height_clipping() {
    let console = Console::builder().width(12).tab_size(usize::MAX).build();
    let markdown = Markdown::new("hello\tworld");
    assert_eq!(console.measure(&markdown, None), Measurement::new(5, 12));
    assert_eq!(
        console.measure(&markdown, Some(console.options().update_height(0))),
        Measurement::new(5, 12)
    );
    assert_eq!(
        console.measure(&markdown, Some(console.options().update_width(0))),
        Measurement::zero()
    );
    assert_eq!(
        console.measure(&Markdown::new("- x").list_indent(usize::MAX), None),
        Measurement::exact(12)
    );
    let fallback = Console::builder().width(80).tab_size(0).build();
    assert_eq!(
        fallback.measure(&Markdown::new("a\tb"), None),
        Measurement::new(1, 9)
    );
}

#[test]
fn markdown_table_measurement_accumulates_native_cell_bounds() {
    let console = Console::builder().width(80).build();
    let source = "| **Name** | Value |\n|:---|---:|\n|alpha beta|界|\n|tiny|\n|z|`long value`|ignored excess column content|";
    let markdown = Markdown::new(source);
    let quoted = Markdown::new(format!("> {}", source.replace('\n', "\n> ")));
    let native = Table::new()
        .box_style(&rich_rust::r#box::SQUARE)
        .with_columns([Column::new("Name"), Column::new("Value")])
        .with_row_cells(["alpha beta", "界"])
        .with_row_cells(["tiny", ""])
        .with_row_cells(["z", "long value"]);
    assert_eq!(console.measure(&native, None), Measurement::new(17, 27));

    for width in [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 18, 27, 40] {
        let options = console.options().update_width(width);
        assert_eq!(
            console.measure(&markdown, Some(options.clone())),
            console.measure(&native, Some(options.clone())),
            "width {width}"
        );
        if width >= 3 {
            let expected = console
                .measure(&native, Some(options.update_width(width - 2)))
                .add(2)
                .with_maximum(width);
            assert_eq!(
                console.measure(&quoted, Some(options)),
                expected,
                "quoted width {width}"
            );
        }
    }
}

#[test]
fn markdown_table_measurement_includes_hidden_rows_without_losing_tab_or_link_widths() {
    let destination = "https://example.com/details";
    let mut source = String::from("| A | B |\n|---|---|\n");
    source.push_str(&"|a|b|\n".repeat(3000));
    source.push_str(&format!("|alpha beta gamma|a\t[界]({destination})|\n"));

    for tab_size in [4, 8] {
        let console = Console::builder().width(80).tab_size(tab_size).build();
        for hyperlinks in [true, false] {
            let markdown = Markdown::new(&source).hyperlinks(hyperlinks);
            let mut last_cell = Text::new(if hyperlinks {
                "a\t界".to_owned()
            } else {
                format!("a\t界 ({destination})")
            });
            last_cell.tab_size = tab_size;
            let native = Table::new()
                .box_style(&rich_rust::r#box::SQUARE)
                .with_columns([Column::new("A"), Column::new("B")])
                .with_row_cells(["a", "b"])
                .with_row_cells([Text::new("alpha beta gamma"), last_cell]);

            for width in [0, 1, 3, 8, 20, 80] {
                let options = console.options().update_width(width);
                let expected = console.measure(&native, Some(options.clone()));
                assert_eq!(console.measure(&markdown, Some(options.clone())), expected);
                for height in [0, 1, 2] {
                    assert_eq!(
                        console.measure(&markdown, Some(options.update_height(height))),
                        expected,
                        "tab {tab_size}, hyperlinks {hyperlinks}, width {width}, height {height}"
                    );
                }
            }
        }
    }
}

#[test]
fn measured_markdown_composes_in_panels_align_columns_and_table_cells() {
    let console = Console::builder()
        .width(80)
        .force_terminal(false)
        .safe_box(false)
        .theme(
            Theme::from_style_definitions(
                [
                    ("markdown.strong", "bold red"),
                    ("markdown.link_url", "underline green"),
                ],
                true,
            )
            .unwrap(),
        )
        .build();
    let destination = "https://example.com/details";
    let markdown = Markdown::new(format!("**Hi** [界]({destination})"));
    assert_eq!(console.measure(&markdown, None), Measurement::new(2, 5));
    let panel = Panel::default()
        .padding(0)
        .expand(false)
        .with_measurable(&markdown);
    assert_eq!(console.measure(&panel, None), Measurement::exact(7));
    assert_eq!(
        console.export_renderable_text(&panel),
        "╭─────╮\n│Hi 界│\n╰─────╯\n"
    );
    let aligned = Align::from_measurable(&markdown).right().width(10);
    assert_eq!(console.export_renderable_text(&aligned), "     Hi 界");
    let columns = Columns::new(Vec::new())
        .push_measurable(&markdown)
        .push_measurable(Markdown::new("**OK**"))
        .gutter(2)
        .expand(false);
    assert_eq!(console.export_renderable_text(&columns), "Hi 界  OK");
    let mut table = Table::grid().padding(1, 0);
    table.add_row_cells([
        TableEntry::measurable(markdown.clone()),
        TableEntry::measurable(Markdown::new("**OK**")),
    ]);
    assert_eq!(console.measure(&table, None), Measurement::new(5, 8));
    assert_eq!(console.export_renderable_text(&table), "Hi 界 OK\n");

    for renderable in [&panel as &dyn Renderable, &aligned, &columns, &table] {
        let segments = renderable.render(&console, &console.options());
        let linked: String = segments
            .iter()
            .filter(|segment| {
                segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.link.as_deref() == Some(destination))
            })
            .map(|segment| {
                let style = segment.style.as_ref().unwrap();
                assert_eq!(style.color, Some(Color::parse("green").unwrap()));
                assert!(style.attributes.contains(Attributes::UNDERLINE));
                segment.text.as_ref()
            })
            .collect();
        assert_eq!(linked, "界");
        assert!(segments.iter().any(|segment| segment.text == "Hi"
            && segment.style.as_ref().is_some_and(|style| {
                style.color == Some(Color::parse("red").unwrap())
                    && style.attributes.contains(Attributes::BOLD)
            })));
    }

    let _theme = console.use_theme(
        Theme::from_style_definitions(
            [
                ("markdown.strong", "bold blue"),
                ("markdown.link_url", "underline magenta"),
            ],
            true,
        )
        .unwrap(),
        true,
    );
    assert_eq!(console.measure(&panel, None), Measurement::exact(7));
    for width in [20, 7, 4, 20] {
        console.set_width(Some(width));
        let segments = Renderable::render(&panel, &console, &console.options());
        let output: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(
            output
                .lines()
                .all(|row| rich_rust::cells::cell_len(row) <= width)
        );
        assert!(segments.iter().any(|segment| segment.text == "Hi"
            && segment.style.as_ref().is_some_and(|style| {
                style.color == Some(Color::parse("blue").unwrap())
                    && style.attributes.contains(Attributes::BOLD)
            })));
        assert!(segments.iter().any(|segment| segment.text == "界"
            && segment.style.as_ref().is_some_and(|style| {
                style.color == Some(Color::parse("magenta").unwrap())
                    && style.link.as_deref() == Some(destination)
            })));
    }
}

// =============================================================================
// 1. Headers
// =============================================================================

/// Test: H1 heading renders with bold+underline style.
#[test]
fn test_md_h1_heading() {
    init_test_logging();

    let md = Markdown::new("# Main Title");
    let segments = md.render(80);
    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("Main Title"), "H1 text should be present");

    let title_seg = segments
        .iter()
        .find(|s| s.text.contains("Main Title"))
        .expect("missing H1 segment");
    let style = title_seg.style.as_ref().expect("H1 should have style");
    assert!(
        style.attributes.contains(Attributes::BOLD),
        "H1 should be bold"
    );
    assert!(
        style.attributes.contains(Attributes::UNDERLINE),
        "H1 should be underlined"
    );
}

/// Test: H2 heading renders with bold style.
#[test]
fn test_md_h2_heading() {
    init_test_logging();

    let md = Markdown::new("## Section");
    let segments = md.render(80);
    let title_seg = segments
        .iter()
        .find(|s| s.text.contains("Section"))
        .expect("missing H2 segment");
    let style = title_seg.style.as_ref().expect("H2 should have style");
    assert!(
        style.attributes.contains(Attributes::BOLD),
        "H2 should be bold"
    );
}

/// Test: H3 heading renders with bold style.
#[test]
fn test_md_h3_heading() {
    init_test_logging();

    let md = Markdown::new("### Subsection");
    let segments = md.render(80);
    let title_seg = segments
        .iter()
        .find(|s| s.text.contains("Subsection"))
        .expect("missing H3 segment");
    let style = title_seg.style.as_ref().expect("H3 should have style");
    assert!(
        style.attributes.contains(Attributes::BOLD),
        "H3 should be bold"
    );
}

/// Test: H4-H6 share the same style.
#[test]
fn test_md_h4_h5_h6_headings() {
    init_test_logging();

    for (level, label) in [("####", "H4"), ("#####", "H5"), ("######", "H6")] {
        let source = format!("{level} {label} Heading");
        let text = render_md_text(&source, 80);
        assert!(
            text.contains(&format!("{label} Heading")),
            "{label} text should be present"
        );
    }
}

/// Test: All heading levels appear in a single document.
#[test]
fn test_md_all_heading_levels() {
    init_test_logging();

    let source = "# H1\n## H2\n### H3\n#### H4\n##### H5\n###### H6";
    let text = render_md_text(source, 80);
    for label in &["H1", "H2", "H3", "H4", "H5", "H6"] {
        assert!(text.contains(label), "heading {label} should be present");
    }
}

/// Test: Custom heading styles are applied.
#[test]
fn test_md_custom_h1_style() {
    init_test_logging();

    let custom_style = Style::new().italic();
    let md = Markdown::new("# Custom").h1_style(custom_style);
    let segments = md.render(80);
    let title_seg = segments
        .iter()
        .find(|s| s.text.contains("Custom"))
        .expect("missing segment");
    let style = title_seg.style.as_ref().expect("should have style");
    assert!(
        style.attributes.contains(Attributes::ITALIC),
        "custom H1 style should apply"
    );
}

// =============================================================================
// 2. Lists
// =============================================================================

/// Test: Unordered list renders bullet characters.
#[test]
fn test_md_unordered_list() {
    init_test_logging();

    let text = render_md_text("- Alpha\n- Beta\n- Gamma", 80);
    assert!(text.contains("Alpha"));
    assert!(text.contains("Beta"));
    assert!(text.contains("Gamma"));
    assert!(text.contains("•"), "default bullet should appear");
}

/// Test: Ordered list renders numbered items.
#[test]
fn test_md_ordered_list() {
    init_test_logging();

    let text = render_md_text("1. First\n2. Second\n3. Third", 80);
    assert!(text.contains("First"));
    assert!(text.contains("Second"));
    assert!(text.contains("Third"));
    assert!(text.contains("1."), "numbered prefix should appear");
    assert!(text.contains("2."));
    assert!(text.contains("3."));
}

#[test]
fn ordered_list_aligns_wrapped_items_across_a_digit_boundary() {
    let source = "9. alpha beta\n10. gamma";
    let text = render_md_text(source, 11);
    let rows: Vec<_> = text.lines().map(str::trim_end).collect();
    assert_eq!(rows, ["   9. alpha", "      beta", "  10. gamma"]);
}

#[test]
fn nested_ordered_lists_measure_only_their_own_items() {
    let source = "8. outer\n\n   99. inside\n   100. nested\n\n9. next";
    let text = render_md_text(source, 40);
    let rows: Vec<_> = text
        .lines()
        .map(str::trim_end)
        .filter(|row| !row.is_empty())
        .collect();
    assert_eq!(
        rows,
        [
            "  8. outer",
            "        99. inside",
            "       100. nested",
            "  9. next"
        ]
    );
}

#[test]
fn bounded_lists_reserve_content_space_with_extreme_indent() {
    let md = Markdown::new("- one\n- two").list_indent(usize::MAX);
    let text: String = md.render(4).iter().map(|s| s.text.as_ref()).collect();
    assert_eq!(text.lines().map(str::trim).collect::<String>(), "onetwo");
}

/// Test: Nested unordered lists increase indentation.
#[test]
fn test_md_nested_unordered_list() {
    init_test_logging();

    let source = "- Outer\n  - Inner\n    - Deep\n- Back";
    let text = render_md_text(source, 80);
    assert!(text.contains("Outer"));
    assert!(text.contains("Inner"));
    assert!(text.contains("Deep"));
    assert!(text.contains("Back"));
}

/// Nested lists align to the parent's full marker, including multi-digit numbers.
#[test]
fn test_md_nested_list_hanging_indent_restores_parent() {
    let source = "100. outer\n     - inner words that wrap\n\n     after\n101. next";
    let text = render_md_text(source, 22);
    let lines: Vec<_> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(
        lines,
        [
            "  100. outer",
            "         • inner words",
            "           that wrap",
            "       after",
            "  101. next",
        ]
    );
    assert!(
        text.lines()
            .all(|line| rich_rust::cells::cell_len(line) == 22)
    );
}

#[test]
fn test_md_empty_parent_list_item_keeps_its_own_marker() {
    let text = render_md_text("-\n  - child\n- next", 20);
    let lines: Vec<_> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(lines, ["  •", "      • child", "  • next"]);
}

/// Test: Task list renders checkbox symbols.
#[test]
fn test_md_task_list() {
    init_test_logging();

    let text = render_md_text("- [ ] Pending\n- [x] Done\n- [ ] Todo", 80);
    assert!(text.contains("Pending"));
    assert!(text.contains("Done"));
    assert!(text.contains("☐"), "unchecked box");
    assert!(text.contains("☑"), "checked box");
}

/// Test: Checked task checkbox has a color style (green).
#[test]
fn test_md_task_list_checked_style() {
    init_test_logging();

    let md = Markdown::new("- [x] Completed");
    let segments = md.render(80);
    let check_seg = segments
        .iter()
        .find(|s| s.text.contains('☑'))
        .expect("missing checkbox segment");
    let style = check_seg
        .style
        .as_ref()
        .expect("checkbox should have style");
    assert!(style.color.is_some(), "checked box should have a color");
}

/// Test: Custom bullet character replaces default.
#[test]
fn test_md_custom_bullet_char() {
    init_test_logging();

    let md = Markdown::new("- Item 1\n- Item 2").bullet_char('→');
    let segments = md.render(80);
    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("→"), "custom bullet should appear");
    assert!(!text.contains("•"), "default bullet should not appear");
}

/// Test: Custom list indent affects nested list spacing.
#[test]
fn test_md_custom_list_indent() {
    init_test_logging();

    let md = Markdown::new("- Outer\n  - Inner").list_indent(6);
    let segments = md.render(80);
    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("Outer"));
    assert!(text.contains("Inner"));
}

/// Test: Mixed ordered and unordered lists.
#[test]
fn test_md_mixed_list_types() {
    init_test_logging();

    let source = "1. Ordered first\n2. Ordered second\n\n- Bullet first\n- Bullet second";
    let text = render_md_text(source, 80);
    assert!(text.contains("Ordered first"));
    assert!(text.contains("1."));
    assert!(text.contains("Bullet first"));
    assert!(text.contains("•"));
}

/// Test: Multi-paragraph list item continues with indentation.
#[test]
fn test_md_list_item_multi_paragraph() {
    init_test_logging();

    let source = "- First paragraph\n\n  Second paragraph";
    let text = render_md_text(source, 80);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(lines.len() >= 2, "should have multiple content lines");
    assert!(lines[0].contains("First paragraph"));
    assert!(lines[1].contains("Second paragraph"));
}

// =============================================================================
// 3. Code Blocks
// =============================================================================

/// Test: Inline code renders with surrounding spaces.
#[test]
fn test_md_inline_code() {
    init_test_logging();

    let text = render_md_text("Use `println!()` here.", 80);
    assert!(
        text.contains("println!()"),
        "inline code text should appear"
    );
}

/// Test: Inline code has code_style applied.
#[test]
fn test_md_inline_code_style() {
    init_test_logging();

    let md = Markdown::new("Use `code` here.");
    let segments = md.render(80);
    let code_seg = segments
        .iter()
        .find(|s| s.text.contains("code"))
        .expect("missing inline code segment");
    let style = code_seg
        .style
        .as_ref()
        .expect("inline code should have style");
    assert!(style.bgcolor.is_some(), "code should have background color");
}

/// Test: Fenced code block renders content with indentation.
#[test]
fn test_md_fenced_code_block() {
    init_test_logging();

    let source = "```rust\nfn main() {\n    println!(\"hello\");\n}\n```";
    let text = render_md_text(source, 80);
    assert!(text.contains("fn main"), "code block content should appear");
    assert!(text.contains("println"), "code block content should appear");
}

/// Test: Code block applies code_block_style.
#[test]
fn test_md_code_block_style() {
    init_test_logging();

    let md = Markdown::new("```\nsome code\n```");
    let segments = md.render(80);
    let code_seg = segments
        .iter()
        .find(|s| s.text.contains("some code"))
        .expect("missing code block segment");
    let style = code_seg
        .style
        .as_ref()
        .expect("code block should have style");
    assert!(
        style.bgcolor.is_some(),
        "code block should have background color"
    );
}

/// Test: Code block without language hint still renders.
#[test]
fn test_md_code_block_no_language() {
    init_test_logging();

    let source = "```\nplain code\n```";
    let text = render_md_text(source, 80);
    assert!(text.contains("plain code"));
}

/// Test: Code block preserves multi-line structure.
#[test]
fn test_md_code_block_multiline() {
    init_test_logging();

    let source = "```\nline 1\nline 2\nline 3\n```";
    let text = render_md_text(source, 80);
    assert!(text.contains("line 1"));
    assert!(text.contains("line 2"));
    assert!(text.contains("line 3"));
}

/// Code wrapping reserves its padding before splitting source lines.
#[test]
fn test_md_code_blocks_preserve_complete_long_tokens() {
    let code = "abcdefghijklmnopqrstuvwxyz0123456789;[]{}";
    let sources = [
        format!("```rust\n{code}\n```"),
        format!("```text\n{code}\n```"),
        format!("```unknown-lexer\n{code}\n```"),
        format!("```\n{code}\n```"),
        format!("    {code}\n"),
    ];
    for source in &sources {
        for width in [6, 10, 20, 40] {
            let text = render_md_text(source, width);
            let lines: Vec<_> = text.lines().collect();
            assert!(lines.len() >= 3, "{source:?}, width {width}: {text:?}");
            assert!(
                lines
                    .iter()
                    .all(|line| rich_rust::cells::cell_len(line) == width),
                "{source:?}, width {width}: {text:?}"
            );
            assert!(lines.first().unwrap().chars().all(char::is_whitespace));
            assert!(lines.last().unwrap().chars().all(char::is_whitespace));
            let recovered: String = lines[1..lines.len() - 1]
                .iter()
                .map(|line| line[1..line.len() - 1].trim_end())
                .collect();
            assert_eq!(recovered, code, "{source:?}, width {width}: {text:?}");
        }
    }
}

/// Rich 13.9.4 drops these semicolons by wrapping before subtracting padding.
#[test]
fn test_md_narrow_code_keeps_semicolons_from_the_python_reference_case() {
    let code = "let x = 1234567890; let y = 1234567890;";
    let source = format!("```rust\n{code}\n```");
    let expected: String = code.chars().filter(|ch| !ch.is_whitespace()).collect();
    for width in [6, 10, 20] {
        let text = render_md_text(&source, width);
        let recovered: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
        assert_eq!(recovered, expected, "width {width}: {text:?}");
        assert_eq!(text.chars().filter(|&ch| ch == ';').count(), 2);
        assert!(
            text.lines()
                .all(|line| rich_rust::cells::cell_len(line) == width)
        );
    }
}

#[test]
fn test_md_code_blocks_keep_literal_spaces_at_wrap_boundaries() {
    for language in ["", "text", "rust"] {
        let source = format!("```{language}\n\"a  b\"\n```");
        let text = render_md_text(&source, 6);
        assert_eq!(
            text.lines().collect::<Vec<_>>(),
            ["      ", " \"a   ", " b\"   ", "      "],
            "language {language:?}: {text:?}"
        );
    }
}

#[test]
fn test_md_all_code_block_kinds_expand_tabs_before_layout() {
    let code = "界\ta\tz";
    for source in [
        format!("```text\n{code}\n```"),
        format!("```\n{code}\n```"),
        format!("    {code}\n"),
    ] {
        let wide = render_md_text(&source, 20);
        assert!(wide.contains("界  a   z"), "{source:?}: {wide:?}");
        assert!(!wide.contains('\t'), "{source:?}: {wide:?}");
        for width in [4, 6, 10] {
            let text = render_md_text(&source, width);
            assert!(!text.contains('\t'), "{source:?}, width {width}: {text:?}");
            assert!(
                text.lines()
                    .all(|line| rich_rust::cells::cell_len(line) == width),
                "{source:?}, width {width}: {text:?}"
            );
            let recovered: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
            assert_eq!(recovered, "界az", "{source:?}, width {width}: {text:?}");
        }
    }
}

#[test]
fn test_md_code_blocks_keep_wide_characters_in_two_and_three_cell_allocations() {
    let code = "界😀e\u{301}漢";
    for language in ["", "text", "rust"] {
        let source = format!("```{language}\n{code}\n```");
        for width in [2, 3, 4, 6, 10] {
            let text = render_md_text(&source, width);
            assert!(
                text.lines()
                    .all(|line| rich_rust::cells::cell_len(line) == width),
                "language {language:?}, width {width}: {text:?}"
            );
            let recovered: String = text.chars().filter(|ch| !ch.is_whitespace()).collect();
            assert_eq!(
                recovered, code,
                "language {language:?}, width {width}: {text:?}"
            );
        }
    }
}

#[test]
fn test_md_empty_fences_keep_one_content_row_and_vertical_padding() {
    for language in ["", "text", "rust"] {
        for content in ["", "\n"] {
            let source = format!("```{language}\n{content}```");
            for width in [1, 2, 6, 20] {
                let text = render_md_text(&source, width);
                let lines: Vec<_> = text.lines().collect();
                assert_eq!(lines.len(), 3, "{source:?}, width {width}: {text:?}");
                assert!(
                    lines
                        .iter()
                        .all(|line| line.chars().all(char::is_whitespace))
                );
                assert!(
                    lines
                        .iter()
                        .all(|line| rich_rust::cells::cell_len(line) == width),
                    "{source:?}, width {width}: {text:?}"
                );
            }
        }
    }
}

#[test]
fn test_md_code_blocks_preserve_blank_source_rows() {
    for language in ["", "text", "rust"] {
        let source = format!("```{language}\nfirst\n\nlast\n\n```");
        let text = render_md_text(&source, 16);
        assert_eq!(
            text.lines().map(str::trim).collect::<Vec<_>>(),
            ["", "first", "", "last", "", ""],
            "language {language:?}: {text:?}"
        );
    }
}

#[test]
fn test_md_nested_code_blocks_keep_all_source_inside_their_gutters() {
    let code = "abcdefghijklmnopqrstuv;[]{}";
    for language in ["", "text", "rust"] {
        for source in [
            format!("> > ```{language}\n> > {code}\n> > ```"),
            format!("- ```{language}\n  {code}\n  ```"),
            format!("- > ```{language}\n  > {code}\n  > ```"),
        ] {
            for width in [6, 10, 20, 32] {
                let text = render_md_text(&source, width);
                assert!(
                    text.lines()
                        .all(|line| rich_rust::cells::cell_len(line) == width),
                    "{source:?}, width {width}: {text:?}"
                );
                let recovered: String = text
                    .chars()
                    .filter(|ch| ch.is_ascii_alphanumeric() || ";[]{}".contains(*ch))
                    .collect();
                assert_eq!(recovered, code, "{source:?}, width {width}: {text:?}");
            }
        }
    }
}

#[test]
fn test_md_code_block_wrapping_preserves_explicit_style_links_and_neighboring_links() {
    let code = "abcdef界ghij;[]{}";
    let code_url = "https://example.com/code";
    let background = Color::from_rgb(11, 22, 33);
    let block_style = Style::new()
        .italic()
        .bgcolor(background.clone())
        .link(code_url);
    for language in ["", "text", "rust"] {
        let source = format!(
            "[before](https://example.com/before)\n\n```{language}\n{code}\n```\n\n[after](https://example.com/after)"
        );
        let md = Markdown::new(&source).code_block_style(block_style.clone());
        for width in [6, 10, 20] {
            let segments = md.render(width);
            let mut recovered = String::new();
            for segment in &segments {
                if let Some(style) = &segment.style
                    && style.link.as_deref() == Some(code_url)
                {
                    assert!(style.attributes.contains(Attributes::ITALIC));
                    assert_eq!(style.bgcolor, Some(background.clone()));
                    recovered.extend(segment.text.chars().filter(|ch| !ch.is_whitespace()));
                }
            }
            assert_eq!(recovered, code, "language {language:?}, width {width}");
            for label in ["before", "after"] {
                let url = format!("https://example.com/{label}");
                let linked: String = segments
                    .iter()
                    .filter(|segment| {
                        segment
                            .style
                            .as_ref()
                            .is_some_and(|style| style.link.as_deref() == Some(url.as_str()))
                    })
                    .flat_map(|segment| segment.text.chars())
                    .filter(|ch| !ch.is_whitespace())
                    .collect();
                assert_eq!(linked, label, "language {language:?}, width {width}");
            }
        }
    }
}

#[test]
fn test_md_code_blocks_retain_natural_width_and_obey_explicit_viewports() {
    let code = "abcdefghijklmnopqrstuvwxyz;";
    let md = Markdown::new(format!("```\n{code}\n```"));
    let natural: String = md
        .render(0)
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert!(natural.contains(code));
    assert_eq!(natural.lines().count(), 3);

    let console = Console::builder().width(10).height(1).build();
    let mut options = console.options();
    options.height = None;
    options.max_height = 1;
    let scrolling: String = Renderable::render(&md, &console, &options)
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert!(scrolling.lines().count() > 1);

    options.height = Some(2);
    let bounded: String = Renderable::render(&md, &console, &options)
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert!(bounded.lines().count() <= 1);

    options.height = Some(0);
    assert!(Renderable::render(&md, &console, &options).is_empty());
    options.height = None;
    options.max_width = 0;
    assert!(Renderable::render(&md, &console, &options).is_empty());
}

#[test]
fn test_md_plain_code_long_line_keeps_every_character_at_narrow_width() {
    let code = "abcdefgh".repeat(4096);
    for source in [format!("```\n{code}\n```"), format!("    {code}\n")] {
        let text = render_md_text(&source, 6);
        let lines: Vec<_> = text.lines().collect();
        assert!(
            lines
                .iter()
                .all(|line| rich_rust::cells::cell_len(line) == 6)
        );
        let recovered: String = lines[1..lines.len() - 1]
            .iter()
            .map(|line| line[1..line.len() - 1].trim_end())
            .collect();
        assert_eq!(recovered, code);
    }
}

#[test]
fn test_md_plain_code_one_cell_replacement_keeps_combining_marks() {
    let text = render_md_text("```\n界\u{301}a\n```", 1);
    assert_eq!(
        text.lines().collect::<Vec<_>>(),
        [" ", " \u{301}", "a", " "]
    );
    assert!(
        text.lines()
            .all(|line| rich_rust::cells::cell_len(line) == 1)
    );
}

/// Test: Custom code block style overrides default.
#[test]
fn test_md_custom_code_block_style() {
    init_test_logging();

    let custom = Style::new().italic();
    let md = Markdown::new("```\ncode\n```").code_block_style(custom);
    let segments = md.render(80);
    let code_seg = segments
        .iter()
        .find(|s| s.text.contains("code"))
        .expect("missing code segment");
    let style = code_seg.style.as_ref().expect("should have style");
    assert!(
        style.attributes.contains(Attributes::ITALIC),
        "custom code block style should apply"
    );
}

/// Code themes apply to fenced, unlabelled, and indented blocks without changing source text.
#[cfg(feature = "syntax")]
#[test]
fn test_md_code_theme_controls_all_block_kinds() {
    for source in [
        "```rust\nlet count = 3;\n```",
        "```unknown-lexer\nlet count = 3;\n```",
        "```\nlet count = 3;\n```",
        "    let count = 3;\n",
    ] {
        let dark = Markdown::new(source).code_theme("base16-ocean.dark");
        let light = Markdown::new(source).code_theme("InspiredGitHub");
        let dark_segments = dark.render(36);
        let light_segments = light.render(36);
        let plain = |segments: &[Segment<'_>]| -> String {
            segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect()
        };
        assert_eq!(plain(&dark_segments), plain(&light_segments));
        assert!(plain(&light_segments).contains("let count = 3;"));
        assert!(
            plain(&light_segments)
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) == 36)
        );
        let background = |segments: &[Segment<'_>]| {
            segments
                .iter()
                .find(|segment| segment.text.contains("let"))
                .and_then(|segment| segment.style.as_ref())
                .and_then(|style| style.bgcolor.clone())
                .expect("the code theme supplies a background")
        };
        assert_ne!(background(&dark_segments), background(&light_segments));
    }
}

/// An explicit block style is honored even when a language enables syntax highlighting.
#[cfg(feature = "syntax")]
#[test]
fn test_md_highlighted_block_respects_explicit_style() {
    let background = Color::from_rgb(12, 34, 56);
    let md = Markdown::new("```rust\nlet count = 3;\n```")
        .code_theme("python-rich-default")
        .code_block_style(Style::new().italic().bgcolor(background.clone()));
    let segments = md.render(32);
    for segment in segments.iter().filter(|segment| segment.text != "\n") {
        let style = segment.style.as_ref().expect("code and padding are styled");
        assert_eq!(style.bgcolor, Some(background.clone()));
        assert!(style.attributes.contains(Attributes::ITALIC));
    }
    let color_for = |needle: &str| {
        segments
            .iter()
            .find(|segment| segment.text == needle)
            .and_then(|segment| segment.style.as_ref())
            .and_then(|style| style.color.clone())
    };
    assert_eq!(color_for("let"), Some(Color::from_rgb(102, 217, 239)));
    assert_eq!(color_for("3"), Some(Color::from_rgb(174, 129, 255)));
}

/// Supplementary grammars are shared by nested fences and linked inline code.
#[cfg(feature = "syntax")]
#[test]
fn supplementary_grammars_highlight_markdown_fences_and_linked_table_code() {
    for (language, code) in [
        ("toml", "count = 42"),
        ("ts", "const count: number = 42;"),
        ("tsx", "const view = <main>{42}</main>;"),
    ] {
        let source = format!(
            "> ```{language}\n> {code}\n> ```\n\n| Code |\n| --- |\n| [**`{code}`**](https://example.org/code) |"
        );
        let markdown = Markdown::new(&source)
            .inline_code_lexer(language)
            .code_style(Style::new().italic());
        for width in [36, 72] {
            let segments = markdown.render(width);
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert!(
                plain
                    .lines()
                    .all(|line| rich_rust::cells::cell_len(line) <= width)
            );
            assert_eq!(plain.matches("42").count(), 2, "{language}, width {width}");
            let numbers: Vec<_> = segments
                .iter()
                .filter(|segment| segment.text.contains("42"))
                .collect();
            assert_eq!(numbers.len(), 2);
            for number in numbers {
                assert_eq!(
                    number.style.as_ref().and_then(|style| style.color.clone()),
                    Some(Color::from_rgb(174, 129, 255)),
                    "{language}: both fenced and inline code use the supplementary grammar"
                );
            }
            let mut linked = String::new();
            for segment in &segments {
                if let Some(style) = &segment.style
                    && style.link.as_deref() == Some("https://example.org/code")
                {
                    assert!(style.attributes.contains(Attributes::BOLD));
                    assert!(style.attributes.contains(Attributes::ITALIC));
                    linked.extend(segment.text.chars().filter(|ch| !ch.is_whitespace()));
                }
            }
            assert_eq!(
                linked,
                code.chars()
                    .filter(|ch| !ch.is_whitespace())
                    .collect::<String>()
            );
        }
        assert_eq!(markdown.source(), source);
    }
}

#[cfg(feature = "syntax")]
#[test]
fn markdown_can_mix_custom_primary_and_supplementary_grammars_in_one_document() {
    let source = "| Event |\n| --- |\n| [`ALERT`](next) |\n\n\
                  > ```alert\n> ALERT\n> ```\n\n\
                  ```python\nvalue = 42\n```\n\n\
                  ```toml\ncount = 42\n```";
    let isolated = Markdown::new(source)
        .inline_code_lexer("alert")
        .syntax_set(markdown_test_grammars());
    let extended = isolated.clone().extra_syntax_set(markdown_test_grammars());
    let replaced = extended.clone().syntax_set(markdown_test_grammars());
    for width in [18, 48] {
        let segments = extended.render(width);
        let token_colors = |token: &str| {
            segments
                .iter()
                .filter(|s| s.text.trim() == token)
                .map(|s| s.style.as_ref().unwrap().color.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            token_colors("42"),
            vec![Some(Color::from_rgb(174, 129, 255)); 2]
        );
        assert_eq!(
            token_colors("ALERT"),
            vec![Some(Color::from_rgb(102, 217, 239)); 2]
        );
        assert!(segments.iter().any(|s| s.text.contains("ALERT")
            && s.style.as_ref().and_then(|style| style.link.as_deref()) == Some("next")));
        assert_ne!(segments, isolated.render(width));
        assert_eq!(replaced.render(width), isolated.render(width));
    }
}

#[cfg(feature = "syntax")]
#[test]
fn markdown_custom_registries_do_not_import_supplementary_grammars() {
    let scoped = Markdown::new("`count = 42`\n\n```toml\ncount = 42\n```")
        .inline_code_lexer("toml")
        .syntax_set(markdown_test_grammars());
    let plain = Markdown::new("`count = 42`\n\n```text\ncount = 42\n```")
        .inline_code_lexer("text")
        .syntax_set(markdown_test_grammars());
    assert_eq!(scoped.render(40), plain.render(40));
    let rendered: String = scoped
        .render(40)
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(rendered.matches("count = 42").count(), 2);
}

/// Inline token colors retain their enclosing styles and links after prose wrapping.
#[cfg(feature = "syntax")]
#[test]
fn test_md_inline_highlighting_preserves_wrapped_links_and_emphasis() {
    let md = Markdown::new("**[`let count = 3;`](https://example.org)** after")
        .inline_code_lexer("rust")
        .code_style(Style::new().italic());
    for width in [8, 20, 48] {
        let segments = md.render(width);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(
            plain
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) == width),
            "width {width}: {plain:?}"
        );
        let mut linked = String::new();
        for segment in &segments {
            if let Some(style) = &segment.style
                && style.link.as_deref() == Some("https://example.org")
            {
                assert!(style.attributes.contains(Attributes::BOLD));
                assert!(style.attributes.contains(Attributes::ITALIC));
                linked.extend(segment.text.chars().filter(|ch| !ch.is_whitespace()));
            }
        }
        assert_eq!(linked, "letcount=3;");
        let keyword = segments
            .iter()
            .find(|segment| segment.text == "let")
            .unwrap();
        assert_eq!(
            keyword.style.as_ref().unwrap().color,
            Some(Color::from_rgb(102, 217, 239))
        );
        let number = segments.iter().find(|segment| segment.text == "3").unwrap();
        assert_eq!(
            number.style.as_ref().unwrap().color,
            Some(Color::from_rgb(174, 129, 255))
        );
        assert!(segments.iter().any(|segment| {
            segment.text.contains("after")
                && segment
                    .style
                    .as_ref()
                    .is_none_or(|style| style.link.is_none())
        }));
    }
}

/// Inline highlighting uses its own theme when configured, otherwise the block theme.
#[cfg(feature = "syntax")]
#[test]
fn test_md_inline_theme_inherits_and_overrides_block_theme() {
    let source = "`let x = 3;`\n\n```rust\nlet x = 3;\n```";
    let inherited = Markdown::new(source)
        .code_theme("InspiredGitHub")
        .inline_code_lexer("rust");
    let overridden = inherited.clone().inline_code_theme("base16-ocean.dark");
    let inherited_segments = inherited.render(40);
    let overridden_segments = overridden.render(40);
    let backgrounds = |segments: &[Segment<'_>]| -> Vec<_> {
        segments
            .iter()
            .filter(|segment| segment.text == "let")
            .map(|segment| segment.style.as_ref().unwrap().bgcolor.clone())
            .collect()
    };
    let inherited_backgrounds = backgrounds(&inherited_segments);
    let overridden_backgrounds = backgrounds(&overridden_segments);
    assert_eq!(inherited_backgrounds.len(), 2);
    assert_eq!(overridden_backgrounds.len(), 2);
    assert_eq!(inherited_backgrounds[0], inherited_backgrounds[1]);
    assert_ne!(overridden_backgrounds[0], overridden_backgrounds[1]);
    assert_eq!(overridden_backgrounds[1], inherited_backgrounds[1]);

    // Selecting a palette alone does not turn on an inline lexer.
    let plain = Markdown::new("`let x = 3;`");
    let palette_only = plain.clone().inline_code_theme("InspiredGitHub");
    assert_eq!(plain.render(40), palette_only.render(40));
}

#[cfg(feature = "syntax")]
#[test]
fn test_md_inline_highlighting_survives_table_reflow() {
    let md = Markdown::new("| Code |\n| --- |\n| [**`let x = \"界界\";`**](https://example.org) |")
        .inline_code_lexer("rust");
    for width in [12, 24] {
        let segments = md.render(width);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(
            plain
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) == width)
        );
        let mut code = String::new();
        for segment in segments {
            if let Some(style) = &segment.style
                && style.link.as_deref() == Some("https://example.org")
            {
                assert!(style.attributes.contains(Attributes::BOLD));
                code.extend(segment.text.chars().filter(|ch| !ch.is_whitespace()));
            }
        }
        assert_eq!(code, "letx=\"界界\";");
    }
}

#[cfg(feature = "syntax")]
fn markdown_test_grammars() -> std::sync::Arc<syntect::parsing::SyntaxSet> {
    use syntect::parsing::{SyntaxDefinition, SyntaxSetBuilder};

    let definition = SyntaxDefinition::load_from_str(
        r"%YAML 1.2
---
name: AlertLanguage
file_extensions: [alert]
scope: source.alert
contexts:
  main:
    - match: '\bALERT\b'
      scope: keyword.control.alert
...
",
        true,
        None,
    )
    .unwrap();
    let mut builder = SyntaxSetBuilder::new();
    builder.add(definition);
    std::sync::Arc::new(builder.build())
}

#[cfg(feature = "syntax")]
fn markdown_test_themes() -> std::sync::Arc<syntect::highlighting::ThemeSet> {
    use syntect::highlighting::{
        Color as TokenColor, FontStyle, StyleModifier, Theme, ThemeItem, ThemeSet,
    };

    let color = |r, g, b| TokenColor { r, g, b, a: 255 };
    let mut themes = ThemeSet::new();
    for (name, keyword) in [
        ("document", color(119, 136, 153)),
        ("inline", color(170, 187, 204)),
        ("python-rich-default", color(119, 136, 153)),
    ] {
        let mut theme = Theme::default();
        theme.settings.foreground = Some(color(17, 34, 51));
        theme.settings.background = Some(color(68, 85, 102));
        theme.scopes.push(ThemeItem {
            scope: "keyword.control.alert".parse().unwrap(),
            style: StyleModifier {
                foreground: Some(keyword),
                font_style: Some(FontStyle::ITALIC),
                ..StyleModifier::default()
            },
        });
        themes.themes.insert(name.to_owned(), theme);
    }
    std::sync::Arc::new(themes)
}

/// Custom registries are shared by block and inline highlighting, with independent themes.
#[cfg(feature = "syntax")]
#[test]
fn test_md_custom_registries_highlight_blocks_and_inline_code() {
    let md = Markdown::new("`ALERT normal`\n\n```alert\nALERT normal\n```")
        .syntax_set(markdown_test_grammars())
        .theme_set(markdown_test_themes())
        .inline_code_lexer("alert")
        .code_theme("document");
    for (document, colors) in [
        (
            md.clone(),
            [
                Color::from_rgb(119, 136, 153),
                Color::from_rgb(119, 136, 153),
            ],
        ),
        (
            md.clone().inline_code_theme("inline"),
            [
                Color::from_rgb(170, 187, 204),
                Color::from_rgb(119, 136, 153),
            ],
        ),
    ] {
        let segments = document.render(32);
        let keywords: Vec<_> = segments
            .iter()
            .filter(|segment| segment.text == "ALERT")
            .collect();
        assert_eq!(keywords.len(), 2);
        for (keyword, color) in keywords.into_iter().zip(colors) {
            let style = keyword.style.as_ref().unwrap();
            assert_eq!(style.color, Some(color));
            assert_eq!(style.bgcolor, Some(Color::from_rgb(68, 85, 102)));
            assert!(style.attributes.contains(Attributes::ITALIC));
        }
    }
}

/// Registry-backed tokens retain their styles and links through nested document reflow.
#[cfg(feature = "syntax")]
#[test]
fn test_md_custom_registries_survive_nested_blocks_and_table_reflow() {
    let md = Markdown::new(
        "> ```alert\n> ALERT normal\n> ```\n\n| Code |\n| --- |\n| [**`ALERT normal`**](https://example.com/code) |",
    )
    .syntax_set(markdown_test_grammars())
    .theme_set(markdown_test_themes())
    .inline_code_lexer("alert")
    .code_theme("document");
    for width in [18, 32] {
        let segments = md.render(width);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(
            plain
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) == width)
        );
        let keywords: Vec<_> = segments
            .iter()
            .filter(|segment| segment.text == "ALERT")
            .collect();
        assert_eq!(keywords.len(), 2);
        for keyword in keywords {
            assert_eq!(
                keyword.style.as_ref().unwrap().color,
                Some(Color::from_rgb(119, 136, 153))
            );
        }
        let mut linked = String::new();
        for segment in &segments {
            if let Some(style) = &segment.style
                && style.link.as_deref() == Some("https://example.com/code")
            {
                assert!(style.attributes.contains(Attributes::BOLD));
                linked.extend(segment.text.chars().filter(|ch| !ch.is_whitespace()));
            }
        }
        assert_eq!(linked, "ALERTnormal");
    }
}

/// Custom names override built-in palettes without hiding other built-in themes.
#[cfg(feature = "syntax")]
#[test]
fn test_md_custom_themes_override_names_and_retain_fallbacks() {
    let source = "`let x = 3;`\n\n```rust\nlet x = 3;\n```";
    let baseline = Markdown::new(source).inline_code_lexer("rust");
    let registered = baseline.clone().theme_set(markdown_test_themes());
    let segments = registered.render(32);
    let keywords: Vec<_> = segments
        .iter()
        .filter(|segment| segment.text.contains("let"))
        .collect();
    assert_eq!(keywords.len(), 2);
    for keyword in keywords {
        assert_eq!(
            keyword.style.as_ref().unwrap().bgcolor,
            Some(Color::from_rgb(68, 85, 102)),
            "the custom python-rich-default theme replaces the default palette"
        );
    }
    assert_eq!(
        registered.code_theme("InspiredGitHub").render(32),
        baseline.code_theme("InspiredGitHub").render(32)
    );

    // A registry may omit both the requested grammar and Plain Text. The
    // fallback still preserves literal source and uses the selected theme.
    let fallback = Markdown::new("`[red]界[/]`\n\n```unknown\n[red]界[/]\n```")
        .syntax_set(markdown_test_grammars())
        .theme_set(markdown_test_themes())
        .inline_code_lexer("unknown")
        .code_theme("document");
    let segments = fallback.render(32);
    let plain: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(plain.matches("[red]界[/]").count(), 2);
    for segment in segments
        .iter()
        .filter(|segment| segment.text.contains("[red]"))
    {
        assert_eq!(
            segment.style.as_ref().unwrap().bgcolor,
            Some(Color::from_rgb(68, 85, 102))
        );
    }
}

/// Unknown configuration falls back independently and preserves literal markup-like code.
#[cfg(feature = "syntax")]
#[test]
fn test_md_unknown_code_configuration_preserves_source() {
    let source = "`[red]界[/]`\n\n```unknown-lexer\n[red]界[/]\n```";
    let md = Markdown::new(source)
        .code_theme("unknown-theme")
        .inline_code_lexer("unknown-lexer")
        .inline_code_theme("unknown-inline-theme");
    let output: String = md
        .render(40)
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(output.matches("[red]界[/]").count(), 2);
    assert!(
        output
            .lines()
            .all(|line| rich_rust::cells::cell_len(line) == 40)
    );

    let known_lexer = Markdown::new("```rust\nlet x = 3;\n```").code_theme("unknown-theme");
    let segments = known_lexer.render(40);
    let keyword = segments
        .iter()
        .find(|segment| segment.text == "let")
        .unwrap();
    assert_eq!(
        keyword.style.as_ref().unwrap().color,
        Some(Color::from_rgb(102, 217, 239)),
        "an unknown theme must not discard a known lexer"
    );
}

/// Syntax configuration is harmless when only the Markdown feature is compiled.
#[cfg(not(feature = "syntax"))]
#[test]
fn test_md_code_configuration_without_syntax_retains_styled_text() {
    let source = "`let x = 3;`\n\n```rust\nlet x = 3;\n```";
    let baseline = Markdown::new(source).code_block_style(Style::new().italic());
    let configured = baseline
        .clone()
        .code_theme("InspiredGitHub")
        .inline_code_lexer("rust")
        .inline_code_theme("base16-ocean.dark");
    assert_eq!(baseline.render(40), configured.render(40));
}

// =============================================================================
// 4. Links
// =============================================================================

/// Test: By default (`hyperlinks=true`), link text renders without a URL suffix.
#[test]
fn test_md_link_default_hides_url_suffix() {
    init_test_logging();

    let text = render_md_text("[Click here](https://example.com)", 80);
    assert!(text.contains("Click here"), "link text");
    assert!(
        !text.contains("example.com"),
        "URL suffix should not be rendered"
    );
}

/// Test: With `hyperlinks=false`, links render as `text (url)` (no OSC8).
#[test]
fn test_md_link_hyperlinks_disabled_shows_url_suffix() {
    init_test_logging();

    let md = Markdown::new("[Click here](https://example.com)").hyperlinks(false);
    let segments = md.render(80);
    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("Click here"), "link text should remain");
    assert!(
        text.contains("example.com"),
        "URL suffix should be rendered"
    );
    assert!(text.contains(" (https://example.com)"));
}

/// Test: Link text has `link_style` applied and includes an OSC8 link when enabled.
#[test]
fn test_md_link_style() {
    init_test_logging();

    let md = Markdown::new("[Example](https://example.com)");
    let segments = md.render(80);
    let link_seg = segments
        .iter()
        .find(|s| s.text.contains("Example"))
        .expect("missing link segment");
    let style = link_seg.style.as_ref().expect("link should have style");
    assert!(
        style.attributes.contains(Attributes::UNDERLINE),
        "link should be underlined"
    );
    assert_eq!(
        style.link.as_deref(),
        Some("https://example.com"),
        "link should carry OSC8 URL in style"
    );
}

/// Test: Multiple links in one line.
#[test]
fn test_md_multiple_links() {
    init_test_logging();

    let source = "[First](https://first.com) and [Second](https://second.com)";
    let text = render_md_text(source, 120);
    assert!(text.contains("First"));
    assert!(text.contains("Second"));
    assert!(!text.contains("first.com"));
    assert!(!text.contains("second.com"));
}

/// Test: Custom link style overrides default.
#[test]
fn test_md_custom_link_style() {
    init_test_logging();

    let custom = Style::new().bold();
    let md = Markdown::new("[Bold Link](https://example.com)").link_style(custom);
    let segments = md.render(80);
    let link_seg = segments
        .iter()
        .find(|s| s.text.contains("Bold Link"))
        .expect("missing link segment");
    let style = link_seg.style.as_ref().expect("should have style");
    assert!(
        style.attributes.contains(Attributes::BOLD),
        "custom link style should apply"
    );
}

// =============================================================================
// 5. Tables
// =============================================================================

/// Test: Table renders header and data rows with borders.
#[test]
fn test_md_table_basic() {
    init_test_logging();

    let source = "| Name | Age |\n|------|-----|\n| Alice | 30 |\n| Bob | 25 |";
    let text = render_md_text(source, 80);
    assert!(text.contains("Name"));
    assert!(text.contains("Age"));
    assert!(text.contains("Alice"));
    assert!(text.contains("Bob"));
    assert!(text.contains("┌"), "top border");
    assert!(text.contains("│"), "vertical border");
    assert!(text.contains("─"), "horizontal border");
    assert!(text.contains("┘"), "bottom border");
}

/// Test: Table with column alignment.
#[test]
fn test_md_table_alignment() {
    init_test_logging();

    let source = "| Left | Center | Right |\n|:-----|:------:|------:|\n| a | b | c |";
    let text = render_md_text(source, 80);
    assert!(text.contains("Left"));
    assert!(text.contains("Center"));
    assert!(text.contains("Right"));
}

/// Test: Table header segments have table_header_style (bold).
#[test]
fn test_md_table_header_style() {
    init_test_logging();

    let md = Markdown::new("| H1 | H2 |\n|---|---|\n| a | b |");
    let segments = md.render(80);
    let header_seg = segments
        .iter()
        .find(|s| s.text.trim() == "H1" || s.text.trim() == "H2")
        .expect("missing header segment");
    let style = header_seg
        .style
        .as_ref()
        .expect("table header should have style");
    assert!(
        style.attributes.contains(Attributes::BOLD),
        "header should be bold"
    );
}

/// Test: Table border segments have table_border_style.
#[test]
fn test_md_table_border_style() {
    init_test_logging();

    let md = Markdown::new("| A |\n|---|\n| x |");
    let segments = md.render(80);
    let border_seg = segments
        .iter()
        .find(|s| s.text.contains("┌") || s.text.contains("─"))
        .expect("missing border segment");
    assert!(border_seg.style.is_some(), "table border should have style");
}

/// Test: Table with Unicode content has consistent column widths.
#[test]
fn test_md_table_unicode_width() {
    init_test_logging();

    let source = "| Col |\n|-----|\n| 日本 |\n| abc |";
    let text = render_md_text(source, 80);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(lines.len() >= 3, "should have header + separator + rows");
}

/// Test: Table with many columns renders all of them.
#[test]
fn test_md_table_many_columns() {
    init_test_logging();

    let source = "| A | B | C | D | E |\n|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 |";
    let text = render_md_text(source, 120);
    for col in &["A", "B", "C", "D", "E", "1", "2", "3", "4", "5"] {
        assert!(text.contains(col), "column {col} should appear");
    }
}

// =============================================================================
// 6. Blockquotes
// =============================================================================

/// Test: Blockquote renders with vertical bar prefix.
#[test]
fn test_md_blockquote() {
    init_test_logging();

    let text = render_md_text("> This is quoted", 80);
    assert!(text.contains("This is quoted"));
    assert!(text.contains("│"), "blockquote prefix");
}

/// Test: Multi-paragraph blockquote preserves prefix on each paragraph.
#[test]
fn test_md_blockquote_multi_paragraph() {
    init_test_logging();

    let source = "> First paragraph\n>\n> Second paragraph";
    let text = render_md_text(source, 80);
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    assert!(lines.len() >= 2);
    assert!(
        lines[0].starts_with("│ "),
        "first paragraph should have prefix"
    );
    assert!(
        lines[1].starts_with("│ "),
        "second paragraph should have prefix"
    );
}

/// Closing an inner quote must retain the outer quote and its wrapping gutter.
#[test]
fn test_md_nested_blockquotes_restore_outer_context() {
    let source = "> outer\n>\n> > inner words that wrap\n>\n> after\n\noutside";
    let text = render_md_text(source, 16);
    let lines: Vec<_> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(
        lines,
        [
            "│ outer",
            "│ │ inner words",
            "│ │ that wrap",
            "│ after",
            "outside",
        ]
    );
    assert!(
        text.lines()
            .all(|line| rich_rust::cells::cell_len(line) == 16)
    );
}

#[test]
fn test_md_quote_and_list_prefixes_follow_document_order() {
    let cases = [
        (
            "- > quoted words that wrap here\n  >\n  > after\n- next",
            vec![
                "  • │ quoted words",
                "    │ that wrap",
                "    │ here",
                "    │ after",
                "  • next",
            ],
        ),
        (
            "> - quoted words that wrap here\n> - next",
            vec![
                "│   • quoted words",
                "│     that wrap",
                "│     here",
                "│   • next",
            ],
        ),
    ];
    for (source, expected) in cases {
        let text = render_md_text(source, 18);
        let lines: Vec<_> = text
            .lines()
            .map(str::trim_end)
            .filter(|line| !line.is_empty())
            .collect();
        assert_eq!(lines, expected, "source: {source}");
        assert!(
            text.lines()
                .all(|line| rich_rust::cells::cell_len(line) == 18)
        );
    }
}

#[test]
fn test_md_nested_quote_preserves_wrapped_links_and_emphasis() {
    let md = Markdown::new("> > [**abcdefghijklmno**](https://example.com)\n>\n> after");
    let segments = md.render(10);
    let text: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    let label: String = segments
        .iter()
        .filter(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.link.as_deref() == Some("https://example.com"))
        })
        .map(|segment| {
            assert!(
                segment
                    .style
                    .as_ref()
                    .unwrap()
                    .attributes
                    .contains(Attributes::BOLD)
            );
            segment.text.as_ref()
        })
        .collect();
    assert_eq!(label, "abcdefghijklmno");
    assert!(
        text.lines()
            .all(|line| rich_rust::cells::cell_len(line) == 10)
    );
    assert!(text.lines().any(|line| line.trim_end() == "│ after"));
}

/// Run with both markdown-only and full features: both code paths must respect
/// container width and retain source text, including on one-cell terminals.
#[test]
fn test_md_nested_code_block_preserves_source_within_width() {
    let code = "abcdefghijklmnopqrstuv";
    let source = format!("> > ```text\n> > {code}\n> > ```");
    for width in [1, 2, 3, 5, 12, 24] {
        let text = render_md_text(&source, width);
        assert!(
            text.lines()
                .all(|line| rich_rust::cells::cell_len(line) == width),
            "width {width}: {text:?}"
        );
        let retained: String = text.chars().filter(char::is_ascii_alphabetic).collect();
        assert_eq!(retained, code, "width {width}: {text:?}");
        if width >= 5 {
            assert!(
                text.lines()
                    .filter(|line| !line.trim().is_empty())
                    .all(|line| line.starts_with("│ │ "))
            );
        }
    }
}

#[test]
fn test_md_quoted_table_and_rule_keep_gutters_and_links() {
    let source = "> > | Label | Value |\n> > | --- | --- |\n> > | [**abcdefghijklmno**](https://example.com) | 四五六 |\n> >\n> > ---\n>\n> after";
    let md = Markdown::new(source);
    let segments = md.render(26);
    let text: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert!(
        text.lines()
            .all(|line| rich_rust::cells::cell_len(line) == 26),
        "{text:?}"
    );
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        assert!(
            line.starts_with("│ │ ") || line.trim_end() == "│ after",
            "{line:?}"
        );
    }
    assert!(
        text.lines()
            .any(|line| line == format!("│ │ {}", "─".repeat(22)))
    );
    let label: String = segments
        .iter()
        .filter(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.link.as_deref() == Some("https://example.com"))
        })
        .map(|segment| {
            assert!(
                segment
                    .style
                    .as_ref()
                    .unwrap()
                    .attributes
                    .contains(Attributes::BOLD)
            );
            segment.text.as_ref()
        })
        .collect();
    assert_eq!(label, "abcdefghijklmno");
    let cjk: String = text
        .chars()
        .filter(|ch| matches!(ch, '四' | '五' | '六'))
        .collect();
    assert_eq!(cjk, "四五六");
}

/// Test: Blockquote content has quote_style (italic).
#[test]
fn test_md_blockquote_style() {
    init_test_logging();

    let md = Markdown::new("> Styled quote");
    let segments = md.render(80);
    let quote_seg = segments
        .iter()
        .find(|s| s.text.contains("Styled quote"))
        .expect("missing blockquote segment");
    let style = quote_seg
        .style
        .as_ref()
        .expect("blockquote should have style");
    assert!(
        style.attributes.contains(Attributes::ITALIC),
        "blockquote should be italic"
    );
}

/// Test: Custom blockquote style overrides default.
#[test]
fn test_md_custom_quote_style() {
    init_test_logging();

    let custom = Style::new().bold();
    let md = Markdown::new("> Quote").quote_style(custom);
    let segments = md.render(80);
    let quote_seg = segments
        .iter()
        .find(|s| s.text.contains("Quote"))
        .expect("missing segment");
    let style = quote_seg.style.as_ref().expect("should have style");
    assert!(
        style.attributes.contains(Attributes::BOLD),
        "custom quote style should apply"
    );
}

// =============================================================================
// 7. Inline Formatting
// =============================================================================

/// Test: Bold text has BOLD attribute.
#[test]
fn test_md_bold() {
    init_test_logging();

    let md = Markdown::new("This is **bold** text.");
    let segments = md.render(80);
    let bold_seg = segments
        .iter()
        .find(|s| s.text.contains("bold"))
        .expect("missing bold segment");
    let style = bold_seg.style.as_ref().expect("bold should have style");
    assert!(style.attributes.contains(Attributes::BOLD));
}

/// Test: Italic text has ITALIC attribute.
#[test]
fn test_md_italic() {
    init_test_logging();

    let md = Markdown::new("This is *italic* text.");
    let segments = md.render(80);
    let italic_seg = segments
        .iter()
        .find(|s| s.text.contains("italic"))
        .expect("missing italic segment");
    let style = italic_seg.style.as_ref().expect("italic should have style");
    assert!(style.attributes.contains(Attributes::ITALIC));
}

/// Test: Strikethrough text has STRIKE attribute.
#[test]
fn test_md_strikethrough() {
    init_test_logging();

    let md = Markdown::new("This is ~~deleted~~ text.");
    let segments = md.render(80);
    let strike_seg = segments
        .iter()
        .find(|s| s.text.contains("deleted"))
        .expect("missing strikethrough segment");
    let style = strike_seg
        .style
        .as_ref()
        .expect("strikethrough should have style");
    assert!(style.attributes.contains(Attributes::STRIKE));
}

/// Test: Nested bold+italic combines both attributes.
#[test]
fn test_md_bold_italic_combined() {
    init_test_logging();

    let md = Markdown::new("**bold *and italic***");
    let segments = md.render(80);
    let combined_seg = segments
        .iter()
        .find(|s| s.text.contains("and italic"))
        .expect("missing combined segment");
    let style = combined_seg
        .style
        .as_ref()
        .expect("combined should have style");
    assert!(
        style.attributes.contains(Attributes::BOLD),
        "should be bold"
    );
    assert!(
        style.attributes.contains(Attributes::ITALIC),
        "should be italic"
    );
}

/// Test: Custom emphasis style overrides default.
#[test]
fn test_md_custom_emphasis_style() {
    init_test_logging();

    let custom = Style::new().underline();
    let md = Markdown::new("*custom emphasis*").emphasis_style(custom);
    let segments = md.render(80);
    let em_seg = segments
        .iter()
        .find(|s| s.text.contains("custom emphasis"))
        .expect("missing segment");
    let style = em_seg.style.as_ref().expect("should have style");
    assert!(
        style.attributes.contains(Attributes::UNDERLINE),
        "custom emphasis style should apply"
    );
}

/// Test: Custom strong style overrides default.
#[test]
fn test_md_custom_strong_style() {
    init_test_logging();

    let custom = Style::new().italic();
    let md = Markdown::new("**custom strong**").strong_style(custom);
    let segments = md.render(80);
    let strong_seg = segments
        .iter()
        .find(|s| s.text.contains("custom strong"))
        .expect("missing segment");
    let style = strong_seg.style.as_ref().expect("should have style");
    assert!(
        style.attributes.contains(Attributes::ITALIC),
        "custom strong style should apply"
    );
}

// =============================================================================
// 8. Horizontal Rules
// =============================================================================

/// Test: Horizontal rule renders dash characters.
#[test]
fn test_md_horizontal_rule() {
    init_test_logging();

    let text = render_md_text("Above\n\n---\n\nBelow", 80);
    assert!(text.contains("Above"));
    assert!(text.contains("Below"));
    assert!(text.contains("─"), "horizontal rule character");
}

/// Test: Horizontal rule spans the configured width.
#[test]
fn test_md_horizontal_rule_width() {
    init_test_logging();

    let width = 40;
    let md = Markdown::new("---");
    let segments = md.render(width);
    let rule_seg = segments
        .iter()
        .find(|s| s.text.contains("─"))
        .expect("missing rule segment");
    // Rule should span across the width
    let rule_len: usize = rule_seg.text.chars().filter(|c| *c == '─').count();
    assert!(
        rule_len >= 10,
        "rule should span significant width, got {rule_len}"
    );
}

// =============================================================================
// 9. Complex Documents
// =============================================================================

/// Test: Full document with mixed elements.
#[test]
fn test_md_complex_document() {
    init_test_logging();

    let source = "\
# Project README

This is a **bold** introduction with *emphasis*.

## Features

- Feature one
- Feature two
  - Sub-feature
- Feature three

### Code Example

```rust
fn hello() {
    println!(\"world\");
}
```

> Note: This is important.

| Name | Status |
|------|--------|
| Test | Pass   |

Visit [our site](https://example.com) for more.

---

That's all!
";

    let text = render_md_text(source, 80);
    // Headers
    assert!(text.contains("Project README"), "H1");
    assert!(text.contains("Features"), "H2");
    assert!(text.contains("Code Example"), "H3");
    // Bold/italic
    assert!(text.contains("bold"), "bold text");
    assert!(text.contains("emphasis"), "italic text");
    // List items
    assert!(text.contains("Feature one"));
    assert!(text.contains("Sub-feature"));
    // Code block
    assert!(text.contains("fn hello"));
    // Blockquote
    assert!(text.contains("This is important"));
    assert!(text.contains("│"));
    // Table
    assert!(text.contains("Name"));
    assert!(text.contains("Pass"));
    // Link
    assert!(text.contains("our site"));
    // Default behavior matches Python Rich: hide the URL suffix when OSC8 hyperlinks are enabled.
    assert!(!text.contains("example.com"));
    // Horizontal rule
    assert!(text.contains("─"));
    // Closing text
    assert!(text.contains("That's all!"));
}

/// Test: Document with only inline formatting.
#[test]
fn test_md_inline_only_document() {
    init_test_logging();

    let source = "**Bold**, *italic*, ~~strike~~, and `code`.";
    let text = render_md_text(source, 80);
    assert!(text.contains("Bold"));
    assert!(text.contains("italic"));
    assert!(text.contains("strike"));
    assert!(text.contains("code"));
}

/// Test: Document with nested blockquote and list.
#[test]
fn test_md_blockquote_with_content() {
    init_test_logging();

    let source = "> Important:\n>\n> - Item A\n> - Item B";
    let text = render_md_text(source, 80);
    assert!(text.contains("Important"));
    assert!(text.contains("Item A"));
    assert!(text.contains("Item B"));
}

// =============================================================================
// 10. Console Integration
// =============================================================================

#[test]
fn document_style_composes_with_themed_elements_and_local_destinations() {
    let console = Console::builder().width(30).build();
    let base = Style::parse("overline yellow on red")
        .unwrap()
        .link("https://document");
    let md = Markdown::new(
        "plain **strong**\n\n> [label](https://page) ![icon](image.png)\n\n| Header |\n| --- |\n| value |",
    )
    .style(base.clone())
    .strong_style(Style::parse("bold green").unwrap());

    for segments in [
        md.render(30),
        Renderable::render(&md, &console, &console.options()),
    ] {
        let style = |word: &str| {
            segments
                .iter()
                .find(|s| s.text.contains(word))
                .unwrap()
                .style
                .as_ref()
                .unwrap()
        };
        for word in ["plain", "strong", "label", "icon", "Header", "value"] {
            assert_eq!(style(word).bgcolor, base.bgcolor, "{word}");
            assert!(
                style(word).attributes.contains(Attributes::OVERLINE),
                "{word}"
            );
        }
        assert_eq!(style("strong").color, Style::parse("green").unwrap().color);
        assert!(style("strong").attributes.contains(Attributes::BOLD));
        assert_eq!(style("label").link.as_deref(), Some("https://page"));
        assert_eq!(style("icon").link.as_deref(), Some("image.png"));
        assert_eq!(style("value").link, base.link);
    }
}

#[test]
fn document_style_reaches_code_structural_markers_frames_and_padding() {
    let source = "# Title\n\n> - [x] done\n>\n> ---\n\n![icon](image.png)\n\n| Header |\n| --- |\n| value |\n\n```text\ncode\n```\n\nending";
    let original = Markdown::new(source);
    let base = Style::parse("overline #123456 on #345678")
        .unwrap()
        .link_with_id("https://Document.test/Base", "document")
        .meta(vec![1, 2, 3]);
    let markdown = original.clone().style(base.clone());
    let console = Console::builder().width(30).safe_box(false).build();

    for width in [0, 5, 30] {
        let segments = markdown.render(width);
        let actual: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        let expected: String = original
            .render(width)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(
            actual, expected,
            "styling must not change document geometry"
        );
        for segment in segments.iter().filter(|segment| !segment.is_control()) {
            let style = segment
                .style
                .as_ref()
                .expect("the complete document inherits its base");
            assert!(
                style.attributes.contains(Attributes::OVERLINE),
                "{segment:?}"
            );
            assert_eq!(style.meta, base.meta, "{segment:?}");
            assert_eq!(style.link_id.as_deref(), Some("document"), "{segment:?}");
        }
    }

    let segments = Renderable::render(&markdown, &console, &console.options());
    let style_for = |word: &str| {
        segments
            .iter()
            .find(|segment| segment.text.contains(word))
            .and_then(|segment| segment.style.as_ref())
            .unwrap()
    };
    assert_eq!(style_for("icon").link.as_deref(), Some("image.png"));
    assert_eq!(
        style_for("value").link.as_deref(),
        Some("https://Document.test/Base")
    );
    assert_eq!(style_for("☑").color, Some(Color::parse("green").unwrap()));
    assert!(segments.iter().any(|segment| {
        segment.text.contains(' ')
            && segment.text.chars().all(char::is_whitespace)
            && segment
                .style
                .as_ref()
                .is_some_and(|style| style.bgcolor == base.bgcolor && style.meta == base.meta)
    }));
    assert!(
        segments
            .iter()
            .filter(|segment| !segment.is_control())
            .all(|segment| {
                segment.style.as_ref().is_some_and(|style| {
                    style.attributes.contains(Attributes::OVERLINE) && style.meta == base.meta
                })
            })
    );
}

#[test]
fn document_style_keeps_local_overrides_in_composition_clipping_and_exports() {
    let base = Style::parse("overline underline on #123456")
        .unwrap()
        .link_with_id("https://Document.test/Base", "document")
        .meta(vec![1, 2, 3]);
    let child = Style::parse("not overline bold green")
        .unwrap()
        .link_id("child")
        .meta(vec![9]);
    let original =
        Markdown::new("[child](https://Child.test/Case)\n\n---\n\nbody").link_style(child);
    let markdown = original.clone().style(base.clone());
    let console = Console::builder()
        .width(24)
        .safe_box(false)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .record(true)
        .file(Box::new(std::io::sink()))
        .build();

    for (width, height) in [(5, 1), (12, 3), (24, 10), (12, 2)] {
        let options = console.options().update_dimensions(width, height);
        assert_eq!(
            console.measure(&markdown, Some(options.clone())),
            console.measure(&original, Some(options.clone()))
        );
        let segments = Renderable::render(&markdown, &console, &options);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(plain.lines().count() <= height);
        assert!(
            plain
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) <= width)
        );
        let link = segments
            .iter()
            .find(|segment| segment.text.contains("child"))
            .and_then(|segment| segment.style.as_ref())
            .unwrap();
        assert!(!link.attributes.contains(Attributes::OVERLINE));
        assert!(
            link.attributes
                .contains(Attributes::BOLD | Attributes::UNDERLINE)
        );
        assert_eq!(link.color, Some(Color::parse("green").unwrap()));
        assert_eq!(link.link.as_deref(), Some("https://Child.test/Case"));
        assert_eq!(link.link_id.as_deref(), Some("child"));
        assert_eq!(link.meta.as_deref(), Some([9].as_slice()));
    }

    let panel = Panel::default()
        .padding(0)
        .width(20)
        .border_style(Style::parse("magenta").unwrap())
        .with_measurable(&markdown);
    let panel_segments = Renderable::render(&panel, &console, &console.options());
    let border = panel_segments[0].style.as_ref().unwrap();
    assert!(!border.attributes.contains(Attributes::OVERLINE));
    assert!(border.link.is_none());
    assert!(panel_segments.iter().any(|segment| {
        segment.text.contains("body")
            && segment.style.as_ref().is_some_and(|style| {
                style.attributes.contains(Attributes::OVERLINE)
                    && style.link.as_deref() == Some("https://Document.test/Base")
            })
    }));

    let mut table = Table::grid().padding(0, 0);
    table.add_row_cells([TableEntry::measurable(&markdown)]);
    let cells = Renderable::render(&table, &console, &console.options());
    assert!(cells.iter().any(|segment| {
        segment.text.contains("body")
            && segment
                .style
                .as_ref()
                .is_some_and(|style| style.meta == base.meta)
    }));

    console.print_renderable(&markdown);
    let html = console.export_html(false);
    let svg = console.export_svg(false);
    assert!(html.contains("https://Document.test/Base"));
    assert!(html.contains("https://Child.test/Case"));
    assert!(html.contains("#123456"));
    assert!(svg.contains("#123456"));
}

#[cfg(feature = "syntax")]
#[test]
fn document_style_inherits_beneath_fenced_tokens_and_explicit_code_overrides() {
    let base = Style::parse("overline yellow")
        .unwrap()
        .link_with_id("https://Document.test/Base", "document")
        .meta(vec![1, 2, 3]);
    let markdown = Markdown::new("before\n\n```rust\nlet count = 3;\n```\n\nafter")
        .code_theme("python-rich-default")
        .style(base.clone());
    let console = Console::builder().width(32).build();

    for segments in [
        markdown.render(32),
        Renderable::render(&markdown, &console, &console.options()),
    ] {
        for token in ["let", "3"] {
            let style = segments
                .iter()
                .find(|segment| segment.text == token)
                .and_then(|segment| segment.style.as_ref())
                .unwrap();
            assert!(style.attributes.contains(Attributes::OVERLINE));
            assert_eq!(style.link.as_deref(), Some("https://Document.test/Base"));
            assert_eq!(style.link_id.as_deref(), Some("document"));
            assert_eq!(style.meta, base.meta);
            assert_eq!(
                style.color,
                Some(if token == "let" {
                    Color::from_rgb(102, 217, 239)
                } else {
                    Color::from_rgb(174, 129, 255)
                })
            );
        }
    }

    let override_style = Style::parse("not overline italic on #abcdef")
        .unwrap()
        .link_with_id("https://Code.test/Block", "code")
        .meta(vec![9]);
    let overridden = markdown.code_block_style(override_style);
    let segments = Renderable::render(&overridden, &console, &console.options());
    let code = segments
        .iter()
        .find(|segment| segment.text == "let")
        .and_then(|segment| segment.style.as_ref())
        .unwrap();
    assert!(!code.attributes.contains(Attributes::OVERLINE));
    assert!(code.attributes.contains(Attributes::ITALIC));
    assert_eq!(code.color, Some(Color::from_rgb(102, 217, 239)));
    assert_eq!(code.bgcolor, Some(Color::parse("#abcdef").unwrap()));
    assert_eq!(code.link.as_deref(), Some("https://Code.test/Block"));
    assert_eq!(code.link_id.as_deref(), Some("code"));
    assert_eq!(code.meta.as_deref(), Some([9].as_slice()));
    let after = segments
        .iter()
        .find(|segment| segment.text.contains("after"))
        .and_then(|segment| segment.style.as_ref())
        .unwrap();
    assert!(after.attributes.contains(Attributes::OVERLINE));
    assert_eq!(after.link.as_deref(), Some("https://Document.test/Base"));
    assert_eq!(after.meta, base.meta);
}

#[test]
fn console_theme_composes_paragraph_inline_and_link_styles() {
    use rich_rust::theme::Theme;

    let theme = Theme::from_style_definitions(
        [
            ("markdown.paragraph", "on red"),
            ("markdown.strong", "italic"),
            ("markdown.link_url", "green"),
            ("markdown.code", "underline cyan"),
        ],
        true,
    )
    .unwrap();
    let console = Console::builder().width(19).theme(theme).build();
    let md = Markdown::new("before **[wrap these words](https://example.org) and `code`** after");
    let segments = Renderable::render(&md, &console, &console.options());
    for word in ["wrap", "these", "words", "code", "after"] {
        let style = segments
            .iter()
            .find(|s| s.text.contains(word))
            .unwrap()
            .style
            .as_ref()
            .unwrap();
        assert_eq!(
            style.bgcolor,
            console.get_style("markdown.paragraph").bgcolor
        );
        assert_eq!(
            style.attributes.contains(Attributes::ITALIC),
            word != "after"
        );
        match word {
            "code" => {
                assert!(style.attributes.contains(Attributes::UNDERLINE));
                assert_eq!(style.color, console.get_style("markdown.code").color);
                assert!(style.link.is_none());
            }
            "after" => assert!(style.link.is_none()),
            _ => {
                assert_eq!(style.link.as_deref(), Some("https://example.org"));
                assert_eq!(style.color, console.get_style("markdown.link_url").color);
            }
        }
    }
}

#[test]
fn same_markdown_observes_scoped_themes_and_explicit_style_overrides() {
    use rich_rust::theme::Theme;

    let console = Console::builder().width(30).build();
    let explicit = Style::new().reverse();
    let md = Markdown::new("##### fifth\n\n###### sixth\n\n*em* **strong**")
        .emphasis_style(explicit.clone());
    let styles = || {
        let segments = Renderable::render(&md, &console, &console.options());
        ["fifth", "sixth", "em", "strong"].map(|word| {
            segments
                .iter()
                .find(|s| s.text.contains(word))
                .unwrap()
                .style
                .clone()
                .unwrap()
        })
    };
    let initial = styles();
    assert_eq!(initial[0], console.get_style("markdown.h5"));
    assert_eq!(initial[1], console.get_style("markdown.h6"));
    {
        let theme = Theme::from_style_definitions(
            [
                ("markdown.h5", "red"),
                ("markdown.h6", "yellow"),
                ("markdown.em", "green"),
                ("markdown.strong", "cyan"),
            ],
            false,
        )
        .unwrap();
        let _guard = console.use_theme(theme, true);
        assert_eq!(
            styles(),
            [
                console.get_style("red"),
                console.get_style("yellow"),
                explicit,
                console.get_style("cyan")
            ]
        );
    }
    assert_eq!(styles(), initial);
}

#[test]
fn console_theme_styles_nested_markers_quotes_rules_frames_and_table_headers() {
    use rich_rust::theme::Theme;

    let theme = Theme::from_style_definitions(
        [
            ("markdown.h1.border", "red"),
            ("markdown.item.bullet", "blue"),
            ("markdown.item.number", "green"),
            ("markdown.block_quote", "cyan"),
            ("markdown.hr", "yellow"),
            ("table.header", "magenta"),
        ],
        true,
    )
    .unwrap();
    let console = Console::builder().width(30).theme(theme).build();
    let md =
        Markdown::new("# header\n\n> - outer\n>   1. nested\n\n---\n\n| key |\n| --- |\n| val |");
    let segments = Renderable::render(&md, &console, &console.options());
    for (needle, name) in [
        ("━", "markdown.h1.border"),
        ("•", "markdown.item.bullet"),
        ("1.", "markdown.item.number"),
        ("│ ", "markdown.block_quote"),
        ("nested", "markdown.block_quote"),
        ("───", "markdown.hr"),
        ("key", "table.header"),
    ] {
        let segment = segments.iter().find(|s| s.text.contains(needle)).unwrap();
        assert_eq!(
            segment.style.as_ref().and_then(|s| s.color.clone()),
            console.get_style(name).color,
            "{needle}"
        );
    }
}

/// Test: Markdown renders via Console print_renderable.
#[test]
fn test_md_console_print() {
    init_test_logging();

    let md = Markdown::new("# Hello World\n\nParagraph text.");
    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(false)
        .build();

    console.begin_capture();
    console.print_renderable(&md);
    let segments = console.end_capture();
    let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(output.contains("Hello World"));
    assert!(output.contains("Paragraph text"));
}

/// Test: Markdown exports to HTML with styled elements.
#[test]
fn test_md_export_html() {
    init_test_logging();

    let html = render_md_to_html("**Bold** and *italic*", 80);
    assert!(html.contains("Bold"), "HTML should contain bold text");
    assert!(html.contains("italic"), "HTML should contain italic text");
    assert!(html.contains("<"), "should be HTML");
}

/// Test: Markdown exports to SVG.
#[test]
fn test_md_export_svg() {
    init_test_logging();

    let md = Markdown::new("# Title\n\nBody text.");
    let console = Console::builder()
        .width(80)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .markup(false)
        .build();

    console.begin_capture();
    console.print_renderable(&md);
    let svg = console.export_svg(true);
    assert!(svg.contains("<svg"), "should be SVG format");

    // `export_svg` may split words across multiple `<text>` / `<tspan>` nodes, so do a
    // lightweight tag strip to assert on visible text rather than raw SVG markup.
    fn strip_tags(input: &str) -> String {
        let mut out = String::new();
        let mut in_tag = false;
        for ch in input.chars() {
            match ch {
                '<' => in_tag = true,
                '>' => {
                    in_tag = false;
                    out.push(' ');
                }
                _ => {
                    if !in_tag {
                        out.push(ch);
                    }
                }
            }
        }
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    let visible = strip_tags(&svg);
    assert!(visible.contains("Title"), "SVG should contain title text");
    assert!(visible.contains("Body"), "SVG should contain body text");
}

/// Test: Console export_renderable_text produces plain text.
#[test]
fn test_md_export_plain_text() {
    init_test_logging();

    let plain = console_export_text("# Heading\n\n**Bold** text.", 80);
    assert!(plain.contains("Heading"));
    assert!(plain.contains("Bold"));
    assert!(plain.contains("text"));
}

/// Paragraph justification uses the same cell-aware spacing as styled Text.
#[test]
fn test_md_paragraph_justification() {
    for (source, width, justify, expected) in [
        (
            "one two three four five",
            12,
            JustifyMethod::Full,
            "one      two\nthree   four\nfive        \n",
        ),
        (
            "界 a e\u{301} z next",
            8,
            JustifyMethod::Full,
            "界 a e\u{301} z\nnext    \n",
        ),
        ("one two", 12, JustifyMethod::Center, "  one two   \n"),
        ("one two", 12, JustifyMethod::Right, "     one two\n"),
    ] {
        let md = Markdown::new(source).justify(justify);
        let actual: String = md
            .render(width)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(actual, expected, "{source:?}, {justify:?}");
        assert!(
            actual
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) == width)
        );
    }
}

#[test]
fn test_md_full_justification_resets_at_hard_breaks_and_paragraphs() {
    let md = Markdown::new("one two three  \nshort line\n\none two three four five")
        .justify(JustifyMethod::Full);
    let output: String = md
        .render(12)
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    let lines: Vec<_> = output
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(
        lines,
        [
            "one      two",
            "three",
            "short line",
            "one      two",
            "three   four",
            "five",
        ]
    );
}

#[test]
fn test_md_full_justification_preserves_nested_hanging_indents() {
    let md = Markdown::new("> - one two three four five").justify(JustifyMethod::Full);
    let output: String = md
        .render(18)
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    let lines: Vec<_> = output.lines().map(str::trim_end).collect();
    assert_eq!(
        lines,
        ["│   • one      two", "│     three   four", "│     five"]
    );
    assert!(
        output
            .lines()
            .all(|line| rich_rust::cells::cell_len(line) == 18)
    );
}

#[test]
fn test_md_full_justification_preserves_styles_and_hyperlinks() {
    let md = Markdown::new("> - [**red blue green yellow**](https://example.com)")
        .justify(JustifyMethod::Full);
    let segments = md.render(21);
    let output: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(
        output.lines().map(str::trim_end).collect::<Vec<_>>(),
        ["│   • red blue  green", "│     yellow"]
    );
    let linked: String = segments
        .iter()
        .filter(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.link.as_deref() == Some("https://example.com"))
        })
        .map(|segment| {
            assert!(
                segment
                    .style
                    .as_ref()
                    .unwrap()
                    .attributes
                    .contains(Attributes::BOLD)
            );
            segment.text.as_ref()
        })
        .collect();
    assert_eq!(
        linked
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect::<String>(),
        "redbluegreenyellow"
    );
    assert!(segments.iter().any(|segment| {
        segment.text == "  "
            && segment
                .style
                .as_ref()
                .is_some_and(|style| style.link.as_deref() == Some("https://example.com"))
    }));
    assert!(
        segments
            .iter()
            .filter(|segment| segment.text.contains(['│', '•']))
            .all(|segment| segment
                .style
                .as_ref()
                .is_none_or(|style| style.link.is_none()))
    );
}

#[test]
fn test_md_paragraph_justification_keeps_block_layouts() {
    for source in [
        "# one two three four five",
        "```\none two three\n  four five\n```",
        "| left | right |\n| :--- | ---: |\n| one two | three four |",
    ] {
        let default_md = Markdown::new(source);
        let expected = default_md.render(24);
        for justify in [JustifyMethod::Full, JustifyMethod::Right] {
            let md = Markdown::new(source).justify(justify);
            assert_eq!(md.render(24), expected, "{source:?}, {justify:?}");
        }
    }
}

#[test]
fn test_md_justification_handles_natural_and_tiny_widths() {
    let source = "> - **abcdef**";
    let default_md = Markdown::new(source);
    let md = Markdown::new(source).justify(JustifyMethod::Full);
    assert_eq!(md.render(0), default_md.render(0));

    for width in [1, 2, 4, 6, 8] {
        let segments = md.render(width);
        let output: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(
            output
                .lines()
                .all(|line| rich_rust::cells::cell_len(line) == width),
            "width {width}: {output:?}"
        );
        let letters: String = output.chars().filter(|ch| ch.is_alphabetic()).collect();
        assert_eq!(letters, "abcdef", "width {width}: {output:?}");
        for segment in segments
            .iter()
            .filter(|segment| segment.text.chars().any(char::is_alphabetic))
        {
            assert!(
                segment
                    .style
                    .as_ref()
                    .unwrap()
                    .attributes
                    .contains(Attributes::BOLD)
            );
        }
    }
}

// =============================================================================
// 11. Builder Methods
// =============================================================================

/// Test: source() accessor returns original markdown.
#[test]
fn test_md_source_accessor() {
    init_test_logging();

    let md = Markdown::new("# Hello\n\nWorld");
    assert_eq!(md.source(), "# Hello\n\nWorld");
}

/// Test: Full builder chain compiles and renders.
#[test]
fn test_md_full_builder_chain() {
    init_test_logging();

    let md = Markdown::new("# Title\n\n*Emphasis* and **strong** with `code`.")
        .h1_style(Style::new().bold())
        .h2_style(Style::new().bold())
        .h3_style(Style::new().bold())
        .h4_style(Style::new().bold())
        .emphasis_style(Style::new().italic())
        .strong_style(Style::new().bold())
        .code_style(Style::new().italic())
        .code_block_style(Style::new().italic())
        .link_style(Style::new().underline())
        .quote_style(Style::new().italic())
        .table_header_style(Style::new().bold())
        .table_border_style(Style::new().italic())
        .bullet_char('*')
        .list_indent(4)
        .hyperlinks(false);

    let segments = md.render(80);
    assert!(!segments.is_empty(), "should produce output");
    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("Title"));
}

/// Test: Default trait produces empty-source Markdown.
#[test]
fn test_md_default() {
    init_test_logging();

    let md = Markdown::default();
    assert_eq!(md.source(), "");
    let segments = md.render(80);
    // Empty source should produce minimal or no content segments
    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(
        text.trim().is_empty(),
        "empty source should produce empty output"
    );
}

/// Test: Clone produces an independent copy.
#[test]
fn test_md_clone() {
    init_test_logging();

    let md1 = Markdown::new("# Original");
    let md2 = md1.clone();
    assert_eq!(md1.source(), md2.source());

    let segs1 = md1.render(80);
    let segs2 = md2.render(80);
    let text1: String = segs1.iter().map(|s| s.text.as_ref()).collect();
    let text2: String = segs2.iter().map(|s| s.text.as_ref()).collect();
    assert_eq!(text1, text2);
}

/// Test: Debug trait is implemented.
#[test]
fn test_md_debug() {
    init_test_logging();

    let md = Markdown::new("# Test");
    let debug = format!("{:?}", md);
    assert!(debug.contains("Markdown"), "Debug should contain type name");
}

// =============================================================================
// 12. Edge Cases
// =============================================================================

/// Test: Empty markdown source renders without error.
#[test]
fn test_md_empty_source() {
    init_test_logging();

    let text = render_md_text("", 80);
    assert!(text.trim().is_empty() || text.chars().all(|c| c.is_whitespace()));
}

/// Test: Markdown with only whitespace.
#[test]
fn test_md_whitespace_only() {
    init_test_logging();

    let text = render_md_text("   \n\n   \n", 80);
    // Should not panic; content may be empty or just spaces
    let _ = text;
}

/// Test: Very narrow width still renders.
#[test]
fn test_md_narrow_width() {
    init_test_logging();

    let text = render_md_text("# Title\n\nSome paragraph text.", 10);
    assert!(text.contains("Title"));
    assert!(text.contains("Some"));
}

/// Test: Very wide width renders correctly.
#[test]
fn test_md_wide_width() {
    init_test_logging();

    let text = render_md_text("# Title\n\nBody.", 200);
    assert!(text.contains("Title"));
    assert!(text.contains("Body"));
}

/// Test: Zero width renders without panic.
#[test]
fn test_md_zero_width() {
    init_test_logging();

    let md = Markdown::new("# Hello");
    let segments = md.render(0);
    let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
    assert!(text.contains("Hello"));
}

/// Test: Unicode content in paragraphs.
#[test]
fn test_md_unicode_content() {
    init_test_logging();

    let source = "# 日本語タイトル\n\nこんにちは世界。Привет мир。";
    let text = render_md_text(source, 80);
    assert!(text.contains("日本語タイトル"));
    assert!(text.contains("こんにちは世界"));
    assert!(text.contains("Привет мир"));
}

/// Test: Markdown with special characters in text.
#[test]
fn test_md_special_chars() {
    init_test_logging();

    let source = "Ampersand & angle <brackets> and \"quotes\".";
    let text = render_md_text(source, 80);
    assert!(text.contains("Ampersand"));
    assert!(text.contains("&"));
}

/// Test: Long code block renders all lines.
#[test]
fn test_md_long_code_block() {
    init_test_logging();

    let lines: Vec<String> = (1..=50).map(|i| format!("line {i}")).collect();
    let code = lines.join("\n");
    let source = format!("```\n{code}\n```");
    let text = render_md_text(&source, 80);
    assert!(text.contains("line 1"));
    assert!(text.contains("line 50"));
}

/// Test: Deeply nested lists render without panic.
#[test]
fn test_md_deeply_nested_list() {
    init_test_logging();

    let source = "- Level 1\n  - Level 2\n    - Level 3\n      - Level 4";
    let text = render_md_text(source, 80);
    assert!(text.contains("Level 1"));
    assert!(text.contains("Level 4"));
}

/// Test: Multiple consecutive headings.
#[test]
fn test_md_consecutive_headings() {
    init_test_logging();

    let source = "# First\n# Second\n# Third";
    let text = render_md_text(source, 80);
    assert!(text.contains("First"));
    assert!(text.contains("Second"));
    assert!(text.contains("Third"));
}

/// Test: Soft break becomes space.
#[test]
fn test_md_soft_break() {
    init_test_logging();

    // In CommonMark, a single newline within a paragraph is a soft break (rendered as space)
    let source = "Line one\nLine two";
    let text = render_md_text(source, 80);
    assert!(text.contains("Line one"));
    assert!(text.contains("Line two"));
}

/// Test: Hard break (two trailing spaces) creates newline.
#[test]
fn test_md_hard_break() {
    init_test_logging();

    // Two trailing spaces + newline = hard break in CommonMark
    let source = "Line one  \nLine two";
    let text = render_md_text(source, 80);
    assert!(text.contains("Line one"));
    assert!(text.contains("Line two"));
}

/// Regression test: fenced code blocks with unknown languages (e.g. `toml`) or
/// explicit `text`/`plaintext` info strings must render their content rather than
/// disappearing when the `syntax` feature is enabled.
#[test]
fn test_md_fenced_code_block_unknown_language_fallback() {
    init_test_logging();

    let source = "\
```toml
[deployment]
version = \"2.4.1\"
strategy = \"rolling\"
```

```text
plain fallback line
```
";
    let text = render_md_text(source, 80);
    assert!(
        text.contains("[deployment]")
            && text.contains("version = \"2.4.1\"")
            && text.contains("strategy = \"rolling\""),
        "unknown-language fenced block (toml) must not be dropped: {text:?}"
    );
    assert!(
        text.contains("plain fallback line"),
        "text-language fenced block must render: {text:?}"
    );
}

#[test]
fn test_md_footnote_aliases_share_numbers_across_unicode_case_folding() {
    // pulldown-cmark resolves footnotes with UniCase, retaining the original
    // label spelling in events. These include folds beyond ASCII/lowercase.
    for (first, second, definition) in [
        ("NOTE", "note", "Note"),
        ("STRASSE", "Straße", "straße"),
        ("ΟΣ", "ος", "οσ"),
        ("FFI", "ﬃ", "ffi"),
    ] {
        let source =
            format!("See[^{first}] then[^{second}].\n\n[^{definition}]: important **note**.");
        let markdown = Markdown::new(source.clone());
        for width in [0, 12, 40] {
            let segments = markdown.render(width);
            let text: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            let compact: String = text
                .chars()
                .filter(|character| !character.is_whitespace())
                .collect();
            assert_eq!(compact, "See[1]then[1].[1]importantnote.", "{source}");
            assert_eq!(markdown.source(), source);
            let note = segments
                .iter()
                .find(|segment| segment.text.contains("note"))
                .unwrap();
            assert!(
                note.style
                    .as_ref()
                    .unwrap()
                    .attributes
                    .contains(Attributes::BOLD)
            );
        }
    }
}

#[test]
fn test_md_footnote_identity_preserves_distinct_labels_and_all_definition_bodies() {
    // Unicode folding does not merge a dotted and dotless i. Repeated aliases
    // share a number, while distinct unreferenced notes still receive one each.
    let source = "Read[^I] and[^ı].\n\n[^i]: Latin.\n\n[^ı]: Dotless.\n\n[^ORPHAN]: first body.\n\n[^orphan]: second body.\n\n[^last]: last body.";
    let text = render_md_text(source, 40);
    let lines: Vec<_> = text
        .lines()
        .map(str::trim_end)
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(
        lines,
        [
            "Read[1] and[2].",
            "[1] Latin.",
            "[2] Dotless.",
            "[3] first body.",
            "[3] second body.",
            "[4] last body.",
        ]
    );

    let before = render_md_text("[^note]: important note.\n\nSee[^NOTE].", 0);
    let compact: String = before
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    assert_eq!(compact, "[1]importantnote.See[1].");
}

#[test]
fn test_md_prose_tabs_expand_before_measuring_and_wrapping() {
    // Independently obtained from Python Rich 13.9.4 Text, the Paragraph
    // renderer's underlying renderable; Markdown adds trailing width padding.
    for (source, wide, narrow) in [
        ("a\tb", "a       b   \n", "a    \nb    \n"),
        ("界\tZ", "界      Z   \n", "界   \nZ    \n"),
    ] {
        assert_eq!(render_md_text(source, 12), wide);
        assert_eq!(render_md_text(source, 5), narrow);
        assert_eq!(render_md_text(source, 0), wide.trim_end());
    }
    assert_eq!(render_md_text("e\u{301}\tZ", 12), "e\u{301}       Z   \n");
    assert_eq!(
        render_md_text("a\tb  \nc\td", 12),
        "a       b   \nc       d   \n"
    );
}

#[test]
fn test_md_console_tab_stops_cross_inline_styles_and_links() {
    let console = Console::builder().width(18).tab_size(4).build();
    let markdown = Markdown::new("**a**\t[**b\tc**](https://example.com)");
    let segments = Renderable::render(&markdown, &console, &console.options().update_width(12));
    let text: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(text, "a   b   c   \n");
    let linked: String = segments
        .iter()
        .filter(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.link.as_deref() == Some("https://example.com"))
        })
        .map(|segment| {
            assert!(
                segment
                    .style
                    .as_ref()
                    .unwrap()
                    .attributes
                    .contains(Attributes::BOLD)
            );
            segment.text.as_ref()
        })
        .collect();
    assert_eq!(linked, "b   c");
    assert!(
        segments
            .iter()
            .find(|segment| segment.text == "a")
            .unwrap()
            .style
            .as_ref()
            .unwrap()
            .attributes
            .contains(Attributes::BOLD)
    );

    for width in [3, 6, 18] {
        let segments =
            Renderable::render(&markdown, &console, &console.options().update_width(width));
        let text: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert!(!text.contains('\t'));
        assert!(
            text.lines()
                .all(|line| rich_rust::cells::cell_len(line) == width),
            "width {width}: {text:?}"
        );
        assert_eq!(
            text.chars()
                .filter(char::is_ascii_alphabetic)
                .collect::<String>(),
            "abc"
        );
        for letter in ['b', 'c'] {
            let style = segments
                .iter()
                .find(|segment| segment.text.contains(letter))
                .unwrap()
                .style
                .as_ref()
                .unwrap();
            assert_eq!(style.link.as_deref(), Some("https://example.com"));
            assert!(style.attributes.contains(Attributes::BOLD));
        }
    }
}

#[test]
fn test_md_tabs_respect_nested_gutters_headings_and_table_measurement() {
    let console = Console::builder().width(20).tab_size(4).build();
    for (source, expected) in [
        ("> a\tb", "│ a   b"),
        ("- a\tb", "  • a   b"),
        ("> - a\tb", "│   • a   b"),
    ] {
        let markdown = Markdown::new(source);
        let segments = Renderable::render(&markdown, &console, &console.options());
        let text: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(text.trim_end(), expected);
        assert!(
            text.lines()
                .all(|line| rich_rust::cells::cell_len(line) == 20)
        );
    }

    let heading = Markdown::new("# a\tb");
    let natural: String = heading
        .render(0)
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert!(natural.contains("┃ a       b ┃"), "{natural:?}");
    let heading_text: String = Renderable::render(&heading, &console, &console.options())
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert!(heading_text.contains("a   b"));
    assert!(
        heading_text
            .lines()
            .all(|line| rich_rust::cells::cell_len(line) == 20)
    );

    let table = Markdown::new("| H |\n| --- |\n| [**a\tb**](https://example.com) |");
    let segments = Renderable::render(&table, &console, &console.options());
    let text: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert!(text.contains("│ a   b │"), "{text:?}");
    assert!(
        text.lines()
            .all(|line| rich_rust::cells::cell_len(line) == 20)
    );
    let linked: String = segments
        .iter()
        .filter(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.link.as_deref() == Some("https://example.com"))
        })
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(linked, "a   b");
}

#[test]
fn test_md_inline_code_tabs_expand_with_their_styles() {
    let console = Console::builder().width(12).tab_size(4).build();
    let markdown = Markdown::new("`a\tb`").code_style(Style::new().underline().bold());
    let segments = Renderable::render(&markdown, &console, &console.options());
    let text: String = segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect();
    assert_eq!(text, " a  b       \n");
    let code: String = segments
        .iter()
        .filter(|segment| {
            segment
                .style
                .as_ref()
                .is_some_and(|style| style.attributes.contains(Attributes::UNDERLINE))
        })
        .map(|segment| {
            assert!(
                segment
                    .style
                    .as_ref()
                    .unwrap()
                    .attributes
                    .contains(Attributes::BOLD)
            );
            segment.text.as_ref()
        })
        .collect();
    assert_eq!(code, " a  b ");
}

#[test]
fn test_md_zero_console_tab_size_uses_rich_default_stops() {
    // Python Rich 13.9.4 Text.__rich_console__ passes tab_size or 8 to wrap.
    let zero = Console::builder().width(20).tab_size(0).build();
    let eight = Console::builder().width(20).tab_size(8).build();
    for source in [
        "a\tb",
        "> - **a**\t[b](https://example.com)",
        "# a\tb",
        "| H |\n| --- |\n| a\tb |",
        "`a\tb`",
    ] {
        let markdown = Markdown::new(source);
        let actual = Renderable::render(&markdown, &zero, &zero.options());
        let expected = Renderable::render(&markdown, &eight, &eight.options());
        assert_eq!(actual, expected, "{source}");
        let text: String = actual.iter().map(|segment| segment.text.as_ref()).collect();
        assert!(!text.contains('\t'), "{source}: {text:?}");
        assert!(
            text.lines()
                .all(|line| rich_rust::cells::cell_len(line) == 20)
        );
    }
}

#[test]
fn bounded_markdown_prose_retains_the_complete_styled_prefix() {
    fn rows(segments: Vec<Segment<'_>>) -> Vec<Vec<Segment<'_>>> {
        let mut rows = rich_rust::segment::split_lines(segments.into_iter());
        if rows.last().is_some_and(Vec::is_empty) {
            rows.pop();
        }
        rows
    }

    let sources = [
        "alpha **beta gamma** [delta e\u{301} 界 zeta](https://example.com)\ttail",
        "first **styled words**  \n[second line words](page)  \nthird\tline words",
        "**a&#10;&#10;b** [linked&#10;words](page)&#10;&#10;",
        "> - alpha **beta gamma** [delta zeta](page)\n>   continued words  \n>   next line\n>\n>   another paragraph\n\nOutside",
        "9. alpha beta gamma delta\n\n   more [linked words](page)\n\n10. final words",
        "Text[^note] with more words.\n\n[^note]: alpha **beta gamma** [delta](page)\ttail",
        "## alpha **beta gamma** [delta](page)\ttail\n\nAfter",
        "> # alpha **beta** [gamma delta](page)\tepsilon\n>\n> ## next heading with many words\n>\n> ### final heading text",
        "# Heading\n\n| left | right |\n| --- | ---: |\n| [a](page)\tb | `c d` |\n\n![icon](image.png) alpha beta gamma delta",
    ];
    for tab_size in [0, 4] {
        let console = Console::builder()
            .width(40)
            .height(2)
            .tab_size(tab_size)
            .theme(
                Theme::from_style_definitions(
                    [
                        ("markdown.paragraph", "cyan"),
                        ("markdown.strong", "bold yellow"),
                        ("markdown.link_url", "underline green"),
                        ("markdown.block_quote", "italic blue"),
                    ],
                    true,
                )
                .unwrap(),
            )
            .build();
        for source in sources {
            for justify in [
                JustifyMethod::Default,
                JustifyMethod::Center,
                JustifyMethod::Right,
                JustifyMethod::Full,
            ] {
                for hyperlinks in [true, false] {
                    let markdown = Markdown::new(source)
                        .justify(justify)
                        .hyperlinks(hyperlinks);
                    for width in [2, 9, 20] {
                        let options = console.options().update_width(width);
                        let complete = rows(Renderable::render(&markdown, &console, &options));
                        for height in [
                            0,
                            1,
                            2,
                            3,
                            complete.len() / 2,
                            complete.len(),
                            complete.len() + 1,
                        ] {
                            let visible = rows(Renderable::render(
                                &markdown,
                                &console,
                                &options.update_dimensions(width, height),
                            ));
                            assert_eq!(
                                visible,
                                complete[..height.min(complete.len())],
                                "source={source:?}, width={width}, height={height}, tab={tab_size}, justify={justify:?}, hyperlinks={hyperlinks}"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn bounded_markdown_prose_skips_hidden_tab_expansion() {
    let console = Console::builder().width(18).tab_size(usize::MAX).build();
    let reference = Console::builder().width(18).tab_size(64).build();
    let long_paragraph = format!("{}\thidden", "visible words ".repeat(50_000));
    for source in [
        "[alpha\tomega](page)",
        "> - [alpha\tomega](page)",
        "first  \n**hidden\ttail**",
        long_paragraph.as_str(),
    ] {
        let markdown = Markdown::new(source);
        for justify in [
            JustifyMethod::Default,
            JustifyMethod::Center,
            JustifyMethod::Right,
            JustifyMethod::Full,
        ] {
            let markdown = markdown.clone().justify(justify);
            let actual = Renderable::render(
                &markdown,
                &console,
                &console.options().update_dimensions(18, 1),
            );
            let expected = Renderable::render(
                &markdown,
                &reference,
                &reference.options().update_dimensions(18, 1),
            );
            assert_eq!(actual, expected, "justify={justify:?}");
            let plain: String = actual.iter().map(|segment| segment.text.as_ref()).collect();
            assert_eq!(plain.lines().count(), 1);
            assert_eq!(rich_rust::cells::cell_len(&plain), 18);
            assert!(!plain.contains("hidden"));
        }
    }
}

#[test]
fn bounded_markdown_headings_keep_frame_prefixes_without_hidden_tabs() {
    let console = Console::builder().width(18).tab_size(usize::MAX).build();
    let reference = Console::builder().width(18).tab_size(64).build();
    for marker in ["#", "##", "###", "####", "#####", "######"] {
        for prefix in ["", "> ", "> - "] {
            let source = format!("{prefix}{marker} [alpha\tomega](page)");
            let markdown = Markdown::new(source.clone());
            for height in [1, 2, 3, 5] {
                let actual = Renderable::render(
                    &markdown,
                    &console,
                    &console.options().update_dimensions(18, height),
                );
                let expected = Renderable::render(
                    &markdown,
                    &reference,
                    &reference.options().update_dimensions(18, height),
                );
                assert_eq!(actual, expected, "source={source:?}, height={height}");
                let plain: String = actual.iter().map(|segment| segment.text.as_ref()).collect();
                assert!(plain.lines().count() <= height);
                assert!(!plain.contains('\t'));
            }
        }
    }
}

#[test]
fn scrolling_markdown_prose_skips_discarded_tab_runs() {
    let console = Console::builder().width(18).tab_size(usize::MAX).build();
    let reference = Console::builder().width(18).tab_size(64).build();
    for source in [
        "[alpha\tomega](page)",
        "> - [界e\u{301}](page)\t**omega**\tlast",
        "first\tsecond  \n\n**third**\t[fourth](page)",
        "Text[^n]\tend.\n\n[^n]: [alpha\tomega](page)",
    ] {
        for justify in [
            JustifyMethod::Default,
            JustifyMethod::Center,
            JustifyMethod::Right,
            JustifyMethod::Full,
        ] {
            let markdown = Markdown::new(source).justify(justify);
            for width in [3, 8, 18] {
                let actual =
                    Renderable::render(&markdown, &console, &console.options().update_width(width));
                let expected = Renderable::render(
                    &markdown,
                    &reference,
                    &reference.options().update_width(width),
                );
                assert_eq!(actual, expected, "{source:?} {justify:?} width={width}");
                let plain: String = actual.iter().map(|segment| segment.text.as_ref()).collect();
                assert!(!plain.contains('\t'));
                assert!(plain.len() < 1024, "{plain:?}");
                assert!(
                    plain
                        .lines()
                        .all(|line| rich_rust::cells::cell_len(line) <= width)
                );
            }
            assert_eq!(markdown.source(), source);
        }
    }
}

#[test]
fn scrolling_markdown_headings_skip_discarded_tab_runs() {
    let console = Console::builder().width(18).tab_size(usize::MAX).build();
    let reference = Console::builder().width(18).tab_size(64).build();
    for marker in ["#", "##", "###", "####", "#####", "######"] {
        for prefix in ["", "> ", "> - "] {
            let source = format!("{prefix}{marker} [alpha\tomega](page)");
            let markdown = Markdown::new(source.clone());
            for width in [1, 2, 3, 4, 5, 9, 18] {
                let actual =
                    Renderable::render(&markdown, &console, &console.options().update_width(width));
                let expected = Renderable::render(
                    &markdown,
                    &reference,
                    &reference.options().update_width(width),
                );
                assert_eq!(actual, expected, "source={source:?}, width={width}");
                assert!(actual.iter().any(|segment| {
                    segment
                        .style
                        .as_ref()
                        .is_some_and(|style| style.link.as_deref() == Some("page"))
                }));
            }
        }
    }
}

#[test]
fn markdown_tables_allocate_columns_before_expanding_tabs() {
    let console = Console::builder().width(18).tab_size(usize::MAX).build();
    let reference = Console::builder().width(18).tab_size(64).build();
    for source in [
        "| [alpha\tomega](page) |\n| --- |\n| **first**\tlast |",
        "> | Name |\n> | --- |\n> | [alpha\tomega](page) |\n> | tail |",
        "| Name |\n| --- |\n| first |\n| second |\n| third |\n| fourth |\n| [alpha\tomega](page) |",
    ] {
        let markdown = Markdown::new(source);
        for width in [1, 2, 3, 4, 8, 18] {
            let options = console.options().update_width(width);
            assert_eq!(
                console.measure(&markdown, Some(options.clone())),
                reference.measure(&markdown, Some(options.clone()))
            );
            for height in [None, Some(0), Some(1), Some(3), Some(6)] {
                let options =
                    height.map_or_else(|| options.clone(), |height| options.update_height(height));
                let actual = Renderable::render(&markdown, &console, &options);
                let expected = Renderable::render(&markdown, &reference, &options);
                assert_eq!(
                    actual, expected,
                    "source={source:?}, width={width}, height={height:?}"
                );
                let plain: String = actual.iter().map(|segment| segment.text.as_ref()).collect();
                assert!(!plain.contains('\t'));
                assert!(plain.len() < 1024, "{plain:?}");
                assert!(
                    plain
                        .lines()
                        .all(|line| rich_rust::cells::cell_len(line) <= width)
                );
            }
        }
    }
}

#[test]
fn markdown_table_tabs_reflow_with_styles_without_an_explicit_height() {
    let markdown = Markdown::new("| Label | Value |\n| --- | --- |\n| [**a\t界**](page) | z |");
    for tab_size in [4, 8, usize::MAX] {
        let console = Console::builder().width(30).tab_size(tab_size).build();
        for width in [18, 30, 18] {
            let segments =
                Renderable::render(&markdown, &console, &console.options().update_width(width));
            let plain: String = segments
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert!(!plain.contains('\t'));
            assert!(
                plain
                    .lines()
                    .all(|line| rich_rust::cells::cell_len(line) == width)
            );
            let linked: String = segments
                .iter()
                .filter(|segment| {
                    segment
                        .style
                        .as_ref()
                        .is_some_and(|style| style.link.as_deref() == Some("page"))
                })
                .map(|segment| {
                    assert!(
                        segment
                            .style
                            .as_ref()
                            .unwrap()
                            .attributes
                            .contains(Attributes::BOLD)
                    );
                    segment.text.as_ref()
                })
                .collect();
            assert_eq!(
                linked
                    .chars()
                    .filter(|ch| !ch.is_whitespace())
                    .collect::<String>(),
                "a界",
                "tab={tab_size}, width={width}"
            );
        }
    }
}

#[test]
fn gfm_alerts_label_and_measure_each_kind_even_without_a_body() {
    let console = Console::builder().width(30).build();
    for (kind, title, color) in [
        ("NOTE", "Note", "blue"),
        ("TIP", "Tip", "green"),
        ("IMPORTANT", "Important", "magenta"),
        ("WARNING", "Warning", "yellow"),
        ("CAUTION", "Caution", "red"),
    ] {
        let alert = Markdown::new(format!("> [!{kind}]\n"));
        let segments = alert.render(0);
        let plain: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(plain.trim_end(), format!("│ {title}"));
        let accent = Style::parse(&format!("bold {color}")).unwrap();
        assert_eq!(
            segments.iter().find(|s| s.text == title).unwrap().style,
            Some(accent)
        );
        let width = 2 + title.len();
        assert_eq!(
            console.measure(&alert, None),
            Measurement::new(width, width)
        );
    }
    assert!(render_md_text("> [!CUSTOM]\n> text", 40).contains("[!CUSTOM] text"));
    assert!(render_md_text("outside [!TIP]", 40).contains("[!TIP]"));
}

#[test]
fn nested_alerts_keep_scoped_accents_and_linked_body_content() {
    use rich_rust::theme::Theme;
    let theme = Theme::from_style_definitions(
        [
            ("markdown.alert.note", "underline cyan"),
            ("markdown.alert.warning", "bold red"),
        ],
        true,
    )
    .unwrap();
    let console = Console::builder().width(48).theme(theme).build();
    let alert = Markdown::new(
        "> [!NOTE]\n> outer\n>\n> > [!WARNING]\n> > [linked](https://example.org)\n>\n> after\n\noutside",
    );
    let segments = Renderable::render(&alert, &console, &console.options());
    let plain: String = segments.iter().map(|s| s.text.as_ref()).collect();
    let rows: Vec<_> = plain.lines().map(str::trim_end).collect();
    assert_eq!(
        rows,
        [
            "│ Note",
            "│ outer",
            "│ │ Warning",
            "│ │ linked",
            "│ after",
            "",
            "outside"
        ]
    );
    let index = segments.iter().position(|s| s.text == "Warning").unwrap();
    assert_eq!(
        segments[index - 2].style,
        Some(Style::parse("underline cyan").unwrap())
    );
    assert_eq!(
        segments[index - 1].style,
        Some(Style::parse("bold red").unwrap())
    );
    assert_eq!(segments[index].style, segments[index - 1].style);
    assert_eq!(
        segments
            .iter()
            .find(|s| s.text == "linked")
            .unwrap()
            .style
            .as_ref()
            .unwrap()
            .link
            .as_deref(),
        Some("https://example.org")
    );
}

#[test]
fn alert_headings_and_bodies_reflow_at_every_visible_height() {
    use rich_rust::segment::split_lines;
    let console = Console::builder().height(100).build();
    let alert = Markdown::new(
        "- item\n\n  > [!IMPORTANT]\n  > check **this** now\n  >\n  > ```\n  > abc\n  > ```\n\nafter",
    );
    for width in [1, 5, 8, 14, 30] {
        let options = console.options().update_width(width);
        let full = split_lines(Renderable::render(&alert, &console, &options).into_iter());
        for height in 1..full.len() {
            let limited = Renderable::render(&alert, &console, &options.update_height(height));
            let rows = split_lines(limited.into_iter());
            assert_eq!(rows, full[..height], "width {width}, height {height}");
        }
    }
}

#[test]
fn autolinked_markdown_matches_explicit_links_through_measurement_and_reflow() {
    let source = "> **www.docs.test/界** and team+dev@docs.test\n\n| Resource |\n| --- |\n| https://docs.test/path |";
    let explicit = "> **[www.docs.test/界](http://www.docs.test/界)** and [team+dev@docs.test](mailto:team+dev@docs.test)\n\n| Resource |\n| --- |\n| [https://docs.test/path](https://docs.test/path) |";
    let console = Console::builder().width(80).height(100).build();
    for hyperlinks in [true, false] {
        let linked = Markdown::new(source).autolinks(true).hyperlinks(hyperlinks);
        let reference = Markdown::new(explicit).hyperlinks(hyperlinks);
        assert_eq!(
            console.measure(&linked, None),
            console.measure(&reference, None)
        );
        for width in [1, 4, 12, 24, 60] {
            let options = console.options().update_width(width);
            assert_eq!(
                Renderable::render(&linked, &console, &options),
                Renderable::render(&reference, &console, &options),
                "width {width}, hyperlinks {hyperlinks}"
            );
            for height in [0, 1, 2, 5, 12] {
                let options = options.update_height(height);
                assert_eq!(
                    Renderable::render(&linked, &console, &options),
                    Renderable::render(&reference, &console, &options),
                    "{width}x{height}, hyperlinks {hyperlinks}"
                );
            }
            let linked_panel = Panel::default()
                .expand(false)
                .with_measurable(linked.clone());
            let reference_panel = Panel::default()
                .expand(false)
                .with_measurable(reference.clone());
            assert_eq!(
                Renderable::render(&linked_panel, &console, &options),
                Renderable::render(&reference_panel, &console, &options),
                "measured panel at width {width}, hyperlinks {hyperlinks}"
            );
        }
    }
}

#[test]
fn autolinks_observe_scoped_styles_overrides_and_exports() {
    use rich_rust::theme::Theme;

    let console = Console::builder()
        .width(16)
        .force_terminal(true)
        .color_system(ColorSystem::TrueColor)
        .build();
    let source = "**www.docs.test/界** after";
    let md = Markdown::new(source).autolinks(true);
    let original = Renderable::render(&md, &console, &console.options());
    {
        let theme = Theme::from_style_definitions(
            [
                ("markdown.paragraph", "on blue"),
                ("markdown.strong", "italic"),
                ("markdown.link_url", "underline green"),
            ],
            true,
        )
        .unwrap();
        let _guard = console.use_theme(theme, true);
        let output = Renderable::render(&md, &console, &console.options());
        let mut label = String::new();
        for segment in &output {
            if let Some(style) = &segment.style
                && style.link.as_deref() == Some("http://www.docs.test/%E7%95%8C")
            {
                label.push_str(&segment.text);
                assert_eq!(style.color, Style::parse("green").unwrap().color);
                assert_eq!(style.bgcolor, Style::parse("on blue").unwrap().bgcolor);
                assert!(style.attributes.contains(Attributes::ITALIC));
                assert!(style.attributes.contains(Attributes::UNDERLINE));
            }
        }
        assert_eq!(label, "www.docs.test/界");
        assert!(output.iter().any(|segment| {
            segment.text.contains("after")
                && segment
                    .style
                    .as_ref()
                    .is_none_or(|style| style.link.is_none())
        }));

        let explicit = md.clone().link_style(Style::new().reverse());
        let output = Renderable::render(&explicit, &console, &console.options());
        assert!(output.iter().any(|segment| {
            segment.style.as_ref().is_some_and(|style| {
                style.link.is_some()
                    && style.attributes.contains(Attributes::REVERSE)
                    && !style.attributes.contains(Attributes::UNDERLINE)
            })
        }));
        console.begin_capture();
        console.print_renderable(&md);
        let html = console.export_html(true);
        assert!(html.contains("http://www.docs.test/%E7%95%8C"));
    }
    assert_eq!(
        Renderable::render(&md, &console, &console.options()),
        original
    );
    assert_eq!(md.source(), source);
}

#[test]
fn bare_links_are_opt_in_and_printed_destinations_affect_natural_width() {
    let console = Console::builder().width(100).build();
    let source = "www.docs.test";
    let original = Markdown::new(source);
    assert!(original.render(0).iter().all(|segment| {
        segment
            .style
            .as_ref()
            .is_none_or(|style| style.link.is_none())
    }));
    let linked = original.clone().autolinks(true);
    assert_eq!(
        console.measure(&linked, None),
        Measurement::exact(source.len())
    );
    let printed = linked.clone().hyperlinks(false);
    let output = printed.render(0);
    let text: String = output.iter().map(|segment| segment.text.as_ref()).collect();
    assert_eq!(text, "www.docs.test (http://www.docs.test)");
    assert!(output.iter().all(|segment| {
        segment
            .style
            .as_ref()
            .is_none_or(|style| style.link.is_none())
    }));
    assert_eq!(
        console.measure(&printed, None),
        Measurement::new("(http://www.docs.test)".len(), text.len())
    );
    assert_eq!(
        linked.autolinks(false).render(0),
        original.render(0),
        "disabling the extension must keep the original parse"
    );
}
