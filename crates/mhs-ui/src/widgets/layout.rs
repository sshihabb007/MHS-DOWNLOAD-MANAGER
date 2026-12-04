//! `taffy::TaffyTree` wrapper with DPI pixel snapping and zero-overlap hitbox queries.

use mhs_core::error::{MhsError, MhsResult};
use taffy::{AvailableSpace, NodeId, Size, Style, TaffyError, TaffyTree};

use super::RectF;

/// Tagged rectangular hitbox for mouse hover/click dispatch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hitbox<T> {
    pub rect: RectF,
    pub tag: T,
}

impl<T> Hitbox<T> {
    #[inline]
    pub const fn new(rect: RectF, tag: T) -> Self {
        Self { rect, tag }
    }
}

/// Snaps a DIP rectangle onto the physical pixel grid for `scale` (`dpi / 96.0 * user_scale`),
/// preventing hairline seams and subpixel bleed between adjacent cells.
#[inline]
pub fn snap_rect_to_pixels(rect: RectF, scale: f32) -> RectF {
    let s = if scale.is_finite() && scale > 0.05 {
        scale
    } else {
        1.0
    };
    let left = (rect.x * s).round() / s;
    let top = (rect.y * s).round() / s;
    let right = ((rect.x + rect.width) * s).round() / s;
    let bottom = ((rect.y + rect.height) * s).round() / s;
    RectF::from_ltrb(left, top, right.max(left), bottom.max(top))
}

/// Returns the topmost matching hitbox tag at `(x, y)` (iterating back-to-front).
#[inline]
pub fn hit_test<T: Copy>(hitboxes: &[Hitbox<T>], x: f32, y: f32) -> Option<T> {
    hitboxes
        .iter()
        .rev()
        .find(|h| h.rect.contains(x, y))
        .map(|h| h.tag)
}

/// Returns `true` if `a` and `b` have non-trivial interior area overlap (`> 0.01` DIP).
#[inline]
pub fn rects_overlap(a: RectF, b: RectF) -> bool {
    const EPS: f32 = 0.01;
    let x_overlap = (a.right().min(b.right())) - (a.x.max(b.x));
    let y_overlap = (a.bottom().min(b.bottom())) - (a.y.max(b.y));
    x_overlap > EPS && y_overlap > EPS
}

/// Returns `true` if any pair of hitboxes in `hitboxes` overlaps.
pub fn any_hitboxes_overlap<T>(hitboxes: &[Hitbox<T>]) -> bool {
    for i in 0..hitboxes.len() {
        for j in (i + 1)..hitboxes.len() {
            if rects_overlap(hitboxes[i].rect, hitboxes[j].rect) {
                return true;
            }
        }
    }
    false
}

/// Persistent `taffy::TaffyTree<()>` layout engine reused across widget layout passes.
#[derive(Debug)]
pub struct TaffyLayoutEngine {
    tree: TaffyTree<()>,
}

impl Default for TaffyLayoutEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TaffyLayoutEngine {
    pub fn new() -> Self {
        Self {
            tree: TaffyTree::new(),
        }
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            tree: TaffyTree::with_capacity(capacity),
        }
    }

    pub fn clear(&mut self) {
        self.tree.clear();
    }

    pub fn new_leaf(&mut self, style: Style) -> MhsResult<NodeId> {
        self.tree.new_leaf(style).map_err(map_taffy_err)
    }

    pub fn new_with_children(&mut self, style: Style, children: &[NodeId]) -> MhsResult<NodeId> {
        self.tree
            .new_with_children(style, children)
            .map_err(map_taffy_err)
    }

    pub fn set_style(&mut self, node: NodeId, style: Style) -> MhsResult<()> {
        self.tree.set_style(node, style).map_err(map_taffy_err)
    }

    pub fn set_children(&mut self, parent: NodeId, children: &[NodeId]) -> MhsResult<()> {
        self.tree
            .set_children(parent, children)
            .map_err(map_taffy_err)
    }

    pub fn add_child(&mut self, parent: NodeId, child: NodeId) -> MhsResult<()> {
        self.tree.add_child(parent, child).map_err(map_taffy_err)
    }

    pub fn compute_layout(&mut self, root: NodeId, width: f32, height: f32) -> MhsResult<()> {
        let space = Size {
            width: AvailableSpace::Definite(width.max(0.0)),
            height: AvailableSpace::Definite(height.max(0.0)),
        };
        self.tree.compute_layout(root, space).map_err(map_taffy_err)
    }

    /// Returns a node's layout rectangle translated by `(origin_x, origin_y)` and snapped to `scale`.
    pub fn node_rect_at(
        &self,
        node: NodeId,
        origin_x: f32,
        origin_y: f32,
        scale: f32,
    ) -> MhsResult<RectF> {
        let layout = self.tree.layout(node).map_err(map_taffy_err)?;
        let raw = RectF::new(
            origin_x + layout.location.x,
            origin_y + layout.location.y,
            layout.size.width,
            layout.size.height,
        );
        Ok(snap_rect_to_pixels(raw, scale))
    }

    /// Computes child rects for `parent` relative to `parent_origin` into `out` without reallocating.
    pub fn collect_child_rects(
        &self,
        parent: NodeId,
        parent_origin_x: f32,
        parent_origin_y: f32,
        scale: f32,
        out: &mut Vec<RectF>,
    ) -> MhsResult<()> {
        out.clear();
        let parent_layout = self.tree.layout(parent).map_err(map_taffy_err)?;
        let base_x = parent_origin_x + parent_layout.location.x;
        let base_y = parent_origin_y + parent_layout.location.y;
        let children = self.tree.children(parent).map_err(map_taffy_err)?;
        for child in children {
            let child_layout = self.tree.layout(child).map_err(map_taffy_err)?;
            let raw = RectF::new(
                base_x + child_layout.location.x,
                base_y + child_layout.location.y,
                child_layout.size.width,
                child_layout.size.height,
            );
            out.push(snap_rect_to_pixels(raw, scale));
        }
        Ok(())
    }
}

fn map_taffy_err(err: TaffyError) -> MhsError {
    MhsError::Internal(format!("taffy layout error: {err}"))
}
