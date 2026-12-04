pub mod add_download;
pub mod batch_grabber;
pub mod drop_target;
pub mod main_window;
pub mod options_dialog;
pub mod progress_dialog;
pub mod properties_about;
pub mod rss_pairing_utils;
pub mod scheduler_dialog;
pub mod torrent_media;
pub mod tray;
pub mod updater_dialog;

pub use add_download::*;
pub use batch_grabber::*;
pub use drop_target::*;
pub use main_window::*;
pub use options_dialog::*;
pub use progress_dialog::*;
pub use properties_about::*;
pub use rss_pairing_utils::*;
pub use scheduler_dialog::*;
pub use torrent_media::*;
pub use tray::*;
pub use updater_dialog::*;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use mhs_app::{AppKernel, DownloadRowView, EngineCommand, UiEvent, UiSnapshot, UpdateCheckResult};
use mhs_core::error::MhsResult;
use mhs_core::models::AppConfig;
use mhs_core::ssrf::validate_external_uri;
use mhs_storage::ThemeRegistry;
use tokio::sync::broadcast::error::TryRecvError;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, KillTimer, MSG, PM_REMOVE, PeekMessageW, PostMessageW,
    PostQuitMessage, SetTimer, TranslateMessage, WM_APP, WM_PAINT, WM_QUIT, WM_TIMER,
};

use crate::font_cache::TextAlignment;
use crate::theme_runtime::{ColorToken, ThemePaletteRuntime};
use crate::widgets::{DrawList, PointF, RectF, SpeedUnit, TextDrawStyle};

pub const WM_APP_SNAPSHOT: u32 = WM_APP + 0x0101;
pub const WM_APP_TRAY: u32 = WM_APP + 0x0102;
pub const WM_APP_EVENT: u32 = WM_APP + 0x0103;

const AUTO_CLOSE_TIMER_ID: usize = 99;

/// Identifiers for all 25 native dialog families in `mhs-ui::windows`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DialogId {
    AddDownload,
    Progress,
    Properties,
    About,
    QuickAdd,
    SpeedLimiter,
    CompletionPopup,
    DeleteConfirm,
    Registration,
    TellAFriend,
    Options,
    Scheduler,
    BatchDownload,
    SiteGrabber,
    ImportExport,
    TorrentInspector,
    CreateTorrent,
    MediaHelpers,
    RssFeedManager,
    LanRemotePairing,
    NetworkDiagnostics,
    SpeedTest,
    ChecksumTool,
    CrashRecovery,
    AutoUpdater,
}

/// Modal dialog outcome returned to callers.
#[derive(Debug, Clone)]
pub enum DialogResult {
    Open,
    Cancelled,
    Confirmed(Vec<EngineCommand>),
}

#[derive(Debug)]
enum ActiveDialog {
    AddDownload(Box<AddDownloadDialog>),
    Progress(Box<ProgressDialog>),
    Properties(Box<PropertiesDialog>),
    About(Box<AboutDialog>),
    QuickAdd(Box<QuickAddDialog>),
    SpeedLimiter(Box<SpeedLimiterDialog>),
    CompletionPopup(Box<CompletionPopupDialog>),
    DeleteConfirm(Box<DeleteConfirmDialog>),
    Registration(Box<RegistrationDialog>),
    TellAFriend(Box<TellAFriendDialog>),
    Options(Box<OptionsDialog>),
    Scheduler(Box<SchedulerDialog>),
    BatchDownload(Box<BatchDownloadDialog>),
    SiteGrabber(Box<SiteGrabberDialog>),
    ImportExport(Box<ImportExportDialog>),
    TorrentInspector(Box<TorrentInspectorDialog>),
    CreateTorrent(Box<CreateTorrentDialog>),
    MediaHelpers(Box<MediaHelpersDialog>),
    RssFeedManager(Box<RssFeedManagerDialog>),
    LanRemotePairing(Box<LanRemotePairingDialog>),
    NetworkDiagnostics(Box<NetworkDiagnosticsDialog>),
    SpeedTest(Box<SpeedTestDialog>),
    ChecksumTool(Box<ChecksumToolDialog>),
    CrashRecovery(Box<CrashRecoveryDialog>),
    AutoUpdater(Box<AutoUpdaterDialog>),
}

/// Centralized modal dialog router owning the currently visible dialog state and rendering pass.
#[derive(Debug, Default)]
pub struct UiRouter {
    active_id: Option<DialogId>,
    active: Option<ActiveDialog>,
    last_bounds: RectF,
    downloads_root: PathBuf,
    base_dir: Option<PathBuf>,
}

