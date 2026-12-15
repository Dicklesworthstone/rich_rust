use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rich_rust::color::Color;
use rich_rust::console::Console;
use rich_rust::measure::RichMeasure;
use rich_rust::renderables::{
    Column, Layout, Panel, Pretty, Renderable, SharedLayout, Table, TableEntry,
};
use rich_rust::repr::{ReprFormatter, RichPretty, RichRepr};
use rich_rust::theme::Theme;

struct Counted {
    value: usize,
    calls: Arc<AtomicUsize>,
}

impl RichRepr for Counted {
    fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
        self.calls.fetch_add(1, Ordering::SeqCst);
        formatter.debug(&self.value)
    }
}

impl PartialEq for Counted {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}

#[test]
fn structured_repr_formats_only_retained_collection_entries() {
    let calls = Arc::new(AtomicUsize::new(0));
    let values: Vec<_> = (101..106)
        .map(|value| Counted {
            value,
            calls: Arc::clone(&calls),
        })
        .collect();
    let console = Console::builder().width(80).highlight(false).build();
    let pretty = RichPretty::new(&values).max_length(2);
    let output = console.export_renderable_text(&pretty);

    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(output.contains("101"));
    assert!(output.contains("102"));
    assert!(!output.contains("103"));
    assert!(!output.contains("104"));
    assert!(!output.contains("105"));
    assert!(output.contains("..."));

    calls.store(0, Ordering::SeqCst);
    let _measurement = pretty.rich_measure(&console, &console.options());
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn structured_repr_omits_default_fields_without_formatting_them() {
    struct Settings {
        visible: Counted,
        defaulted: Counted,
    }

    impl RichRepr for Settings {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            formatter
                .record("Settings")
                .field("visible", &self.visible)
                .field_with_default("defaulted", &self.defaulted, &self.defaulted)
                .finish()
        }
    }

    let visible_calls = Arc::new(AtomicUsize::new(0));
    let hidden_calls = Arc::new(AtomicUsize::new(0));
    let settings = Settings {
        visible: Counted {
            value: 42,
            calls: Arc::clone(&visible_calls),
        },
        defaulted: Counted {
            value: 999,
            calls: Arc::clone(&hidden_calls),
        },
    };
    let console = Console::builder().width(80).highlight(false).build();
    let output = console.export_renderable_text(&Pretty::from_repr(&settings));

    assert!(output.contains("Settings"));
    assert!(output.contains("visible"));
    assert!(output.contains("42"));
    assert!(!output.contains("defaulted"));
    assert!(!output.contains("999"));
    assert_eq!(visible_calls.load(Ordering::SeqCst), 1);
    assert_eq!(hidden_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn structured_repr_zero_viewports_skip_user_callbacks() {
    let calls = Arc::new(AtomicUsize::new(0));
    let value = Counted {
        value: 42,
        calls: Arc::clone(&calls),
    };
    let console = Console::builder().width(80).build();
    let pretty = RichPretty::new(&value);

    for options in [
        console.options().update_width(0),
        console.options().update_height(0),
        console.options().update_dimensions(0, 0),
    ] {
        assert!(Renderable::render(&pretty, &console, &options).is_empty());
    }
    let measurement = pretty.rich_measure(&console, &console.options().update_width(0));
    assert_eq!(measurement.maximum, 0);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn structured_repr_cycles_and_branching_obey_callback_limits() {
    struct Recursive {
        calls: AtomicUsize,
    }

    impl RichRepr for Recursive {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            self.calls.fetch_add(1, Ordering::SeqCst);
            formatter.record("Recursive").field("again", self).finish()
        }
    }

    struct Branch<'a> {
        calls: &'a AtomicUsize,
        depth: usize,
    }

    impl RichRepr for Branch<'_> {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.depth == 0 {
                return formatter.debug(&0);
            }
            let child = Self {
                calls: self.calls,
                depth: self.depth - 1,
            };
            formatter
                .record("Branch")
                .field("left", &child)
                .field("right", &child)
                .finish()
        }
    }

    let console = Console::builder().width(100).highlight(false).build();
    let recursive = Recursive {
        calls: AtomicUsize::new(0),
    };
    let output = console.export_renderable_text(&RichPretty::new(&recursive));
    assert_eq!(recursive.calls.load(Ordering::SeqCst), 1);
    assert!(output.len() < 1_000);

    let calls = AtomicUsize::new(0);
    let branching = Branch {
        calls: &calls,
        depth: 30,
    };
    let output = console.export_renderable_text(
        &RichPretty::new(&branching)
            .max_depth(usize::MAX)
            .max_length(usize::MAX)
            .max_nodes(5),
    );
    assert!((1..=5).contains(&calls.load(Ordering::SeqCst)));
    assert!(output.len() < 2_000);
}

