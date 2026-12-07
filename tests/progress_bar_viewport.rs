//! Progress displays must stay useful inside allocated terminal cells.

use std::time::{Duration, Instant};

use rich_rust::cells::cell_len;
use rich_rust::measure::{Measurement, RichMeasure};
use rich_rust::renderables::progress::Progress;
use rich_rust::renderables::{
    BarStyle, Panel, ProgressBar, ProgressColumn, Renderable, Spinner, SpinnerColumn, TableEntry,
};
use rich_rust::style::Attributes;
use rich_rust::theme::Theme;
use rich_rust::{Console, Segment, Style, Text};

fn console(width: usize) -> Console {
    Console::builder()
        .force_terminal(false)
        .width(width)
        .markup(false)
        .highlight(false)
        .file(Box::new(std::io::sink()))
        .build()
}

fn plain(segments: &[Segment<'_>]) -> String {
    segments
        .iter()
        .map(|segment| segment.text.as_ref())
        .collect()
}

fn assert_single_bounded_row(output: &str, width: usize) {
    assert_eq!(output.lines().count(), 1, "width={width}: {output:?}");
    assert!(output.ends_with('\n'), "unterminated row: {output:?}");
    assert!(!output.contains('\t'), "unexpanded tab: {output:?}");
    assert!(
        cell_len(output.trim_end_matches('\n')) <= width,
        "width={width}: {output:?}"
    );
}

#[test]
fn spinner_clock_respects_interval_speed_and_manual_frame_origin() {
    let spinner = Spinner::simple().interval(Duration::from_millis(100));
    for (millis, expected) in [(0, "|"), (99, "|"), (100, "/"), (299, "-"), (400, "|")] {
        assert_eq!(spinner.frame_at(Duration::from_millis(millis)), expected);
    }
    let faster = spinner.clone().speed(2.0);
    assert_eq!(faster.frame_at(Duration::from_millis(50)), "/");
    assert_eq!(faster.frame_at(Duration::from_millis(150)), "\\");
    let slower = spinner.clone().speed(0.5);
    assert_eq!(slower.frame_at(Duration::from_millis(199)), "|");
    assert_eq!(slower.frame_at(Duration::from_millis(200)), "/");
    for (speed, millis) in [(3.0, 160), (1.5, 320)] {
        let spinner = Spinner::simple().speed(speed);
        assert_eq!(spinner.frame_at(Duration::from_millis(millis)), "-");
        assert_eq!(spinner.frame_at(Duration::from_millis(millis * 3)), "-");
    }

    let mut advanced = spinner.clone();
    assert_eq!(advanced.next_frame(), "|");
    assert_eq!(advanced.frame_at(Duration::ZERO), "/");
    assert_eq!(advanced.frame_at(Duration::from_millis(100)), "-");
    assert_eq!(advanced.speed(0.0).frame_at(Duration::MAX), "/");
    assert_eq!(
        spinner.current_frame(),
        "|",
        "timed rendering must not mutate a frame"
    );
}

#[test]
fn spinner_clock_handles_empty_frames_and_degenerate_timing() {
    assert_eq!(Spinner::custom(Vec::new()).frame_at(Duration::MAX), " ");
    let one = Spinner::custom(vec!["界"]);
    assert_eq!(one.frame_at(Duration::MAX), "界");
    for speed in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -1.0] {
        assert_eq!(
            Spinner::simple()
                .speed(speed)
                .frame_at(Duration::from_millis(80)),
            "/"
        );
    }
    assert_eq!(
        Spinner::simple()
            .interval(Duration::ZERO)
            .frame_at(Duration::from_millis(1)),
        "/"
    );
    for speed in [f64::MAX, f64::MIN_POSITIVE, f64::from_bits(1)] {
        assert!(
            ["|", "/", "-", "\\"].contains(&Spinner::simple().speed(speed).frame_at(Duration::MAX))
        );
    }
}