impl UiRouter {
    pub fn new() -> Self {
        Self {
            active_id: None,
            active: None,
            last_bounds: RectF::default(),
            downloads_root: PathBuf::from("Downloads"),
            base_dir: None,
        }
    }

    pub fn set_paths(&mut self, downloads_root: PathBuf, base_dir: Option<PathBuf>) {
        self.downloads_root = downloads_root;
        self.base_dir = base_dir;
    }

    #[inline]
    pub fn is_open(&self) -> bool {
        self.active.is_some()
    }

    #[inline]
    pub fn active_id(&self) -> Option<DialogId> {
        self.active_id
    }

    #[inline]
    pub fn last_bounds(&self) -> RectF {
        self.last_bounds
    }

    pub fn close(&mut self) {
        self.active_id = None;
        self.active = None;
    }

    pub fn open(&mut self, id: DialogId, cfg: &AppConfig, selected_row: Option<&DownloadRowView>) {
        let root = effective_downloads_root(cfg, &self.downloads_root);
        self.active_id = Some(id);
        self.active = Some(match id {
            DialogId::AddDownload => ActiveDialog::AddDownload(Box::new(match selected_row {
                Some(row) => AddDownloadDialog::new_edit(row, cfg),
                None => AddDownloadDialog::new_add(cfg, None, &root),
            })),
            DialogId::Progress => {
                let fallback = placeholder_row();
                let row = selected_row.unwrap_or(&fallback);
                let unit = if cfg.default_speed_unit.eq_ignore_ascii_case("Mbps") {
                    SpeedUnit::MegaBitsPerSec
                } else {
                    SpeedUnit::MegaBytesPerSec
                };
                ActiveDialog::Progress(Box::new(ProgressDialog::new(row, unit)))
            }
            DialogId::Properties => {
                let fallback = placeholder_row();
                let row = selected_row.unwrap_or(&fallback);
                ActiveDialog::Properties(Box::new(PropertiesDialog::new(row, cfg)))
            }
            DialogId::About => ActiveDialog::About(Box::new(AboutDialog::new(cfg, false, 0))),
            DialogId::QuickAdd => ActiveDialog::QuickAdd(Box::default()),
            DialogId::SpeedLimiter => {
                ActiveDialog::SpeedLimiter(Box::new(SpeedLimiterDialog::new(
                    cfg.global_speed_limiter_enabled,
                    cfg.global_speed_limit_kb,
                )))
            }
            DialogId::CompletionPopup => ActiveDialog::CompletionPopup(Box::new(
                CompletionPopupDialog::new(selected_row.into_iter().cloned().collect(), cfg),
            )),
            DialogId::DeleteConfirm => ActiveDialog::DeleteConfirm(Box::new(
                DeleteConfirmDialog::new(selected_row.into_iter().cloned().collect(), false),
            )),
            DialogId::Registration => {
                ActiveDialog::Registration(Box::new(RegistrationDialog::new(cfg)))
            }
            DialogId::TellAFriend => {
                ActiveDialog::TellAFriend(Box::new(TellAFriendDialog::new(cfg)))
            }
            DialogId::Options => {
                ActiveDialog::Options(Box::new(OptionsDialog::new(cfg, self.base_dir.as_deref())))
            }
            DialogId::Scheduler => {
                let items: Vec<DownloadRowView> = selected_row.into_iter().cloned().collect();
                ActiveDialog::Scheduler(Box::new(SchedulerDialog::new(cfg, &items)))
            }
            DialogId::BatchDownload => ActiveDialog::BatchDownload(Box::default()),
            DialogId::SiteGrabber => {
                let url = selected_row.map_or("", |r| r.url.as_str());
                ActiveDialog::SiteGrabber(Box::new(SiteGrabberDialog::new(url)))
            }
            DialogId::ImportExport => {
                let items: Vec<DownloadRowView> = selected_row.into_iter().cloned().collect();
                ActiveDialog::ImportExport(Box::new(ImportExportDialog::new(&items)))
            }
            DialogId::TorrentInspector => {
                let src = selected_row
                    .filter(|r| r.is_torrent)
                    .map_or("", |r| r.url.as_str());
                ActiveDialog::TorrentInspector(Box::new(TorrentInspectorDialog::new(src)))
            }
            DialogId::CreateTorrent => ActiveDialog::CreateTorrent(Box::default()),
            DialogId::MediaHelpers => {
                ActiveDialog::MediaHelpers(Box::new(MediaHelpersDialog::new(&root)))
            }
            DialogId::RssFeedManager => {
                ActiveDialog::RssFeedManager(Box::new(RssFeedManagerDialog::new(cfg)))
            }
            DialogId::LanRemotePairing => {
                let mut tmp = cfg.clone();
                ActiveDialog::LanRemotePairing(Box::new(LanRemotePairingDialog::new(&mut tmp)))
            }
            DialogId::NetworkDiagnostics => {
                ActiveDialog::NetworkDiagnostics(Box::new(NetworkDiagnosticsDialog::new(cfg, true)))
            }
            DialogId::SpeedTest => ActiveDialog::SpeedTest(Box::default()),
            DialogId::ChecksumTool => ActiveDialog::ChecksumTool(Box::default()),
            DialogId::CrashRecovery => ActiveDialog::CrashRecovery(Box::new(
                CrashRecoveryDialog::new(selected_row.into_iter().cloned().collect()),
            )),
            DialogId::AutoUpdater => {
                let info = UpdateCheckResult {
                    ok: true,
                    update_available: false,
                    current_version: env!("CARGO_PKG_VERSION").to_string(),
                    latest_version: env!("CARGO_PKG_VERSION").to_string(),
                    tag_name: format!("v{}", env!("CARGO_PKG_VERSION")),
                    release_title: format!("v{}", env!("CARGO_PKG_VERSION")),
                    release_notes: String::new(),
                    html_url: String::new(),
                    published_at: String::new(),
                    is_prerelease: false,
                    install_mode: mhs_app::InstallMode::Portable,
                    primary_asset: None,
                    sha256_sums_asset: None,
                    extension_zip_asset: None,
                    error_message: String::new(),
                };
                ActiveDialog::AutoUpdater(Box::new(AutoUpdaterDialog::new(info)))
            }
        });
    }

