//! Layout - split the terminal into rows/columns with nested regions.

use std::{
    collections::HashMap,
    fmt::Write as _,
    io,
    ops::{Index, IndexMut},
    sync::{Arc, Mutex},
};

use crate::console::{Console, ConsoleOptions};
use crate::measure::{Measurement, RichMeasure};
use crate::renderables::{Renderable, Tree, TreeNode};
use crate::segment::Segment;
use crate::style::Style;
use crate::sync::lock_recover;
use crate::text::{JustifyMethod, OverflowMethod, Text};

/// Rectangular region of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl Region {
    #[must_use]
    pub const fn new(x: usize, y: usize, width: usize, height: usize) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Whether this rectangle contains the given zero-based terminal cell.
    #[must_use]
    pub const fn contains(self, x: usize, y: usize) -> bool {
        x >= self.x && y >= self.y && x - self.x < self.width && y - self.y < self.height
    }
}

/// A visible layout node's allocation in a particular viewport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutRegion {
    /// Optional name supplied to [`Layout::name`]. Names need not be unique.
    pub name: Option<String>,
    /// Absolute terminal cells relative to the top left of the viewport.
    pub region: Region,
    /// True if this node displays its content or placeholder in this allocation.
    pub is_leaf: bool,
}

/// Geometry of one layout tree at one viewport size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LayoutMap {
    regions: Vec<LayoutRegion>,
}

impl LayoutMap {
    /// All visible nodes, including unnamed panes, in depth-first tree order.
    #[must_use]
    pub fn regions(&self) -> &[LayoutRegion] {
        &self.regions
    }

    /// Find the first visible node with this name, as in [`Layout::refresh_screen`].
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Region> {
        self.regions
            .iter()
            .find(|pane| pane.name.as_deref() == Some(name))
            .map(|pane| pane.region)
    }

    /// Find the leaf occupying a cell. Space left over after fixed-size panes
    /// and coordinates outside the viewport have no leaf.
    #[must_use]
    pub fn leaf_at(&self, x: usize, y: usize) -> Option<&LayoutRegion> {
        self.regions
            .iter()
            .find(|pane| pane.is_leaf && pane.region.contains(x, y))
    }
}

/// Layout splitter direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutSplitter {
    Row,
    Column,
}

impl LayoutSplitter {
    fn divide<'a, 'b>(
        self,
        children: &[&'b Layout<'a>],
        region: Region,
    ) -> Vec<(Region, &'b Layout<'a>)> {
        match self {
            Self::Row => divide_row(children, region),
            Self::Column => divide_column(children, region),
        }
    }
}

/// Layout node.
///
/// Cloning copies the layout tree and shares its renderable contents. Each
/// copy can change its geometry or replace a pane independently. Use
/// [`Self::shared`] for handles that update the same live dashboard.
/// Pane contents may own or borrow application data for `'a`. Owned layouts
/// can use `Layout<'static>` when retained by a [`Live`](crate::live::Live).
#[derive(Clone)]
pub struct Layout<'a> {
    renderable: Option<Arc<dyn Renderable + Send + Sync + 'a>>,
    name: Option<String>,
    size: Option<usize>,
    minimum_size: usize,
    ratio: usize,
    visible: bool,
    splitter: LayoutSplitter,
    children: Vec<Layout<'a>>,
}

impl Default for Layout<'_> {
    fn default() -> Self {
        Self {
            renderable: None,
            name: None,
            size: None,
            minimum_size: 1,
            ratio: 1,
            visible: true,
            splitter: LayoutSplitter::Column,
            children: Vec::new(),
        }
    }
}

impl<'a> Layout<'a> {
    /// Create a new empty Layout.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a Layout from an owned or borrowed renderable.
    #[must_use]
    pub fn from_renderable<R>(renderable: R) -> Self
    where
        R: Renderable + Send + Sync + 'a,
    {
        Self {
            renderable: Some(Arc::new(renderable)),
            ..Self::default()
        }
    }

