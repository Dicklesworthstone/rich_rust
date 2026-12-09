//! Shared dashboards retain one live tree while rendering immutable snapshots.

use std::io::{self, Write};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::thread;
use std::time::Duration;

use rich_rust::measure::{Measurement, RichMeasure};
use rich_rust::prelude::*;
use rich_rust::renderables::Renderable;

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>, Arc<AtomicUsize>);

impl Buffer {
    fn take(&self) -> String {
        String::from_utf8(std::mem::take(&mut *self.0.lock().unwrap())).unwrap()
    }
}

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.1.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn plain(renderable: &impl Renderable, console: &Console, width: usize, height: usize) -> String {
    renderable
        .render(console, &console.options().update_dimensions(width, height))
        .iter()
        .filter(|segment| !segment.is_control())
        .map(|segment| segment.text.as_ref())
        .collect()
}

fn completes(work: impl FnOnce() + Send + 'static) {
    let (done, wait) = mpsc::channel();
    let worker = thread::spawn(move || {
        work();
        done.send(()).unwrap();
    });
    wait.recv_timeout(Duration::from_secs(10))
        .expect("a shared layout callback or destructor deadlocked");
    worker.join().unwrap();
}

#[test]
fn region_map_tracks_rendered_cells_after_resize_and_visibility_edits() {
    let console = Console::new();
    let mut right = Layout::from_renderable("R").name("right");
    right.split_column(vec![
        Layout::from_renderable("T").name("top").size(1),
        Layout::from_renderable("B").name("bottom"),
    ]);
    let mut root = Layout::new();
    root.split_row(vec![
        Layout::from_renderable("L").name("left").size(3),
        right,
    ]);
    let dashboard = root.shared();
    let original = dashboard.region_map(10, 4);
    assert_eq!(original.get("bottom"), Some(Region::new(3, 1, 7, 3)));
    assert_eq!(original.get("right"), Some(Region::new(3, 0, 7, 4)));

    for (width, height) in [(10, 4), (5, 2), (2, 1)] {
        let map = dashboard.region_map(width, height);
        let output = plain(&dashboard, &console, width, height);
        let lines: Vec<_> = output.lines().collect();
        for pane in map.regions().iter().filter(|pane| pane.is_leaf) {
            let r = pane.region;
            if r.width == 0 || r.height == 0 {
                continue;
            }
            let expected = match pane.name.as_deref().unwrap() {
                "left" => b'L',
                "top" => b'T',
                "bottom" => b'B',
                name => panic!("unexpected pane {name}"),
            };
            assert_eq!(lines[r.y].as_bytes()[r.x], expected);
            for x in r.x..r.x + r.width {
                for y in r.y..r.y + r.height {
                    assert_eq!(map.leaf_at(x, y), Some(pane));
                }
            }
        }
        assert!(map.leaf_at(width, 0).is_none());
        assert!(map.leaf_at(0, height).is_none());
    }

    dashboard.set_visible("top", false).unwrap();
    dashboard.set_visible("bottom", false).unwrap();
    let hidden = dashboard.region_map(10, 4);
    assert!(hidden.get("top").is_none());
    assert_eq!(hidden.leaf_at(3, 0).unwrap().name.as_deref(), Some("right"));
    assert_eq!(
        plain(&dashboard, &console, 10, 4).lines().next(),
        Some("L  R      ")
    );
    assert_eq!(original.leaf_at(3, 0).unwrap().name.as_deref(), Some("top"));
}

#[test]
fn region_map_never_renders_and_distinguishes_unnamed_and_unallocated_cells() {
    struct NoRender;
    impl Renderable for NoRender {
        fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
            panic!("geometry must not render a child");
        }
    }
    let mut root = Layout::new().name("root");
    root.split_row(vec![
        Layout::from_renderable(NoRender).name("same").size(1),
        Layout::from_renderable(NoRender).name("same").size(2),
        Layout::from_renderable(NoRender).size(1),
    ]);
    let map = root.region_map(8, 2);
    assert_eq!(map.get("same"), Some(Region::new(0, 0, 1, 2)));
    assert_eq!(map.leaf_at(2, 1).unwrap().region, Region::new(1, 0, 2, 2));
    assert_eq!(map.leaf_at(3, 1).unwrap().name, None);
    assert!(map.leaf_at(4, 1).is_none());
    assert!(root.region_map(0, 2).leaf_at(0, 0).is_none());
    assert!(root.region_map(8, 0).leaf_at(0, 0).is_none());
    assert!(root.visible(false).region_map(8, 2).regions().is_empty());
}

