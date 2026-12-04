//! 100k-row O(visible) `VirtualGrid` with 8 v1.2.4 columns, sort/resize/multi-select, and OLE Drag & Drop.

use std::cmp::Ordering;
use std::fmt;
use std::mem::ManuallyDrop;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use mhs_app::DownloadRowView;
use mhs_core::error::{MhsError, MhsResult};
use mhs_core::models::DownloadStatus;
use mhs_core::path_safety::is_unc_or_device_path;
use mhs_core::ssrf::validate_external_uri;
use taffy::{Dimension, FlexDirection, NodeId, Style};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC, E_NOTIMPL,
    HGLOBAL, POINT, POINTL, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{
    DATADIR_GET, DVASPECT_CONTENT, FORMATETC, IAdviseSink, IDataObject, IDataObject_Impl,
    IDataObject_Vtbl, IEnumFORMATETC, IEnumFORMATETC_Impl, IEnumFORMATETC_Vtbl, IEnumSTATDATA,
    STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE,
    DROPEFFECT_NONE, DoDragDrop, IDropSource, IDropSource_Impl, IDropSource_Vtbl, IDropTarget,
    IDropTarget_Impl, IDropTarget_Vtbl, ReleaseStgMedium,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::DROPFILES;
use windows::core::{Error as WinError, HRESULT, Ref, Result as WinResult};

use super::layout::TaffyLayoutEngine;
use super::sparkline::{SpeedUnit, write_formatted_speed};
use super::uia::{UiaControlType, UiaNodeInfo};
use super::{
    DrawList, PointF, RectF, SingleComBox, SingleComImpl, TextDrawStyle, ThemeColor,
    into_com_interface,
};
use crate::font_cache::TextAlignment;
use crate::theme_runtime::{ColorToken, ThemePaletteRuntime};

const DEFAULT_ROW_HEIGHT: f32 = 34.0;
const DEFAULT_HEADER_HEIGHT: f32 = 32.0;
const OVERSCAN_ROWS: usize = 2;

/// All 8 columns matching v1.2.4 specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum GridColumnId {
    FileName = 0,
    Size = 1,
    Status = 2,
    Progress = 3,
    Speed = 4,
    TimeLeft = 5,
    QueueCategory = 6,
    Added = 7,
}

impl GridColumnId {
    pub const ALL: [Self; 8] = [
        Self::FileName,
        Self::Size,
        Self::Status,
        Self::Progress,
        Self::Speed,
        Self::TimeLeft,
        Self::QueueCategory,
        Self::Added,
    ];

    #[inline]
    pub const fn title(self) -> &'static str {
        match self {
            Self::FileName => "File Name",
            Self::Size => "Size",
            Self::Status => "Status",
            Self::Progress => "Progress",
            Self::Speed => "Speed",
            Self::TimeLeft => "Time Left",
            Self::QueueCategory => "Queue / Category",
            Self::Added => "Added",
        }
    }
}

/// Column configuration for [`VirtualGrid`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridColumn {
    pub id: GridColumnId,
    pub title: &'static str,
    pub width: f32,
    pub min_width: f32,
    pub max_width: f32,
    pub align: TextAlignment,
}

/// Modifier key state for multi-select clicks and keyboard navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GridKeyModifiers {
    pub ctrl: bool,
    pub shift: bool,
}

/// Keyboard navigation keys handled by [`VirtualGrid`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridNavKey {
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

/// Hit-test target inside [`VirtualGrid`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GridHitTarget {
    Header(GridColumnId),
    ColumnDivider(GridColumnId),
    Row(usize),
}

/// High-performance 100k-row `taffy`-laid-out virtualized download grid.
///
/// Maintains a reusable `sort_order: Vec<usize>` updated only when rows or sort columns change
/// and slices each frame strictly to `first_row..end_row` (+2 overscan) into a reused [`DrawList`].
#[derive(Debug)]
pub struct VirtualGrid {
    columns: [GridColumn; 8],
    row_height: f32,
    header_height: f32,
    scroll_offset_y: f32,
    sort_column: Option<GridColumnId>,
    sort_ascending: bool,
    sort_order: Vec<usize>,
    selected_flags: Vec<bool>,
    selected_count: usize,
    anchor_visual_row: Option<usize>,
    focused_visual_row: Option<usize>,
    hovered_visual_row: Option<usize>,
    speed_unit: SpeedUnit,
    last_rendered_range: Range<usize>,

    // Persistent `taffy` node pool for O(visible) row/column layout with zero per-frame allocations
    engine: TaffyLayoutEngine,
    root_node: Option<NodeId>,
    header_node: Option<NodeId>,
    header_col_nodes: [Option<NodeId>; 8],
    body_node: Option<NodeId>,
    row_pool: Vec<NodeId>,
    col_rects: [RectF; 8],
    row_rects: Vec<RectF>,
    header_rect: RectF,
    body_rect: RectF,
    layout_dirty: bool,
    last_viewport: Option<(RectF, u32)>,
}

impl Default for VirtualGrid {
    fn default() -> Self {
        Self::new()
    }
}

impl VirtualGrid {
    pub fn new() -> Self {
        let columns = [
            GridColumn {
                id: GridColumnId::FileName,
                title: GridColumnId::FileName.title(),
                width: 310.0,
                min_width: 140.0,
                max_width: 820.0,
                align: TextAlignment::Leading,
            },
            GridColumn {
                id: GridColumnId::Size,
                title: GridColumnId::Size.title(),
                width: 96.0,
                min_width: 60.0,
                max_width: 240.0,
                align: TextAlignment::Leading,
            },
            GridColumn {
                id: GridColumnId::Status,
                title: GridColumnId::Status.title(),
                width: 112.0,
                min_width: 72.0,
                max_width: 260.0,
                align: TextAlignment::Center,
            },
            GridColumn {
                id: GridColumnId::Progress,
                title: GridColumnId::Progress.title(),
                width: 124.0,
                min_width: 76.0,
                max_width: 320.0,
                align: TextAlignment::Leading,
            },
            GridColumn {
                id: GridColumnId::Speed,
                title: GridColumnId::Speed.title(),
                width: 102.0,
                min_width: 64.0,
                max_width: 260.0,
                align: TextAlignment::Leading,
            },
            GridColumn {
                id: GridColumnId::TimeLeft,
                title: GridColumnId::TimeLeft.title(),
                width: 96.0,
                min_width: 60.0,
                max_width: 240.0,
                align: TextAlignment::Leading,
            },
            GridColumn {
                id: GridColumnId::QueueCategory,
                title: GridColumnId::QueueCategory.title(),
                width: 170.0,
                min_width: 84.0,
                max_width: 380.0,
                align: TextAlignment::Leading,
            },
            GridColumn {
                id: GridColumnId::Added,
                title: GridColumnId::Added.title(),
                width: 108.0,
                min_width: 72.0,
                max_width: 260.0,
                align: TextAlignment::Leading,
            },
        ];

        Self {
            columns,
            row_height: DEFAULT_ROW_HEIGHT,
            header_height: DEFAULT_HEADER_HEIGHT,
            scroll_offset_y: 0.0,
            sort_column: None,
            sort_ascending: true,
            sort_order: Vec::new(),
            selected_flags: Vec::new(),
            selected_count: 0,
            anchor_visual_row: None,
            focused_visual_row: None,
            hovered_visual_row: None,
            speed_unit: SpeedUnit::MegaBytesPerSec,
            last_rendered_range: 0..0,
            engine: TaffyLayoutEngine::with_capacity(64),
            root_node: None,
            header_node: None,
            header_col_nodes: [None; 8],
            body_node: None,
            row_pool: Vec::with_capacity(48),
            col_rects: [RectF::default(); 8],
            row_rects: Vec::with_capacity(48),
            header_rect: RectF::default(),
            body_rect: RectF::default(),
            layout_dirty: true,
            last_viewport: None,
        }
    }