    pub fn open_add_url_prefilled(&mut self, cfg: &AppConfig, url: &str, root: &Path) {
        self.active_id = Some(DialogId::AddDownload);
        self.active = Some(ActiveDialog::AddDownload(Box::new(
            AddDownloadDialog::new_add(cfg, Some(url), root),
        )));
    }

    pub fn open_delete_confirm(&mut self, items: Vec<DownloadRowView>) {
        self.active_id = Some(DialogId::DeleteConfirm);
        self.active = Some(ActiveDialog::DeleteConfirm(Box::new(
            DeleteConfirmDialog::new(items, false),
        )));
    }

    pub fn open_completion_popup(&mut self, popup: CompletionPopupDialog) {
        self.active_id = Some(DialogId::CompletionPopup);
        self.active = Some(ActiveDialog::CompletionPopup(Box::new(popup)));
    }

    pub fn open_scheduler(&mut self, cfg: &AppConfig, all_rows: &[DownloadRowView]) {
        self.active_id = Some(DialogId::Scheduler);
        self.active = Some(ActiveDialog::Scheduler(Box::new(SchedulerDialog::new(
            cfg, all_rows,
        ))));
    }

    pub fn open_torrent_source(&mut self, source: &str) {
        self.active_id = Some(DialogId::TorrentInspector);
        self.active = Some(ActiveDialog::TorrentInspector(Box::new(
            TorrentInspectorDialog::new(source),
        )));
    }

    pub fn open_updater(&mut self, info: UpdateCheckResult) {
        self.active_id = Some(DialogId::AutoUpdater);
        self.active = Some(ActiveDialog::AutoUpdater(Box::new(AutoUpdaterDialog::new(
            info,
        ))));
    }

    pub fn sync_from_snapshot(&mut self, snapshot: &UiSnapshot, cfg: &AppConfig) {
        if let Some(ActiveDialog::Progress(ref mut dlg)) = self.active
            && let Some(row) = snapshot.items.iter().find(|r| r.id == dlg.download_id)
        {
            dlg.update_from_row(row, None);
        }
        let _ = cfg;
    }