    /// Share this dashboard between its renderer and application workers.
    #[must_use]
    pub fn shared(self) -> SharedLayout<'a> {
        SharedLayout::new(self)
    }

    /// Set the layout name.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Set fixed size (width or height, depending on splitter).
    #[must_use]
    pub fn size(mut self, size: usize) -> Self {
        self.set_size(Some(size));
        self
    }

    /// Change a pane's fixed size without replacing its content or children.
    ///
    /// The size is a width in a row split and a height in a column split.
    /// `None` restores flexible allocation using the ratio and minimum size.
    /// A fixed size still respects the minimum when space permits. Redraw the
    /// full layout after changing its geometry.
    pub fn set_size(&mut self, size: Option<usize>) {
        self.size = size;
    }

    /// Set minimum size.
    #[must_use]
    pub fn minimum_size(mut self, minimum_size: usize) -> Self {
        self.set_minimum_size(minimum_size);
        self
    }

    /// Change a pane's minimum size, clamping zero to one cell.
    ///
    /// Minimums are clipped when the available region is too small to satisfy
    /// them. Redraw the full layout after changing this constraint.
    pub fn set_minimum_size(&mut self, minimum_size: usize) {
        self.minimum_size = minimum_size.max(1);
    }

    /// Set flex ratio.
    #[must_use]
    pub fn ratio(mut self, ratio: usize) -> Self {
        self.set_ratio(ratio);
        self
    }

    /// Change a pane's flexible allocation ratio, clamping zero to one.
    ///
    /// A fixed size takes precedence until cleared with `set_size(None)`.
    /// Redraw the full layout after changing this constraint.
    pub fn set_ratio(&mut self, ratio: usize) {
        self.ratio = ratio.max(1);
    }

    /// Set visibility.
    #[must_use]
    pub fn visible(mut self, visible: bool) -> Self {
        self.set_visible(visible);
        self
    }

    /// Show or hide a pane while retaining its content and children.
    ///
    /// Hidden panes remain accessible by name, do not render their content,
    /// and leave their space available to visible siblings. Redraw the full
    /// layout after a visibility change; `refresh_screen` only repaints a
    /// named region and cannot move its siblings.
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Return this pane's visibility flag.
    ///
    /// A visible pane can still be hidden by an ancestor or receive an empty
    /// region when its parent has insufficient space.
    #[must_use]
    pub const fn is_visible(&self) -> bool {
        self.visible
    }

    /// Set the layout renderable.
    #[must_use]
    pub fn renderable<R>(mut self, renderable: R) -> Self
    where
        R: Renderable + Send + Sync + 'a,
    {
        self.renderable = Some(Arc::new(renderable));
        self
    }

    /// Update the layout content.
    pub fn update<R>(&mut self, renderable: R)
    where
        R: Renderable + Send + Sync + 'a,
    {
        self.renderable = Some(Arc::new(renderable));
    }

    /// Split into child layouts with explicit splitter.
    pub fn split(&mut self, layouts: Vec<Layout<'a>>, splitter: LayoutSplitter) {
        self.splitter = splitter;
        self.children = layouts;
    }

    /// Split horizontally (row).
    pub fn split_row(&mut self, layouts: Vec<Layout<'a>>) {
        self.split(layouts, LayoutSplitter::Row);
    }

    /// Split vertically (column).
    pub fn split_column(&mut self, layouts: Vec<Layout<'a>>) {
        self.split(layouts, LayoutSplitter::Column);
    }

    /// Add children to an existing split.
    pub fn add_split(&mut self, layouts: Vec<Layout<'a>>) {
        self.children.extend(layouts);
    }

    /// Remove all children.
    pub fn unsplit(&mut self) {
        self.children.clear();
    }

    /// Get a child layout by name.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&Self> {
        if self.name.as_deref() == Some(name) {
            return Some(self);
        }
        for child in &self.children {
            if let Some(found) = child.get(name) {
                return Some(found);
            }
        }
        None
    }

    /// Get a mutable child layout by name.
    pub fn get_mut(&mut self, name: &str) -> Option<&mut Self> {
        if self.name.as_deref() == Some(name) {
            return Some(self);
        }
        for child in &mut self.children {
            if let Some(found) = child.get_mut(name) {
                return Some(found);
            }
        }
        None
    }

    fn visible_children(&self) -> Vec<&Self> {
        self.children.iter().filter(|c| c.visible).collect()
    }

    fn child_regions(&self, region: Region) -> Vec<(Region, &Self)> {
        let children = self.visible_children();
        if children.is_empty() {
            return Vec::new();
        }
        self.splitter.divide(&children, region)
    }

    /// Inspect the full split hierarchy, including hidden panes and their descendants.
    ///
    /// The returned tree owns the names, sizes and visibility annotations. It never
    /// renders or retains pane contents. Split arrows and child guides use the
    /// active console's `layout.tree.row` and `layout.tree.column` styles.
    ///
    /// ```
    /// use rich_rust::prelude::*;
    ///
    /// let mut dashboard = Layout::new().name("dashboard");
    /// dashboard.split_row(vec![
    ///     Layout::new().name("menu").size(12),
    ///     Layout::new().name("body").ratio(2),
    /// ]);
    /// Console::new().print_renderable(&dashboard.tree());
    /// let view = dashboard.tree_for_size(80, 24);
    /// assert!(view.render_plain().contains("68x24 @ (12,0)"));
    /// ```
    #[must_use]
    pub fn tree(&self) -> Tree<'static> {
        Tree::new(self.tree_node(None, true))
    }

    /// Annotate [`Self::tree`] with each visible pane's actual allocation.
    ///
    /// Rectangles are shown as `widthxheight @ (x,y)` in zero-based terminal
    /// cells, including panes squeezed to zero cells. The viewport under
    /// inspection is independent of the width used to print the tree.
    #[must_use]
    pub fn tree_for_size(&self, width: usize, height: usize) -> Tree<'static> {
        Tree::new(self.tree_node(Some(Region::new(0, 0, width, height)), true))
    }

    fn tree_node(&self, region: Option<Region>, ancestors_visible: bool) -> TreeNode<'static> {
        let visible = ancestors_visible && self.visible;
        let region = region.filter(|_| visible);
        let (kind, icon, ascii, style) = match self.splitter {
            LayoutSplitter::Row => ("row", "⬌", "<>", "layout.tree.row"),
            LayoutSplitter::Column => ("column", "⬍", "^v", "layout.tree.column"),
        };
        let split = !self.children.is_empty();
        let mut label = String::from(if split { kind } else { "pane" });
        if let Some(name) = &self.name {
            // Debug quoting keeps control characters and embedded newlines
            // inside the label, even when names originate outside the program.
            let _ = write!(label, " {name:?}");
        }
        if !self.visible {
            label.push_str(" [hidden]");
        } else if !ancestors_visible {
            label.push_str(" [hidden by parent]");
        } else if split && !self.children.iter().any(Self::is_visible) {
            label.push_str(" [leaf]");
        }
        if let Some(size) = self.size {
            let _ = write!(label, " size={size}");
        } else if self.ratio != 1 {
            let _ = write!(label, " ratio={}", self.ratio);
        }
        if self.minimum_size != 1 || self.size == Some(0) {
            let _ = write!(label, " min={}", self.minimum_size);
        }
        if let Some(Region {
            x,
            y,
            width,
            height,
        }) = region
        {
            let _ = write!(label, " {width}x{height} @ ({x},{y})");
        }
        let mut node = TreeNode::new(label);
        if !visible {
            node = node.style(Style::new().dim());
        }
        if split {
            node = node
                .icon(icon)
                .ascii_icon(ascii)
                .icon_style_name(style)
                .guide_style_name(style);
            // Pair by position, never by name. Duplicate and unnamed panes
            // still have distinct rectangles. Hidden panes consume no entries.
            let mut allocations = region.map(|area| self.child_regions(area).into_iter());
            for child in &self.children {
                let area = if child.visible {
                    allocations
                        .as_mut()
                        .and_then(Iterator::next)
                        .map(|(area, _)| area)
                } else {
                    None
                };
                node.add(child.tree_node(area, visible));
            }
        }
        node
    }

    /// Compute pane locations for a viewport without rendering any content.
    /// Map a mouse position to a named pane or inspect split allocations after
    /// a resize. The returned map owns its names and remains valid after edits.
    ///
    /// Hidden subtrees are excluded. Visible nodes squeezed to a zero width
    /// or height retain their allocation but cannot be hit. When all children
    /// are hidden, the parent displays its own content and becomes a leaf.
    ///
    /// ```
    /// use rich_rust::renderables::{Layout, Region};
    ///
    /// let mut layout = Layout::new();
    /// layout.split_row(vec![Layout::new().name("menu").size(12), Layout::new().name("body")]);
    /// let map = layout.region_map(80, 24);
    /// assert_eq!(map.get("menu"), Some(Region::new(0, 0, 12, 24)));
    /// assert_eq!(map.leaf_at(12, 0).unwrap().name.as_deref(), Some("body"));
    /// ```
    #[must_use]
    pub fn region_map(&self, width: usize, height: usize) -> LayoutMap {
        let mut regions = Vec::new();
        self.collect_regions(Region::new(0, 0, width, height), &mut regions);
        LayoutMap { regions }
    }

    fn collect_regions(&self, region: Region, regions: &mut Vec<LayoutRegion>) {
        if self.visible {
            let children = self.child_regions(region);
            regions.push(LayoutRegion {
                name: self.name.clone(),
                region,
                is_leaf: children.is_empty(),
            });
            for (area, child) in children {
                child.collect_regions(area, regions);
            }
        }
    }

    fn find_region(&self, name: &str, region: Region) -> Option<(&Self, Region)> {
        if !self.visible {
            return None;
        }
        if self.name.as_deref() == Some(name) {
            return Some((self, region));
        }
        self.child_regions(region)
            .into_iter()
            .find_map(|(area, child)| child.find_region(name, area))
    }

    /// Repaint a named pane of a full-screen layout on the active alternate screen.
    ///
    /// After drawing the full layout, update a leaf with `layout["name"].update(...)`
    /// and call this method on the root. It also accepts a named split to repaint a
    /// whole subtree. Shorter content clears the previous contents of that region.
    /// Redraw the full layout when the screen size or split geometry changes.
    ///
    /// Returns the rectangle repainted, in zero-based screen cells. An unknown or
    /// hidden name returns `NotFound`. An inactive screen returns `Unsupported`.
    /// A resize or screen switch during rendering returns `Interrupted`.
    pub fn refresh_screen(&self, console: &Console, name: &str) -> io::Result<Region> {
        let session = console.screen_session()?;
        let options = console.options();
        let bounds = Region::new(0, 0, options.size.width, options.size.height);
        let (target, region) = self.find_region(name, bounds).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("no visible layout named {name:?}"),
            )
        })?;
        console.paint_screen_regions(
            session,
            options.size,
            [(region, target)],
            |region, target| target.render_region(console, &options, region),
        )?;
        Ok(region)
    }

    /// Repaint related panes in one terminal write sequence and flush.
    ///
    /// Returns the rectangles in the caller's order, including duplicates.
    /// A selected subtree renders once even if its descendants are also requested.
    /// Names use the first visible match in tree order. A missing or hidden name
    /// fails before any child renders. A resize or screen switch during rendering
    /// discards the entire prepared update. An I/O error during delivery may
    /// leave partial output on the terminal.
    pub fn refresh_screen_many(
        &self,
        console: &Console,
        names: &[&str],
    ) -> io::Result<Vec<Region>> {
        let session = console.screen_session()?;
        let options = console.options();
        let bounds = Region::new(0, 0, options.size.width, options.size.height);
        let mut pending = HashMap::<&str, Vec<usize>>::new();
        for (index, &name) in names.iter().enumerate() {
            pending.entry(name).or_default().push(index);
        }
        let mut result = vec![Region::new(0, 0, 0, 0); names.len()];
        let mut paint = Vec::new();
        let mut stack = vec![(bounds, self, false)];
        while let Some((region, pane, covered)) = stack.pop() {
            if pending.is_empty() {
                break;
            }
            if !pane.visible {
                continue;
            }
            let selected = pane.name.as_deref().and_then(|name| pending.remove(name));
            let cover_children = covered || selected.is_some();
            if let Some(indices) = selected {
                for index in indices {
                    result[index] = region;
                }
                if !covered {
                    paint.push((region, pane));
                }
            }
            if !pending.is_empty() {
                stack.extend(
                    pane.child_regions(region)
                        .into_iter()
                        .rev()
                        .map(|(area, child)| (area, child, cover_children)),
                );
            }
        }
        if let Some(missing) = names.iter().find(|name| pending.contains_key(**name)) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no visible layout named {missing:?}"),
            ));
        }
        console.paint_screen_regions(session, options.size, paint, |region, pane| {
            pane.render_region(console, &options, region)
        })?;
        Ok(result)
    }

    fn render_region(
        &self,
        console: &Console,
        options: &ConsoleOptions,
        region: Region,
    ) -> Vec<Vec<Segment<'static>>> {
        let visible_height = region.height.min(options.render_height());
        if visible_height == 0 {
            return Vec::new();
        }
        if !self.visible || region.width == 0 {
            return blank_lines(region.width, visible_height);
        }

        let child_regions = self.child_regions(region);
        if child_regions.is_empty() {
            return self.render_leaf(console, options, region);
        }

        let mut lines: Vec<Vec<Segment<'static>>> = Vec::new();
        let mut filled_width = 0;
        for (child_region, child) in child_regions {
            // Divide the complete allocation so clipping cannot move split
            // boundaries. Only children intersecting the prefix need render.
            let remaining = visible_height.saturating_sub(child_region.y - region.y);
            if remaining == 0 {
                break;
            }
            let child_options = options
                .update_dimensions(child_region.width, child_region.height)
                .update_height_limit(remaining.min(child_region.height));
            let child_lines = child.render_region(console, &child_options, child_region);
            match self.splitter {
                // Child rows already fill exactly their allocated width and
                // visible height. Vertical splits concatenate these blocks.
                LayoutSplitter::Column => lines.extend(child_lines),
                LayoutSplitter::Row => {
                    filled_width += child_region.width;
                    if lines.is_empty() {
                        lines = child_lines;
                    } else {
                        for (row, child_row) in lines.iter_mut().zip(child_lines) {
                            row.extend(child_row);
                        }
                    }
                }
            }
        }

        // If every child has a fixed size, its siblings may leave some of
        // the parent's width or height unused. Paint that tail with spaces.
        if self.splitter == LayoutSplitter::Row && filled_width < region.width {
            let filler = Segment::new(" ".repeat(region.width - filled_width), None);
            for line in &mut lines {
                line.push(filler.clone());
            }
        } else if lines.len() < visible_height {
            lines.resize(
                visible_height,
                vec![Segment::new(" ".repeat(region.width), None)],
            );
        }
        lines
    }

    fn render_leaf(
        &self,
        console: &Console,
        options: &ConsoleOptions,
        region: Region,
    ) -> Vec<Vec<Segment<'static>>> {
        let options = options.update_dimensions(region.width, region.height);
        if let Some(renderable) = &self.renderable {
            return console.render_lines(renderable.as_ref(), &options, None, true, false);
        }
        let segments = placeholder_segments(self.name.as_deref(), region.width, region.height);
        Console::render_segment_lines(segments, &options, None, true, false)
    }
}

