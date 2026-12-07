//! Runtime viewport overrides on shared consoles and live dashboards.

use std::io::{self, Write};
use std::sync::{
    Arc, Barrier, Mutex, OnceLock, Weak,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use std::thread;
use std::time::Duration;

use rich_rust::console::{Console, ConsoleDimensions, ConsoleOptions};
use rich_rust::live::{Live, LiveOptions};
use rich_rust::renderables::{Layout, Region, Renderable};
use rich_rust::segment::Segment;
use rich_rust::text::Text;

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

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
        Ok(())
    }
}

fn completes(work: impl FnOnce() + Send + 'static) {
    let (done, wait) = mpsc::channel();
    let worker = thread::spawn(move || {
        work();
        done.send(()).unwrap();
    });
    wait.recv_timeout(Duration::from_secs(10))
        .expect("a console resize deadlocked during rendering or writing");
    worker.join().unwrap();
}

fn screen_console(buffer: &Buffer) -> Arc<Console> {
    Console::builder()
        .width(8)
        .height(2)
        .force_terminal(true)
        .no_color()
        .file(Box::new(buffer.clone()))
        .build()
        .shared()
}

fn screen_options() -> LiveOptions {
    LiveOptions {
        screen: true,
        auto_refresh: false,
        redirect_stdout: false,
        redirect_stderr: false,
        ..LiveOptions::default()
    }
}

#[test]
fn overrides_preserve_zero_and_reset_each_axis_to_detection() {
    let detected = Console::builder().file(Box::new(io::sink())).build();
    let console = Console::builder()
        .width(0)
        .height(0)
        .file(Box::new(io::sink()))
        .build();
    let zero = ConsoleDimensions {
        width: 0,
        height: 0,
    };
    assert_eq!(console.size(), zero);
    assert_eq!(console.options().size, zero);
    assert_eq!(
        (console.options().max_width, console.options().max_height),
        (0, 0)
    );

    console.set_width(Some(7));
    assert_eq!(
        console.size(),
        ConsoleDimensions {
            width: 7,
            height: 0
        }
    );
    console.set_height(Some(3));
    console.set_width(None);
    assert_eq!(console.width(), detected.width());
    assert_eq!(console.height(), 3);

    console.set_width(Some(11));
    console.set_height(None);
    assert_eq!(console.width(), 11);
    assert_eq!(console.height(), detected.height());
    console.set_height(Some(0));
    assert_eq!(console.height(), 0);
    console.set_size(Some(zero));
    assert_eq!(console.size(), zero);
    console.set_size(None);
    assert_eq!(console.size(), detected.size());
}

#[test]
fn size_and_render_options_snapshot_one_complete_pair() {
    completes(|| {
        let sizes = [
            ConsoleDimensions {
                width: 13,
                height: 3,
            },
            ConsoleDimensions {
                width: 71,
                height: 19,
            },
        ];
        let console = Console::new().shared();
        console.set_size(Some(sizes[0]));
        let start = Arc::new(Barrier::new(2));
        let writer = {
            let console = Arc::clone(&console);
            let start = Arc::clone(&start);
            thread::spawn(move || {
                start.wait();
                for index in 0..10_000 {
                    console.set_size(Some(sizes[index % 2]));
                }
            })
        };
        start.wait();
        for _ in 0..10_000 {
            assert!(
                sizes.contains(&console.size()),
                "mixed width and height overrides"
            );
            let options = console.options();
            assert!(sizes.contains(&options.size));
            assert_eq!(options.max_width, options.size.width);
            assert_eq!(options.max_height, options.size.height);
        }
        writer.join().unwrap();
    });
}

#[test]
fn shared_live_dashboard_reflows_and_resizes_without_restarting() {
    let buffer = Buffer::default();
    let console = screen_console(&buffer);
    let dashboard = Layout::from_renderable(Text::new("abcdefgh"))
        .name("body")
        .shared();
    let live =
        Live::with_options(Arc::clone(&console), screen_options()).renderable(dashboard.clone());
    live.start(true).unwrap();
    assert!(buffer.take().ends_with("\x1b[Habcdefgh\n        "));

    let application_console = Arc::clone(&console);
    application_console.set_size(Some(ConsoleDimensions {
        width: 4,
        height: 3,
    }));
    live.refresh().unwrap();
    assert_eq!(buffer.take(), "\x1b[Habcd\nefgh\n    ");

    dashboard.update("body", Text::new("xy")).unwrap();
    assert_eq!(
        dashboard.refresh_screen(&console, "body").unwrap(),
        Region::new(0, 0, 4, 3)
    );
    assert_eq!(buffer.take(), "\x1b[1;1Hxy  \x1b[2;1H    \x1b[3;1H    ");

    application_console.set_width(Some(2));
    application_console.set_height(Some(1));
    live.refresh().unwrap();
    assert_eq!(buffer.take(), "\x1b[Hxy");
    application_console.set_size(Some(ConsoleDimensions {
        width: 8,
        height: 2,
    }));
    live.refresh().unwrap();
    assert_eq!(buffer.take(), "\x1b[Hxy      \n        ");
    live.stop().unwrap();
    assert!(buffer.take().ends_with("\x1b[?1049l"));
}

