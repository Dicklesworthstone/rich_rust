//! Tree renderable.
//!
//! This module provides tree components for displaying hierarchical data
//! in the terminal with configurable guide characters and styles.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::Renderable;
use crate::segment::{Segment, adjust_line_length, split_lines};
use crate::style::{Attributes, Style};
use crate::text::Text;

/// Guide character styles for tree rendering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TreeGuides {
    /// ASCII guides using `|`, `-`, and related characters.
    Ascii,
    /// Unicode box-drawing characters (default).
    #[default]
    Unicode,
    /// Bold Unicode box-drawing characters.
    Bold,
    /// Double-line Unicode characters.
    Double,
    /// Rounded Unicode characters.
    Rounded,
}

impl TreeGuides {
    /// Vertical continuation guide (for items that have siblings below).
    #[must_use]
    pub const fn vertical(&self) -> &str {
        match self {
            Self::Ascii => "|   ",
            Self::Unicode | Self::Rounded => "\u{2502}   ", // │
            Self::Bold => "\u{2503}   ",                    // ┃
            Self::Double => "\u{2551}   ",                  // ║
        }
    }

    /// Branch guide (for items with siblings below).
    #[must_use]
    pub const fn branch(&self) -> &str {
        match self {
            Self::Ascii => "+-- ",
            Self::Unicode => "\u{251C}\u{2500}\u{2500} ", // ├──
            Self::Bold => "\u{2523}\u{2501}\u{2501} ",    // ┣━━
            Self::Double => "\u{2560}\u{2550}\u{2550} ",  // ╠══
            Self::Rounded => "\u{251C}\u{2500}\u{2500} ", // ├──
        }
    }

    /// Last item guide (for items without siblings below).
    #[must_use]
    pub const fn last(&self) -> &str {
        match self {
            Self::Ascii => "`-- ",
            Self::Unicode => "\u{2514}\u{2500}\u{2500} ", // └──
            Self::Bold => "\u{2517}\u{2501}\u{2501} ",    // ┗━━
            Self::Double => "\u{255A}\u{2550}\u{2550} ",  // ╚══
            Self::Rounded => "\u{2570}\u{2500}\u{2500} ", // ╰──
        }
    }

    /// Empty space (for indentation where no guide is needed).
    #[must_use]
    pub const fn space(&self) -> &'static str {
        "    "
    }
}

trait MeasurableTreeLabel: Renderable + RichMeasure {}
impl<T: Renderable + RichMeasure> MeasurableTreeLabel for T {}

#[derive(Clone)]
enum TreeLabel<'a> {
    Text(Box<Text>),
    Renderable(Arc<dyn Renderable + Send + Sync + 'a>),
    Measurable(Arc<dyn MeasurableTreeLabel + Send + Sync + 'a>),
}

impl fmt::Debug for TreeLabel<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(text) => fmt::Debug::fmt(text, f),
            Self::Renderable(_) => f.write_str("Renderable(..)"),
            Self::Measurable(_) => f.write_str("Measurable(..)"),
        }
    }
}

impl TreeLabel<'_> {
    fn as_renderable(&self) -> &dyn Renderable {
        match self {
            Self::Text(text) => &**text,
            Self::Renderable(child) => &**child,
            Self::Measurable(child) => &**child,
        }
    }
}

#[derive(Debug, Clone)]
enum TreeStyle {
    Explicit(Style),
    Named(String),
}

impl TreeStyle {
    fn resolve(&self, console: &Console) -> Cow<'_, Style> {
        match self {
            Self::Explicit(style) => Cow::Borrowed(style),
            Self::Named(name) => Cow::Owned(console.get_style(name)),
        }
    }
}

/// A node in the tree, with either a text or a renderable label.
///
/// Renderable labels may be owned or borrowed. Cloning a node shares its
/// renderable label, while cloning its text labels and child structure.
#[derive(Debug)]
pub struct TreeNode<'a> {
    /// The label for this node.
    label: TreeLabel<'a>,
    /// Base label style, inherited by descendants.
    style: Option<Style>,
    /// Style for the guides leading to this node's descendants.
    guide_style: Option<TreeStyle>,
    /// Child nodes.
    children: Vec<TreeNode<'a>>,
    /// Whether this node is expanded (children visible).
    expanded: bool,
    /// Optional icon to display before the label.
    icon: Option<String>,
    /// Alternative icon for ASCII guides.
    ascii_icon: Option<String>,
    /// Style for the icon.
    icon_style: TreeStyle,
}

impl Clone for TreeNode<'_> {
    fn clone(&self) -> Self {
        // Retain one partially cloned parent per level rather than one Rust
        // call frame. Completed branches keep their original display order.
        let mut pending = vec![(self.children.iter(), self.clone_without_children())];
        loop {
            if let Some(child) = pending.last_mut().expect("active clone frame").0.next() {
                pending.push((child.children.iter(), child.clone_without_children()));
            } else {
                let (_, node) = pending.pop().expect("active clone frame");
                if let Some((_, parent)) = pending.last_mut() {
                    parent.children.push(node);
                } else {
                    return node;
                }
            }
        }
    }
}

impl Drop for TreeNode<'_> {
    fn drop(&mut self) {
        // Detach descendants before dropping each node, so Vec's normal drop
        // cannot recurse through a deeply nested application tree.
        let mut pending = std::mem::take(&mut self.children);
        pending.reverse();
        while let Some(mut node) = pending.pop() {
            pending.extend(node.children.drain(..).rev());
        }
    }
}

impl<T: Into<Text>> From<T> for TreeNode<'_> {
    fn from(label: T) -> Self {
        Self::new(label)
    }
}

impl<'a> TreeNode<'a> {
    fn clone_without_children(&self) -> Self {
        Self {
            label: self.label.clone(),
            style: self.style.clone(),
            guide_style: self.guide_style.clone(),
            children: Vec::with_capacity(self.children.len()),
            expanded: self.expanded,
            icon: self.icon.clone(),
            ascii_icon: self.ascii_icon.clone(),
            icon_style: self.icon_style.clone(),
        }
    }

    /// Create a new tree node with a label.
    ///
    /// Passing a `&str` uses `Text::new()` and does **NOT** parse markup.
    /// For styled labels, pass a pre-styled `Text` (e.g. from
    /// [`crate::markup::render_or_plain`]).
    #[must_use]
    pub fn new(label: impl Into<Text>) -> Self {
        Self {
            label: TreeLabel::Text(Box::new(label.into())),
            style: None,
            guide_style: None,
            children: Vec::new(),
            expanded: true,
            icon: None,
            ascii_icon: None,
            icon_style: TreeStyle::Explicit(Style::new()),
        }
    }

    /// Create a node whose label is rendered at its allocated width on each draw.
    ///
    /// The child uses the enclosing console's theme and rendering options.
    /// Pass a reference to borrow a renderable or pass it by value to own it.
    /// Strings passed here use the console's markup pipeline; [`Self::new`]
    /// creates a literal text label instead. Width measurement conservatively
    /// reserves the available label width; use [`Self::from_measurable`] when
    /// the child supplies its own measurement.
    ///
    /// ```
    /// use rich_rust::renderables::{Panel, Tree, TreeNode};
    ///
    /// let panel = Panel::from_text("Details");
    /// let tree = Tree::with_label("Project")
    ///     .child(TreeNode::from_renderable(&panel));
    /// assert!(tree.render_plain().contains("Details"));
    /// ```
    #[must_use]
    pub fn from_renderable(label: impl Renderable + Send + Sync + 'a) -> Self {
        Self {
            label: TreeLabel::Renderable(Arc::new(label)),
            style: None,
            guide_style: None,
            children: Vec::new(),
            expanded: true,
            icon: None,
            ascii_icon: None,
            icon_style: TreeStyle::Explicit(Style::new()),
        }
    }

    /// Create a node that preserves a child's width measurement.
    ///
    /// Both measurement and rendering use the active console and the width
    /// remaining after guides and the optional icon. Measurement never renders
    /// the child. Owned values and borrowed references are accepted.
    #[must_use]
    pub fn from_measurable(label: impl Renderable + RichMeasure + Send + Sync + 'a) -> Self {
        Self {
            label: TreeLabel::Measurable(Arc::new(label)),
            style: None,
            guide_style: None,
            children: Vec::new(),
            expanded: true,
            icon: None,
            ascii_icon: None,
            icon_style: TreeStyle::Explicit(Style::new()),
        }
    }

    /// Create a new tree node with an icon and label.
    ///
    /// Passing a `&str` uses `Text::new()` and does **NOT** parse markup.
    /// For styled labels, pass a pre-styled `Text` (e.g. from
    /// [`crate::markup::render_or_plain`]).
    #[must_use]
    pub fn with_icon(icon: impl Into<String>, label: impl Into<Text>) -> Self {
        Self::new(label).icon(icon)
    }

    /// Add a child node.
    #[must_use]
    pub fn child(mut self, node: TreeNode<'a>) -> Self {
        self.add(node);
        self
    }

    /// Append a branch in place and return it for building its descendants.
    /// Strings become literal text labels. Pass a configured node for icons,
    /// styles, or renderable labels.
    pub fn add(&mut self, node: impl Into<TreeNode<'a>>) -> &mut TreeNode<'a> {
        self.children.push(node.into());
        self.children.last_mut().expect("just inserted a child")
    }

    /// Add multiple child nodes.
    #[must_use]
    pub fn children(mut self, nodes: impl IntoIterator<Item = TreeNode<'a>>) -> Self {
        self.children.extend(nodes);
        self
    }

    /// Set the base style for this label and its descendants.
    ///
    /// Node styles combine with inherited styles. Styles already present in a
    /// text or renderable label take precedence, including explicit negative
    /// attributes such as `not bold`. Label styles do not color guide lines;
    /// their background does extend underneath the guides.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.style = Some(style);
        self
    }