#[test]
fn structured_repr_distinguishes_a_value_from_its_first_field() {
    #[repr(transparent)]
    struct Envelope(Counted);

    impl RichRepr for Envelope {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            formatter
                .record("Envelope")
                .field("value", &self.0)
                .finish()
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let envelope = Envelope(Counted {
        value: 456,
        calls: Arc::clone(&calls),
    });
    let console = Console::builder().width(80).highlight(false).build();
    let output = console.export_renderable_text(&RichPretty::new(&envelope));

    assert!(output.contains("456"));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn structured_repr_composes_borrowed_trait_objects_under_active_themes() {
    struct Borrowed<'a> {
        name: &'a str,
    }

    impl RichRepr for Borrowed<'_> {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            formatter
                .record("Borrowed")
                .field("name", &self.name)
                .finish()
        }
    }

    let name = String::from("borrowed 界");
    let value = Borrowed { name: &name };
    let erased: &(dyn RichRepr + Send + Sync) = &value;
    let pretty = Pretty::from_repr(erased);
    let panel = Panel::default().expand(false).with_measurable(&pretty);
    let mut table = Table::new().with_column(Column::new("Value"));
    table.add_row_cells([TableEntry::measurable(&pretty)]);
    let console = Console::builder().width(60).highlight(false).build();

    for renderable in [&panel as &dyn Renderable, &table as &dyn Renderable] {
        let output = console.export_renderable_text(renderable);
        assert!(output.contains("Borrowed"));
        assert!(output.contains("borrowed 界"));
    }

    for color in ["red", "green"] {
        let theme = Theme::from_style_definitions([("pretty", color)], true).unwrap();
        let _guard = console.use_theme(theme, true);
        let expected = Color::parse(color).unwrap();
        let segments = Renderable::render(&pretty, &console, &console.options());
        assert!(segments.iter().any(|segment| {
            !segment.text.is_empty()
                && segment
                    .style
                    .as_ref()
                    .is_some_and(|style| style.color.as_ref() == Some(&expected))
        }));
    }
}

#[test]
fn structured_repr_shared_values_stay_live_inside_layouts() {
    struct Current {
        value: AtomicUsize,
    }

    impl RichRepr for Current {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            formatter
                .record("Current")
                .field("value", &self.value.load(Ordering::SeqCst))
                .finish()
        }
    }

    fn assert_send_sync(_: &(impl Send + Sync)) {}

    let value = Arc::new(Current {
        value: AtomicUsize::new(1001),
    });
    let layout = SharedLayout::new(Layout::from_renderable(RichPretty::shared(Arc::clone(
        &value,
    ))));
    assert_send_sync(&layout);
    let console = Console::builder()
        .width(40)
        .height(5)
        .highlight(false)
        .build();
    assert!(console.export_renderable_text(&layout).contains("1001"));

    value.value.store(2002, Ordering::SeqCst);
    let output = console.export_renderable_text(&layout);
    assert!(output.contains("2002"));
    assert!(!output.contains("1001"));

    let owned = RichPretty::owned(Current {
        value: AtomicUsize::new(3003),
    });
    assert_send_sync(&owned);
    assert!(console.export_renderable_text(&owned).contains("3003"));
}

#[test]
fn structured_inspect_uses_native_field_names_without_debug_parsing() {
    struct NativeRecord {
        calls: AtomicUsize,
    }

    impl RichRepr for NativeRecord {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            self.calls.fetch_add(1, Ordering::SeqCst);
            formatter
                .record("Opaque")
                .field("a: b, c", &"exact field value")
                .field("second", &73)
                .finish()
        }
    }

    let value = NativeRecord {
        calls: AtomicUsize::new(0),
    };
    let console = Console::builder().width(100).highlight(false).build();
    let inspect = rich_rust::renderables::Inspect::from_repr(&value).show_type(false);
    let output = console.export_renderable_text(&inspect);

    assert_eq!(value.calls.load(Ordering::SeqCst), 1);
    assert!(output.contains("Field"));
    assert!(output.contains("Value"));
    assert!(output.contains("a: b, c"));
    assert!(output.contains("exact field value"));
    assert!(output.contains("second"));
    assert!(output.contains("73"));
}

