//! Top vector toolbar (`RibbonBar`) with all 11 v1.2.4 action buttons + `Queues` split dropdown.

use mhs_app::QueueSummaryView;
use mhs_core::error::MhsResult;
use taffy::{AlignItems, Dimension, FlexDirection, LengthPercentage, NodeId, Style};

use super::layout::{Hitbox, TaffyLayoutEngine, hit_test};
use super::uia::{UiaControlType, UiaNodeInfo};
use super::{DrawList, PointF, RectF, TextDrawStyle, ThemeColor};
use crate::font_cache::TextAlignment;
use crate::theme_runtime::{ColorToken, ThemePaletteRuntime};

const SPLIT_CHEVRON_WIDTH: f32 = 16.0;
const RIBBON_GAP: f32 = 6.0;
const DROPDOWN_ROW_HEIGHT: f32 = 28.0;

/// All 11 primary toolbar actions in [`RibbonBar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum RibbonActionId {
    AddUrl = 0,
    Resume = 1,
    Pause = 2,
    StopAll = 3,
    Remove = 4,
    Queues = 5,
    Scheduler = 6,
    MediaYouTube = 7,
    Torrents = 8,
    Options = 9,
    RemoteLan = 10,
}

impl RibbonActionId {
    pub const ALL: [Self; 11] = [
        Self::AddUrl,
        Self::Resume,
        Self::Pause,
        Self::StopAll,
        Self::Remove,
        Self::Queues,
        Self::Scheduler,
        Self::MediaYouTube,
        Self::Torrents,
        Self::Options,
        Self::RemoteLan,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::AddUrl => "Add URL",
            Self::Resume => "Resume",
            Self::Pause => "Pause",
            Self::StopAll => "Stop All",
            Self::Remove => "Remove",
            Self::Queues => "Queues",
            Self::Scheduler => "Scheduler",
            Self::MediaYouTube => "Media / YouTube",
            Self::Torrents => "Torrents",
            Self::Options => "Options",
            Self::RemoteLan => "Remote / LAN",
        }
    }

    #[inline]
    pub const fn automation_id(self) -> &'static str {
        match self {
            Self::AddUrl => "ribbon_add_url",
            Self::Resume => "ribbon_resume",
            Self::Pause => "ribbon_pause",
            Self::StopAll => "ribbon_stop_all",
            Self::Remove => "ribbon_remove",
            Self::Queues => "ribbon_queues",
            Self::Scheduler => "ribbon_scheduler",
            Self::MediaYouTube => "ribbon_media_youtube",
            Self::Torrents => "ribbon_torrents",
            Self::Options => "ribbon_options",
            Self::RemoteLan => "ribbon_remote_lan",
        }
    }

    #[inline]
    pub const fn has_split_dropdown(self) -> bool {
        matches!(self, Self::Queues)
    }

    #[inline]
    const fn accent_token(self) -> ColorToken {
        match self {
            Self::AddUrl | Self::Resume => ColorToken::AccentGreen,
            Self::Pause | Self::StopAll => ColorToken::AccentAmber,
            Self::Remove => ColorToken::AccentRed,
            Self::Queues | Self::RemoteLan => ColorToken::AccentCyan,
            Self::Scheduler | Self::MediaYouTube | Self::Torrents | Self::Options => {
                ColorToken::AccentPrimary
            }
        }
    }
}

/// Model entry inside the `Queues` split dropdown menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueueDropdownItem {
    pub queue_name: String,
    pub is_running: bool,
    pub item_count: usize,
}

/// Interactive hit-test result within [`RibbonBar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RibbonHit {
    Primary(RibbonActionId),
    SplitDropdown(RibbonActionId),
    DropdownItem(usize),
}

/// `taffy`-laid-out vector ribbon bar containing all 11 toolbar buttons and the `Queues` dropdown.
#[derive(Debug)]
pub struct RibbonBar {
    enabled: [bool; 11],
    hovered: Option<RibbonHit>,
    pressed: Option<RibbonHit>,
    queues_dropdown_open: bool,
    queue_items: Vec<QueueDropdownItem>,
    engine: TaffyLayoutEngine,
    root_node: Option<NodeId>,
    button_nodes: Vec<NodeId>,
    button_rects: Vec<RectF>,
    hitboxes: Vec<Hitbox<RibbonHit>>,
    last_layout_key: Option<(RectF, u32, bool, usize)>,
}