    /// Set the inherited guide style for this node's children.
    ///
    /// The guide entering this node keeps its parent's style. Descendant
    /// branches and their continuation lines inherit this style until another
    /// node overrides it. With [`TreeGuides::Unicode`], `bold` selects heavy
    /// guides and `underline2` selects double guides; these attributes select
    /// the glyphs instead of styling the guide text itself.
    #[must_use]
    pub fn guide_style(mut self, style: Style) -> Self {
        self.guide_style = Some(TreeStyle::Explicit(style));
        self
    }

    /// Look up this branch's guide style in the active console on each draw.
    /// As with [`Self::guide_style`], this affects the guides to child nodes.
    #[must_use]
    pub fn guide_style_name(mut self, name: impl Into<String>) -> Self {
        self.guide_style = Some(TreeStyle::Named(name.into()));
        self
    }

    /// Set the icon for this node.
    ///
    /// For renderable labels, the icon occupies a column beside the first
    /// physical line; continuation lines align with the label's content.
    #[must_use]
    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Supply an alternate icon for ASCII guides, including safe-box output.
    /// Both measurement and rendering use its own cell width.
    #[must_use]
    pub fn ascii_icon(mut self, icon: impl Into<String>) -> Self {
        self.ascii_icon = Some(icon.into());
        self
    }

    /// Set the icon style.
    #[must_use]
    pub fn icon_style(mut self, style: Style) -> Self {
        self.icon_style = TreeStyle::Explicit(style);
        self
    }

    /// Look up this icon's style in the active console on each draw.
    #[must_use]
    pub fn icon_style_name(mut self, name: impl Into<String>) -> Self {
        self.icon_style = TreeStyle::Named(name.into());
        self
    }

    /// Set whether this node is expanded.
    #[must_use]
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.set_expanded(expanded);
        self
    }

    /// Change branch visibility without discarding its children.
    pub fn set_expanded(&mut self, expanded: bool) {
        self.expanded = expanded;
    }

    /// Collapse this node (hide children).
    ///
    /// Nodes with hidden children show `[...]`. Text labels append the marker;
    /// renderable labels put it on a separate row to preserve their structure.
    #[must_use]
    pub fn collapsed(self) -> Self {
        self.expanded(false)
    }

    /// Get the text label, or `None` for a renderable label.
    #[must_use]
    pub fn label(&self) -> Option<&Text> {
        match &self.label {
            TreeLabel::Text(text) => Some(text),
            TreeLabel::Renderable(_) | TreeLabel::Measurable(_) => None,
        }
    }

    /// Replace the label, retaining this branch's descendants and styling.
    pub fn set_label(&mut self, label: impl Into<Text>) {
        self.label = TreeLabel::Text(Box::new(label.into()));
    }

    /// Replace the label with a child that uses the enclosing console on each draw.
    pub fn set_renderable(&mut self, label: impl Renderable + Send + Sync + 'a) {
        self.label = TreeLabel::Renderable(Arc::new(label));
    }

    /// Replace the label with a child that reports its natural width during layout.
    pub fn set_measurable(&mut self, label: impl Renderable + RichMeasure + Send + Sync + 'a) {
        self.label = TreeLabel::Measurable(Arc::new(label));
    }

    /// Get the children.
    #[must_use]
    pub fn children_nodes(&self) -> &[TreeNode<'a>] {
        &self.children
    }

    /// Edit, reorder, or remove branches in display order. Collapsed nodes
    /// retain this list and use the edited order when expanded again.
    pub fn children_mut(&mut self) -> &mut Vec<TreeNode<'a>> {
        &mut self.children
    }

    /// Check if this node has children.
    #[must_use]
    pub fn has_children(&self) -> bool {
        !self.children.is_empty()
    }

    /// Check if this node is expanded.
    #[must_use]
    pub fn is_expanded(&self) -> bool {
        self.expanded
    }

    /// Get the icon if set.
    #[must_use]
    pub fn get_icon(&self) -> Option<&str> {
        self.icon.as_deref()
    }

    fn icon_for(&self, guides: TreeGuides) -> Option<&str> {
        if guides == TreeGuides::Ascii {
            self.ascii_icon.as_deref().or(self.get_icon())
        } else {
            self.get_icon()
        }
    }

    fn measure_label(
        &self,
        console: &Console,
        options: &ConsoleOptions,
        guides: TreeGuides,
    ) -> Measurement {
        if options.max_width == 0 {
            return Measurement::zero();
        }

        match &self.label {
            TreeLabel::Text(text) => {
                // Include decorations in the same logical text as rendering,
                // without resolving styles or invoking a child render method.
                let mut plain = String::new();
                if let Some(icon) = self.icon_for(guides) {
                    plain.push_str(icon);
                    plain.push(' ');
                }
                plain.push_str(text.plain());
                if self.has_children() && !self.is_expanded() {
                    plain.push_str(" [...]");
                }
                let mut label = Text::new(plain);
                label.tab_size = text.tab_size;
                label.natural_measurement().with_maximum(options.max_width)
            }
            TreeLabel::Renderable(_) | TreeLabel::Measurable(_) => {
                let icon_width = self
                    .icon_for(guides)
                    .map_or(0, |icon| crate::cells::cell_len(icon).saturating_add(1))
                    .min(options.max_width);
                let child_width = options.max_width - icon_width;
                let mut child_options = options.update_width(child_width);
                child_options.min_width = options
                    .min_width
                    .saturating_sub(icon_width)
                    .min(child_width);
                child_options.height = None;
                child_options.height_limit = None;
                let child = match &self.label {
                    TreeLabel::Measurable(child) => Some(&**child as &dyn RichMeasure),
                    _ => None,
                };
                let mut measurement = Measurement::get(console, &child_options, child);
                if self.has_children() && !self.is_expanded() {
                    // Structured labels put the collapse marker on its own row.
                    measurement =
                        measurement.union(&Measurement::exact(5).with_maximum(child_width));
                }
                measurement.add(icon_width).with_maximum(options.max_width)
            }
        }
    }
}

/// A tree for displaying hierarchical data.
#[derive(Debug, Clone)]
pub struct Tree<'a> {
    /// The root node.
    root: TreeNode<'a>,
    /// Guide style.
    guides: TreeGuides,
    /// Style for the guide characters.
    guide_style: Style,
    /// Whether to show the root node.
    show_root: bool,
    /// Style for highlighted nodes.
    highlight_style: Option<Style>,
    /// Maximum depth to display (-1 for unlimited).
    max_depth: isize,
}

struct TreeRenderState<'a> {
    console: &'a Console,
    guides: TreeGuides,
    options: Option<&'a ConsoleOptions>,
    segments: Vec<Segment<'static>>,
    remaining_height: usize,
}

#[derive(Clone)]
struct TreeStyles {
    label: Style,
    guide: Style,
}

impl TreeStyles {
    fn for_node(&self, node: &TreeNode<'_>, console: &Console) -> Self {
        Self {
            label: node
                .style
                .as_ref()
                .map_or_else(|| self.label.clone(), |style| self.label.combine(style)),
            guide: node.guide_style.as_ref().map_or_else(
                || self.guide.clone(),
                |style| self.guide.combine(&style.resolve(console)),
            ),
        }
    }
}

#[derive(Clone)]
struct AncestorGuide {
    has_more_siblings: bool,
    style: Style,
}

struct TreeRenderBranch<'tree, 'data> {
    children: std::iter::Enumerate<std::slice::Iter<'tree, TreeNode<'data>>>,
    child_count: usize,
    depth: usize,
    styles: TreeStyles,
    prefix_len: usize,
}

impl Default for Tree<'_> {
    fn default() -> Self {
        Self {
            root: TreeNode::new("root"),
            guides: TreeGuides::default(),
            guide_style: Style::new(),
            show_root: true,
            highlight_style: None,
            max_depth: -1,
        }
    }
}

impl<'a> Tree<'a> {
    /// Create a new tree with the given root node.
    #[must_use]
    pub fn new(root: TreeNode<'a>) -> Self {
        Self {
            root,
            ..Self::default()
        }
    }

    /// Create a new tree with just a label for the root.
    ///
    /// Passing a `&str` uses `Text::new()` and does **NOT** parse markup.
    /// For styled labels, pass a pre-styled `Text` (e.g. from
    /// [`crate::markup::render_or_plain`]).
    #[must_use]
    pub fn with_label(label: impl Into<Text>) -> Self {
        Self::new(TreeNode::new(label))
    }

    /// Create a tree with an owned or borrowed renderable as its root label.
    #[must_use]
    pub fn from_renderable(label: impl Renderable + Send + Sync + 'a) -> Self {
        Self::new(TreeNode::from_renderable(label))
    }

    /// Create a tree whose root preserves a child's width measurement.
    ///
    /// Use this with [`TreeNode::from_measurable`] for renderable labels that
    /// provide natural widths to automatic layouts such as Columns.
    #[must_use]
    pub fn from_measurable(label: impl Renderable + RichMeasure + Send + Sync + 'a) -> Self {
        Self::new(TreeNode::from_measurable(label))
    }

    /// Set the guide characters. Consoles using safe boxes or ASCII encoding
    /// substitute ASCII guides and any [`TreeNode::ascii_icon`] alternatives.
    #[must_use]
    pub fn guides(mut self, guides: TreeGuides) -> Self {
        self.guides = guides;
        self
    }

    /// Set the base style for the root label and its descendants.
    ///
    /// This is equivalent to setting [`TreeNode::style`] on the root node.
    /// Label styling takes precedence; [`Self::highlight_style`] remains a
    /// final overlay on labels.
    #[must_use]
    pub fn style(mut self, style: Style) -> Self {
        self.root.style = Some(style);
        self
    }