#[test]
fn spinner_is_a_measured_renderable_with_styles_and_viewport_bounds() {
    let console = console(20);
    let style = Style::new().bold().link("https://example.test/work");
    let spinner = Spinner::custom(vec!["界", "working"])
        .speed(0.0)
        .style(style.clone());
    assert_eq!(
        spinner.rich_measure(&console, &console.options()),
        Measurement::exact(7)
    );
    let segments = Renderable::render(&spinner, &console, &console.options());
    assert_eq!(plain(&segments), "界");
    assert_eq!(segments[0].style.as_ref(), Some(&style));
    assert_eq!(
        spinner.render_at(Duration::MAX).style.as_ref(),
        Some(&style)
    );

    let panel = Panel::default()
        .expand(false)
        .with_measurable(spinner.clone());
    let rendered = console.export_renderable_text(&panel);
    assert!(rendered.contains('界'));
    assert!(
        rendered
            .lines()
            .all(|line| cell_len(line) < console.width())
    );
    for (width, height) in [(0, 1), (1, 0)] {
        assert!(
            Renderable::render(
                &spinner,
                &console,
                &console.options().update_dimensions(width, height)
            )
            .is_empty()
        );
    }
    let narrow = Renderable::render(
        &spinner,
        &console,
        &console.options().update_dimensions(1, 1),
    );
    assert!(plain(&narrow).lines().all(|line| cell_len(line) <= 1));
}

#[test]
fn progress_spinner_columns_use_the_configured_clock_and_completion_marker() {
    let progress = Progress::new(console(20).shared());
    let id = progress.add_task("work", None);
    let mut task = progress.task(id).unwrap();
    let style = Style::new().underline();
    let column = SpinnerColumn::new(
        Spinner::simple()
            .interval(Duration::from_millis(200))
            .speed(2.0)
            .style(style.clone()),
    )
    .finished_text("done");
    task.elapsed = Some(Duration::from_millis(100));
    let TableEntry::Text(cell) = column.render(&task) else {
        panic!("spinner column must contain text");
    };
    assert_eq!(cell.content.plain(), "/");
    assert_eq!(cell.content.style(), &style);
    task.finished = true;
    let TableEntry::Text(cell) = column.render(&task) else {
        panic!("completion marker must contain text");
    };
    assert_eq!(cell.content.plain(), "done");
}

#[test]
fn wide_ascii_progress_keeps_its_existing_format() {
    let mut bar = ProgressBar::new()
        .bar_style(BarStyle::Ascii)
        .width(10)
        .description("Download");
    for (progress, expected) in [
        (0.0, "Download [----------]   0%\n"),
        (0.5, "Download [#####>----]  50%\n"),
        (1.0, "Download [##########] 100%\n"),
    ] {
        bar.set_progress(progress);
        assert_eq!(bar.render_plain(80), expected);
    }
}

#[test]
fn narrow_bars_keep_progress_instead_of_only_the_description() {
    for (progress, percentage) in [(0.0, "0%"), (0.5, "50%"), (1.0, "100%")] {
        let mut bar = ProgressBar::new()
            .description("Downloading 界界 a very long file name")
            .width(40);
        bar.set_progress(progress);
        for width in 1..=48 {
            let output = bar.render_plain(width);
            assert_single_bounded_row(&output, width);
            if width >= 4 {
                assert!(
                    output.contains(percentage),
                    "progress disappeared at width={width}: {output:?}"
                );
            }
        }
    }
}

#[test]
fn a_narrow_panel_retains_the_progress_status() {
    let console = console(12);
    let mut bar = ProgressBar::new().description("Downloading 界界 a very long file");
    bar.set_progress(0.5);
    let panel = Panel::default().with_renderable(bar);
    let output = console.export_renderable_text(&panel);
    assert!(
        output.contains("50%"),
        "status lost inside panel: {output:?}"
    );
    assert_eq!(output.lines().count(), 3);
    assert!(output.lines().all(|line| cell_len(line) <= 12));
}

#[test]
fn shared_progress_reserves_whole_counts_before_the_description() {
    let console = console(80).shared();
    for (completed, total, percentage) in [
        (0, 100, "0%"),
        (50, 100, "50%"),
        (100, 100, "100%"),
        (u64::MAX / 2, u64::MAX, "50%"),
    ] {
        let progress = Progress::new(console.clone());
        let task = progress.add_task("Download", Some(total));
        progress.update(task, completed).unwrap();
        let full_status = format!("{completed}/{total} {percentage:>4}");

        for width in 4..=60 {
            let options = console.options().update_width(width);
            let output = plain(&Renderable::render(&progress, &console, &options));
            assert_single_bounded_row(&output, width);
            let expected = if full_status.len() <= width {
                full_status.as_str()
            } else {
                assert!(!output.contains('/'), "partial count: {output:?}");
                percentage
            };
            assert!(
                output.trim_end_matches('\n').ends_with(expected),
                "status lost at width={width}: {output:?}; expected {expected:?}"
            );
        }

        if completed == 50 {
            let options = console.options().update_width(40);
            assert_eq!(
                plain(&Renderable::render(&progress, &console, &options)),
                format!("Download {}▓{} 50/100  50%\n", "█".repeat(9), "░".repeat(9)),
                "the existing wide layout should remain unchanged"
            );
        }
    }
}