#[test]
fn live_retries_a_render_resize_and_accepts_repeated_identical_overrides() {
    struct Resize(Arc<AtomicUsize>);

    impl Renderable for Resize {
        fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
            self.0.fetch_add(1, Ordering::Relaxed);
            // The first call changes the viewport. Subsequent calls repeat
            // the same override and must not invalidate their own frame.
            console.set_size(Some(ConsoleDimensions {
                width: 4,
                height: 2,
            }));
            Renderable::render(&Text::new("abcdefgh"), console, options)
                .into_iter()
                .map(Segment::into_owned)
                .collect()
        }
    }

    completes(|| {
        let buffer = Buffer::default();
        let console = screen_console(&buffer);
        let calls = Arc::new(AtomicUsize::new(0));
        let live =
            Live::with_options(console, screen_options()).renderable(Resize(Arc::clone(&calls)));
        live.start(true).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        let first = buffer.take();
        assert!(first.ends_with("\x1b[Habcd\nefgh"), "{first:?}");
        assert!(!first.contains("abcdefgh"), "stale frame was written");
        live.refresh().unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 3);
        assert_eq!(buffer.take(), "\x1b[Habcd\nefgh");
        live.stop().unwrap();
    });
}

#[test]
fn prepared_region_paints_are_interrupted_by_resizing_even_after_restoration() {
    struct Resize {
        restore: bool,
    }

    impl Renderable for Resize {
        fn render<'a>(&'a self, console: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
            let original = console.size();
            console.set_size(Some(ConsoleDimensions {
                width: 3,
                height: 1,
            }));
            if self.restore {
                console.set_size(Some(original));
            }
            vec![Segment::plain("obsolete")]
        }
    }

    completes(|| {
        let buffer = Buffer::default();
        let console = screen_console(&buffer);
        console.set_alt_screen(true).unwrap();
        buffer.take();
        let error = console
            .update_screen(&Resize { restore: false }, None)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(buffer.take(), "");

        console.set_size(Some(ConsoleDimensions {
            width: 8,
            height: 2,
        }));
        let pane = Layout::from_renderable(Resize { restore: true }).name("pane");
        let error = pane.refresh_screen(&console, "pane").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(buffer.take(), "");
        assert_eq!(
            console.size(),
            ConsoleDimensions {
                width: 8,
                height: 2
            }
        );
        assert_eq!(
            console.update_screen(&Text::new("fresh"), None).unwrap(),
            Region::new(0, 0, 8, 2)
        );
        assert_eq!(buffer.take(), "\x1b[1;1Hfresh   \x1b[2;1H        ");
        console.set_alt_screen(false).unwrap();
    });
}

#[test]
fn writer_callback_can_resize_the_shared_console_without_losing_its_current_output() {
    struct ResizingWriter {
        console: Arc<OnceLock<Weak<Console>>>,
        armed: AtomicBool,
        buffer: Buffer,
    }

    impl Write for ResizingWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.armed.swap(false, Ordering::Relaxed) {
                let console = self.console.get().unwrap().upgrade().unwrap();
                console.set_width(Some(3));
                assert_eq!(console.width(), 3);
            }
            self.buffer.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.buffer.flush()
        }
    }

    completes(|| {
        let buffer = Buffer::default();
        let target = Arc::new(OnceLock::new());
        let console = Console::builder()
            .width(8)
            .height(4)
            .no_color()
            .file(Box::new(ResizingWriter {
                console: Arc::clone(&target),
                armed: AtomicBool::new(true),
                buffer: buffer.clone(),
            }))
            .build()
            .shared();
        target.set(Arc::downgrade(&console)).unwrap();
        console.print_text(&Text::new("abcdefgh"));
        assert_eq!(buffer.take(), "abcdefgh\n");
        console.print_text(&Text::new("abcdefgh"));
        assert_eq!(buffer.take(), "abc\ndef\ngh\n");
        assert_eq!(
            console.size(),
            ConsoleDimensions {
                width: 3,
                height: 4
            }
        );
    });
}