    /// Set the inherited base style for guide characters.
    ///
    /// Individual nodes can override their descendant guides with
    /// [`TreeNode::guide_style`]. With [`TreeGuides::Unicode`], bold and double
    /// underline choose heavy and double-line glyphs respectively. Other
    /// explicit [`TreeGuides`] selections retain their chosen characters.
    #[must_use]
    pub fn guide_style(mut self, style: Style) -> Self {
        self.guide_style = style;
        self
    }

    /// Set whether to show the root node.
    #[must_use]
    pub fn show_root(mut self, show: bool) -> Self {
        self.show_root = show;
        self
    }

    /// Hide the root node (only show children).
    #[must_use]
    pub fn hide_root(self) -> Self {
        self.show_root(false)
    }

    /// Set the highlight style for nodes.
    #[must_use]
    pub fn highlight_style(mut self, style: Style) -> Self {
        self.highlight_style = Some(style);
        self
    }

    /// Set the maximum depth to display.
    #[must_use]
    pub fn max_depth(mut self, depth: isize) -> Self {
        self.max_depth = depth;
        self
    }

    /// Add a child node to the root.
    #[must_use]
    pub fn child(mut self, node: TreeNode<'a>) -> Self {
        self.add(node);
        self
    }

    /// Append a top-level branch and return it for incremental construction.
    ///
    /// ```
    /// use rich_rust::renderables::Tree;
    ///
    /// let mut tree = Tree::with_label("Build");
    /// let compile = tree.add("Compile");
    /// compile.add("library");
    /// compile.add("binary");
    /// tree.add("Test").add("unit tests");
    /// assert_eq!(tree.root().children_nodes().len(), 2);
    /// ```
    pub fn add(&mut self, node: impl Into<TreeNode<'a>>) -> &mut TreeNode<'a> {
        self.root.add(node)
    }

    /// Inspect the root and its descendants in display order.
    #[must_use]
    pub fn root(&self) -> &TreeNode<'a> {
        &self.root
    }

    /// Edit the existing tree. The next measurement and draw reflect the edits.
    pub fn root_mut(&mut self) -> &mut TreeNode<'a> {
        &mut self.root
    }

    /// Add multiple children to the root.
    #[must_use]
    pub fn children(mut self, nodes: impl IntoIterator<Item = TreeNode<'a>>) -> Self {
        self.root.children.extend(nodes);
        self
    }

    /// Render the tree, preserving multiline labels.
    ///
    /// Text labels are unconstrained. Renderable labels use a default console's
    /// width; use [`Self::render_with_width`] or the [`Renderable`] trait for an
    /// explicit allocation and the active console's settings.
    #[must_use]
    pub fn render(&self) -> Vec<Segment<'_>> {
        self.render_with_options(&Console::new(), None)
    }

    /// Render the tree within a cell width, wrapping labels after their guides.
    ///
    /// Continuation lines keep the ancestor guides and label styles. A width of
    /// zero produces no output; guides are cropped if they fill the whole width.
    #[must_use]
    pub fn render_with_width(&self, width: usize) -> Vec<Segment<'_>> {
        let console = Console::builder().width(width.max(1)).build();
        self.render_with_options(
            &console,
            Some(&ConsoleOptions {
                max_width: width,
                ..console.options()
            }),
        )
    }

    fn console_guides(&self, console: &Console, options: Option<&ConsoleOptions>) -> TreeGuides {
        if console.safe_box()
            || options.is_some_and(|options| {
                options.encoding.eq_ignore_ascii_case("ascii")
                    || options.encoding.eq_ignore_ascii_case("us-ascii")
            })
        {
            TreeGuides::Ascii
        } else {
            self.guides
        }
    }

    fn render_with_options(
        &self,
        console: &Console,
        options: Option<&ConsoleOptions>,
    ) -> Vec<Segment<'static>> {
        if options.is_some_and(|options| options.max_width == 0) {
            return Vec::new();
        }
        let mut state = TreeRenderState {
            console,
            guides: self.console_guides(console, options),
            options,
            segments: Vec::new(),
            remaining_height: options
                .and_then(ConsoleOptions::render_height_limit)
                .unwrap_or(usize::MAX),
        };
        let styles = TreeStyles {
            label: Style::new(),
            guide: self.guide_style.clone(),
        };

        if self.show_root {
            self.render_branch(&self.root, true, &styles, &mut state);
        } else if self.root.is_expanded() {
            // A hidden root still supplies inherited styles to its children.
            let styles = styles.for_node(&self.root, console);
            let children = &self.root.children;
            for (i, child) in children.iter().enumerate() {
                let is_last = i == children.len() - 1;
                self.render_branch(child, is_last, &styles, &mut state);
                if state.remaining_height == 0 {
                    break;
                }
            }
        }

        state.segments
    }

    fn node_label(
        &self,
        node: &TreeNode<'_>,
        text: &Text,
        styles: &TreeStyles,
        state: &TreeRenderState<'_>,
    ) -> Text {
        let mut label = Text::new("");
        label.set_style(styles.label.clone());
        label.justify = text.justify;
        label.overflow = text.overflow;
        label.no_wrap = text.no_wrap;
        label.tab_size = text.tab_size;
        if let Some(icon) = node.icon_for(state.guides) {
            label.append_styled(
                &format!("{icon} "),
                node.icon_style.resolve(state.console).into_owned(),
            );
        }

        // Resolve the label's overlapping spans before prepending an icon so
        // that its base style and hyperlinks remain confined to the label.
        for segment in text.render("") {
            let mut style = segment.style.unwrap_or_default();
            if let Some(highlight) = &self.highlight_style {
                style = style.combine(highlight);
            }
            label.append_styled(segment.text.as_ref(), style);
        }
        if node.has_children() && !node.is_expanded() {
            label.append_styled(" [...]", styles.guide.clone());
        }
        label
    }

    fn render_label_lines(
        &self,
        node: &TreeNode<'_>,
        prefix_width: usize,
        styles: &TreeStyles,
        state: &TreeRenderState<'_>,
    ) -> Vec<Vec<Segment<'static>>> {
        match &node.label {
            TreeLabel::Text(text) => {
                if state
                    .options
                    .is_some_and(|options| prefix_width >= options.max_width)
                {
                    return vec![Vec::new()];
                }
                let mut label = self.node_label(node, text, styles, state);
                let lines = if let Some(options) = state.options {
                    label.overflow = options.overflow.unwrap_or(label.overflow);
                    label.no_wrap = options.no_wrap.unwrap_or(label.no_wrap);
                    label.justify = options.justify.unwrap_or(label.justify);
                    let width = options.max_width.saturating_sub(prefix_width);
                    let bounded_tabs = label.no_wrap
                        && label.overflow != crate::text::OverflowMethod::Ignore
                        && label.tab_size > 0
                        && label.plain().contains('\t');
                    if state.remaining_height == usize::MAX && !bounded_tabs {
                        label.wrap(width)
                    } else {
                        label.wrap_visible(
                            width,
                            state.remaining_height,
                            label.justify,
                            label.overflow,
                            label.no_wrap,
                        )
                    }
                } else {
                    label.expand_tabs(label.tab_size).split_lines()
                };
                lines
                    .into_iter()
                    .take(state.remaining_height)
                    .map(|mut line| {
                        if let Some(options) = state.options {
                            let content_width = options.max_width.saturating_sub(prefix_width);
                            line.truncate(content_width, label.overflow, false);
                            if matches!(
                                label.justify,
                                crate::text::JustifyMethod::Center
                                    | crate::text::JustifyMethod::Right
                                    | crate::text::JustifyMethod::Full
                            ) {
                                line.pad(content_width, label.justify);
                            }
                        }
                        line.render("")
                            .into_iter()
                            .map(Segment::into_owned)
                            .collect()
                    })
                    .collect()
            }
            TreeLabel::Renderable(_) | TreeLabel::Measurable(_) => {
                let options = state
                    .options
                    .cloned()
                    .unwrap_or_else(|| state.console.options());
                let label_width = options.max_width.saturating_sub(prefix_width);
                let icon = node.icon_for(state.guides).map(|icon| format!("{icon} "));
                let icon_style = icon.as_ref().map(|_| {
                    styles
                        .label
                        .combine(&node.icon_style.resolve(state.console))
                });
                let icon_width = icon
                    .as_deref()
                    .map_or(0, crate::cells::cell_len)
                    .min(label_width);
                let child_width = label_width - icon_width;
                let mut child_options = options
                    .for_flow(state.remaining_height)
                    .update_width(child_width);
                child_options.min_width = options
                    .min_width
                    .saturating_sub(prefix_width.saturating_add(icon_width))
                    .min(child_width);
                let mut lines = if child_width == 0 {
                    vec![Vec::new()]
                } else {
                    let child_segments = node
                        .label
                        .as_renderable()
                        .render(state.console, &child_options);
                    let has_segments = !child_segments.is_empty();
                    let mut lines =
                        split_lines(child_segments.into_iter().map(Segment::into_owned));
                    // A final newline terminates the preceding row. Earlier
                    // blank rows are actual label content. A child yielding
                    // nothing contributes no row, but may still have children.
                    if lines.last().is_some_and(Vec::is_empty) && (lines.len() > 1 || !has_segments)
                    {
                        lines.pop();
                    }
                    lines
                };
                for segment in lines.iter_mut().flatten() {
                    if !segment.is_control() {
                        let mut style = segment.style.as_ref().map_or_else(
                            || styles.label.clone(),
                            |style| styles.label.combine(style),
                        );
                        if let Some(highlight) = &self.highlight_style {
                            style = style.combine(highlight);
                        }
                        segment.style = Some(style);
                    }
                }
                if node.has_children() && !node.is_expanded() {
                    // Keep structured labels (for example panel borders)
                    // intact by putting the collapsed marker on its own row.
                    lines.push(vec![Segment::new(
                        "[...]",
                        Some(styles.label.combine(&styles.guide)),
                    )]);
                }
                lines.truncate(state.remaining_height);
                for (index, line) in lines.iter_mut().enumerate() {
                    *line = adjust_line_length(std::mem::take(line), child_width, None, false);
                    if let Some(icon) = &icon {
                        line.insert(
                            0,
                            Segment::new(
                                if index == 0 {
                                    crate::cells::set_cell_size(icon, icon_width)
                                } else {
                                    " ".repeat(icon_width)
                                },
                                icon_style.clone(),
                            ),
                        );
                    }
                }
                lines
            }
        }
    }

    fn guides_for_style(guides: TreeGuides, style: &Style) -> TreeGuides {
        match guides {
            TreeGuides::Unicode if style.attributes.contains(Attributes::BOLD) => TreeGuides::Bold,
            TreeGuides::Unicode if style.attributes.contains(Attributes::UNDERLINE2) => {
                TreeGuides::Double
            }
            guides => guides,
        }
    }

    fn guide_segment(guide: &str, guide_style: &Style, label_style: &Style) -> Segment<'static> {
        let mut style = guide_style.clone();
        if style.bgcolor.is_none() {
            style.bgcolor.clone_from(&label_style.bgcolor);
        }
        // These attributes choose the line drawing alphabet. Do not also
        // render bold/double-underlined text over the selected characters.
        style = style.not(Attributes::BOLD | Attributes::UNDERLINE2);
        Segment::new(guide.to_owned(), Some(style))
    }

    /// Walk one branch with a shared ancestor prefix and one frame per level.
    /// Siblings are scheduled on demand so a height limit never queues a whole
    /// hidden subtree or copies every ancestor for each pending node.
    fn render_branch(
        &self,
        node: &TreeNode<'_>,
        is_last: bool,
        inherited: &TreeStyles,
        state: &mut TreeRenderState<'_>,
    ) {
        let mut prefix = Vec::new();
        let mut pending: Vec<TreeRenderBranch<'_, '_>> = Vec::new();
        let mut next = Some((node, is_last, 0usize, inherited.clone()));
        while let Some((node, is_last, depth, inherited)) = next {
            if state.remaining_height == 0 {
                break;
            }
            let styles = self.render_node(node, &prefix, is_last, depth, &inherited, state);
            if state.remaining_height == 0 {
                break;
            }
            let at_depth_limit =
                usize::try_from(self.max_depth).is_ok_and(|maximum| depth >= maximum);
            if node.is_expanded() && !node.children.is_empty() && !at_depth_limit {
                let prefix_len = prefix.len();
                if !(self.show_root && depth == 0) {
                    prefix.push(AncestorGuide {
                        has_more_siblings: !is_last,
                        style: inherited.guide,
                    });
                }
                pending.push(TreeRenderBranch {
                    children: node.children.iter().enumerate(),
                    child_count: node.children.len(),
                    depth: depth.saturating_add(1),
                    styles,
                    prefix_len,
                });
            }

            next = None;
            while let Some(branch) = pending.last_mut() {
                if let Some((index, child)) = branch.children.next() {
                    next = Some((
                        child,
                        index + 1 == branch.child_count,
                        branch.depth,
                        branch.styles.clone(),
                    ));
                    break;
                }
                let prefix_len = branch.prefix_len;
                pending.pop();
                prefix.truncate(prefix_len);
            }
        }
    }

    /// Render one node, retaining only guides that can reach the viewport.
    fn render_node(
        &self,
        node: &TreeNode<'_>,
        prefix_stack: &[AncestorGuide],
        is_last: bool,
        depth: usize,
        inherited: &TreeStyles,
        state: &mut TreeRenderState<'_>,
    ) -> TreeStyles {
        let styles = inherited.for_node(node, state.console);
        let has_branch = depth > 0 || !self.show_root;
        let branch_guides = Self::guides_for_style(state.guides, &inherited.guide);
        let guide_width = crate::cells::cell_len(branch_guides.branch());
        let prefix_width = prefix_stack
            .len()
            .saturating_add(usize::from(has_branch))
            .saturating_mul(guide_width);
        let visible_ancestors = state.options.map_or(prefix_stack.len(), |options| {
            prefix_stack
                .len()
                .min(options.max_width.div_ceil(guide_width))
        });
        let mut ancestor_prefix = Vec::with_capacity(visible_ancestors);
        for ancestor in prefix_stack.iter().take(visible_ancestors) {
            let guides = Self::guides_for_style(state.guides, &ancestor.style);
            let guide = if ancestor.has_more_siblings {
                guides.vertical()
            } else {
                guides.space()
            };
            ancestor_prefix.push(Self::guide_segment(guide, &ancestor.style, &styles.label));
        }

        let lines = self.render_label_lines(node, prefix_width, &styles, state);

        for (index, line) in lines.into_iter().enumerate() {
            let mut rendered = ancestor_prefix.clone();
            if has_branch {
                let guide = match (index == 0, is_last) {
                    (true, true) => branch_guides.last(),
                    (true, false) => branch_guides.branch(),
                    (false, true) => branch_guides.space(),
                    (false, false) => branch_guides.vertical(),
                };
                rendered.push(Self::guide_segment(guide, &inherited.guide, &styles.label));
            }
            rendered.extend(line);
            if let Some(options) = state.options {
                rendered = adjust_line_length(rendered, options.max_width, None, false);
            }
            state.segments.extend(rendered);
            state.segments.push(Segment::line());
            state.remaining_height -= 1;
        }

        styles
    }

    /// Render the tree as a plain string.
    #[must_use]
    pub fn render_plain(&self) -> String {
        self.render()
            .into_iter()
            .map(|seg| seg.text.into_owned())
            .collect()
    }
}

