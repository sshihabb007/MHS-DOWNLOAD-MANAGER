use std::path::{Path, PathBuf};

use mhs_app::{
    AddDownloadRequest, DownloadRowView, EngineCommand, normalize_safe_capture_save_directory,
};
use mhs_core::error::MhsResult;
use mhs_core::models::{AppConfig, CategoryRule, DownloadStatus};

use crate::font_cache::TextAlignment;
use crate::theme_runtime::{ColorToken, ThemePaletteRuntime};
use crate::widgets::{
    Button, ButtonVariant, Checkbox, DrawList, Dropdown, ModalDialogFrame, RectF, TextDrawStyle,
    TextInput,
};

use super::{
    draw_field_label, draw_validation_banner, validate_download_url, validate_http_only_url,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddDownloadMode {
    AddUrl,
    EditDownload { id: String },
    FileInfoCapture,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DuplicateCheckResult {
    None,
    DuplicateActive {
        existing_id: String,
        file_name: String,
    },
    DuplicateCompleted {
        existing_id: String,
        file_name: String,
    },
    FileExistsOnDisk {
        full_path: PathBuf,
    },
}

#[derive(Debug, Clone)]
pub struct AddDownloadDialog {
    pub mode: AddDownloadMode,
    pub url_input: TextInput,
    pub referer_input: TextInput,
    pub save_dir_input: TextInput,
    pub file_name_input: TextInput,
    pub description_input: TextInput,
    pub expected_checksum_input: TextInput,
    pub deferred_rename_input: TextInput,
    pub user_agent_input: TextInput,
    pub cookies_input: TextInput,
    pub proxy_override_input: TextInput,
    pub category_dropdown: Dropdown,
    pub queue_dropdown: Dropdown,
    pub max_connections: i32,
    pub use_auth: Checkbox,
    pub auth_user_input: TextInput,
    pub auth_pass_input: TextInput,
    pub scheduler_queued: Checkbox,
    pub incognito: Checkbox,
    pub auto_extract: Checkbox,
    pub bypass_debrid: Checkbox,
    pub remember_category_folder: Checkbox,
    pub validation_error: Option<String>,
    pub duplicate_notice: Option<String>,
    category_names: Vec<String>,
    queue_names: Vec<String>,
}

impl AddDownloadDialog {
    pub fn new_add(cfg: &AppConfig, initial_url: Option<&str>, downloads_root: &Path) -> Self {
        let categories = effective_categories(cfg, downloads_root);
        let category_names: Vec<String> = categories.iter().map(|c| c.name.clone()).collect();
        let queue_names = effective_queue_names(cfg);

        let mut url_input =
            TextInput::new("add_url").with_placeholder("https://example.com/file.zip");
        if let Some(u) = initial_url {
            url_input.set_text(u);
        }

        let mut file_name_input = TextInput::new("add_filename").with_placeholder("download.bin");
        let inferred_name = initial_url
            .map(infer_filename_from_url)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "download.bin".to_string());
        file_name_input.set_text(&inferred_name);

        let default_dir_str = downloads_root.to_string_lossy().into_owned();
        let mut save_dir_input =
            TextInput::new("add_savedir").with_placeholder(default_dir_str.as_str());
        save_dir_input.set_text(default_dir_str);

        let mut user_agent_input = TextInput::new("add_ua");
        user_agent_input.set_text(&cfg.default_user_agent);

        let mut dlg = Self {
            mode: AddDownloadMode::AddUrl,
            url_input,
            referer_input: TextInput::new("add_referer")
                .with_placeholder("Optional HTTP Referer URL"),
            save_dir_input,
            file_name_input,
            description_input: TextInput::new("add_desc").with_placeholder("Description / Notes"),
            expected_checksum_input: TextInput::new("add_checksum")
                .with_placeholder("Optional sha256:... / md5:..."),
            deferred_rename_input: TextInput::new("add_rename")
                .with_placeholder("Optional rename after completion"),
            user_agent_input,
            cookies_input: TextInput::new("add_cookies").with_placeholder("Optional Cookie header"),
            proxy_override_input: TextInput::new("add_proxy")
                .with_placeholder("Optional proxy override host:port"),
            category_dropdown: Dropdown::new("add_category", category_names.clone()),
            queue_dropdown: Dropdown::new("add_queue", queue_names.clone()),
            max_connections: cfg
                .default_max_connections
                .clamp(1, cfg.max_allowed_connections_cap()),
            use_auth: Checkbox::new("add_use_auth", "Use HTTP Basic Auth", false),
            auth_user_input: TextInput::new("add_auth_user").with_placeholder("Username"),
            auth_pass_input: TextInput::new("add_auth_pass")
                .with_password_mode(true)
                .with_placeholder("Password"),
            scheduler_queued: Checkbox::new(
                "add_queued",
                "Add to Scheduler Queue (start later)",
                false,
            ),
            incognito: Checkbox::new(
                "add_incognito",
                "Private / Incognito (strip cookies & history)",
                cfg.keep_private_downloads,
            ),
            auto_extract: Checkbox::new(
                "add_auto_extract",
                "Auto-extract archive on completion",
                cfg.auto_extract_archives,
            ),
            bypass_debrid: Checkbox::new("add_bypass_debrid", "Bypass Debrid resolver", false),
            remember_category_folder: Checkbox::new(
                "add_remember_cat",
                "Remember folder for category",
                true,
            ),
            validation_error: None,
            duplicate_notice: None,
            category_names,
            queue_names,
        };
        dlg.auto_match_category_and_path(cfg, downloads_root);
        dlg
    }

    pub fn new_edit(item: &DownloadRowView, cfg: &AppConfig) -> Self {
        let base_dir = PathBuf::from(&item.save_directory);
        let mut dlg = Self::new_add(cfg, Some(&item.url), &base_dir);
        dlg.mode = AddDownloadMode::EditDownload {
            id: item.id.clone(),
        };
        dlg.file_name_input.set_text(&item.file_name);
        dlg.save_dir_input.set_text(&item.save_directory);
        dlg.expected_checksum_input
            .set_text(&item.expected_checksum);
        dlg.max_connections = item
            .max_connections
            .clamp(1, cfg.max_allowed_connections_cap());
        dlg.incognito.checked = item.is_private;
        if let Some(cat_idx) = dlg
            .category_names
            .iter()
            .position(|c| c.eq_ignore_ascii_case(&item.category_name))
        {
            dlg.category_dropdown.select(Some(cat_idx));
        }
        if let Some(q_idx) = dlg
            .queue_names
            .iter()
            .position(|q| q.eq_ignore_ascii_case(&item.queue_name))
        {
            dlg.queue_dropdown.select(Some(q_idx));
        }
        dlg
    }

    pub fn selected_category(&self) -> &str {
        self.category_dropdown.selected_text().unwrap_or("General")
    }

    pub fn selected_queue(&self) -> Option<&str> {
        let sel = self.queue_dropdown.selected_text()?;
        if sel == "(Direct)" || sel.trim().is_empty() {
            None
        } else {
            Some(sel)
        }
    }

    pub fn auto_match_category_and_path(&mut self, cfg: &AppConfig, base_dir: &Path) {
        let categories = effective_categories(cfg, base_dir);
        let url_name = infer_filename_from_url(self.url_input.text());
        if !url_name.is_empty()
            && (self.file_name_input.text().is_empty()
                || self.file_name_input.text() == "download.bin")
        {
            self.file_name_input.set_text(&url_name);
        }

        let probe_name = if self
            .url_input
            .text()
            .trim()
            .to_ascii_lowercase()
            .starts_with("magnet:?")
        {
            "download.torrent"
        } else {
            self.file_name_input.text()
        };
        let ext = Path::new(probe_name)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");

        let matched = categories
            .iter()
            .find(|c| c.matches_extension(ext))
            .or_else(|| categories.first())
            .cloned();

        if let Some(rule) = matched {
            if let Some(idx) = self
                .category_names
                .iter()
                .position(|n| n.eq_ignore_ascii_case(&rule.name))
            {
                self.category_dropdown.select(Some(idx));
            }
            self.remember_category_folder.checked = rule.remember_last_save_path;
            let raw_folder = rule.default_folder.trim();
            if !raw_folder.is_empty() {
                let normalized = normalize_safe_capture_save_directory(raw_folder, base_dir)
                    .unwrap_or_else(|| raw_folder.to_string());
                self.save_dir_input.set_text(&normalized);
            }
        }
    }

    pub fn check_duplicate(&mut self, items: &[DownloadRowView]) -> DuplicateCheckResult {
        let needle = self.url_input.text().trim();
        if let Some(existing) = items
            .iter()
            .find(|it| !needle.is_empty() && it.url.trim().eq_ignore_ascii_case(needle))
        {
            let res = if existing.status == DownloadStatus::Completed {
                DuplicateCheckResult::DuplicateCompleted {
                    existing_id: existing.id.clone(),
                    file_name: existing.file_name.clone(),
                }
            } else {
                DuplicateCheckResult::DuplicateActive {
                    existing_id: existing.id.clone(),
                    file_name: existing.file_name.clone(),
                }
            };
            self.duplicate_notice = Some(format!("Duplicate URL matches {}", existing.file_name));
            return res;
        }

        let dir = self.save_dir_input.text().trim();
        let file = self.file_name_input.text().trim();
        if !dir.is_empty() && !file.is_empty() {
            let full = Path::new(dir).join(file);
            if full.exists() {
                self.duplicate_notice = Some(format!("File already exists: {}", full.display()));
                return DuplicateCheckResult::FileExistsOnDisk { full_path: full };
            }
        }
        self.duplicate_notice = None;
        DuplicateCheckResult::None
    }

    pub fn validate(&mut self, cfg: &AppConfig) -> Result<(), String> {
        if let Err(err) = validate_download_url(self.url_input.text()) {
            self.validation_error = Some(err.clone());
            return Err(err);
        }
        let referer = self.referer_input.text().trim();
        if !referer.is_empty()
            && let Err(err) = validate_http_only_url(referer)
        {
            self.validation_error = Some(format!("Referer: {err}"));
            return Err(err);
        }
        let cap = cfg.max_allowed_connections_cap();
        if self.max_connections < 1 || self.max_connections > cap {
            let msg = format!("Max connections must be in 1..={cap}");
            self.validation_error = Some(msg.clone());
            return Err(msg);
        }
        let proxy_ov = self.proxy_override_input.text().trim();
        if !proxy_ov.is_empty() && !proxy_ov.contains(':') {
            let msg = "Proxy override must be host:port".to_string();
            self.validation_error = Some(msg.clone());
            return Err(msg);
        }
        self.validation_error = None;
        Ok(())
    }

    pub fn to_engine_command(
        &mut self,
        start_immediately: bool,
        cfg: &AppConfig,
        base_dir: &Path,
    ) -> Result<EngineCommand, String> {
        self.validate(cfg)?;
        let validated_url = validate_download_url(self.url_input.text())?;
        let raw_dir = self.save_dir_input.text().trim();
        let safe_dir = if raw_dir.is_empty() {
            None
        } else {
            normalize_safe_capture_save_directory(raw_dir, base_dir)
                .or_else(|| Some(raw_dir.to_string()))
        };

        let file_name = non_empty_trimmed(self.file_name_input.text());
        let referer = non_empty_trimmed(self.referer_input.text());
        let ua = non_empty_trimmed(self.user_agent_input.text());
        let cookies = if self.incognito.checked {
            None
        } else {
            non_empty_trimmed(self.cookies_input.text())
        };
        let expected_checksum = non_empty_trimmed(self.expected_checksum_input.text());
        let deferred_rename = non_empty_trimmed(self.deferred_rename_input.text());
        let auth_user = if self.use_auth.checked {
            non_empty_trimmed(self.auth_user_input.text())
        } else {
            None
        };
        let auth_password = if self.use_auth.checked {
            non_empty_trimmed(self.auth_pass_input.text())
        } else {
            None
        };

        let queue = if let Some(q) = self.selected_queue() {
            Some(q.to_string())
        } else if self.scheduler_queued.checked || !start_immediately {
            Some("Main Download Queue".to_string())
        } else {
            None
        };

        Ok(EngineCommand::add_download(AddDownloadRequest {
            url: validated_url,
            file_name,
            save_directory: safe_dir,
            category: Some(self.selected_category().to_string()),
            queue,
            referer,
            cookies,
            user_agent: ua,
            omit_cookies: self.incognito.checked,
            expected_checksum,
            deferred_rename,
            incognito: self.incognito.checked,
            start_immediately: start_immediately && !self.scheduler_queued.checked,
            auto_extract: Some(self.auto_extract.checked),
            auth_user,
            auth_password,
            max_connections: Some(self.max_connections),
            ..Default::default()
        }))
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let title = match &self.mode {
            AddDownloadMode::AddUrl => "Add New Download",
            AddDownloadMode::EditDownload { .. } => "Edit Download Info",
            AddDownloadMode::FileInfoCapture => "Download File Info",
        };
        let frame = ModalDialogFrame::new(
            title,
            vec![
                Button::new("add_queue", "Add to Queue", ButtonVariant::Secondary),
                Button::new("add_start", "Start Download", ButtonVariant::Primary),
                Button::new("add_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 142.0;
        let w_val = (content.width - 156.0).max(160.0);
        let mut y = content.y + 12.0;

        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 122.0, 26.0),
            "Address (URL):",
        );
        self.url_input
            .build_draw_list(RectF::new(x_val, y, w_val, 26.0), palette, draw_list);
        y += 34.0;

        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 122.0, 26.0),
            "Save Directory:",
        );
        self.save_dir_input
            .build_draw_list(RectF::new(x_val, y, w_val, 26.0), palette, draw_list);
        y += 34.0;

        draw_field_label(draw_list, RectF::new(x_lbl, y, 122.0, 26.0), "File Name:");
        self.file_name_input
            .build_draw_list(RectF::new(x_val, y, w_val, 26.0), palette, draw_list);
        y += 34.0;

        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 122.0, 26.0),
            "Category / Queue:",
        );
        let half_w = ((w_val - 8.0) * 0.5).max(80.0);
        self.category_dropdown.build_draw_list(
            RectF::new(x_val, y, half_w, 26.0),
            palette,
            draw_list,
        );
        self.queue_dropdown.build_draw_list(
            RectF::new(x_val + half_w + 8.0, y, half_w, 26.0),
            palette,
            draw_list,
        );
        y += 34.0;

        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 122.0, 26.0),
            "Referer / Proxy:",
        );
        self.referer_input
            .build_draw_list(RectF::new(x_val, y, half_w, 26.0), palette, draw_list);
        self.proxy_override_input.build_draw_list(
            RectF::new(x_val + half_w + 8.0, y, half_w, 26.0),
            palette,
            draw_list,
        );
        y += 34.0;

        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 122.0, 26.0),
            "Expected Hash:",
        );
        self.expected_checksum_input.build_draw_list(
            RectF::new(x_val, y, w_val, 26.0),
            palette,
            draw_list,
        );
        y += 32.0;

        self.use_auth
            .build_draw_list(RectF::new(x_lbl, y, 180.0, 22.0), palette, draw_list);
        draw_list.draw_text(
            RectF::new(x_lbl + 190.0, y, 220.0, 22.0),
            &format!("Max Connections: {}", self.max_connections),
            TextDrawStyle::default()
                .with_size(12.0)
                .with_alignment(TextAlignment::Leading),
            ColorToken::TextSecondary,
        );
        y += 26.0;

        if self.use_auth.checked {
            self.auth_user_input.build_draw_list(
                RectF::new(x_val, y, half_w, 24.0),
                palette,
                draw_list,
            );
            self.auth_pass_input.build_draw_list(
                RectF::new(x_val + half_w + 8.0, y, half_w, 24.0),
                palette,
                draw_list,
            );
            y += 30.0;
        }

        self.scheduler_queued.build_draw_list(
            RectF::new(x_lbl, y, 260.0, 22.0),
            palette,
            draw_list,
        );
        self.incognito.build_draw_list(
            RectF::new(x_lbl + 270.0, y, 270.0, 22.0),
            palette,
            draw_list,
        );
        y += 26.0;

        self.auto_extract
            .build_draw_list(RectF::new(x_lbl, y, 260.0, 22.0), palette, draw_list);
        self.bypass_debrid.build_draw_list(
            RectF::new(x_lbl + 270.0, y, 270.0, 22.0),
            palette,
            draw_list,
        );

        if let Some(ref msg) = self.validation_error {
            draw_validation_banner(
                draw_list,
                RectF::new(x_lbl, content.bottom() - 28.0, content.width - 28.0, 22.0),
                msg,
                true,
            );
        } else if let Some(ref dup) = self.duplicate_notice {
            draw_validation_banner(
                draw_list,
                RectF::new(x_lbl, content.bottom() - 28.0, content.width - 28.0, 22.0),
                dup,
                false,
            );
        }

        Ok(())
    }
}

fn effective_categories(cfg: &AppConfig, downloads_root: &Path) -> Vec<CategoryRule> {
    if cfg.categories.is_empty() {
        AppConfig::default_categories(downloads_root)
    } else {
        cfg.categories.clone()
    }
}

fn effective_queue_names(cfg: &AppConfig) -> Vec<String> {
    let mut names = vec!["(Direct)".to_string()];
    let queues = if cfg.queues.is_empty() {
        AppConfig::default_queues()
    } else {
        cfg.queues.clone()
    };
    for q in queues {
        if !names.iter().any(|n| n.eq_ignore_ascii_case(&q.queue_name)) {
            names.push(q.queue_name);
        }
    }
    names
}

fn infer_filename_from_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(parsed) = url::Url::parse(trimmed)
        && let Some(seg) = parsed.path_segments().and_then(|mut s| s.next_back())
        && !seg.is_empty()
    {
        return seg.to_string();
    }
    String::new()
}

fn non_empty_trimmed(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.is_empty() {
        None
    } else {
        Some(s.to_string())
    }
}
