//! Standalone progress bars must stay useful inside allocated terminal cells.

use std::time::{Duration, Instant};

use rich_rust::cells::cell_len;
use rich_rust::renderables::{BarStyle, Panel, ProgressBar, Renderable};
use rich_rust::style::Attributes;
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