    pub fn try_accept_default(&mut self, cfg: &AppConfig) -> Option<Vec<EngineCommand>> {
        let root = effective_downloads_root(cfg, &self.downloads_root);
        match self.active.as_mut()? {
            ActiveDialog::AddDownload(dlg) => dlg
                .to_engine_command(true, cfg, &root)
                .ok()
                .map(|c| vec![c]),
            ActiveDialog::QuickAdd(dlg) => dlg.to_engine_command(cfg, &root).ok().map(|c| vec![c]),
            ActiveDialog::SpeedLimiter(dlg) => dlg.to_engine_command().ok().map(|c| vec![c]),
            ActiveDialog::DeleteConfirm(dlg) => Some(dlg.to_engine_commands()),
            ActiveDialog::Options(dlg) => dlg.apply().ok().map(|c| vec![c]),
            ActiveDialog::Scheduler(dlg) => {
                let mut updated = cfg.clone();
                dlg.apply_to_config(&mut updated).ok().map(|c| vec![c])
            }
            ActiveDialog::BatchDownload(dlg) => dlg.to_engine_command().ok().map(|c| vec![c]),
            ActiveDialog::SiteGrabber(dlg) => dlg.to_engine_command(true).ok().map(|c| vec![c]),
            ActiveDialog::ImportExport(dlg) => dlg.to_engine_command(true).ok().map(|c| vec![c]),
            ActiveDialog::TorrentInspector(dlg) => {
                dlg.to_engine_command(true, cfg).ok().map(|c| vec![c])
            }
            ActiveDialog::MediaHelpers(dlg) => dlg.to_engine_command().ok().map(|c| vec![c]),
            ActiveDialog::RssFeedManager(dlg) => Some(vec![dlg.apply_config(cfg)]),
            ActiveDialog::CrashRecovery(dlg) => Some(dlg.resume_all_commands()),
            _ => Some(Vec::new()),
        }
    }

