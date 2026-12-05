//! Core form primitives: `TextInput`, `Button`, `Checkbox`, `Dropdown`, `Slider`, `ModalDialogFrame`.

use std::borrow::Cow;

use mhs_core::error::MhsResult;
use taffy::{AlignItems, Dimension, FlexDirection, JustifyContent, LengthPercentage, Style};
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;

use super::layout::TaffyLayoutEngine;
use super::uia::{UiaControlType, UiaNodeInfo, UiaToggleState};
use super::{DrawList, PointF, RectF, TextDrawStyle, ThemeColor};
use crate::font_cache::TextAlignment;
use crate::theme_runtime::{ColorToken, ThemePaletteRuntime};

/// Abstract clipboard interface enabling deterministic tests alongside live Win32 `CF_UNICODETEXT`.
pub trait ClipboardBackend {
    fn get_text(&mut self) -> Option<String>;
    fn set_text(&mut self, text: &str) -> bool;
}

/// Deterministic in-memory clipboard for headless unit tests.
#[derive(Debug, Default, Clone)]
pub struct MemoryClipboard {
    content: String,
}

impl MemoryClipboard {
    pub fn new(initial: impl Into<String>) -> Self {
        Self {
            content: initial.into(),
        }
    }

    pub fn text(&self) -> &str {
        &self.content
    }
}

impl ClipboardBackend for MemoryClipboard {
    fn get_text(&mut self) -> Option<String> {
        Some(self.content.clone())
    }

    fn set_text(&mut self, text: &str) -> bool {
        self.content.clear();
        self.content.push_str(text);
        true
    }
}

/// Live Win32 `CF_UNICODETEXT` clipboard backend with RAII `CloseClipboard` guard.
#[derive(Debug, Default)]
pub struct Win32Clipboard;

struct ClipboardOpenGuard;
impl Drop for ClipboardOpenGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

impl ClipboardBackend for Win32Clipboard {
    fn get_text(&mut self) -> Option<String> {
        unsafe {
            OpenClipboard(None).ok()?;
            let _guard = ClipboardOpenGuard;
            let handle = GetClipboardData(u32::from(CF_UNICODETEXT.0)).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let max_u16 = GlobalSize(hglobal) / std::mem::size_of::<u16>();
            let slice = std::slice::from_raw_parts(ptr, max_u16);
            let nul_pos = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            let decoded = String::from_utf16_lossy(&slice[..nul_pos]);
            let _ = GlobalUnlock(hglobal);
            Some(decoded)
        }
    }

    fn set_text(&mut self, text: &str) -> bool {
        let mut wide: Vec<u16> = text.encode_utf16().filter(|&u| u != 0).collect();
        wide.push(0);
        let byte_len = wide.len() * std::mem::size_of::<u16>();

        unsafe {
            if OpenClipboard(None).is_err() {
                return false;
            }
            let _guard = ClipboardOpenGuard;
            if EmptyClipboard().is_err() {
                return false;
            }
            let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
                return false;
            };
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                let _ = windows::Win32::Foundation::GlobalFree(Some(hmem));
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            let _ = GlobalUnlock(hmem);

            if SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(hmem.0))).is_err() {
                let _ = windows::Win32::Foundation::GlobalFree(Some(hmem));
                return false;
            }
            true
        }
    }
}

/// Key events supported by [`TextInput`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextInputKey {
    Left,
    Right,
    Home,
    End,
    Backspace,
    Delete,
    Char(char),
    Copy,
    Paste,
    Cut,
    SelectAll,
}

/// UTF-8 char-boundary-safe text field with selection, clipboard (`Ctrl+C/V/X/A`), IME, and password masking (`•`).
#[derive(Debug, Clone)]
pub struct TextInput {
    id: String,
    text: String,
    placeholder: String,
    password_mode: bool,
    cursor: usize,
    selection_anchor: Option<usize>,
    focused: bool,
    enabled: bool,
    read_only: bool,
    max_len_chars: Option<usize>,
    ime_composition: Option<String>,
}