impl Default for RibbonBar {
    fn default() -> Self {
        Self::new()
    }
}

impl RibbonBar {
    pub fn new() -> Self {
        Self {
            enabled: [true; 11],
            hovered: None,
            pressed: None,
            queues_dropdown_open: false,
            queue_items: Vec::new(),
            engine: TaffyLayoutEngine::new(),
            root_node: None,
            button_nodes: Vec::new(),
            button_rects: Vec::new(),
            hitboxes: Vec::new(),
            last_layout_key: None,
        }
    }

    #[inline]
    pub fn is_enabled(&self, action: RibbonActionId) -> bool {
        self.enabled[action as usize]
    }

    #[inline]
    pub fn set_enabled(&mut self, action: RibbonActionId, enabled: bool) {
        self.enabled[action as usize] = enabled;
    }

    #[inline]
    pub fn set_hovered(&mut self, hit: Option<RibbonHit>) {
        self.hovered = hit;
    }

    #[inline]
    pub fn set_pressed(&mut self, hit: Option<RibbonHit>) {
        self.pressed = hit;
    }

    #[inline]
    pub fn is_queues_dropdown_open(&self) -> bool {
        self.queues_dropdown_open
    }

    #[inline]
    pub fn toggle_queues_dropdown(&mut self) -> bool {
        self.queues_dropdown_open = !self.queues_dropdown_open;
        self.last_layout_key = None;
        self.queues_dropdown_open
    }

    pub fn close_dropdown(&mut self) {
        if self.queues_dropdown_open {
            self.queues_dropdown_open = false;
            self.last_layout_key = None;
        }
    }

    pub fn set_queues(&mut self, queues: &[QueueSummaryView]) {
        self.queue_items.clear();
        for q in queues {
            self.queue_items.push(QueueDropdownItem {
                queue_name: q.queue_name.clone(),
                is_running: q.is_running,
                item_count: q.total_items,
            });
        }
        self.last_layout_key = None;
    }

    #[inline]
    pub fn queue_items(&self) -> &[QueueDropdownItem] {
        &self.queue_items
    }

    #[inline]
    pub fn hitboxes(&self) -> &[Hitbox<RibbonHit>] {
        &self.hitboxes
    }

    #[inline]
    pub fn hit_test(&self, x: f32, y: f32) -> Option<RibbonHit> {
        hit_test(&self.hitboxes, x, y)
    }

