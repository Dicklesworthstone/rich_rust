//! Native structured representations, with limits applied before visiting children.
//!
//! `RichRepr` works without `Debug` or runtime reflection. The ordinary `Pretty`
//! pipeline supplies layout, measurement, highlighting, and active themes.
//! Default limits: eight container levels, 100 entries per container, 1,024
//! scalars per string, and 4,096 representation attempts per snapshot.
//!
//! Arbitrary work inside an application callback, comparisons for default
//! omission, and explicit `Debug` leaves remain caller-controlled. Unknown-size
//! iterators are never drained just to count their omitted values.

use std::any;
use std::borrow::Borrow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Write as _};
use std::hash::BuildHasher;
use std::marker::PhantomData;
use std::rc::Rc;
use std::sync::Arc;

use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::{Pretty, Renderable};
use crate::segment::Segment;
use crate::style::Style;

const MAX_ACTIVE_REPRS: usize = 64;

/// Bounds for one structured representation snapshot.
///
/// Depth counts the root container as zero. A container at the limit retains
/// its name and delimiters without visiting its children. String and metadata
/// limits count Unicode scalars. Truncated strings retain complete escapes and
/// receive an ellipsis after the closing quote; the omitted tail is not scanned.
///
/// The node budget includes forwarding through references and smart pointers
/// and attempts rejected by cycle or depth guards. A hard limit of 64 active
/// callbacks also applies, even with larger settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReprLimits {
    pub max_depth: usize,
    pub max_length: usize,
    pub max_string: usize,
    pub max_nodes: usize,
}

impl Default for ReprLimits {
    fn default() -> Self {
        Self {
            max_depth: 8,
            max_length: 100,
            max_string: 1024,
            max_nodes: 4096,
        }
    }
}

/// Describe a value through borrowed, structured entries.
///
/// This trait is object-safe and imposes no `Debug`, `Clone`, or `'static` bound.
/// A callback returning `fmt::Error` produces a visible `<repr error>` marker.
/// Panics retain their ordinary Rust unwinding behavior.
///
///     use rich_rust::repr::{ReprFormatter, RichRepr};
///     use rich_rust::renderables::Pretty;
///
///     struct Job {
///         name: String,
///         retries: u32,
///     }
///
///     impl RichRepr for Job {
///         fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> std::fmt::Result {
///             f.record("Job")
///                 .field("name", &self.name)
///                 .field_with_default("retries", &self.retries, &0)
///                 .finish()
///         }
///     }
///
///     let job = Job { name: "index".into(), retries: 0 };
///     let report = Pretty::from_repr(&job).max_length(10);
pub trait RichRepr {
    fn rich_repr(&self, formatter: &mut ReprFormatter<'_>) -> fmt::Result;

    /// The concrete Rust type, also when called through a trait object.
    #[must_use]
    fn rich_type_name(&self) -> &'static str {
        any::type_name::<Self>()
    }
}

type Identity = (usize, &'static str);

struct ActiveRepr<'a>(&'a mut Vec<Identity>);

impl Drop for ActiveRepr<'_> {
    fn drop(&mut self) {
        let _ = self.0.pop();
    }
}

#[derive(Clone, Copy)]
struct FormatOptions {
    limits: ReprLimits,
    depth: usize,
    alternate: bool,
}

fn push_literal(output: &mut String, value: &str) {
    for ch in value.chars() {
        if ch.is_control() {
            output.extend(ch.escape_default());
        } else {
            output.push(ch);
        }
    }
}

fn push_name(output: &mut String, value: &str, limit: usize) {
    let end = value
        .char_indices()
        .nth(limit)
        .map_or(value.len(), |(offset, _)| offset);
    push_literal(output, &value[..end]);
    if end < value.len() {
        output.push_str("...");
    }
}

fn collect_repr<T: RichRepr + ?Sized>(value: &T, limits: ReprLimits, alternate: bool) -> String {
    let mut text = String::new();
    let mut remaining = limits.max_nodes;
    write_value(
        value,
        &mut text,
        &mut Vec::new(),
        &mut remaining,
        FormatOptions {
            limits,
            depth: 0,
            alternate,
        },
    );
    text
}