impl TextInput {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            text: String::new(),
            placeholder: String::new(),
            password_mode: false,
            cursor: 0,
            selection_anchor: None,
            focused: false,
            enabled: true,
            read_only: false,
            max_len_chars: None,
            ime_composition: None,
        }
    }

    pub fn with_password_mode(mut self, password_mode: bool) -> Self {
        self.password_mode = password_mode;
        self
    }

    pub fn with_placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    pub fn with_max_len_chars(mut self, max_chars: Option<usize>) -> Self {
        self.max_len_chars = max_chars;
        self
    }

    #[inline]
    pub fn id(&self) -> &str {
        &self.id
    }

    #[inline]
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = sanitize_single_line(&text.into());
        self.cursor = self.text.len();
        self.selection_anchor = None;
        self.ime_composition = None;
    }

    /// Returns `'•'`-masked display string when `password_mode` is enabled, or `&self.text` otherwise.
    pub fn display_text(&self) -> Cow<'_, str> {
        if self.password_mode {
            let count = self.text.chars().count();
            let mut masked = String::with_capacity(count * '•'.len_utf8());
            for _ in 0..count {
                masked.push('•');
            }
            Cow::Owned(masked)
        } else {
            Cow::Borrowed(&self.text)
        }
    }

    #[inline]
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    #[inline]
    pub fn focused(&self) -> bool {
        self.focused
    }

    #[inline]
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
        if !focused {
            self.ime_composition = None;
        }
    }

    #[inline]
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    #[inline]
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    #[inline]
    pub fn set_ime_composition(&mut self, preedit: Option<String>) {
        self.ime_composition = preedit.filter(|s| !s.is_empty());
    }

    #[inline]
    pub fn ime_composition(&self) -> Option<&str> {
        self.ime_composition.as_deref()
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        if anchor == self.cursor {
            None
        } else {
            Some((anchor.min(self.cursor), anchor.max(self.cursor)))
        }
    }

    pub fn selected_text(&self) -> &str {
        match self.selection_range() {
            Some((start, end)) => self.text.get(start..end).unwrap_or(""),
            None => "",
        }
    }

    fn update_selection_before_move(&mut self, extend_selection: bool) {
        if extend_selection {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.cursor);
            }
        } else {
            self.selection_anchor = None;
        }
    }

    pub fn move_left(&mut self, extend_selection: bool) {
        if !extend_selection && let Some((start, _)) = self.selection_range() {
            self.cursor = start;
            self.selection_anchor = None;
            return;
        }
        self.update_selection_before_move(extend_selection);
        self.cursor = prev_char_boundary(&self.text, self.cursor);
        if self.selection_anchor == Some(self.cursor) && extend_selection {
            self.selection_anchor = None;
        }
    }

    pub fn move_right(&mut self, extend_selection: bool) {
        if !extend_selection && let Some((_, end)) = self.selection_range() {
            self.cursor = end;
            self.selection_anchor = None;
            return;
        }
        self.update_selection_before_move(extend_selection);
        self.cursor = next_char_boundary(&self.text, self.cursor);
        if self.selection_anchor == Some(self.cursor) && extend_selection {
            self.selection_anchor = None;
        }
    }

    pub fn move_home(&mut self, extend_selection: bool) {
        self.update_selection_before_move(extend_selection);
        self.cursor = 0;
    }

    pub fn move_end(&mut self, extend_selection: bool) {
        self.update_selection_before_move(extend_selection);
        self.cursor = self.text.len();
    }

    pub fn select_all(&mut self) {
        if self.text.is_empty() {
            self.cursor = 0;
            self.selection_anchor = None;
        } else {
            self.selection_anchor = Some(0);
            self.cursor = self.text.len();
        }
    }

    fn delete_active_selection(&mut self) -> bool {
        if let Some((start, end)) = self.selection_range() {
            self.text.replace_range(start..end, "");
            self.cursor = start;
            self.selection_anchor = None;
            true
        } else {
            self.selection_anchor = None;
            false
        }
    }

    pub fn insert_str(&mut self, raw: &str) {
        if !self.enabled || self.read_only {
            return;
        }
        self.delete_active_selection();
        let clean = sanitize_single_line(raw);
        if clean.is_empty() {
            return;
        }
        let allowed_str = if let Some(limit) = self.max_len_chars {
            let cur_chars = self.text.chars().count();
            let avail = limit.saturating_sub(cur_chars);
            if avail == 0 {
                return;
            }
            let take_bytes = clean
                .char_indices()
                .nth(avail)
                .map(|(idx, _)| idx)
                .unwrap_or(clean.len());
            &clean[..take_bytes]
        } else {
            clean.as_str()
        };

        let at = clamp_char_boundary(&self.text, self.cursor);
        self.text.insert_str(at, allowed_str);
        self.cursor = at + allowed_str.len();
        self.ime_composition = None;
    }

    pub fn backspace(&mut self) {
        if !self.enabled || self.read_only {
            return;
        }
        if self.delete_active_selection() {
            return;
        }
        if self.cursor == 0 {
            return;
        }
        let prev = prev_char_boundary(&self.text, self.cursor);
        self.text.replace_range(prev..self.cursor, "");
        self.cursor = prev;
    }

    pub fn delete(&mut self) {
        if !self.enabled || self.read_only {
            return;
        }
        if self.delete_active_selection() {
            return;
        }
        if self.cursor >= self.text.len() {
            return;
        }
        let next = next_char_boundary(&self.text, self.cursor);
        self.text.replace_range(self.cursor..next, "");
    }

    /// Returns selected text for `Ctrl+C` (`None` when empty or `password_mode == true`).
    pub fn copy_selection(&self) -> Option<String> {
        if self.password_mode {
            return None;
        }
        let sel = self.selected_text();
        if sel.is_empty() {
            None
        } else {
            Some(sel.to_string())
        }
    }

    /// Cuts selected text for `Ctrl+X` (`None` when empty, read-only, or `password_mode == true`).
    pub fn cut_selection(&mut self) -> Option<String> {
        if self.password_mode || self.read_only || !self.enabled {
            return None;
        }
        let sel = self.selected_text();
        if sel.is_empty() {
            return None;
        }
        let copied = sel.to_string();
        self.delete_active_selection();
        Some(copied)
    }

    pub fn paste_str(&mut self, raw: &str) {
        self.insert_str(raw);
    }

    pub fn handle_key(
        &mut self,
        key: TextInputKey,
        shift: bool,
        clipboard: &mut dyn ClipboardBackend,
    ) -> bool {
        if !self.enabled {
            return false;
        }
        match key {
            TextInputKey::Left => self.move_left(shift),
            TextInputKey::Right => self.move_right(shift),
            TextInputKey::Home => self.move_home(shift),
            TextInputKey::End => self.move_end(shift),
            TextInputKey::Backspace => self.backspace(),
            TextInputKey::Delete => self.delete(),
            TextInputKey::Char(ch) => {
                let mut buf = [0u8; 4];
                self.insert_str(ch.encode_utf8(&mut buf));
            }
            TextInputKey::SelectAll => self.select_all(),
            TextInputKey::Copy => {
                if let Some(sel) = self.copy_selection() {
                    return clipboard.set_text(&sel);
                }
                return false;
            }
            TextInputKey::Cut => {
                if let Some(sel) = self.cut_selection() {
                    return clipboard.set_text(&sel);
                }
                return false;
            }
            TextInputKey::Paste => {
                if let Some(pasted) = clipboard.get_text() {
                    self.paste_str(&pasted);
                } else {
                    return false;
                }
            }
        }
        true
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        _palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) {
        if bounds.width < 12.0 || bounds.height < 12.0 {
            return;
        }
        draw_list.fill_rounded_rect(bounds, 6.0, ColorToken::BackgroundCard);
        let border_col = if self.focused {
            ColorToken::AccentPrimary
        } else {
            ColorToken::Border
        };
        draw_list.stroke_rounded_rect(
            bounds,
            6.0,
            if self.focused { 1.5 } else { 1.0 },
            border_col,
        );

        let text_rect = bounds.inset(8.0, 2.0);
        draw_list.push_clip(text_rect);
        let approx_char_w = 7.2f32;

        if let Some((sel_start, sel_end)) = self.selection_range() {
            let prefix_chars = self.text[..sel_start].chars().count() as f32;
            let sel_chars = self.text[sel_start..sel_end].chars().count() as f32;
            let sx = text_rect.x + prefix_chars * approx_char_w;
            let sw = (sel_chars * approx_char_w).min(text_rect.right() - sx);
            if sw > 0.0 {
                draw_list.fill_rect(
                    RectF::new(sx, text_rect.y + 3.0, sw, (text_rect.height - 6.0).max(4.0)),
                    ThemeColor::with_alpha(ColorToken::AccentPrimary, 0.30),
                );
            }
        }

        if self.text.is_empty() && self.ime_composition.is_none() {
            if !self.placeholder.is_empty() {
                draw_list.draw_text(
                    text_rect,
                    &self.placeholder,
                    TextDrawStyle::default()
                        .with_size(12.5)
                        .with_alignment(TextAlignment::Leading),
                    ColorToken::TextSecondary,
                );
            }
        } else {
            let disp = self.display_text();
            draw_list.draw_text(
                text_rect,
                &disp,
                TextDrawStyle::default()
                    .with_size(12.5)
                    .with_alignment(TextAlignment::Leading),
                if self.enabled {
                    ColorToken::TextPrimary
                } else {
                    ColorToken::CaptionMutedText
                },
            );
            if let Some(ref preedit) = self.ime_composition {
                let offset_x = disp.chars().count() as f32 * approx_char_w;
                let ime_rect = RectF::from_ltrb(
                    text_rect.x + offset_x,
                    text_rect.y,
                    text_rect.right(),
                    text_rect.bottom(),
                );
                if ime_rect.width > 4.0 {
                    draw_list.draw_text(
                        ime_rect,
                        preedit,
                        TextDrawStyle::default()
                            .with_size(12.5)
                            .with_alignment(TextAlignment::Leading),
                        ColorToken::AccentCyan,
                    );
                    let uw = (preedit.chars().count() as f32 * approx_char_w).min(ime_rect.width);
                    draw_list.draw_line(
                        PointF::new(ime_rect.x, ime_rect.bottom() - 3.0),
                        PointF::new(ime_rect.x + uw, ime_rect.bottom() - 3.0),
                        1.2,
                        ColorToken::AccentCyan,
                    );
                }
            }
        }

        if self.focused && self.enabled {
            let caret_chars = self.text[..clamp_char_boundary(&self.text, self.cursor)]
                .chars()
                .count() as f32;
            let cx = (text_rect.x + caret_chars * approx_char_w).min(text_rect.right() - 1.0);
            draw_list.draw_line(
                PointF::new(cx, text_rect.y + 4.0),
                PointF::new(cx, text_rect.bottom() - 4.0),
                1.5,
                ColorToken::TextPrimary,
            );
        }
        draw_list.pop_clip();
    }

    pub fn uia_node(&self, bounds: RectF) -> UiaNodeInfo {
        UiaNodeInfo {
            automation_id: self.id.clone(),
            name: if self.placeholder.is_empty() {
                self.id.clone()
            } else {
                self.placeholder.clone()
            },
            control_type: UiaControlType::Edit,
            bounds,
            is_enabled: self.enabled,
            is_keyboard_focusable: true,
            has_keyboard_focus: self.focused,
            value: if self.password_mode {
                None
            } else {
                Some(self.text.clone())
            },
            toggle_state: None,
            is_selected: None,
            children: Vec::new(),
        }
    }
}

