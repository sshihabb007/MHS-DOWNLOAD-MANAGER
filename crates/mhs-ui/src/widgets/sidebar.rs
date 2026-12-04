//! Left transfers sidebar (`TransfersSidebar`) with 11 filter pills & `LocalStorageCard`.

use mhs_app::{DownloadRowView, UiSnapshot};
use mhs_core::error::MhsResult;
use mhs_core::models::DownloadStatus;
use taffy::{Dimension, FlexDirection, LengthPercentage, NodeId, Style};

use super::layout::{Hitbox, TaffyLayoutEngine, hit_test};
use super::uia::{UiaControlType, UiaNodeInfo};
use super::{DrawList, PointF, RectF, TextDrawStyle, ThemeColor};
use crate::font_cache::TextAlignment;
use crate::theme_runtime::{ColorToken, ThemePaletteRuntime};

const PILL_HEIGHT: f32 = 30.0;
const PILL_GAP: f32 = 4.0;
const STORAGE_CARD_HEIGHT: f32 = 90.0;

/// All 11 filter/category pills in [`TransfersSidebar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum SidebarFilterId {
    AllDownloads = 0,
    Downloading = 1,
    Completed = 2,
    Paused = 3,
    Queued = 4,
    Errors = 5,
    Compressed = 6,
    Documents = 7,
    Music = 8,
    Video = 9,
    ProgramsTorrents = 10,
}

impl SidebarFilterId {
    pub const ALL: [Self; 11] = [
        Self::AllDownloads,
        Self::Downloading,
        Self::Completed,
        Self::Paused,
        Self::Queued,
        Self::Errors,
        Self::Compressed,
        Self::Documents,
        Self::Music,
        Self::Video,
        Self::ProgramsTorrents,
    ];

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::AllDownloads => "All Downloads",
            Self::Downloading => "Downloading",
            Self::Completed => "Completed",
            Self::Paused => "Paused",
            Self::Queued => "Queued",
            Self::Errors => "Errors",
            Self::Compressed => "Compressed",
            Self::Documents => "Documents",
            Self::Music => "Music",
            Self::Video => "Video",
            Self::ProgramsTorrents => "Programs / Torrents",
        }
    }

    #[inline]
    pub const fn automation_id(self) -> &'static str {
        match self {
            Self::AllDownloads => "sidebar_all_downloads",
            Self::Downloading => "sidebar_downloading",
            Self::Completed => "sidebar_completed",
            Self::Paused => "sidebar_paused",
            Self::Queued => "sidebar_queued",
            Self::Errors => "sidebar_errors",
            Self::Compressed => "sidebar_compressed",
            Self::Documents => "sidebar_documents",
            Self::Music => "sidebar_music",
            Self::Video => "sidebar_video",
            Self::ProgramsTorrents => "sidebar_programs_torrents",
        }
    }

    /// Returns `true` when `row` matches this sidebar filter pill.
    pub fn matches_row(self, row: &DownloadRowView) -> bool {
        match self {
            Self::AllDownloads => true,
            Self::Downloading => {
                row.is_active
                    || matches!(
                        row.status,
                        DownloadStatus::Downloading
                            | DownloadStatus::Connecting
                            | DownloadStatus::Rebuilding
                    )
            }
            Self::Completed => row.status == DownloadStatus::Completed,
            Self::Paused => {
                matches!(
                    row.status,
                    DownloadStatus::Paused | DownloadStatus::WaitingRefresh
                )
            }
            Self::Queued => row.status == DownloadStatus::Queued,
            Self::Errors => row.status == DownloadStatus::Error,
            Self::Compressed => {
                row.category_name.eq_ignore_ascii_case("Compressed")
                    || row.category_name.eq_ignore_ascii_case("Archive")
                    || row.category_name.eq_ignore_ascii_case("Archives")
            }
            Self::Documents => row.category_name.eq_ignore_ascii_case("Documents"),
            Self::Music => {
                row.category_name.eq_ignore_ascii_case("Music")
                    || row.category_name.eq_ignore_ascii_case("Audio")
            }
            Self::Video => row.category_name.eq_ignore_ascii_case("Video"),
            Self::ProgramsTorrents => {
                row.is_torrent
                    || row.category_name.eq_ignore_ascii_case("Programs")
                    || row.category_name.eq_ignore_ascii_case("Torrents")
                    || row
                        .category_name
                        .eq_ignore_ascii_case("Programs / Torrents")
            }
        }
    }
}