fn write_value<T: RichRepr + ?Sized>(
    value: &T,
    output: &mut String,
    active: &mut Vec<Identity>,
    remaining: &mut usize,
    options: FormatOptions,
) {
    if *remaining == 0 {
        output.push_str("<node limit>");
        return;
    }
    // Even rejected attempts consume the budget. Otherwise a bulk iterator
    // could keep yielding rejected values indefinitely at the hard depth cap.
    *remaining -= 1;
    let identity = (
        std::ptr::from_ref(value).cast::<()>() as usize,
        value.rich_type_name(),
    );
    if active.contains(&identity) {
        output.push_str("<recursion>");
        return;
    }
    if active.len() >= MAX_ACTIVE_REPRS {
        output.push_str("<max depth>");
        return;
    }

    let start = output.len();
    active.push(identity);
    // Restore the path even if application code catches a nested formatter panic.
    let guard = ActiveRepr(active);
    let result = value.rich_repr(&mut ReprFormatter {
        output,
        active: &mut *guard.0,
        remaining,
        options,
    });
    if result.is_err() {
        output.truncate(start);
        output.push_str("<repr error>");
    }
}

/// The formatter for one structured value.
///
/// Builders borrow the formatter and visit only children allowed by the limits.
/// Returning a builder's finish result is convenient; dropping a builder also
/// closes its delimiters.
pub struct ReprFormatter<'a> {
    output: &'a mut String,
    active: &'a mut Vec<Identity>,
    remaining: &'a mut usize,
    options: FormatOptions,
}

impl<'a> ReprFormatter<'a> {
    /// Begin a Rust-style named record.
    pub fn record(&mut self, name: &str) -> ReprBuilder<'_, 'a> {
        ReprBuilder::new(self, GroupKind::Record, name)
    }

    /// Begin a named tuple, or a bare tuple when name is empty.
    pub fn tuple(&mut self, name: &str) -> ReprBuilder<'_, 'a> {
        ReprBuilder::new(self, GroupKind::Tuple(name.is_empty()), name)
    }

    /// Begin a list.
    pub fn list(&mut self) -> ReprBuilder<'_, 'a> {
        ReprBuilder::new(self, GroupKind::List, "")
    }

    /// Begin a map.
    pub fn map(&mut self) -> ReprBuilder<'_, 'a> {
        ReprBuilder::new(self, GroupKind::Map, "")
    }

    /// Delegate without adding a container level, while still checking cycles.
    pub fn value<T: RichRepr + ?Sized>(&mut self, value: &T) -> fmt::Result {
        write_value(value, self.output, self.active, self.remaining, self.options);
        Ok(())
    }

    /// Quote and escape a string within the configured scalar limit.
    pub fn string(&mut self, value: &str) -> fmt::Result {
        let end = value
            .char_indices()
            .nth(self.options.limits.max_string)
            .map_or(value.len(), |(offset, _)| offset);
        write!(self.output, "{:?}", &value[..end])?;
        if end < value.len() {
            self.output.push_str("...");
        }
        Ok(())
    }