    #[inline]
    pub fn columns(&self) -> &[GridColumn; 8] {
        &self.columns
    }

    #[inline]
    pub fn row_height(&self) -> f32 {
        self.row_height
    }

    #[inline]
    pub fn header_height(&self) -> f32 {
        self.header_height
    }

    #[inline]
    pub fn speed_unit(&self) -> SpeedUnit {
        self.speed_unit
    }

    #[inline]
    pub fn set_speed_unit(&mut self, unit: SpeedUnit) {
        self.speed_unit = unit;
    }

    #[inline]
    pub fn sort_column(&self) -> Option<GridColumnId> {
        self.sort_column
    }

    #[inline]
    pub fn sort_ascending(&self) -> bool {
        self.sort_ascending
    }

    #[inline]
    pub fn sort_order(&self) -> &[usize] {
        &self.sort_order
    }

    #[inline]
    pub fn last_rendered_range(&self) -> Range<usize> {
        self.last_rendered_range.clone()
    }

    #[inline]
    pub fn scroll_offset_y(&self) -> f32 {
        self.scroll_offset_y
    }

    #[inline]
    pub fn set_hovered_row(&mut self, visual_row: Option<usize>) {
        self.hovered_visual_row = visual_row;
    }

    /// Sets column width clamped strictly to `[min_width, max_width]`.
    pub fn set_column_width(&mut self, col_idx: usize, width: f32) -> f32 {
        let Some(col) = self.columns.get_mut(col_idx) else {
            return 0.0;
        };
        let safe = if width.is_finite() {
            width.clamp(col.min_width, col.max_width)
        } else {
            col.min_width
        };
        if (col.width - safe).abs() > 0.01 {
            col.width = safe;
            self.layout_dirty = true;
        }
        col.width
    }

    pub fn resize_column(&mut self, col_id: GridColumnId, delta_px: f32) -> f32 {
        let idx = col_id as usize;
        let next = self.columns[idx].width + delta_px;
        self.set_column_width(idx, next)
    }

    /// Rebuilds the reusable `sort_order` index array and resizes selection bitvec ONLY when rows
    /// or sort order change — never called on scroll/paint frames.
    pub fn sync_rows(&mut self, rows: &[DownloadRowView]) {
        self.sort_order.clear();
        self.sort_order.extend(0..rows.len());
        if let Some(col) = self.sort_column {
            let asc = self.sort_ascending;
            self.sort_order
                .sort_unstable_by(|&a, &b| compare_rows(&rows[a], &rows[b], col, asc, a, b));
        }

        if self.selected_flags.len() != rows.len() {
            self.selected_flags.resize(rows.len(), false);
            self.selected_flags.fill(false);
            self.selected_count = 0;
            self.anchor_visual_row = None;
            self.focused_visual_row = None;
        }
    }

    pub fn sort_by(&mut self, rows: &[DownloadRowView], col: GridColumnId, ascending: bool) {
        self.sort_column = Some(col);
        self.sort_ascending = ascending;
        self.sync_rows(rows);
    }

    pub fn toggle_sort(&mut self, rows: &[DownloadRowView], col: GridColumnId) {
        let next_asc = if self.sort_column == Some(col) {
            !self.sort_ascending
        } else {
            matches!(
                col,
                GridColumnId::FileName | GridColumnId::Status | GridColumnId::QueueCategory
            )
        };
        self.sort_by(rows, col, next_asc);
    }

    #[inline]
    pub fn visual_to_data_index(&self, visual_row: usize) -> Option<usize> {
        self.sort_order.get(visual_row).copied()
    }

    #[inline]
    pub fn max_scroll_y(&self, total_rows: usize, viewport: RectF) -> f32 {
        let body_h = (viewport.height - self.header_height).max(0.0);
        let content_h = (total_rows as f32) * self.row_height;
        (content_h - body_h).max(0.0)
    }

    #[inline]
    pub fn set_scroll_offset_y(&mut self, y: f32, total_rows: usize, viewport: RectF) {
        let safe = if y.is_finite() { y } else { 0.0 };
        self.scroll_offset_y = safe.clamp(0.0, self.max_scroll_y(total_rows, viewport));
    }

    #[inline]
    pub fn scroll_by(&mut self, delta_y: f32, total_rows: usize, viewport: RectF) {
        self.set_scroll_offset_y(self.scroll_offset_y + delta_y, total_rows, viewport);
    }

    /// Computes exact O(visible) row slice (`first_row..end_row` with +2 overscan).
    #[inline]
    pub fn visible_range(&self, total_rows: usize, viewport: RectF) -> Range<usize> {
        if total_rows == 0 || viewport.height <= self.header_height || self.row_height <= 0.0 {
            return 0..0;
        }
        let body_h = (viewport.height - self.header_height).max(0.0);
        let first = (self.scroll_offset_y / self.row_height).floor().max(0.0) as usize;
        let first = first.min(total_rows.saturating_sub(1));
        let vis_count = (body_h / self.row_height).ceil().max(1.0) as usize;
        let end = (first + vis_count + OVERSCAN_ROWS).min(total_rows);
        first..end
    }

    #[inline]
    pub fn selected_count(&self) -> usize {
        self.selected_count
    }

    #[inline]
    pub fn focused_visual_row(&self) -> Option<usize> {
        self.focused_visual_row
    }

    #[inline]
    pub fn is_data_row_selected(&self, data_idx: usize) -> bool {
        self.selected_flags.get(data_idx).copied().unwrap_or(false)
    }

    pub fn selected_data_indices(&self) -> Vec<usize> {
        let mut out = Vec::with_capacity(self.selected_count);
        for (idx, &sel) in self.selected_flags.iter().enumerate() {
            if sel {
                out.push(idx);
            }
        }
        out
    }

    pub fn clear_selection(&mut self) {
        if self.selected_count > 0 {
            self.selected_flags.fill(false);
            self.selected_count = 0;
        }
    }

    pub fn select_all(&mut self, total_rows: usize) {
        if self.selected_flags.len() != total_rows {
            self.selected_flags.resize(total_rows, false);
        }
        self.selected_flags.fill(true);
        self.selected_count = total_rows;
        if total_rows > 0 && self.anchor_visual_row.is_none() {
            self.anchor_visual_row = Some(0);
        }
    }