    pub fn layout(&mut self, bounds: RectF, scale: f32) -> MhsResult<()> {
        let scale_key = (scale * 1000.0).round() as u32;
        let key = (
            bounds,
            scale_key,
            self.queues_dropdown_open,
            self.queue_items.len(),
        );
        if self.last_layout_key == Some(key) && self.button_rects.len() == 11 {
            return Ok(());
        }

        self.engine.clear();
        self.button_nodes.clear();
        self.button_rects.clear();
        self.hitboxes.clear();

        let btn_h = (bounds.height - 12.0).max(32.0);
        for action in RibbonActionId::ALL {
            let label_w = (action.label().chars().count() as f32 * 6.8 + 20.0).max(66.0);
            let extra = if action.has_split_dropdown() {
                SPLIT_CHEVRON_WIDTH
            } else {
                0.0
            };
            let node = self.engine.new_leaf(Style {
                size: taffy::Size {
                    width: Dimension::Length(label_w + extra),
                    height: Dimension::Length(btn_h),
                },
                flex_shrink: 1.0,
                ..Default::default()
            })?;
            self.button_nodes.push(node);
        }

        let root = self.engine.new_with_children(
            Style {
                flex_direction: FlexDirection::Row,
                align_items: Some(AlignItems::Center),
                gap: taffy::Size {
                    width: LengthPercentage::Length(RIBBON_GAP),
                    height: LengthPercentage::Length(0.0),
                },
                padding: taffy::Rect {
                    left: LengthPercentage::Length(10.0),
                    right: LengthPercentage::Length(10.0),
                    top: LengthPercentage::Length(6.0),
                    bottom: LengthPercentage::Length(6.0),
                },
                size: taffy::Size {
                    width: Dimension::Length(bounds.width),
                    height: Dimension::Length(bounds.height),
                },
                ..Default::default()
            },
            &self.button_nodes,
        )?;
        self.root_node = Some(root);
        self.engine
            .compute_layout(root, bounds.width, bounds.height)?;
        self.engine
            .collect_child_rects(root, bounds.x, bounds.y, scale, &mut self.button_rects)?;

        for (idx, action) in RibbonActionId::ALL.into_iter().enumerate() {
            let rect = self.button_rects[idx];
            if action.has_split_dropdown() && rect.width > SPLIT_CHEVRON_WIDTH + 8.0 {
                let split_x = rect.right() - SPLIT_CHEVRON_WIDTH;
                let primary_rect = RectF::from_ltrb(rect.x, rect.y, split_x, rect.bottom());
                let split_rect = RectF::from_ltrb(split_x, rect.y, rect.right(), rect.bottom());
                self.hitboxes
                    .push(Hitbox::new(primary_rect, RibbonHit::Primary(action)));
                self.hitboxes
                    .push(Hitbox::new(split_rect, RibbonHit::SplitDropdown(action)));
            } else {
                self.hitboxes
                    .push(Hitbox::new(rect, RibbonHit::Primary(action)));
            }
        }

        if self.queues_dropdown_open && !self.queue_items.is_empty() {
            let anchor = self.button_rects[RibbonActionId::Queues as usize];
            let menu_w = 220.0f32;
            let base_y = anchor.bottom() + 2.0;
            for idx in 0..self.queue_items.len() {
                let item_rect = RectF::new(
                    anchor.x,
                    base_y + (idx as f32) * DROPDOWN_ROW_HEIGHT,
                    menu_w,
                    DROPDOWN_ROW_HEIGHT,
                );
                self.hitboxes
                    .push(Hitbox::new(item_rect, RibbonHit::DropdownItem(idx)));
            }
        }

        self.last_layout_key = Some(key);
        Ok(())
    }

