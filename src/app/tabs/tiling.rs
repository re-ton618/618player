//! The workspace rearranged from the keyboard, as a tiling window manager
//! does windows: the panes are its tab groups, the focused one the group
//! that has the focus. Sizes are in points and most splits leave some of
//! them out, so what is resized or halved is first worked out from the room
//! the workspace is laid out in ([`State::around`]).

use nsh_base::dock::{DockAreaLayout, DockNode, InsertTarget, NodeId, PaneNode, PaneRef, PaneTree, RootKind};
use nsh_core::element::Placement;
use nsh_core::geometry::{px, Axis, Points, Size};

use super::{Group, Kind, State};

/// The least a pane takes along its split: the dock area's own minimum.
const LEAST: f32 = 100.0;
/// The least a pane beside others takes of a workspace too narrow for what
/// they were given, unless it was made narrower than this.
const READABLE: f32 = 240.0;
/// The room a workspace that is not laid out yet is taken to have.
const UNLAID: f32 = 1_000.0;
/// What [`Tile::CycleWidth`] goes through, of the split a pane is in.
const SHARES: [f32; 3] = [1.0 / 3.0, 1.0 / 2.0, 2.0 / 3.0];
/// How near a share a pane is taken to have it.
const NEAR: f32 = 0.01;

/// What a tiling key does to the panes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::app) enum Tile {
    /// The pane on this side of the focused one gets the focus.
    Focus(Placement),
    /// The focused pane and the one on this side of it trade places.
    Swap(Placement),
    /// The focused tab joins the pane on this side, or gets one of its own
    /// there when there is none.
    MoveTab(Placement),
    /// The focused pane takes this much more of the workspace along `axis`,
    /// or gives it when `by` is negative.
    Resize { axis: Axis, by: f32 },
    /// The focused pane goes on to the next of a third, a half and two
    /// thirds of its split.
    CycleWidth,
    /// Every pane of a split gets as much as the others.
    Equalize,
    /// The split around the focused pane is turned: side by side to
    /// stacked, and back.
    Turn,
    /// The focused pane fills the workspace, or no longer does.
    Zoom,
}

/// Where a pane is in the workspace.
struct Frame {
    node: NodeId,
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

impl Frame {
    /// How far `other` is past this one's `side`, and how much of that side
    /// the two share.
    fn towards(&self, other: &Self, side: Placement) -> (f32, f32) {
        let shared = |at: f32, long: f32, other_at: f32, other_long: f32| {
            (at + long).min(other_at + other_long) - at.max(other_at)
        };
        let gap = match side {
            Placement::Left => self.left - (other.left + other.width),
            Placement::Right => other.left - (self.left + self.width),
            Placement::Top => self.top - (other.top + other.height),
            Placement::Bottom => other.top - (self.top + self.height),
        };
        let shared = if side.is_horizontal() {
            shared(self.top, self.height, other.top, other.height)
        } else {
            shared(self.left, self.width, other.left, other.width)
        };
        (gap.round(), shared.round())
    }
}

/// A split around a pane.
struct Around {
    split: NodeId,
    axis: Axis,
    /// The place in the split of what holds the pane.
    at: usize,
    /// How long each of the split's children is along its axis.
    extents: Vec<f32>,
}

impl State {
    /// The layout the dock area draws in a workspace `across` wide: the
    /// panes' own sizes, but for those side by side in too little room. The
    /// dock area takes all that is missing from the last of them; here each
    /// gives of what it has to spare. What they were given is kept, for when
    /// the window is wider again.
    pub(in crate::app) fn layout_in(&self, across: f32) -> DockAreaLayout {
        let mut layout = self.layout();
        if across > 0.0 {
            fit(&mut layout.center, across);
        }
        layout
    }