    fn set_data_selected(&mut self, data_idx: usize, selected: bool) {
        if let Some(slot) = self.selected_flags.get_mut(data_idx)
            && *slot != selected
        {
            *slot = selected;
            if selected {
                self.selected_count += 1;
            } else {
                self.selected_count = self.selected_count.saturating_sub(1);
            }
        }
    }

    fn ensure_selection_capacity(&mut self, total_rows: usize) {
        if self.selected_flags.len() != total_rows {
            self.selected_flags.resize(total_rows, false);
            self.selected_count = self.selected_flags.iter().filter(|&&b| b).count();
        }
        if self.sort_order.len() != total_rows {
            self.sort_order.clear();
            self.sort_order.extend(0..total_rows);
        }
    }

    /// Handles `Click`, `Ctrl+Click`, and `Shift+Click` selection on a visual row.
    pub fn click_row(&mut self, visual_row: usize, modifiers: GridKeyModifiers, total_rows: usize) {
        if visual_row >= total_rows {
            return;
        }
        self.ensure_selection_capacity(total_rows);
        let Some(data_idx) = self.visual_to_data_index(visual_row) else {
            return;
        };

        if modifiers.shift {
            let anchor = self
                .anchor_visual_row
                .unwrap_or(visual_row)
                .min(total_rows - 1);
            let lo = anchor.min(visual_row);
            let hi = anchor.max(visual_row);
            if !modifiers.ctrl {
                self.clear_selection();
            }
            for v in lo..=hi {
                if let Some(di) = self.visual_to_data_index(v) {
                    self.set_data_selected(di, true);
                }
            }
            self.focused_visual_row = Some(visual_row);
        } else if modifiers.ctrl {
            let currently = self.is_data_row_selected(data_idx);
            self.set_data_selected(data_idx, !currently);
            self.anchor_visual_row = Some(visual_row);
            self.focused_visual_row = Some(visual_row);
        } else {
            self.clear_selection();
            self.set_data_selected(data_idx, true);
            self.anchor_visual_row = Some(visual_row);
            self.focused_visual_row = Some(visual_row);
        }
    }

    /// Handles `Up` / `Down` / `PageUp` / `PageDown` / `Home` / `End` keyboard navigation.
    pub fn handle_key(
        &mut self,
        key: GridNavKey,
        modifiers: GridKeyModifiers,
        total_rows: usize,
        viewport: RectF,
    ) -> bool {
        if total_rows == 0 {
            return false;
        }
        self.ensure_selection_capacity(total_rows);
        let body_h = (viewport.height - self.header_height).max(self.row_height);
        let page_step = (body_h / self.row_height).floor().max(1.0) as usize;
        let current = self.focused_visual_row.unwrap_or(0).min(total_rows - 1);

        let next = match key {
            GridNavKey::Up => current.saturating_sub(1),
            GridNavKey::Down => (current + 1).min(total_rows - 1),
            GridNavKey::PageUp => current.saturating_sub(page_step),
            GridNavKey::PageDown => (current + page_step).min(total_rows - 1),
            GridNavKey::Home => 0,
            GridNavKey::End => total_rows - 1,
        };

        self.click_row(next, modifiers, total_rows);
        self.ensure_visual_row_visible(next, total_rows, viewport);
        true
    }

    fn ensure_visual_row_visible(&mut self, visual_row: usize, total_rows: usize, viewport: RectF) {
        let body_h = (viewport.height - self.header_height).max(0.0);
        let row_top = (visual_row as f32) * self.row_height;
        let row_bottom = row_top + self.row_height;
        if row_top < self.scroll_offset_y {
            self.set_scroll_offset_y(row_top, total_rows, viewport);
        } else if row_bottom > self.scroll_offset_y + body_h {
            self.set_scroll_offset_y(row_bottom - body_h, total_rows, viewport);
        }
    }

    /// Hit-tests header columns, header column dividers, or visible body rows.
    pub fn hit_test(
        &self,
        x: f32,
        y: f32,
        viewport: RectF,
        total_rows: usize,
    ) -> Option<GridHitTarget> {
        if !viewport.contains(x, y) {
            return None;
        }
        if y < viewport.y + self.header_height {
            let mut cursor_x = viewport.x;
            for col in &self.columns {
                let right = cursor_x + col.width;
                if (x - right).abs() <= 4.0 {
                    return Some(GridHitTarget::ColumnDivider(col.id));
                }
                if x >= cursor_x && x < right {
                    return Some(GridHitTarget::Header(col.id));
                }
                cursor_x = right;
            }
            return None;
        }

        let rel_y = (y - (viewport.y + self.header_height)) + self.scroll_offset_y;
        if rel_y < 0.0 {
            return None;
        }
        let vis_row = (rel_y / self.row_height).floor() as usize;
        if vis_row < total_rows {
            Some(GridHitTarget::Row(vis_row))
        } else {
            None
        }
    }

