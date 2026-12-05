use std::cell::RefCell;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use mhs_app::{DownloadRowView, EngineCommand, UiSnapshot, UpdateCheckResult};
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
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    KillTimer, PostMessageW, PostQuitMessage, SHOW_WINDOW_CMD, SW_HIDE, SW_MINIMIZE, SW_RESTORE,
    SW_SHOW, SW_SHOWNORMAL, SetForegroundWindow, SetTimer, ShowWindow, WM_CHAR, WM_CLIPBOARDUPDATE,
    WM_CLOSE, WM_CONTEXTMENU, WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_SIZE, WM_TIMER,
};
use windows::core::{PCWSTR, w};

use super::drop_target::{DropTargetState, FloatingDropTarget, show_drop_target_unlocked};
use super::properties_about::CompletionPopupDialog;
use super::tray::{
    TrayIconController, TrayIconSnapshot, TrayIconState, TrayMenuCommand,
    apply_tray_tooltip_unlocked, ensure_tray_added_unlocked, show_tray_balloon_unlocked,
    show_tray_context_menu_unlocked,
};
use super::{
    DialogId, ModalInteractionOutcome, UiRouter, WM_APP_SNAPSHOT, WM_APP_TRAY, format_bytes_compact,
};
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
    pub last_shell_open_request: Option<PathBuf>,
    pending_shell_open: Option<PathBuf>,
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
            last_shell_open_request: None,
            pending_shell_open: None,
            downloads_root,
            layout_engine: TaffyLayoutEngine::with_capacity(16),
            layout_nodes: None,
            last_layout_bounds: None,
            rects: MainLayoutRects::default(),
            hovered_toolbar: None,
        }
    }

    pub fn set_downloads_root(&mut self, root: PathBuf) {
        self.downloads_root = root.clone();
        self.router.set_paths(root, None);
    }

    pub fn set_paths(&mut self, downloads_root: PathBuf, base_dir: Option<PathBuf>) {
        self.downloads_root = downloads_root.clone();
        self.router.set_paths(downloads_root, base_dir);
    }

    pub fn take_pending_shell_open(&mut self) -> Option<PathBuf> {
        self.pending_shell_open.take()
    }

    fn apply_modal_outcome(&mut self, out: ModalInteractionOutcome) -> bool {
        if !out.commands.is_empty() {
            self.pending_commands.extend(out.commands);
        }
        if let Some(req) = out.open_file_request.or(out.open_folder_request) {
            self.last_shell_open_request = Some(req.clone());
            self.pending_shell_open = Some(req);
        }
        out.needs_render || out.closed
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
                self.pending_commands
                    .extend(self.router.take_pending_commands());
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
            return self.router.handle_mouse_move(x, y);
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

    pub fn handle_left_up(&mut self, x: f32, y: f32) -> bool {
        if self.router.is_open() {
            return self.router.handle_left_up(x, y);
        }
        false
    }

    pub fn handle_left_click(
        &mut self,
        x: f32,
        y: f32,
        modifiers: GridKeyModifiers,
        cfg: &AppConfig,
    ) -> bool {
        let mut clip = Win32Clipboard;
        self.handle_left_click_with_clipboard(x, y, modifiers, cfg, &mut clip)
    }

    pub fn handle_left_click_with_clipboard(
        &mut self,
        x: f32,
        y: f32,
        modifiers: GridKeyModifiers,
        cfg: &AppConfig,
        clipboard: &mut dyn ClipboardBackend,
    ) -> bool {
        if self.router.is_open() {
            let out = self.router.handle_left_click(x, y, cfg, clipboard);
            return self.apply_modal_outcome(out);
        }

        if let Some(hit) = self.ribbon.hit_test(x, y) {
            self.search_input.set_focused(false);
            self.handle_ribbon_hit(hit, cfg);
            return true;
        }
        self.ribbon.close_dropdown();

        if self.rects.search_box.contains(x, y) {
            self.search_input.set_focused(true);
            return true;
        }
        let search_was_focused = self.search_input.focused();
        self.search_input.set_focused(false);

        if self.rects.unit_btn.contains(x, y) {
            self.toggle_speed_unit();
            return true;
        }
        if self.rects.batch_btn.contains(x, y) {
            self.router.open(DialogId::BatchDownload, cfg, None);
            return true;
        }
        if self.rects.grabber_btn.contains(x, y) {
            self.router.open(DialogId::SiteGrabber, cfg, None);
            return true;
        }
        if self.rects.diag_btn.contains(x, y) {
            self.router.open(DialogId::NetworkDiagnostics, cfg, None);
            return true;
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
            return true;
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
            return true;
        }
        search_was_focused
    }

    pub fn handle_double_click(&mut self, x: f32, y: f32, cfg: &AppConfig) -> bool {
        if self.router.is_open() {
            return false;
        }
        if let Some(GridHitTarget::Row(vis_row)) =
            self.grid
                .hit_test(x, y, self.rects.grid, self.filtered_rows.len())
            && let Some(data_idx) = self.grid.visual_to_data_index(vis_row)
            && let Some(row) = self.filtered_rows.get(data_idx).cloned()
        {
            self.router.open(DialogId::Progress, cfg, Some(&row));
            return true;
        }
        false
    }

    pub fn handle_wheel(&mut self, delta_lines: f32) -> bool {
        if self.router.is_open() {
            return self.router.handle_wheel(delta_lines);
        }
        self.grid.scroll_by(
            -delta_lines * self.grid.row_height() * 3.0,
            self.filtered_rows.len(),
            self.rects.grid,
        );
        true
    }

    pub fn handle_key_down(
        &mut self,
        vk: u16,
        modifiers: GridKeyModifiers,
        shift_down: bool,
        cfg: &AppConfig,
    ) -> bool {
        let mut clip = Win32Clipboard;
        self.handle_key_down_with_clipboard(vk, modifiers, shift_down, cfg, &mut clip)
    }

    pub fn handle_key_down_with_clipboard(
        &mut self,
        vk: u16,
        modifiers: GridKeyModifiers,
        shift_down: bool,
        cfg: &AppConfig,
        clipboard: &mut dyn ClipboardBackend,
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
            let out = self
                .router
                .handle_key_down(vk, modifiers.ctrl, shift_down, cfg, clipboard);
            return self.apply_modal_outcome(out);
        }

        if self.search_input.focused() {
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
                return self.search_input.handle_key(k, shift_down, clipboard);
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
        let mut clip = Win32Clipboard;
        self.handle_char_with_clipboard(ch, &mut clip)
    }

    pub fn handle_char_with_clipboard(
        &mut self,
        ch: char,
        clipboard: &mut dyn ClipboardBackend,
    ) -> bool {
        if self.router.is_open() {
            let out = self.router.handle_char(ch, clipboard);
            return out.needs_render;
        }
        if self.search_input.focused() && !ch.is_control() {
            return self
                .search_input
                .handle_key(TextInputKey::Char(ch), false, clipboard);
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

enum DeferredWin32Op {
    ShowWindow {
        hwnd: HWND,
        cmd: SHOW_WINDOW_CMD,
        foreground: bool,
    },
    DropTargetVisible {
        hwnd: HWND,
        visible: bool,
    },
    TrayEnsureAdded,
    TrayTooltip(TrayIconSnapshot),
    TrayBalloon {
        snap: TrayIconSnapshot,
        title: String,
        body: String,
        is_error: bool,
    },
    TrayContextMenu(TrayIconSnapshot),
    ShellOpenPath(PathBuf),
    PostQuit,
    Invalidate(HWND),
}

struct MainWindowInner {
    hwnd: HWND,
    live_hwnd: Arc<Mutex<isize>>,
    palette: ThemePaletteRuntime,
    controller: MainWindowController,
    latest_snapshot: Arc<UiSnapshot>,
    latest_config: Arc<AppConfig>,
    draw_list: DrawList,
    tray: Option<TrayIconController>,
    drop_target: Option<FloatingDropTarget>,
    dropped_inbox: Arc<Mutex<Vec<DroppedTarget>>>,
    clipboard_registered: bool,
    hotkey_registered: bool,
    ole_drop_registered: bool,
    timer_running: bool,
    coalesce_timer_running: bool,
    needs_render: bool,
    exit_requested: bool,
    // Strictly ordered BEFORE `device` and `_ole_guard` so D2D/DXGI/DirectWrite COM interfaces
    // release completely before the D3D11/D2D device and `OleUninitialize`.
    brushes: BrushCache,
    fonts: FontCache,
    target: HwndRenderTarget,
    device: D2dDeviceManager,
    _ole_guard: super::OleInitGuard,
}

struct MainWindowCleanupGuard {
    hwnd: HWND,
    clipboard_registered: bool,
    hotkey_registered: bool,
    ole_drop_registered: bool,
    armed: bool,
}

impl Drop for MainWindowCleanupGuard {
    fn drop(&mut self) {
        if !self.armed || self.hwnd.is_invalid() {
            return;
        }
        if self.clipboard_registered {
            unsafe {
                let _ = RemoveClipboardFormatListener(self.hwnd);
            }
        }
        if self.hotkey_registered {
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), GLOBAL_HOTKEY_ID);
            }
        }
        if self.ole_drop_registered {
            unsafe {
                let _ = RevokeDragDrop(self.hwnd);
            }
        }
    }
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
        let ole_guard = super::OleInitGuard::initialize();
        let device = D2dDeviceManager::new(config.prefer_warp)?;
        let actually_visible = config.visible && !config.start_minimized;
        let chrome_cfg = ChromeWindowConfig {
            title: config.title,
            width_dip: config.width_dip,
            height_dip: config.height_dip,
            min_width_dip: 720.0,
            min_height_dip: 460.0,
            visible: actually_visible,
            intercept_close: true,
            intercept_minimize: true,
            ..Default::default()
        };
        let mut chrome = ChromeWindow::new(chrome_cfg, palette.clone())?;
        let hwnd = chrome.hwnd();
        let mut rollback = MainWindowCleanupGuard {
            hwnd,
            clipboard_registered: false,
            hotkey_registered: false,
            ole_drop_registered: false,
            armed: true,
        };

        let (client_w, client_h, dpi) = chrome.client_size_and_dpi();
        let target = device.create_hwnd_target(hwnd, client_w, client_h, dpi)?;
        let fonts = FontCache::from_device(&device);
        let brushes = BrushCache::new();
        let draw_list = DrawList::with_capacity(512, 8192, 256);

        let tray = if config.enable_tray {
            Some(TrayIconController::new(hwnd, true, actually_visible)?)
        } else {
            None
        };
        let mut drop_target = if config.enable_drop_target {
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
        let _ = &mut drop_target;

        let clipboard_registered = unsafe { AddClipboardFormatListener(hwnd).is_ok() };
        rollback.clipboard_registered = clipboard_registered;
        let hotkey_registered = if let Some((mods, vk)) =
            parse_hotkey_spec(&app_cfg.global_hotkey_spec)
        {
            unsafe { RegisterHotKey(Some(hwnd), GLOBAL_HOTKEY_ID, mods | MOD_NOREPEAT, vk).is_ok() }
        } else {
            false
        };
        rollback.hotkey_registered = hotkey_registered;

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
        rollback.ole_drop_registered = ole_drop_registered;

        let mut controller = MainWindowController::new(app_cfg);
        controller.set_window_visibility(actually_visible, config.start_minimized);

        rollback.armed = false;
        let live_hwnd = Arc::new(Mutex::new(hwnd.0 as isize));

        let inner = Rc::new(RefCell::new(MainWindowInner {
            hwnd,
            live_hwnd,
            palette,
            controller,
            latest_snapshot: Arc::new(UiSnapshot::default()),
            latest_config: Arc::new(app_cfg.clone()),
            draw_list,
            tray,
            drop_target,
            dropped_inbox,
            clipboard_registered,
            hotkey_registered,
            ole_drop_registered,
            timer_running: false,
            coalesce_timer_running: false,
            needs_render: actually_visible,
            exit_requested: false,
            brushes,
            fonts,
            target,
            device,
            _ole_guard: ole_guard,
        }));

        let weak_inner: Weak<RefCell<MainWindowInner>> = Rc::downgrade(&inner);
        chrome.set_message_hook(Some(Rc::new(move |msg_hwnd, msg, wparam, lparam| {
            let strong = weak_inner.upgrade()?;
            let (result, ops) = {
                let Ok(mut st) = strong.try_borrow_mut() else {
                    return None;
                };
                let mut ops = Vec::new();
                let res = st.handle_win32_message(msg_hwnd, msg, wparam, lparam, &mut ops);
                (res, ops)
            };
            // `RefMut<MainWindowInner>` is completely dropped BEFORE any synchronous/nested Win32 calls.
            if !ops.is_empty() {
                execute_deferred_win32_ops(&strong, ops);
            }
            result
        })));

        Ok(Self { inner, chrome })
    }

    pub fn hwnd(&self) -> HWND {
        self.chrome.hwnd()
    }

    pub fn live_hwnd_handle(&self) -> Arc<Mutex<isize>> {
        Arc::clone(&self.inner.borrow().live_hwnd)
    }

    pub fn is_ole_drop_registered(&self) -> bool {
        self.inner.borrow().ole_drop_registered
    }

    pub fn needs_render(&self) -> bool {
        self.inner.borrow().needs_render
    }

    pub fn should_present_frame(&self) -> bool {
        let st = self.inner.borrow();
        st.needs_render && st.controller.visible && !st.controller.minimized
    }

    pub fn mark_needs_render(&mut self) {
        self.inner.borrow_mut().needs_render = true;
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
        let hwnd = {
            let mut st = self.inner.borrow_mut();
            st.palette = palette.clone();
            st.needs_render = true;
            if let Some(ref dt) = st.drop_target {
                let _ = dt.render_frame(&palette);
            }
            st.hwnd
        };
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn open_dialog(&mut self, id: DialogId, cfg: &AppConfig, row: Option<&DownloadRowView>) {
        let hwnd = {
            let mut st = self.inner.borrow_mut();
            st.controller.router.open(id, cfg, row);
            let pending = st.controller.router.take_pending_commands();
            st.controller.pending_commands.extend(pending);
            st.needs_render = true;
            st.hwnd
        };
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn open_updater(&mut self, info: UpdateCheckResult) {
        let hwnd = {
            let mut st = self.inner.borrow_mut();
            st.controller.router.open_updater(info);
            st.needs_render = true;
            st.hwnd
        };
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn open_add_url(&mut self, url: &str, cfg: &AppConfig) {
        self.open_add_url_with_overrides(url, None, None, cfg, None);
    }

    pub fn set_paths(&mut self, cfg: &AppConfig, base_dir: Option<&Path>) {
        let mut st = self.inner.borrow_mut();
        let root = default_downloads_root(cfg);
        st.controller
            .set_paths(root, base_dir.map(Path::to_path_buf));
    }

    pub fn open_add_url_with_overrides(
        &mut self,
        url: &str,
        save_dir: Option<&str>,
        file_name: Option<&str>,
        cfg: &AppConfig,
        base_dir: Option<&Path>,
    ) {
        let hwnd = {
            let mut st = self.inner.borrow_mut();
            let root = default_downloads_root(cfg);
            if let Some(dir) = base_dir {
                st.controller
                    .set_paths(root.clone(), Some(dir.to_path_buf()));
            }
            st.controller
                .router
                .open_add_url_with_overrides(cfg, url, &root, save_dir, file_name);
            st.needs_render = true;
            st.hwnd
        };
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn set_snapshot_and_config(&mut self, snapshot: Arc<UiSnapshot>, cfg: Arc<AppConfig>) {
        let mut st = self.inner.borrow_mut();
        st.latest_snapshot = snapshot;
        st.latest_config = cfg;
    }

    /// Syncs controller, tray tooltip, floating drop target, and timer policy from `snapshot` + `cfg`
    /// without automatically presenting Direct2D frames while hidden or minimized.
    pub fn sync_snapshot_state(&mut self, snapshot: &UiSnapshot, cfg: &AppConfig) {
        let (tray_tip, shell_open) = {
            let mut st_guard = self.inner.borrow_mut();
            let st = &mut *st_guard;
            st.latest_snapshot = Arc::new(snapshot.clone());
            st.latest_config = Arc::new(cfg.clone());
            let dir = st.controller.sync_from_snapshot(snapshot, cfg);
            let main_vis = st.controller.visible && !st.controller.minimized;
            let dt_vis = st.drop_target.is_some() && cfg.show_floating_drop_target;
            let unit = st.controller.speed_unit;
            let tip = if let Some(ref mut tray) = st.tray {
                tray.state.main_window_visible = main_vis;
                tray.state.drop_target_visible = dt_vis;
                tray.prepare_tooltip_update(snapshot, unit)
            } else {
                None
            };
            if let Some(ref mut dt) = st.drop_target {
                dt.update_from_snapshot(snapshot, unit, &st.palette);
            }
            st.apply_timer_directive(dir);
            st.needs_render = true;
            (tip, st.controller.take_pending_shell_open())
        };
        if let Some(tip_snap) = tray_tip {
            apply_tray_tooltip_unlocked(&tip_snap);
        }
        if let Some(path) = shell_open {
            open_shell_path_unlocked(&path);
        }
    }

    pub fn drain_engine_commands(&mut self) -> Vec<EngineCommand> {
        let mut st = self.inner.borrow_mut();
        st.drain_dropped_inbox();
        let mut cmds = st.controller.router.take_pending_commands();
        cmds.extend(std::mem::take(&mut st.controller.pending_commands));
        cmds
    }

    pub fn on_download_completed(&mut self, row: DownloadRowView, now: Instant) {
        let mut st = self.inner.borrow_mut();
        let cfg = Arc::clone(&st.latest_config);
        st.controller.on_download_completed(row, &cfg, now);
        st.sync_coalesce_timer();
    }

    pub fn snapshot_wakeup_hook(&self) -> mhs_app::SnapshotWakeupHook {
        let live_hwnd = Arc::clone(&self.inner.borrow().live_hwnd);
        Arc::new(move |_gen| {
            if let Ok(guard) = live_hwnd.lock()
                && *guard != 0
            {
                unsafe {
                    let hwnd = HWND(*guard as *mut c_void);
                    if !hwnd.is_invalid() {
                        let _ = PostMessageW(Some(hwnd), WM_APP_SNAPSHOT, WPARAM(0), LPARAM(0));
                    }
                }
            }
        })
    }

    pub fn show_and_activate(&mut self) {
        let hwnd = self.hwnd();
        {
            let mut st = self.inner.borrow_mut();
            let directive = st.controller.set_window_visibility(true, false);
            st.apply_timer_directive(directive);
            st.needs_render = true;
        }
        self.chrome.set_visible(true);
        unsafe {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }

    pub fn handle_chrome_actions(&mut self) {
        let actions = self.chrome.take_actions();
        if actions.is_empty() {
            return;
        }
        let mut ops = Vec::new();
        let mut resize_to: Option<(u32, u32, f32)> = None;
        let mut set_chrome_visible: Option<bool> = None;

        {
            let mut st = self.inner.borrow_mut();
            for action in actions {
                match action {
                    ChromeAction::BackgroundMinimize => {
                        set_chrome_visible = Some(false);
                        let dir = st.controller.set_window_visibility(false, false);
                        st.apply_timer_directive(dir);
                        let show_dt = st.latest_config.show_floating_drop_target;
                        if let Some(ref mut dt) = st.drop_target {
                            let (dt_hwnd, dt_vis) = dt.prepare_visible(show_dt);
                            ops.push(DeferredWin32Op::DropTargetVisible {
                                hwnd: dt_hwnd,
                                visible: dt_vis,
                            });
                        }
                    }
                    ChromeAction::Minimize => {
                        if st.latest_config.minimize_to_tray && st.tray.is_some() {
                            set_chrome_visible = Some(false);
                            let dir = st.controller.set_window_visibility(false, false);
                            st.apply_timer_directive(dir);
                        } else {
                            let dir = st.controller.set_window_visibility(true, true);
                            st.apply_timer_directive(dir);
                            ops.push(DeferredWin32Op::ShowWindow {
                                hwnd: st.hwnd,
                                cmd: SW_MINIMIZE,
                                foreground: false,
                            });
                        }
                    }
                    ChromeAction::MaximizeRestore => {
                        let dir = st.controller.set_window_visibility(true, false);
                        st.apply_timer_directive(dir);
                        st.needs_render = true;
                        ops.push(DeferredWin32Op::Invalidate(st.hwnd));
                    }
                    ChromeAction::Close => {
                        if st.latest_config.close_to_tray && st.tray.is_some() {
                            set_chrome_visible = Some(false);
                            let dir = st.controller.set_window_visibility(false, false);
                            st.apply_timer_directive(dir);
                            if let Some(ref mut tray) = st.tray
                                && let Some(snap) = tray.prepare_balloon(
                                    "MHS Download Manager",
                                    "Running in the background system tray.",
                                )
                            {
                                ops.push(DeferredWin32Op::TrayBalloon {
                                    snap,
                                    title: "MHS Download Manager".to_string(),
                                    body: "Running in the background system tray.".to_string(),
                                    is_error: false,
                                });
                            }
                        } else {
                            st.exit_requested = true;
                            ops.push(DeferredWin32Op::PostQuit);
                        }
                    }
                    ChromeAction::DpiChanged { .. } | ChromeAction::Resized { .. } => {
                        let (w, h, dpi) = self.chrome.client_size_and_dpi();
                        resize_to = Some((w, h, dpi));
                        st.needs_render = true;
                    }
                }
            }
            if let Some((w, h, dpi)) = resize_to
                && (st.target.width() != w
                    || st.target.height() != h
                    || (st.target.dpi() - dpi).abs() > 0.5)
            {
                let _ = st.target.resize(w, h, dpi);
            }
        }

        if let Some(vis) = set_chrome_visible {
            self.chrome.set_visible(vis);
        }
        execute_deferred_win32_ops(&self.inner, ops);
    }

    pub fn render_frame(&mut self, snapshot: &UiSnapshot, cfg: &AppConfig) -> MhsResult<()> {
        let (w, h, dpi) = self.chrome.client_size_and_dpi();
        let (res, tray_tip) = {
            let mut st = self.inner.borrow_mut();
            let mut tip = None;
            let res = st.render_snapshot(snapshot, cfg, &self.chrome, w, h, dpi, &mut tip);
            (res, tip)
        };
        if let Some(snap) = tray_tip {
            apply_tray_tooltip_unlocked(&snap);
        }
        res
    }

    pub fn render_latest(&mut self) -> MhsResult<()> {
        let (w, h, dpi) = self.chrome.client_size_and_dpi();
        let (res, tray_tip) = {
            let mut st = self.inner.borrow_mut();
            let snap = Arc::clone(&st.latest_snapshot);
            let cfg = Arc::clone(&st.latest_config);
            let mut tip = None;
            let res = st.render_snapshot(&snap, &cfg, &self.chrome, w, h, dpi, &mut tip);
            (res, tip)
        };
        if let Some(snap) = tray_tip {
            apply_tray_tooltip_unlocked(&snap);
        }
        res
    }
}

impl Drop for MainWindow {
    fn drop(&mut self) {
        self.chrome.set_message_hook(None);
        let (old_tray, old_drop) = {
            let mut st = self.inner.borrow_mut();
            if let Ok(mut guard) = st.live_hwnd.lock() {
                *guard = 0;
            }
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
            st.brushes.clear();
            (st.tray.take(), st.drop_target.take())
        };
        drop(old_tray);
        drop(old_drop);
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
            self.needs_render = true;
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

    #[allow(clippy::too_many_arguments)]
    fn render_snapshot(
        &mut self,
        snapshot: &UiSnapshot,
        cfg: &AppConfig,
        chrome: &ChromeWindow,
        client_w: u32,
        client_h: u32,
        dpi: f32,
        tray_tip_out: &mut Option<TrayIconSnapshot>,
    ) -> MhsResult<()> {
        let directive = self.controller.sync_from_snapshot(snapshot, cfg);
        self.apply_timer_directive(directive);

        if let Some(ref mut tray) = self.tray {
            tray.state.main_window_visible = self.controller.visible && !self.controller.minimized;
            tray.state.drop_target_visible = self
                .drop_target
                .as_ref()
                .is_some_and(|_dt| cfg.show_floating_drop_target);
            *tray_tip_out = tray.prepare_tooltip_update(snapshot, self.controller.speed_unit);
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
        self.needs_render = false;
        Ok(())
    }

    fn handle_win32_message(
        &mut self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        ops: &mut Vec<DeferredWin32Op>,
    ) -> Option<LRESULT> {
        if let Some(ref mut tray) = self.tray
            && tray.handle_taskbar_created(msg)
        {
            ops.push(DeferredWin32Op::TrayEnsureAdded);
            return Some(LRESULT(0));
        }

        match msg {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                unsafe {
                    let _ = BeginPaint(hwnd, &mut ps);
                    let _ = EndPaint(hwnd, &ps);
                }
                self.needs_render = true;
                None
            }
            WM_SIZE => {
                const SIZE_MINIMIZED: usize = 1;
                let minimized = wparam.0 == SIZE_MINIMIZED;
                let dir = self
                    .controller
                    .set_window_visibility(self.controller.visible, minimized);
                self.apply_timer_directive(dir);
                if !minimized && self.controller.visible {
                    self.needs_render = true;
                }
                None
            }
            WM_TIMER => {
                if wparam.0 == REPAINT_TIMER_ID {
                    if !self.controller.should_run_repaint_timer() {
                        self.apply_timer_directive(RepaintTimerDirective::Stop);
                    } else {
                        self.needs_render = true;
                        ops.push(DeferredWin32Op::Invalidate(hwnd));
                    }
                    Some(LRESULT(0))
                } else if wparam.0 == COMPLETION_COALESCE_TIMER_ID {
                    let cfg = Arc::clone(&self.latest_config);
                    if self
                        .controller
                        .poll_completion_coalesce(&cfg, Instant::now())
                        .is_some()
                    {
                        self.needs_render = true;
                        ops.push(DeferredWin32Op::Invalidate(hwnd));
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
                if let Some(ref mut tray) = self.tray
                    && let Some(tip) =
                        tray.prepare_tooltip_update(&snap, self.controller.speed_unit)
                {
                    ops.push(DeferredWin32Op::TrayTooltip(tip));
                }
                self.needs_render = true;
                if self.controller.visible && !self.controller.minimized {
                    ops.push(DeferredWin32Op::Invalidate(hwnd));
                }
                Some(LRESULT(0))
            }
            WM_APP_TRAY => {
                let event = (lparam.0 as u32) & 0xFFFF;
                if event == WM_LBUTTONDBLCLK {
                    let dir = self.controller.set_window_visibility(true, false);
                    self.apply_timer_directive(dir);
                    self.needs_render = true;
                    ops.push(DeferredWin32Op::ShowWindow {
                        hwnd,
                        cmd: SW_RESTORE,
                        foreground: true,
                    });
                    ops.push(DeferredWin32Op::Invalidate(hwnd));
                    Some(LRESULT(0))
                } else if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                    if let Some(ref tray) = self.tray {
                        ops.push(DeferredWin32Op::TrayContextMenu(tray.snapshot()));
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
                        let dir = self.controller.set_window_visibility(true, false);
                        self.apply_timer_directive(dir);
                        self.needs_render = true;
                        ops.push(DeferredWin32Op::ShowWindow {
                            hwnd,
                            cmd: SW_RESTORE,
                            foreground: true,
                        });
                        ops.push(DeferredWin32Op::Invalidate(hwnd));
                    }
                }
                Some(LRESULT(0))
            }
            WM_HOTKEY => {
                if wparam.0 as i32 == GLOBAL_HOTKEY_ID {
                    let cfg = Arc::clone(&self.latest_config);
                    self.controller.router.open(DialogId::QuickAdd, &cfg, None);
                    let dir = self.controller.set_window_visibility(true, false);
                    self.apply_timer_directive(dir);
                    self.needs_render = true;
                    ops.push(DeferredWin32Op::ShowWindow {
                        hwnd,
                        cmd: SW_RESTORE,
                        foreground: true,
                    });
                    ops.push(DeferredWin32Op::Invalidate(hwnd));
                }
                Some(LRESULT(0))
            }
            WM_MOUSEMOVE => {
                let (dx, dy) = self.lparam_to_dip(lparam);
                if self.controller.handle_mouse_move(dx, dy) {
                    self.needs_render = true;
                    ops.push(DeferredWin32Op::Invalidate(hwnd));
                }
                None
            }
            WM_LBUTTONDOWN => {
                let (dx, dy) = self.lparam_to_dip(lparam);
                let cfg = Arc::clone(&self.latest_config);
                let mods = current_modifiers();
                if self.controller.handle_left_click(dx, dy, mods, &cfg) {
                    self.needs_render = true;
                    ops.push(DeferredWin32Op::Invalidate(hwnd));
                }
                if let Some(path) = self.controller.take_pending_shell_open() {
                    ops.push(DeferredWin32Op::ShellOpenPath(path));
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                let (dx, dy) = self.lparam_to_dip(lparam);
                if self.controller.handle_left_up(dx, dy) {
                    self.needs_render = true;
                    ops.push(DeferredWin32Op::Invalidate(hwnd));
                }
                None
            }
            WM_LBUTTONDBLCLK => {
                let (dx, dy) = self.lparam_to_dip(lparam);
                let cfg = Arc::clone(&self.latest_config);
                if self.controller.handle_double_click(dx, dy, &cfg) {
                    self.needs_render = true;
                    ops.push(DeferredWin32Op::Invalidate(hwnd));
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let delta = (((wparam.0 >> 16) & 0xFFFF) as u16) as i16;
                if self.controller.handle_wheel(f32::from(delta) / 120.0) {
                    self.needs_render = true;
                    ops.push(DeferredWin32Op::Invalidate(hwnd));
                }
                Some(LRESULT(0))
            }
            WM_KEYDOWN => {
                let vk = (wparam.0 & 0xFFFF) as u16;
                let cfg = Arc::clone(&self.latest_config);
                let mods = current_modifiers();
                let shift = is_shift_down();
                let was_open = self.controller.router.is_open();
                let dirty = self.controller.handle_key_down(vk, mods, shift, &cfg);
                if dirty {
                    self.needs_render = true;
                    ops.push(DeferredWin32Op::Invalidate(hwnd));
                }
                if let Some(path) = self.controller.take_pending_shell_open() {
                    ops.push(DeferredWin32Op::ShellOpenPath(path));
                }
                if dirty || was_open {
                    Some(LRESULT(0))
                } else {
                    None
                }
            }
            WM_CHAR => {
                if let Some(ch) = char::from_u32((wparam.0 & 0xFFFF) as u32)
                    && self.controller.handle_char(ch)
                {
                    self.needs_render = true;
                    ops.push(DeferredWin32Op::Invalidate(hwnd));
                    return Some(LRESULT(0));
                }
                None
            }
            WM_CLOSE => None,
            _ => None,
        }
    }

    fn dispatch_tray_menu_command(
        &mut self,
        hwnd: HWND,
        cmd: TrayMenuCommand,
        ops: &mut Vec<DeferredWin32Op>,
    ) {
        let cfg = Arc::clone(&self.latest_config);
        match cmd {
            TrayMenuCommand::ShowHide => {
                if self.controller.visible && !self.controller.minimized {
                    let dir = self.controller.set_window_visibility(false, false);
                    self.apply_timer_directive(dir);
                    ops.push(DeferredWin32Op::ShowWindow {
                        hwnd,
                        cmd: SW_HIDE,
                        foreground: false,
                    });
                } else {
                    let dir = self.controller.set_window_visibility(true, false);
                    self.apply_timer_directive(dir);
                    self.needs_render = true;
                    ops.push(DeferredWin32Op::ShowWindow {
                        hwnd,
                        cmd: SW_RESTORE,
                        foreground: true,
                    });
                }
            }
            TrayMenuCommand::AddUrl => {
                self.controller
                    .router
                    .open(DialogId::AddDownload, &cfg, None);
                let dir = self.controller.set_window_visibility(true, false);
                self.apply_timer_directive(dir);
                self.needs_render = true;
                ops.push(DeferredWin32Op::ShowWindow {
                    hwnd,
                    cmd: SW_RESTORE,
                    foreground: true,
                });
            }
            TrayMenuCommand::ToggleDropTarget => {
                let next_vis = !cfg.show_floating_drop_target;
                if let Some(ref mut dt) = self.drop_target {
                    let (dt_hwnd, vis) = dt.prepare_visible(next_vis);
                    ops.push(DeferredWin32Op::DropTargetVisible {
                        hwnd: dt_hwnd,
                        visible: vis,
                    });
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
                let dir = self.controller.set_window_visibility(true, false);
                self.apply_timer_directive(dir);
                self.needs_render = true;
                ops.push(DeferredWin32Op::ShowWindow {
                    hwnd,
                    cmd: SW_RESTORE,
                    foreground: true,
                });
            }
            TrayMenuCommand::Options => {
                self.controller.router.open(DialogId::Options, &cfg, None);
                let dir = self.controller.set_window_visibility(true, false);
                self.apply_timer_directive(dir);
                self.needs_render = true;
                ops.push(DeferredWin32Op::ShowWindow {
                    hwnd,
                    cmd: SW_RESTORE,
                    foreground: true,
                });
            }
            TrayMenuCommand::Exit => {
                self.exit_requested = true;
                ops.push(DeferredWin32Op::PostQuit);
            }
        }
        ops.push(DeferredWin32Op::Invalidate(hwnd));
    }

    fn lparam_to_dip(&self, lparam: LPARAM) -> (f32, f32) {
        let px_x = ((lparam.0 as usize & 0xFFFF) as u16) as i16 as f32;
        let px_y = (((lparam.0 as usize >> 16) & 0xFFFF) as u16) as i16 as f32;
        let scale = (sanitize_dpi(self.target.dpi()) / DEFAULT_DPI) * self.palette.scale_factor();
        (px_x / scale.max(0.5), px_y / scale.max(0.5))
    }
}

fn execute_deferred_win32_ops(inner: &Rc<RefCell<MainWindowInner>>, ops: Vec<DeferredWin32Op>) {
    let mut pending = ops;
    let mut idx = 0;
    while idx < pending.len() {
        let op = std::mem::replace(&mut pending[idx], DeferredWin32Op::PostQuit);
        match op {
            DeferredWin32Op::ShowWindow {
                hwnd,
                cmd,
                foreground,
            } => {
                if !hwnd.is_invalid() {
                    unsafe {
                        let _ = ShowWindow(hwnd, cmd);
                        if foreground && cmd != SW_HIDE {
                            let _ = SetForegroundWindow(hwnd);
                        } else if cmd == SW_SHOW {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
            }
            DeferredWin32Op::DropTargetVisible { hwnd, visible } => {
                show_drop_target_unlocked(hwnd, visible);
            }
            DeferredWin32Op::TrayEnsureAdded => {
                let snap = {
                    let st = inner.borrow();
                    st.tray.as_ref().map(TrayIconController::snapshot)
                };
                if let Some(s) = snap {
                    let added = ensure_tray_added_unlocked(&s);
                    if let Ok(mut st) = inner.try_borrow_mut()
                        && let Some(ref mut tray) = st.tray
                    {
                        tray.mark_added(added);
                    }
                }
            }
            DeferredWin32Op::TrayTooltip(snap) => {
                apply_tray_tooltip_unlocked(&snap);
            }
            DeferredWin32Op::TrayBalloon {
                snap,
                title,
                body,
                is_error,
            } => {
                show_tray_balloon_unlocked(&snap, &title, &body, is_error);
            }
            DeferredWin32Op::TrayContextMenu(snap) => {
                if let Some(cmd) = show_tray_context_menu_unlocked(snap.hwnd, &snap.entries, None) {
                    let mut followups = Vec::new();
                    if let Ok(mut st) = inner.try_borrow_mut() {
                        st.dispatch_tray_menu_command(snap.hwnd, cmd, &mut followups);
                    }
                    pending.extend(followups);
                }
            }
            DeferredWin32Op::ShellOpenPath(path) => {
                open_shell_path_unlocked(&path);
            }
            DeferredWin32Op::PostQuit => unsafe {
                PostQuitMessage(0);
            },
            DeferredWin32Op::Invalidate(hwnd) => {
                if !hwnd.is_invalid() {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
        }
        idx += 1;
    }
}

fn open_shell_path_unlocked(path: &Path) {
    let Some(s) = path.to_str() else {
        return;
    };
    if s.trim().is_empty() || s.chars().any(|c| c.is_control()) {
        return;
    }
    let wide = crate::font_cache::to_wide_null(s);
    unsafe {
        let _ = ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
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