/// A thread-safe layout handle for a continuously running dashboard.
///
/// Clone the handle into [`Live`](crate::live::Live), then update named panes
/// through any remaining clone. Mutations apply atomically to the current tree,
/// using the same first matching name as [`Layout::get_mut`]. A missing name
/// returns [`io::ErrorKind::NotFound`].
///
/// Rendering copies one coherent tree of geometry and renderable references,
/// then releases the layout lock before calling child renderers. Updates made
/// during a render appear in later snapshots. Retired content and subtrees are
/// also dropped after releasing the lock, allowing their destructors to update
/// another pane. Snapshot copies share renderable objects but do not copy their
/// underlying content.
///
/// Redraw the full layout after changing size, ratio, visibility or splits.
/// [`Self::refresh_screen`] repaints the named region from its snapshot and
/// follows the same geometry rules as [`Layout::refresh_screen`].
/// Borrowed contents remain valid for `'a`, including across scoped worker
/// threads. A snapshot retains that data lifetime independently of the handle
/// that produced it. Use owned `SharedLayout<'static>` contents with Live.
///
/// ```
/// use rich_rust::prelude::*;
///
/// let mut layout = Layout::new().name("dashboard");
/// layout.split_column(vec![
///     Layout::from_renderable(Text::new("Starting")).name("status").size(1),
///     Layout::from_renderable(Text::new("Waiting")).name("body"),
/// ]);
/// let dashboard = layout.shared();
/// let live = Live::new(Console::new().shared()).renderable(dashboard.clone());
/// dashboard.update("status", Text::new("Ready"))?;
/// live.start(true)?;
/// dashboard.update("body", Text::new("Completed"))?;
/// live.refresh()?;
/// live.stop()?;
/// # Ok::<(), std::io::Error>(())
/// ```
#[derive(Clone)]
pub struct SharedLayout<'a> {
    state: Arc<Mutex<SharedLayoutState<'a>>>,
}

struct SharedLayoutState<'a> {
    layout: Layout<'a>,
    revision: u64,
}

impl<'a> SharedLayout<'a> {
    /// Create a shared handle from a configured layout tree.
    #[must_use]
    pub fn new(layout: Layout<'a>) -> Self {
        Self {
            state: Arc::new(Mutex::new(SharedLayoutState {
                layout,
                revision: 0,
            })),
        }
    }