    /// Carries out `tile` on a workspace laid out as large as `area`.
    pub(super) fn tile(&mut self, tile: Tile, area: Size<Points>) {
        let Some(group) = self.focused_group() else {
            return;
        };
        let area = laid_out(area);
        if tile == Tile::Zoom {
            self.zoomed = match self.zoomed {
                Some(_) => None,
                None => Some(group.node),
            };
            return;
        }
        // What a key changes is to be seen.
        self.zoomed = None;
        match tile {
            Tile::Zoom => {}
            Tile::Focus(side) => {
                let next = self.beside(group.node, side, area);
                if let Some(shown) = next.as_ref().and_then(Group::shown) {
                    self.focus = Some(shown);
                }
            }
            Tile::Swap(side) => {
                if let Some(other) = self.beside(group.node, side, area) {
                    self.swap(group.node, other.node);
                }
            }
            Tile::MoveTab(side) => self.move_tab(&group, side, area),
            Tile::Resize { axis, by } => {
                let long = match axis {
                    Axis::Horizontal => area.0,
                    Axis::Vertical => area.1,
                };
                self.resize(group.node, area, |split| split.axis == axis, |_, _| by * long);
            }
            Tile::CycleWidth => {
                let across = |split: &Around| split.axis == Axis::Horizontal;
                let has_width = self.around(group.node, area).iter().any(across);
                self.resize(
                    group.node,
                    area,
                    |split| !has_width || across(split),
                    |has, of| {
                        let next = SHARES.into_iter().find(|share| *share > has / of + NEAR);
                        next.unwrap_or(SHARES[0]) * of - has
                    },
                );
            }
            Tile::Equalize => self.rebuild(|node| {
                if let DockNode::Split { sizes, .. } = node {
                    sizes.clear();
                }
            }),
            Tile::Turn => {
                let Some(around) = self.around(group.node, area).into_iter().next() else {
                    return;
                };
                self.rebuild(|node| {
                    if let DockNode::Split {
                        id, axis, sizes, ..
                    } = node
                        && *id == Some(around.split)
                    {
                        *axis = match axis {
                            Axis::Horizontal => Axis::Vertical,
                            Axis::Vertical => Axis::Horizontal,
                        };
                        sizes.clear();
                    }
                });
            }
        }
    }

    /// Opens `kind`, or moves it from where it is open, in a pane of its
    /// own that takes the half on `side` of the focused one.
    pub(super) fn open_aside(&mut self, kind: Kind, side: Placement, area: Size<Points>) {
        match self.focused_group() {
            // The only tab of its pane has it to itself already.
            Some(group) if group.tabs == [kind] => {}
            Some(group) if !self.stacked => self.split_off(kind, group.node, side, laid_out(area)),
            _ => self.place(kind, self.focus),
        }
    }

    pub(super) fn focused_group(&self) -> Option<Group> {
        self.focus.and_then(|focus| self.group_of(focus))
    }

    fn move_tab(&mut self, group: &Group, side: Placement, area: (f32, f32)) {
        let Some(kind) = self.focus else {
            return;
        };
        match self.beside(group.node, side, area) {
            Some(other) => {
                let target = InsertTarget::Tabs {
                    node: other.node,
                    ix: None,
                    activate: true,
                };
                self.tree.move_panel(kind.panel(), target);
            }
            None if group.tabs.len() > 1 => self.split_off(kind, group.node, side, area),
            None => {}
        }
    }