/// Visual button variant resolved against [`ThemePaletteRuntime`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ButtonVariant {
    Primary,
    Secondary,
    Danger,
    Ghost,
}

#[derive(Debug, Clone)]
pub struct Button {
    pub id: String,
    pub label: String,
    pub variant: ButtonVariant,
    pub enabled: bool,
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
}

impl Button {
    pub fn new(id: impl Into<String>, label: impl Into<String>, variant: ButtonVariant) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            variant,
            enabled: true,
            hovered: false,
            pressed: false,
            focused: false,
        }
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        _palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) {
        if bounds.width < 8.0 || bounds.height < 8.0 {
            return;
        }
        let (fill, fg, border) = match self.variant {
            ButtonVariant::Primary => (
                if self.pressed {
                    ThemeColor::with_alpha(ColorToken::AccentPrimary, 0.85)
                } else {
                    ThemeColor::solid(ColorToken::AccentPrimary)
                },
                ColorToken::CloseTextHot,
                ColorToken::AccentPrimary,
            ),
            ButtonVariant::Danger => (
                ThemeColor::solid(ColorToken::AccentRed),
                ColorToken::CloseTextHot,
                ColorToken::AccentRed,
            ),
            ButtonVariant::Secondary => (
                if self.pressed {
                    ThemeColor::solid(ColorToken::CaptionButtonPressed)
                } else if self.hovered {
                    ThemeColor::solid(ColorToken::CaptionButtonHover)
                } else {
                    ThemeColor::solid(ColorToken::BackgroundCard)
                },
                ColorToken::TextPrimary,
                if self.focused {
                    ColorToken::AccentPrimary
                } else {
                    ColorToken::Border
                },
            ),
            ButtonVariant::Ghost => (
                if self.hovered {
                    ThemeColor::solid(ColorToken::CaptionButtonHover)
                } else {
                    ThemeColor::with_alpha(ColorToken::BackgroundMain, 0.0)
                },
                ColorToken::TextPrimary,
                ColorToken::BorderInactive,
            ),
        };

        if fill.alpha > 0.01 {
            draw_list.fill_rounded_rect(bounds, 6.0, fill);
        }
        if self.variant != ButtonVariant::Ghost || self.focused {
            draw_list.stroke_rounded_rect(bounds, 6.0, 1.0, border);
        }
        let text_col = if self.enabled {
            fg
        } else {
            ColorToken::CaptionMutedText
        };
        draw_list.draw_text(
            bounds.inset(8.0, 0.0),
            &self.label,
            TextDrawStyle::default()
                .with_size(12.5)
                .with_weight(600)
                .with_alignment(TextAlignment::Center),
            text_col,
        );
    }

    pub fn uia_node(&self, bounds: RectF) -> UiaNodeInfo {
        UiaNodeInfo {
            automation_id: self.id.clone(),
            name: self.label.clone(),
            control_type: UiaControlType::Button,
            bounds,
            is_enabled: self.enabled,
            is_keyboard_focusable: true,
            has_keyboard_focus: self.focused,
            value: None,
            toggle_state: None,
            is_selected: None,
            children: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Checkbox {
    pub id: String,
    pub label: String,
    pub checked: bool,
    pub enabled: bool,
    pub hovered: bool,
    pub focused: bool,
}

impl Checkbox {
    pub fn new(id: impl Into<String>, label: impl Into<String>, checked: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            checked,
            enabled: true,
            hovered: false,
            focused: false,
        }
    }

    pub fn toggle(&mut self) -> bool {
        if self.enabled {
            self.checked = !self.checked;
        }
        self.checked
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        _palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) {
        if bounds.width < 16.0 || bounds.height < 14.0 {
            return;
        }
        let box_size = 16.0f32.min(bounds.height - 2.0);
        let box_rect = RectF::new(
            bounds.x + 2.0,
            bounds.y + (bounds.height - box_size) * 0.5,
            box_size,
            box_size,
        );
        if self.checked {
            draw_list.fill_rounded_rect(box_rect, 4.0, ColorToken::AccentPrimary);
            let tick = [
                PointF::new(box_rect.x + box_size * 0.22, box_rect.y + box_size * 0.52),
                PointF::new(box_rect.x + box_size * 0.44, box_rect.y + box_size * 0.74),
                PointF::new(box_rect.x + box_size * 0.78, box_rect.y + box_size * 0.28),
            ];
            draw_list.draw_polyline(&tick, 1.8, ColorToken::CloseTextHot);
        } else {
            draw_list.fill_rounded_rect(box_rect, 4.0, ColorToken::BackgroundCard);
            draw_list.stroke_rounded_rect(
                box_rect,
                4.0,
                1.2,
                if self.focused {
                    ColorToken::AccentPrimary
                } else {
                    ColorToken::Border
                },
            );
        }

        let label_rect = RectF::from_ltrb(
            box_rect.right() + 8.0,
            bounds.y,
            bounds.right(),
            bounds.bottom(),
        );
        draw_list.draw_text(
            label_rect,
            &self.label,
            TextDrawStyle::default()
                .with_size(12.5)
                .with_alignment(TextAlignment::Leading),
            if self.enabled {
                ColorToken::TextPrimary
            } else {
                ColorToken::CaptionMutedText
            },
        );
    }

    pub fn uia_node(&self, bounds: RectF) -> UiaNodeInfo {
        UiaNodeInfo {
            automation_id: self.id.clone(),
            name: self.label.clone(),
            control_type: UiaControlType::CheckBox,
            bounds,
            is_enabled: self.enabled,
            is_keyboard_focusable: true,
            has_keyboard_focus: self.focused,
            value: None,
            toggle_state: Some(if self.checked {
                UiaToggleState::On
            } else {
                UiaToggleState::Off
            }),
            is_selected: None,
            children: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Dropdown {
    pub id: String,
    options: Vec<String>,
    selected_index: Option<usize>,
    pub open: bool,
    pub hovered_index: Option<usize>,
    pub enabled: bool,
    pub focused: bool,
}

impl Dropdown {
    pub fn new(id: impl Into<String>, options: Vec<String>) -> Self {
        let selected_index = if options.is_empty() { None } else { Some(0) };
        Self {
            id: id.into(),
            options,
            selected_index,
            open: false,
            hovered_index: None,
            enabled: true,
            focused: false,
        }
    }

    pub fn select(&mut self, index: Option<usize>) {
        self.selected_index = index.filter(|&i| i < self.options.len());
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected_index
    }

    pub fn selected_text(&self) -> Option<&str> {
        self.selected_index
            .and_then(|i| self.options.get(i))
            .map(String::as_str)
    }

    pub fn toggle_open(&mut self) {
        if self.enabled {
            self.open = !self.open;
        }
    }

    pub fn option_list_rect(&self, bounds: RectF) -> Option<RectF> {
        if !self.open || self.options.is_empty() {
            return None;
        }
        let item_h = 26.0;
        Some(RectF::new(
            bounds.x,
            bounds.bottom() + 2.0,
            bounds.width,
            (self.options.len() as f32) * item_h + 4.0,
        ))
    }

    /// Handles a left click at `(x, y)` for a dropdown positioned at `bounds`.
    /// Returns `(consumed, selection_changed)`.
    pub fn handle_click(&mut self, bounds: RectF, x: f32, y: f32) -> (bool, bool) {
        if !self.enabled {
            return (false, false);
        }
        if let Some(list_rect) = self.option_list_rect(bounds)
            && list_rect.contains(x, y)
        {
            let rel_y = (y - (list_rect.y + 2.0)).max(0.0);
            let idx = (rel_y / 26.0).floor() as usize;
            let changed = idx < self.options.len() && self.selected_index != Some(idx);
            if idx < self.options.len() {
                self.select(Some(idx));
            }
            self.open = false;
            return (true, changed);
        }
        if bounds.contains(x, y) {
            self.toggle_open();
            return (true, false);
        }
        if self.open {
            self.open = false;
            return (false, false);
        }
        (false, false)
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        _palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) {
        if bounds.width < 16.0 || bounds.height < 14.0 {
            return;
        }
        draw_list.fill_rounded_rect(bounds, 6.0, ColorToken::BackgroundCard);
        draw_list.stroke_rounded_rect(
            bounds,
            6.0,
            if self.focused || self.open { 1.5 } else { 1.0 },
            if self.focused || self.open {
                ColorToken::AccentPrimary
            } else {
                ColorToken::Border
            },
        );
        let text_rect = RectF::from_ltrb(
            bounds.x + 8.0,
            bounds.y,
            (bounds.right() - 24.0).max(bounds.x + 12.0),
            bounds.bottom(),
        );
        draw_list.draw_text(
            text_rect,
            self.selected_text().unwrap_or(""),
            TextDrawStyle::default()
                .with_size(12.0)
                .with_alignment(TextAlignment::Leading),
            ColorToken::TextPrimary,
        );

        let cx = bounds.right() - 12.0;
        let cy = bounds.y + bounds.height * 0.5;
        let chev = [
            PointF::new(cx - 4.0, cy - 2.0),
            PointF::new(cx, cy + 2.5),
            PointF::new(cx + 4.0, cy - 2.0),
        ];
        draw_list.draw_polyline(&chev, 1.5, ColorToken::TextSecondary);

        if self.open && !self.options.is_empty() {
            let item_h = 26.0;
            let list_rect = RectF::new(
                bounds.x,
                bounds.bottom() + 2.0,
                bounds.width,
                (self.options.len() as f32) * item_h + 4.0,
            );
            draw_list.fill_rounded_rect(list_rect, 6.0, ColorToken::BackgroundCard);
            draw_list.stroke_rounded_rect(list_rect, 6.0, 1.0, ColorToken::Border);
            for (idx, opt) in self.options.iter().enumerate() {
                let row_rect = RectF::new(
                    list_rect.x + 2.0,
                    list_rect.y + 2.0 + (idx as f32) * item_h,
                    list_rect.width - 4.0,
                    item_h,
                );
                if self.hovered_index == Some(idx) || self.selected_index == Some(idx) {
                    draw_list.fill_rounded_rect(row_rect, 4.0, ColorToken::CaptionButtonHover);
                }
                draw_list.draw_text(
                    row_rect.inset(8.0, 0.0),
                    opt,
                    TextDrawStyle::default()
                        .with_size(12.0)
                        .with_alignment(TextAlignment::Leading),
                    ColorToken::TextPrimary,
                );
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct Slider {
    pub id: String,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    value: f64,
    pub enabled: bool,
    pub focused: bool,
}

impl Slider {
    pub fn new(id: impl Into<String>, min: f64, max: f64, step: f64, value: f64) -> Self {
        let mut s = Self {
            id: id.into(),
            min,
            max: max.max(min + f64::EPSILON),
            step: step.max(0.0),
            value: min,
            enabled: true,
            focused: false,
        };
        s.set_value(value);
        s
    }

    #[inline]
    pub fn value(&self) -> f64 {
        self.value
    }

    pub fn set_value(&mut self, raw: f64) -> f64 {
        let clamped = if raw.is_finite() {
            raw.clamp(self.min, self.max)
        } else {
            self.min
        };
        self.value = if self.step > 0.0 {
            let steps = ((clamped - self.min) / self.step).round();
            (self.min + steps * self.step).clamp(self.min, self.max)
        } else {
            clamped
        };
        self.value
    }

    pub fn set_from_x(&mut self, bounds: RectF, x: f32) -> f64 {
        let track = bounds.inset(8.0, 0.0);
        if track.width <= 0.0 {
            return self.value;
        }
        let frac = ((x - track.x) / track.width).clamp(0.0, 1.0) as f64;
        self.set_value(self.min + frac * (self.max - self.min))
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        _palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) {
        if bounds.width < 16.0 || bounds.height < 12.0 {
            return;
        }
        let track = RectF::new(
            bounds.x + 8.0,
            bounds.y + (bounds.height - 4.0) * 0.5,
            (bounds.width - 16.0).max(4.0),
            4.0,
        );
        draw_list.fill_rounded_rect(track, 2.0, ColorToken::Border);
        let frac = ((self.value - self.min) / (self.max - self.min)).clamp(0.0, 1.0) as f32;
        let fill_w = track.width * frac;
        if fill_w > 0.0 {
            draw_list.fill_rounded_rect(
                RectF::new(track.x, track.y, fill_w, track.height),
                2.0,
                ColorToken::AccentPrimary,
            );
        }
        let thumb_x = track.x + fill_w - 6.0;
        let thumb_y = bounds.y + (bounds.height - 12.0) * 0.5;
        draw_list.fill_rounded_rect(
            RectF::new(thumb_x, thumb_y, 12.0, 12.0),
            6.0,
            if self.focused {
                ColorToken::AccentCyan
            } else {
                ColorToken::TextPrimary
            },
        );
    }
}

/// Modal dialog frame laid out via `taffy` (header, body content area, footer action row).
#[derive(Debug)]
pub struct ModalDialogFrame {
    pub title: String,
    pub buttons: Vec<Button>,
}

impl ModalDialogFrame {
    pub fn new(title: impl Into<String>, buttons: Vec<Button>) -> Self {
        Self {
            title: title.into(),
            buttons,
        }
    }

    /// Computes exact `(header_rect, content_rect, footer_rect, button_rects)` via `taffy`.
    pub fn layout_rects(
        &self,
        bounds: RectF,
        scale: f32,
    ) -> MhsResult<(RectF, RectF, RectF, Vec<RectF>)> {
        let mut engine = TaffyLayoutEngine::new();
        let header = engine.new_leaf(Style {
            size: taffy::Size {
                width: Dimension::Percent(1.0),
                height: Dimension::Length(40.0),
            },
            flex_shrink: 0.0,
            ..Default::default()
        })?;
        let content = engine.new_leaf(Style {
            flex_grow: 1.0,
            ..Default::default()
        })?;

        let mut btn_nodes = Vec::with_capacity(self.buttons.len());
        for _ in &self.buttons {
            btn_nodes.push(engine.new_leaf(Style {
                size: taffy::Size {
                    width: Dimension::Length(110.0),
                    height: Dimension::Length(32.0),
                },
                flex_shrink: 0.0,
                ..Default::default()
            })?);
        }

        let footer = engine.new_with_children(
            Style {
                flex_direction: FlexDirection::Row,
                justify_content: Some(JustifyContent::FlexEnd),
                align_items: Some(AlignItems::Center),
                gap: taffy::Size {
                    width: LengthPercentage::Length(8.0),
                    height: LengthPercentage::Length(0.0),
                },
                padding: taffy::Rect {
                    left: LengthPercentage::Length(14.0),
                    right: LengthPercentage::Length(14.0),
                    top: LengthPercentage::Length(6.0),
                    bottom: LengthPercentage::Length(10.0),
                },
                size: taffy::Size {
                    width: Dimension::Percent(1.0),
                    height: Dimension::Length(48.0),
                },
                flex_shrink: 0.0,
                ..Default::default()
            },
            &btn_nodes,
        )?;

        let root = engine.new_with_children(
            Style {
                flex_direction: FlexDirection::Column,
                size: taffy::Size {
                    width: Dimension::Length(bounds.width),
                    height: Dimension::Length(bounds.height),
                },
                ..Default::default()
            },
            &[header, content, footer],
        )?;

        engine.compute_layout(root, bounds.width, bounds.height)?;
        let header_rect = engine.node_rect_at(header, bounds.x, bounds.y, scale)?;
        let content_rect = engine.node_rect_at(content, bounds.x, bounds.y, scale)?;
        let footer_rect = engine.node_rect_at(footer, bounds.x, bounds.y, scale)?;

        let mut btn_rects = Vec::with_capacity(self.buttons.len());
        engine.collect_child_rects(footer, bounds.x, bounds.y, scale, &mut btn_rects)?;
        Ok((header_rect, content_rect, footer_rect, btn_rects))
    }

    pub fn hit_test_button(&self, bounds: RectF, scale: f32, x: f32, y: f32) -> Option<&str> {
        let (_, _, _, btn_rects) = self.layout_rects(bounds, scale).ok()?;
        for (btn, rect) in self.buttons.iter().zip(btn_rects) {
            if btn.enabled && rect.contains(x, y) {
                return Some(btn.id.as_str());
            }
        }
        None
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<(RectF, RectF)> {
        let (header_rect, content_rect, footer_rect, btn_rects) =
            self.layout_rects(bounds, palette.scale_factor())?;

        draw_list.fill_rounded_rect(bounds, 10.0, ColorToken::BackgroundMain);
        draw_list.stroke_rounded_rect(bounds, 10.0, 1.0, ColorToken::Border);
        draw_list.draw_text(
            header_rect.inset(14.0, 0.0),
            &self.title,
            TextDrawStyle::default()
                .with_size(14.0)
                .with_weight(700)
                .with_alignment(TextAlignment::Leading),
            ColorToken::TextPrimary,
        );
        draw_list.draw_line(
            PointF::new(bounds.x, header_rect.bottom()),
            PointF::new(bounds.right(), header_rect.bottom()),
            1.0,
            ColorToken::Border,
        );
        draw_list.draw_line(
            PointF::new(bounds.x, footer_rect.y),
            PointF::new(bounds.right(), footer_rect.y),
            1.0,
            ColorToken::Border,
        );

        for (btn, rect) in self.buttons.iter().zip(btn_rects) {
            btn.build_draw_list(rect, palette, draw_list);
        }

        Ok((content_rect, footer_rect))
    }
}

#[inline]
fn sanitize_single_line(raw: &str) -> String {
    raw.chars()
        .filter(|&c| c != '\0' && c != '\r' && c != '\n' && !c.is_control())
        .collect()
}

#[inline]
fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut c = idx.min(s.len());
    while c > 0 && !s.is_char_boundary(c) {
        c -= 1;
    }
    c
}

#[inline]
fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let mut c = clamp_char_boundary(s, idx);
    if c == 0 {
        return 0;
    }
    c -= 1;
    while c > 0 && !s.is_char_boundary(c) {
        c -= 1;
    }
    c
}

#[inline]
fn next_char_boundary(s: &str, idx: usize) -> usize {
    let mut c = clamp_char_boundary(s, idx);
    if c >= s.len() {
        return s.len();
    }
    c += 1;
    while c < s.len() && !s.is_char_boundary(c) {
        c += 1;
    }
    c
}