    /// Copy the current geometry while retaining references to pane contents.
    ///
    /// Editing this snapshot affects the copy. Use this handle's named methods
    /// to update the shared dashboard.
    #[must_use]
    pub fn snapshot(&self) -> Layout<'a> {
        lock_recover(&self.state).layout.clone()
    }

    /// Inspect one coherent dashboard state with [`Layout::tree`].
    /// The returned snapshot is independent of subsequent dashboard edits.
    #[must_use]
    pub fn tree(&self) -> Tree<'static> {
        self.snapshot().tree()
    }

    /// Inspect the current splits and allocations with [`Layout::tree_for_size`].
    #[must_use]
    pub fn tree_for_size(&self, width: usize, height: usize) -> Tree<'static> {
        self.snapshot().tree_for_size(width, height)
    }

    /// Compute [`Layout::region_map`] from one coherent dashboard state.
    #[must_use]
    pub fn region_map(&self, width: usize, height: usize) -> LayoutMap {
        lock_recover(&self.state).layout.region_map(width, height)
    }

    /// Publish related changes to pane contents, geometry, or the split tree together.
    ///
    /// The callback edits a private snapshot and runs once, without holding
    /// the dashboard lock. Readers continue to see the previous dashboard
    /// until the complete edit commits. An error or panic discards the edit.
    /// If another writer publishes in the meantime, this returns
    /// [`io::ErrorKind::WouldBlock`] and preserves the other writer's changes.
    /// A caller may retry against a fresh snapshot. Renderables in a snapshot
    /// share their underlying values, so changes to a renderable's own interior
    /// state and other callback side effects are outside this transaction.
    ///
    /// ```
    /// use rich_rust::renderables::Layout;
    /// use rich_rust::text::Text;
    ///
    /// let mut root = Layout::new();
    /// root.split_row(vec![Layout::new().name("status"), Layout::new().name("result")]);
    /// let dashboard = root.shared();
    /// dashboard.try_edit(|layout| {
    ///     layout["status"].update(Text::new("Complete"));
    ///     layout["result"].update(Text::new("42 records"));
    ///     Ok(())
    /// })?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn try_edit<T>(
        &self,
        edit: impl FnOnce(&mut Layout<'a>) -> io::Result<T>,
    ) -> io::Result<T> {
        let (mut draft, revision) = {
            let state = lock_recover(&self.state);
            (state.layout.clone(), state.revision)
        };
        let value = edit(&mut draft)?;
        {
            let mut state = lock_recover(&self.state);
            if state.revision != revision {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "shared layout changed during edit",
                ));
            }
            std::mem::swap(&mut state.layout, &mut draft);
            state.revision = state.revision.wrapping_add(1);
        }
        // Replaced renderables can run application code in Drop.
        drop(draft);
        Ok(value)
    }

    // Only library-defined closures enter this helper. Returning replaced
    // values lets callers drop arbitrary renderables after the guard is gone.
    fn edit<T>(&self, name: &str, edit: impl FnOnce(&mut Layout<'a>) -> T) -> io::Result<T> {
        let mut state = lock_recover(&self.state);
        let pane = state.layout.get_mut(name).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("no layout named {name:?}"))
        })?;
        let result = edit(pane);
        state.revision = state.revision.wrapping_add(1);
        Ok(result)
    }

    /// Replace a named pane's contents, retaining its geometry and children.
    pub fn update<R>(&self, name: &str, renderable: R) -> io::Result<()>
    where
        R: Renderable + Send + Sync + 'a,
    {
        let renderable = Arc::new(renderable);
        self.edit(name, |pane| pane.renderable.replace(renderable))
            .map(drop)
    }

    /// Set a fixed width or height; `None` restores flexible sizing.
    pub fn set_size(&self, name: &str, size: Option<usize>) -> io::Result<()> {
        self.edit(name, |pane| pane.set_size(size))
    }

    /// Change a minimum size, clamping zero to one cell.
    pub fn set_minimum_size(&self, name: &str, minimum_size: usize) -> io::Result<()> {
        self.edit(name, |pane| pane.set_minimum_size(minimum_size))
    }

    /// Change a flexible allocation ratio, clamping zero to one.
    pub fn set_ratio(&self, name: &str, ratio: usize) -> io::Result<()> {
        self.edit(name, |pane| pane.set_ratio(ratio))
    }

    /// Show or hide a pane while retaining its contents and descendants.
    pub fn set_visible(&self, name: &str, visible: bool) -> io::Result<()> {
        self.edit(name, |pane| pane.set_visible(visible))
    }

    /// Replace a named pane's children and splitting direction.
    pub fn split(
        &self,
        name: &str,
        layouts: Vec<Layout<'a>>,
        splitter: LayoutSplitter,
    ) -> io::Result<()> {
        self.edit(name, |pane| {
            pane.splitter = splitter;
            std::mem::replace(&mut pane.children, layouts)
        })
        .map(drop)
    }

    /// Replace a named pane's children with a horizontal split.
    pub fn split_row(&self, name: &str, layouts: Vec<Layout<'a>>) -> io::Result<()> {
        self.split(name, layouts, LayoutSplitter::Row)
    }

    /// Replace a named pane's children with a vertical split.
    pub fn split_column(&self, name: &str, layouts: Vec<Layout<'a>>) -> io::Result<()> {
        self.split(name, layouts, LayoutSplitter::Column)
    }

    /// Append children using the named pane's existing splitting direction.
    pub fn add_split(&self, name: &str, layouts: Vec<Layout<'a>>) -> io::Result<()> {
        self.edit(name, |pane| pane.add_split(layouts))
    }

    /// Remove a pane's children and expose its retained renderable again.
    pub fn unsplit(&self, name: &str) -> io::Result<()> {
        self.edit(name, |pane| std::mem::take(&mut pane.children))
            .map(drop)
    }

    /// Repaint a named pane from one snapshot of the shared layout.
    ///
    /// Redraw the complete layout after geometry changes before refreshing
    /// individual panes. A concurrent mutation may follow this snapshot;
    /// subsequent rendering observes that newer state.
    pub fn refresh_screen(&self, console: &Console, name: &str) -> io::Result<Region> {
        self.snapshot().refresh_screen(console, name)
    }

    /// Repaint multiple named panes from one snapshot, including edits made
    /// together by [`Self::try_edit`]. Child renderers run without the layout
    /// lock. See [`Layout::refresh_screen_many`] for lookup and delivery rules.
    pub fn refresh_screen_many(
        &self,
        console: &Console,
        names: &[&str],
    ) -> io::Result<Vec<Region>> {
        self.snapshot().refresh_screen_many(console, names)
    }
}

impl<'a> From<Layout<'a>> for SharedLayout<'a> {
    fn from(layout: Layout<'a>) -> Self {
        Self::new(layout)
    }
}

impl Renderable for SharedLayout<'_> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        self.snapshot()
            .render(console, options)
            .into_iter()
            .map(Segment::into_owned)
            .collect()
    }
}

impl RichMeasure for SharedLayout<'_> {
    fn rich_measure(&self, _console: &Console, options: &ConsoleOptions) -> Measurement {
        Measurement::exact(options.max_width)
    }
}

impl Renderable for Layout<'_> {
    fn render<'a>(&'a self, console: &Console, options: &ConsoleOptions) -> Vec<Segment<'a>> {
        let width = options.max_width;
        let height = options
            .height
            .unwrap_or(options.size.height)
            .min(options.max_height);
        let region = Region::new(0, 0, width, height);
        let lines = self.render_region(console, options, region);

        let mut segments: Vec<Segment<'static>> = Vec::new();
        for (idx, mut line) in lines.into_iter().enumerate() {
            segments.append(&mut line);
            if idx + 1 < height {
                segments.push(Segment::line());
            }
        }

        segments.into_iter().collect()
    }
}

impl RichMeasure for Layout<'_> {
    fn rich_measure(&self, _console: &Console, options: &ConsoleOptions) -> Measurement {
        Measurement::exact(options.max_width)
    }
}

impl<'a> Index<&str> for Layout<'a> {
    type Output = Layout<'a>;

    fn index(&self, name: &str) -> &Self::Output {
        self.get(name).unwrap_or_else(|| {
            panic!("Layout not found: {name}");
        })
    }
}

impl IndexMut<&str> for Layout<'_> {
    fn index_mut(&mut self, name: &str) -> &mut Self::Output {
        self.get_mut(name).unwrap_or_else(|| {
            panic!("Layout not found: {name}");
        })
    }
}

fn blank_lines(width: usize, height: usize) -> Vec<Vec<Segment<'static>>> {
    let filler = vec![Segment::new(" ".repeat(width), None)];
    (0..height).map(|_| filler.clone()).collect()
}

fn placeholder_segments(name: Option<&str>, width: usize, height: usize) -> Vec<Segment<'static>> {
    let label = if let Some(name) = name {
        format!("{name} ({width} x {height})")
    } else {
        format!("({width} x {height})")
    };
    let mut text = Text::new(label);
    text.overflow = OverflowMethod::Ellipsis;
    text.justify = JustifyMethod::Center;
    text.pad(width, JustifyMethod::Center);
    text.render("")
        .into_iter()
        .map(Segment::into_owned)
        .collect()
}