/// Interactive hit targets within [`TransfersSidebar`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SidebarHit {
    Filter(SidebarFilterId),
    StorageSpeedToggle,
}

/// Bottom-docked local disk usage & speed-limit quick-toggle card.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalStorageCard {
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub speed_label: String,
    pub card_rect: RectF,
    pub progress_rect: RectF,
    pub speed_toggle_rect: RectF,
}

impl Default for LocalStorageCard {
    fn default() -> Self {
        Self {
            used_bytes: 0,
            total_bytes: 0,
            free_bytes: 0,
            speed_label: "Speed: Unlimited".to_string(),
            card_rect: RectF::default(),
            progress_rect: RectF::default(),
            speed_toggle_rect: RectF::default(),
        }
    }
}

impl LocalStorageCard {
    #[inline]
    pub fn usage_ratio(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0) as f32
        }
    }
}

/// Left navigation sidebar laid out via `taffy` with 11 filter pills and [`LocalStorageCard`].
#[derive(Debug)]
pub struct TransfersSidebar {
    active_filter: SidebarFilterId,
    hovered: Option<SidebarHit>,
    counts: [usize; 11],
    storage: LocalStorageCard,
    engine: TaffyLayoutEngine,
    header_rect: RectF,
    pill_rects: Vec<(SidebarFilterId, RectF)>,
    hitboxes: Vec<Hitbox<SidebarHit>>,
    last_layout_key: Option<(RectF, u32)>,
}

impl Default for TransfersSidebar {
    fn default() -> Self {
        Self::new()
    }
}

impl TransfersSidebar {
    pub fn new() -> Self {
        Self {
            active_filter: SidebarFilterId::AllDownloads,
            hovered: None,
            counts: [0; 11],
            storage: LocalStorageCard::default(),
            engine: TaffyLayoutEngine::new(),
            header_rect: RectF::default(),
            pill_rects: Vec::with_capacity(11),
            hitboxes: Vec::with_capacity(12),
            last_layout_key: None,
        }
    }

    #[inline]
    pub fn active_filter(&self) -> SidebarFilterId {
        self.active_filter
    }

    #[inline]
    pub fn set_active_filter(&mut self, filter: SidebarFilterId) {
        self.active_filter = filter;
    }

    #[inline]
    pub fn set_hovered(&mut self, hit: Option<SidebarHit>) {
        self.hovered = hit;
    }

    #[inline]
    pub fn set_count(&mut self, filter: SidebarFilterId, count: usize) {
        self.counts[filter as usize] = count;
    }

    #[inline]
    pub fn count(&self, filter: SidebarFilterId) -> usize {
        self.counts[filter as usize]
    }

    pub fn update_counts_from_rows(&mut self, rows: &[DownloadRowView]) {
        let mut next = [0usize; 11];
        next[SidebarFilterId::AllDownloads as usize] = rows.len();
        for row in rows {
            for filter in SidebarFilterId::ALL.into_iter().skip(1) {
                if filter.matches_row(row) {
                    next[filter as usize] += 1;
                }
            }
        }
        self.counts = next;
    }

    pub fn update_from_snapshot(&mut self, snapshot: &UiSnapshot) {
        self.update_counts_from_rows(&snapshot.items);
        if snapshot.items.is_empty() && snapshot.total_count > 0 {
            self.counts[SidebarFilterId::AllDownloads as usize] = snapshot.total_count;
            self.counts[SidebarFilterId::Downloading as usize] = snapshot.active_count;
            self.counts[SidebarFilterId::Completed as usize] = snapshot.completed_count;
            self.counts[SidebarFilterId::Paused as usize] = snapshot.paused_count;
            self.counts[SidebarFilterId::Queued as usize] = snapshot.queued_count;
            self.counts[SidebarFilterId::Errors as usize] = snapshot.error_count;
        }
        if snapshot.free_disk_bytes >= 0 {
            self.storage.free_bytes = snapshot.free_disk_bytes as u64;
        }
        self.storage.speed_label = if snapshot.speed_limit_enabled && snapshot.speed_limit_kbps > 0
        {
            format!("Limit: {} KB/s", snapshot.speed_limit_kbps)
        } else {
            "Speed: Unlimited".to_string()
        };
    }

