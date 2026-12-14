//! Progress displays must stay useful inside allocated terminal cells.

use std::time::{Duration, Instant};

use rich_rust::cells::cell_len;
use rich_rust::measure::{Measurement, RichMeasure};
use rich_rust::renderables::progress::{Progress, SpinnerError};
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

// Independently extracted from Python Rich 13.9.4 rich/_spinners.py, source blob
// d0bb1fe751677f0ee83fc6bb876ed72443fdcde7. Each row records the upstream interval,
// frame count, and FNV-1a digest of the UTF-8 frames, each followed by byte 0xff.
// A non-UTF-8 separator makes frame boundaries part of the reference fingerprint.
const RICH_SPINNER_REFERENCE: &[(&str, u64, u64, u64)] = &[
    ("aesthetic", 80, 8, 0xf80d_d630_db59_31d0),
    ("arc", 100, 6, 0x055a_53a2_c10c_500c),
    ("arrow", 100, 8, 0x32c8_42bb_e62e_f00d),
    ("arrow2", 80, 8, 0x27d5_8e8e_cc95_d6fe),
    ("arrow3", 120, 6, 0x4bf4_315e_444f_3c50),
    ("balloon", 140, 7, 0x8b55_ca9a_4d5b_df48),
    ("balloon2", 120, 7, 0xeea4_8252_3aed_b5e2),
    ("betaWave", 80, 7, 0x8c9d_d0fc_e3eb_a49c),
    ("bounce", 120, 4, 0x7f47_5e54_3481_4f08),
    ("bouncingBall", 80, 10, 0xe01f_0f54_1484_9251),
    ("bouncingBar", 80, 15, 0xff0e_d0b7_d062_8300),
    ("boxBounce", 120, 4, 0x47e1_c92e_4b82_62e1),
    ("boxBounce2", 100, 4, 0xfcb4_e3e1_ef4c_3ed5),
    ("christmas", 400, 2, 0xe642_2817_c3dc_58e9),
    ("circle", 120, 3, 0xd255_d768_df96_4ec0),
    ("circleHalves", 50, 4, 0x6178_5388_4ff7_d345),
    ("circleQuarters", 120, 4, 0x2d9d_72b9_905e_291d),
    ("clock", 100, 12, 0xdc8e_66e4_e553_e7d9),
    ("dots", 80, 10, 0x17bc_d37b_c3b5_079b),
    ("dots10", 80, 7, 0xc73b_2f07_7aa5_01ae),
    ("dots11", 100, 8, 0xdb31_f091_2220_34ab),
    ("dots12", 80, 56, 0xda5b_b891_a0e8_ae41),
    ("dots2", 80, 8, 0xb8ed_3ae4_43a4_35cb),
    ("dots3", 80, 10, 0x16b4_9039_bbf9_6721),
    ("dots4", 80, 14, 0x3b02_59c1_f6e3_5f2d),
    ("dots5", 80, 17, 0x6006_0036_547e_dd24),
    ("dots6", 80, 24, 0x776c_b6c0_a0e5_772d),
    ("dots7", 80, 24, 0x9fd8_bfc6_cd93_1b7d),
    ("dots8", 80, 29, 0x6166_f316_4bd2_ebbf),
    ("dots8Bit", 80, 256, 0x481b_f337_2a69_db65),
    ("dots9", 80, 8, 0xbfcc_56f2_d3d8_dd87),
    ("dqpb", 100, 4, 0xdb97_5211_e487_f9c6),
    ("earth", 180, 3, 0x2881_80f8_0cab_f955),
    ("flip", 70, 12, 0x9f10_39ff_df6a_042a),
    ("grenade", 80, 14, 0xa92e_a24f_40d8_c999),
    ("growHorizontal", 120, 12, 0xad5f_2f65_6eab_502b),
    ("growVertical", 120, 10, 0xe7e6_7a49_27b5_a807),
    ("hamburger", 100, 3, 0x2643_4175_15ad_b7dd),
    ("hearts", 100, 5, 0xfd37_c438_34d3_7629),
    ("layer", 150, 3, 0x22d7_0611_ff06_c7f0),
    ("line", 130, 4, 0x419d_0268_e399_850b),
    ("line2", 100, 6, 0x2f6c_19e8_dd9d_bb77),
    ("material", 17, 92, 0xebc7_e3ae_0b02_4cbe),
    ("monkey", 300, 4, 0x8173_550f_41bd_daf0),
    ("moon", 80, 8, 0xbba9_04d3_726e_931d),
    ("noise", 100, 3, 0x8af8_b041_14a8_c6cc),
    ("pipe", 100, 8, 0x5e85_fc1a_7059_121d),
    ("point", 125, 5, 0x2849_b166_ad28_0ae0),
    ("pong", 80, 30, 0x2a93_17c2_19da_c0a0),
    ("runner", 140, 2, 0xb3a6_ec12_7d81_c7c3),
    ("shark", 120, 26, 0x0a10_ff75_c0a7_1f70),
    ("simpleDots", 400, 4, 0x737d_7c6a_b42e_7fd1),
    ("simpleDotsScrolling", 200, 6, 0x470e_cefe_0d26_1733),
    ("smiley", 200, 2, 0xf551_f1d3_2b63_9032),
    ("squareCorners", 180, 4, 0x927a_cd94_5d5c_322d),
    ("squish", 100, 2, 0x5f63_e659_eb6f_1f38),
    ("star", 70, 6, 0x34eb_af34_592f_9652),
    ("star2", 80, 3, 0xac82_8a11_ba0c_9f19),
    ("toggle", 250, 2, 0x7a25_1cfc_0656_a6c4),
    ("toggle10", 100, 3, 0xff70_bad8_09e1_fd2a),
    ("toggle11", 50, 2, 0x318e_b6d6_73fd_b55c),
    ("toggle12", 120, 2, 0x590a_c3ae_dd37_c5ec),
    ("toggle13", 80, 3, 0xf6a5_749c_67b0_61da),
    ("toggle2", 80, 2, 0x322f_634a_3a3e_3628),
    ("toggle3", 120, 2, 0xe1cf_4aee_b443_ed7c),
    ("toggle4", 100, 4, 0xca4d_77f6_cf3b_b2f9),
    ("toggle5", 100, 2, 0xe804_9ef5_8078_098c),
    ("toggle6", 300, 2, 0x925d_c94d_d15b_669b),
    ("toggle7", 80, 2, 0x5f14_b0b0_3abe_c76c),
    ("toggle8", 100, 2, 0x3edf_694d_f49e_2464),
    ("toggle9", 100, 2, 0x8221_6d1b_2866_6496),
    ("triangle", 50, 4, 0x3c70_d406_86f4_46e5),
    ("weather", 100, 23, 0x1e38_b2d3_b22d_e548),
];