fn divide_row<'a, 'b>(
    children: &[&'b Layout<'a>],
    region: Region,
) -> Vec<(Region, &'b Layout<'a>)> {
    let widths = ratio_resolve(region.width, children);
    let mut result = Vec::new();
    let mut offset = 0;
    for (child, width) in children.iter().zip(widths) {
        let child_region = Region::new(region.x + offset, region.y, width, region.height);
        result.push((child_region, *child));
        offset += width;
    }
    result
}

fn divide_column<'a, 'b>(
    children: &[&'b Layout<'a>],
    region: Region,
) -> Vec<(Region, &'b Layout<'a>)> {
    let heights = ratio_resolve(region.height, children);
    let mut result = Vec::new();
    let mut offset = 0;
    for (child, height) in children.iter().zip(heights) {
        let child_region = Region::new(region.x, region.y + offset, region.width, height);
        result.push((child_region, *child));
        offset += height;
    }
    result
}

fn ratio_resolve(total: usize, children: &[&Layout<'_>]) -> Vec<usize> {
    let mins: Vec<usize> = children.iter().map(|child| child.minimum_size).collect();
    let mut sizes: Vec<Option<usize>> = children
        .iter()
        .map(|child| child.size.map(|size| size.max(child.minimum_size)))
        .collect();

    loop {
        let flexible: Vec<usize> = sizes
            .iter()
            .enumerate()
            .filter_map(|(index, size)| size.is_none().then_some(index))
            .collect();
        if flexible.is_empty() {
            break;
        }

        // Use wide intermediates: several perfectly valid usize sizes or ratios
        // may add up to more than usize::MAX even when the viewport is tiny.
        let fixed_total: u128 = sizes.iter().flatten().map(|&size| size as u128).sum();
        let remaining = (total as u128).saturating_sub(fixed_total);
        if remaining == 0 {
            for index in flexible {
                sizes[index] = Some(mins[index]);
            }
            break;
        }
        let total_ratio: u128 = flexible
            .iter()
            .map(|&index| children[index].ratio as u128)
            .sum();

        // Minimums are constraints, not a base allocation added to each ratio.
        // Freeze one binding minimum, then recompute the remaining proportions.
        if let Some(&index) = flexible.iter().find(|&&index| {
            remaining * children[index].ratio as u128 / total_ratio < mins[index] as u128
        }) {
            sizes[index] = Some(mins[index]);
            continue;
        }

        let mut carry = 0;
        for index in flexible {
            let numerator = remaining * children[index].ratio as u128;
            let mut size = numerator / total_ratio;
            let remainder = numerator % total_ratio;
            // Carry the fractional cell forward without ever adding two
            // potentially large u128 remainders or rounding past the budget.
            if remainder >= total_ratio - carry {
                size += 1;
                carry = remainder - (total_ratio - carry);
            } else {
                carry += remainder;
            }
            sizes[index] = Some(usize::try_from(size).expect("a share fits in the viewport"));
        }
        break;
    }

    let sizes = sizes.into_iter().map(Option::unwrap_or_default).collect();
    clamp_sizes(sizes, &mins, total)
}

fn clamp_sizes(mut sizes: Vec<usize>, mins: &[usize], total: usize) -> Vec<usize> {
    let sum: u128 = sizes.iter().map(|&size| size as u128).sum();
    let total = total as u128;
    if sum <= total {
        return sizes;
    }

    // Preserve the existing clipping order when constraints cannot fit, but
    // remove whole rounds at once. Runtime must not grow with discarded cells.
    let excess = shrink_sizes(&mut sizes, mins, sum - total, true);
    if excess > 0 {
        shrink_sizes(&mut sizes, &vec![0; mins.len()], excess, false);
    }
    sizes
}

fn shrink_sizes(sizes: &mut [usize], floors: &[usize], excess: u128, reverse: bool) -> u128 {
    let capacities: Vec<usize> = sizes
        .iter()
        .zip(floors)
        .map(|(&size, &floor)| size.saturating_sub(floor))
        .collect();
    let capacity: u128 = capacities.iter().map(|&value| value as u128).sum();
    let target = excess.min(capacity);
    let mut low = 0;
    let mut high = capacities.iter().copied().max().unwrap_or(0);
    while low < high {
        let middle = low + (high - low) / 2 + (high - low) % 2;
        let removed: u128 = capacities
            .iter()
            .map(|&value| value.min(middle) as u128)
            .sum();
        if removed <= target {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    let mut remaining = target;
    for (size, &capacity) in sizes.iter_mut().zip(&capacities) {
        let removed = capacity.min(low);
        *size -= removed;
        remaining -= removed as u128;
    }
    for offset in 0..sizes.len() {
        if remaining == 0 {
            break;
        }
        let index = if reverse {
            sizes.len() - 1 - offset
        } else {
            offset
        };
        if capacities[index] > low {
            sizes[index] -= 1;
            remaining -= 1;
        }
    }
    excess - target
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderables::Panel;
    use crate::segment::split_lines;

    #[test]
    fn tree_distinguishes_empty_allocations_from_a_hidden_root_without_borrowing() {
        let snapshot = {
            let text = Text::new("private pane content");
            let mut root = Layout::new();
            root.split_row(vec![Layout::from_renderable(&text), Layout::new()]);
            let view = root.tree_for_size(1, 4);
            root.set_visible(false);
            let hidden = root.tree_for_size(1, 4).render_plain();
            assert!(hidden.contains("row [hidden]"));
            assert_eq!(hidden.matches("[hidden by parent]").count(), 2);
            assert!(!hidden.contains(" @ "));
            view
        };
        let output = snapshot.render_plain();
        assert!(output.contains("pane 0x4 @ (0,0)"));
        assert!(output.contains("pane 1x4 @ (0,0)"));
        assert!(!output.contains("private pane content"));
    }

    // =========================================================================
    // Region Tests
    // =========================================================================

    #[test]
    fn test_region_new() {
        let region = Region::new(5, 10, 80, 24);
        assert_eq!(region.x, 5);
        assert_eq!(region.y, 10);
        assert_eq!(region.width, 80);
        assert_eq!(region.height, 24);
    }

    #[test]
    fn test_region_equality() {
        let r1 = Region::new(0, 0, 10, 10);
        let r2 = Region::new(0, 0, 10, 10);
        let r3 = Region::new(1, 0, 10, 10);

        assert_eq!(r1, r2);
        assert_ne!(r1, r3);
    }

    #[test]
    fn test_region_clone() {
        let r1 = Region::new(1, 2, 3, 4);
        let r2 = r1; // Region is Copy
        assert_eq!(r1, r2);
    }

    // =========================================================================
    // LayoutSplitter Tests
    // =========================================================================

    #[test]
    fn test_layout_splitter_variants() {
        let row = LayoutSplitter::Row;
        let col = LayoutSplitter::Column;

        assert_ne!(row, col);
        assert_eq!(row, LayoutSplitter::Row);
        assert_eq!(col, LayoutSplitter::Column);
    }

    // =========================================================================
    // Layout Creation Tests
    // =========================================================================

    #[test]
    fn test_layout_new() {
        let layout = Layout::new();
        assert!(layout.renderable.is_none());
        assert!(layout.name.is_none());
        assert!(layout.size.is_none());
        assert_eq!(layout.minimum_size, 1);
        assert_eq!(layout.ratio, 1);
        assert!(layout.visible);
        assert!(layout.children.is_empty());
    }

    #[test]
    fn test_layout_default() {
        let layout = Layout::default();
        assert!(layout.renderable.is_none());
        assert_eq!(layout.splitter, LayoutSplitter::Column);
    }

    #[test]
    fn test_layout_from_renderable() {
        let text = Text::new("Hello");
        let layout = Layout::from_renderable(text);
        assert!(layout.renderable.is_some());
    }

    #[test]
    fn test_layout_builder_chain() {
        let layout = Layout::new()
            .name("main")
            .size(50)
            .minimum_size(10)
            .ratio(2)
            .visible(true);

        assert_eq!(layout.name, Some("main".to_string()));
        assert_eq!(layout.size, Some(50));
        assert_eq!(layout.minimum_size, 10);
        assert_eq!(layout.ratio, 2);
        assert!(layout.visible);
    }

    #[test]
    fn test_layout_minimum_size_clamped() {
        // minimum_size should be at least 1
        let layout = Layout::new().minimum_size(0);
        assert_eq!(layout.minimum_size, 1);
    }

    #[test]
    fn test_layout_ratio_clamped() {
        // ratio should be at least 1
        let layout = Layout::new().ratio(0);
        assert_eq!(layout.ratio, 1);
    }

    // =========================================================================
    // Layout Splitting Tests
    // =========================================================================

    #[test]
    fn test_layout_split_row_dimensions() {
        let mut layout = Layout::new();
        layout.split_row(vec![
            Layout::new().name("left"),
            Layout::new().name("right"),
        ]);

        let console = Console::builder().width(10).height(2).build();
        let options = console.options();
        let segments = layout.render(&console, &options);
        let lines = split_lines(segments.into_iter().map(Segment::into_owned));

        assert_eq!(lines.len(), 2);
        for line in &lines {
            let width: usize = line.iter().map(Segment::cell_length).sum();
            assert_eq!(width, 10);
        }
    }

    #[test]
    fn test_layout_split_column() {
        let mut layout = Layout::new();
        layout.split_column(vec![
            Layout::new().name("top"),
            Layout::new().name("bottom"),
        ]);

        assert_eq!(layout.splitter, LayoutSplitter::Column);
        assert_eq!(layout.children.len(), 2);
    }

    #[test]
    fn test_layout_split_row() {
        let mut layout = Layout::new();
        layout.split_row(vec![
            Layout::new().name("left"),
            Layout::new().name("right"),
        ]);

        assert_eq!(layout.splitter, LayoutSplitter::Row);
        assert_eq!(layout.children.len(), 2);
    }

    #[test]
    fn test_layout_add_split() {
        let mut layout = Layout::new();
        layout.split_column(vec![Layout::new().name("first")]);
        layout.add_split(vec![Layout::new().name("second")]);

        assert_eq!(layout.children.len(), 2);
    }

    #[test]
    fn test_layout_unsplit() {
        let mut layout = Layout::new();
        layout.split_column(vec![Layout::new().name("a"), Layout::new().name("b")]);
        layout.unsplit();

        assert!(layout.children.is_empty());
    }

    // =========================================================================
    // Layout Lookup Tests
    // =========================================================================

    #[test]
    fn test_layout_named_lookup() {
        let mut layout = Layout::new().name("root");
        layout.split_column(vec![
            Layout::new().name("header").size(1),
            Layout::new().name("body").ratio(2),
        ]);

        assert!(layout.get("root").is_some());
        assert!(layout.get("header").is_some());
        assert!(layout.get("body").is_some());
        assert!(layout.get("missing").is_none());
    }

    #[test]
    fn test_layout_get_mut() {
        let mut layout = Layout::new().name("root");
        layout.split_column(vec![Layout::new().name("child")]);

        let child = layout.get_mut("child");
        assert!(child.is_some());

        // Modify through mut reference
        if let Some(child) = layout.get_mut("child") {
            child.update(Text::new("Updated"));
        }
    }

    #[test]
    fn test_layout_nested_lookup() {
        let mut layout = Layout::new().name("root");
        let mut middle = Layout::new().name("middle");
        middle.split_column(vec![Layout::new().name("deep")]);
        layout.split_column(vec![middle]);

        assert!(layout.get("root").is_some());
        assert!(layout.get("middle").is_some());
        assert!(layout.get("deep").is_some());
    }

    #[test]
    fn test_layout_index_trait() {
        let mut layout = Layout::new().name("root");
        layout.split_column(vec![Layout::new().name("child")]);

        // Test Index trait
        let child = &layout["child"];
        assert_eq!(child.name, Some("child".to_string()));
    }

    #[test]
    fn test_layout_index_mut_trait() {
        let mut layout = Layout::new().name("root");
        layout.split_column(vec![Layout::new().name("child")]);

        // Test IndexMut trait
        layout["child"].update(Text::new("New content"));
    }

    #[test]
    #[should_panic(expected = "Layout not found")]
    fn test_layout_index_missing_panics() {
        let layout = Layout::new().name("root");
        let _ = &layout["nonexistent"];
    }

    // =========================================================================
    // Layout Visibility Tests
    // =========================================================================

    #[test]
    fn test_layout_invisible() {
        let mut layout = Layout::new();
        layout.split_row(vec![
            Layout::new().name("visible"),
            Layout::new().name("hidden").visible(false),
        ]);

        // invisible layout should not appear in visible_children
        let visible = layout.visible_children();
        assert_eq!(visible.len(), 1);
    }

    #[test]
    fn test_layout_all_invisible() {
        let mut layout = Layout::new();
        layout.split_row(vec![
            Layout::new().name("a").visible(false),
            Layout::new().name("b").visible(false),
        ]);

        let visible = layout.visible_children();
        assert!(visible.is_empty());
    }

    #[test]
    fn named_panes_reconfigure_without_replacing_content() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        use crate::style::Style;

        struct CountedText {
            text: Text,
            calls: Arc<AtomicUsize>,
        }

        impl Renderable for CountedText {
            fn render<'a>(
                &'a self,
                console: &Console,
                options: &ConsoleOptions,
            ) -> Vec<Segment<'a>> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Renderable::render(&self.text, console, options)
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let style = Style::new().bold().link("https://example.com/pane");
        let mut layout = Layout::new();
        layout.split_row(vec![
            Layout::from_renderable(Text::styled("L".repeat(12), style.clone()))
                .name("left")
                .ratio(1),
            Layout::from_renderable(CountedText {
                text: Text::new("R".repeat(12)),
                calls: Arc::clone(&calls),
            })
            .name("right")
            .ratio(2),
        ]);
        let console = Console::builder().width(12).height(1).build();
        let render = |layout: &Layout<'_>| -> String {
            layout
                .render(&console, &console.options())
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect()
        };

        assert_eq!(render(&layout), "LLLLRRRRRRRR");
        layout["left"].set_size(Some(3));
        layout["left"].set_ratio(3);
        assert_eq!(render(&layout), "LLLRRRRRRRRR");

        layout["right"].set_visible(false);
        let rendered_before_hide = calls.load(Ordering::SeqCst);
        assert_eq!(render(&layout), "LLL         ");
        layout["left"].set_size(None);
        assert_eq!(render(&layout), "LLLLLLLLLLLL");
        assert_eq!(calls.load(Ordering::SeqCst), rendered_before_hide);
        assert!(!layout["right"].is_visible());

        layout["right"].set_visible(true);
        assert_eq!(render(&layout), "LLLLLLLRRRRR");
        layout["right"].set_minimum_size(8);
        assert_eq!(render(&layout), "LLLLRRRRRRRR");

        layout["left"].set_ratio(0);
        layout["right"].set_minimum_size(0);
        assert_eq!(render(&layout), "LLLLRRRRRRRR");
        assert!(layout["right"].is_visible());
        let segments = layout.render(&console, &console.options());
        let left = segments
            .iter()
            .find(|segment| segment.text == "LLLL")
            .expect("left content survives constraint and visibility changes");
        assert_eq!(left.style.as_ref(), Some(&style));
    }

    #[test]
    fn nested_panes_reflow_after_visibility_and_constraint_changes() {
        let mut body = Layout::new().name("body");
        body.split_row(vec![
            Layout::from_renderable(Text::new("L".repeat(80))).name("left"),
            Layout::from_renderable(Text::new("R".repeat(80))).name("right"),
        ]);
        let mut layout = Layout::new();
        layout.split_column(vec![
            Layout::from_renderable(Text::new("H".repeat(80)))
                .name("header")
                .size(1),
            body,
        ]);
        let console = Console::builder().width(8).height(3).build();
        let render = |layout: &Layout<'_>, width: usize, height: usize| -> String {
            layout
                .render(
                    &console,
                    &console.options().update_dimensions(width, height),
                )
                .iter()
                .map(|segment| segment.text.as_ref())
                .collect()
        };

        assert_eq!(render(&layout, 8, 3), "HHHHHHHH\nLLLLRRRR\nLLLLRRRR");
        layout["header"].set_size(Some(2));
        assert_eq!(render(&layout, 8, 3), "HHHHHHHH\nHHHHHHHH\nLLLLRRRR");

        layout["header"].set_visible(false);
        layout["right"].set_visible(false);
        assert_eq!(render(&layout, 8, 3), "LLLLLLLL\nLLLLLLLL\nLLLLLLLL");
        layout["right"].update(Text::new("N".repeat(80)));
        layout["right"].set_visible(true);
        layout["right"].set_minimum_size(6);
        assert_eq!(render(&layout, 8, 3), "LLNNNNNN\nLLNNNNNN\nLLNNNNNN");

        layout["header"].set_visible(true);
        layout["body"].set_visible(false);
        assert_eq!(render(&layout, 8, 3), "HHHHHHHH\nHHHHHHHH\n        ");
        assert!(layout["right"].is_visible());
        layout["body"].set_visible(true);
        layout["header"].set_size(None);
        layout["header"].set_ratio(2);
        assert_eq!(render(&layout, 8, 3), "HHHHHHHH\nHHHHHHHH\nLLNNNNNN");

        layout["header"].set_minimum_size(usize::MAX);
        layout["body"].set_ratio(usize::MAX);
        assert_eq!(render(&layout, 1, 1), "H");
        assert_eq!(render(&layout, 8, 0), "");

        layout["header"].set_minimum_size(1);
        layout["body"].set_ratio(1);
        assert_eq!(render(&layout, 8, 3), "HHHHHHHH\nHHHHHHHH\nLLNNNNNN");
    }

    // =========================================================================
    // Layout Update Tests
    // =========================================================================

    #[test]
    fn test_layout_update() {
        let mut layout = Layout::new();
        assert!(layout.renderable.is_none());

        layout.update(Text::new("Content"));
        assert!(layout.renderable.is_some());
    }

    #[test]
    fn test_layout_renderable_builder() {
        let layout = Layout::new().renderable(Text::new("Builder content"));
        assert!(layout.renderable.is_some());
    }

    // =========================================================================
    // Region Sizing Tests
    // =========================================================================

    #[test]
    fn test_ratio_resolve_equal() {
        let children: Vec<Layout> = vec![Layout::new().ratio(1), Layout::new().ratio(1)];
        let refs: Vec<&Layout> = children.iter().collect();
        let sizes = ratio_resolve(10, &refs);

        assert_eq!(sizes.len(), 2);
        assert_eq!(sizes[0], 5);
        assert_eq!(sizes[1], 5);
    }

    #[test]
    fn test_ratio_resolve_unequal() {
        let children: Vec<Layout> = vec![Layout::new().ratio(1), Layout::new().ratio(2)];
        let refs: Vec<&Layout> = children.iter().collect();
        let sizes = ratio_resolve(9, &refs);

        assert_eq!(sizes.len(), 2);
        // 1:2 ratio with total 9 should give 3:6
        assert_eq!(sizes[0], 3);
        assert_eq!(sizes[1], 6);
    }

    #[test]
    fn test_ratio_resolve_with_fixed_size() {
        let children: Vec<Layout> = vec![
            Layout::new().size(5),  // Fixed 5
            Layout::new().ratio(1), // Flexible
        ];
        let refs: Vec<&Layout> = children.iter().collect();
        let sizes = ratio_resolve(10, &refs);

        assert_eq!(sizes.len(), 2);
        assert_eq!(sizes[0], 5); // Fixed
        assert_eq!(sizes[1], 5); // Remaining
    }

    #[test]
    fn test_ratio_resolve_empty() {
        let children: Vec<Layout> = vec![];
        let refs: Vec<&Layout> = children.iter().collect();
        let sizes = ratio_resolve(10, &refs);

        assert_eq!(sizes.len(), 0);
    }

    #[test]
    fn test_ratio_resolve_minimum_size() {
        let children: Vec<Layout> = vec![
            Layout::new().minimum_size(8), // Min 8
            Layout::new().minimum_size(8), // Min 8
        ];
        let refs: Vec<&Layout> = children.iter().collect();
        // Total 10, but minimums require 16 - should clamp
        let sizes = ratio_resolve(10, &refs);

        assert_eq!(sizes.len(), 2);
        // Sizes should be clamped to total of 10
        assert_eq!(sizes.iter().sum::<usize>(), 10);
    }

    #[test]
    fn test_ratio_resolve_carries_rounding_across_four_children() {
        let children: Vec<Layout> = (0..4).map(|_| Layout::new()).collect();
        let refs: Vec<&Layout> = children.iter().collect();

        // Independent rounding used to assign three extra cells out of a
        // budget of two, then underflow on the final child.
        assert_eq!(ratio_resolve(6, &refs), vec![1, 2, 1, 2]);
    }

    #[test]
    fn test_ratio_resolve_matches_rich_when_minimums_fit() {
        // Expected results from Python Rich 13.9.4's rich._ratio.ratio_resolve.
        for (total, ratios, minimums, expected) in [
            (10, vec![1, 2], vec![1, 1], vec![3, 7]),
            (100, vec![1, 1], vec![10, 1], vec![50, 50]),
            (20, vec![1, 3], vec![8, 1], vec![8, 12]),
            (20, vec![1, 1, 3], vec![8, 5, 1], vec![8, 5, 7]),
            (11, vec![1, 1, 1], vec![1, 1, 1], vec![3, 4, 4]),
        ] {
            let children: Vec<Layout> = ratios
                .into_iter()
                .zip(minimums)
                .map(|(ratio, minimum)| Layout::new().ratio(ratio).minimum_size(minimum))
                .collect();
            let refs: Vec<&Layout> = children.iter().collect();
            assert_eq!(ratio_resolve(total, &refs), expected);
        }
    }

    #[test]
    fn test_ratio_resolve_preserves_fixed_sizes_with_unused_space() {
        let children = [Layout::new().size(3), Layout::new().size(5)];
        let refs: Vec<&Layout> = children.iter().collect();
        assert_eq!(ratio_resolve(20, &refs), vec![3, 5]);
    }

    #[test]
    fn test_ratio_resolve_handles_extreme_ratios_and_minimums() {
        let children: Vec<Layout> = (0..4).map(|_| Layout::new().ratio(usize::MAX)).collect();
        let refs: Vec<&Layout> = children.iter().collect();
        let sizes = ratio_resolve(usize::MAX, &refs);
        assert_eq!(sizes.iter().sum::<usize>(), usize::MAX);
        assert!(sizes.iter().max().unwrap() - sizes.iter().min().unwrap() <= 1);

        let children = [
            Layout::new().size(usize::MAX),
            Layout::new().minimum_size(usize::MAX),
        ];
        let refs: Vec<&Layout> = children.iter().collect();
        // The fixed child's surplus is removed first. When the remaining
        // minimums still cannot fit, forward clipping exhausts its last cell.
        assert_eq!(ratio_resolve(3, &refs), vec![0, 3]);
        assert_eq!(ratio_resolve(0, &refs), vec![0, 0]);

        let children = [Layout::new().size(7), Layout::new().minimum_size(7)];
        let refs: Vec<&Layout> = children.iter().collect();
        assert_eq!(ratio_resolve(3, &refs), vec![0, 3]);
    }

    #[test]
    fn test_ratio_resolve_fits_every_small_viewport() {
        for count in 1..=12 {
            for total in 0..=48 {
                let children: Vec<Layout> = (0..count)
                    .map(|index| {
                        Layout::new()
                            .ratio(index % 3 + 1)
                            .minimum_size(index % 4 + 1)
                    })
                    .collect();
                let refs: Vec<&Layout> = children.iter().collect();
                let sizes = ratio_resolve(total, &refs);
                assert_eq!(sizes.len(), count);
                assert_eq!(sizes.iter().sum::<usize>(), total);
                if children
                    .iter()
                    .map(|child| child.minimum_size)
                    .sum::<usize>()
                    <= total
                {
                    for (size, child) in sizes.iter().zip(&children) {
                        assert!(*size >= child.minimum_size);
                    }
                }
            }
        }
    }

    #[test]
    fn test_four_pane_layout_survives_narrow_resize() {
        let console = Console::builder().width(20).height(8).build();
        for splitter in [LayoutSplitter::Row, LayoutSplitter::Column] {
            let mut layout = Layout::new();
            layout.split(
                ["A", "B", "C", "D"]
                    .into_iter()
                    .map(Layout::from_renderable)
                    .collect(),
                splitter,
            );
            for size in 0..=12 {
                let options = console.options().update_dimensions(size, size);
                let rendered = layout.render(&console, &options);
                if size == 0 {
                    assert_eq!(rendered, Vec::<Segment<'_>>::new());
                    continue;
                }
                let lines = split_lines(rendered.into_iter());
                assert!(lines.len() <= size);
                assert!(
                    lines.iter().all(|line| {
                        line.iter().map(Segment::cell_length).sum::<usize>() <= size
                    })
                );
                if size == 6 {
                    let text: String = lines
                        .iter()
                        .flatten()
                        .map(|segment| segment.text.as_ref())
                        .collect();
                    for label in ["A", "B", "C", "D"] {
                        assert!(text.contains(label));
                    }
                }
            }
        }
    }

    // =========================================================================
    // Rendering Tests
    // =========================================================================

    #[test]
    fn test_layout_render_empty() {
        let layout = Layout::new().name("empty");
        let console = Console::builder()
            .width(20)
            .height(5)
            .force_terminal(true)
            .build();
        let options = console.options();

        let segments = layout.render(&console, &options);
        // Should render placeholder
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("empty") || text.contains("20") || text.contains('5'));
    }

    #[test]
    fn test_layout_render_with_content() {
        let layout = Layout::new().renderable(Text::new("Hello"));
        let console = Console::builder()
            .width(20)
            .height(3)
            .force_terminal(true)
            .build();
        let options = console.options();

        let segments = layout.render(&console, &options);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("Hello"));
    }

    #[test]
    fn test_layout_render_nested() {
        let mut layout = Layout::new();
        layout.split_column(vec![
            Layout::new().name("top").renderable(Text::new("TOP")),
            Layout::new().name("bottom").renderable(Text::new("BOTTOM")),
        ]);

        let console = Console::builder()
            .width(20)
            .height(4)
            .force_terminal(true)
            .build();
        let options = console.options();

        let segments = layout.render(&console, &options);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("TOP") || text.contains("BOTTOM"));
    }

    #[test]
    fn test_layout_render_row_split() {
        let mut layout = Layout::new();
        layout.split_row(vec![
            Layout::new().name("left").renderable(Text::new("L")),
            Layout::new().name("right").renderable(Text::new("R")),
        ]);

        let console = Console::builder()
            .width(20)
            .height(2)
            .force_terminal(true)
            .build();
        let options = console.options();

        let segments = layout.render(&console, &options);
        let lines = split_lines(segments.into_iter().map(Segment::into_owned));

        // Each line should have total width 20
        for line in lines {
            let width: usize = line.iter().map(Segment::cell_length).sum();
            assert_eq!(width, 20);
        }
    }

    // =========================================================================
    // Edge Cases
    // =========================================================================

    #[test]
    fn test_layout_single_child() {
        let mut layout = Layout::new();
        layout.split_column(vec![Layout::new().name("only")]);

        let console = Console::builder()
            .width(10)
            .height(5)
            .force_terminal(true)
            .build();
        let options = console.options();

        let segments = layout.render(&console, &options);
        let lines = split_lines(segments.into_iter().map(Segment::into_owned));

        // Single child should take full height
        assert_eq!(lines.len(), 5);
    }

    #[test]
    fn test_layout_measure() {
        let layout = Layout::new();
        let console = Console::builder().width(80).height(24).build();
        let options = console.options();

        let measurement = layout.rich_measure(&console, &options);
        assert_eq!(measurement.minimum, 80);
        assert_eq!(measurement.maximum, 80);
    }

    #[test]
    fn test_blank_lines() {
        let lines = blank_lines(5, 3);
        assert_eq!(lines.len(), 3);
        for line in lines {
            let width: usize = line.iter().map(Segment::cell_length).sum();
            assert_eq!(width, 5);
        }
    }

    #[test]
    fn test_placeholder_segments_with_name() {
        let segments = placeholder_segments(Some("myname"), 20, 5);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("myname"));
        assert!(text.contains("20"));
        assert!(text.contains('5'));
    }

    #[test]
    fn test_placeholder_segments_without_name() {
        let segments = placeholder_segments(None, 20, 5);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        assert!(text.contains("20"));
        assert!(text.contains('5'));
    }

    // =========================================================================
    // Integration Tests with Panel
    // =========================================================================

    #[test]
    fn test_layout_with_panel() {
        let layout = Layout::new().renderable(Panel::from_text("Panel content").title("Test"));

        let console = Console::builder()
            .width(30)
            .height(5)
            .force_terminal(true)
            .build();
        let options = console.options();

        let segments = layout.render(&console, &options);
        let text: String = segments.iter().map(|s| s.text.as_ref()).collect();
        // Should contain panel content
        assert!(text.contains("Panel content") || text.contains("Test"));
    }

    #[test]
    fn test_divide_row() {
        let children: Vec<Layout> = vec![Layout::new().ratio(1), Layout::new().ratio(1)];
        let refs: Vec<&Layout> = children.iter().collect();
        let region = Region::new(0, 0, 10, 5);

        let result = divide_row(&refs, region);
        assert_eq!(result.len(), 2);

        // First region should start at x=0, second at x=5
        assert_eq!(result[0].0.x, 0);
        assert_eq!(result[0].0.width, 5);
        assert_eq!(result[1].0.x, 5);
        assert_eq!(result[1].0.width, 5);

        // Heights should be the same
        assert_eq!(result[0].0.height, 5);
        assert_eq!(result[1].0.height, 5);
    }

    #[test]
    fn test_divide_column() {
        let children: Vec<Layout> = vec![Layout::new().ratio(1), Layout::new().ratio(1)];
        let refs: Vec<&Layout> = children.iter().collect();
        let region = Region::new(0, 0, 10, 6);

        let result = divide_column(&refs, region);
        assert_eq!(result.len(), 2);

        // First region should start at y=0, second at y=3
        assert_eq!(result[0].0.y, 0);
        assert_eq!(result[0].0.height, 3);
        assert_eq!(result[1].0.y, 3);
        assert_eq!(result[1].0.height, 3);

        // Widths should be the same
        assert_eq!(result[0].0.width, 10);
        assert_eq!(result[1].0.width, 10);
    }
}