#[test]
fn structured_inspect_collapses_children_before_visiting_nested_values() {
    struct Record {
        values: Vec<Counted>,
    }

    impl RichRepr for Record {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            formatter
                .record("Record")
                .field("values", &self.values)
                .finish()
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let value = Record {
        values: (901..904)
            .map(|value| Counted {
                value,
                calls: Arc::clone(&calls),
            })
            .collect(),
    };
    let console = Console::builder().width(80).highlight(false).build();
    let collapsed = rich_rust::repr::RichInspect::new(&value).show_type(false);
    let output = console.export_renderable_text(&collapsed);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(output.contains("values"));
    assert!(output.contains("[...]"));
    assert!(!output.contains("901"));

    let expanded = rich_rust::repr::RichInspect::new(&value)
        .show_type(false)
        .expand_fields(true)
        .max_length(2);
    let output = console.export_renderable_text(&expanded);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert!(output.contains("901"));
    assert!(output.contains("902"));
    assert!(!output.contains("903"));
    assert!(output.contains("..."));
}

#[test]
fn structured_inspect_limits_fields_and_omits_defaults_before_callbacks() {
    struct Record {
        defaulted: Counted,
        first: Counted,
        last: Counted,
    }

    impl RichRepr for Record {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            formatter
                .record("Record")
                .field_with_default("defaulted", &self.defaulted, &self.defaulted)
                .field("first", &self.first)
                .field("last", &self.last)
                .finish()
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let value = Record {
        defaulted: Counted {
            value: 111,
            calls: Arc::clone(&calls),
        },
        first: Counted {
            value: 222,
            calls: Arc::clone(&calls),
        },
        last: Counted {
            value: 333,
            calls: Arc::clone(&calls),
        },
    };
    let console = Console::builder().width(80).highlight(false).build();
    let inspect = rich_rust::repr::RichInspect::new(&value)
        .show_type(false)
        .max_length(1);
    let output = console.export_renderable_text(&inspect);

    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(output.contains("first"));
    assert!(output.contains("222"));
    assert!(!output.contains("defaulted"));
    assert!(!output.contains("last"));
    assert!(!output.contains("111"));
    assert!(!output.contains("333"));
    assert!(output.contains("..."));
}

#[test]
fn structured_inspect_discards_fields_from_failed_callbacks() {
    struct FailingRecord;

    impl RichRepr for FailingRecord {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            formatter
                .record("FailingRecord")
                .field("stale_field", &"LEAKED_VALUE")
                .finish()?;
            Err(fmt::Error)
        }
    }

    let console = Console::builder().width(80).highlight(false).build();
    let inspect = rich_rust::repr::RichInspect::new(&FailingRecord).show_type(false);
    let output = console.export_renderable_text(&inspect);

    assert!(output.contains("<repr error>"));
    assert!(!output.contains("stale_field"));
    assert!(!output.contains("LEAKED_VALUE"));
}

#[test]
fn structured_inspect_honors_type_only_and_empty_viewports_without_callbacks() {
    struct Native;

    impl RichRepr for Native {
        fn rich_repr(&self, _: &mut ReprFormatter<'_>) -> fmt::Result {
            panic!("the body must not be collected outside its viewport");
        }

        fn rich_type_name(&self) -> &'static str {
            "Native"
        }
    }

    let console = Console::builder().width(80).highlight(false).build();
    let inspect = rich_rust::repr::RichInspect::new(&Native);

    for options in [
        console.options().update_width(0),
        console.options().update_height(0),
        console.options().update_dimensions(0, 0),
    ] {
        assert!(Renderable::render(&inspect, &console, &options).is_empty());
    }

    let options = console.options().update_height(1);
    let output: String = Renderable::render(&inspect, &console, &options)
        .into_iter()
        .map(|segment| segment.text.into_owned())
        .collect();
    assert!(output.contains("Type: Native"));
}