    /// Puts `kind` in a new pane on the half of `node` at `side`.
    fn split_off(&mut self, kind: Kind, node: NodeId, side: Placement, area: (f32, f32)) {
        let axis = if side.is_horizontal() {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        // A split halves the size its child was given: one without a size
        // would share the split out evenly again instead.
        if let Some(split) = self.around_any(node, area).into_iter().next()
            && split.axis == axis
        {
            self.tree.set_sizes(split.split, sizes(&split.extents));
        }
        let target = InsertTarget::Split {
            node,
            placement: side,
            size: None,
        };
        self.tree.move_panel(kind.panel(), target);
        self.focus = Some(kind);
    }

    /// Exchanges what panes `one` and `other` hold; the sizes stay where
    /// they are.
    fn swap(&mut self, one: NodeId, other: NodeId) {
        let whole = self.tree.to_node();
        let (Some(first), Some(second)) = (find(&whole, one), find(&whole, other)) else {
            return;
        };
        let (first, second) = (first.clone(), second.clone());
        self.rebuild(|node| {
            if node.id() == Some(one) {
                *node = second.clone();
            } else if node.id() == Some(other) {
                *node = first.clone();
            }
        });
    }

    /// Makes the pane `node` longer by what `change` tells of how long it
    /// is and how long its split is, in the nearest split `fits` takes.
    fn resize(
        &mut self,
        node: NodeId,
        area: (f32, f32),
        fits: impl Fn(&Around) -> bool,
        change: impl Fn(f32, f32) -> f32,
    ) {
        let Some(mut split) = self.around(node, area).into_iter().find(fits) else {
            return;
        };
        let whole: f32 = split.extents.iter().sum();
        let by = change(split.extents[split.at], whole);
        stretch(&mut split.extents, split.at, by);
        self.tree.set_sizes(split.split, sizes(&split.extents));
    }

    /// The pane at `side` of `node`: the nearest, and of those the one that
    /// shares the most of that side with it.
    fn beside(&self, node: NodeId, side: Placement, area: (f32, f32)) -> Option<Group> {
        let mut frames = Vec::new();
        let whole = Frame {
            node,
            left: 0.0,
            top: 0.0,
            width: area.0,
            height: area.1,
        };
        lay_out(self.tree.root(), whole, &mut frames);
        let from = frames.iter().find(|frame| frame.node == node)?;
        let (next, ..) = frames
            .iter()
            .map(|frame| {
                let (gap, shared) = from.towards(frame, side);
                (frame.node, gap, shared)
            })
            .filter(|&(_, gap, shared)| gap >= 0.0 && shared > 0.0)
            .min_by(|(_, gap, shared), (_, other_gap, other_shared)| {
                gap.total_cmp(other_gap)
                    .then(other_shared.total_cmp(shared))
            })?;
        self.groups().into_iter().find(|group| group.node == next)
    }

    /// The splits of more than one around the pane `node`, the nearest
    /// first.
    fn around(&self, node: NodeId, area: (f32, f32)) -> Vec<Around> {
        let mut splits = self.around_any(node, area);
        splits.retain(|split| split.extents.len() > 1);
        splits
    }

    /// [`Self::around`], with the root that holds a lone pane.
    fn around_any(&self, node: NodeId, area: (f32, f32)) -> Vec<Around> {
        let mut splits = Vec::new();
        enclose(self.tree.root(), node, area, &mut splits);
        splits
    }

    /// The workspace with `change` made to each of its containers, those in
    /// a split after it.
    fn rebuild(&mut self, mut change: impl FnMut(&mut DockNode)) {
        fn walk(node: &mut DockNode, change: &mut impl FnMut(&mut DockNode)) {
            change(node);
            if let DockNode::Split { children, .. } = node {
                children.iter_mut().for_each(|child| walk(child, change));
            }
        }
        let mut whole = self.tree.to_node();
        walk(&mut whole, &mut change);
        self.tree = PaneTree::from_node(&whole, RootKind::Split);
    }
}

fn find(node: &DockNode, id: NodeId) -> Option<&DockNode> {
    if node.id() == Some(id) {
        return Some(node);
    }
    match node {
        DockNode::Split { children, .. } => children.iter().find_map(|child| find(child, id)),
        DockNode::Tabs { .. } => None,
    }
}

/// The room of a workspace, across then down.
fn laid_out(area: Size<Points>) -> (f32, f32) {
    let long = |points: Points| {
        if points.0 > 0.0 {
            points.0
        } else {
            UNLAID
        }
    };
    (long(area.width), long(area.height))
}

fn sizes(extents: &[f32]) -> Vec<Option<Points>> {
    extents
        .iter()
        .map(|&extent| Some(px(extent.round())))
        .collect()
}

/// Gives the panes under `node`, `across` wide, the sizes [`squeezed`] finds
/// where they are too many for that.
fn fit(node: &mut DockNode, across: f32) {
    let DockNode::Split {
        axis,
        children,
        sizes,
        ..
    } = node
    else {
        return;
    };
    let beside = *axis == Axis::Horizontal;
    let widths = if beside {
        if let Some(squeezed) = squeezed(sizes, across) {
            *sizes = self::sizes(&squeezed);
        }
        extents(*axis, sizes, across)
    } else {
        vec![across; children.len()]
    };
    for (child, across) in children.iter_mut().zip(widths) {
        fit(child, across);
    }
}

/// How wide panes side by side in `long` are when what those with a size
/// leave the rest is too little: none is under [`READABLE`] then that was
/// not made so, or all are by as much when `long` has not even that. None
/// when there is room.
fn squeezed(sizes: &[Option<Points>], long: f32) -> Option<Vec<f32>> {
    let last = sizes.len().checked_sub(1)?;
    let least = |at: usize| sizes[at].map_or(READABLE, |size| size.0.clamp(LEAST, READABLE));
    let leasts: Vec<f32> = (0..sizes.len()).map(least).collect();
    // What each has over its least; those that share what is left, nothing.
    let spare = |at: usize| match sizes[at] {
        Some(size) if at != last => (size.0 - leasts[at]).max(0.0),
        _ => 0.0,
    };
    let needed: f32 = leasts.iter().sum();
    let spares: f32 = (0..sizes.len()).map(spare).sum();
    let missing = needed + spares - long;
    if missing <= 0.0 || last == 0 {
        return None;
    }
    let wide = |at: usize| {
        if needed >= long {
            leasts[at] * long / needed
        } else {
            leasts[at] + spare(at) * (1.0 - missing / spares)
        }
    };
    Some((0..sizes.len()).map(wide).collect())
}

/// How long the children of a split `long` along its `axis` are, as the dock
/// area lays them out: the ones with a size have it, the others and the
/// last, whatever its size, share the rest. All of them shrink when that
/// leaves less than the least a pane takes, those side by side before that
/// ([`squeezed`]).
fn extents(axis: Axis, sizes: &[Option<Points>], long: f32) -> Vec<f32> {
    if axis == Axis::Horizontal
        && let Some(squeezed) = squeezed(sizes, long)
    {
        return squeezed;
    }
    let last = sizes.len().saturating_sub(1);
    let own = |at: usize| sizes[at].filter(|_| at != last).map(|size| size.0.max(LEAST));
    let taken: f32 = (0..sizes.len()).filter_map(own).sum();
    let sharing = (0..sizes.len()).filter(|&at| own(at).is_none()).count();
    let share = ((long - taken) / sharing.max(1) as f32).max(LEAST);
    let wanted: Vec<f32> = (0..sizes.len()).map(|at| own(at).unwrap_or(share)).collect();
    let scale = long / wanted.iter().sum::<f32>();
    wanted.into_iter().map(|extent| extent * scale).collect()
}

/// Makes the child at `at` longer by `by`, as far as the others can give
/// it: the ones after it first, then the ones before, the nearest first.
/// What it gives when `by` is negative goes to the next one, or to the one
/// before the last.
fn stretch(extents: &mut [f32], at: usize, by: f32) {
    if by < 0.0 {
        let given = (-by).min((extents[at] - LEAST).max(0.0));
        let to = if at + 1 < extents.len() { at + 1 } else { at - 1 };
        extents[at] -= given;
        extents[to] += given;
        return;
    }
    let mut wanted = by;
    for from in (at + 1..extents.len()).chain((0..at).rev()) {
        let given = wanted.min((extents[from] - LEAST).max(0.0));
        extents[from] -= given;
        extents[at] += given;
        wanted -= given;
    }
}

/// Where every pane under `node` is, given that `node` is at `whole`.
fn lay_out(node: &PaneNode, whole: Frame, frames: &mut Vec<Frame>) {
    match node.kind() {
        PaneRef::Tabs { .. } => frames.push(Frame {
            node: node.id(),
            ..whole
        }),
        PaneRef::Split {
            axis,
            children,
            sizes,
        } => {
            let Frame {
                mut left, mut top, ..
            } = whole;
            let across = axis == Axis::Horizontal;
            let long = if across { whole.width } else { whole.height };
            for (child, extent) in children.iter().zip(extents(axis, sizes, long)) {
                let (width, height) = if across {
                    (extent, whole.height)
                } else {
                    (whole.width, extent)
                };
                let frame = Frame {
                    node: child.id(),
                    left,
                    top,
                    width,
                    height,
                };
                lay_out(child, frame, frames);
                if across {
                    left += extent;
                } else {
                    top += extent;
                }
            }
        }
    }
}

/// Puts the splits around `target` under `node`, which is as large as
/// `area`, in `splits`, the innermost first; whether it is there.
fn enclose(node: &PaneNode, target: NodeId, area: (f32, f32), splits: &mut Vec<Around>) -> bool {
    let PaneRef::Split {
        axis,
        children,
        sizes,
    } = node.kind()
    else {
        return node.id() == target;
    };
    let across = axis == Axis::Horizontal;
    let extents = extents(axis, sizes, if across { area.0 } else { area.1 });
    let at = children.iter().zip(&extents).position(|(child, &extent)| {
        let area = if across {
            (extent, area.1)
        } else {
            (area.0, extent)
        };
        enclose(child, target, area, splits)
    });
    let Some(at) = at else {
        return false;
    };
    splits.push(Around {
        split: node.id(),
        axis,
        at,
        extents,
    });
    true
}

#[cfg(test)]
mod tests {
    use nsh_core::element::Placement::{Bottom, Left, Right, Top};
    use nsh_core::geometry::{px, Axis, Size};