#[test]
fn shared_progress_tiny_bars_keep_their_semantic_styles() {
    let console = console(80).shared();
    console.push_theme(
        Theme::from_style_definitions(
            [
                ("bar.complete", "bold green"),
                ("bar.finished", "magenta"),
                ("bar.back", "dim red"),
                ("bar.pulse", "cyan"),
            ],
            true,
        )
        .unwrap(),
        true,
    );
    let progress = Progress::new(console.clone());
    let task = progress.add_task("Download a long file", Some(100));
    assert!(Renderable::render(&progress, &console, &console.options().update_width(0)).is_empty());

    for (completed, expected) in [
        (0, ["░\n", "░░\n", "░░░\n"]),
        (50, ["▓\n", "█▓\n", "█▓░\n"]),
        (100, ["█\n", "██\n", "███\n"]),
    ] {
        progress.update(task, completed).unwrap();
        for (width, expected) in (1..=3).zip(expected) {
            let options = console.options().update_width(width);
            let segments = Renderable::render(&progress, &console, &options);
            assert_eq!(plain(&segments), expected);
            for segment in segments {
                let role = if segment.text.contains('█') {
                    if completed == 100 {
                        "bar.finished"
                    } else {
                        "bar.complete"
                    }
                } else if segment.text.contains('▓') {
                    "bar.pulse"
                } else if segment.text.contains('░') {
                    "bar.back"
                } else {
                    continue;
                };
                assert_eq!(segment.style, Some(console.get_style(role)));
            }
        }
    }
}

#[test]
fn shared_progress_replaces_oversized_unknown_counts_with_a_spinner() {
    let console = console(80).shared();
    console.push_theme(
        Theme::from_style_definitions([("progress.spinner", "underline blue")], true).unwrap(),
        true,
    );
    let progress = Progress::new(console.clone());
    let task = progress.add_task("Waiting for a stream", None);
    progress.update(task, u64::MAX).unwrap();
    let count = u64::MAX.to_string();

    for width in 1..=30 {
        let options = console.options().update_width(width);
        let segments = Renderable::render(&progress, &console, &options);
        let output = plain(&segments);
        assert_single_bounded_row(&output, width);
        if width < count.len() {
            assert!(
                !output.chars().any(|character| character.is_ascii_digit()),
                "partial count: {output:?}"
            );
            assert!(
                segments.iter().any(|segment| {
                    segment.style == Some(console.get_style("progress.spinner"))
                        && segment
                            .text
                            .chars()
                            .any(|character| matches!(character, '\u{2800}'..='\u{28ff}'))
                }),
                "spinner missing at width={width}: {output:?}"
            );
        } else {
            assert!(output.trim_end_matches('\n').ends_with(&count));
        }
    }
}

#[test]
fn shared_progress_clipped_descriptions_keep_unicode_styles_and_links() {
    let console = console(80).shared();
    console.push_theme(
        Theme::from_style_definitions(
            [
                ("progress.description", "italic blue"),
                ("progress.percentage", "underline magenta"),
            ],
            true,
        )
        .unwrap(),
        true,
    );
    let link = "https://example.com/download";
    let base_style = Style::new().bold().color_str("red").unwrap().link(link);
    let mut description = Text::styled(
        "界e\u{301}\ttransfer\r\nsecond line\rlast line",
        base_style.clone(),
    );
    description.stylize(0, 1, Style::new().underline());
    let progress = Progress::new(console.clone());
    let task = progress.add_task(description, Some(100));
    progress.update(task, 50).unwrap();

    for width in 4..=80 {
        let options = console.options().update_width(width);
        let segments = Renderable::render(&progress, &console, &options);
        let output = plain(&segments);
        assert_single_bounded_row(&output, width);
        assert!(!output.contains('\r'));
        assert!(output.contains("50%"));
        assert!(segments.iter().any(|segment| {
            segment.text.contains('%')
                && segment.style == Some(console.get_style("progress.percentage"))
        }));
    }
    let options = console.options().update_width(32);
    let segments = Renderable::render(&progress, &console, &options);
    assert!(segments.iter().any(|segment| {
        segment.text.contains('界')
            && segment.style.as_ref().is_some_and(|style| {
                style
                    .attributes
                    .contains(Attributes::BOLD | Attributes::ITALIC | Attributes::UNDERLINE)
                    && style.color == base_style.color
                    && style.link.as_deref() == Some(link)
            })
    }));
}