    /// Format a trusted `Debug` leaf, escaping any literal terminal controls.
    ///
    /// Arbitrary `Debug` implementations can perform unbounded work. Prefer
    /// `string` for text and group builders for structured data.
    pub fn debug<T: fmt::Debug + ?Sized>(&mut self, value: &T) -> fmt::Result {
        let mut text = String::new();
        write!(text, "{value:?}")?;
        push_literal(self.output, &text);
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupKind {
    Record,
    Tuple(bool),
    List,
    Map,
}

/// A borrowed group of heterogeneous named or positional entries.
///
/// Bulk iterator methods visit only a retained prefix. An exact size hint
/// supplies an omitted count; unknown sizes require at most one lookahead item
/// and use an uncounted ellipsis.
pub struct ReprBuilder<'f, 'a> {
    formatter: &'f mut ReprFormatter<'a>,
    kind: GroupKind,
    shown: usize,
    omitted: usize,
    unknown_omissions: bool,
    hidden: bool,
    closed: bool,
}

impl<'f, 'a> ReprBuilder<'f, 'a> {
    fn new(formatter: &'f mut ReprFormatter<'a>, kind: GroupKind, name: &str) -> Self {
        push_name(formatter.output, name, formatter.options.limits.max_string);
        if kind == GroupKind::Record && !name.is_empty() {
            formatter.output.push(' ');
        }
        formatter.output.push(match kind {
            GroupKind::Record | GroupKind::Map => '{',
            GroupKind::Tuple(_) => '(',
            GroupKind::List => '[',
        });
        let hidden = formatter.options.depth >= formatter.options.limits.max_depth;
        Self {
            formatter,
            kind,
            shown: 0,
            omitted: 0,
            unknown_omissions: false,
            hidden,
            closed: false,
        }
    }

    fn accepts_more(&self) -> bool {
        !self.closed
            && !self.hidden
            && self.shown < self.formatter.options.limits.max_length
            && *self.formatter.remaining > 0
    }

    fn separator(&mut self) {
        if self.shown > 0 {
            self.formatter.output.push(',');
        }
        if self.formatter.options.alternate {
            self.formatter.output.push('\n');
            self.formatter.output.push_str(
                &" ".repeat(
                    self.formatter
                        .options
                        .depth
                        .saturating_add(1)
                        .saturating_mul(4)
                        .min(MAX_ACTIVE_REPRS * 4),
                ),
            );
        } else if self.shown > 0 || self.kind == GroupKind::Record {
            self.formatter.output.push(' ');
        }
    }

    fn begin_entry(&mut self) -> bool {
        if self.closed {
            return false;
        }
        if !self.accepts_more() {
            self.omitted = self.omitted.saturating_add(1);
            return false;
        }
        self.separator();
        self.shown = self.shown.saturating_add(1);
        true
    }

    fn child<T: RichRepr + ?Sized>(&mut self, value: &T) {
        let mut options = self.formatter.options;
        options.depth = options.depth.saturating_add(1);
        write_value(
            value,
            self.formatter.output,
            self.formatter.active,
            self.formatter.remaining,
            options,
        );
    }

    /// Add a named field. Metadata is literal, escaped, and scalar-bounded.
    pub fn field<T: RichRepr + ?Sized>(&mut self, name: &str, value: &T) -> &mut Self {
        if self.begin_entry() {
            push_name(
                self.formatter.output,
                name,
                self.formatter.options.limits.max_string,
            );
            self.formatter.output.push_str(": ");
            self.child(value);
        }
        self
    }

    /// Omit a field equal to its default without invoking its representation.
    pub fn field_with_default<T: RichRepr + PartialEq + ?Sized>(
        &mut self,
        name: &str,
        value: &T,
        default: &T,
    ) -> &mut Self {
        if !self.closed && value != default {
            self.field(name, value);
        }
        self
    }

    /// Add a positional value.
    pub fn entry<T: RichRepr + ?Sized>(&mut self, value: &T) -> &mut Self {
        if self.begin_entry() {
            self.child(value);
        }
        self
    }

    /// Add a map entry.
    pub fn pair<K: RichRepr + ?Sized, V: RichRepr + ?Sized>(
        &mut self,
        key: &K,
        value: &V,
    ) -> &mut Self {
        if self.begin_entry() {
            self.child(key);
            self.formatter.output.push_str(": ");
            self.child(value);
        }
        self
    }

    /// Add only the visible prefix of a lazy sequence.
    pub fn entries<I, V>(&mut self, values: I) -> &mut Self
    where
        I: IntoIterator<Item = V>,
        V: RichRepr,
    {
        if self.closed {
            return self;
        }
        let mut values = values.into_iter();
        while self.accepts_more() {
            let Some(value) = values.next() else {
                return self;
            };
            self.entry(&value);
        }
        self.omit_tail(values);
        self
    }

    /// Add only the visible prefix of a lazy map.
    pub fn pairs<I, K, V>(&mut self, values: I) -> &mut Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: RichRepr,
        V: RichRepr,
    {
        if self.closed {
            return self;
        }
        let mut values = values.into_iter();
        while self.accepts_more() {
            let Some((key, value)) = values.next() else {
                return self;
            };
            self.pair(&key, &value);
        }
        self.omit_tail(values);
        self
    }

    fn omit_tail<I: Iterator>(&mut self, mut values: I) {
        let (lower, upper) = values.size_hint();
        if upper == Some(lower) {
            self.omitted = self.omitted.saturating_add(lower);
        } else if lower > 0 || values.next().is_some() {
            self.unknown_omissions = true;
        }
    }
    fn close(&mut self) {
        if self.closed {
            return;
        }
        let omitted = self.omitted > 0 || self.unknown_omissions;
        if omitted {
            self.separator();
            if self.hidden || self.unknown_omissions {
                self.formatter.output.push_str("...");
            } else {
                let _ = write!(self.formatter.output, "... +{}", self.omitted);
            }
        }
        let nonempty = self.shown > 0 || omitted;
        if nonempty && self.formatter.options.alternate {
            self.formatter.output.push_str(",\n");
            self.formatter.output.push_str(
                &" ".repeat(
                    self.formatter
                        .options
                        .depth
                        .saturating_mul(4)
                        .min(MAX_ACTIVE_REPRS * 4),
                ),
            );
        } else if self.kind == GroupKind::Record && nonempty {
            self.formatter.output.push(' ');
        } else if self.kind == GroupKind::Tuple(true) && self.shown == 1 && !omitted {
            self.formatter.output.push(',');
        }
        self.formatter.output.push(match self.kind {
            GroupKind::Record | GroupKind::Map => '}',
            GroupKind::Tuple(_) => ')',
            GroupKind::List => ']',
        });
        self.closed = true;
    }

    /// Close the group. Calling finish more than once is harmless.
    pub fn finish(&mut self) -> fmt::Result {
        self.close();
        Ok(())
    }
}

impl Drop for ReprBuilder<'_, '_> {
    fn drop(&mut self) {
        self.close();
    }
}

macro_rules! scalar_repr {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl RichRepr for $ty {
                fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
                    f.debug(self)
                }
            }
        )+
    };
}