#[test]
fn structured_inspect_borrowed_fields_follow_active_theme_and_compose() {
    struct Borrowed<'a>(&'a str);

    impl RichRepr for Borrowed<'_> {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            formatter
                .record("Borrowed")
                .field("message", self.0)
                .finish()
        }

        fn rich_type_name(&self) -> &'static str {
            "Borrowed"
        }
    }

    let message = String::from("native 界");
    let value = Borrowed(&message);
    let erased: &(dyn RichRepr + Send + Sync) = &value;
    let inspect = rich_rust::repr::RichInspect::new(erased);
    let panel = Panel::default().expand(false).with_measurable(&inspect);
    let mut table = Table::new().with_column(Column::new("Inspection"));
    table.add_row_cells([TableEntry::measurable(&inspect)]);
    let console = Console::builder().width(80).highlight(false).build();

    for renderable in [&panel as &dyn Renderable, &table as &dyn Renderable] {
        let output = console.export_renderable_text(renderable);
        assert!(output.contains("native 界"));
        assert!(output.contains("message"));
    }

    for color in ["red", "green"] {
        let theme = Theme::from_style_definitions(
            [("inspect.class", color), ("inspect.attr", color)],
            true,
        )
        .unwrap();
        let _guard = console.use_theme(theme, true);
        let expected = Color::parse(color).unwrap();
        let segments = Renderable::render(&inspect, &console, &console.options());

        for text in ["Borrowed", "message"] {
            assert!(segments.iter().any(|segment| {
                segment.text.contains(text)
                    && segment
                        .style
                        .as_ref()
                        .is_some_and(|style| style.color.as_ref() == Some(&expected))
            }));
        }
    }
}

#[test]
fn structured_inspect_shared_and_owned_values_remain_live_in_layouts() {
    struct Current {
        value: AtomicUsize,
    }

    impl RichRepr for Current {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            formatter
                .record("Current")
                .field("value", &self.value.load(Ordering::SeqCst))
                .finish()
        }
    }

    fn assert_send_sync(_: &(impl Send + Sync)) {}

    let value = Arc::new(Current {
        value: AtomicUsize::new(7001),
    });
    let inspect = rich_rust::repr::RichInspect::shared(Arc::clone(&value)).show_type(false);
    let layout = SharedLayout::new(Layout::from_renderable(inspect));
    assert_send_sync(&layout);
    let console = Console::builder()
        .width(60)
        .height(12)
        .highlight(false)
        .build();
    assert!(console.export_renderable_text(&layout).contains("7001"));

    value.value.store(7002, Ordering::SeqCst);
    let output = console.export_renderable_text(&layout);
    assert!(output.contains("7002"));
    assert!(!output.contains("7001"));

    let owned = rich_rust::repr::RichInspect::owned(Current {
        value: AtomicUsize::new(7003),
    })
    .show_type(false);
    assert_send_sync(&owned);
    assert!(console.export_renderable_text(&owned).contains("7003"));
}

#[test]
fn structured_measurement_never_highlights_or_repeats_user_representation() {
    struct CountingHighlighter(Arc<AtomicUsize>);

    impl rich_rust::highlighter::Highlighter for CountingHighlighter {
        fn highlight(&self, _: &Console, _: &mut rich_rust::Text) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    struct Record(AtomicUsize);

    impl RichRepr for Record {
        fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result {
            self.0.fetch_add(1, Ordering::SeqCst);
            formatter.record("Record").field("retained", &42).finish()
        }
    }

    let highlights = Arc::new(AtomicUsize::new(0));
    let console = Console::builder()
        .width(80)
        .highlight(true)
        .highlighter(CountingHighlighter(Arc::clone(&highlights)))
        .build();
    let value = Record(AtomicUsize::new(0));
    let pretty = RichPretty::new(&value);
    let inspect = rich_rust::repr::RichInspect::new(&value).show_type(false);

    for report in [&pretty as &dyn RichMeasure, &inspect as &dyn RichMeasure] {
        let measured = report.rich_measure(&console, &console.options());
        assert!((1..=80).contains(&measured.maximum));
        let zero = report.rich_measure(&console, &console.options().update_width(0));
        assert_eq!(zero.maximum, 0);
    }
    assert_eq!(value.0.load(Ordering::SeqCst), 2);
    assert_eq!(highlights.load(Ordering::SeqCst), 0);

    for report in [&pretty as &dyn Renderable, &inspect as &dyn Renderable] {
        assert!(!Renderable::render(report, &console, &console.options()).is_empty());
    }
    assert_eq!(value.0.load(Ordering::SeqCst), 4);
    assert_eq!(highlights.load(Ordering::SeqCst), 2);
}
