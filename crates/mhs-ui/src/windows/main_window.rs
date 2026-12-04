use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use mhs_app::{DownloadRowView, EngineCommand, UiSnapshot};
use mhs_core::error::MhsResult;
use mhs_core::format::format_speed;
use mhs_core::models::{AppConfig, DownloadStatus};
use mhs_core::ssrf::validate_external_uri;
use taffy::{Dimension, FlexDirection, NodeId, Style};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::Ole::{IDropTarget, RegisterDragDrop, RevokeDragDrop};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey,
};
use windows::Win32::UI::WindowsAndMessaging::{
    KillTimer, PostMessageW, PostQuitMessage, SW_RESTORE, SetForegroundWindow, SetTimer,
    ShowWindow, WM_CHAR, WM_CLIPBOARDUPDATE, WM_CLOSE, WM_CONTEXTMENU, WM_HOTKEY, WM_KEYDOWN,
    WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_SIZE,
    WM_TIMER,
};

use super::drop_target::{DropTargetState, FloatingDropTarget};
use super::properties_about::CompletionPopupDialog;
use super::tray::{TrayIconController, TrayIconState, TrayMenuCommand};
use super::{DialogId, UiRouter, WM_APP_SNAPSHOT, WM_APP_TRAY, format_bytes_compact};
use crate::chrome_window::{
    ChromeAction, ChromeWindow, ChromeWindowConfig, DEFAULT_CAPTION_HEIGHT_DIP, RectPx,
};
use crate::d2d_device::{
    BrushCache, D2dDeviceManager, DEFAULT_DPI, HwndRenderTarget, sanitize_dpi,
};
use crate::font_cache::{FontCache, TextAlignment};
use crate::theme_runtime::{ColorToken, ThemePaletteRuntime};
use crate::widgets::{
    Button, ButtonVariant, ClipboardBackend, DrawList, DroppedTarget, GridDropTarget,
    GridHitTarget, GridKeyModifiers, GridNavKey, PointF, RectF, RibbonActionId, RibbonBar,
    RibbonHit, SidebarHit, SpeedUnit, TaffyLayoutEngine, TextDrawStyle, TextInput, TextInputKey,
    ThemeColor, TransfersSidebar, VirtualGrid, Win32Clipboard, render_draw_list,
};

pub const COMPLETION_COALESCE_WINDOW: Duration = Duration::from_millis(600);
const REPAINT_TIMER_ID: usize = 1;
const REPAINT_INTERVAL_MS: u32 = 16;
const COMPLETION_COALESCE_TIMER_ID: usize = 2;
const GLOBAL_HOTKEY_ID: i32 = 0x5310;

/// Directive returned by [`MainWindowController`] indicating whether the 60 Hz active repaint timer
/// must start, stop immediately (zero idle wakeups), or stay unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepaintTimerDirective {
    Start60Hz,
    Stop,
    Unchanged,
}

/// Coalesces back-to-back file completions inside a 600 ms quiet window into one summary popup.
#[derive(Debug, Clone, Default)]
pub struct CompletionCoalescer {
    pending_files: Vec<DownloadRowView>,
    last_completed_at: Option<Instant>,
}

impl CompletionCoalescer {
    pub fn push(&mut self, row: DownloadRowView, now: Instant) {
        if !self
            .pending_files
            .iter()
            .any(|existing| existing.id == row.id)
        {
            self.pending_files.push(row);
        }
        self.last_completed_at = Some(now);
    }

    pub fn has_pending(&self) -> bool {
        !self.pending_files.is_empty() && self.last_completed_at.is_some()
    }