    pub fn set_storage_stats(
        &mut self,
        used_bytes: u64,
        total_bytes: u64,
        free_bytes: u64,
        speed_label: impl Into<String>,
    ) {
        self.storage.used_bytes = used_bytes;
        self.storage.total_bytes = total_bytes;
        self.storage.free_bytes = free_bytes;
        self.storage.speed_label = speed_label.into();
    }

    #[inline]
    pub fn storage_card(&self) -> &LocalStorageCard {
        &self.storage
    }

    #[inline]
    pub fn pill_rects(&self) -> &[(SidebarFilterId, RectF)] {
        &self.pill_rects
    }

    #[inline]
    pub fn hitboxes(&self) -> &[Hitbox<SidebarHit>] {
        &self.hitboxes
    }

    #[inline]
    pub fn hit_test(&self, x: f32, y: f32) -> Option<SidebarHit> {
        hit_test(&self.hitboxes, x, y)
    }

    pub fn layout(&mut self, bounds: RectF, scale: f32) -> MhsResult<()> {
        let scale_key = (scale * 1000.0).round() as u32;
        if self.last_layout_key == Some((bounds, scale_key)) && self.pill_rects.len() == 11 {
            return Ok(());
        }

        self.engine.clear();
        self.pill_rects.clear();
        self.hitboxes.clear();

        let header_node = self.engine.new_leaf(Style {
            size: taffy::Size {
                width: Dimension::Percent(1.0),
                height: Dimension::Length(28.0),
            },
            flex_shrink: 0.0,
            ..Default::default()
        })?;

        let mut pill_nodes: Vec<NodeId> = Vec::with_capacity(11);
        for _ in SidebarFilterId::ALL {
            pill_nodes.push(self.engine.new_leaf(Style {
                size: taffy::Size {
                    width: Dimension::Percent(1.0),
                    height: Dimension::Length(PILL_HEIGHT),
                },
                flex_shrink: 0.0,
                ..Default::default()
            })?);
        }

        let spacer_node = self.engine.new_leaf(Style {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            ..Default::default()
        })?;

        let card_node = self.engine.new_leaf(Style {
            size: taffy::Size {
                width: Dimension::Percent(1.0),
                height: Dimension::Length(STORAGE_CARD_HEIGHT),
            },
            flex_shrink: 0.0,
            ..Default::default()
        })?;

        let mut children = Vec::with_capacity(14);
        children.push(header_node);
        children.extend_from_slice(&pill_nodes);
        children.push(spacer_node);
        children.push(card_node);

        let root = self.engine.new_with_children(
            Style {
                flex_direction: FlexDirection::Column,
                gap: taffy::Size {
                    width: LengthPercentage::Length(0.0),
                    height: LengthPercentage::Length(PILL_GAP),
                },
                padding: taffy::Rect {
                    left: LengthPercentage::Length(10.0),
                    right: LengthPercentage::Length(11.0),
                    top: LengthPercentage::Length(8.0),
                    bottom: LengthPercentage::Length(10.0),
                },
                size: taffy::Size {
                    width: Dimension::Length(bounds.width),
                    height: Dimension::Length(bounds.height),
                },
                ..Default::default()
            },
            &children,
        )?;

        self.engine
            .compute_layout(root, bounds.width, bounds.height)?;
        self.header_rect = self
            .engine
            .node_rect_at(header_node, bounds.x, bounds.y, scale)?;

        for (idx, filter) in SidebarFilterId::ALL.into_iter().enumerate() {
            let rect = self
                .engine
                .node_rect_at(pill_nodes[idx], bounds.x, bounds.y, scale)?;
            self.pill_rects.push((filter, rect));
            self.hitboxes
                .push(Hitbox::new(rect, SidebarHit::Filter(filter)));
        }

        let card_rect = self
            .engine
            .node_rect_at(card_node, bounds.x, bounds.y, scale)?;
        self.storage.card_rect = card_rect;
        self.storage.progress_rect = RectF::new(
            card_rect.x + 10.0,
            card_rect.y + 36.0,
            (card_rect.width - 20.0).max(16.0),
            6.0,
        );
        let speed_w = (card_rect.width * 0.54)
            .max(76.0)
            .min((card_rect.width - 20.0).max(0.0));
        self.storage.speed_toggle_rect = RectF::new(
            (card_rect.right() - speed_w - 8.0).max(card_rect.x + 8.0),
            (card_rect.bottom() - 24.0).max(card_rect.y + 44.0),
            speed_w,
            18.0,
        );
        self.hitboxes.push(Hitbox::new(
            self.storage.speed_toggle_rect,
            SidebarHit::StorageSpeedToggle,
        ));

        self.last_layout_key = Some((bounds, scale_key));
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
            PointF::new(bounds.right() - 0.5, bounds.y),
            PointF::new(bounds.right() - 0.5, bounds.bottom()),
            1.0,
            ColorToken::Border,
        );