    use super::super::{Kind, Message, State};
    use super::{extents, stretch, Tile};
    use crate::app::tab_store::{decode, encode};
    use Kind::{Library as L, NowPlaying as N, Queue as Q, Settings as G};

    fn state(layout: &str, focus: Kind) -> State {
        let mut state = State::from_node(&decode(layout).unwrap());
        state.update(Message::Focus(focus));
        assert_eq!(state.focus(), Some(focus));
        state
    }

    /// The workspace, a thousand by a thousand, after each of `tiles`.
    fn tiled(state: &mut State, tiles: &[Tile]) -> (String, Option<Kind>) {
        let area = Size::new(px(1_000.0), px(1_000.0));
        for &tile in tiles {
            let before = encode(&state.layout().center);
            let outcome = state.update(Message::Tile { tile, area });
            let after = encode(&state.layout().center);
            assert_eq!(outcome.persist, before != after, "{tile:?}");
            assert!(state.focus().is_none_or(|focus| state.shows(focus)));
        }
        (encode(&state.layout().center), state.focus())
    }

    fn aside(state: &mut State, kind: Kind, side: nsh_core::element::Placement) -> String {
        let area = Size::new(px(1_000.0), px(1_000.0));
        state.update(Message::OpenAside { kind, side, area });
        assert_eq!(state.focus(), Some(kind));
        encode(&state.layout().center)
    }