    pub fn build_draw_list(
        &mut self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        self.last_bounds = bounds;
        let Some(ref mut active) = self.active else {
            return Ok(());
        };
        match active {
            ActiveDialog::AddDownload(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::Progress(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::Properties(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::About(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::QuickAdd(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::SpeedLimiter(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::CompletionPopup(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::DeleteConfirm(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::Registration(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::TellAFriend(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::Options(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::Scheduler(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::BatchDownload(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::SiteGrabber(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::ImportExport(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::TorrentInspector(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::CreateTorrent(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::MediaHelpers(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::RssFeedManager(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::LanRemotePairing(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::NetworkDiagnostics(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::SpeedTest(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::ChecksumTool(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::CrashRecovery(d) => d.build_draw_list(bounds, palette, draw_list),
            ActiveDialog::AutoUpdater(d) => d.build_draw_list(bounds, palette, draw_list),
        }
    }
}

/// Measured startup performance and working set metrics from `--bench-first-paint`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BenchFirstPaintMetrics {
    pub first_paint_ms: f64,
    pub working_set_mib: f64,
    pub used_warp: bool,
}

/// Desktop GUI runtime launch options passed from `bins/mhs-desktop`.
#[derive(Debug, Clone, Default)]
pub struct DesktopGuiOptions {
    pub start_minimized: bool,
    pub from_host_stealth: bool,
    pub prefer_warp: bool,
    pub auto_close_ms: u32,
    pub initial_url: Option<String>,
    pub base_dir: Option<PathBuf>,
}

struct OleInitGuard {
    should_uninit: bool,
}

impl OleInitGuard {
    fn initialize() -> Self {
        let res = unsafe { OleInitialize(None) };
        Self {
            should_uninit: res.is_ok(),
        }
    }
}

impl Drop for OleInitGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                OleUninitialize();
            }
        }
    }
}

/// Queries the high-resolution Windows monotonic QueryPerformanceCounter value.
pub fn query_performance_counter() -> i64 {
    let mut counter = 0i64;
    let _ = unsafe { QueryPerformanceCounter(&mut counter) };
    counter
}

/// Queries the Windows QueryPerformanceFrequency tick rate (ticks per second).
pub fn query_performance_frequency() -> i64 {
    let mut freq = 0i64;
    let _ = unsafe { QueryPerformanceFrequency(&mut freq) };
    freq
}

/// Queries current process working set memory in MiB via `K32GetProcessMemoryInfo`.
pub fn current_process_working_set_mib() -> f64 {
    unsafe {
        let proc = windows_sys::Win32::System::Threading::GetCurrentProcess();
        let mut pmc: windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS =
            std::mem::zeroed();
        pmc.cb = std::mem::size_of::<
            windows_sys::Win32::System::ProcessStatus::PROCESS_MEMORY_COUNTERS,
        >() as u32;
        if windows_sys::Win32::System::ProcessStatus::K32GetProcessMemoryInfo(
            proc, &mut pmc, pmc.cb,
        ) != 0
        {
            pmc.WorkingSetSize as f64 / (1024.0 * 1024.0)
        } else {
            0.0
        }
    }
}

/// Executes the real cold Win32 + Direct2D first-paint benchmark probe: creates [`MainWindow`],
/// builds and presents the complete first frame, then measures elapsed QPC ms & process working set.
pub fn run_bench_first_paint(
    start_qpc: i64,
    qpc_freq: i64,
    cfg: &AppConfig,
    base_dir: Option<&Path>,
) -> MhsResult<BenchFirstPaintMetrics> {
    let _ole = OleInitGuard::initialize();
    let registry = ThemeRegistry::new(base_dir);
    let palette =
        ThemePaletteRuntime::from_registry(&registry, &cfg.theme_name, cfg.ui_scale_percent);
    let mut main_win = MainWindow::new(
        MainWindowConfig {
            visible: false,
            start_minimized: false,
            prefer_warp: false,
            enable_tray: false,
            enable_drop_target: false,
            ..Default::default()
        },
        cfg,
        palette,
    )?;
    let snap = UiSnapshot::default();
    main_win.render_frame(&snap, cfg)?;

    let end_qpc = query_performance_counter();
    let first_paint_ms = if qpc_freq > 0 {
        ((end_qpc - start_qpc).max(0) as f64) * 1000.0 / (qpc_freq as f64)
    } else {
        0.0
    };
    let working_set_mib = current_process_working_set_mib();
    let used_warp = main_win.used_warp();
    drop(main_win);

    Ok(BenchFirstPaintMetrics {
        first_paint_ms,
        working_set_mib,
        used_warp,
    })
}

/// Runs the native Win32/Direct2D STA window loop wired event-driven to [`AppKernel`].
pub fn run_desktop_gui(kernel: Arc<AppKernel>, options: DesktopGuiOptions) -> MhsResult<i32> {
    let _ole = OleInitGuard::initialize();
    let cfg = kernel.config_snapshot();
    let registry = ThemeRegistry::new(options.base_dir.as_deref());
    let mut active_theme = cfg.theme_name.clone();
    let mut active_scale = cfg.ui_scale_percent;
    let palette = ThemePaletteRuntime::from_registry(&registry, &active_theme, active_scale);

    let win_cfg = MainWindowConfig {
        visible: !options.start_minimized && !options.from_host_stealth,
        start_minimized: options.start_minimized || options.from_host_stealth,
        prefer_warp: options.prefer_warp,
        enable_tray: true,
        enable_drop_target: true,
        ..Default::default()
    };

    let mut main_win = MainWindow::new(win_cfg, &cfg, palette)?;
    let hwnd = main_win.hwnd();

    if let Some(ref url) = options.initial_url
        && !url.trim().is_empty()
    {
        main_win.open_add_url(url.trim(), &cfg);
    }

    let snap = kernel.snapshot();
    main_win.set_snapshot_and_config(Arc::clone(&snap), Arc::new(cfg.clone()));
    main_win.render_frame(&snap, &cfg)?;

    let mut events_rx = kernel.subscribe_events();
    kernel.set_snapshot_wakeup_hook(Some(main_win.snapshot_wakeup_hook()));

    let stop_event_pump = Arc::new(AtomicBool::new(false));
    let event_pump_handle = if let Ok(rt_handle) = tokio::runtime::Handle::try_current() {
        let mut wake_rx = kernel.subscribe_events();
        let stop_clone = Arc::clone(&stop_event_pump);
        let hwnd_raw = hwnd.0 as isize;
        Some(rt_handle.spawn(async move {
            loop {
                match wake_rx.recv().await {
                    Ok(UiEvent::SnapshotUpdated { .. }) => {}
                    Ok(_) => {
                        if stop_clone.load(Ordering::Acquire) {
                            break;
                        }
                        unsafe {
                            let h = HWND(hwnd_raw as *mut c_void);
                            if !h.is_invalid() {
                                let _ = PostMessageW(Some(h), WM_APP_EVENT, WPARAM(0), LPARAM(0));
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        if !stop_clone.load(Ordering::Acquire) {
                            unsafe {
                                let h = HWND(hwnd_raw as *mut c_void);
                                if !h.is_invalid() {
                                    let _ =
                                        PostMessageW(Some(h), WM_APP_EVENT, WPARAM(0), LPARAM(0));
                                }
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }))
    } else {
        None
    };

    if options.auto_close_ms > 0 && !hwnd.is_invalid() {
        unsafe {
            let _ = SetTimer(Some(hwnd), AUTO_CLOSE_TIMER_ID, options.auto_close_ms, None);
        }
    }

    let mut msg = MSG::default();
    let mut last_gen = snap.generation;

    loop {
        let get_res = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if get_res.0 <= 0 {
            break;
        }
        if msg.message == WM_TIMER && msg.wParam.0 == AUTO_CLOSE_TIMER_ID {
            unsafe {
                let _ = KillTimer(Some(hwnd), AUTO_CLOSE_TIMER_ID);
                PostQuitMessage(0);
            }
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }

        // Drain any remaining queued messages cleanly before running a single coalesced frame/event sync.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() } {
            if msg.message == WM_QUIT {
                main_win.request_exit();
                break;
            }
            if msg.message == WM_TIMER && msg.wParam.0 == AUTO_CLOSE_TIMER_ID {
                unsafe {
                    let _ = KillTimer(Some(hwnd), AUTO_CLOSE_TIMER_ID);
                    PostQuitMessage(0);
                }
                main_win.request_exit();
                break;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }

        main_win.handle_chrome_actions();

        let cmds = main_win.drain_engine_commands();
        for cmd in cmds {
            if matches!(cmd, EngineCommand::Shutdown) {
                main_win.request_exit();
            }
            let _ = kernel.dispatch(cmd);
        }

        loop {
            match events_rx.try_recv() {
                Ok(UiEvent::ShowMainWindowRequested) => {
                    main_win.show_and_activate();
                }
                Ok(UiEvent::OpenUpdaterRequested) => {
                    let latest_cfg = kernel.config_snapshot();
                    main_win.open_dialog(DialogId::AutoUpdater, &latest_cfg, None);
                    main_win.show_and_activate();
                }
                Ok(UiEvent::DownloadCompleted { id, .. }) => {
                    let current = kernel.snapshot();
                    if let Some(row) = current.items.iter().find(|r| r.id == id).cloned() {
                        main_win.on_download_completed(row, Instant::now());
                    }
                }
                Ok(UiEvent::ShutdownRequested) | Err(TryRecvError::Closed) => {
                    main_win.request_exit();
                    unsafe {
                        PostQuitMessage(0);
                    }
                    break;
                }
                Ok(_) | Err(TryRecvError::Lagged(_)) => {}
                Err(TryRecvError::Empty) => break,
            }
        }

        if main_win.is_exit_requested() {
            break;
        }

        let current_cfg = kernel.config_snapshot();
        if current_cfg.theme_name != active_theme || current_cfg.ui_scale_percent != active_scale {
            active_theme = current_cfg.theme_name.clone();
            active_scale = current_cfg.ui_scale_percent;
            let next_palette =
                ThemePaletteRuntime::from_registry(&registry, &active_theme, active_scale);
            main_win.apply_theme(next_palette);
        }

        let current_snap = kernel.snapshot();
        let needs_render = current_snap.generation != last_gen
            || (current_snap.active_count > 0 && msg.message == WM_TIMER)
            || msg.message == WM_PAINT;
        if needs_render {
            last_gen = current_snap.generation;
            let cfg_arc = Arc::new(current_cfg);
            main_win.set_snapshot_and_config(Arc::clone(&current_snap), Arc::clone(&cfg_arc));
            let _ = main_win.render_frame(&current_snap, &cfg_arc);
        }
    }

    stop_event_pump.store(true, Ordering::Release);
    if let Some(handle) = event_pump_handle {
        handle.abort();
    }
    kernel.set_snapshot_wakeup_hook(None);
    if options.auto_close_ms > 0 && !hwnd.is_invalid() {
        unsafe {
            let _ = KillTimer(Some(hwnd), AUTO_CLOSE_TIMER_ID);
        }
    }
    drop(main_win);
    Ok(0)
}

// ============================================================================
// Shared Dialog Validators & Retained Theme-Token Drawing Helpers
// ============================================================================

/// Validates a download target URL (`http`, `https`, `ftp`, `ftps`, or `magnet`) while rejecting
/// unsafe schemes (`javascript:`, `file:`, `data:`) and private SSRF targets where disallowed.
pub fn validate_download_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".to_string());
    }
    if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("magnet:") {
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("xt=urn:btih:") || lower.contains("xt=urn:btmh:") {
            return Ok(trimmed.to_string());
        }
        return Err("Magnet URI missing valid xt=urn:btih/btmh hash".to_string());
    }
    let parsed = validate_external_uri(trimmed, true)
        .map_err(|e| format!("Invalid or disallowed URL: {e}"))?;
    let scheme = parsed.scheme();
    if matches!(scheme, "http" | "https" | "ftp" | "ftps") {
        Ok(trimmed.to_string())
    } else {
        Err(format!("Unsupported URL scheme '{scheme}'"))
    }
}

/// Validates an HTTP/HTTPS-only endpoint URL (for RSS feeds, DoH endpoints, PAC scripts, speed tests).
pub fn validate_http_only_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("URL cannot be empty".to_string());
    }
    let parsed = validate_external_uri(trimmed, false)
        .map_err(|e| format!("Invalid or disallowed URL: {e}"))?;
    if matches!(parsed.scheme(), "http" | "https") {
        Ok(trimmed.to_string())
    } else {
        Err(format!(
            "Only http:// or https:// URLs are allowed (got '{}')",
            parsed.scheme()
        ))
    }
}

/// Validates a TCP/UDP port in `1..=65535`.
pub fn validate_port(port: i32) -> Result<u16, String> {
    if (1..=65535).contains(&port) {
        Ok(port as u16)
    } else {
        Err(format!("Port must be between 1 and 65535 (got {port})"))
    }
}

/// Validates and normalizes `HH:mm` wall-clock strings (accepting `7:5` -> `07:05`).
pub fn validate_hhmm(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let Some((h_raw, m_raw)) = trimmed.split_once(':') else {
        return Err("Time must be formatted as HH:mm".to_string());
    };
    let h: u32 = h_raw
        .trim()
        .parse()
        .map_err(|_| "Hour must be numeric (0..23)".to_string())?;
    let m: u32 = m_raw
        .trim()
        .parse()
        .map_err(|_| "Minute must be numeric (0..59)".to_string())?;
    if h > 23 || m > 59 {
        return Err(format!("Time out of range (got {h:02}:{m:02})"));
    }
    Ok(format!("{h:02}:{m:02}"))
}

/// Validates an ISO calendar date string (`YYYY-MM-DD`).
pub fn validate_yyyy_mm_dd(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split('-').collect();
    if parts.len() != 3 {
        return Err("Date must be formatted as YYYY-MM-DD".to_string());
    }
    let y: i32 = parts[0]
        .parse()
        .map_err(|_| "Invalid year in YYYY-MM-DD".to_string())?;
    let m: u32 = parts[1]
        .parse()
        .map_err(|_| "Invalid month in YYYY-MM-DD".to_string())?;
    let d: u32 = parts[2]
        .parse()
        .map_err(|_| "Invalid day in YYYY-MM-DD".to_string())?;
    if chrono::NaiveDate::from_ymd_opt(y, m, d).is_none() {
        return Err(format!("Invalid calendar date: {trimmed}"));
    }
    Ok(format!("{y:04}-{m:02}-{d:02}"))
}

/// Formats a byte count concisely (`Unknown`, `B`, `KB`, `MB`, `GB`).
pub fn format_bytes_compact(bytes: i64) -> String {
    if bytes < 0 {
        return "Unknown".to_string();
    }
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let kb = bytes as f64 / 1024.0;
    if kb < 1024.0 {
        return format!("{kb:.1} KB");
    }
    let mb = kb / 1024.0;
    if mb < 1024.0 {
        return format!("{mb:.2} MB");
    }
    let gb = mb / 1024.0;
    format!("{gb:.2} GB")
}

/// Draws a standard left-aligned form label strictly via [`ColorToken`].
pub fn draw_field_label(draw_list: &mut DrawList, rect: RectF, text: &str) {
    draw_list.draw_text(
        rect,
        text,
        TextDrawStyle::default()
            .with_size(12.0)
            .with_weight(600)
            .with_alignment(TextAlignment::Leading),
        ColorToken::TextSecondary,
    );
}

/// Draws a two-column key/value readout row strictly via [`ColorToken`].
pub fn draw_kv_row(draw_list: &mut DrawList, x: f32, y: f32, width: f32, key: &str, value: &str) {
    let key_w = (width * 0.34).clamp(90.0, 210.0);
    draw_list.draw_text(
        RectF::new(x, y, key_w, 20.0),
        key,
        TextDrawStyle::default()
            .with_size(12.0)
            .with_weight(600)
            .with_alignment(TextAlignment::Leading),
        ColorToken::TextSecondary,
    );
    draw_list.draw_text(
        RectF::new(x + key_w + 8.0, y, (width - key_w - 8.0).max(20.0), 20.0),
        value,
        TextDrawStyle::default()
            .with_size(12.0)
            .with_alignment(TextAlignment::Leading),
        ColorToken::TextPrimary,
    );
}

/// Draws an inline error or informational banner strictly via [`ColorToken`].
pub fn draw_validation_banner(
    draw_list: &mut DrawList,
    rect: RectF,
    message: &str,
    is_error: bool,
) {
    if message.is_empty() || rect.width < 20.0 || rect.height < 14.0 {
        return;
    }
    let col = if is_error {
        ColorToken::AccentRed
    } else {
        ColorToken::AccentCyan
    };
    draw_list.fill_rounded_rect(rect, 5.0, crate::widgets::ThemeColor::with_alpha(col, 0.16));
    draw_list.stroke_rounded_rect(rect, 5.0, 1.0, col);
    draw_list.draw_text(
        rect.inset(8.0, 0.0),
        message,
        TextDrawStyle::default()
            .with_size(11.5)
            .with_weight(600)
            .with_alignment(TextAlignment::Leading),
        col,
    );
}

/// Draws a QR code boolean matrix cleanly inside `rect` strictly via [`ColorToken`].
pub fn draw_qr_matrix_box(draw_list: &mut DrawList, rect: RectF, matrix: &[Vec<bool>]) {
    draw_list.fill_rounded_rect(rect, 6.0, ColorToken::TextPrimary);
    draw_list.stroke_rounded_rect(rect, 6.0, 1.0, ColorToken::Border);
    let rows = matrix.len();
    if rows == 0 {
        return;
    }
    let cols = matrix[0].len();
    if cols == 0 {
        return;
    }
    let pad = 6.0;
    let inner = rect.inset(pad, pad);
    let cell_w = inner.width / (cols as f32);
    let cell_h = inner.height / (rows as f32);
    for (r, line) in matrix.iter().enumerate() {
        for (c, &dark) in line.iter().enumerate() {
            if dark {
                draw_list.fill_rect(
                    RectF::new(
                        inner.x + (c as f32) * cell_w,
                        inner.y + (r as f32) * cell_h,
                        cell_w.ceil(),
                        cell_h.ceil(),
                    ),
                    ColorToken::BackgroundMain,
                );
            }
        }
    }
}

/// Encodes a payload into a 2D boolean QR module matrix using `mhs-servers::render_qr_matrix`.
pub(crate) fn encode_qr_2d(payload: &str) -> Vec<Vec<bool>> {
    match mhs_servers::render_qr_matrix(payload) {
        Ok((width, flat)) if width > 0 => flat.chunks(width).map(|row| row.to_vec()).collect(),
        _ => Vec::new(),
    }
}

fn effective_downloads_root(cfg: &AppConfig, fallback: &Path) -> PathBuf {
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
    fallback.to_path_buf()
}

fn placeholder_row() -> DownloadRowView {
    DownloadRowView {
        id: String::new(),
        url: String::new(),
        file_name: "Select a download".to_string(),
        save_directory: String::new(),
        category_name: "General".to_string(),
        queue_name: "Main Download Queue".to_string(),
        status: mhs_core::models::DownloadStatus::Paused,
        status_text: "Paused".to_string(),
        total_bytes: 0,
        downloaded_bytes: 0,
        percent: 0.0,
        speed_bps: 0.0,
        eta_seconds: -1,
        date_added: String::new(),
        last_try_date: String::new(),
        checksum_status: String::new(),
        expected_checksum: String::new(),
        computed_checksum: String::new(),
        sha256_hex: String::new(),
        is_active: false,
        is_private: false,
        is_hls: false,
        is_torrent: false,
        is_ytdlp: false,
        is_gallery: false,
        resume_supported: true,
        max_connections: 8,
        use_item_speed_limit: false,
        item_speed_limit_kb: 512,
        server_ip: String::new(),
        server_country_code: String::new(),
        torrent_uploaded_bytes: 0,
        torrent_upload_speed_bps: 0.0,
        torrent_active_peers: 0,
        torrent_listen_port: 0,
        active_workers: 0,
        segments: Vec::new(),
    }
}

// Keep unused-import lints satisfied on PointF when helper signatures expand.
#[allow(dead_code)]
fn _keep_pointf_type(_p: PointF) {}