impl Renderable for Tree<'_> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        self.render_with_options(console, Some(options))
    }
}

/// Measure expanded nodes within the depth limit without rendering any labels.
///
/// Text and explicitly measurable labels contribute their natural widths;
/// unmeasured renderables conservatively reserve the available label width.
/// Height clipping remains a render-time decision because it depends on wrapping.
impl RichMeasure for Tree<'_> {
    fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
        if options.max_width == 0 {
            return Measurement::zero();
        }

        let mut pending = Vec::new();
        if self.show_root {
            pending.push((&self.root, 0usize));
        } else if self.root.is_expanded() {
            pending.extend(self.root.children.iter().rev().map(|child| (child, 0)));
        }
        let guides = self.console_guides(console, Some(options));
        let guide_width = crate::cells::cell_len(guides.branch());
        let mut measurement = Measurement::zero();

        while let Some((node, depth)) = pending.pop() {
            if usize::try_from(self.max_depth).is_ok_and(|maximum| depth > maximum) {
                continue;
            }
            let levels = if self.show_root {
                depth
            } else {
                depth.saturating_add(1)
            };
            let prefix_width = levels.saturating_mul(guide_width).min(options.max_width);
            let label_width = options.max_width - prefix_width;
            let mut label_options = options.update_width(label_width);
            label_options.min_width = options
                .min_width
                .saturating_sub(prefix_width)
                .min(label_width);
            label_options.height = None;
            label_options.height_limit = None;
            measurement = measurement.union(
                &node
                    .measure_label(console, &label_options, guides)
                    .add(prefix_width),
            );

            if node.is_expanded() {
                pending.extend(
                    node.children
                        .iter()
                        .rev()
                        .map(|child| (child, depth.saturating_add(1))),
                );
            }
        }

        measurement.with_maximum(options.max_width).normalize()
    }
}

/// Create a tree from a file system-like structure.
///
/// Takes a root path and builds a tree showing the directory structure.
#[must_use]
pub fn file_tree(root: &str, entries: &[(&str, bool)]) -> Tree<'static> {
    let mut root_node = TreeNode::with_icon("📁", root);

    for (path, is_dir) in entries {
        let icon = if *is_dir { "📁" } else { "📄" };
        root_node = root_node.child(TreeNode::with_icon(icon, *path));
    }

    Tree::new(root_node)
}

