//! Tree renderable.
//!
//! This module provides tree components for displaying hierarchical data
//! in the terminal with configurable guide characters and styles.

use crate::console::{Console, ConsoleOptions};
use crate::renderables::Renderable;
use crate::segment::{Segment, adjust_line_length};
use crate::style::Style;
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

/// A node in the tree.
#[derive(Debug, Clone)]
pub struct TreeNode {
    /// The label for this node.
    label: Text,
    /// Child nodes.
    children: Vec<TreeNode>,
    /// Whether this node is expanded (children visible).
    expanded: bool,
    /// Optional icon to display before the label.
    icon: Option<String>,
    /// Style for the icon.
    icon_style: Style,
}

impl TreeNode {
    /// Create a new tree node with a label.
    ///
    /// Passing a `&str` uses `Text::new()` and does **NOT** parse markup.
    /// For styled labels, pass a pre-styled `Text` (e.g. from
    /// [`crate::markup::render_or_plain`]).
    #[must_use]
    pub fn new(label: impl Into<Text>) -> Self {
        Self {
            label: label.into(),
            children: Vec::new(),
            expanded: true,
            icon: None,
            icon_style: Style::new(),
        }
    }

    /// Create a new tree node with an icon and label.
    ///
    /// Passing a `&str` uses `Text::new()` and does **NOT** parse markup.
    /// For styled labels, pass a pre-styled `Text` (e.g. from
    /// [`crate::markup::render_or_plain`]).
    #[must_use]
    pub fn with_icon(icon: impl Into<String>, label: impl Into<Text>) -> Self {
        Self {
            label: label.into(),
            children: Vec::new(),
            expanded: true,
            icon: Some(icon.into()),
            icon_style: Style::new(),
        }
    }

    /// Add a child node.
    #[must_use]
    pub fn child(mut self, node: TreeNode) -> Self {
        self.children.push(node);
        self
    }

    /// Add multiple child nodes.
    #[must_use]
    pub fn children(mut self, nodes: impl IntoIterator<Item = TreeNode>) -> Self {
        self.children.extend(nodes);
        self
    }

    /// Set the icon for this node.
    #[must_use]
    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    /// Set the icon style.
    #[must_use]
    pub fn icon_style(mut self, style: Style) -> Self {
        self.icon_style = style;
        self
    }

    /// Set whether this node is expanded.
    #[must_use]
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = expanded;
        self
    }

    /// Collapse this node (hide children).
    #[must_use]
    pub fn collapsed(self) -> Self {
        self.expanded(false)
    }

    /// Get the label text.
    #[must_use]
    pub fn label(&self) -> &Text {
        &self.label
    }

    /// Get the children.
    #[must_use]
    pub fn children_nodes(&self) -> &[TreeNode] {
        &self.children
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
}

/// A tree for displaying hierarchical data.
#[derive(Debug, Clone)]
pub struct Tree {
    /// The root node.
    root: TreeNode,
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

impl Default for Tree {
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

impl Tree {
    /// Create a new tree with the given root node.
    #[must_use]
    pub fn new(root: TreeNode) -> Self {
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

    /// Set the guide style.
    #[must_use]
    pub fn guides(mut self, guides: TreeGuides) -> Self {
        self.guides = guides;
        self
    }

    /// Set the style for guide characters.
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
    pub fn child(mut self, node: TreeNode) -> Self {
        self.root.children.push(node);
        self
    }

    /// Add multiple children to the root.
    #[must_use]
    pub fn children(mut self, nodes: impl IntoIterator<Item = TreeNode>) -> Self {
        self.root.children.extend(nodes);
        self
    }

    /// Render the tree without a width constraint, preserving multiline labels.
    #[must_use]
    pub fn render(&self) -> Vec<Segment<'_>> {
        self.render_with_options(None)
    }

    /// Render the tree within a cell width, wrapping labels after their guides.
    ///
    /// Continuation lines keep the ancestor guides and label styles. A width of
    /// zero produces no output; guides are cropped if they fill the whole width.
    #[must_use]
    pub fn render_with_width(&self, width: usize) -> Vec<Segment<'_>> {
        self.render_with_options(Some(&ConsoleOptions {
            max_width: width,
            ..ConsoleOptions::default()
        }))
    }

    fn render_with_options(&self, options: Option<&ConsoleOptions>) -> Vec<Segment<'static>> {
        if options.is_some_and(|options| options.max_width == 0) {
            return Vec::new();
        }
        let mut segments = Vec::new();
        let prefix_stack: Vec<bool> = Vec::new();

        if self.show_root {
            self.render_node(&self.root, &mut segments, &prefix_stack, true, 0, options);
        } else if self.root.is_expanded() {
            // Render children directly
            let children = &self.root.children;
            for (i, child) in children.iter().enumerate() {
                let is_last = i == children.len() - 1;
                self.render_node(child, &mut segments, &prefix_stack, is_last, 0, options);
            }
        }

        segments
    }