    const NESTED: &str = "h(t(library*):400,v(t(now-playing*),t(queue*,settings)))";

    #[test]
    fn the_focus_goes_to_the_pane_on_that_side_and_stays_at_the_edges() {
        let mut tabs = state(NESTED, L);
        for (side, focus) in [
            (Left, L),
            (Top, L),
            (Bottom, L),
            (Right, N),
            (Bottom, Q),
            (Bottom, Q),
            (Right, Q),
            (Left, L),
        ] {
            assert_eq!(tiled(&mut tabs, &[Tile::Focus(side)]).1, Some(focus), "{side:?}");
        }
        // Of two on that side, the one that shares more of it.
        let mut tabs = state("h(t(library*),v(t(now-playing*):200,t(queue*)))", L);
        assert_eq!(tiled(&mut tabs, &[Tile::Focus(Right)]).1, Some(Q));

        let mut none = State::from_node(&decode("h()").unwrap());
        assert_eq!(tiled(&mut none, &[Tile::Focus(Right), Tile::Zoom]).1, None);
    }

    #[test]
    fn panes_trade_places_and_keep_the_sizes_there() {
        let mut tabs = state(NESTED, L);
        assert_eq!(
            tiled(&mut tabs, &[Tile::Swap(Right)]),
            (
                "h(t(now-playing*):400,v(t(library*),t(queue*,settings)))".to_owned(),
                Some(L)
            )
        );
        assert_eq!(tiled(&mut tabs, &[Tile::Swap(Left)]).0, NESTED);
        assert_eq!(tiled(&mut tabs, &[Tile::Swap(Left)]).0, NESTED);
    }