#[test]
fn shared_progress_inside_a_narrow_panel_retains_complete_percentage() {
    let console = console(12).shared();
    let progress = Progress::new(console.clone());
    let task = progress.add_task("Downloading 界界 a long file", Some(100));
    progress.update(task, 50).unwrap();
    let panel = Panel::default().with_renderable(progress);
    let output = console.export_renderable_text(&panel);
    assert!(
        output.contains("50%"),
        "status lost inside panel: {output:?}"
    );
    assert!(
        !output.contains('/'),
        "partial count inside panel: {output:?}"
    );
    assert_eq!(output.lines().count(), 3);
    assert!(output.lines().all(|line| cell_len(line) <= 12));
}

#[test]
fn a_bar_without_percentage_remains_visible_in_small_cells() {
    let mut bar = ProgressBar::new()
        .bar_style(BarStyle::Ascii)
        .description("An application task with a long description")
        .show_percentage(false);
    bar.set_progress(0.5);
    for width in 1..=24 {
        let output = bar.render_plain(width);
        assert_single_bounded_row(&output, width);
        assert!(!output.contains('%'));
        assert!(
            output.contains(['#', '>', '-']),
            "the only progress indicator disappeared at width={width}: {output:?}"
        );
    }
}

#[test]
fn responsive_descriptions_keep_unicode_spans_and_hyperlinks() {
    let link = "https://example.com/download";
    let base_style = Style::new().bold().color_str("red").unwrap().link(link);
    let mut description = Text::styled(
        "界e\u{301}\ttransfer\nsecond line with a very long file name",
        base_style.clone(),
    );
    description.stylize(0, 1, Style::new().underline());
    let mut bar = ProgressBar::new().description(description);
    bar.set_progress(0.5);

    for width in [12, 20, 32, 80] {
        let segments = bar.render(width);
        assert_single_bounded_row(&plain(&segments), width);
        assert!(plain(&segments).contains("50%"));
    }
    let segments = bar.render(32);
    assert!(segments.iter().any(|segment| {
        segment.text.contains('界')
            && segment.style.as_ref().is_some_and(|style| {
                style
                    .attributes
                    .contains(Attributes::BOLD | Attributes::UNDERLINE)
                    && style.color == base_style.color
                    && style.link.as_deref() == Some(link)
            })
    }));
}

#[test]
fn finished_messages_obey_the_available_width() {
    let mut bar = ProgressBar::new().finished_message("Downloaded 界界 files successfully");
    bar.finish();
    for width in 1..=48 {
        assert_single_bounded_row(&bar.render_plain(width), width);
    }
    assert!(bar.render_plain(12).contains('✓'));
    assert_eq!(
        bar.render_plain(80),
        "✓ Downloaded 界界 files successfully\n"
    );
}

#[test]
fn updating_completed_bars_reopens_the_live_progress_display() {
    let assert_reopened = |bar: &ProgressBar| {
        assert!(!bar.is_finished());
        assert_eq!(bar.progress(), 0.25);
        let output = bar.render_plain(80);
        assert!(
            output.contains("25%"),
            "missing current progress: {output:?}"
        );
        assert!(!output.contains("Finished"), "stale completion: {output:?}");
    };

    let mut fraction = ProgressBar::new().finished_message("Finished");
    fraction.set_progress(1.0);
    assert!(fraction.render_plain(80).contains("Finished"));
    fraction.set_progress(0.25);
    assert_reopened(&fraction);

    let mut items = ProgressBar::with_total(100).finished_message("Finished");
    items.update(100);
    assert!(items.render_plain(80).contains("Finished"));
    items.update(25);
    assert_reopened(&items);

    let mut bytes = ProgressBar::for_download(100).finished_message("Finished");
    bytes.update_bytes(100);
    assert!(bytes.render_plain(80).contains("Finished"));
    bytes.update_bytes(25);
    assert_reopened(&bytes);
}