    fn ensure_taffy_layout(&mut self, viewport: RectF, visible_len: usize, scale: f32) {
        let scale_key = (scale * 1000.0).round() as u32;
        if !self.layout_dirty
            && self.last_viewport == Some((viewport, scale_key))
            && visible_len <= self.row_pool.len()
            && self.root_node.is_some()
        {
            // Keep `taffy` row rects synchronized without rebuilding the tree.
            self.update_visible_taffy_rects(viewport, visible_len, scale);
            return;
        }

        // Rebuild persistent node tree once on initialization, column resize, or viewport resize.
        self.engine.clear();
        self.row_pool.clear();

        let mut h_nodes = [None; 8];
        let mut h_vec = Vec::with_capacity(8);
        for (i, col) in self.columns.iter().enumerate() {
            if let Ok(n) = self.engine.new_leaf(Style {
                size: taffy::Size {
                    width: Dimension::Length(col.width),
                    height: Dimension::Length(self.header_height),
                },
                flex_shrink: 0.0,
                ..Default::default()
            }) {
                h_nodes[i] = Some(n);
                h_vec.push(n);
            }
        }
        self.header_col_nodes = h_nodes;

        let header = self
            .engine
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    size: taffy::Size {
                        width: Dimension::Percent(1.0),
                        height: Dimension::Length(self.header_height),
                    },
                    flex_shrink: 0.0,
                    ..Default::default()
                },
                &h_vec,
            )
            .ok();
        self.header_node = header;

        let pool_target = visible_len.max(32);
        for _ in 0..pool_target {
            if let Ok(rn) = self.engine.new_leaf(Style {
                size: taffy::Size {
                    width: Dimension::Percent(1.0),
                    height: Dimension::Length(self.row_height),
                },
                flex_shrink: 0.0,
                ..Default::default()
            }) {
                self.row_pool.push(rn);
            }
        }

        let body = self
            .engine
            .new_with_children(
                Style {
                    flex_direction: FlexDirection::Column,
                    flex_grow: 1.0,
                    ..Default::default()
                },
                &self.row_pool,
            )
            .ok();
        self.body_node = body;

        if let (Some(h), Some(b)) = (header, body) {
            self.root_node = self
                .engine
                .new_with_children(
                    Style {
                        flex_direction: FlexDirection::Column,
                        size: taffy::Size {
                            width: Dimension::Length(viewport.width),
                            height: Dimension::Length(viewport.height),
                        },
                        ..Default::default()
                    },
                    &[h, b],
                )
                .ok();
        }

        self.layout_dirty = false;
        self.last_viewport = Some((viewport, scale_key));
        self.update_visible_taffy_rects(viewport, visible_len, scale);
    }

    fn update_visible_taffy_rects(&mut self, viewport: RectF, visible_len: usize, scale: f32) {
        let Some(root) = self.root_node else {
            return;
        };
        let _ = self
            .engine
            .compute_layout(root, viewport.width, viewport.height);

        if let Some(header) = self.header_node {
            if let Ok(hr) = self
                .engine
                .node_rect_at(header, viewport.x, viewport.y, scale)
            {
                self.header_rect = hr;
            }
            let mut cx = self.header_rect.x;
            for (i, node_opt) in self.header_col_nodes.iter().enumerate() {
                if let Some(n) = node_opt
                    && let Ok(cr) =
                        self.engine
                            .node_rect_at(*n, self.header_rect.x, self.header_rect.y, scale)
                {
                    self.col_rects[i] = cr;
                    cx = cr.right();
                } else {
                    let w = self.columns[i].width;
                    self.col_rects[i] = RectF::new(cx, self.header_rect.y, w, self.header_height);
                    cx += w;
                }
            }
        }

        if let Some(body) = self.body_node {
            if let Ok(br) = self
                .engine
                .node_rect_at(body, viewport.x, viewport.y, scale)
            {
                self.body_rect = br;
            }
            self.row_rects.clear();
            let count = visible_len.min(self.row_pool.len());
            for &rn in self.row_pool.iter().take(count) {
                if let Ok(rr) =
                    self.engine
                        .node_rect_at(rn, self.body_rect.x, self.body_rect.y, scale)
                {
                    self.row_rects.push(rr);
                }
            }
        }
    }

    /// Emits O(visible) draw commands into `draw_list` with zero per-frame heap churn in steady state.
    pub fn build_draw_list(
        &mut self,
        rows: &[DownloadRowView],
        viewport: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) {
        if viewport.width < 16.0 || viewport.height < self.header_height {
            self.last_rendered_range = 0..0;
            return;
        }

        let range = self.visible_range(rows.len(), viewport);
        self.last_rendered_range = range.clone();

        self.ensure_taffy_layout(viewport, range.len(), palette.scale_factor());

        // Grid background
        draw_list.fill_rect(viewport, ColorToken::BackgroundMain);

        // Header bar
        draw_list.push_clip(self.header_rect);
        draw_list.fill_rect(self.header_rect, ColorToken::BackgroundSidebar);
        draw_list.draw_line(
            PointF::new(self.header_rect.x, self.header_rect.bottom() - 0.5),
            PointF::new(self.header_rect.right(), self.header_rect.bottom() - 0.5),
            1.0,
            ColorToken::Border,
        );

        let header_style = TextDrawStyle::default()
            .with_size(11.0)
            .with_weight(700)
            .with_alignment(TextAlignment::Leading);
        for (i, col) in self.columns.iter().enumerate() {
            let cell = self.col_rects[i];
            if cell.x >= viewport.right() {
                break;
            }
            let sorted = self.sort_column == Some(col.id);
            let txt_col = if sorted {
                ColorToken::TextPrimary
            } else {
                ColorToken::TextSecondary
            };
            let arrow = if sorted {
                if self.sort_ascending { " ↑" } else { " ↓" }
            } else {
                ""
            };
            draw_list.draw_text_fmt(
                cell.inset(8.0, 0.0),
                header_style,
                txt_col,
                format_args!("{}{}", col.title, arrow),
            );
            draw_list.draw_line(
                PointF::new(cell.right() - 0.5, cell.y + 4.0),
                PointF::new(cell.right() - 0.5, cell.bottom() - 4.0),
                1.0,
                ColorToken::BorderInactive,
            );
        }
        draw_list.pop_clip();

        if range.is_empty() {
            return;
        }

        // Scrollable body viewport clip
        draw_list.push_clip(self.body_rect);

        let sub_row_offset = -(self.scroll_offset_y - (range.start as f32) * self.row_height);
        let text_regular = TextDrawStyle::default()
            .with_size(12.0)
            .with_weight(400)
            .with_alignment(TextAlignment::Leading);
        let text_bold = TextDrawStyle::default()
            .with_size(12.0)
            .with_weight(600)
            .with_alignment(TextAlignment::Leading);
        let text_badge = TextDrawStyle::default()
            .with_size(11.0)
            .with_weight(700)
            .with_alignment(TextAlignment::Center);

        for (slot_idx, visual_row) in range.clone().enumerate() {
            let data_idx = self
                .sort_order
                .get(visual_row)
                .copied()
                .unwrap_or(visual_row);
            let Some(row) = rows.get(data_idx) else {
                continue;
            };

            let base_y = self
                .row_rects
                .get(slot_idx)
                .map(|r| r.y)
                .unwrap_or_else(|| self.body_rect.y + (slot_idx as f32) * self.row_height);
            let row_rect = RectF::new(
                self.body_rect.x,
                base_y + sub_row_offset,
                self.body_rect.width,
                self.row_height,
            );

            let selected = self.is_data_row_selected(data_idx);
            let hovered = !selected && self.hovered_visual_row == Some(visual_row);

            if selected {
                draw_list.fill_rect(
                    row_rect,
                    ThemeColor::with_alpha(ColorToken::AccentPrimary, 0.22),
                );
            } else if hovered {
                draw_list.fill_rect(row_rect, ColorToken::CaptionButtonHover);
            } else if visual_row % 2 == 1 {
                draw_list.fill_rect(row_rect, ColorToken::GridAlternate);
            }

            draw_list.draw_line(
                PointF::new(row_rect.x, row_rect.bottom() - 0.5),
                PointF::new(row_rect.right(), row_rect.bottom() - 0.5),
                1.0,
                ThemeColor::with_alpha(ColorToken::BorderInactive, 0.55),
            );

            // Render all 8 v1.2.4 columns
            // 0: File Name
            let c0 = self.col_rects[0];
            if c0.x < viewport.right() {
                let cell = RectF::new(c0.x, row_rect.y, c0.width, row_rect.height);
                draw_list.draw_text(
                    cell.inset(8.0, 0.0),
                    &row.file_name,
                    text_bold,
                    ColorToken::TextPrimary,
                );
            }

            // 1: Size
            let c1 = self.col_rects[1];
            if c1.x < viewport.right() {
                let cell = RectF::new(c1.x, row_rect.y, c1.width, row_rect.height);
                draw_list.draw_text_fmt(
                    cell.inset(8.0, 0.0),
                    text_regular,
                    ColorToken::TextSecondary,
                    format_args!("{}", FmtBytes(row.total_bytes)),
                );
            }

            // 2: Status badge
            let c2 = self.col_rects[2];
            if c2.x < viewport.right() {
                let (status_word, status_tok) = resolve_status_badge(row);
                let badge = RectF::new(
                    c2.x + 8.0,
                    row_rect.y + 6.0,
                    (c2.width - 16.0).max(20.0),
                    (row_rect.height - 12.0).max(14.0),
                );
                draw_list.fill_rounded_rect(badge, 5.0, ThemeColor::with_alpha(status_tok, 0.18));
                draw_list.draw_text(badge, status_word, text_badge, status_tok);
            }

            // 3: Inline Progress Bar + %
            let c3 = self.col_rects[3];
            if c3.x < viewport.right() {
                let cell = RectF::new(c3.x, row_rect.y, c3.width, row_rect.height);
                let pct = row.percent.clamp(0.0, 100.0);
                let track = RectF::new(
                    cell.x + 8.0,
                    cell.bottom() - 9.0,
                    (cell.width - 16.0).max(12.0),
                    4.0,
                );
                draw_list.fill_rounded_rect(track, 2.0, ColorToken::Border);
                let frac = (pct / 100.0) as f32;
                if frac > 0.005 {
                    let bar_tok = match row.status {
                        DownloadStatus::Completed => ColorToken::AccentGreen,
                        DownloadStatus::Paused => ColorToken::AccentAmber,
                        DownloadStatus::Error => ColorToken::AccentRed,
                        _ => ColorToken::AccentPrimary,
                    };
                    draw_list.fill_rounded_rect(
                        RectF::new(
                            track.x,
                            track.y,
                            (track.width * frac).max(3.0),
                            track.height,
                        ),
                        2.0,
                        bar_tok,
                    );
                }
                let pct_rect = RectF::new(
                    cell.x + 8.0,
                    cell.y + 3.0,
                    (cell.width - 16.0).max(12.0),
                    18.0,
                );
                draw_list.draw_text_fmt(
                    pct_rect,
                    text_regular,
                    ColorToken::TextPrimary,
                    format_args!("{pct:.1}%"),
                );
            }

            // 4: Speed
            let c4 = self.col_rects[4];
            if c4.x < viewport.right() {
                let cell = RectF::new(c4.x, row_rect.y, c4.width, row_rect.height);
                if row.speed_bps > 5.0 {
                    draw_list.draw_text_fmt(
                        cell.inset(8.0, 0.0),
                        text_regular,
                        ColorToken::AccentCyan,
                        format_args!("{}", FmtSpeed(row.speed_bps, self.speed_unit)),
                    );
                } else {
                    draw_list.draw_text(
                        cell.inset(8.0, 0.0),
                        "—",
                        text_regular,
                        ColorToken::TextSecondary,
                    );
                }
            }

            // 5: Time Left
            let c5 = self.col_rects[5];
            if c5.x < viewport.right() {
                let cell = RectF::new(c5.x, row_rect.y, c5.width, row_rect.height);
                draw_list.draw_text_fmt(
                    cell.inset(8.0, 0.0),
                    text_regular,
                    ColorToken::TextSecondary,
                    format_args!("{}", FmtEta(row.eta_seconds, row.status)),
                );
            }

            // 6: Queue / Category
            let c6 = self.col_rects[6];
            if c6.x < viewport.right() {
                let cell = RectF::new(c6.x, row_rect.y, c6.width, row_rect.height);
                let q = if row.queue_name.is_empty() {
                    "Main"
                } else {
                    row.queue_name.as_str()
                };
                let cat = if row.category_name.is_empty() {
                    "General"
                } else {
                    row.category_name.as_str()
                };
                draw_list.draw_text_fmt(
                    cell.inset(8.0, 0.0),
                    text_regular,
                    ColorToken::TextSecondary,
                    format_args!("{q} / {cat}"),
                );
            }

            // 7: Added
            let c7 = self.col_rects[7];
            if c7.x < viewport.right() {
                let cell = RectF::new(c7.x, row_rect.y, c7.width, row_rect.height);
                let date_slice = compact_date_slice(&row.date_added);
                draw_list.draw_text(
                    cell.inset(8.0, 0.0),
                    date_slice,
                    text_regular,
                    ColorToken::TextSecondary,
                );
            }
        }

        draw_list.pop_clip();
    }

    pub fn uia_nodes(&self, rows: &[DownloadRowView], viewport: RectF) -> Vec<UiaNodeInfo> {
        let range = self.visible_range(rows.len(), viewport);
        let mut nodes = Vec::with_capacity(range.len() + 9);
        nodes.push(UiaNodeInfo {
            automation_id: "virtual_grid".to_string(),
            name: "Downloads Table".to_string(),
            control_type: UiaControlType::DataGrid,
            bounds: viewport,
            is_enabled: true,
            is_keyboard_focusable: true,
            has_keyboard_focus: self.focused_visual_row.is_some(),
            value: Some(format!("{} items", rows.len())),
            toggle_state: None,
            is_selected: None,
            children: Vec::new(),
        });

        for (i, col) in self.columns.iter().enumerate() {
            nodes.push(UiaNodeInfo {
                automation_id: format!("grid_col_{}", col.id as usize),
                name: col.title.to_string(),
                control_type: UiaControlType::HeaderItem,
                bounds: self.col_rects[i],
                is_enabled: true,
                is_keyboard_focusable: false,
                has_keyboard_focus: false,
                value: None,
                toggle_state: None,
                is_selected: None,
                children: Vec::new(),
            });
        }

        let sub_row_offset = -(self.scroll_offset_y - (range.start as f32) * self.row_height);
        for (slot_idx, visual_row) in range.enumerate() {
            let data_idx = self
                .sort_order
                .get(visual_row)
                .copied()
                .unwrap_or(visual_row);
            let Some(row) = rows.get(data_idx) else {
                continue;
            };
            let y = self.body_rect.y + (slot_idx as f32) * self.row_height + sub_row_offset;
            nodes.push(UiaNodeInfo {
                automation_id: format!("grid_row_{}", row.id),
                name: row.file_name.clone(),
                control_type: UiaControlType::DataItem,
                bounds: RectF::new(self.body_rect.x, y, self.body_rect.width, self.row_height),
                is_enabled: true,
                is_keyboard_focusable: true,
                has_keyboard_focus: self.focused_visual_row == Some(visual_row),
                value: Some(format!("{:.1}%", row.percent)),
                toggle_state: None,
                is_selected: Some(self.is_data_row_selected(data_idx)),
                children: Vec::new(),
            });
        }
        nodes
    }
}

