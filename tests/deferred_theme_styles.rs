use std::sync::Arc;

use rich_rust::color::Color;
use rich_rust::console::{Console, PrintOptions};
use rich_rust::renderables::{
    Column, Panel, Progress, ProgressBar, Renderable, Rule, Table, Tree, TreeNode,
};
use rich_rust::style::{Attributes, Style};
use rich_rust::text::{JustifyMethod, Text};
use rich_rust::theme::Theme;

fn styled_characters(renderable: &dyn Renderable, console: &Console) -> Vec<(char, Style)> {
    Renderable::render(renderable, console, &console.options())
        .into_iter()
        .filter(|segment| !segment.is_control())
        .flat_map(|segment| {
            let style = segment.style.unwrap_or_default();
            segment
                .text
                .chars()
                .map(|character| (character, style.clone()))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn literal_characters(text: &Text, console: &Console) -> Vec<(char, Style)> {
    text.render_with_console(console, "")
        .into_iter()
        .flat_map(|segment| {
            let style = segment.style.unwrap_or_default();
            segment
                .text
                .chars()
                .map(|character| (character, style.clone()))
                .collect::<Vec<_>>()
        })
        .collect()
}

fn styles_for_word<'a>(characters: &'a [(char, Style)], word: &str) -> Vec<&'a Style> {
    let needle: Vec<_> = word.chars().collect();
    let start = characters
        .windows(needle.len())
        .position(|window| {
            window
                .iter()
                .map(|(character, _)| character)
                .eq(needle.iter())
        })
        .unwrap_or_else(|| {
            let text: String = characters.iter().map(|(character, _)| character).collect();
            panic!("missing {word:?} in {text:?}");
        });
    characters[start..start + needle.len()]
        .iter()
        .map(|(_, style)| style)
        .collect()
}

fn assert_word_color(characters: &[(char, Style)], word: &str, color: &str) {
    let expected = Color::parse(color).unwrap();
    for style in styles_for_word(characters, word) {
        assert_eq!(style.color.as_ref(), Some(&expected), "{word}");
    }
}

fn theme(definitions: &[(&str, &str)]) -> Theme {
    Theme::from_style_definitions(definitions.iter().copied(), true).unwrap()
}

fn named(word: &str) -> Text {
    Text::from_markup(&format!("[signal]{word}[/]")).unwrap()
}

#[test]
fn custom_highlighters_can_supply_named_styles_to_pretty_and_inspect() {
    struct NamedHighlighter;

    impl rich_rust::highlighter::Highlighter for NamedHighlighter {
        fn highlight(&self, _: &Console, text: &mut Text) {
            text.stylize_named(0, text.len(), "signal");
        }
    }

    let console = Console::builder()
        .width(80)
        .highlighter(NamedHighlighter)
        .highlight(true)
        .build();
    let value = 12345_u32;
    let pretty = rich_rust::renderables::Pretty::new(&value);
    let native_pretty = rich_rust::RichPretty::new(&value);
    let inspect = rich_rust::renderables::Inspect::new(&value).show_type(false);
    let native_inspect = rich_rust::RichInspect::new(&value).show_type(false);

    for color in ["red", "green"] {
        let _guard = console.use_theme(theme(&[("signal", color)]), true);
        for report in [
            &pretty as &dyn Renderable,
            &native_pretty,
            &inspect,
            &native_inspect,
        ] {
            assert_word_color(&styled_characters(report, &console), "12345", color);
        }
    }
}

#[test]
fn recording_captures_each_draws_resolved_colors() {
    let text = named("RECORDED");
    let console = Console::builder()
        .width(80)
        .record(true)
        .highlight(false)
        .file(Box::new(std::io::sink()))
        .build();

    for color in ["#112233", "#445566"] {
        let _guard = console.use_theme(theme(&[("signal", color)]), true);
        console.print_text(&text);
    }

    let html = console.export_html(false);
    let svg = console.export_svg(false);
    for color in ["#112233", "#445566"] {
        assert!(html.contains(color), "{html}");
        assert!(svg.contains(color), "{svg}");
    }
}

#[test]
fn prepared_labels_follow_themes_across_composed_renderables() {
    let mut table = Table::new()
        .with_column(Column::new(named("HEADER")).footer(named("FOOTER")))
        .title(named("TABLETITLE"))
        .caption(named("CAPTION"))
        .show_footer(true);
    table.add_row_cells([named("CELL")]);

    let panel = Panel::default()
        .title(named("PANELTITLE"))
        .subtitle(named("SUBTITLE"))
        .with_measurable(named("BODY"));
    let rule = Rule::with_title(named("RULE"));
    let tree = Tree::new(TreeNode::new(named("ROOT")).child(TreeNode::new(named("CHILD"))));
    let mut bar = ProgressBar::with_total(10)
        .description(named("BAR"))
        .show_percentage(false)
        .show_eta(false);
    bar.update(3);

    let console = Arc::new(Console::builder().width(100).highlight(false).build());
    let progress = Progress::new(Arc::clone(&console));
    let _task = progress.add_task(named("TASK"), Some(10));
    let cases: Vec<(Box<dyn Renderable>, Vec<&str>)> = vec![
        (
            Box::new(table),
            vec!["HEADER", "FOOTER", "TABLETITLE", "CAPTION", "CELL"],
        ),
        (Box::new(panel), vec!["BODY", "PANELTITLE", "SUBTITLE"]),
        (Box::new(rule), vec!["RULE"]),
        (Box::new(tree), vec!["ROOT", "CHILD"]),
        (Box::new(bar), vec!["BAR"]),
        (Box::new(progress), vec!["TASK"]),
    ];

    for color in ["red", "green"] {
        let _guard = console.use_theme(theme(&[("signal", color)]), true);
        for (renderable, words) in &cases {
            let characters = styled_characters(renderable.as_ref(), &console);
            for word in words {
                assert_word_color(&characters, word, color);
            }
        }
    }
}

#[test]
fn named_spans_can_be_frozen_without_reinterpreting_concrete_styles() {
    let mut dynamic = Text::new("DYNAMIC");
    dynamic.stylize_named(0, dynamic.len(), "signal");
    let concrete = Text::styled("CONCRETE", Style::parse("red").unwrap());
    let ansi = Text::from_ansi("\x1b[31mANSI\x1b[0m");
    let builtin = Text::from_markup("[red]BUILTIN[/]").unwrap();
    let console = Console::builder().width(80).highlight(false).build();

    {
        let _guard = console.use_theme(theme(&[("signal", "green"), ("red", "blue")]), true);
        assert_word_color(&styled_characters(&dynamic, &console), "DYNAMIC", "green");
        assert_word_color(&styled_characters(&concrete, &console), "CONCRETE", "red");
        let ansi_characters = styled_characters(&ansi, &console);
        for style in styles_for_word(&ansi_characters, "ANSI") {
            assert_eq!(style.color, Some(Color::from_ansi(1)));
        }
        assert_word_color(&styled_characters(&builtin, &console), "BUILTIN", "blue");
        dynamic.resolve_styles(&console);
    }

    let _guard = console.use_theme(theme(&[("signal", "magenta")]), true);
    assert_word_color(&styled_characters(&dynamic, &console), "DYNAMIC", "green");
}

#[test]
fn full_justification_retains_named_styles_on_shared_gaps() {
    let mut text = Text::from_markup("[signal]ONE TWO[/] THREE").unwrap();
    text.justify = JustifyMethod::Full;
    let console = Console::builder().width(9).highlight(false).build();

    for color in ["red", "green"] {
        let _guard = console.use_theme(theme(&[("signal", color)]), true);
        let characters = styled_characters(&text, &console);
        let first_line: String = characters.iter().take(9).map(|(ch, _)| ch).collect();
        assert_eq!(first_line, "ONE   TWO");
        let expected = Color::parse(color).unwrap();
        assert!(
            characters[..9]
                .iter()
                .all(|(_, style)| style.color.as_ref() == Some(&expected))
        );
    }

    let mut mixed = Text::from_markup("[signal]ONE[/] [other]TWO[/] THREE").unwrap();
    mixed.justify = JustifyMethod::Full;
    let _guard = console.use_theme(theme(&[("signal", "red"), ("other", "red")]), true);
    let characters = styled_characters(&mixed, &console);
    assert!(
        characters[3..6]
            .iter()
            .all(|(ch, style)| *ch == ' ' && style.color.is_none())
    );
}

#[test]
fn markup_roundtrip_preserves_aliases_crossing_spans_and_link_overrides() {
    let mut text = Text::from_markup(
        "[signal link=https://Example.com/Case?q=ABC]AB[overlay]CD[/signal link]EF[/overlay]",
    )
    .unwrap();
    text.set_style(Style::new().italic());
    text.stylize(1, 5, Style::new().underline());
    let encoded = text.to_markup().unwrap();
    assert!(encoded.contains("signal"));
    assert!(encoded.contains("overlay"));
    let restored = Text::from_markup(&encoded).unwrap();
    assert_eq!(restored.plain(), text.plain());
    let console = Console::builder().width(80).highlight(false).build();

    for definitions in [
        [
            ("signal", "bold red link https://theme.example"),
            ("overlay", "not bold blue"),
        ],
        [
            ("signal", "bold green link https://replacement.example"),
            ("overlay", "yellow"),
        ],
    ] {
        let _guard = console.use_theme(theme(&definitions), true);
        let original = literal_characters(&text, &console);
        assert_eq!(literal_characters(&restored, &console), original);
        for style in styles_for_word(&original, "ABCD") {
            assert_eq!(
                style.link.as_deref(),
                Some("https://Example.com/Case?q=ABC")
            );
        }
    }
}

#[test]
fn prepared_markup_resolves_current_themes_and_restores_scoped_styles() {
    let text = Text::from_markup("[signal]ALPHA[/] [red]COLOR[/]").unwrap();
    let console = Console::builder()
        .width(80)
        .highlight(false)
        .theme(theme(&[("signal", "bold red")]))
        .build();
    let initial = styled_characters(&text, &console);
    assert_word_color(&initial, "ALPHA", "red");
    assert_word_color(&initial, "COLOR", "red");
    assert!(
        styles_for_word(&initial, "ALPHA")
            .iter()
            .all(|style| style.attributes.contains(Attributes::BOLD))
    );

    {
        let _guard = console.use_theme(
            theme(&[("signal", "not bold green"), ("red", "blue")]),
            true,
        );
        let changed = styled_characters(&text, &console);
        assert_word_color(&changed, "ALPHA", "green");
        assert_word_color(&changed, "COLOR", "blue");
        assert!(
            styles_for_word(&changed, "ALPHA")
                .iter()
                .all(|style| !style.attributes.contains(Attributes::BOLD))
        );
    }
    assert_eq!(styled_characters(&text, &console), initial);

    let other = Console::builder()
        .width(80)
        .highlight(false)
        .theme(theme(&[("signal", "magenta")]))
        .build();
    assert_word_color(&styled_characters(&text, &other), "ALPHA", "magenta");
}

#[test]
fn console_prepared_text_keeps_names_but_explicit_resolvers_freeze_styles() {
    let console = Console::builder()
        .width(80)
        .highlight(false)
        .theme(theme(&[("signal", "red")]))
        .build();
    let prepared = console.render_str("[signal]VALUE[/]", &PrintOptions::default());
    let frozen = rich_rust::markup::render_with_style_resolver("[signal]VALUE[/]", |name| {
        console.get_style(name)
    })
    .unwrap();
    assert!(prepared.render("").iter().all(|segment| {
        segment
            .style
            .as_ref()
            .and_then(|style| style.color.as_ref())
            == Some(&Color::parse("red").unwrap())
    }));

    {
        let _guard = console.use_theme(theme(&[("signal", "green")]), true);
        assert_word_color(&styled_characters(&prepared, &console), "VALUE", "green");
        assert_word_color(&styled_characters(&frozen, &console), "VALUE", "red");
    }
    {
        let _guard = console.use_theme(theme(&[]), false);
        assert!(
            styles_for_word(&styled_characters(&prepared, &console), "VALUE")
                .iter()
                .all(|style| style.color.is_none())
        );
        assert_word_color(&styled_characters(&frozen, &console), "VALUE", "red");
    }
}

#[test]
fn transformations_retain_deferred_unicode_styles_and_literal_hyperlinks() {
    let url = "https://Example.com/Case?q=ABC";
    let source = Text::from_markup(&format!("[signal link={url}]ß\t界 ONE\nTWO[/]")).unwrap();
    let upper = source.to_uppercase();
    assert!(upper.plain().starts_with("SS"));
    let mut variants = vec![
        source.clone(),
        upper,
        source.expand_tabs(4),
        source.slice(1, 6),
        source.to_uppercase().expand_tabs(4).to_lowercase(),
    ];
    variants.extend(source.split_lines());
    variants.extend(source.divide(&[1, 3, 7]));
    variants.extend(source.wrap(4));
    let pieces = source.divide(&[1, 4]);
    variants.push(Text::new("").join(&pieces));
    let mut appended = Text::new("");
    appended.append_text(&source);
    appended.append_text(&source.slice(0, 1));
    variants.push(appended);
    let console = Console::builder().width(80).highlight(false).build();

    for color in ["cyan", "magenta"] {
        let _guard = console.use_theme(theme(&[("signal", color)]), true);
        let expected = Color::parse(color).unwrap();
        for variant in &variants {
            for (character, style) in styled_characters(variant, &console) {
                if character.is_whitespace() {
                    continue;
                }
                assert_eq!(style.color.as_ref(), Some(&expected), "{variant:?}");
                assert_eq!(style.link.as_deref(), Some(url), "{variant:?}");
            }
        }
    }
}