    #[test]
    fn a_tab_joins_the_pane_beside_or_gets_one_at_the_edge() {
        let mut tabs = state(NESTED, Q);
        assert_eq!(
            tiled(&mut tabs, &[Tile::MoveTab(Left)]),
            (
                "h(t(library,queue*):400,v(t(now-playing*),t(settings*)))".to_owned(),
                Some(Q)
            )
        );
        // No pane is further left: it gets one, half as wide.
        assert_eq!(
            tiled(&mut tabs, &[Tile::MoveTab(Left)]).0,
            "h(t(queue*):200,t(library*):200,v(t(now-playing*),t(settings*)):600)"
        );
        // Alone in its pane at the edge, it stays.
        let at_the_edge = tiled(&mut tabs, &[]);
        assert_eq!(tiled(&mut tabs, &[Tile::MoveTab(Left)]), at_the_edge);
    }

    #[test]
    fn a_view_opens_in_the_half_beside_the_focused_pane() {
        let mut tabs = state("h(t(library*,queue))", L);
        assert_eq!(
            aside(&mut tabs, N, Bottom),
            "h(v(t(library*,queue),t(now-playing*)))"
        );
        assert_eq!(
            aside(&mut tabs, G, Right),
            "h(v(t(library*,queue),h(t(now-playing*),t(settings*))))"
        );
        // Along the split it is in, half of its own pane and not a third
        // of them all.
        let mut tabs = state("h(t(library*),t(now-playing*))", N);
        assert_eq!(
            aside(&mut tabs, G, Right),
            "h(t(library*):500,t(now-playing*):250,t(settings*):250)"
        );
        // One open elsewhere moves; the only tab of a pane has its own.
        assert_eq!(
            aside(&mut tabs, L, Bottom),
            "h(t(now-playing*):250,v(t(settings*),t(library*)):250)"
        );
        let before = encode(&tabs.layout().center);
        assert_eq!(aside(&mut tabs, L, Right), before);

        let mut empty = State::from_node(&decode("h()").unwrap());
        assert_eq!(aside(&mut empty, L, Right), "h(t(library*))");
    }

    #[test]
    fn a_pane_is_resized_by_a_share_of_the_workspace_down_to_the_least() {
        let wider = |by| Tile::Resize {
            axis: Axis::Horizontal,
            by,
        };
        let taller = |by| Tile::Resize {
            axis: Axis::Vertical,
            by,
        };
        let mut tabs = state(NESTED, L);
        let nested = |left: u32, right: u32| {
            format!("h(t(library*):{left},v(t(now-playing*),t(queue*,settings)):{right})")
        };
        assert_eq!(tiled(&mut tabs, &[wider(0.05)]).0, nested(450, 550));
        assert_eq!(tiled(&mut tabs, &[wider(-0.1)]).0, nested(350, 650));
        assert_eq!(tiled(&mut tabs, &[wider(0.9)]).0, nested(900, 100));
        assert_eq!(tiled(&mut tabs, &[wider(-0.9)]).0, nested(100, 900));
        // Nothing is over or under it.
        assert_eq!(tiled(&mut tabs, &[taller(0.05)]).0, nested(100, 900));
        // The last one takes from the one before it; the split around its
        // own is the one that has a width.
        tabs.update(Message::Focus(Q));
        assert_eq!(
            tiled(&mut tabs, &[taller(0.05), wider(-0.4)]).0,
            "h(t(library*):500,v(t(now-playing*):450,t(queue*,settings):550):500)"
        );
        assert_eq!(
            tiled(&mut tabs, &[Tile::Equalize]).0,
            "h(t(library*),v(t(now-playing*),t(queue*,settings)))"
        );
    }

    #[test]
    fn a_pane_goes_through_a_third_a_half_and_two_thirds() {
        let mut tabs = state("h(t(library*):200,t(queue*))", L);
        for width in [333, 500, 667, 333] {
            let (layout, _) = tiled(&mut tabs, &[Tile::CycleWidth]);
            assert_eq!(layout, format!("h(t(library*):{width},t(queue*):{})", 1_000 - width));
        }
        // With none beside it, its height does.
        let mut tabs = state("v(t(library*),t(queue*))", L);
        assert!(tiled(&mut tabs, &[Tile::CycleWidth]).0.contains(":667"));
    }

    #[test]
    fn a_split_is_turned_and_back() {
        let mut tabs = state("h(t(library*):300,t(queue*))", L);
        assert_eq!(tiled(&mut tabs, &[Tile::Turn]).0, "v(t(library*),t(queue*))");
        assert_eq!(tiled(&mut tabs, &[Tile::Turn]).0, "h(t(library*),t(queue*))");
        let mut alone = state("h(t(library*))", L);
        assert_eq!(tiled(&mut alone, &[Tile::Turn]).0, "h(t(library*))");
    }