    fn node_label(&self, node: &TreeNode) -> Text {
        let mut label = Text::new("");
        label.justify = node.label.justify;
        label.overflow = node.label.overflow;
        label.no_wrap = node.label.no_wrap;
        label.tab_size = node.label.tab_size;
        if let Some(icon) = node.get_icon() {
            label.append_styled(&format!("{icon} "), node.icon_style.clone());
        }

        // Resolve the label's overlapping spans before prepending an icon so
        // that its base style and hyperlinks remain confined to the label.
        for segment in node.label.render("") {
            let mut style = segment.style.unwrap_or_default();
            if let Some(highlight) = &self.highlight_style {
                style = style.combine(highlight);
            }
            label.append_styled(segment.text.as_ref(), style);
        }
        if node.has_children() && !node.is_expanded() {
            label.append_styled(" [...]", self.guide_style.clone());
        }
        label
    }

    /// Render a single node and its children recursively.
    #[expect(
        clippy::cast_possible_wrap,
        reason = "tree depth will never exceed isize::MAX"
    )]
    fn render_node(
        &self,
        node: &TreeNode,
        segments: &mut Vec<Segment<'static>>,
        prefix_stack: &[bool],
        is_last: bool,
        depth: usize,
        options: Option<&ConsoleOptions>,
    ) {
        // Check depth limit
        if self.max_depth >= 0 && depth as isize > self.max_depth {
            return;
        }

        let mut ancestor_prefix = Vec::with_capacity(prefix_stack.len());
        for &has_more_siblings in prefix_stack {
            let guide = if has_more_siblings {
                self.guides.vertical()
            } else {
                self.guides.space()
            };
            ancestor_prefix.push(Segment::new(
                guide.to_owned(),
                Some(self.guide_style.clone()),
            ));
        }

        let has_branch = depth > 0 || !self.show_root;
        let prefix_width = ancestor_prefix
            .iter()
            .map(Segment::cell_length)
            .sum::<usize>()
            + if has_branch {
                crate::cells::cell_len(self.guides.branch())
            } else {
                0
            };
        let mut label = self.node_label(node);
        let lines = if let Some(options) = options {
            label.overflow = options.overflow.unwrap_or(label.overflow);
            label.no_wrap = options.no_wrap.unwrap_or(label.no_wrap);
            label.justify = options.justify.unwrap_or(label.justify);
            label.wrap(options.max_width.saturating_sub(prefix_width))
        } else {
            label.expand_tabs(label.tab_size).split_lines()
        };

        for (index, mut line) in lines.into_iter().enumerate() {
            let mut rendered = ancestor_prefix.clone();
            if has_branch {
                let guide = match (index == 0, is_last) {
                    (true, true) => self.guides.last(),
                    (true, false) => self.guides.branch(),
                    (false, true) => self.guides.space(),
                    (false, false) => self.guides.vertical(),
                };
                rendered.push(Segment::new(
                    guide.to_owned(),
                    Some(self.guide_style.clone()),
                ));
            }
            if let Some(options) = options {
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
            rendered.extend(line.render("").into_iter().map(Segment::into_owned));
            if let Some(options) = options {
                rendered = adjust_line_length(rendered, options.max_width, None, false);
            }
            segments.extend(rendered);
            segments.push(Segment::line());
        }

        // Render children if expanded
        if node.is_expanded() {
            let children = &node.children;
            let mut new_prefix_stack = prefix_stack.to_vec();
            if !(self.show_root && depth == 0) {
                new_prefix_stack.push(!is_last);
            }

            for (i, child) in children.iter().enumerate() {
                let child_is_last = i == children.len() - 1;
                self.render_node(
                    child,
                    segments,
                    &new_prefix_stack,
                    child_is_last,
                    depth + 1,
                    options,
                );
            }
        }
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

impl Renderable for Tree {
    fn render<'a>(&'a self, _console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        self.render_with_options(Some(options))
    }
}

/// Create a tree from a file system-like structure.
///
/// Takes a root path and builds a tree showing the directory structure.
#[must_use]
pub fn file_tree(root: &str, entries: &[(&str, bool)]) -> Tree {
    let mut root_node = TreeNode::with_icon("📁", root);

    for (path, is_dir) in entries {
        let icon = if *is_dir { "📁" } else { "📄" };
        root_node = root_node.child(TreeNode::with_icon(icon, *path));
    }

    Tree::new(root_node)
}

/// Create an ASCII-style tree.
#[must_use]
pub fn ascii_tree(root: TreeNode) -> Tree {
    Tree::new(root).guides(TreeGuides::Ascii)
}

/// Create a rounded-style tree.
#[must_use]
pub fn rounded_tree(root: TreeNode) -> Tree {
    Tree::new(root).guides(TreeGuides::Rounded)
}

/// Create a bold-style tree.
#[must_use]
pub fn bold_tree(root: TreeNode) -> Tree {
    Tree::new(root).guides(TreeGuides::Bold)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tree_node_new() {
        let node = TreeNode::new("test");
        assert_eq!(node.label().plain(), "test");
        assert!(node.children_nodes().is_empty());
        assert!(node.is_expanded());
    }

    #[test]
    fn test_tree_node_with_icon() {
        let node = TreeNode::with_icon("📁", "folder");
        assert_eq!(node.label().plain(), "folder");
        assert_eq!(node.get_icon(), Some("📁"));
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