#[test]
fn named_spinner_catalog_matches_all_upstream_frames_and_intervals() {
    assert_eq!(Spinner::names().len(), 73);
    assert_eq!(
        Spinner::names().collect::<Vec<_>>(),
        RICH_SPINNER_REFERENCE
            .iter()
            .map(|entry| entry.0)
            .collect::<Vec<_>>()
    );
    assert_eq!(Spinner::names().next_back(), Some("weather"));

    for &(name, interval, frame_count, expected_digest) in RICH_SPINNER_REFERENCE {
        let spinner: Spinner = name.parse().unwrap();
        let mut digest = 0xcbf2_9ce4_8422_2325_u64;
        for index in 0..frame_count {
            let time = Duration::from_millis(interval * index);
            let frame = spinner.frame_at(time);
            for byte in frame.bytes().chain([0xff]) {
                digest = (digest ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
            assert_eq!(
                spinner.frame_at(time + Duration::from_millis(interval) - Duration::from_nanos(1)),
                frame,
                "{name} changed before its frame boundary {index}"
            );
        }
        assert_eq!(digest, expected_digest, "{name} differs from Rich 13.9.4");
        assert_eq!(
            spinner.frame_at(Duration::from_millis(interval * frame_count)),
            spinner.current_frame(),
            "{name} must repeat at the reference period"
        );
        assert!(matches!(
            spinner.render().text,
            std::borrow::Cow::Borrowed(_)
        ));
    }
}

#[test]
fn named_spinners_report_invalid_configuration_without_changing_legacy_constructors() {
    for name in ["", "Dots", "missing", "dots "] {
        assert_eq!(
            Spinner::named(name).unwrap_err(),
            SpinnerError::UnknownName(name.to_owned())
        );
    }
    assert_eq!(
        Spinner::named("missing").unwrap_err().to_string(),
        "no spinner called \"missing\""
    );
    assert_eq!(Spinner::line().frame_at(Duration::from_millis(80)), "⎻");
    let line = Spinner::named("line").unwrap();
    assert_eq!(line.frame_at(Duration::from_millis(129)), "-");
    assert_eq!(line.frame_at(Duration::from_millis(130)), "\\");
    assert_eq!(Spinner::clock().current_frame(), "🕐");
    assert_eq!(Spinner::named("clock").unwrap().current_frame(), "🕛 ");
    assert_eq!(Spinner::moon().current_frame(), "🌑");
    assert_eq!(Spinner::named("moon").unwrap().current_frame(), "🌑 ");
    assert_eq!(Spinner::bounce().frame_at(Duration::from_millis(80)), "⠂");
    assert_eq!(
        Spinner::named("bounce")
            .unwrap()
            .frame_at(Duration::from_millis(80)),
        "⠁"
    );
}

#[test]
fn owned_spinner_frames_keep_unicode_and_segments_alive_after_drop() {
    let console = console(20);
    let style = Style::new().bold().link("https://example.test/animation");
    let (mut spinner, saved): (Spinner, Segment<'static>) = {
        let configured_frames = ["e\u{301}", "👩‍💻", "done  "];
        let spinner =
            Spinner::custom_owned(configured_frames.into_iter().map(str::to_owned).collect())
                .interval(Duration::from_millis(125))
                .style(style.clone());
        (
            spinner.clone(),
            spinner.render_at(Duration::from_millis(125)),
        )
    };
    assert_eq!(saved.text, "👩‍💻");
    assert_eq!(saved.style.as_ref(), Some(&style));
    assert!(matches!(saved.text, std::borrow::Cow::Owned(_)));
    assert_eq!(spinner.current_frame(), "e\u{301}");
    assert_eq!(
        spinner.rich_measure(&console, &console.options()),
        Measurement::exact(6)
    );
    assert_eq!(spinner.next_frame(), "e\u{301}");
    assert_eq!(spinner.next_frame(), "👩‍💻");
    assert_eq!(spinner.frame_at(Duration::ZERO), "done  ");
    let saved = spinner.render();
    drop(spinner);
    assert_eq!(saved.text, "done  ");
    assert_eq!(saved.style, Some(style));
    assert_eq!(
        Spinner::custom_owned(Vec::new()).frame_at(Duration::MAX),
        " "
    );
}

#[test]
fn named_and_owned_spinners_compose_with_progress_columns_and_wide_frames() {
    let console = console(20);
    let arrow = Spinner::named("arrow2").unwrap().speed(0.0);
    assert_eq!(arrow.current_frame(), "⬆️ ");
    // Cell measurement sums scalar widths: arrow (1), VS16 (0), space (1).
    assert_eq!(
        arrow.rich_measure(&console, &console.options()),
        Measurement::exact(2)
    );
    let panel = Panel::default().expand(false).with_measurable(arrow);
    let output = console.export_renderable_text(&panel);
    assert!(output.contains("⬆️ "));
    assert!(output.lines().all(|line| cell_len(line) <= 20));

    let progress = Progress::new(console.shared());
    let id = progress.add_task("work", None);
    let mut task = progress.task(id).unwrap();
    task.elapsed = Some(Duration::from_millis(600));
    for spinner in [
        Spinner::named("simpleDotsScrolling").unwrap(),
        Spinner::custom_owned(vec!["done".to_owned(), " ..".to_owned()])
            .interval(Duration::from_millis(600)),
    ] {
        let column = SpinnerColumn::new(spinner).finished_text("complete");
        let TableEntry::Text(cell) = column.render(&task) else {
            panic!("spinner column must contain text");
        };
        assert_eq!(cell.content.plain(), " ..");
        task.finished = true;
        let TableEntry::Text(cell) = column.render(&task) else {
            panic!("completed spinner column must contain text");
        };
        assert_eq!(cell.content.plain(), "complete");
        task.finished = false;
    }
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
fn progress_labels_skip_hidden_tab_runs_in_default_and_configured_displays() {
    use std::sync::Arc;

    use rich_rust::renderables::progress::{DescriptionColumn, TaskFieldColumn};

    let console = console(80).shared();
    let link = "https://example.com/transfer";
    let mut description =
        Text::styled("界e\u{301}\tHIDDEN\r\nTAIL", Style::new().bold().link(link));
    description.tab_size = usize::MAX;
    description.stylize(0, 1, Style::new().underline());
    let mut bar = ProgressBar::new().description(description.clone());
    bar.set_progress(0.5);
    let progress = Progress::new(console.clone());
    let task = progress.add_task(description.clone(), Some(100));
    progress.update(task, 50).unwrap();

    for width in [0, 1, 2, 3, 4, 8, 16, 32, 80] {
        let options = console.options().update_width(width).update_height(1);
        for segments in [
            bar.render(width),
            Renderable::render(&progress, &console, &options),
        ] {
            let output = plain(&segments);
            if width == 0 {
                assert_eq!(output, "");
                continue;
            }
            assert_single_bounded_row(&output, width);
            assert!(!output.contains("HIDDEN"));
            assert!(!output.contains("TAIL"));
            if width >= 4 {
                assert!(output.contains("50%"), "width={width}: {output:?}");
            }
            for segment in segments
                .iter()
                .filter(|segment| segment.text.contains('界'))
            {
                let style = segment.style.as_ref().unwrap();
                assert!(
                    style
                        .attributes
                        .contains(Attributes::BOLD | Attributes::UNDERLINE)
                );
                assert_eq!(style.link.as_deref(), Some(link));
            }
        }
    }

    // Configured columns use Table's existing bounded text path. Both task
    // descriptions and fields must remain safe when replacing default rows.
    progress.set_field(task, "file", description).unwrap();
    progress.set_columns(vec![
        Arc::new(DescriptionColumn),
        Arc::new(TaskFieldColumn::new("file")),
    ]);
    for width in [1, 8, 32, 80] {
        let options = console.options().update_width(width).update_height(1);
        let output = plain(&Renderable::render(&progress, &console, &options));
        assert_single_bounded_row(&output, width);
        assert!(!output.contains("HIDDEN"));
        assert!(!output.contains("TAIL"));
    }

    progress.reset_columns();
    let panel = Panel::default().with_renderable(progress);
    let output = console.export_renderable_text(&panel);
    assert!(output.contains("50%"));
    assert!(output.lines().all(|line| cell_len(line) <= 80));
    assert!(!output.contains("HIDDEN"));
}

#[test]
fn bounded_progress_labels_retain_exact_styled_normalization_across_resizes() {
    let base = Style::new()
        .color_str("red")
        .unwrap()
        .link("https://example.com/source");
    let first = Style::new().underline();
    let middle = Style::new().italic();
    let last = Style::new().bold().link("https://example.com/last");
    let mut source = Text::styled("界e\u{301}\t中\r\nZ\tQ", base.clone());
    source.tab_size = 4;
    source.stylize(0, 1, first.clone());
    source.stylize(3, 5, middle.clone());
    source.stylize(8, 10, last.clone());

    // The first tab starts at cell 3 and the second at cell 8. CRLF contributes
    // one plain space; explicit source spans map to the expanded positions.
    let mut expanded = Text::styled("界e\u{301} 中 Z    Q", base);
    expanded.stylize(0, 1, first);
    expanded.stylize(3, 5, middle);
    expanded.stylize(7, 12, last);

    let mut source_bar = ProgressBar::new().description(source.clone());
    let mut expanded_bar = ProgressBar::new().description(expanded.clone());
    source_bar.set_progress(0.5);
    expanded_bar.set_progress(0.5);
    let console = console(80).shared();
    let source_progress = Progress::new(console.clone());
    let expanded_progress = Progress::new(console.clone());
    let source_task = source_progress.add_task(source, Some(100));
    let expanded_task = expanded_progress.add_task(expanded, Some(100));
    source_progress.update(source_task, 50).unwrap();
    expanded_progress.update(expanded_task, 50).unwrap();

    let styled_characters = |segments: &[Segment<'_>]| {
        segments
            .iter()
            .flat_map(|segment| {
                segment
                    .text
                    .chars()
                    .map(move |character| (character, segment.style.clone()))
            })
            .collect::<Vec<_>>()
    };
    for width in [80, 1, 2, 3, 4, 8, 12, 32, 80] {
        assert_eq!(
            styled_characters(&source_bar.render(width)),
            styled_characters(&expanded_bar.render(width)),
            "standalone width={width}"
        );
        let options = console.options().update_width(width).update_height(1);
        assert_eq!(
            styled_characters(&Renderable::render(&source_progress, &console, &options)),
            styled_characters(&Renderable::render(&expanded_progress, &console, &options)),
            "shared width={width}"
        );
    }
}

#[test]
fn finished_progress_messages_use_active_console_tab_stops() {
    let mut bar = ProgressBar::new().finished_message("界\tDone");
    bar.finish();
    assert_eq!(bar.render_plain(80), "✓ 界      Done\n");
    for (tab_size, expected) in [(4, "✓ 界  Done\n"), (0, "✓ 界 Done\n")] {
        let console = Console::builder()
            .force_terminal(false)
            .width(80)
            .tab_size(tab_size)
            .file(Box::new(std::io::sink()))
            .build();
        assert_eq!(console.export_renderable_text(&bar), expected);
    }
    let console = Console::builder()
        .force_terminal(false)
        .width(12)
        .tab_size(usize::MAX)
        .file(Box::new(std::io::sink()))
        .build();
    let output = console.export_renderable_text(&bar);
    assert_single_bounded_row(&output, 12);
    assert!(output.starts_with("✓ 界"));
    assert!(output.ends_with("...\n"));
    assert!(!output.contains("Done"));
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
fn zero_totals_complete_empty_bars_and_downloads_without_an_update() {
    for mut bar in [
        ProgressBar::with_total(0),
        ProgressBar::for_download(0),
        ProgressBar::new().total_bytes(0),
    ] {
        assert!(bar.is_finished());
        assert_eq!(bar.progress(), 1.0);
        assert_eq!(bar.eta(), None);
        assert!(bar.render_plain(80).contains("100%"));
        bar.update(0);
        assert!(bar.is_finished());
        bar.advance(1);
        assert!(bar.is_finished());
        assert_eq!(bar.progress(), 1.0);
        bar = bar.finished_message("Nothing to transfer");
        assert_eq!(bar.render_plain(80), "✓ Nothing to transfer\n");
    }

    let progress = Progress::new(console(80).shared());
    let task = progress.add_task("Empty", Some(0));
    let snapshot = progress.task(task).unwrap();
    assert!(snapshot.finished);
    assert_eq!(snapshot.completed, 0);
    assert_eq!(snapshot.percentage(), 100.0);
}

#[test]
fn changing_download_totals_reconciles_completion_without_losing_counts() {
    let mut bar = ProgressBar::for_download(100).finished_message("Finished");
    bar.update_bytes(100);
    assert!(bar.is_finished());
    for (total, fraction, finished) in [
        (200, 0.5, false),
        (50, 1.0, true),
        (0, 1.0, true),
        (400, 0.25, false),
    ] {
        bar = bar.total_bytes(total);
        assert_eq!(bar.total_bytes_value(), Some(total));
        assert_eq!(bar.transferred_bytes(), 100);
        assert_eq!(bar.progress(), fraction);
        assert_eq!(bar.is_finished(), finished);
        assert_eq!(bar.render_plain(80).contains("Finished"), finished);
    }

    // Generic count updates and byte-specific updates describe the same work
    // once a byte total is configured, including subsequent advances.
    bar.update(40);
    assert_eq!(bar.transferred_bytes(), 40);
    assert_eq!(bar.progress(), 0.1);
    bar.advance_bytes(10);
    assert_eq!(bar.transferred_bytes(), 50);
    assert_eq!(bar.progress(), 0.125);
    bar.advance(50);
    assert_eq!(bar.transferred_bytes(), 100);
    assert_eq!(bar.progress(), 0.25);
    assert!(bar.render_plain(100).contains("100 bytes/400 bytes"));

    let mut late_total = ProgressBar::new();
    late_total.update_bytes(25);
    late_total = late_total.total_bytes(100);
    assert_eq!(late_total.transferred_bytes(), 25);
    assert_eq!(late_total.progress(), 0.25);

    let mut converted = ProgressBar::with_total(200);
    converted.update(50);
    converted = converted.total_bytes(100);
    assert_eq!(converted.transferred_bytes(), 50);
    assert_eq!(converted.progress(), 0.5);

    let mut count_total = ProgressBar::with_total(100);
    count_total.update_bytes(25);
    assert_eq!(count_total.transferred_bytes(), 25);
    assert_eq!(count_total.progress(), 0.25);
    count_total.advance(5);
    count_total.advance_bytes(5);
    assert_eq!(count_total.transferred_bytes(), 35);
    assert_eq!(count_total.progress(), 0.35);
    count_total = count_total.total_bytes(200);
    assert_eq!(count_total.transferred_bytes(), 35);
    assert_eq!(count_total.progress(), 0.175);

    // Exact integer completion survives a denominator change near u64::MAX.
    converted.update_bytes(u64::MAX - 1);
    converted = converted.total_bytes(u64::MAX);
    assert_eq!(converted.transferred_bytes(), u64::MAX - 1);
    assert!(!converted.is_finished());
    assert!(converted.progress() < 1.0);
    converted.advance(1);
    assert_eq!(converted.transferred_bytes(), u64::MAX);
    assert!(converted.is_finished());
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