    pub fn build_draw_list(
        &mut self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        self.layout(bounds, palette.scale_factor())?;

        draw_list.fill_rect(bounds, ColorToken::BackgroundSidebar);
        draw_list.draw_line(
            PointF::new(bounds.x, bounds.bottom() - 0.5),
            PointF::new(bounds.right(), bounds.bottom() - 0.5),
            1.0,
            ColorToken::Border,
        );

        for (idx, action) in RibbonActionId::ALL.into_iter().enumerate() {
            let rect = self.button_rects[idx];
            if rect.width < 12.0 || rect.height < 12.0 {
                continue;
            }
            let enabled = self.is_enabled(action);
            let is_primary_hot = self.hovered == Some(RibbonHit::Primary(action));
            let is_split_hot = self.hovered == Some(RibbonHit::SplitDropdown(action));
            let is_pressed = self.pressed == Some(RibbonHit::Primary(action))
                || self.pressed == Some(RibbonHit::SplitDropdown(action));

            let bg_token = if is_pressed && enabled {
                ColorToken::CaptionButtonPressed
            } else if (is_primary_hot || is_split_hot) && enabled {
                ColorToken::CaptionButtonHover
            } else {
                ColorToken::BackgroundCard
            };
            draw_list.fill_rounded_rect(rect, 6.0, bg_token);
            draw_list.stroke_rounded_rect(rect, 6.0, 1.0, ColorToken::Border);

            let main_w = if action.has_split_dropdown() && rect.width > SPLIT_CHEVRON_WIDTH + 8.0 {
                rect.width - SPLIT_CHEVRON_WIDTH
            } else {
                rect.width
            };

            let icon_size = 20.0f32.min(rect.height * 0.45);
            let icon_rect = RectF::new(
                rect.x + (main_w - icon_size) * 0.5,
                rect.y + 6.0,
                icon_size,
                icon_size,
            );
            let icon_color = if enabled {
                ThemeColor::solid(action.accent_token())
            } else {
                ThemeColor::with_alpha(ColorToken::TextSecondary, 0.45)
            };
            emit_vector_ribbon_icon(draw_list, icon_rect, action, icon_color);

            let label_rect = RectF::new(
                rect.x + 3.0,
                icon_rect.bottom() + 2.0,
                (main_w - 6.0).max(8.0),
                (rect.bottom() - icon_rect.bottom() - 4.0).max(12.0),
            );
            let text_col = if enabled {
                ColorToken::TextPrimary
            } else {
                ColorToken::CaptionMutedText
            };
            draw_list.draw_text(
                label_rect,
                action.label(),
                TextDrawStyle::default()
                    .with_size(10.5)
                    .with_weight(500)
                    .with_alignment(TextAlignment::Center),
                text_col,
            );

            if action.has_split_dropdown() && rect.width > SPLIT_CHEVRON_WIDTH + 8.0 {
                let split_x = rect.right() - SPLIT_CHEVRON_WIDTH;
                draw_list.draw_line(
                    PointF::new(split_x, rect.y + 6.0),
                    PointF::new(split_x, rect.bottom() - 6.0),
                    1.0,
                    ColorToken::Border,
                );
                let cx = split_x + SPLIT_CHEVRON_WIDTH * 0.5;
                let cy = rect.y + rect.height * 0.5;
                let chev = [
                    PointF::new(cx - 3.5, cy - 1.5),
                    PointF::new(cx, cy + 2.0),
                    PointF::new(cx + 3.5, cy - 1.5),
                ];
                draw_list.draw_polyline(&chev, 1.5, text_col);
            }
        }

        if self.queues_dropdown_open && !self.queue_items.is_empty() {
            let anchor = self.button_rects[RibbonActionId::Queues as usize];
            let menu_rect = RectF::new(
                anchor.x,
                anchor.bottom() + 2.0,
                220.0,
                (self.queue_items.len() as f32) * DROPDOWN_ROW_HEIGHT + 4.0,
            );
            draw_list.fill_rounded_rect(menu_rect, 6.0, ColorToken::BackgroundCard);
            draw_list.stroke_rounded_rect(menu_rect, 6.0, 1.0, ColorToken::Border);
            for (idx, q) in self.queue_items.iter().enumerate() {
                let row_rect = RectF::new(
                    menu_rect.x + 2.0,
                    menu_rect.y + 2.0 + (idx as f32) * DROPDOWN_ROW_HEIGHT,
                    menu_rect.width - 4.0,
                    DROPDOWN_ROW_HEIGHT,
                );
                if self.hovered == Some(RibbonHit::DropdownItem(idx)) {
                    draw_list.fill_rounded_rect(row_rect, 4.0, ColorToken::CaptionButtonHover);
                }
                let status_dot = if q.is_running {
                    ColorToken::AccentGreen
                } else {
                    ColorToken::TextSecondary
                };
                draw_list.fill_rounded_rect(
                    RectF::new(row_rect.x + 8.0, row_rect.y + 10.0, 8.0, 8.0),
                    4.0,
                    status_dot,
                );
                draw_list.draw_text_fmt(
                    RectF::from_ltrb(
                        row_rect.x + 22.0,
                        row_rect.y,
                        row_rect.right() - 6.0,
                        row_rect.bottom(),
                    ),
                    TextDrawStyle::default()
                        .with_size(11.5)
                        .with_weight(500)
                        .with_alignment(TextAlignment::Leading),
                    ColorToken::TextPrimary,
                    format_args!("{} ({})", q.queue_name, q.item_count),
                );
            }
        }

        Ok(())
    }

    pub fn uia_nodes(&self) -> Vec<UiaNodeInfo> {
        RibbonActionId::ALL
            .into_iter()
            .enumerate()
            .map(|(idx, action)| UiaNodeInfo {
                automation_id: action.automation_id().to_string(),
                name: action.label().to_string(),
                control_type: UiaControlType::Button,
                bounds: self.button_rects.get(idx).copied().unwrap_or_default(),
                is_enabled: self.is_enabled(action),
                is_keyboard_focusable: true,
                has_keyboard_focus: false,
                value: None,
                toggle_state: None,
                is_selected: None,
                children: Vec::new(),
            })
            .collect()
    }
}