#[test]
fn zero_width_and_explicit_zero_height_produce_no_output() {
    let console = console(30);
    let mut finished = ProgressBar::new().finished_message("Done");
    finished.finish();
    for bar in [ProgressBar::new().description("Download"), finished] {
        assert!(bar.render(0).is_empty());

        let mut options = console.options();
        options.max_width = 0;
        assert!(Renderable::render(&bar, &console, &options).is_empty());

        options.max_width = 30;
        options.height = Some(0);
        assert!(Renderable::render(&bar, &console, &options).is_empty());

        options.height = Some(3);
        options.max_height = 0;
        assert!(Renderable::render(&bar, &console, &options).is_empty());

        // Viewport height alone does not prohibit ordinary scrolling output.
        options.height = None;
        assert!(!Renderable::render(&bar, &console, &options).is_empty());
    }
}

#[test]
fn optional_transfer_fields_cannot_overrun_the_progress_viewport() {
    let mut bar = ProgressBar::for_download(10_000_000)
        .description("Downloading the release archive")
        .show_elapsed(true)
        .show_speed(true);
    bar.update_bytes(5_000_000);
    for width in 1..=80 {
        let output = bar.render_plain(width);
        assert_single_bounded_row(&output, width);
        if width >= 4 {
            assert!(output.contains("50%"), "width={width}: {output:?}");
        }
    }
    assert!(bar.render_plain(120).contains("5.0 MB/10.0 MB"));
}

#[test]
fn count_and_byte_advancement_saturate_instead_of_panicking_or_wrapping() {
    let mut items = ProgressBar::with_total(u64::MAX);
    items.update(u64::MAX - 1);
    items.advance(10);
    items.advance(u64::MAX);
    assert_eq!(items.progress(), 1.0);
    assert!(items.is_finished());

    let mut bytes = ProgressBar::for_download(u64::MAX);
    bytes.update_bytes(u64::MAX - 1);
    bytes.advance_bytes(10);
    bytes.advance_bytes(u64::MAX);
    assert_eq!(bytes.transferred_bytes(), u64::MAX);
    assert_eq!(bytes.progress(), 1.0);
    assert!(bytes.is_finished());
}

#[test]
fn large_integer_totals_finish_only_when_the_exact_count_is_reached() {
    let mut items = ProgressBar::with_total(u64::MAX).finished_message("Finished");
    let mut bytes = ProgressBar::for_download(u64::MAX).finished_message("Finished");

    // These adjacent integers have the same f64 representation. An incomplete
    // count must keep both its fraction and its finished state below completion.
    for count in [u64::MAX - 1, u64::MAX, u64::MAX - 1] {
        items.update(count);
        bytes.update_bytes(count);
        let finished = count == u64::MAX;
        for bar in [&items, &bytes] {
            assert_eq!(bar.is_finished(), finished, "count={count}");
            assert_eq!(bar.progress() >= 1.0, finished, "count={count}");
            assert_eq!(
                bar.render_plain(80).contains("Finished"),
                finished,
                "count={count}"
            );
        }
    }
}

#[test]
fn nonfinite_progress_and_unrepresentable_eta_never_panic() {
    let mut bar = ProgressBar::with_total(100);
    let deadline = Instant::now() + Duration::from_secs(2);
    while bar.elapsed().unwrap() < Duration::from_millis(110) {
        assert!(Instant::now() < deadline, "progress clock did not advance");
        std::thread::sleep(Duration::from_millis(5));
    }

    for progress in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        bar.set_progress(progress);
        assert!(bar.progress().is_finite());
        assert!((0.0..=1.0).contains(&bar.progress()));
        let _ = bar.eta();
        assert_single_bounded_row(&bar.render_plain(20), 20);
    }

    bar.set_progress(f64::from_bits(1));
    assert_eq!(bar.eta(), None);
    assert_single_bounded_row(&bar.render_plain(20), 20);

    bar.set_progress(0.5);
    assert!(bar.eta().is_some());
}