#[test]
fn nested_splits_preserve_styled_rows_and_fill_unused_fixed_space() {
    let console = Console::new();
    let link = Style::new().bold().link("https://example.org/");
    let mut row = Layout::new().size(3);
    row.split_row(vec![
        Layout::from_renderable(Text::styled("界x\n\ny", link.clone())).size(3),
        Layout::from_renderable(Text::new("A\nB")).size(1),
    ]);
    let mut root = Layout::new();
    root.split_column(vec![row, Layout::from_renderable("last").size(1)]);

    let options = console.options().update_dimensions(6, 5);
    let rows = |options: &ConsoleOptions| {
        let output = root.render(&console, options);
        let lines = rich_rust::segment::split_lines(output.into_iter());
        lines
            .into_iter()
            .map(|line| {
                for segment in &line {
                    if segment.text.contains('界') || segment.text.contains('y') {
                        assert_eq!(segment.style.as_ref(), Some(&link));
                    }
                }
                line.into_iter()
                    .map(|s| s.text.into_owned())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        rows(&options),
        ["界xA  ", "   B  ", "y     ", "last  ", "      "]
    );
    // A truncated Layout emits a newline after its last visible row.
    assert_eq!(
        rows(&options.update_height_limit(2)),
        ["界xA  ", "   B  ", ""]
    );
}

#[test]
fn shared_dashboard_updates_live_content_geometry_and_individual_panes() {
    let buffer = Buffer::default();
    let console = Console::builder()
        .width(8)
        .height(2)
        .force_terminal(true)
        .no_color()
        .file(Box::new(buffer.clone()))
        .build()
        .shared();
    let mut root = Layout::new().name("dashboard");
    root.split_row(vec![
        Layout::from_renderable(Text::new("L")).name("left").size(3),
        Layout::from_renderable(Text::new("old")).name("right"),
    ]);
    let dashboard = root.shared();
    let live = Live::with_options(
        console.clone(),
        LiveOptions {
            screen: true,
            auto_refresh: false,
            redirect_stdout: false,
            redirect_stderr: false,
            ..LiveOptions::default()
        },
    )
    .renderable(dashboard.clone());
    live.start(true).unwrap();
    assert!(buffer.take().ends_with("\x1b[HL  old  \n        "));

    dashboard
        .update(
            "right",
            Text::styled("界X", Style::new().bold().link("https://example.com")),
        )
        .unwrap();
    assert_eq!(
        dashboard.refresh_screen(&console, "right").unwrap(),
        Region::new(3, 0, 5, 2)
    );
    assert_eq!(buffer.take(), "\x1b[1;4H界X  \x1b[2;4H     ");
    let segments = dashboard.render(&console, &console.options());
    assert!(segments.iter().any(|segment| {
        segment.text == "界X"
            && segment
                .style
                .as_ref()
                .and_then(|style| style.link.as_deref())
                == Some("https://example.com")
    }));

    dashboard.set_visible("left", false).unwrap();
    live.refresh().unwrap();
    assert_eq!(buffer.take(), "\x1b[H界X     \n        ");
    dashboard.set_visible("left", true).unwrap();
    dashboard.set_size("left", Some(4)).unwrap();
    live.refresh().unwrap();
    assert_eq!(buffer.take(), "\x1b[HL   界X \n        ");
    live.stop().unwrap();
    assert!(buffer.take().ends_with("\x1b[?1049l"));
}

#[test]
fn snapshots_retain_content_and_geometry_across_resize_and_structural_updates() {
    let console = Console::builder().width(8).height(1).build();
    let mut root = Layout::from_renderable(Text::new("fallback")).name("root");
    root.split_row(vec![
        Layout::from_renderable(Text::new("aa")).name("a"),
        Layout::from_renderable(Text::new("bb")).name("b"),
    ]);
    let dashboard = SharedLayout::from(root);
    let original = dashboard.snapshot();
    dashboard.set_size("a", Some(2)).unwrap();
    dashboard.set_minimum_size("a", 0).unwrap();
    dashboard.set_ratio("a", 3).unwrap();
    dashboard.set_size("a", None).unwrap();
    dashboard.update("b", Text::new("z")).unwrap();
    assert_eq!(plain(&original, &console, 8, 1), "aa  bb  ");
    for (width, expected) in [(8, "aa    z "), (4, "aa z"), (8, "aa    z ")] {
        assert_eq!(plain(&dashboard, &console, width, 1), expected);
        assert_eq!(
            dashboard.rich_measure(&console, &console.options().update_width(width)),
            Measurement::exact(width)
        );
    }
    dashboard.set_visible("a", false).unwrap();
    assert_eq!(plain(&dashboard, &console, 8, 1), "z       ");
    assert_eq!(
        dashboard
            .update("missing", Text::new("lost"))
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    assert_eq!(plain(&dashboard, &console, 8, 1), "z       ");

    dashboard.unsplit("root").unwrap();
    assert_eq!(plain(&dashboard, &console, 8, 1), "fallback");
    dashboard
        .split_column(
            "root",
            vec![Layout::from_renderable(Text::new("top")).name("top")],
        )
        .unwrap();
    dashboard
        .add_split(
            "root",
            vec![Layout::from_renderable(Text::new("bottom")).name("bottom")],
        )
        .unwrap();
    assert_eq!(plain(&dashboard, &console, 8, 2), "top     \nbottom  ");
    dashboard
        .split_row("root", vec![Layout::from_renderable(Text::new("only"))])
        .unwrap();
    assert_eq!(plain(&dashboard, &console, 8, 1), "only    ");
    assert_eq!(plain(&original, &console, 8, 1), "aa  bb  ");
}

#[test]
fn reentrant_renderers_update_the_next_snapshot_without_holding_the_layout_lock() {
    completes(|| {
        struct UpdateDuringRender(SharedLayout);
        impl Renderable for UpdateDuringRender {
            fn render(&self, _: &Console, options: &ConsoleOptions) -> Vec<Segment<'_>> {
                assert_eq!((options.max_width, options.height), (4, Some(1)));
                self.0.update("body", Text::new("fresh")).unwrap();
                self.0.set_size("callback", Some(6)).unwrap();
                self.0.update("callback", Text::new("done")).unwrap();
                vec![Segment::plain("run")]
            }
        }
        let console = Console::builder().width(12).height(1).build();
        let mut root = Layout::new().name("root");
        root.split_row(vec![
            Layout::new().name("callback").size(4),
            Layout::from_renderable(Text::new("old")).name("body"),
        ]);
        let shared = root.shared();
        shared
            .update("callback", UpdateDuringRender(shared.clone()))
            .unwrap();
        assert_eq!(plain(&shared, &console, 12, 1), "run old     ");
        assert_eq!(plain(&shared, &console, 12, 1), "done  fresh ");
    });
}

#[test]
fn related_panes_refresh_from_one_snapshot_and_flush_once() {
    completes(|| {
        struct UpdatePeer(SharedLayout, Arc<AtomicUsize>);
        impl Renderable for UpdatePeer {
            fn render(&self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'_>> {
                self.1.fetch_add(1, Ordering::SeqCst);
                self.0.update("right", Text::new("new")).unwrap();
                vec![Segment::plain("L")]
            }
        }
        let buffer = Buffer::default();
        let console = Console::builder()
            .width(9)
            .height(1)
            .force_terminal(true)
            .no_color()
            .file(Box::new(buffer.clone()))
            .build();
        let mut left = Layout::new().name("left").size(3);
        left.split_row(vec![Layout::new().name("inner")]);
        let mut root = Layout::new();
        root.split_row(vec![
            left,
            Layout::from_renderable("old").name("right").size(3),
            Layout::from_renderable("xxx").name("untouched"),
            Layout::new().name("hidden").visible(false),
        ]);
        let dashboard = root.shared();
        let calls = Arc::new(AtomicUsize::new(0));
        dashboard
            .update("inner", UpdatePeer(dashboard.clone(), calls.clone()))
            .unwrap();
        console.set_alt_screen(true).unwrap();
        buffer.take();
        let flushes = buffer.1.load(Ordering::SeqCst);
        for missing in ["hidden", "missing"] {
            let error = dashboard
                .refresh_screen_many(&console, &["left", missing])
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert!(
            dashboard
                .refresh_screen_many(&console, &[])
                .unwrap()
                .is_empty()
        );
        assert_eq!(buffer.1.load(Ordering::SeqCst), flushes);

        let regions = dashboard
            .refresh_screen_many(&console, &["right", "inner", "left", "right"])
            .unwrap();
        let left = Region::new(0, 0, 3, 1);
        let right = Region::new(3, 0, 3, 1);
        assert_eq!(regions, [right, left, left, right]);
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(buffer.take(), "\x1b[1;1HL  \x1b[1;4Hold");
        assert_eq!(buffer.1.load(Ordering::SeqCst), flushes + 1);
        dashboard.refresh_screen(&console, "right").unwrap();
        assert_eq!(buffer.take(), "\x1b[1;4Hnew");
    });
}

#[test]
fn resize_while_rendering_last_pane_discards_every_prepared_pane() {
    struct Resize;
    impl Renderable for Resize {
        fn render(&self, console: &Console, _: &ConsoleOptions) -> Vec<Segment<'_>> {
            console.set_width(Some(12));
            vec![Segment::plain("new")]
        }
    }
    let buffer = Buffer::default();
    let console = Console::builder()
        .width(8)
        .height(1)
        .force_terminal(true)
        .file(Box::new(buffer.clone()))
        .build();
    let mut root = Layout::new();
    root.split_row(vec![
        Layout::from_renderable("old").name("first"),
        Layout::from_renderable(Resize).name("last"),
    ]);
    console.set_alt_screen(true).unwrap();
    buffer.take();
    let error = root
        .refresh_screen_many(&console, &["first", "last"])
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
    assert!(buffer.take().is_empty());
}

#[test]
fn retired_renderables_and_rejected_arguments_drop_outside_the_layout_lock() {
    completes(|| {
        struct UpdateOnDrop {
            layout: SharedLayout,
            drops: Arc<AtomicUsize>,
        }
        impl Renderable for UpdateOnDrop {
            fn render(&self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'_>> {
                vec![Segment::plain("retired")]
            }
        }
        impl Drop for UpdateOnDrop {
            fn drop(&mut self) {
                self.layout
                    .update("observer", Text::new("dropped"))
                    .unwrap();
                self.drops.fetch_add(1, Ordering::SeqCst);
            }
        }
        for operation in 0..4 {
            let mut root = Layout::new().name("root");
            root.split_column(vec![
                Layout::new().name("observer"),
                Layout::new().name("branch"),
            ]);
            let shared = root.shared();
            let drops = Arc::new(AtomicUsize::new(0));
            let content = UpdateOnDrop {
                layout: shared.clone(),
                drops: drops.clone(),
            };
            match operation {
                0 => {
                    shared.update("branch", content).unwrap();
                    shared.update("branch", Text::new("replacement")).unwrap();
                }
                1 | 2 => {
                    shared
                        .split_column("branch", vec![Layout::from_renderable(content)])
                        .unwrap();
                    if operation == 1 {
                        shared.unsplit("branch").unwrap();
                    } else {
                        shared.split_row("branch", vec![Layout::new()]).unwrap();
                    }
                }
                _ => assert_eq!(
                    shared.update("missing", content).unwrap_err().kind(),
                    io::ErrorKind::NotFound
                ),
            }
            assert_eq!(drops.load(Ordering::SeqCst), 1);
            let console = Console::builder().width(8).height(2).build();
            assert!(plain(&shared, &console, 8, 2).starts_with("dropped "));
        }
    });
}

#[test]
fn concurrent_named_updates_keep_every_workers_changes() {
    let mut root = Layout::new().name("root");
    root.split_row(
        (0..4)
            .map(|index| Layout::new().name(format!("pane-{index}")))
            .collect(),
    );
    let shared = root.shared();
    let workers: Vec<_> = (0..4)
        .map(|index| {
            let shared = shared.clone();
            thread::spawn(move || {
                for count in 0..32 {
                    shared
                        .update(
                            &format!("pane-{index}"),
                            Text::new(format!("{index}:{count}")),
                        )
                        .unwrap();
                    shared
                        .set_ratio(&format!("pane-{index}"), index + 1)
                        .unwrap();
                }
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap();
    }
    let console = Console::builder().width(8).height(1).build();
    let snapshot = shared.snapshot();
    for index in 0..4 {
        assert_eq!(
            plain(
                snapshot.get(&format!("pane-{index}")).unwrap(),
                &console,
                8,
                1
            ),
            format!("{index}:31    ")
        );
    }
}

#[test]
fn multi_pane_edit_publishes_one_frame_and_preserves_intervening_updates() {
    completes(|| {
        let mut root = Layout::new();
        root.split_row(vec![
            Layout::from_renderable(Text::new("A")).name("left"),
            Layout::from_renderable(Text::new("B")).name("right"),
        ]);
        let shared = root.shared();
        let console = Console::builder().width(8).height(1).build();
        let frame = || plain(&shared, &console, 8, 1);
        let value = shared
            .try_edit(|draft| {
                draft["left"].set_size(Some(3));
                draft["left"].update(Text::new("C"));
                assert_eq!(frame(), "A   B   ");
                draft["right"].update(Text::new("D"));
                Ok(42)
            })
            .unwrap();
        assert_eq!(value, 42);
        assert_eq!(frame(), "C  D    ");

        let error = shared
            .try_edit(|draft| {
                draft.unsplit();
                shared.update("right", Text::new("new"))?;
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert_eq!(frame(), "C  new  ");

        let error = shared
            .try_edit(|draft| {
                draft["left"].set_visible(false);
                Err::<(), _>(io::Error::other("input unavailable"))
            })
            .unwrap_err();
        assert_eq!(error.to_string(), "input unavailable");
        assert_eq!(frame(), "C  new  ");
    });
}