    pub fn poll_ready(&mut self, cfg: &AppConfig, now: Instant) -> Option<CompletionPopupDialog> {
        let last = self.last_completed_at?;
        if self.pending_files.is_empty() {
            self.last_completed_at = None;
            return None;
        }
        if now.saturating_duration_since(last) < COMPLETION_COALESCE_WINDOW {
            return None;
        }
        self.last_completed_at = None;
        let files = std::mem::take(&mut self.pending_files);
        if !cfg.show_download_complete_dialog || is_completion_popup_snoozed(cfg) {
            return None;
        }
        Some(CompletionPopupDialog::new(files, cfg))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MainWindowToolbarHit {
    SpeedUnitToggle,
    BatchBtn,
    GrabberBtn,
    DiagnosticsBtn,
}

#[derive(Debug, Clone, Copy, Default)]
struct MainLayoutRects {
    ribbon: RectF,
    toolbar: RectF,
    search_box: RectF,
    unit_btn: RectF,
    batch_btn: RectF,
    grabber_btn: RectF,
    diag_btn: RectF,
    sidebar: RectF,
    grid: RectF,
    status: RectF,
}

/// Pure testable state controller for the main desktop window (layout, filtering, zero-idle-timer policy,
/// 600 ms completion popup coalescing, tray/drop-target sync, clipboard capture, and dialog routing).
#[derive(Debug)]
pub struct MainWindowController {
    pub ribbon: RibbonBar,
    pub sidebar: TransfersSidebar,
    pub grid: VirtualGrid,
    pub router: UiRouter,
    pub search_input: TextInput,
    pub tray_state: TrayIconState,
    pub drop_target_state: DropTargetState,
    pub visible: bool,
    pub minimized: bool,
    pub active_count: usize,
    pub repaint_timer_running: bool,
    pub speed_unit: SpeedUnit,
    pub global_speed_bps: f64,
    pub active_socket_count: usize,
    pub free_disk_bytes: i64,
    pub update_available: bool,
    pub latest_version: Option<String>,
    pub total_count: usize,
    pub filtered_rows: Vec<DownloadRowView>,
    pub last_clipboard_text: String,
    pub status_message: String,
    pub completion_coalescer: CompletionCoalescer,
    pub pending_commands: Vec<EngineCommand>,
    downloads_root: PathBuf,
    layout_engine: TaffyLayoutEngine,
    layout_nodes: Option<MainLayoutNodes>,
    last_layout_bounds: Option<(RectF, u32)>,
    rects: MainLayoutRects,
    hovered_toolbar: Option<MainWindowToolbarHit>,
}

#[derive(Debug, Clone, Copy)]
struct MainLayoutNodes {
    root: NodeId,
    ribbon: NodeId,
    toolbar: NodeId,
    sidebar: NodeId,
    grid: NodeId,
    status: NodeId,
}

impl MainWindowController {
    pub fn new(cfg: &AppConfig) -> Self {
        let speed_unit = parse_speed_unit(&cfg.default_speed_unit);
        let mut grid = VirtualGrid::new();
        grid.set_speed_unit(speed_unit);
        let search_input = TextInput::new("main_search").with_placeholder("Filter downloads...");
        let downloads_root = default_downloads_root(cfg);
        let mut drop_target_state = DropTargetState::new(
            cfg.drop_target_x,
            cfg.drop_target_y,
            RectPx::new(0, 0, 1920, 1040),
        );
        drop_target_state.visible = cfg.show_floating_drop_target;

        Self {
            ribbon: RibbonBar::new(),
            sidebar: TransfersSidebar::new(),
            grid,
            router: UiRouter::new(),
            search_input,
            tray_state: TrayIconState::new(true),
            drop_target_state,
            visible: true,
            minimized: false,
            active_count: 0,
            repaint_timer_running: false,
            speed_unit,
            global_speed_bps: 0.0,
            active_socket_count: 0,
            free_disk_bytes: -1,
            update_available: false,
            latest_version: None,
            total_count: 0,
            filtered_rows: Vec::new(),
            last_clipboard_text: String::new(),
            status_message: "Ready".to_string(),
            completion_coalescer: CompletionCoalescer::default(),
            pending_commands: Vec::new(),
            downloads_root,
            layout_engine: TaffyLayoutEngine::with_capacity(16),
            layout_nodes: None,
            last_layout_bounds: None,
            rects: MainLayoutRects::default(),
            hovered_toolbar: None,
        }
    }

    pub fn set_downloads_root(&mut self, root: PathBuf) {
        self.downloads_root = root;
    }

    #[inline]
    pub const fn should_run_repaint_timer(&self) -> bool {
        self.repaint_timer_running
    }

    fn update_timer_state(&mut self) -> RepaintTimerDirective {
        let should_run = self.visible && !self.minimized && self.active_count > 0;
        if should_run == self.repaint_timer_running {
            RepaintTimerDirective::Unchanged
        } else {
            self.repaint_timer_running = should_run;
            if should_run {
                RepaintTimerDirective::Start60Hz
            } else {
                RepaintTimerDirective::Stop
            }
        }
    }

    pub fn set_window_visibility(
        &mut self,
        visible: bool,
        minimized: bool,
    ) -> RepaintTimerDirective {
        self.visible = visible;
        self.minimized = minimized;
        self.tray_state.main_window_visible = visible && !minimized;
        self.update_timer_state()
    }

    pub fn sync_from_snapshot(
        &mut self,
        snapshot: &UiSnapshot,
        cfg: &AppConfig,
    ) -> RepaintTimerDirective {
        self.active_count = snapshot.active_count;
        self.global_speed_bps = snapshot.global_speed_bps;
        self.active_socket_count = snapshot.active_socket_count;
        self.free_disk_bytes = snapshot.free_disk_bytes;
        self.update_available = snapshot.update_status.update_available;
        self.latest_version = snapshot.update_status.latest_version.clone();
        self.total_count = snapshot.total_count;

        self.ribbon.set_queues(&snapshot.queues);
        self.sidebar.update_from_snapshot(snapshot);
        self.rebuild_filtered_rows(&snapshot.items);

        self.ribbon
            .set_enabled(RibbonActionId::Pause, snapshot.active_count > 0);
        self.ribbon
            .set_enabled(RibbonActionId::StopAll, snapshot.active_count > 0);
        self.ribbon
            .set_enabled(RibbonActionId::Resume, snapshot.total_count > 0);
        self.ribbon
            .set_enabled(RibbonActionId::Remove, !self.filtered_rows.is_empty());

        self.tray_state
            .update_from_snapshot(snapshot, self.speed_unit);
        self.drop_target_state
            .update_from_snapshot(snapshot, self.speed_unit);
        self.router.sync_from_snapshot(snapshot, cfg);

        self.update_timer_state()
    }

    fn rebuild_filtered_rows(&mut self, all_items: &[DownloadRowView]) {
        let active_filter = self.sidebar.active_filter();
        let needle = self.search_input.text().trim().to_ascii_lowercase();
        self.filtered_rows.clear();
        for row in all_items {
            if !active_filter.matches_row(row) {
                continue;
            }
            if !needle.is_empty()
                && !row.file_name.to_ascii_lowercase().contains(&needle)
                && !row.url.to_ascii_lowercase().contains(&needle)
                && !row.category_name.to_ascii_lowercase().contains(&needle)
                && !row.queue_name.to_ascii_lowercase().contains(&needle)
            {
                continue;
            }
            self.filtered_rows.push(row.clone());
        }
        self.grid.sync_rows(&self.filtered_rows);
    }

    pub fn on_download_completed(&mut self, row: DownloadRowView, _cfg: &AppConfig, now: Instant) {
        self.completion_coalescer.push(row, now);
    }

    pub fn poll_completion_coalesce(
        &mut self,
        cfg: &AppConfig,
        now: Instant,
    ) -> Option<CompletionPopupDialog> {
        let popup = self.completion_coalescer.poll_ready(cfg, now)?;
        if !self.router.is_open() {
            self.router.open_completion_popup(popup.clone());
        }
        Some(popup)
    }

    pub fn selected_rows(&self) -> Vec<DownloadRowView> {
        self.grid
            .selected_data_indices()
            .into_iter()
            .filter_map(|idx| self.filtered_rows.get(idx).cloned())
            .collect()
    }

    pub fn primary_selected_row(&self) -> Option<&DownloadRowView> {
        self.grid
            .selected_data_indices()
            .into_iter()
            .next()
            .and_then(|idx| self.filtered_rows.get(idx))
    }

    pub fn toggle_speed_unit(&mut self) -> SpeedUnit {
        self.speed_unit = self.speed_unit.toggled();
        self.grid.set_speed_unit(self.speed_unit);
        self.speed_unit
    }

    pub fn handle_clipboard_text(&mut self, raw: &str, cfg: &AppConfig) -> bool {
        if !cfg.monitor_clipboard {
            return false;
        }
        let candidate = raw.trim();
        if candidate.is_empty()
            || candidate == self.last_clipboard_text
            || candidate.len() > 4096
            || candidate.contains('\n')
        {
            return false;
        }
        self.last_clipboard_text = candidate.to_string();

        let Ok(parsed) = validate_external_uri(candidate, false) else {
            return false;
        };
        let scheme = parsed.scheme();
        if !matches!(scheme, "http" | "https" | "ftp" | "ftps") {
            return false;
        }
        if let Some(host) = parsed.host_str()
            && (host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1")
            && parsed.port() == Some(cfg.local_bridge_port as u16)
        {
            return false;
        }

        if !clipboard_matches_extension_filter(parsed.path(), &cfg.auto_capture_extensions) {
            return false;
        }

        self.router
            .open_add_url_prefilled(cfg, candidate, &self.downloads_root);
        self.status_message = "Captured URL from clipboard".to_string();
        true
    }

    pub fn handle_dropped_targets(&mut self, targets: Vec<DroppedTarget>, cfg: &AppConfig) {
        if targets.is_empty() {
            return;
        }
        let mut urls = Vec::new();
        let mut torrent_path: Option<PathBuf> = None;
        let mut ef2_path: Option<PathBuf> = None;
        for t in targets {
            match t {
                DroppedTarget::Url(u) => urls.push(u),
                DroppedTarget::FilePath(p) => {
                    let ext = p
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if ext == "torrent" && torrent_path.is_none() {
                        torrent_path = Some(p);
                    } else if (ext == "ef2" || ext == "txt") && ef2_path.is_none() {
                        ef2_path = Some(p);
                    }
                }
            }
        }
        if let Some(tp) = torrent_path {
            self.router.open_torrent_source(&tp.to_string_lossy());
            self.status_message = format!("Opened torrent: {}", tp.display());
            return;
        }
        if let Some(ep) = ef2_path {
            self.router.open(DialogId::ImportExport, cfg, None);
            self.status_message = format!("Opened batch import: {}", ep.display());
            return;
        }
        if urls.len() == 1 {
            self.router
                .open_add_url_prefilled(cfg, &urls[0], &self.downloads_root);
            self.status_message = "Prepared Add Download from dropped URL".to_string();
        } else if urls.len() > 1 {
            let links = urls
                .into_iter()
                .map(|url| mhs_app::BatchLinkEntry {
                    url,
                    text: String::new(),
                    file_type: String::new(),
                    referer: String::new(),
                })
                .collect();
            self.pending_commands
                .push(EngineCommand::add_batch(mhs_app::BatchCaptureRequest {
                    links,
                    start_immediately: true,
                    ..Default::default()
                }));
            self.status_message = "Queued dropped URLs".to_string();
        }
    }

    pub fn handle_ribbon_hit(&mut self, hit: RibbonHit, cfg: &AppConfig) {
        match hit {
            RibbonHit::SplitDropdown(RibbonActionId::Queues) => {
                self.ribbon.toggle_queues_dropdown();
            }
            RibbonHit::DropdownItem(idx) => {
                if let Some(item) = self.ribbon.queue_items().get(idx).cloned() {
                    if item.is_running {
                        self.pending_commands.push(EngineCommand::StopQueue {
                            queue_name: item.queue_name,
                        });
                    } else {
                        self.pending_commands.push(EngineCommand::StartQueue {
                            queue_name: item.queue_name,
                        });
                    }
                }
                self.ribbon.close_dropdown();
            }
            RibbonHit::Primary(action) | RibbonHit::SplitDropdown(action) => {
                self.ribbon.close_dropdown();
                self.dispatch_ribbon_action(action, cfg);
            }
        }
    }

    pub fn dispatch_ribbon_action(&mut self, action: RibbonActionId, cfg: &AppConfig) {
        match action {
            RibbonActionId::AddUrl => {
                let selected = self.primary_selected_row().cloned();
                self.router
                    .open(DialogId::AddDownload, cfg, selected.as_ref());
            }
            RibbonActionId::Resume => {
                let selected = self.selected_rows();
                if selected.is_empty() {
                    self.pending_commands.push(EngineCommand::Resume {
                        target: "all".to_string(),
                    });
                } else {
                    for row in selected {
                        self.pending_commands
                            .push(EngineCommand::Resume { target: row.id });
                    }
                }
            }
            RibbonActionId::Pause => {
                let selected = self.selected_rows();
                if selected.is_empty() {
                    self.pending_commands.push(EngineCommand::Pause {
                        target: "all".to_string(),
                    });
                } else {
                    for row in selected {
                        self.pending_commands
                            .push(EngineCommand::Pause { target: row.id });
                    }
                }
            }
            RibbonActionId::StopAll => {
                self.pending_commands.push(EngineCommand::Pause {
                    target: "all".to_string(),
                });
            }
            RibbonActionId::Remove => {
                let selected = self.selected_rows();
                if !selected.is_empty() {
                    self.router.open_delete_confirm(selected);
                }
            }
            RibbonActionId::Queues => {
                if let Some(main_q) = self.ribbon.queue_items().first() {
                    if main_q.is_running {
                        self.pending_commands.push(EngineCommand::StopQueue {
                            queue_name: main_q.queue_name.clone(),
                        });
                    } else {
                        self.pending_commands.push(EngineCommand::StartQueue {
                            queue_name: main_q.queue_name.clone(),
                        });
                    }
                }
            }
            RibbonActionId::Scheduler => {
                self.router.open_scheduler(cfg, &self.filtered_rows);
            }
            RibbonActionId::MediaYouTube => {
                self.router.open(DialogId::MediaHelpers, cfg, None);
            }
            RibbonActionId::Torrents => {
                let selected = self.primary_selected_row().cloned();
                self.router
                    .open(DialogId::TorrentInspector, cfg, selected.as_ref());
            }
            RibbonActionId::Options => {
                self.router.open(DialogId::Options, cfg, None);
            }
            RibbonActionId::RemoteLan => {
                self.router.open(DialogId::LanRemotePairing, cfg, None);
            }
        }
    }

    pub fn layout(&mut self, bounds: RectF, scale: f32) -> MhsResult<()> {
        let scale_key = (scale * 1000.0).round() as u32;
        if self.last_layout_bounds == Some((bounds, scale_key)) && self.layout_nodes.is_some() {
            return Ok(());
        }

        if self.layout_nodes.is_none() {
            let ribbon = self.layout_engine.new_leaf(Style {
                size: taffy::Size {
                    width: Dimension::Percent(1.0),
                    height: Dimension::Length(74.0),
                },
                flex_shrink: 0.0,
                ..Default::default()
            })?;
            let toolbar = self.layout_engine.new_leaf(Style {
                size: taffy::Size {
                    width: Dimension::Percent(1.0),
                    height: Dimension::Length(34.0),
                },
                flex_shrink: 0.0,
                ..Default::default()
            })?;
            let sidebar = self.layout_engine.new_leaf(Style {
                size: taffy::Size {
                    width: Dimension::Length(228.0),
                    height: Dimension::Percent(1.0),
                },
                flex_shrink: 0.0,
                ..Default::default()
            })?;
            let grid = self.layout_engine.new_leaf(Style {
                flex_grow: 1.0,
                ..Default::default()
            })?;
            let body = self.layout_engine.new_with_children(
                Style {
                    flex_direction: FlexDirection::Row,
                    flex_grow: 1.0,
                    ..Default::default()
                },
                &[sidebar, grid],
            )?;
            let status = self.layout_engine.new_leaf(Style {
                size: taffy::Size {
                    width: Dimension::Percent(1.0),
                    height: Dimension::Length(28.0),
                },
                flex_shrink: 0.0,
                ..Default::default()
            })?;
            let root = self.layout_engine.new_with_children(
                Style {
                    flex_direction: FlexDirection::Column,
                    padding: taffy::Rect {
                        top: taffy::LengthPercentage::Length(DEFAULT_CAPTION_HEIGHT_DIP),
                        left: taffy::LengthPercentage::Length(0.0),
                        right: taffy::LengthPercentage::Length(0.0),
                        bottom: taffy::LengthPercentage::Length(0.0),
                    },
                    size: taffy::Size {
                        width: Dimension::Length(bounds.width.max(320.0)),
                        height: Dimension::Length(bounds.height.max(240.0)),
                    },
                    ..Default::default()
                },
                &[ribbon, toolbar, body, status],
            )?;
            self.layout_nodes = Some(MainLayoutNodes {
                root,
                ribbon,
                toolbar,
                sidebar,
                grid,
                status,
            });
        }

        let nodes = self.layout_nodes.expect("layout nodes initialized");
        let _ = self.layout_engine.set_style(
            nodes.root,
            Style {
                flex_direction: FlexDirection::Column,
                padding: taffy::Rect {
                    top: taffy::LengthPercentage::Length(DEFAULT_CAPTION_HEIGHT_DIP),
                    left: taffy::LengthPercentage::Length(0.0),
                    right: taffy::LengthPercentage::Length(0.0),
                    bottom: taffy::LengthPercentage::Length(0.0),
                },
                size: taffy::Size {
                    width: Dimension::Length(bounds.width.max(320.0)),
                    height: Dimension::Length(bounds.height.max(240.0)),
                },
                ..Default::default()
            },
        );
        self.layout_engine.compute_layout(
            nodes.root,
            bounds.width.max(320.0),
            bounds.height.max(240.0),
        )?;

        self.rects.ribbon =
            self.layout_engine
                .node_rect_at(nodes.ribbon, bounds.x, bounds.y, scale)?;
        self.rects.toolbar =
            self.layout_engine
                .node_rect_at(nodes.toolbar, bounds.x, bounds.y, scale)?;
        self.rects.sidebar =
            self.layout_engine
                .node_rect_at(nodes.sidebar, bounds.x, bounds.y, scale)?;
        self.rects.grid = self
            .layout_engine
            .node_rect_at(nodes.grid, bounds.x, bounds.y, scale)?;
        self.rects.status =
            self.layout_engine
                .node_rect_at(nodes.status, bounds.x, bounds.y, scale)?;

        let tb = self.rects.toolbar;
        let search_w = (tb.width * 0.34).clamp(160.0, 320.0);
        self.rects.search_box = RectF::new(tb.x + 12.0, tb.y + 4.0, search_w, tb.height - 8.0);
        let right_end = (tb.right() - 12.0).max(self.rects.search_box.right() + 20.0);
        let btn_h = (tb.height - 8.0).max(20.0);
        self.rects.diag_btn = RectF::new((right_end - 98.0).max(tb.x), tb.y + 4.0, 98.0, btn_h);
        self.rects.grabber_btn = RectF::new(
            (self.rects.diag_btn.x - 102.0).max(tb.x),
            tb.y + 4.0,
            96.0,
            btn_h,
        );
        self.rects.batch_btn = RectF::new(
            (self.rects.grabber_btn.x - 98.0).max(tb.x),
            tb.y + 4.0,
            92.0,
            btn_h,
        );
        self.rects.unit_btn = RectF::new(
            (self.rects.batch_btn.x - 94.0).max(tb.x),
            tb.y + 4.0,
            88.0,
            btn_h,
        );

        self.last_layout_bounds = Some((bounds, scale_key));
        Ok(())
    }

    pub fn build_draw_list(
        &mut self,
        client_bounds: RectF,
        snapshot: &UiSnapshot,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let scale = palette.scale_factor();
        self.layout(client_bounds, scale)?;

        // Main shell background
        draw_list.fill_rect(client_bounds, ColorToken::BackgroundMain);

        // Top toolbar / search & quick utilities strip
        let tb = self.rects.toolbar;
        draw_list.fill_rect(tb, ColorToken::BackgroundSidebar);
        draw_list.draw_line(
            PointF::new(tb.x, tb.bottom() - 0.5),
            PointF::new(tb.right(), tb.bottom() - 0.5),
            1.0,
            ColorToken::Border,
        );
        self.search_input
            .build_draw_list(self.rects.search_box, palette, draw_list);

        let unit_label = self.speed_unit.as_mhs_unit_str();
        let mut unit_btn = Button::new("main_unit_btn", unit_label, ButtonVariant::Secondary);
        unit_btn.hovered = self.hovered_toolbar == Some(MainWindowToolbarHit::SpeedUnitToggle);
        unit_btn.build_draw_list(self.rects.unit_btn, palette, draw_list);

        let mut batch_btn = Button::new("main_batch_btn", "Batch URL", ButtonVariant::Secondary);
        batch_btn.hovered = self.hovered_toolbar == Some(MainWindowToolbarHit::BatchBtn);
        batch_btn.build_draw_list(self.rects.batch_btn, palette, draw_list);

        let mut grab_btn = Button::new("main_grab_btn", "Site Grabber", ButtonVariant::Secondary);
        grab_btn.hovered = self.hovered_toolbar == Some(MainWindowToolbarHit::GrabberBtn);
        grab_btn.build_draw_list(self.rects.grabber_btn, palette, draw_list);

        let mut diag_btn = Button::new("main_diag_btn", "Diagnostics", ButtonVariant::Secondary);
        diag_btn.hovered = self.hovered_toolbar == Some(MainWindowToolbarHit::DiagnosticsBtn);
        diag_btn.build_draw_list(self.rects.diag_btn, palette, draw_list);

        // Sidebar and O(visible) virtual grid
        self.sidebar
            .build_draw_list(self.rects.sidebar, palette, draw_list)?;
        self.grid
            .build_draw_list(&self.filtered_rows, self.rects.grid, palette, draw_list);

        // Ribbon painted after body/grid so queues dropdown naturally overlaps top of grid
        self.ribbon
            .build_draw_list(self.rects.ribbon, palette, draw_list)?;

        // Bottom status bar
        let sb = self.rects.status;
        draw_list.fill_rect(sb, ColorToken::BackgroundSidebar);
        draw_list.draw_line(
            PointF::new(sb.x, sb.y),
            PointF::new(sb.right(), sb.y),
            1.0,
            ColorToken::Border,
        );
        let speed_str = if snapshot.global_speed_bps > 1.0 {
            format_speed(snapshot.global_speed_bps, self.speed_unit.as_mhs_unit_str())
        } else {
            "0 B/s".to_string()
        };
        let free_str = if snapshot.free_disk_bytes >= 0 {
            format_bytes_compact(snapshot.free_disk_bytes)
        } else {
            "N/A".to_string()
        };
        let update_str = if snapshot.update_status.update_available {
            format!(
                " • Update v{} ready",
                snapshot
                    .update_status
                    .latest_version
                    .as_deref()
                    .unwrap_or("")
            )
        } else {
            String::new()
        };
        draw_list.draw_text_fmt(
            RectF::from_ltrb(sb.x + 12.0, sb.y, sb.right() - 220.0, sb.bottom()),
            TextDrawStyle::default()
                .with_size(11.0)
                .with_alignment(TextAlignment::Leading),
            ColorToken::TextSecondary,
            format_args!(
                "{} • Items: {} ({} active) • Speed: {} • Sockets: {} • Free: {}{}",
                self.status_message,
                snapshot.total_count,
                snapshot.active_count,
                speed_str,
                snapshot.active_socket_count,
                free_str,
                update_str
            ),
        );
        draw_list.draw_text(
            RectF::new((sb.right() - 210.0).max(sb.x), sb.y, 198.0, sb.height),
            &format!(
                "{} ({}%)",
                snapshot.active_theme_name, snapshot.ui_scale_percent
            ),
            TextDrawStyle::default()
                .with_size(10.5)
                .with_alignment(TextAlignment::Trailing),
            ColorToken::TextSecondary,
        );

        // Modal dialog scrim + active modal dialog
        if self.router.is_open() {
            draw_list.fill_rect(
                RectF::from_ltrb(
                    client_bounds.x,
                    DEFAULT_CAPTION_HEIGHT_DIP,
                    client_bounds.right(),
                    client_bounds.bottom(),
                ),
                ThemeColor::with_alpha(ColorToken::BackgroundMain, 0.72),
            );
            let modal_w = (client_bounds.width - 64.0).clamp(360.0, 820.0);
            let modal_h = (client_bounds.height - 96.0).clamp(280.0, 580.0);
            let modal_rect = RectF::new(
                client_bounds.x + (client_bounds.width - modal_w) * 0.5,
                DEFAULT_CAPTION_HEIGHT_DIP
                    + ((client_bounds.height - DEFAULT_CAPTION_HEIGHT_DIP - modal_h) * 0.5)
                        .max(12.0),
                modal_w,
                modal_h,
            );
            self.router
                .build_draw_list(modal_rect, palette, draw_list)?;
        }

        Ok(())
    }

    pub fn handle_mouse_move(&mut self, x: f32, y: f32) -> bool {
        if self.router.is_open() {
            return false;
        }
        let rib_hit = self.ribbon.hit_test(x, y);
        self.ribbon.set_hovered(rib_hit);
        let side_hit = self.sidebar.hit_test(x, y);
        self.sidebar.set_hovered(side_hit);

        let tb_hit = if self.rects.unit_btn.contains(x, y) {
            Some(MainWindowToolbarHit::SpeedUnitToggle)
        } else if self.rects.batch_btn.contains(x, y) {
            Some(MainWindowToolbarHit::BatchBtn)
        } else if self.rects.grabber_btn.contains(x, y) {
            Some(MainWindowToolbarHit::GrabberBtn)
        } else if self.rects.diag_btn.contains(x, y) {
            Some(MainWindowToolbarHit::DiagnosticsBtn)
        } else {
            None
        };
        self.hovered_toolbar = tb_hit;

        let grid_hit = self
            .grid
            .hit_test(x, y, self.rects.grid, self.filtered_rows.len());
        let hover_row = match grid_hit {
            Some(GridHitTarget::Row(r)) => Some(r),
            _ => None,
        };
        self.grid.set_hovered_row(hover_row);
        rib_hit.is_some() || side_hit.is_some() || tb_hit.is_some() || grid_hit.is_some()
    }

    pub fn handle_left_click(
        &mut self,
        x: f32,
        y: f32,
        modifiers: GridKeyModifiers,
        cfg: &AppConfig,
    ) {
        if self.router.is_open() {
            if !self.router.last_bounds().contains(x, y) {
                self.router.close();
            }
            return;
        }

        if let Some(hit) = self.ribbon.hit_test(x, y) {
            self.search_input.set_focused(false);
            self.handle_ribbon_hit(hit, cfg);
            return;
        }
        self.ribbon.close_dropdown();

        if self.rects.search_box.contains(x, y) {
            self.search_input.set_focused(true);
            return;
        }
        self.search_input.set_focused(false);

        if self.rects.unit_btn.contains(x, y) {
            self.toggle_speed_unit();
            return;
        }
        if self.rects.batch_btn.contains(x, y) {
            self.router.open(DialogId::BatchDownload, cfg, None);
            return;
        }
        if self.rects.grabber_btn.contains(x, y) {
            self.router.open(DialogId::SiteGrabber, cfg, None);
            return;
        }
        if self.rects.diag_btn.contains(x, y) {
            self.router.open(DialogId::NetworkDiagnostics, cfg, None);
            return;
        }

        if let Some(side_hit) = self.sidebar.hit_test(x, y) {
            match side_hit {
                SidebarHit::Filter(filter) => {
                    self.sidebar.set_active_filter(filter);
                }
                SidebarHit::StorageSpeedToggle => {
                    self.router.open(DialogId::SpeedLimiter, cfg, None);
                }
            }
            return;
        }

        if let Some(grid_hit) = self
            .grid
            .hit_test(x, y, self.rects.grid, self.filtered_rows.len())
        {
            match grid_hit {
                GridHitTarget::Header(col) => {
                    self.grid.toggle_sort(&self.filtered_rows, col);
                }
                GridHitTarget::Row(vis_row) => {
                    self.grid
                        .click_row(vis_row, modifiers, self.filtered_rows.len());
                }
                GridHitTarget::ColumnDivider(_) => {}
            }
        }
    }

    pub fn handle_double_click(&mut self, x: f32, y: f32, cfg: &AppConfig) {
        if self.router.is_open() {
            return;
        }
        if let Some(GridHitTarget::Row(vis_row)) =
            self.grid
                .hit_test(x, y, self.rects.grid, self.filtered_rows.len())
            && let Some(data_idx) = self.grid.visual_to_data_index(vis_row)
            && let Some(row) = self.filtered_rows.get(data_idx).cloned()
        {
            self.router.open(DialogId::Progress, cfg, Some(&row));
        }
    }

    pub fn handle_wheel(&mut self, delta_lines: f32) {
        if self.router.is_open() {
            return;
        }
        self.grid.scroll_by(
            -delta_lines * self.grid.row_height() * 3.0,
            self.filtered_rows.len(),
            self.rects.grid,
        );
    }

    pub fn handle_key_down(
        &mut self,
        vk: u16,
        modifiers: GridKeyModifiers,
        shift_down: bool,
        cfg: &AppConfig,
    ) -> bool {
        const VK_RETURN: u16 = 0x0D;
        const VK_ESCAPE: u16 = 0x1B;
        const VK_SPACE: u16 = 0x20;
        const VK_PRIOR: u16 = 0x21;
        const VK_NEXT: u16 = 0x22;
        const VK_END: u16 = 0x23;
        const VK_HOME: u16 = 0x24;
        const VK_LEFT: u16 = 0x25;
        const VK_UP: u16 = 0x26;
        const VK_RIGHT: u16 = 0x27;
        const VK_DOWN: u16 = 0x28;
        const VK_DELETE: u16 = 0x2E;
        const VK_BACK: u16 = 0x08;
        const VK_A: u16 = 0x41;
        const VK_C: u16 = 0x43;
        const VK_V: u16 = 0x56;
        const VK_X: u16 = 0x58;

        if self.router.is_open() {
            if vk == VK_ESCAPE {
                self.router.close();
                return true;
            }
            if vk == VK_RETURN
                && let Some(cmds) = self.router.try_accept_default(cfg)
            {
                self.pending_commands.extend(cmds);
                self.router.close();
                return true;
            }
            return false;
        }

        if self.search_input.focused() {
            let mut clip = Win32Clipboard;
            let key = match vk {
                VK_LEFT => Some(TextInputKey::Left),
                VK_RIGHT => Some(TextInputKey::Right),
                VK_HOME => Some(TextInputKey::Home),
                VK_END => Some(TextInputKey::End),
                VK_BACK => Some(TextInputKey::Backspace),
                VK_DELETE => Some(TextInputKey::Delete),
                VK_A if modifiers.ctrl => Some(TextInputKey::SelectAll),
                VK_C if modifiers.ctrl => Some(TextInputKey::Copy),
                VK_V if modifiers.ctrl => Some(TextInputKey::Paste),
                VK_X if modifiers.ctrl => Some(TextInputKey::Cut),
                VK_ESCAPE => {
                    self.search_input.set_focused(false);
                    return true;
                }
                _ => None,
            };
            if let Some(k) = key {
                return self.search_input.handle_key(k, shift_down, &mut clip);
            }
        }

        match vk {
            VK_UP => self.grid.handle_key(
                GridNavKey::Up,
                modifiers,
                self.filtered_rows.len(),
                self.rects.grid,
            ),
            VK_DOWN => self.grid.handle_key(
                GridNavKey::Down,
                modifiers,
                self.filtered_rows.len(),
                self.rects.grid,
            ),
            VK_PRIOR => self.grid.handle_key(
                GridNavKey::PageUp,
                modifiers,
                self.filtered_rows.len(),
                self.rects.grid,
            ),
            VK_NEXT => self.grid.handle_key(
                GridNavKey::PageDown,
                modifiers,
                self.filtered_rows.len(),
                self.rects.grid,
            ),
            VK_HOME => self.grid.handle_key(
                GridNavKey::Home,
                modifiers,
                self.filtered_rows.len(),
                self.rects.grid,
            ),
            VK_END => self.grid.handle_key(
                GridNavKey::End,
                modifiers,
                self.filtered_rows.len(),
                self.rects.grid,
            ),
            VK_A if modifiers.ctrl => {
                self.grid.select_all(self.filtered_rows.len());
                true
            }
            VK_DELETE => {
                let selected = self.selected_rows();
                if !selected.is_empty() {
                    self.router.open_delete_confirm(selected);
                    true
                } else {
                    false
                }
            }
            VK_SPACE => {
                for row in self.selected_rows() {
                    if row.is_active {
                        self.pending_commands
                            .push(EngineCommand::Pause { target: row.id });
                    } else if row.status != DownloadStatus::Completed {
                        self.pending_commands
                            .push(EngineCommand::Resume { target: row.id });
                    }
                }
                true
            }
            VK_RETURN => {
                if let Some(row) = self.primary_selected_row().cloned() {
                    self.router.open(DialogId::Progress, cfg, Some(&row));
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    pub fn handle_char(&mut self, ch: char) -> bool {
        if self.search_input.focused() && !ch.is_control() {
            let mut clip = Win32Clipboard;
            return self
                .search_input
                .handle_key(TextInputKey::Char(ch), false, &mut clip);
        }
        false
    }
}

/// Creation configuration for a real Win32 + Direct2D [`MainWindow`].
#[derive(Debug, Clone)]
pub struct MainWindowConfig {
    pub title: String,
    pub width_dip: f32,
    pub height_dip: f32,
    pub visible: bool,
    pub start_minimized: bool,
    pub prefer_warp: bool,
    pub enable_tray: bool,
    pub enable_drop_target: bool,
}

impl Default for MainWindowConfig {
    fn default() -> Self {
        Self {
            title: format!("MHS Download Manager v{}", env!("CARGO_PKG_VERSION")),
            width_dip: 1180.0,
            height_dip: 760.0,
            visible: true,
            start_minimized: false,
            prefer_warp: false,
            enable_tray: true,
            enable_drop_target: true,
        }
    }
}

struct MainWindowInner {
    hwnd: HWND,
    palette: ThemePaletteRuntime,
    controller: MainWindowController,
    latest_snapshot: Arc<UiSnapshot>,
    latest_config: Arc<AppConfig>,
    device: D2dDeviceManager,
    target: HwndRenderTarget,
    brushes: BrushCache,
    fonts: FontCache,
    draw_list: DrawList,
    tray: Option<TrayIconController>,
    drop_target: Option<FloatingDropTarget>,
    dropped_inbox: Arc<Mutex<Vec<DroppedTarget>>>,
    clipboard_registered: bool,
    hotkey_registered: bool,
    ole_drop_registered: bool,
    timer_running: bool,
    coalesce_timer_running: bool,
    exit_requested: bool,
}

/// Real Win32 borderless DWM + Direct2D 1.1 desktop main window hosting all widgets, tray icon,
/// floating drop target, OLE drag-and-drop, clipboard listener, and global hotkey.
pub struct MainWindow {
    inner: Rc<RefCell<MainWindowInner>>,
    chrome: ChromeWindow,
}

impl MainWindow {
    pub fn new(
        config: MainWindowConfig,
        app_cfg: &AppConfig,
        palette: ThemePaletteRuntime,
    ) -> MhsResult<Self> {
        let actually_visible = config.visible && !config.start_minimized;
        let chrome_cfg = ChromeWindowConfig {
            title: config.title,
            width_dip: config.width_dip,
            height_dip: config.height_dip,
            min_width_dip: 720.0,
            min_height_dip: 460.0,
            visible: actually_visible,
            intercept_close: true,
            ..Default::default()
        };
        let mut chrome = ChromeWindow::new(chrome_cfg, palette.clone())?;
        let hwnd = chrome.hwnd();

        let (client_w, client_h, dpi) = chrome.client_size_and_dpi();
        let device = D2dDeviceManager::new(config.prefer_warp)?;
        let target = device.create_hwnd_target(hwnd, client_w, client_h, dpi)?;
        let fonts = FontCache::from_device(&device);
        let brushes = BrushCache::new();
        let draw_list = DrawList::with_capacity(512, 8192, 256);

        let tray = if config.enable_tray {
            Some(TrayIconController::new(hwnd, true, actually_visible)?)
        } else {
            None
        };
        let drop_target = if config.enable_drop_target {
            let mut dt = FloatingDropTarget::new(
                app_cfg.drop_target_x,
                app_cfg.drop_target_y,
                palette.clone(),
                config.prefer_warp,
            )?;
            dt.set_visible(app_cfg.show_floating_drop_target && actually_visible);
            Some(dt)
        } else {
            None
        };

        let clipboard_registered = unsafe { AddClipboardFormatListener(hwnd).is_ok() };
        let hotkey_registered = if let Some((mods, vk)) =
            parse_hotkey_spec(&app_cfg.global_hotkey_spec)
        {
            unsafe { RegisterHotKey(Some(hwnd), GLOBAL_HOTKEY_ID, mods | MOD_NOREPEAT, vk).is_ok() }
        } else {
            false
        };

        let dropped_inbox = Arc::new(Mutex::new(Vec::new()));
        let inbox_cb = Arc::clone(&dropped_inbox);
        let ole_target: IDropTarget = GridDropTarget::new(Arc::new(move |targets| {
            inbox_cb
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .extend(targets);
        }))
        .into();
        let ole_drop_registered = unsafe { RegisterDragDrop(hwnd, &ole_target) }.is_ok();

        let mut controller = MainWindowController::new(app_cfg);
        controller.set_window_visibility(actually_visible, config.start_minimized);

        let inner = Rc::new(RefCell::new(MainWindowInner {
            hwnd,
            palette,
            controller,
            latest_snapshot: Arc::new(UiSnapshot::default()),
            latest_config: Arc::new(app_cfg.clone()),
            device,
            target,
            brushes,
            fonts,
            draw_list,
            tray,
            drop_target,
            dropped_inbox,
            clipboard_registered,
            hotkey_registered,
            ole_drop_registered,
            timer_running: false,
            coalesce_timer_running: false,
            exit_requested: false,
        }));

        let weak_inner: Weak<RefCell<MainWindowInner>> = Rc::downgrade(&inner);
        let chrome_actions_source = chrome.hwnd();
        let _ = chrome_actions_source;
        chrome.set_message_hook(Some(Rc::new(move |msg_hwnd, msg, wparam, lparam| {
            let strong = weak_inner.upgrade()?;
            let Ok(mut st) = strong.try_borrow_mut() else {
                return None;
            };
            st.handle_win32_message(msg_hwnd, msg, wparam, lparam)
        })));

        Ok(Self { inner, chrome })
    }

    pub fn hwnd(&self) -> HWND {
        self.chrome.hwnd()
    }

    pub fn is_alive(&self) -> bool {
        self.chrome.is_alive()
    }

    pub fn used_warp(&self) -> bool {
        self.inner.borrow().device.is_warp()
    }

    pub fn is_exit_requested(&self) -> bool {
        self.inner.borrow().exit_requested
    }

    pub fn request_exit(&mut self) {
        self.inner.borrow_mut().exit_requested = true;
    }

    pub fn apply_theme(&mut self, palette: ThemePaletteRuntime) {
        self.chrome.apply_theme(palette.clone());
        let mut st = self.inner.borrow_mut();
        st.palette = palette.clone();
        if let Some(ref dt) = st.drop_target {
            let _ = dt.render_frame(&palette);
        }
        unsafe {
            let _ = InvalidateRect(Some(st.hwnd), None, false);
        }
    }

    pub fn open_dialog(&mut self, id: DialogId, cfg: &AppConfig, row: Option<&DownloadRowView>) {
        self.inner.borrow_mut().controller.router.open(id, cfg, row);
    }

    pub fn open_add_url(&mut self, url: &str, cfg: &AppConfig) {
        let mut st = self.inner.borrow_mut();
        let root = default_downloads_root(cfg);
        st.controller.router.open_add_url_prefilled(cfg, url, &root);
    }

    pub fn set_snapshot_and_config(&mut self, snapshot: Arc<UiSnapshot>, cfg: Arc<AppConfig>) {
        let mut st = self.inner.borrow_mut();
        st.latest_snapshot = snapshot;
        st.latest_config = cfg;
    }

    pub fn drain_engine_commands(&mut self) -> Vec<EngineCommand> {
        let mut st = self.inner.borrow_mut();
        st.drain_dropped_inbox();
        std::mem::take(&mut st.controller.pending_commands)
    }

    pub fn on_download_completed(&mut self, row: DownloadRowView, now: Instant) {
        let mut st = self.inner.borrow_mut();
        let cfg = Arc::clone(&st.latest_config);
        st.controller.on_download_completed(row, &cfg, now);
        st.sync_coalesce_timer();
    }

    pub fn snapshot_wakeup_hook(&self) -> mhs_app::SnapshotWakeupHook {
        let hwnd_raw = self.hwnd().0 as isize;
        Arc::new(move |_gen| unsafe {
            let hwnd = HWND(hwnd_raw as *mut c_void);
            if !hwnd.is_invalid() {
                let _ = PostMessageW(Some(hwnd), WM_APP_SNAPSHOT, WPARAM(0), LPARAM(0));
            }
        })
    }

    pub fn show_and_activate(&mut self) {
        let hwnd = self.hwnd();
        self.chrome.set_visible(true);
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
        }
        let directive = self
            .inner
            .borrow_mut()
            .controller
            .set_window_visibility(true, false);
        self.inner.borrow_mut().apply_timer_directive(directive);
    }

    pub fn handle_chrome_actions(&mut self) {
        let actions = self.chrome.take_actions();
        if actions.is_empty() {
            return;
        }
        let mut st = self.inner.borrow_mut();
        for action in actions {
            match action {
                ChromeAction::BackgroundMinimize => {
                    self.chrome.set_visible(false);
                    let dir = st.controller.set_window_visibility(false, false);
                    st.apply_timer_directive(dir);
                    let show_dt = st.latest_config.show_floating_drop_target;
                    if let Some(ref mut dt) = st.drop_target {
                        dt.set_visible(show_dt);
                    }
                }
                ChromeAction::Minimize => {
                    let dir = st.controller.set_window_visibility(true, true);
                    st.apply_timer_directive(dir);
                }
                ChromeAction::MaximizeRestore => {
                    let dir = st.controller.set_window_visibility(true, false);
                    st.apply_timer_directive(dir);
                    unsafe {
                        let _ = InvalidateRect(Some(st.hwnd), None, false);
                    }
                }
                ChromeAction::Close => {
                    if st.latest_config.close_to_tray && st.tray.is_some() {
                        self.chrome.set_visible(false);
                        let dir = st.controller.set_window_visibility(false, false);
                        st.apply_timer_directive(dir);
                        if let Some(ref mut tray) = st.tray {
                            tray.show_balloon(
                                "MHS Download Manager",
                                "Running in the background system tray.",
                                false,
                            );
                        }
                    } else {
                        st.exit_requested = true;
                        unsafe {
                            PostQuitMessage(0);
                        }
                    }
                }
                ChromeAction::DpiChanged { .. } | ChromeAction::Resized { .. } => {
                    let (w, h, dpi) = self.chrome.client_size_and_dpi();
                    if st.target.width() != w
                        || st.target.height() != h
                        || (st.target.dpi() - dpi).abs() > 0.5
                    {
                        let _ = st.target.resize(w, h, dpi);
                    }
                }
            }
        }
    }

    pub fn render_frame(&mut self, snapshot: &UiSnapshot, cfg: &AppConfig) -> MhsResult<()> {
        let (w, h, dpi) = self.chrome.client_size_and_dpi();
        let mut st = self.inner.borrow_mut();
        st.render_snapshot(snapshot, cfg, &self.chrome, w, h, dpi)
    }

    pub fn render_latest(&mut self) -> MhsResult<()> {
        let (w, h, dpi) = self.chrome.client_size_and_dpi();
        let mut st = self.inner.borrow_mut();
        let snap = Arc::clone(&st.latest_snapshot);
        let cfg = Arc::clone(&st.latest_config);
        st.render_snapshot(&snap, &cfg, &self.chrome, w, h, dpi)
    }
}

impl Drop for MainWindow {
    fn drop(&mut self) {
        self.chrome.set_message_hook(None);
        let mut st = self.inner.borrow_mut();
        let hwnd = st.hwnd;
        if st.timer_running && !hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(hwnd), REPAINT_TIMER_ID);
            }
            st.timer_running = false;
        }
        if st.coalesce_timer_running && !hwnd.is_invalid() {
            unsafe {
                let _ = KillTimer(Some(hwnd), COMPLETION_COALESCE_TIMER_ID);
            }
            st.coalesce_timer_running = false;
        }
        if st.clipboard_registered && !hwnd.is_invalid() {
            unsafe {
                let _ = RemoveClipboardFormatListener(hwnd);
            }
            st.clipboard_registered = false;
        }
        if st.hotkey_registered && !hwnd.is_invalid() {
            unsafe {
                let _ = UnregisterHotKey(Some(hwnd), GLOBAL_HOTKEY_ID);
            }
            st.hotkey_registered = false;
        }
        if st.ole_drop_registered && !hwnd.is_invalid() {
            unsafe {
                let _ = RevokeDragDrop(hwnd);
            }
            st.ole_drop_registered = false;
        }
        st.tray = None;
        st.drop_target = None;
        st.brushes.clear();
    }
}

impl MainWindowInner {
    fn drain_dropped_inbox(&mut self) {
        let mut incoming =
            std::mem::take(&mut *self.dropped_inbox.lock().unwrap_or_else(|e| e.into_inner()));
        if let Some(ref dt) = self.drop_target {
            incoming.extend(dt.take_dropped_targets());
        }
        if !incoming.is_empty() {
            let cfg = Arc::clone(&self.latest_config);
            self.controller.handle_dropped_targets(incoming, &cfg);
        }
    }

    fn apply_timer_directive(&mut self, directive: RepaintTimerDirective) {
        if self.hwnd.is_invalid() {
            return;
        }
        match directive {
            RepaintTimerDirective::Start60Hz => {
                if !self.timer_running {
                    unsafe {
                        let _ =
                            SetTimer(Some(self.hwnd), REPAINT_TIMER_ID, REPAINT_INTERVAL_MS, None);
                    }
                    self.timer_running = true;
                }
            }
            RepaintTimerDirective::Stop => {
                if self.timer_running {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), REPAINT_TIMER_ID);
                    }
                    self.timer_running = false;
                }
            }
            RepaintTimerDirective::Unchanged => {}
        }
    }