#[inline]
fn resolve_status_badge(row: &DownloadRowView) -> (&'static str, ColorToken) {
    match row.status {
        DownloadStatus::Completed => ("Completed", ColorToken::AccentGreen),
        DownloadStatus::Downloading => ("Downloading", ColorToken::AccentCyan),
        DownloadStatus::Connecting => ("Connecting", ColorToken::AccentPrimary),
        DownloadStatus::Rebuilding => ("Muxing", ColorToken::AccentPrimary),
        DownloadStatus::Queued => ("Queued", ColorToken::AccentPrimary),
        DownloadStatus::Error => ("Error", ColorToken::AccentRed),
        DownloadStatus::Paused => ("Paused", ColorToken::AccentAmber),
        DownloadStatus::WaitingRefresh => ("Waiting", ColorToken::AccentAmber),
    }
}

#[inline]
fn compact_date_slice(raw: &str) -> &str {
    let trimmed = raw.trim();
    match trimmed.char_indices().nth(10) {
        Some((byte_idx, _)) => &trimmed[..byte_idx],
        None => trimmed,
    }
}

#[inline]
fn cmp_ascii_ci(a: &str, b: &str) -> Ordering {
    for (&ba, &bb) in a.as_bytes().iter().zip(b.as_bytes().iter()) {
        let ord = ba.to_ascii_lowercase().cmp(&bb.to_ascii_lowercase());
        if ord != Ordering::Equal {
            return ord;
        }
    }
    a.len().cmp(&b.len())
}