    #[test]
    fn a_zoomed_pane_is_let_go_by_what_leaves_or_changes_it() {
        let mut tabs = state(NESTED, Q);
        tiled(&mut tabs, &[Tile::Zoom]);
        assert!(tabs.zoomed().is_some());
        // Its own tabs may go by; it is the pane that fills the workspace.
        tabs.update(Message::Cycle(super::super::Direction::Forward));
        assert!(tabs.zoomed().is_some());
        tiled(&mut tabs, &[Tile::Zoom]);
        assert_eq!(tabs.zoomed(), None);

        for leaves in [
            Message::Open(L),
            Message::Tile {
                tile: Tile::Focus(Left),
                area: Size::default(),
            },
            Message::OpenAside {
                kind: L,
                side: Bottom,
                area: Size::default(),
            },
        ] {
            let mut tabs = state(NESTED, Q);
            tiled(&mut tabs, &[Tile::Zoom]);
            tabs.update(leaves);
            assert_eq!(tabs.zoomed(), None);
        }
    }

    #[test]
    fn a_phone_s_two_halves_are_not_tiled() {
        let mut tabs = state("v(t(library*,queue),t(now-playing*))", L).stacked();
        let before = tiled(&mut tabs, &[]);
        let after = tiled(
            &mut tabs,
            &[Tile::Swap(Bottom), Tile::Turn, Tile::MoveTab(Bottom), Tile::Zoom],
        );
        assert_eq!(after, before);
        assert_eq!(tabs.zoomed(), None);
    }

    #[test]
    fn a_split_is_measured_as_the_dock_area_lays_it_out() {
        let some = |size| Some(px(size));
        let down = Axis::Vertical;
        assert!(extents(down, &[], 900.0).is_empty());
        assert_eq!(extents(down, &[None, None, None], 900.0), [300.0; 3]);
        // The last takes the rest, whatever its size.
        assert_eq!(extents(down, &[some(200.0), some(50.0)], 900.0), [200.0, 700.0]);
        assert_eq!(extents(down, &[some(200.0), None, None], 900.0), [200.0, 350.0, 350.0]);
        // Too narrow for its sizes, every one of them gives.
        assert_eq!(extents(down, &[some(900.0), None], 500.0), [450.0, 50.0]);

        // What the next cannot give, the ones past it do.
        let mut four = [300.0, 200.0, 150.0, 250.0];
        stretch(&mut four, 1, 300.0);
        assert_eq!(four, [200.0, 500.0, 100.0, 100.0]);
    }
    #[test]
    fn panes_side_by_side_stay_wide_enough_to_read_in_a_narrow_window() {
        let tabs = state("h(t(library*):480,t(queue*):640,t(now-playing*))", L);
        let drawn = |across| encode(&tabs.layout_in(across).center);
        // With room for all three, or not laid out, as they were left.
        let kept = encode(&tabs.layout().center);
        assert_eq!(drawn(1_600.0), kept);
        assert_eq!(drawn(1_360.0), kept);
        assert_eq!(drawn(0.0), kept);
        // Then those that have more than the least give the last its own.
        assert_eq!(drawn(1_040.0), "h(t(library*):360,t(queue*):440,t(now-playing*):240)");
        // Without the least for each, all are as wide.
        assert_eq!(drawn(660.0), "h(t(library*):220,t(queue*):220,t(now-playing*):220)");

        // One made narrower than that stays so.
        let tabs = state("h(t(library*):850,t(queue*):150)", L);
        assert_eq!(encode(&tabs.layout_in(1_000.0).center), "h(t(library*):850,t(queue*):150)");
        // Panes in a pane, by what that has.
        let tabs = state("h(t(library*):300,v(h(t(queue*):250,t(now-playing*)),t(settings*)))", L);
        assert_eq!(
            encode(&tabs.layout_in(760.0).center),
            "h(t(library*):300,v(h(t(queue*):230,t(now-playing*):230),t(settings*)))"
        );
    }
}