scalar_repr!(
    bool, char, i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize, f32, f64
);

impl RichRepr for str {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.string(self)
    }
}

impl RichRepr for String {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.string(self)
    }
}

impl<T: RichRepr + ?Sized> RichRepr for &T {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.value(*self)
    }
}

impl<T: RichRepr + ?Sized> RichRepr for Box<T> {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.value(self.as_ref())
    }
}

impl<T: RichRepr + ?Sized> RichRepr for Rc<T> {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.value(self.as_ref())
    }
}

impl<T: RichRepr + ?Sized> RichRepr for Arc<T> {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.value(self.as_ref())
    }
}

impl<T: RichRepr> RichRepr for [T] {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.list().entries(self).finish()
    }
}

impl<T: RichRepr, const N: usize> RichRepr for [T; N] {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.list().entries(self).finish()
    }
}

impl<T: RichRepr> RichRepr for Vec<T> {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.list().entries(self).finish()
    }
}

impl<T: RichRepr> RichRepr for Option<T> {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        match self {
            Some(value) => f.tuple("Some").entry(value).finish(),
            None => f.debug(&None::<()>),
        }
    }
}

impl<T: RichRepr, E: RichRepr> RichRepr for Result<T, E> {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        match self {
            Ok(value) => f.tuple("Ok").entry(value).finish(),
            Err(error) => f.tuple("Err").entry(error).finish(),
        }
    }
}

impl RichRepr for () {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.tuple("").finish()
    }
}

impl<A: RichRepr> RichRepr for (A,) {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.tuple("").entry(&self.0).finish()
    }
}