fn compare_rows(
    a: &DownloadRowView,
    b: &DownloadRowView,
    col: GridColumnId,
    ascending: bool,
    idx_a: usize,
    idx_b: usize,
) -> Ordering {
    let ord = match col {
        GridColumnId::FileName => cmp_ascii_ci(&a.file_name, &b.file_name),
        GridColumnId::Size => a.total_bytes.cmp(&b.total_bytes),
        GridColumnId::Status => a.status.code().cmp(&b.status.code()),
        GridColumnId::Progress => a.percent.total_cmp(&b.percent),
        GridColumnId::Speed => a.speed_bps.total_cmp(&b.speed_bps),
        GridColumnId::TimeLeft => a.eta_seconds.cmp(&b.eta_seconds),
        GridColumnId::QueueCategory => cmp_ascii_ci(&a.queue_name, &b.queue_name)
            .then_with(|| cmp_ascii_ci(&a.category_name, &b.category_name)),
        GridColumnId::Added => a.date_added.cmp(&b.date_added),
    };
    let oriented = if ascending { ord } else { ord.reverse() };
    oriented.then_with(|| idx_a.cmp(&idx_b))
}

struct FmtBytes(i64);
impl fmt::Display for FmtBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 < 0 {
            return f.write_str("Unknown");
        }
        if self.0 < 1024 {
            return write!(f, "{} B", self.0);
        }
        let kb = self.0 as f64 / 1024.0;
        if kb < 1024.0 {
            return write!(f, "{kb:.1} KB");
        }
        let mb = kb / 1024.0;
        if mb < 1024.0 {
            return write!(f, "{mb:.2} MB");
        }
        let gb = mb / 1024.0;
        write!(f, "{gb:.2} GB")
    }
}

struct FmtSpeed(f64, SpeedUnit);
impl fmt::Display for FmtSpeed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_formatted_speed(f, self.0, self.1);
        Ok(())
    }
}

struct FmtEta(i64, DownloadStatus);
impl fmt::Display for FmtEta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.1 == DownloadStatus::Completed || self.0 < 0 {
            return f.write_str("—");
        }
        if self.0 < 60 {
            return write!(f, "{} sec", self.0);
        }
        let min = self.0 / 60;
        let sec = self.0 % 60;
        if min < 60 {
            return write!(f, "{min} min {sec} sec");
        }
        let hr = min / 60;
        let rem_min = min % 60;
        write!(f, "{hr} hr {rem_min} min")
    }
}

// ============================================================================
// OLE Drag-and-Drop: `CF_HDROP` drag-out + `IDropTarget` drag-in validation
// ============================================================================

/// Validated target dropped onto [`VirtualGrid`] via OLE Drag-and-Drop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DroppedTarget {
    FilePath(PathBuf),
    Url(String),
}

/// Outcome of a Win32 OLE `DoDragDrop` operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragDropOutcome {
    Copied,
    Linked,
    Moved,
    Cancelled,
}

fn contains_forbidden_control_chars(raw: &str) -> bool {
    raw.chars()
        .any(|ch| ch == '\0' || (ch as u32) < 0x20 || (ch as u32) == 0x7F)
}

/// Validates and extracts safe download URLs (`http/https/ftp/ftps/magnet`) and safe local file
/// paths from raw dropped text (splitting lines and rejecting control chars / unsafe schemes).
pub fn extract_dropped_targets_from_text(raw: &str) -> Vec<DroppedTarget> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let candidate = line.trim().trim_matches('"');
        if candidate.is_empty() || contains_forbidden_control_chars(candidate) {
            continue;
        }
        if let Ok(parsed) = validate_external_uri(candidate, true) {
            if !parsed.scheme().eq_ignore_ascii_case("mailto") {
                out.push(DroppedTarget::Url(candidate.to_string()));
            }
            continue;
        }
        if !is_unc_or_device_path(candidate) && looks_like_local_file_path(candidate) {
            out.push(DroppedTarget::FilePath(PathBuf::from(candidate)));
        }
    }
    out
}

/// Validates dropped file paths (rejecting control characters and UNC/device paths).
pub fn extract_dropped_targets_from_paths(paths: &[String]) -> Vec<DroppedTarget> {
    let mut out = Vec::new();
    for raw in paths {
        let candidate = raw.trim().trim_matches('"');
        if candidate.is_empty()
            || contains_forbidden_control_chars(candidate)
            || is_unc_or_device_path(candidate)
        {
            continue;
        }
        out.push(DroppedTarget::FilePath(PathBuf::from(candidate)));
    }
    out
}

#[inline]
fn looks_like_local_file_path(candidate: &str) -> bool {
    let bytes = candidate.as_bytes();
    let has_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    has_drive || candidate.contains('\\') || candidate.contains('/')
}

/// Builds a Win32 `CF_HDROP` payload (`DROPFILES` header with `fWide = TRUE` + UTF-16 NUL-separated paths + double NUL).
pub fn build_cf_hdrop_payload(paths: &[&Path]) -> MhsResult<Vec<u8>> {
    if paths.is_empty() {
        return Err(MhsError::Internal(
            "CF_HDROP payload requires at least one file path".into(),
        ));
    }

    let hdr_size = std::mem::size_of::<DROPFILES>();
    let mut wide_units: Vec<u16> = Vec::new();
    for path in paths {
        let s = path
            .to_str()
            .ok_or_else(|| MhsError::PathUnsafe("non-UTF-8 path for CF_HDROP".into()))?
            .trim();
        if s.is_empty() || contains_forbidden_control_chars(s) || is_unc_or_device_path(s) {
            return Err(MhsError::PathUnsafe(format!(
                "unsafe path rejected for CF_HDROP drag-out: {s:?}"
            )));
        }
        wide_units.extend(s.encode_utf16());
        wide_units.push(0);
    }
    wide_units.push(0); // double-null terminator

    let dropfiles = DROPFILES {
        pFiles: hdr_size as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: false.into(),
        fWide: true.into(),
    };

    let mut out = Vec::with_capacity(hdr_size + wide_units.len() * 2);
    // SAFETY: `DROPFILES` is `#[repr(C)]` plain old data.
    let hdr_bytes =
        unsafe { std::slice::from_raw_parts((&raw const dropfiles).cast::<u8>(), hdr_size) };
    out.extend_from_slice(hdr_bytes);
    for unit in wide_units {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    Ok(out)
}

/// Parses a `CF_HDROP` byte buffer (both `fWide` UTF-16 and ANSI modes) into file path strings.
pub fn parse_cf_hdrop_bytes(bytes: &[u8]) -> MhsResult<Vec<String>> {
    let hdr_size = std::mem::size_of::<DROPFILES>();
    if bytes.len() < hdr_size {
        return Err(MhsError::Internal("truncated CF_HDROP header".into()));
    }
    // SAFETY: `bytes.len() >= size_of::<DROPFILES>()` verified above; unaligned read safe.
    let hdr = unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast::<DROPFILES>()) };
    let offset = hdr.pFiles as usize;
    if offset < hdr_size || offset > bytes.len() {
        return Err(MhsError::Internal("invalid CF_HDROP pFiles offset".into()));
    }
    let payload = &bytes[offset..];
    let mut paths = Vec::new();

    if hdr.fWide.as_bool() {
        let mut units = Vec::with_capacity(payload.len() / 2);
        let (chunks, _) = payload.as_chunks::<2>();
        for &chunk in chunks {
            units.push(u16::from_le_bytes(chunk));
        }
        let mut start = 0usize;
        for (i, &u) in units.iter().enumerate() {
            if u == 0 {
                if i == start {
                    break;
                }
                paths.push(String::from_utf16_lossy(&units[start..i]));
                start = i + 1;
            }
        }
    } else {
        let mut start = 0usize;
        for (i, &b) in payload.iter().enumerate() {
            if b == 0 {
                if i == start {
                    break;
                }
                paths.push(String::from_utf8_lossy(&payload[start..i]).into_owned());
                start = i + 1;
            }
        }
    }

    Ok(paths)
}