    fn sync_coalesce_timer(&mut self) {
        if self.hwnd.is_invalid() {
            return;
        }
        let need = self.controller.completion_coalescer.has_pending();
        if need && !self.coalesce_timer_running {
            unsafe {
                let _ = SetTimer(Some(self.hwnd), COMPLETION_COALESCE_TIMER_ID, 620, None);
            }
            self.coalesce_timer_running = true;
        } else if !need && self.coalesce_timer_running {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), COMPLETION_COALESCE_TIMER_ID);
            }
            self.coalesce_timer_running = false;
        }
    }

    fn render_snapshot(
        &mut self,
        snapshot: &UiSnapshot,
        cfg: &AppConfig,
        chrome: &ChromeWindow,
        client_w: u32,
        client_h: u32,
        dpi: f32,
    ) -> MhsResult<()> {
        let directive = self.controller.sync_from_snapshot(snapshot, cfg);
        self.apply_timer_directive(directive);

        if let Some(ref mut tray) = self.tray {
            tray.state.main_window_visible = self.controller.visible && !self.controller.minimized;
            tray.state.drop_target_visible = self
                .drop_target
                .as_ref()
                .is_some_and(|_dt| cfg.show_floating_drop_target);
            tray.update_from_snapshot(snapshot, self.controller.speed_unit);
        }
        if let Some(ref mut dt) = self.drop_target {
            dt.update_from_snapshot(snapshot, self.controller.speed_unit, &self.palette);
        }

        if self.target.width() != client_w.max(1)
            || self.target.height() != client_h.max(1)
            || (self.target.dpi() - dpi).abs() > 0.5
            || !self.target.is_current(&self.device)
        {
            if !self.target.is_current(&self.device) {
                self.target = self
                    .device
                    .create_hwnd_target(self.hwnd, client_w, client_h, dpi)?;
            } else {
                self.target.resize(client_w, client_h, dpi)?;
            }
        }

        let scale = (sanitize_dpi(dpi) / DEFAULT_DPI) * self.palette.scale_factor();
        let dip_bounds = RectF::new(
            0.0,
            0.0,
            (client_w as f32 / scale).max(160.0),
            (client_h as f32 / scale).max(120.0),
        );

        self.draw_list.clear();
        self.controller.build_draw_list(
            dip_bounds,
            snapshot,
            &self.palette,
            &mut self.draw_list,
        )?;

        self.target.begin_draw();
        self.target
            .clear(self.palette.color(ColorToken::BackgroundMain));
        render_draw_list(
            &self.draw_list,
            self.device.device_context(),
            &mut self.brushes,
            &mut self.fonts,
            &self.palette,
        )?;
        chrome.render_chrome(&self.device, &mut self.brushes, &mut self.fonts)?;

        let hr = self.target.end_draw_and_present(0)?;
        if self.device.handle_present_result(hr)? {
            self.brushes.clear();
            self.fonts = FontCache::from_device(&self.device);
            self.target = self
                .device
                .create_hwnd_target(self.hwnd, client_w, client_h, dpi)?;
        }
        Ok(())
    }

    fn handle_win32_message(
        &mut self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        if let Some(ref mut tray) = self.tray
            && tray.handle_taskbar_created(msg)
        {
            return Some(LRESULT(0));
        }

        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                unsafe {
                    let _ = BeginPaint(hwnd, &mut ps);
                    let _ = EndPaint(hwnd, &ps);
                }
                None
            }
            WM_SIZE => {
                const SIZE_MINIMIZED: usize = 1;
                let minimized = wparam.0 == SIZE_MINIMIZED;
                let dir = self
                    .controller
                    .set_window_visibility(self.controller.visible, minimized);
                self.apply_timer_directive(dir);
                None
            }
            WM_TIMER => {
                if wparam.0 == REPAINT_TIMER_ID {
                    if !self.controller.should_run_repaint_timer() {
                        self.apply_timer_directive(RepaintTimerDirective::Stop);
                    } else {
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    Some(LRESULT(0))
                } else if wparam.0 == COMPLETION_COALESCE_TIMER_ID {
                    let cfg = Arc::clone(&self.latest_config);
                    if self
                        .controller
                        .poll_completion_coalesce(&cfg, Instant::now())
                        .is_some()
                    {
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    self.sync_coalesce_timer();
                    Some(LRESULT(0))
                } else {
                    None
                }
            }
            WM_APP_SNAPSHOT => {
                self.drain_dropped_inbox();
                let cfg = Arc::clone(&self.latest_config);
                let snap = Arc::clone(&self.latest_snapshot);
                let dir = self.controller.sync_from_snapshot(&snap, &cfg);
                self.apply_timer_directive(dir);
                if self.controller.visible && !self.controller.minimized {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                Some(LRESULT(0))
            }
            WM_APP_TRAY => {
                let event = (lparam.0 as u32) & 0xFFFF;
                if event == WM_LBUTTONDBLCLK {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                        let _ = SetForegroundWindow(hwnd);
                    }
                    let dir = self.controller.set_window_visibility(true, false);
                    self.apply_timer_directive(dir);
                    Some(LRESULT(0))
                } else if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                    let selected = self
                        .tray
                        .as_ref()
                        .and_then(|tray| tray.show_context_menu(None));
                    if let Some(cmd) = selected {
                        self.dispatch_tray_menu_command(hwnd, cmd);
                    }
                    Some(LRESULT(0))
                } else {
                    None
                }
            }
            WM_CLIPBOARDUPDATE => {
                let mut clip = Win32Clipboard;
                if let Some(text) = clip.get_text() {
                    let cfg = Arc::clone(&self.latest_config);
                    if self.controller.handle_clipboard_text(&text, &cfg) {
                        unsafe {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                            let _ = SetForegroundWindow(hwnd);
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                        let dir = self.controller.set_window_visibility(true, false);
                        self.apply_timer_directive(dir);
                    }
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                if wparam.0 as i32 == GLOBAL_HOTKEY_ID {
                    let cfg = Arc::clone(&self.latest_config);
                    self.controller.router.open(DialogId::QuickAdd, &cfg, None);
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                        let _ = SetForegroundWindow(hwnd);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    let dir = self.controller.set_window_visibility(true, false);
                    self.apply_timer_directive(dir);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let (dx, dy) = self.lparam_to_dip(lparam);
                if self.controller.handle_mouse_move(dx, dy) {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                None
            }
            WM_LBUTTONDOWN => {
                let (dx, dy) = self.lparam_to_dip(lparam);
                let cfg = Arc::clone(&self.latest_config);
                let mods = current_modifiers();
                self.controller.handle_left_click(dx, dy, mods, &cfg);
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDBLCLK => {
                let (dx, dy) = self.lparam_to_dip(lparam);
                let cfg = Arc::clone(&self.latest_config);
                self.controller.handle_double_click(dx, dy, &cfg);
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = (((wparam.0 >> 16) & 0xFFFF) as u16) as i16;
                self.controller.handle_wheel(f32::from(delta) / 120.0);
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                let vk = (wparam.0 & 0xFFFF) as u16;
                let cfg = Arc::clone(&self.latest_config);
                let mods = current_modifiers();
                let shift = is_shift_down();
                if self.controller.handle_key_down(vk, mods, shift, &cfg) {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    Some(LRESULT(0))
                } else {
                    None
                }
            }
            WM_CHAR => {
                if let Some(ch) = char::from_u32((wparam.0 & 0xFFFF) as u32)
                    && self.controller.handle_char(ch)
                {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    return Some(LRESULT(0));
                }
                None
            }
            WM_CLOSE => None,
            _ => None,
        }
    }

    fn dispatch_tray_menu_command(&mut self, hwnd: HWND, cmd: TrayMenuCommand) {
        let cfg = Arc::clone(&self.latest_config);
        match cmd {
            TrayMenuCommand::ShowHide => {
                if self.controller.visible && !self.controller.minimized {
                    let dir = self.controller.set_window_visibility(false, false);
                    self.apply_timer_directive(dir);
                    unsafe {
                        let _ = ShowWindow(hwnd, windows::Win32::UI::WindowsAndMessaging::SW_HIDE);
                    }
                } else {
                    let dir = self.controller.set_window_visibility(true, false);
                    self.apply_timer_directive(dir);
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                        let _ = SetForegroundWindow(hwnd);
                    }
                }
            }
            TrayMenuCommand::AddUrl => {
                self.controller
                    .router
                    .open(DialogId::AddDownload, &cfg, None);
                unsafe {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            TrayMenuCommand::ToggleDropTarget => {
                let next_vis = !cfg.show_floating_drop_target;
                if let Some(ref mut dt) = self.drop_target {
                    dt.set_visible(next_vis);
                }
                let mut updated = (*cfg).clone();
                updated.show_floating_drop_target = next_vis;
                self.controller
                    .pending_commands
                    .push(EngineCommand::update_config(updated));
            }
            TrayMenuCommand::StartMainQueue => {
                self.controller
                    .pending_commands
                    .push(EngineCommand::StartQueue {
                        queue_name: "Main Download Queue".to_string(),
                    });
            }
            TrayMenuCommand::PauseAll => {
                self.controller.pending_commands.push(EngineCommand::Pause {
                    target: "all".to_string(),
                });
            }
            TrayMenuCommand::ResumeAll => {
                self.controller
                    .pending_commands
                    .push(EngineCommand::Resume {
                        target: "all".to_string(),
                    });
            }
            TrayMenuCommand::SpeedLimiter => {
                self.controller
                    .router
                    .open(DialogId::SpeedLimiter, &cfg, None);
                unsafe {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            TrayMenuCommand::Options => {
                self.controller.router.open(DialogId::Options, &cfg, None);
                unsafe {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                    let _ = SetForegroundWindow(hwnd);
                }
            }
            TrayMenuCommand::Exit => {
                self.exit_requested = true;
                self.controller
                    .pending_commands
                    .push(EngineCommand::Shutdown);
                unsafe {
                    PostQuitMessage(0);
                }
            }
        }
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    fn lparam_to_dip(&self, lparam: LPARAM) -> (f32, f32) {
        let px_x = ((lparam.0 as usize & 0xFFFF) as u16) as i16 as f32;
        let px_y = (((lparam.0 as usize >> 16) & 0xFFFF) as u16) as i16 as f32;
        let scale = (sanitize_dpi(self.target.dpi()) / DEFAULT_DPI) * self.palette.scale_factor();
        (px_x / scale.max(0.5), px_y / scale.max(0.5))
    }
}

fn current_modifiers() -> GridKeyModifiers {
    unsafe {
        let ctrl =
            (windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x11) as u16 & 0x8000) != 0;
        let shift =
            (windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) as u16 & 0x8000) != 0;
        GridKeyModifiers { ctrl, shift }
    }
}

fn is_shift_down() -> bool {
    unsafe { (windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) as u16 & 0x8000) != 0 }
}

fn parse_speed_unit(raw: &str) -> SpeedUnit {
    if raw.trim().eq_ignore_ascii_case("Mbps") {
        SpeedUnit::MegaBitsPerSec
    } else {
        SpeedUnit::MegaBytesPerSec
    }
}

fn default_downloads_root(cfg: &AppConfig) -> PathBuf {
    if let Some(cat) = cfg
        .categories
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case("General"))
        && !cat.default_folder.trim().is_empty()
    {
        return PathBuf::from(cat.default_folder.trim());
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile).join("Downloads");
    }
    PathBuf::from("Downloads")
}

fn is_completion_popup_snoozed(cfg: &AppConfig) -> bool {
    let snooze = cfg.complete_dialog_snooze_until_utc.trim();
    if snooze.is_empty() {
        return false;
    }
    if snooze.eq_ignore_ascii_case("RESTART") {
        return true;
    }
    DateTime::parse_from_rfc3339(snooze).is_ok_and(|dt| dt.with_timezone(&Utc) > Utc::now())
}

fn clipboard_matches_extension_filter(path: &str, extensions_csv: &str) -> bool {
    let filter_trimmed = extensions_csv.trim();
    if filter_trimmed.is_empty() {
        return true;
    }
    let last_seg = path.rsplit('/').next().unwrap_or("");
    let Some((_, ext)) = last_seg.rsplit_once('.') else {
        return false;
    };
    let ext_lower = ext.to_ascii_lowercase();
    filter_trimmed
        .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == ';')
        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .any(|allowed| allowed == ext_lower)
}

fn parse_hotkey_spec(spec: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut vk: Option<u32> = None;
    for part in trimmed.split('+').map(str::trim).filter(|s| !s.is_empty()) {
        if part.eq_ignore_ascii_case("ctrl") || part.eq_ignore_ascii_case("control") {
            mods |= MOD_CONTROL;
        } else if part.eq_ignore_ascii_case("alt") {
            mods |= MOD_ALT;
        } else if part.eq_ignore_ascii_case("shift") {
            mods |= MOD_SHIFT;
        } else if part.eq_ignore_ascii_case("win") {
            mods |= MOD_WIN;
        } else if part.len() == 1 {
            let ch = part.chars().next()?.to_ascii_uppercase();
            if ch.is_ascii_alphanumeric() {
                vk = Some(ch as u32);
            }
        } else if let Some(num) = part
            .strip_prefix('F')
            .or_else(|| part.strip_prefix('f'))
            .and_then(|s| s.parse::<u32>().ok())
            && (1..=24).contains(&num)
        {
            vk = Some(0x70 + num - 1);
        }
    }
    vk.map(|k| (mods, k))
}