        draw_list.draw_text(
            RectF::new(
                self.header_rect.x + 6.0,
                self.header_rect.y,
                (self.header_rect.width - 8.0).max(16.0),
                self.header_rect.height,
            ),
            "TRANSFERS",
            TextDrawStyle::default()
                .with_size(10.5)
                .with_weight(700)
                .with_alignment(TextAlignment::Leading),
            ColorToken::TextSecondary,
        );

        for (filter, rect) in &self.pill_rects {
            if rect.bottom() > self.storage.card_rect.y - 2.0 {
                continue;
            }
            let active = *filter == self.active_filter;
            let hovered = self.hovered == Some(SidebarHit::Filter(*filter)) && !active;

            if active {
                draw_list.fill_rounded_rect(*rect, 7.0, ColorToken::AccentPrimary);
            } else if hovered {
                draw_list.fill_rounded_rect(*rect, 7.0, ColorToken::CaptionButtonHover);
            }

            let fg = if active {
                ColorToken::CloseTextHot
            } else if hovered {
                ColorToken::TextPrimary
            } else {
                ColorToken::TextSecondary
            };

            let badge_w = 40.0f32.min((rect.width * 0.35).max(20.0));
            let title_rect = RectF::from_ltrb(
                rect.x + 10.0,
                rect.y,
                (rect.right() - badge_w - 8.0).max(rect.x + 16.0),
                rect.bottom(),
            );
            let badge_rect = RectF::new(
                (rect.right() - badge_w - 6.0).max(title_rect.right() + 2.0),
                rect.y + 5.0,
                badge_w,
                (rect.height - 10.0).max(12.0),
            );

            draw_list.draw_text(
                title_rect,
                filter.label(),
                TextDrawStyle::default()
                    .with_size(12.0)
                    .with_weight(if active { 600 } else { 400 })
                    .with_alignment(TextAlignment::Leading),
                fg,
            );

            let badge_bg = if active {
                ThemeColor::with_alpha(ColorToken::CloseTextHot, 0.22)
            } else {
                ThemeColor::solid(ColorToken::BackgroundCard)
            };
            draw_list.fill_rounded_rect(badge_rect, 5.0, badge_bg);
            draw_list.draw_text_fmt(
                badge_rect,
                TextDrawStyle::default()
                    .with_size(10.5)
                    .with_weight(600)
                    .with_alignment(TextAlignment::Center),
                fg,
                format_args!("{}", self.count(*filter)),
            );
        }