/// Create an ASCII-style tree.
#[must_use]
pub fn ascii_tree(root: TreeNode<'_>) -> Tree<'_> {
    Tree::new(root).guides(TreeGuides::Ascii)
}

/// Create a rounded-style tree.
#[must_use]
pub fn rounded_tree(root: TreeNode<'_>) -> Tree<'_> {
    Tree::new(root).guides(TreeGuides::Rounded)
}

/// Create a bold-style tree.
#[must_use]
pub fn bold_tree(root: TreeNode<'_>) -> Tree<'_> {
    Tree::new(root).guides(TreeGuides::Bold)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tree_node_new() {
        let node = TreeNode::new("test");
        assert_eq!(node.label().unwrap().plain(), "test");
        assert!(node.children_nodes().is_empty());
        assert!(node.is_expanded());
    }

    #[test]
    fn test_tree_node_with_icon() {
        let node = TreeNode::with_icon("📁", "folder");
        assert_eq!(node.label().unwrap().plain(), "folder");
        assert_eq!(node.get_icon(), Some("📁"));
    }

    #[test]
    fn ascii_fallback_measures_the_icon_used_by_both_kinds_of_label() {
        let console = Console::builder().width(80).build();
        let mut options = console.options();
        let tree = Tree::new(
            TreeNode::with_icon("📁", "src").ascii_icon("[dir]").child(
                TreeNode::from_measurable(Text::new("lib"))
                    .icon("·")
                    .ascii_icon("[file]")
                    .icon_style_name("bold green"),
            ),
        );
        assert_eq!(tree.rich_measure(&console, &options).maximum, 9);
        options.encoding = "US-ASCII".to_string();
        assert_eq!(tree.rich_measure(&console, &options).maximum, 14);
        let segments = Renderable::render(&tree, &console, &options);
        let output: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert_eq!(output, "[dir] src\n`-- [file] lib\n");
        let icon = segments.iter().find(|s| s.text.contains("[file]")).unwrap();
        assert_eq!(
            icon.style.as_ref(),
            Some(&Style::parse("bold green").unwrap())
        );
        assert_eq!(tree.guides(TreeGuides::Ascii).render_plain(), output);
    }

    #[test]
    fn test_tree_node_children() {
        let node = TreeNode::new("root")
            .child(TreeNode::new("child1"))
            .child(TreeNode::new("child2"));
        assert_eq!(node.children_nodes().len(), 2);
        assert!(node.has_children());
    }

    #[test]
    fn test_tree_node_collapsed() {
        let node = TreeNode::new("test").collapsed();
        assert!(!node.is_expanded());
    }

    #[test]
    fn incrementally_built_tree_tracks_removals_and_new_sibling_order() {
        let mut tree = Tree::with_label("workspace");
        let build = tree.add("build");
        build.add("lib");
        build.add("app");
        tree.add(String::from("test")).add("unit");
        let original = tree.clone();
        // Rich Tree.add and a second draw after reversing the root's children.
        assert_eq!(
            tree.render_plain(),
            "workspace\n├── build\n│   ├── lib\n│   └── app\n└── test\n    └── unit\n"
        );

        let branches = tree.root_mut().children_mut();
        branches.reverse();
        branches[1].set_label("compiled");
        branches[1].children_mut().remove(0);
        assert_eq!(
            tree.render_plain(),
            "workspace\n├── test\n│   └── unit\n└── compiled\n    └── app\n"
        );
        assert_eq!(
            original.root().children_nodes()[0].label().unwrap().plain(),
            "build"
        );
        assert_eq!(
            original.root().children_nodes()[0].children_nodes().len(),
            2
        );
    }

    #[test]
    fn replacing_a_branch_label_preserves_children_styles_and_measurement() {
        let console = Console::builder().width(40).build();
        let label = Text::styled("details", Style::new().bold());
        let mut tree = Tree::with_label("root");
        let branch = tree.add(TreeNode::with_icon("*", "old").style(Style::new().italic()));
        branch.add("leaf");
        branch.set_renderable(&label);
        assert_eq!(console.measure(&tree, None).maximum, 40);

        tree.root_mut().children_mut()[0].set_measurable(&label);
        // Four guide cells, two icon cells and the seven-cell label.
        assert_eq!(console.measure(&tree, None).maximum, 13);
        let drawn = Renderable::render(&tree, &console, &console.options());
        let style = drawn
            .iter()
            .find(|s| s.text == "details")
            .unwrap()
            .style
            .as_ref()
            .unwrap();
        assert!(
            style
                .attributes
                .contains(Attributes::BOLD | Attributes::ITALIC)
        );
        assert!(tree.render_plain().contains("leaf"));

        tree.root_mut().children_mut()[0].set_expanded(false);
        assert!(!tree.render_plain().contains("leaf"));
        let branch = &mut tree.root_mut().children_mut()[0];
        branch.set_label("ready");
        branch.set_expanded(true);
        assert_eq!(tree.render_plain(), "root\n└── * ready\n    └── leaf\n");
        assert_eq!(console.measure(&tree, None).maximum, 12);
    }

    #[test]
    fn test_tree_new() {
        let tree = Tree::with_label("root");
        assert!(tree.show_root);
        assert_eq!(tree.guides, TreeGuides::Unicode);
    }

    #[test]
    fn test_tree_guides_ascii() {
        let guides = TreeGuides::Ascii;
        assert_eq!(guides.vertical(), "|   ");
        assert_eq!(guides.branch(), "+-- ");
        assert_eq!(guides.last(), "`-- ");
        assert_eq!(guides.space(), "    ");
    }

    #[test]
    fn test_tree_guides_unicode() {
        let guides = TreeGuides::Unicode;
        assert!(guides.vertical().starts_with('\u{2502}')); // │
        assert!(guides.branch().starts_with('\u{251C}')); // ├
        assert!(guides.last().starts_with('\u{2514}')); // └
    }

    #[test]
    fn test_tree_render_simple() {
        let tree = Tree::with_label("root")
            .child(TreeNode::new("child1"))
            .child(TreeNode::new("child2"));

        let segments = tree.render();
        assert_ne!(segments.len(), 0);

        let plain = tree.render_plain();
        assert!(plain.contains("root"));
        assert!(plain.contains("child1"));
        assert!(plain.contains("child2"));
    }

    #[test]
    fn test_tree_render_preserves_spans() {
        use crate::style::Attributes;

        let mut label = Text::new("root");
        label.stylize(0, 4, Style::new().bold());
        let tree = Tree::new(TreeNode::new(label));

        let segments = tree.render();
        let has_bold = segments.iter().any(|seg| {
            seg.text.contains("root")
                && seg
                    .style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::BOLD))
        });

        assert!(has_bold);
    }

    #[test]
    fn test_tree_render_preserves_multiline_labels_and_spans() {
        use crate::style::Attributes;

        let mut label = Text::new("root\nnode");
        label.stylize_all(Style::new().bold());
        label.stylize(5, 9, Style::new().italic());
        let tree = Tree::new(TreeNode::new(label));

        let rendered = tree.render_plain();
        assert_eq!(rendered, "root\nnode\n");

        let segments = tree.render();
        let has_italic_node = segments.iter().any(|seg| {
            seg.text.contains("node")
                && seg
                    .style
                    .as_ref()
                    .is_some_and(|style| style.attributes.contains(Attributes::ITALIC))
        });
        assert!(has_italic_node);
    }

    #[test]
    fn test_tree_wrapping_preserves_ancestor_and_sibling_guides() {
        let tree = Tree::with_label("root")
            .child(TreeNode::new("alpha beta gamma").child(TreeNode::new("leaf one\nleaf two")))
            .child(TreeNode::new("last\nlast line"));

        // Independently rendered with Python Rich 13.9.4 at these widths.
        for (width, expected) in [
            (
                14,
                "root\n├── alpha beta\n│   gamma\n│   └── leaf \n│       one\n│       leaf \n│       two\n└── last\n    last line\n",
            ),
            (
                20,
                "root\n├── alpha beta gamma\n│   └── leaf one\n│       leaf two\n└── last\n    last line\n",
            ),
        ] {
            let actual: String = tree
                .render_with_width(width)
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(actual, expected, "width {width}");
        }
    }

    #[test]
    fn test_tree_wrap_retains_label_links_and_highlight() {
        use crate::style::Attributes;

        let label = Text::styled(
            "alpha beta gamma",
            Style::new().bold().link("https://example.com"),
        );
        let tree = Tree::with_label("root")
            .child(TreeNode::new(label))
            .highlight_style(Style::new().italic());
        let console = Console::builder().width(10).build();
        let segments = Renderable::render(&tree, &console, &console.options());
        let words: Vec<_> = segments
            .iter()
            .filter(|segment| {
                segment.text.contains("alpha")
                    || segment.text.contains("beta")
                    || segment.text.contains("gamma")
            })
            .collect();
        assert_eq!(words.len(), 3);
        for word in words {
            let style = word.style.as_ref().unwrap();
            assert!(
                style
                    .attributes
                    .contains(Attributes::BOLD | Attributes::ITALIC)
            );
            assert_eq!(style.link.as_deref(), Some("https://example.com"));
        }
        for segment in &segments {
            if segment.text.contains('└') {
                assert!(segment.style.as_ref().unwrap().link.is_none());
            }
        }
    }

    #[test]
    fn test_tree_node_styles_inherit_beneath_labels_without_leaking_between_siblings() {
        let style = |value| Style::parse(value).unwrap();
        let tree = Tree::with_label("root")
            .style(style("bold red link https://branch.example"))
            .child(
                TreeNode::new(Text::styled(
                    "branch",
                    style("not bold green link https://label.example"),
                ))
                .style(style("italic on yellow"))
                .child(TreeNode::new("leaf")),
            )
            .child(TreeNode::new("sibling"));
        let segments = tree.render();
        for (label, expected) in [
            ("root", "bold red link https://branch.example"),
            (
                "branch",
                "not bold italic green on yellow link https://label.example",
            ),
            (
                "leaf",
                "bold italic red on yellow link https://branch.example",
            ),
            ("sibling", "bold red link https://branch.example"),
        ] {
            let segment = segments
                .iter()
                .find(|segment| segment.text == label)
                .unwrap();
            assert_eq!(segment.style.as_ref(), Some(&style(expected)), "{label}");
        }
        for segment in &segments {
            if segment.text.contains(['│', '├', '└']) {
                assert!(segment.style.as_ref().unwrap().link.is_none());
            }
        }

        let highlighted = tree.highlight_style(style("not bold magenta"));
        let segments = highlighted.render();
        for label in ["root", "branch", "leaf", "sibling"] {
            let actual = segments
                .iter()
                .find(|segment| segment.text == label)
                .unwrap()
                .style
                .as_ref()
                .unwrap();
            assert_eq!(actual.color, style("magenta").color);
            assert!(!actual.attributes.contains(Attributes::BOLD));
        }
    }

    #[test]
    fn test_tree_hidden_root_retains_inherited_label_and_branch_styles() {
        let style = |value| Style::parse(value).unwrap();
        let tree = Tree::new(
            TreeNode::new("hidden")
                .style(style("bold red"))
                .guide_style(style("bold cyan"))
                .child(
                    TreeNode::new("branch")
                        .style(style("not bold on blue"))
                        .guide_style(style("not bold underline2 magenta"))
                        .child(TreeNode::new("leaf")),
                )
                .child(TreeNode::new("sibling")),
        )
        .hide_root();
        // Retain this crate's existing hidden-root geometry. The hidden root
        // still supplies styles, without rendering its own label.
        assert_eq!(
            tree.render_plain(),
            "┣━━ branch\n┃   ╚══ leaf\n┗━━ sibling\n"
        );
        let segments = tree.render();
        let leaf = segments
            .iter()
            .find(|segment| segment.text == "leaf")
            .unwrap();
        assert_eq!(leaf.style.as_ref(), Some(&style("not bold red on blue")));
        assert_eq!(
            tree.max_depth(0).render_plain(),
            "┣━━ branch\n┗━━ sibling\n"
        );
    }

    #[test]
    fn test_tree_guide_alphabets_and_backgrounds_follow_branch_style() {
        let style = |value| Style::parse(value).unwrap();
        for guides in [
            TreeGuides::Ascii,
            TreeGuides::Unicode,
            TreeGuides::Bold,
            TreeGuides::Double,
            TreeGuides::Rounded,
        ] {
            let tree = Tree::with_label("root")
                .style(style("on blue"))
                .guides(guides)
                .guide_style(style("bold underline2 green on black"))
                .child(TreeNode::new("child"));
            let segments = tree.render();
            let expected = if guides == TreeGuides::Unicode {
                TreeGuides::Bold
            } else {
                guides
            };
            let guide = segments
                .iter()
                .find(|segment| segment.text == expected.last())
                .unwrap();
            assert_eq!(
                guide.style.as_ref(),
                Some(&style("not bold not underline2 green on black")),
            );
            for width in 0..=12 {
                for line in split_lines(tree.render_with_width(width).into_iter()) {
                    assert!(crate::segment::line_length(&line) <= width);
                }
            }
        }
    }

    #[test]
    fn test_tree_collapsed_markers_use_the_nodes_descendant_guide_style() {
        let style = |value| Style::parse(value).unwrap();
        let tree = Tree::with_label("root")
            .style(style("red on blue"))
            .guide_style(style("green"))
            .child(
                TreeNode::new("text")
                    .guide_style(style("magenta"))
                    .child(TreeNode::new("hidden"))
                    .collapsed(),
            )
            .child(
                TreeNode::from_renderable(Text::new("renderable"))
                    .guide_style(style("yellow"))
                    .child(TreeNode::new("hidden"))
                    .collapsed(),
            );
        let segments = tree.render();
        let markers: Vec<_> = segments
            .iter()
            .filter(|segment| segment.text.contains("[...]"))
            .collect();
        assert_eq!(markers.len(), 2);
        assert_eq!(markers[0].style.as_ref(), Some(&style("magenta on blue")));
        assert_eq!(markers[1].style.as_ref(), Some(&style("yellow on blue")));
        assert!(!tree.render_plain().contains("hidden"));
    }

    #[test]
    fn test_tree_respects_small_widths_for_all_guides_and_unicode() {
        for guides in [
            TreeGuides::Ascii,
            TreeGuides::Unicode,
            TreeGuides::Bold,
            TreeGuides::Double,
            TreeGuides::Rounded,
        ] {
            let tree = Tree::new(
                TreeNode::with_icon("📁", "root 世界")
                    .child(TreeNode::new("中日\ne\u{301}").child(TreeNode::new("leaf")))
                    .child(TreeNode::new("next")),
            )
            .guides(guides);
            for width in 0..=24 {
                let rendered = tree.render_with_width(width);
                if width == 0 {
                    assert_eq!(rendered, Vec::<Segment<'_>>::new());
                } else {
                    for line in crate::segment::split_lines(rendered.into_iter()) {
                        assert!(line.iter().map(Segment::cell_length).sum::<usize>() <= width);
                    }
                }
            }
        }
    }

    #[test]
    fn test_tree_continuation_lines_preserve_empty_lines_and_collapsed_state() {
        let tree = Tree::with_label("root")
            .child(TreeNode::new("first\n\nthird"))
            .child(
                TreeNode::new("closed")
                    .child(TreeNode::new("secret"))
                    .collapsed(),
            );
        assert_eq!(
            tree.render_plain(),
            "root\n├── first\n│   \n│   third\n└── closed [...]\n"
        );
        let hidden = Tree::new(
            TreeNode::new("root")
                .child(TreeNode::new("secret"))
                .collapsed(),
        )
        .hide_root();
        assert_eq!(hidden.render(), Vec::<Segment<'_>>::new());
    }

    #[test]
    fn test_tree_uses_enclosing_console_overflow_options() {
        let tree = Tree::with_label("root").child(TreeNode::new("abcdefghijk"));
        let console = Console::builder().width(12).build();
        let options = ConsoleOptions {
            no_wrap: Some(true),
            overflow: Some(crate::text::OverflowMethod::Ellipsis),
            ..console.options()
        };
        let rendered: String = Renderable::render(&tree, &console, &options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(rendered, "root\n└── abcde...\n");
    }

    #[test]
    fn test_tree_nested_renderables_match_python_reference_on_resize() {
        use crate::r#box::SQUARE;
        use crate::renderables::{Column, Panel, Table};

        let table = Table::new()
            .box_style(&SQUARE)
            .show_header(false)
            .padding(0, 0)
            .expand(true)
            .with_column(Column::new(""))
            .with_row_cells(["alpha beta"])
            .with_row_cells(["two"]);
        let panel = Panel::default().square().padding(0).with_renderable(&table);
        let tree = Tree::with_label("root")
            .child(TreeNode::from_renderable(&panel).child(TreeNode::new("leaf")))
            .child(TreeNode::from_renderable(
                Panel::from_text("tail").square().padding(0),
            ));

        // Captured independently from Python Rich v13.9.4, commit 43d3b047:
        // Tree("root").add(Panel(table, box=SQUARE, padding=0)), with the
        // same expanding, headerless, zero-padding Table and leaf/tail nodes.
        for (width, expected) in [
            (
                14,
                concat!(
                    "root\n",
                    "├── ┌────────┐\n",
                    "│   │┌──────┐│\n",
                    "│   ││alpha ││\n",
                    "│   ││beta  ││\n",
                    "│   ││two   ││\n",
                    "│   │└──────┘│\n",
                    "│   └────────┘\n",
                    "│   └── leaf\n",
                    "└── ┌────────┐\n",
                    "    │tail    │\n",
                    "    └────────┘\n",
                ),
            ),
            (
                18,
                concat!(
                    "root\n",
                    "├── ┌────────────┐\n",
                    "│   │┌──────────┐│\n",
                    "│   ││alpha beta││\n",
                    "│   ││two       ││\n",
                    "│   │└──────────┘│\n",
                    "│   └────────────┘\n",
                    "│   └── leaf\n",
                    "└── ┌────────────┐\n",
                    "    │tail        │\n",
                    "    └────────────┘\n",
                ),
            ),
            (
                24,
                concat!(
                    "root\n",
                    "├── ┌──────────────────┐\n",
                    "│   │┌────────────────┐│\n",
                    "│   ││alpha beta      ││\n",
                    "│   ││two             ││\n",
                    "│   │└────────────────┘│\n",
                    "│   └──────────────────┘\n",
                    "│   └── leaf\n",
                    "└── ┌──────────────────┐\n",
                    "    │tail              │\n",
                    "    └──────────────────┘\n",
                ),
            ),
        ] {
            let console = Console::builder().width(width).build();
            let actual: String = Renderable::render(&tree, &console, &console.options())
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(actual, expected, "width {width}");
            let cloned: String = tree
                .clone()
                .render_with_width(width)
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(cloned, expected, "cloned tree at width {width}");
        }
    }

    #[test]
    fn test_tree_renderable_labels_use_active_theme_and_preserve_links() {
        use crate::style::Attributes;
        use crate::theme::Theme;

        let label = String::from("[project.ready]ready[/]");
        let node = TreeNode::from_renderable(label.as_str());
        assert!(node.label().is_none());
        let tree = Tree::with_label("root")
            .style(Style::parse("italic red on blue").unwrap())
            .child(node);
        let theme = Theme::new(
            Some(
                [(
                    "project.ready".to_owned(),
                    Style::new().bold().link("https://example.com/status"),
                )]
                .into_iter()
                .collect(),
            ),
            true,
        );
        let console = Console::builder()
            .width(12)
            .theme(theme)
            .highlight(false)
            .build();
        let segments = Renderable::render(&tree, &console, &console.options());
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "root\n└── ready\n");
        let ready = segments
            .iter()
            .find(|segment| segment.text == "ready")
            .unwrap();
        let style = ready.style.as_ref().unwrap();
        assert!(style.attributes.contains(Attributes::BOLD));
        assert!(style.attributes.contains(Attributes::ITALIC));
        assert_eq!(style.color, Style::parse("red").unwrap().color);
        assert_eq!(style.bgcolor, Style::parse("on blue").unwrap().bgcolor);
        assert_eq!(style.link.as_deref(), Some("https://example.com/status"));
        let guide = segments
            .iter()
            .find(|segment| segment.text == "└── ")
            .unwrap();
        assert!(guide.style.as_ref().unwrap().link.is_none());
    }

    #[test]
    fn test_tree_renderable_multiline_icons_and_collapsed_markers() {
        use crate::style::Attributes;

        struct Lines;
        impl Renderable for Lines {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                vec![Segment::new(
                    "first\n\nthird\n",
                    Some(Style::new().bold().link("https://example.com")),
                )]
            }
        }

        let tree = Tree::with_label("root")
            .child(
                TreeNode::from_renderable(Lines)
                    .icon("📁")
                    .child(TreeNode::new("hidden"))
                    .collapsed(),
            )
            .child(TreeNode::new("last"))
            .highlight_style(Style::new().italic());
        let segments = tree.render_with_width(16);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(
            plain,
            "root\n├── 📁 first\n│      \n│      third\n│      [...]\n└── last\n"
        );
        for word in ["first", "third"] {
            let segment = segments
                .iter()
                .find(|segment| segment.text == word)
                .unwrap();
            let style = segment.style.as_ref().unwrap();
            assert!(
                style
                    .attributes
                    .contains(Attributes::BOLD | Attributes::ITALIC)
            );
            assert_eq!(style.link.as_deref(), Some("https://example.com"));
        }
        for segment in &segments {
            if segment.text.contains('│') || segment.text.contains('📁') {
                assert!(segment.style.as_ref().unwrap().link.is_none());
            }
        }
    }

    #[test]
    fn test_tree_distinguishes_empty_renderables_from_blank_rows() {
        struct Raw(Option<&'static str>);
        impl Renderable for Raw {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                self.0
                    .into_iter()
                    .map(|text| Segment::new(text, None))
                    .collect()
            }
        }

        // Independently checked against Rich 13.9.4 custom renderables that
        // yield no segments, an empty Segment, or explicit newline Segments.
        for (label, expected) in [
            (None, "root\n│   └── leaf\n└── last\n"),
            (Some(""), "root\n├── \n│   └── leaf\n└── last\n"),
            (Some("\n"), "root\n├── \n│   └── leaf\n└── last\n"),
            (Some("\n\n"), "root\n├── \n│   \n│   └── leaf\n└── last\n"),
        ] {
            let tree = Tree::with_label("root")
                .child(TreeNode::from_renderable(Raw(label)).child(TreeNode::new("leaf")))
                .child(TreeNode::new("last"));
            let actual: String = tree
                .render_with_width(20)
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(actual, expected, "label {label:?}");
        }
    }

    #[test]
    fn test_tree_renderable_height_is_a_flow_limit() {
        use crate::renderables::Panel;

        let root_panel = Panel::from_text("root").square().padding(0);
        let tree = Tree::from_renderable(&root_panel)
            .child(TreeNode::from_renderable(
                Panel::from_text("child").square().padding(0),
            ))
            .child(TreeNode::new("last"));
        let console = Console::builder().width(12).height(1).build();
        let full: String = Renderable::render(&tree, &console, &console.options())
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(
            full,
            concat!(
                "┌──────────┐\n",
                "│root      │\n",
                "└──────────┘\n",
                "├── ┌──────┐\n",
                "│   │child │\n",
                "│   └──────┘\n",
                "└── last\n",
            )
        );
        for height in 0..=8 {
            let options = ConsoleOptions {
                height: Some(height),
                max_height: height,
                ..console.options()
            };
            let actual: String = Renderable::render(&tree, &console, &options)
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            let expected: String = full.split_inclusive('\n').take(height).collect();
            assert_eq!(actual, expected, "height {height}");
        }
    }

    #[test]
    fn test_tree_forwards_remaining_width_and_height_to_borrowed_child() {
        use std::sync::Mutex;

        type RecordedConstraints = (usize, usize, Option<usize>, usize);

        struct Allocation<'a> {
            expected_console: &'a Console,
            seen: Mutex<Vec<RecordedConstraints>>,
        }
        impl Renderable for Allocation<'_> {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert!(std::ptr::eq(console, self.expected_console));
                self.seen.lock().unwrap().push((
                    options.min_width,
                    options.max_width,
                    options.height,
                    options.render_height(),
                ));
                vec![Segment::new("x".repeat(options.max_width), None)]
            }
        }

        let console = Console::builder().width(16).build();
        let child = Allocation {
            expected_console: &console,
            seen: Mutex::new(Vec::new()),
        };
        let tree = Tree::with_label("root").child(TreeNode::from_renderable(&child).icon("📁"));
        let options = ConsoleOptions {
            min_width: 16,
            height: Some(4),
            max_height: 4,
            ..console.options()
        };
        let plain: String = Renderable::render(&tree, &console, &options)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "root\n└── 📁 xxxxxxxxx\n");
        assert_eq!(*child.seen.lock().unwrap(), vec![(9, 9, None, 3)]);
    }

    #[test]
    fn test_tree_does_not_render_invisible_labels() {
        struct Invisible;
        impl Renderable for Invisible {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("a label outside its allocated space must not render");
            }
        }

        let tree = Tree::with_label("root").child(TreeNode::from_renderable(Invisible));
        let console = Console::builder().width(20).build();
        for height in [0, 1] {
            let options = ConsoleOptions {
                height: Some(height),
                ..console.options()
            };
            let actual: String = Renderable::render(&tree, &console, &options)
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect();
            assert_eq!(actual, if height == 0 { "" } else { "root\n" });
        }
        assert_eq!(tree.render_with_width(0), Vec::<Segment<'_>>::new());
        // The branch consumes the full width, leaving no space for the child.
        let plain: String = tree
            .render_with_width(4)
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "root\n└── \n");
        let hidden = Tree::new(
            TreeNode::from_renderable(Invisible)
                .child(TreeNode::from_renderable(Invisible))
                .collapsed(),
        )
        .hide_root();
        assert_eq!(hidden.render(), Vec::<Segment<'_>>::new());
    }

    #[test]
    fn test_tree_renderable_labels_stay_within_small_unicode_widths() {
        use crate::renderables::Panel;

        let tree = Tree::from_renderable(Panel::default().with_renderable(Text::new("root 世界")))
            .child(
                TreeNode::from_renderable(
                    Panel::default().with_renderable(Text::new("中日\ne\u{301}")),
                )
                .icon("📁")
                .child(TreeNode::from_renderable(Text::new("leaf"))),
            )
            .child(TreeNode::new("next"));
        for width in 0..=24 {
            let segments = tree.render_with_width(width);
            if width == 0 {
                assert_eq!(segments, Vec::<Segment<'_>>::new());
            }
            for line in split_lines(segments.into_iter()) {
                assert!(
                    line.iter().map(Segment::cell_length).sum::<usize>() <= width,
                    "width {width}"
                );
            }
        }
    }

    #[test]
    fn test_tree_measurement_accounts_for_guides_words_and_viewport() {
        let tree = Tree::with_label("root")
            .child(TreeNode::new("alpha beta").child(TreeNode::new("leaf one")))
            .child(TreeNode::new("last"));
        let console = Console::builder().width(20).build();

        // Rich 13.9.4's measurement uses the widest word/line plus four
        // cells per level: "leaf" + 8 and "leaf one" + 8 are the bounds.
        for width in [0, 4, 8, 12, 14, 20] {
            let options = console.options().update_width(width);
            let expected = Measurement::new(12, 16).with_maximum(width);
            assert_eq!(tree.rich_measure(&console, &options), expected);
            assert_eq!(console.measure(&tree, Some(options)), expected);
        }
    }

    #[test]
    fn test_tree_measurement_includes_unicode_tabs_and_collapse_markers() {
        let console = Console::builder().width(40).build();
        let tree = Tree::with_label("this hidden root must not widen the tree")
            .hide_root()
            .child(
                TreeNode::with_icon("📁", "x")
                    .child(TreeNode::new("this collapsed child is also invisible"))
                    .collapsed(),
            );
        // The visible row is "└── 📁 x [...]": the longest word is "[...]".
        assert_eq!(console.measure(&tree, None), Measurement::new(9, 14));

        let mut label = Text::new("x\tz\n中");
        label.tab_size = 4;
        let tree = Tree::new(TreeNode::new(label));
        assert_eq!(console.measure(&tree, None), Measurement::new(2, 5));
        assert_eq!(
            console.measure(&Tree::with_label("   "), None),
            Measurement::exact(3)
        );
    }

    #[test]
    fn test_tree_measured_labels_forward_console_and_never_render_to_measure() {
        use std::sync::Mutex;
        use std::sync::atomic::{AtomicUsize, Ordering};

        type RecordedMeasurementConstraints = (usize, usize, Option<usize>);

        struct Measured<'a> {
            console: &'a Console,
            measurements: Mutex<Vec<RecordedMeasurementConstraints>>,
            renders: AtomicUsize,
        }

        impl RichMeasure for Measured<'_> {
            fn rich_measure(&self, console: &Console, options: &ConsoleOptions) -> Measurement {
                assert!(std::ptr::eq(console, self.console));
                self.measurements.lock().unwrap().push((
                    options.min_width,
                    options.max_width,
                    options.height,
                ));
                Measurement::new(2, 6)
            }
        }

        impl Renderable for Measured<'_> {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                assert!(std::ptr::eq(console, self.console));
                assert_eq!((options.min_width, options.max_width), (9, 9));
                assert_eq!(options.height, None);
                self.renders.fetch_add(1, Ordering::Relaxed);
                vec![Segment::new(
                    "abcdef",
                    Some(Style::new().bold().link("https://example.com")),
                )]
            }
        }

        let console = Console::builder().width(16).build();
        let label = Measured {
            console: &console,
            measurements: Mutex::new(Vec::new()),
            renders: AtomicUsize::new(0),
        };
        let node = TreeNode::from_measurable(&label).icon("📁");
        assert!(node.label().is_none());
        let tree = Tree::with_label("root").child(node);
        let options = ConsoleOptions {
            min_width: 16,
            height: Some(4),
            ..console.options()
        };

        let cloned = tree
            .clone()
            .style(Style::parse("italic red on blue").unwrap())
            .guide_style(Style::parse("bold green").unwrap());
        for candidate in [&tree, &cloned] {
            assert_eq!(
                console.measure(candidate, Some(options.clone())),
                Measurement::new(9, 13)
            );
        }
        assert_eq!(label.renders.load(Ordering::Relaxed), 0);
        assert_eq!(
            *label.measurements.lock().unwrap(),
            vec![(9, 9, None), (9, 9, None)]
        );

        let styled_segments = Renderable::render(&cloned, &console, &options);
        let styled_content = styled_segments
            .iter()
            .find(|segment| segment.text == "abcdef")
            .unwrap();
        let styled_icon = styled_segments
            .iter()
            .find(|segment| segment.text == "📁 ")
            .unwrap();
        assert_eq!(
            styled_content.style.as_ref(),
            Some(&Style::parse("bold italic red on blue link https://example.com").unwrap()),
        );
        assert_eq!(
            styled_icon.style.as_ref(),
            Some(&Style::parse("italic red on blue").unwrap()),
        );

        let segments = Renderable::render(&tree, &console, &options);
        let plain: String = segments
            .iter()
            .map(|segment| segment.text.as_ref())
            .collect();
        assert_eq!(plain, "root\n└── 📁 abcdef\n");
        assert_eq!(label.renders.load(Ordering::Relaxed), 2);
        let content = segments
            .iter()
            .find(|segment| segment.text == "abcdef")
            .unwrap();
        assert_eq!(
            content.style.as_ref().unwrap().link.as_deref(),
            Some("https://example.com")
        );
    }

    #[test]
    fn test_tree_measurement_skips_hidden_labels_and_zero_width() {
        struct Invisible;
        impl Renderable for Invisible {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("measurement must not render labels");
            }
        }
        impl RichMeasure for Invisible {
            fn rich_measure(&self, _: &Console, _: &ConsoleOptions) -> Measurement {
                panic!("a hidden label must not be measured");
            }
        }

        let console = Console::builder().width(40).build();
        let collapsed = Tree::new(
            TreeNode::new("closed")
                .child(TreeNode::from_measurable(Invisible))
                .collapsed(),
        );
        assert_eq!(console.measure(&collapsed, None), Measurement::new(6, 12));
        let depth_limited = Tree::with_label("r")
            .child(TreeNode::new("kid").child(TreeNode::from_measurable(Invisible)))
            .max_depth(1);
        assert_eq!(console.measure(&depth_limited, None), Measurement::exact(7));

        let hidden_root = Tree::from_measurable(Invisible)
            .child(TreeNode::new("visible"))
            .hide_root();
        assert_eq!(console.measure(&hidden_root, None), Measurement::exact(11));
        let hidden_tree = Tree::new(
            TreeNode::from_measurable(Invisible)
                .child(TreeNode::from_measurable(Invisible))
                .collapsed(),
        )
        .hide_root();
        assert_eq!(console.measure(&hidden_tree, None), Measurement::zero());

        let no_width = Tree::from_measurable(Invisible);
        assert_eq!(
            console.measure(&no_width, Some(console.options().update_width(0))),
            Measurement::zero()
        );
        let guides_only = Tree::with_label("r").child(TreeNode::from_measurable(Invisible));
        assert_eq!(
            console.measure(&guides_only, Some(console.options().update_width(4))),
            Measurement::exact(4)
        );
    }

    #[test]
    fn test_tree_unmeasured_labels_use_conservative_width_without_rendering() {
        struct Unknown;
        impl Renderable for Unknown {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("an unknown measurement must not trigger a speculative render");
            }
        }

        let console = Console::builder().width(20).build();
        let tree = Tree::with_label("r").child(TreeNode::from_renderable(Unknown));
        assert_eq!(console.measure(&tree, None), Measurement::new(4, 20));
    }

    #[test]
    fn test_measured_trees_pack_automatically_in_columns_and_reflow() {
        use crate::renderables::Columns;

        let left = Tree::with_label("L").child(TreeNode::new("one"));
        let right = Tree::with_label("R").child(TreeNode::new("two"));
        let columns = Columns::default()
            .push_measurable(&left)
            .push_measurable(&right)
            .gutter(1)
            .expand(false);

        let lines = |width| -> Vec<String> {
            columns
                .render(width)
                .iter()
                .map(|line| line.iter().map(|segment| segment.text.as_ref()).collect())
                .collect()
        };
        assert_eq!(lines(15), vec!["L       R      ", "└── one └── two"]);
        assert_eq!(lines(14), vec!["L      ", "└── one", "R      ", "└── two"]);
    }

    #[test]
    fn test_tree_measured_collapse_markers_and_narrow_icons_are_bounded() {
        struct Short;
        impl Renderable for Short {
            fn render<'a>(&'a self, _: &Console, _: &ConsoleOptions) -> Vec<Segment<'a>> {
                panic!("measurement must not render a label");
            }
        }
        impl RichMeasure for Short {
            fn rich_measure(&self, _: &Console, _: &ConsoleOptions) -> Measurement {
                Measurement::new(1, 2)
            }
        }

        let console = Console::builder().width(20).build();
        let tree = Tree::new(
            TreeNode::from_measurable(Short)
                .icon("📁")
                .child(TreeNode::new("hidden"))
                .collapsed(),
        );
        // The marker is a separate five-cell row, with a three-cell icon column.
        for width in 0..=12 {
            assert_eq!(
                console.measure(&tree, Some(console.options().update_width(width))),
                Measurement::exact(width.min(8))
            );
        }
    }

    #[test]
    fn test_tree_render_nested() {
        let tree =
            Tree::with_label("root").child(TreeNode::new("parent").child(TreeNode::new("child")));

        let plain = tree.render_plain();
        assert!(plain.contains("root"));
        assert!(plain.contains("parent"));
        assert!(plain.contains("child"));
    }

    #[test]
    fn test_tree_hide_root() {
        let tree = Tree::with_label("root")
            .hide_root()
            .child(TreeNode::new("visible"));

        let plain = tree.render_plain();
        assert!(!plain.contains("root"));
        assert!(plain.contains("visible"));
    }

    #[test]
    fn test_tree_collapsed_node() {
        let tree = Tree::with_label("root").child(
            TreeNode::new("collapsed")
                .collapsed()
                .child(TreeNode::new("hidden")),
        );

        let plain = tree.render_plain();
        assert!(plain.contains("collapsed"));
        assert!(plain.contains("[...]"));
        assert!(!plain.contains("hidden"));
    }

    #[test]
    fn test_tree_max_depth() {
        let tree = Tree::with_label("root")
            .max_depth(1)
            .child(TreeNode::new("level1").child(TreeNode::new("level2")));

        let plain = tree.render_plain();
        assert!(plain.contains("root"));
        assert!(plain.contains("level1"));
        assert!(!plain.contains("level2"));
    }

    #[test]
    fn test_tree_ascii_style() {
        let tree = ascii_tree(TreeNode::new("root").child(TreeNode::new("child")));

        let plain = tree.render_plain();
        assert!(plain.contains("+--") || plain.contains("`--"));
    }

    #[test]
    fn test_tree_with_icons() {
        let tree = Tree::with_label("project")
            .child(TreeNode::with_icon("📁", "src"))
            .child(TreeNode::with_icon("📄", "README.md"));

        let plain = tree.render_plain();
        assert!(plain.contains("📁"));
        assert!(plain.contains("📄"));
        assert!(plain.contains("src"));
        assert!(plain.contains("README.md"));
    }

    #[test]
    fn test_file_tree() {
        let tree = file_tree("project", &[("src", true), ("Cargo.toml", false)]);

        let plain = tree.render_plain();
        assert!(plain.contains("project"));
        assert!(plain.contains("src"));
        assert!(plain.contains("Cargo.toml"));
    }

    #[test]
    fn test_tree_complex_structure() {
        let tree = Tree::with_label("root")
            .child(
                TreeNode::new("branch1")
                    .child(TreeNode::new("leaf1"))
                    .child(TreeNode::new("leaf2")),
            )
            .child(
                TreeNode::new("branch2")
                    .child(TreeNode::new("sub-branch").child(TreeNode::new("deep-leaf"))),
            )
            .child(TreeNode::new("leaf3"));

        let plain = tree.render_plain();

        // Verify all nodes are present
        assert!(plain.contains("root"));
        assert!(plain.contains("branch1"));
        assert!(plain.contains("branch2"));
        assert!(plain.contains("leaf1"));
        assert!(plain.contains("leaf2"));
        assert!(plain.contains("leaf3"));
        assert!(plain.contains("sub-branch"));
        assert!(plain.contains("deep-leaf"));
    }

    #[test]
    fn test_tree_empty_root() {
        // Tree with just an empty root
        let tree = Tree::with_label("");
        let plain = tree.render_plain();
        // Should render without panic
        // Just verify it doesn't panic - the test passing is proof enough
        let _ = plain;
    }

    #[test]
    fn test_tree_single_node() {
        let tree = Tree::with_label("single");
        let plain = tree.render_plain();
        assert!(plain.contains("single"));
        // Should have no guide characters at root
        assert!(!plain.contains("├──"));
        assert!(!plain.contains("└──"));
    }

    #[test]
    fn test_tree_wide_unicode_labels() {
        // Test with CJK characters (each is 2 cells wide)
        let tree = Tree::with_label("项目") // "project" in Chinese
            .child(TreeNode::new("源代码")) // "source code"
            .child(TreeNode::new("文档")); // "documentation"

        let plain = tree.render_plain();
        assert!(plain.contains("项目"));
        assert!(plain.contains("源代码"));
        assert!(plain.contains("文档"));
    }

    #[test]
    fn test_tree_emoji_labels() {
        let tree = Tree::with_label("📁 Root")
            .child(TreeNode::new("📄 File"))
            .child(TreeNode::new("🔧 Config"));

        let plain = tree.render_plain();
        assert!(plain.contains("📁"));
        assert!(plain.contains("📄"));
        assert!(plain.contains("🔧"));
    }

    #[test]
    fn test_tree_guides_bold() {
        let guides = TreeGuides::Bold;
        assert_eq!(guides.vertical(), "┃   ");
        assert_eq!(guides.branch(), "┣━━ ");
        assert_eq!(guides.last(), "┗━━ ");
        assert_eq!(guides.space(), "    ");
    }

    #[test]
    fn test_tree_guides_double() {
        let guides = TreeGuides::Double;
        assert_eq!(guides.vertical(), "║   ");
        assert_eq!(guides.branch(), "╠══ ");
        assert_eq!(guides.last(), "╚══ ");
        assert_eq!(guides.space(), "    ");
    }

    #[test]
    fn test_tree_guides_rounded() {
        let guides = TreeGuides::Rounded;
        assert_eq!(guides.vertical(), "│   ");
        assert_eq!(guides.branch(), "├── ");
        assert_eq!(guides.last(), "╰── "); // Rounded uses ╰
        assert_eq!(guides.space(), "    ");
    }
}