fn alloc_hglobal_bytes(bytes: &[u8]) -> MhsResult<HGLOBAL> {
    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len())
            .map_err(|e| MhsError::Internal(format!("GlobalAlloc failed: {e}")))?;
        let ptr = GlobalLock(hmem).cast::<u8>();
        if ptr.is_null() {
            let _ = windows::Win32::Foundation::GlobalFree(Some(hmem));
            return Err(MhsError::Internal("GlobalLock returned null".into()));
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let _ = GlobalUnlock(hmem);
        Ok(hmem)
    }
}

/// Extracts validated [`DroppedTarget`]s from a live Win32 `IDataObject` (`CF_HDROP` or `CF_UNICODETEXT`).
///
/// # Safety
/// `data_obj` must be a valid COM `IDataObject` pointer from the active OLE apartment.
pub unsafe fn extract_dropped_targets(data_obj: &IDataObject) -> MhsResult<Vec<DroppedTarget>> {
    // 1. Try CF_HDROP
    let hdrop_fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    if let Ok(mut medium) = unsafe { data_obj.GetData(&hdrop_fmt) } {
        let res = unsafe { extract_paths_from_stgmedium(&medium) };
        unsafe {
            ReleaseStgMedium(&mut medium);
        }
        if let Ok(paths) = res {
            return Ok(extract_dropped_targets_from_paths(&paths));
        }
    }

    // 2. Fallback to CF_UNICODETEXT
    let text_fmt = FORMATETC {
        cfFormat: CF_UNICODETEXT.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    if let Ok(mut medium) = unsafe { data_obj.GetData(&text_fmt) } {
        let res = unsafe { extract_unicode_text_from_stgmedium(&medium) };
        unsafe {
            ReleaseStgMedium(&mut medium);
        }
        if let Ok(raw) = res {
            return Ok(extract_dropped_targets_from_text(&raw));
        }
    }

    Ok(Vec::new())
}

unsafe fn extract_paths_from_stgmedium(medium: &STGMEDIUM) -> MhsResult<Vec<String>> {
    if medium.tymed != TYMED_HGLOBAL.0 as u32 {
        return Err(MhsError::Internal("STGMEDIUM is not TYMED_HGLOBAL".into()));
    }
    let hglobal = unsafe { medium.u.hGlobal };
    let size = unsafe { GlobalSize(hglobal) };
    let ptr = unsafe { GlobalLock(hglobal).cast::<u8>() };
    if ptr.is_null() {
        return Err(MhsError::Internal("GlobalLock failed on CF_HDROP".into()));
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, size) };
    let parsed = parse_cf_hdrop_bytes(slice);
    unsafe {
        let _ = GlobalUnlock(hglobal);
    }
    parsed
}

unsafe fn extract_unicode_text_from_stgmedium(medium: &STGMEDIUM) -> MhsResult<String> {
    if medium.tymed != TYMED_HGLOBAL.0 as u32 {
        return Err(MhsError::Internal("STGMEDIUM is not TYMED_HGLOBAL".into()));
    }
    let hglobal = unsafe { medium.u.hGlobal };
    let size = unsafe { GlobalSize(hglobal) };
    let ptr = unsafe { GlobalLock(hglobal).cast::<u16>() };
    if ptr.is_null() {
        return Err(MhsError::Internal(
            "GlobalLock failed on CF_UNICODETEXT".into(),
        ));
    }
    let units = unsafe { std::slice::from_raw_parts(ptr, size / 2) };
    let nul_pos = units.iter().position(|&c| c == 0).unwrap_or(units.len());
    let text = String::from_utf16_lossy(&units[..nul_pos]);
    unsafe {
        let _ = GlobalUnlock(hglobal);
    }
    Ok(text)
}

struct SingleFormatEnum {
    format: FORMATETC,
    yielded: std::sync::atomic::AtomicBool,
}

impl SingleComImpl<IEnumFORMATETC> for SingleFormatEnum {
    const VTABLE: &'static IEnumFORMATETC_Vtbl =
        &IEnumFORMATETC_Vtbl::new::<SingleComBox<IEnumFORMATETC, Self>, 0>();
}

impl IEnumFORMATETC_Impl for SingleComBox<IEnumFORMATETC, SingleFormatEnum> {
    fn Next(&self, celt: u32, rgelt: *mut FORMATETC, pceltfetched: *mut u32) -> HRESULT {
        if celt == 0 || rgelt.is_null() {
            return S_FALSE;
        }
        let already = self
            .inner
            .yielded
            .swap(true, std::sync::atomic::Ordering::AcqRel);
        if already {
            if !pceltfetched.is_null() {
                unsafe { *pceltfetched = 0 };
            }
            return S_FALSE;
        }
        unsafe {
            *rgelt = self.inner.format;
            if !pceltfetched.is_null() {
                *pceltfetched = 1;
            }
        }
        if celt == 1 { S_OK } else { S_FALSE }
    }

    fn Skip(&self, celt: u32) -> WinResult<()> {
        if celt > 0 {
            self.inner
                .yielded
                .store(true, std::sync::atomic::Ordering::Release);
        }
        Ok(())
    }

