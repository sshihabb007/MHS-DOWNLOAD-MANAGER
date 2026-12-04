use mhs_app::UiSnapshot;
use mhs_core::error::{MhsError, MhsResult};
use mhs_core::format::format_speed;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIIF_INFO, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HICON, IDI_APPLICATION, LoadIconW, MF_CHECKED,
    MF_SEPARATOR, MF_STRING, RegisterWindowMessageW, SetForegroundWindow, TPM_NONOTIFY,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenuEx,
};
use windows::core::PCWSTR;

use crate::font_cache::to_wide_null;
use crate::widgets::SpeedUnit;

use super::WM_APP_TRAY;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum TrayMenuCommand {
    ShowHide = 1001,
    AddUrl = 1002,
    ToggleDropTarget = 1003,
    StartMainQueue = 1004,
    PauseAll = 1005,
    ResumeAll = 1006,
    SpeedLimiter = 1007,
    Options = 1008,
    Exit = 1009,
}

impl TrayMenuCommand {
    pub fn from_menu_id(id: usize) -> Option<Self> {
        match id {
            1001 => Some(Self::ShowHide),
            1002 => Some(Self::AddUrl),
            1003 => Some(Self::ToggleDropTarget),
            1004 => Some(Self::StartMainQueue),
            1005 => Some(Self::PauseAll),
            1006 => Some(Self::ResumeAll),
            1007 => Some(Self::SpeedLimiter),
            1008 => Some(Self::Options),
            1009 => Some(Self::Exit),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrayIconState {
    pub visible: bool,
    pub main_window_visible: bool,
    pub drop_target_visible: bool,
    pub speed_limit_enabled: bool,
    pub active_count: usize,
    pub global_speed_bps: f64,
    pub tooltip: String,
    pub notification_count: u64,
    pub last_balloon_title: String,
    pub last_balloon_body: String,
}

impl TrayIconState {
    pub fn new(main_window_visible: bool) -> Self {
        Self {
            visible: true,
            main_window_visible,
            drop_target_visible: false,
            speed_limit_enabled: false,
            active_count: 0,
            global_speed_bps: 0.0,
            tooltip: "MHS Download Manager".to_string(),
            notification_count: 0,
            last_balloon_title: String::new(),
            last_balloon_body: String::new(),
        }
    }

    pub fn update_from_snapshot(&mut self, snapshot: &UiSnapshot, unit: SpeedUnit) -> bool {
        self.active_count = snapshot.active_count;
        self.global_speed_bps = snapshot.global_speed_bps;
        self.speed_limit_enabled = snapshot.speed_limit_enabled;

        let next_tip = if snapshot.active_count > 0 {
            let spd = format_speed(snapshot.global_speed_bps, unit.as_mhs_unit_str());
            let spd_str = if spd.is_empty() { "0 B/s" } else { &spd };
            format!("MHS DM — {} active ({})", snapshot.active_count, spd_str)
        } else {
            "MHS Download Manager — Idle".to_string()
        };

        let clamped: String = next_tip.chars().take(120).collect();
        if clamped != self.tooltip {
            self.tooltip = clamped;
            true
        } else {
            false
        }
    }

    pub fn record_balloon(&mut self, title: &str, body: &str) {
        self.notification_count = self.notification_count.saturating_add(1);
        self.last_balloon_title = title.to_string();
        self.last_balloon_body = body.to_string();
    }

    pub fn menu_entries(&self) -> Vec<(TrayMenuCommand, String, bool)> {
        let show_label = if self.main_window_visible {
            "Hide to Tray".to_string()
        } else {
            "Restore MHS Download Manager".to_string()
        };
        let active_label = if self.active_count > 0 {
            format!("Pause All ({} active)", self.active_count)
        } else {
            "Pause All".to_string()
        };
        vec![
            (TrayMenuCommand::ShowHide, show_label, false),
            (
                TrayMenuCommand::AddUrl,
                "Add New Download...".to_string(),
                false,
            ),
            (
                TrayMenuCommand::ToggleDropTarget,
                "Show Floating Drop Target".to_string(),
                self.drop_target_visible,
            ),
            (
                TrayMenuCommand::StartMainQueue,
                "Start Main Queue".to_string(),
                false,
            ),
            (
                TrayMenuCommand::ResumeAll,
                "Resume All Queued/Paused".to_string(),
                false,
            ),
            (TrayMenuCommand::PauseAll, active_label, false),
            (
                TrayMenuCommand::SpeedLimiter,
                "Speed Limiter...".to_string(),
                self.speed_limit_enabled,
            ),
            (
                TrayMenuCommand::Options,
                "Options & Settings...".to_string(),
                false,
            ),
            (TrayMenuCommand::Exit, "Exit".to_string(), false),
        ]
    }
}

pub struct TrayIconController {
    hwnd: HWND,
    icon_id: u32,
    taskbar_created_msg: u32,
    added: bool,
    hicon: HICON,
    pub state: TrayIconState,
}

impl TrayIconController {
    pub fn new(hwnd: HWND, add_now: bool, main_window_visible: bool) -> MhsResult<Self> {
        let hicon = unsafe { LoadIconW(None, IDI_APPLICATION) }
            .map_err(|e| MhsError::Internal(format!("LoadIconW failed: {e}")))?;
        let msg_name = to_wide_null("TaskbarCreated");
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(PCWSTR(msg_name.as_ptr())) };
        let mut ctrl = Self {
            hwnd,
            icon_id: 0x5301,
            taskbar_created_msg,
            added: false,
            hicon,
            state: TrayIconState::new(main_window_visible),
        };
        if add_now {
            ctrl.ensure_added()?;
        }
        Ok(ctrl)
    }

    pub fn taskbar_created_msg(&self) -> u32 {
        self.taskbar_created_msg
    }

    pub fn ensure_added(&mut self) -> MhsResult<()> {
        if self.added || self.hwnd.is_invalid() {
            return Ok(());
        }
        let mut nid = self.base_nid();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_APP_TRAY;
        write_wide_buf(&self.state.tooltip, &mut nid.szTip);
        let ok = unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };
        if ok.as_bool() {
            self.added = true;
        }
        Ok(())
    }

    pub fn remove(&mut self) {
        if self.added && !self.hwnd.is_invalid() {
            let nid = self.base_nid();
            let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &nid) };
            self.added = false;
        }
    }

    pub fn handle_taskbar_created(&mut self, msg: u32) -> bool {
        if self.taskbar_created_msg != 0 && msg == self.taskbar_created_msg {
            self.added = false;
            let _ = self.ensure_added();
            true
        } else {
            false
        }
    }

    pub fn update_from_snapshot(&mut self, snapshot: &UiSnapshot, unit: SpeedUnit) {
        if self.state.update_from_snapshot(snapshot, unit) && self.added {
            let mut nid = self.base_nid();
            nid.uFlags = NIF_TIP;
            write_wide_buf(&self.state.tooltip, &mut nid.szTip);
            let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
        }
    }

    pub fn show_balloon(&mut self, title: &str, body: &str, is_error: bool) {
        self.state.record_balloon(title, body);
        if !self.added || self.hwnd.is_invalid() {
            return;
        }
        let mut nid = self.base_nid();
        nid.uFlags = NIF_INFO;
        nid.dwInfoFlags = if is_error { NIIF_ERROR } else { NIIF_INFO };
        write_wide_buf(title, &mut nid.szInfoTitle);
        write_wide_buf(body, &mut nid.szInfo);
        let _ = unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
    }

    pub fn show_context_menu(&self, pt: Option<POINT>) -> Option<TrayMenuCommand> {
        if self.hwnd.is_invalid() {
            return None;
        }
        let hmenu = unsafe { CreatePopupMenu() }.ok()?;
        let entries = self.state.menu_entries();
        for (idx, (cmd, label, checked)) in entries.iter().enumerate() {
            if idx == entries.len() - 1 {
                let _ = unsafe { AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null()) };
            }
            let wide = to_wide_null(label);
            let flags = if *checked {
                MF_STRING | MF_CHECKED
            } else {
                MF_STRING
            };
            let _ = unsafe { AppendMenuW(hmenu, flags, *cmd as usize, PCWSTR(wide.as_ptr())) };
        }

        let cursor = pt.unwrap_or_else(|| {
            let mut p = POINT::default();
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut p) };
            p
        });
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
        }
        let selected = unsafe {
            TrackPopupMenuEx(
                hmenu,
                (TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON).0,
                cursor.x,
                cursor.y,
                self.hwnd,
                None,
            )
        };
        let _ = unsafe { DestroyMenu(hmenu) };
        if selected.0 > 0 {
            TrayMenuCommand::from_menu_id(selected.0 as usize)
        } else {
            None
        }
    }

    fn base_nid(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.icon_id,
            hIcon: self.hicon,
            ..Default::default()
        }
    }
}

impl Drop for TrayIconController {
    fn drop(&mut self) {
        self.remove();
    }
}

fn write_wide_buf(text: &str, buf: &mut [u16]) {
    if buf.is_empty() {
        return;
    }
    buf.fill(0);
    let max_chars = buf.len() - 1;
    for (dst, ch) in buf.iter_mut().take(max_chars).zip(text.encode_utf16()) {
        *dst = ch;
    }
}