impl<A: RichRepr, B: RichRepr> RichRepr for (A, B) {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.tuple("").entry(&self.0).entry(&self.1).finish()
    }
}

impl<A: RichRepr, B: RichRepr, C: RichRepr> RichRepr for (A, B, C) {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.tuple("")
            .entry(&self.0)
            .entry(&self.1)
            .entry(&self.2)
            .finish()
    }
}

impl<K: RichRepr, V: RichRepr> RichRepr for BTreeMap<K, V> {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.map().pairs(self).finish()
    }
}

impl<K: RichRepr, V: RichRepr, S: BuildHasher> RichRepr for HashMap<K, V, S> {
    fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
        f.map().pairs(self).finish()
    }
}

/// Write a collected representation as `Debug` without quoting it.
struct LiteralRepr<'a>(&'a str);

impl fmt::Debug for LiteralRepr<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.0)
    }
}

/// Render a native structured value through the ordinary `Pretty` pipeline.
///
/// Borrowed, owned, and shared storage all remain lazy. Each measurement or draw
/// takes one representation snapshot; width fitting does not call the value
/// again. Owned storage preserves `Send`/`Sync` when the underlying value does.
pub struct RichPretty<'a, T: RichRepr + ?Sized, Storage: Borrow<T> = &'a T> {
    value: Storage,
    limits: ReprLimits,
    width: Option<usize>,
    compact: Option<bool>,
    wrap: bool,
    style: Option<Style>,
    highlight: Option<bool>,
    value_type: PhantomData<fn() -> &'a T>,
}

impl<T: RichRepr + ?Sized, Storage: Borrow<T>> fmt::Debug for RichPretty<'_, T, Storage> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RichPretty")
            .field("type", &self.value().rich_type_name())
            .field("limits", &self.limits)
            .field("width", &self.width)
            .field("compact", &self.compact)
            .finish_non_exhaustive()
    }
}

impl<'a, T: RichRepr + ?Sized> RichPretty<'a, T> {
    /// Borrow a value, including an erased structured trait object.
    #[must_use]
    pub fn new(value: &'a T) -> Self {
        Self::with_value(value)
    }

    /// Retain shared data and format its current value on each draw.
    #[must_use]
    pub fn shared(value: Arc<T>) -> RichPretty<'a, T, Arc<T>> {
        RichPretty::with_value(value)
    }
}

impl<'a, T: RichRepr + 'a> RichPretty<'a, T> {
    /// Own non-`Clone` data for tables, layouts, and live displays.
    #[must_use]
    pub fn owned(value: T) -> RichPretty<'a, T, Box<T>> {
        RichPretty::with_value(Box::new(value))
    }
}

impl<T: RichRepr + ?Sized, Storage: Borrow<T>> RichPretty<'_, T, Storage> {
    fn with_value(value: Storage) -> Self {
        Self {
            value,
            limits: ReprLimits::default(),
            width: None,
            compact: None,
            wrap: true,
            style: None,
            highlight: None,
            value_type: PhantomData,
        }
    }

    fn value(&self) -> &T {
        self.value.borrow()
    }

    #[must_use]
    pub const fn limits(mut self, limits: ReprLimits) -> Self {
        self.limits = limits;
        self
    }

    #[must_use]
    pub const fn max_depth(mut self, depth: usize) -> Self {
        self.limits.max_depth = depth;
        self
    }

    #[must_use]
    pub const fn max_length(mut self, length: usize) -> Self {
        self.limits.max_length = length;
        self
    }

    #[must_use]
    pub const fn max_string(mut self, length: usize) -> Self {
        self.limits.max_string = length;
        self
    }

    #[must_use]
    pub const fn max_nodes(mut self, nodes: usize) -> Self {
        self.limits.max_nodes = nodes;
        self
    }

    #[must_use]
    pub const fn max_width(mut self, width: usize) -> Self {
        self.width = Some(width);
        self
    }

    /// Choose compact or fully expanded output instead of automatic fitting.
    #[must_use]
    pub const fn compact(mut self, compact: bool) -> Self {
        self.compact = Some(compact);
        self
    }

    #[must_use]
    pub const fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }

    #[must_use]
    pub const fn highlight(mut self, enabled: bool) -> Self {
        self.highlight = Some(enabled);
        self
    }

    fn collect(&self) -> String {
        collect_repr(self.value(), self.limits, self.compact == Some(false))
    }

    fn presentation<'s>(&self, literal: &'s LiteralRepr<'s>) -> Pretty<'s, LiteralRepr<'s>> {
        let mut pretty = Pretty::new(literal).wrap(self.wrap);
        if let Some(width) = self.width {
            pretty = pretty.max_width(width);
        }
        if let Some(compact) = self.compact {
            pretty = pretty.compact(compact);
        }
        if let Some(style) = &self.style {
            pretty = pretty.style(style.clone());
        }
        if let Some(enabled) = self.highlight {
            pretty = pretty.highlight(enabled);
        }
        pretty
    }

    fn render_collected(
        &self,
        text: &str,
        console: &Console,
        options: &ConsoleOptions,
    ) -> Vec<Segment<'static>> {
        self.presentation(&LiteralRepr(text))
            .render(console, options)
            .into_iter()
            .map(Segment::into_owned)
            .collect()
    }
}