fn emit_vector_ribbon_icon(
    draw_list: &mut DrawList,
    rect: RectF,
    action: RibbonActionId,
    color: ThemeColor,
) {
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + rect.height * 0.5;
    let r = (rect.width.min(rect.height) * 0.36).max(3.0);
    match action {
        RibbonActionId::AddUrl => {
            draw_list.draw_line(PointF::new(cx - r, cy), PointF::new(cx + r, cy), 2.0, color);
            draw_list.draw_line(PointF::new(cx, cy - r), PointF::new(cx, cy + r), 2.0, color);
        }
        RibbonActionId::Resume => {
            let tri = [
                PointF::new(cx - r * 0.55, cy - r * 0.8),
                PointF::new(cx + r * 0.85, cy),
                PointF::new(cx - r * 0.55, cy + r * 0.8),
            ];
            draw_list.fill_polygon(&tri, color);
        }
        RibbonActionId::Pause => {
            let bar_w = (r * 0.45).max(2.0);
            draw_list.fill_rect(
                RectF::new(cx - r * 0.75, cy - r * 0.8, bar_w, r * 1.6),
                color,
            );
            draw_list.fill_rect(
                RectF::new(cx + r * 0.3, cy - r * 0.8, bar_w, r * 1.6),
                color,
            );
        }
        RibbonActionId::StopAll => {
            draw_list.stroke_rounded_rect(rect.inset(2.0, 2.0), 3.0, 1.8, color);
            draw_list.fill_rect(
                RectF::new(cx - r * 0.45, cy - r * 0.45, r * 0.9, r * 0.9),
                color,
            );
        }
        RibbonActionId::Remove => {
            draw_list.draw_line(
                PointF::new(cx - r, cy - r),
                PointF::new(cx + r, cy + r),
                2.0,
                color,
            );
            draw_list.draw_line(
                PointF::new(cx + r, cy - r),
                PointF::new(cx - r, cy + r),
                2.0,
                color,
            );
        }
        RibbonActionId::Queues => {
            for offset in [-r * 0.65, 0.0, r * 0.65] {
                draw_list.draw_line(
                    PointF::new(cx - r, cy + offset),
                    PointF::new(cx + r, cy + offset),
                    1.8,
                    color,
                );
            }
        }
        RibbonActionId::Scheduler => {
            draw_list.stroke_rounded_rect(rect.inset(2.0, 2.0), r, 1.6, color);
            let hands = [
                PointF::new(cx, cy - r * 0.55),
                PointF::new(cx, cy),
                PointF::new(cx + r * 0.5, cy + r * 0.2),
            ];
            draw_list.draw_polyline(&hands, 1.6, color);
        }
        RibbonActionId::MediaYouTube => {
            draw_list.stroke_rounded_rect(rect.inset(1.0, 3.0), 3.0, 1.6, color);
            let tri = [
                PointF::new(cx - r * 0.35, cy - r * 0.5),
                PointF::new(cx + r * 0.55, cy),
                PointF::new(cx - r * 0.35, cy + r * 0.5),
            ];
            draw_list.fill_polygon(&tri, color);
        }
        RibbonActionId::Torrents => {
            draw_list.draw_line(
                PointF::new(cx, cy - r),
                PointF::new(cx, cy + r * 0.7),
                1.8,
                color,
            );
            let arrow = [
                PointF::new(cx - r * 0.65, cy + r * 0.15),
                PointF::new(cx, cy + r * 0.8),
                PointF::new(cx + r * 0.65, cy + r * 0.15),
            ];
            draw_list.draw_polyline(&arrow, 1.8, color);
        }
        RibbonActionId::Options => {
            draw_list.stroke_rounded_rect(rect.inset(2.5, 2.5), r, 1.8, color);
            draw_list.fill_rounded_rect(RectF::new(cx - 2.5, cy - 2.5, 5.0, 5.0), 2.5, color);
        }
        RibbonActionId::RemoteLan => {
            let wave1 = [
                PointF::new(cx - r * 0.8, cy - r * 0.1),
                PointF::new(cx, cy - r * 0.8),
                PointF::new(cx + r * 0.8, cy - r * 0.1),
            ];
            draw_list.draw_polyline(&wave1, 1.6, color);
            draw_list.fill_rounded_rect(RectF::new(cx - 2.5, cy + r * 0.35, 5.0, 5.0), 2.5, color);
        }
    }
}