    fn Reset(&self) -> WinResult<()> {
        self.inner
            .yielded
            .store(false, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    fn Clone(&self) -> WinResult<IEnumFORMATETC> {
        let copy = SingleFormatEnum {
            format: self.inner.format,
            yielded: std::sync::atomic::AtomicBool::new(
                self.inner
                    .yielded
                    .load(std::sync::atomic::Ordering::Acquire),
            ),
        };
        Ok(into_com_interface(copy))
    }
}

struct HdropDataObject {
    payload: Vec<u8>,
}

impl HdropDataObject {
    fn expected_format() -> FORMATETC {
        FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        }
    }

    fn matches(fmt: *const FORMATETC) -> bool {
        if fmt.is_null() {
            return false;
        }
        let f = unsafe { &*fmt };
        f.cfFormat == CF_HDROP.0
            && (f.tymed & (TYMED_HGLOBAL.0 as u32)) != 0
            && f.dwAspect == DVASPECT_CONTENT.0
    }
}

impl SingleComImpl<IDataObject> for HdropDataObject {
    const VTABLE: &'static IDataObject_Vtbl =
        &IDataObject_Vtbl::new::<SingleComBox<IDataObject, Self>, 0>();
}

impl IDataObject_Impl for SingleComBox<IDataObject, HdropDataObject> {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> WinResult<STGMEDIUM> {
        if !HdropDataObject::matches(pformatetcin) {
            return Err(WinError::from(DV_E_FORMATETC));
        }
        let hglobal = alloc_hglobal_bytes(&self.inner.payload)
            .map_err(|_| WinError::from(windows::Win32::Foundation::E_OUTOFMEMORY))?;
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: hglobal },
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }

    fn GetDataHere(
        &self,
        _pformatetc: *const FORMATETC,
        _pmedium: *mut STGMEDIUM,
    ) -> WinResult<()> {
        Err(WinError::from(E_NOTIMPL))
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        if HdropDataObject::matches(pformatetc) {
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }

    fn GetCanonicalFormatEtc(
        &self,
        _pformatectin: *const FORMATETC,
        pformatetcout: *mut FORMATETC,
    ) -> HRESULT {
        if !pformatetcout.is_null() {
            unsafe { (*pformatetcout).ptd = std::ptr::null_mut() };
        }
        windows::Win32::Foundation::DATA_S_SAMEFORMATETC
    }

    fn SetData(
        &self,
        _pformatetc: *const FORMATETC,
        _pmedium: *const STGMEDIUM,
        _frelease: windows::core::BOOL,
    ) -> WinResult<()> {
        Err(WinError::from(E_NOTIMPL))
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> WinResult<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(WinError::from(E_NOTIMPL));
        }
        let enumerator = SingleFormatEnum {
            format: HdropDataObject::expected_format(),
            yielded: std::sync::atomic::AtomicBool::new(false),
        };
        Ok(into_com_interface(enumerator))
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: Ref<'_, IAdviseSink>,
    ) -> WinResult<u32> {
        Err(WinError::from(E_NOTIMPL))
    }

    fn DUnadvise(&self, _dwconnection: u32) -> WinResult<()> {
        Err(WinError::from(E_NOTIMPL))
    }

    fn EnumDAdvise(&self) -> WinResult<IEnumSTATDATA> {
        Err(WinError::from(E_NOTIMPL))
    }
}

struct GridDropSource;

impl SingleComImpl<IDropSource> for GridDropSource {
    const VTABLE: &'static IDropSource_Vtbl =
        &IDropSource_Vtbl::new::<SingleComBox<IDropSource, Self>, 0>();
}

impl IDropSource_Impl for SingleComBox<IDropSource, GridDropSource> {
    fn QueryContinueDrag(
        &self,
        fescapepressed: windows::core::BOOL,
        grfkeystate: MODIFIERKEYS_FLAGS,
    ) -> HRESULT {
        const MK_LBUTTON_FLAG: u32 = 0x0001;
        if fescapepressed.as_bool() {
            DRAGDROP_S_CANCEL
        } else if (grfkeystate.0 & MK_LBUTTON_FLAG) == 0 {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Starts a synchronous Win32 OLE `DoDragDrop` `CF_HDROP` drag-out session for completed local files.
pub fn start_file_drag_out(paths: &[&Path]) -> MhsResult<DragDropOutcome> {
    let payload = build_cf_hdrop_payload(paths)?;
    let data_obj: IDataObject = into_com_interface(HdropDataObject { payload });
    let drop_source: IDropSource = into_com_interface(GridDropSource);
    let mut out_effect = DROPEFFECT_NONE;

    let hr = unsafe {
        DoDragDrop(
            &data_obj,
            &drop_source,
            DROPEFFECT_COPY | DROPEFFECT_LINK,
            &mut out_effect,
        )
    };
    if hr == DRAGDROP_S_DROP {
        if (out_effect.0 & DROPEFFECT_MOVE.0) != 0 {
            Ok(DragDropOutcome::Moved)
        } else if (out_effect.0 & DROPEFFECT_LINK.0) != 0 {
            Ok(DragDropOutcome::Linked)
        } else if (out_effect.0 & DROPEFFECT_COPY.0) != 0 {
            Ok(DragDropOutcome::Copied)
        } else {
            Ok(DragDropOutcome::Cancelled)
        }
    } else if hr == DRAGDROP_S_CANCEL {
        Ok(DragDropOutcome::Cancelled)
    } else {
        Err(MhsError::Internal(format!(
            "DoDragDrop failed with HRESULT 0x{:08X}",
            hr.0 as u32
        )))
    }
}

/// Callback invoked when validated targets are dropped onto a registered `HWND`.
pub type DropCallback = Arc<dyn Fn(Vec<DroppedTarget>) + Send + Sync>;

/// COM `IDropTarget` implementation extracting and validating dropped files/URLs for [`VirtualGrid`].
pub struct GridDropTarget {
    on_drop: DropCallback,
}

impl GridDropTarget {
    pub fn new(on_drop: DropCallback) -> Self {
        Self { on_drop }
    }

    pub fn into_interface(self) -> IDropTarget {
        into_com_interface(self)
    }
}

impl From<GridDropTarget> for IDropTarget {
    fn from(target: GridDropTarget) -> Self {
        target.into_interface()
    }
}

impl SingleComImpl<IDropTarget> for GridDropTarget {
    const VTABLE: &'static IDropTarget_Vtbl =
        &IDropTarget_Vtbl::new::<SingleComBox<IDropTarget, Self>, 0>();
}

impl IDropTarget_Impl for SingleComBox<IDropTarget, GridDropTarget> {
    fn DragEnter(
        &self,
        pdataobj: Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let valid = pdataobj
            .as_ref()
            .and_then(|obj| unsafe { extract_dropped_targets(obj) }.ok())
            .is_some_and(|v| !v.is_empty());
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = if valid {
                    DROPEFFECT_COPY
                } else {
                    DROPEFFECT_NONE
                };
            }
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = DROPEFFECT_COPY;
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> WinResult<()> {
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Ref<'_, IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        let targets = pdataobj
            .as_ref()
            .and_then(|obj| unsafe { extract_dropped_targets(obj) }.ok())
            .unwrap_or_default();
        if !pdweffect.is_null() {
            unsafe {
                *pdweffect = if targets.is_empty() {
                    DROPEFFECT_NONE
                } else {
                    DROPEFFECT_COPY
                };
            }
        }
        if !targets.is_empty() {
            (self.inner.on_drop)(targets);
        }
        Ok(())
    }
}