impl<T: RichRepr + ?Sized, Storage: Borrow<T>> Renderable for RichPretty<'_, T, Storage> {
    fn render<'s>(&'s self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'s>> {
        if self.width.unwrap_or(options.max_width).min(options.max_width) == 0
            || options.render_height() == 0
        {
            return Vec::new();
        }
        self.render_collected(&self.collect(), console, options)
    }
}

impl<T: RichRepr + ?Sized, Storage: Borrow<T>> RichMeasure for RichPretty<'_, T, Storage> {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        if self.width.unwrap_or(options.max_width).min(options.max_width) == 0 {
            return Measurement::zero();
        }
        let repr = self.collect();
        self.presentation(&LiteralRepr(&repr))
            .rich_measure(console, options)
    }
}

impl<'a> Pretty<'a, ()> {
    /// Render a native structured representation without requiring `Debug`.
    #[must_use]
    pub fn from_repr<T: RichRepr + ?Sized>(value: &'a T) -> RichPretty<'a, T> {
        RichPretty::new(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    struct Counted<'a>(&'a Cell<usize>);

    impl RichRepr for Counted<'_> {
        fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
            self.0.set(self.0.get() + 1);
            f.debug(&7)
        }
    }

    #[test]
    fn structured_limits_skip_hidden_children_and_count_exact_tails() {
        let calls = Cell::new(0);
        let values: Vec<_> = (0..5).map(|_| Counted(&calls)).collect();
        let limits = ReprLimits {
            max_length: 2,
            ..ReprLimits::default()
        };
        assert_eq!(collect_repr(&values, limits, false), "[7, 7, ... +3]");
        assert_eq!(calls.get(), 2);

        calls.set(0);
        let limits = ReprLimits {
            max_depth: 0,
            ..ReprLimits::default()
        };
        assert_eq!(collect_repr(&values, limits, false), "[...]");
        assert_eq!(calls.get(), 0);
        assert_eq!(collect_repr(&Vec::<u8>::new(), limits, false), "[]");
    }