        // LocalStorageCard
        let card = &self.storage;
        if card.card_rect.height >= 40.0 {
            draw_list.fill_rounded_rect(card.card_rect, 9.0, ColorToken::BackgroundCard);
            draw_list.stroke_rounded_rect(card.card_rect, 9.0, 1.0, ColorToken::Border);

            let cap_badge_rect = RectF::new(
                (card.card_rect.right() - 88.0).max(card.card_rect.x + 8.0),
                card.card_rect.y + 8.0,
                80.0_f32.min((card.card_rect.width - 16.0).max(0.0)),
                18.0,
            );
            let title_rect = RectF::from_ltrb(
                card.card_rect.x + 10.0,
                card.card_rect.y + 8.0,
                (cap_badge_rect.x - 6.0).max(card.card_rect.x + 20.0),
                card.card_rect.y + 26.0,
            );

            draw_list.draw_text(
                title_rect,
                "Local Storage",
                TextDrawStyle::default()
                    .with_size(11.5)
                    .with_weight(700)
                    .with_alignment(TextAlignment::Leading),
                ColorToken::TextPrimary,
            );
            draw_list.fill_rounded_rect(cap_badge_rect, 5.0, ColorToken::BackgroundMain);
            if card.total_bytes > 0 {
                let used_gb = card.used_bytes as f64 / 1_073_741_824.0;
                let total_gb = card.total_bytes as f64 / 1_073_741_824.0;
                draw_list.draw_text_fmt(
                    cap_badge_rect,
                    TextDrawStyle::default()
                        .with_size(10.0)
                        .with_weight(500)
                        .with_alignment(TextAlignment::Center),
                    ColorToken::TextSecondary,
                    format_args!("{used_gb:.1} / {total_gb:.0} GB"),
                );
            } else {
                draw_list.draw_text(
                    cap_badge_rect,
                    "-- / -- GB",
                    TextDrawStyle::default()
                        .with_size(10.0)
                        .with_weight(500)
                        .with_alignment(TextAlignment::Center),
                    ColorToken::TextSecondary,
                );
            }

            // Disk usage progress track + fill
            draw_list.fill_rounded_rect(
                card.progress_rect,
                3.0,
                ThemeColor::with_alpha(ColorToken::Border, 0.75),
            );
            let ratio = card.usage_ratio();
            if ratio > 0.005 {
                let fill_w = (card.progress_rect.width * ratio)
                    .max(4.0)
                    .min(card.progress_rect.width);
                let fill_color = if ratio > 0.92 {
                    ColorToken::AccentRed
                } else if ratio > 0.80 {
                    ColorToken::AccentAmber
                } else {
                    ColorToken::AccentPrimary
                };
                draw_list.fill_rounded_rect(
                    RectF::new(
                        card.progress_rect.x,
                        card.progress_rect.y,
                        fill_w,
                        card.progress_rect.height,
                    ),
                    3.0,
                    fill_color,
                );
            }

            let free_gb = card.free_bytes as f64 / 1_073_741_824.0;
            let free_rect = RectF::from_ltrb(
                card.card_rect.x + 10.0,
                card.speed_toggle_rect.y,
                (card.speed_toggle_rect.x - 4.0).max(card.card_rect.x + 18.0),
                card.speed_toggle_rect.bottom(),
            );
            draw_list.draw_text_fmt(
                free_rect,
                TextDrawStyle::default()
                    .with_size(10.0)
                    .with_weight(400)
                    .with_alignment(TextAlignment::Leading),
                ColorToken::TextSecondary,
                format_args!("Free: {free_gb:.1} GB"),
            );

            let speed_hovered = self.hovered == Some(SidebarHit::StorageSpeedToggle);
            if speed_hovered {
                draw_list.fill_rounded_rect(
                    card.speed_toggle_rect,
                    4.0,
                    ColorToken::CaptionButtonHover,
                );
            }
            draw_list.draw_text(
                card.speed_toggle_rect,
                &card.speed_label,
                TextDrawStyle::default()
                    .with_size(10.0)
                    .with_weight(600)
                    .with_alignment(TextAlignment::Trailing),
                ColorToken::AccentCyan,
            );
        }

        Ok(())
    }

    pub fn uia_nodes(&self) -> Vec<UiaNodeInfo> {
        let mut nodes = Vec::with_capacity(12);
        for (filter, rect) in &self.pill_rects {
            nodes.push(UiaNodeInfo {
                automation_id: filter.automation_id().to_string(),
                name: format!("{} ({})", filter.label(), self.count(*filter)),
                control_type: UiaControlType::ListItem,
                bounds: *rect,
                is_enabled: true,
                is_keyboard_focusable: true,
                has_keyboard_focus: *filter == self.active_filter,
                value: Some(self.count(*filter).to_string()),
                toggle_state: None,
                is_selected: Some(*filter == self.active_filter),
                children: Vec::new(),
            });
        }
        nodes.push(UiaNodeInfo {
            automation_id: "sidebar_speed_toggle".to_string(),
            name: self.storage.speed_label.clone(),
            control_type: UiaControlType::Button,
            bounds: self.storage.speed_toggle_rect,
            is_enabled: true,
            is_keyboard_focusable: true,
            has_keyboard_focus: false,
            value: Some(self.storage.speed_label.clone()),
            toggle_state: None,
            is_selected: None,
            children: Vec::new(),
        });
        nodes
    }
}