    struct DefaultValue<'a> {
        number: u8,
        calls: &'a Cell<usize>,
    }

    impl PartialEq for DefaultValue<'_> {
        fn eq(&self, other: &Self) -> bool {
            self.number == other.number
        }
    }

    impl RichRepr for DefaultValue<'_> {
        fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
            self.calls.set(self.calls.get() + 1);
            f.debug(&self.number)
        }
    }

    struct DefaultRecord<'a> {
        value: DefaultValue<'a>,
        default: DefaultValue<'a>,
    }

    impl RichRepr for DefaultRecord<'_> {
        fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
            f.record("Record")
                .field_with_default("value", &self.value, &self.default)
                .finish()
        }
    }

    #[test]
    fn structured_default_omission_never_formats_equal_values() {
        let calls = Cell::new(0);
        let record = DefaultRecord {
            value: DefaultValue {
                number: 0,
                calls: &calls,
            },
            default: DefaultValue {
                number: 0,
                calls: &calls,
            },
        };
        assert_eq!(
            collect_repr(&record, ReprLimits::default(), false),
            "Record {}"
        );
        assert_eq!(calls.get(), 0);
    }

    struct UnknownLength<'a>(&'a Cell<usize>);

    impl RichRepr for UnknownLength<'_> {
        fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
            let values = std::iter::from_fn(|| {
                self.0.set(self.0.get() + 1);
                Some(self.0.get())
            });
            f.list().entries(values).finish()
        }
    }

    #[test]
    fn structured_unknown_iterators_only_poll_visible_prefix_and_lookahead() {
        let polls = Cell::new(0);
        let limits = ReprLimits {
            max_length: 3,
            ..ReprLimits::default()
        };
        assert_eq!(
            collect_repr(&UnknownLength(&polls), limits, false),
            "[1, 2, 3, ...]"
        );
        assert_eq!(polls.get(), 4);
        polls.set(0);
        let limits = ReprLimits {
            max_length: 0,
            ..limits
        };
        assert_eq!(collect_repr(&UnknownLength(&polls), limits, false), "[...]");
        assert_eq!(polls.get(), 1);
    }

    #[repr(transparent)]
    struct SameAddress(u8);

    impl RichRepr for SameAddress {
        fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
            f.value(&self.0)
        }
    }

    struct Cycle(RefCell<Option<Rc<Self>>>);

    impl RichRepr for Cycle {
        fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
            let next = self.0.borrow();
            f.record("Cycle")
                .field("next", next.as_ref().unwrap())
                .finish()
        }
    }

    #[test]
    fn structured_cycles_use_concrete_type_and_active_payload_identity() {
        let value = SameAddress(9);
        let erased: &dyn RichRepr = &value;
        assert_eq!(erased.rich_type_name(), any::type_name::<SameAddress>());
        assert_eq!(collect_repr(erased, ReprLimits::default(), false), "9");

        let cycle = Rc::new(Cycle(RefCell::new(None)));
        *cycle.0.borrow_mut() = Some(Rc::clone(&cycle));
        let rendered = collect_repr(cycle.as_ref(), ReprLimits::default(), false);
        drop(cycle.0.borrow_mut().take());
        assert_eq!(rendered, "Cycle { next: <recursion> }");

        let shared = Rc::new(42_u8);
        assert_eq!(
            collect_repr(&[Rc::clone(&shared), shared], ReprLimits::default(), false),
            "[42, 42]"
        );
    }

    struct Branch<'a>(&'a Cell<usize>);

    impl RichRepr for Branch<'_> {
        fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
            self.0.set(self.0.get() + 1);
            f.list()
                .entries(std::iter::repeat_with(|| Self(self.0)))
                .finish()
        }
    }

    #[test]
    fn structured_global_budget_bounds_branching_and_zero_budget_calls_nothing() {
        let calls = Cell::new(0);
        let limits = ReprLimits {
            max_nodes: 17,
            ..ReprLimits::default()
        };
        let output = collect_repr(&Branch(&calls), limits, false);
        assert_eq!(calls.get(), 17);
        assert!(output.contains("..."));
        assert!(output.len() < 4096);

        calls.set(0);
        let limits = ReprLimits {
            max_nodes: 0,
            ..limits
        };
        assert_eq!(collect_repr(&Branch(&calls), limits, false), "<node limit>");
        assert_eq!(calls.get(), 0);
    }

    #[test]
    fn structured_hard_depth_rejections_consume_the_global_budget() {
        let calls = Cell::new(0);
        let limits = ReprLimits {
            max_depth: usize::MAX,
            max_length: usize::MAX,
            max_nodes: MAX_ACTIVE_REPRS + 1,
            ..ReprLimits::default()
        };
        let output = collect_repr(&Branch(&calls), limits, false);
        assert_eq!(calls.get(), MAX_ACTIVE_REPRS);
        assert!(output.contains("<max depth>"));
        assert!(output.len() < 4096);
    }

    struct Deep<'a>(usize, &'a Cell<usize>);

    impl RichRepr for Deep<'_> {
        fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
            self.1.set(self.1.get() + 1);
            if self.0 == 0 {
                f.debug(&0)
            } else {
                f.tuple("Deep").entry(&Self(self.0 - 1, self.1)).finish()
            }
        }
    }

    #[test]
    fn structured_hard_depth_guard_handles_fresh_recursive_values() {
        let calls = Cell::new(0);
        let limits = ReprLimits {
            max_depth: usize::MAX,
            max_nodes: usize::MAX,
            ..ReprLimits::default()
        };
        let output = collect_repr(&Deep(10_000, &calls), limits, false);
        assert_eq!(calls.get(), MAX_ACTIVE_REPRS);
        assert!(output.contains("<max depth>"));
    }

    struct Failing;

    impl RichRepr for Failing {
        fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
            f.string("partial")?;
            Err(fmt::Error)
        }
    }

    struct UnusualRecord;

    impl RichRepr for UnusualRecord {
        fn rich_repr(&self, f: &mut ReprFormatter<'_>) -> fmt::Result {
            f.record("Record\u{1b}")
                .field("field\nname", &Failing)
                .field("ok", &3)
                .finish()
        }
    }

    #[test]
    fn structured_metadata_is_literal_and_callback_errors_preserve_siblings() {
        let output = collect_repr(&UnusualRecord, ReprLimits::default(), false);
        assert_eq!(output, r"Record\u{1b} { field\nname: <repr error>, ok: 3 }");
        assert!(!output.chars().any(char::is_control));
        assert!(!output.contains("partial"));
    }

    #[test]
    fn structured_string_limits_preserve_unicode_and_complete_escapes() {
        let limits = ReprLimits {
            max_string: 2,
            ..ReprLimits::default()
        };
        assert_eq!(collect_repr("é\n\"tail", limits, false), "\"é\\n\"...");
        assert_eq!(collect_repr("é\n", limits, false), "\"é\\n\"");
        assert_eq!(
            collect_repr(
                "界",
                ReprLimits {
                    max_string: 0,
                    ..limits
                },
                false
            ),
            "\"\"..."
        );
        assert_eq!(collect_repr("", limits, false), "\"\"");
    }

    #[test]
    fn structured_groups_have_complete_compact_and_expanded_delimiters() {
        let limits = ReprLimits::default();
        assert_eq!(collect_repr(&(1,), limits, false), "(1,)");
        assert_eq!(collect_repr(&Some((1, 2)), limits, false), "Some((1, 2))");
        assert_eq!(collect_repr(&[1, 2], limits, true), "[\n    1,\n    2,\n]");
        let map = BTreeMap::from([("a", vec![1]), ("b", vec![2])]);
        assert_eq!(collect_repr(&map, limits, false), "{\"a\": [1], \"b\": [2]}");
    }

    #[test]
    fn structured_public_pretty_preserves_expansion_and_skips_empty_viewports() {
        let console = Console::new();
        let calls = Cell::new(0);
        let value = Counted(&calls);
        let report = Pretty::from_repr(&value);
        let zero_width = console.options().update_width(0);
        assert!(report.render(&console, &zero_width).is_empty());
        assert_eq!(report.rich_measure(&console, &zero_width), Measurement::zero());
        let zero_height = console.options().update_height(0);
        assert!(report.render(&console, &zero_height).is_empty());
        assert_eq!(calls.get(), 0);

        let values = [1, 2];
        let expanded = Pretty::from_repr(&values).compact(false).highlight(false);
        let output: String = expanded
            .render(&console, &console.options().update_width(80))
            .into_iter()
            .map(|segment| segment.text.into_owned())
            .collect();
        assert_eq!(output, "[\n    1,\n    2,\n]");
    }
}
