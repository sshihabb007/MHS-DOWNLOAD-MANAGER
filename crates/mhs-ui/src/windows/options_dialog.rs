use std::path::{Path, PathBuf};

use mhs_app::EngineCommand;
use mhs_core::error::MhsResult;
use mhs_core::models::{
    AppConfig, CategoryRule, DebridAccount, HostConnectionLimit, SiteLoginCredential,
};
use mhs_core::secret::SecretString;
use mhs_storage::{
    MIN_PRIMARY_CONTRAST_RATIO, MIN_SECONDARY_CONTRAST_RATIO, RgbColor, ThemePreset, ThemeRegistry,
    validate_wcag_contrast,
};

use crate::theme_runtime::{
    ColorToken, MAX_UI_SCALE_PERCENT, MIN_UI_SCALE_PERCENT, ThemePaletteRuntime,
};
use crate::widgets::{
    Button, ButtonVariant, Checkbox, DrawList, Dropdown, ModalDialogFrame, RectF, TabItem,
    TabStrip, TextDrawStyle, TextInput,
};

use super::{
    draw_field_label, draw_kv_row, draw_validation_banner, validate_http_only_url, validate_port,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum OptionsTab {
    General = 0,
    Connection = 1,
    SaveToCategories = 2,
    ProxyVpn = 3,
    DnsPrivacy = 4,
    SiteLogins = 5,
    BrowserIntegration = 6,
    BitTorrent = 7,
    MediaDebrid = 8,
    AppearanceThemes = 9,
    AdvancedAutomation = 10,
}

impl OptionsTab {
    pub const ALL: [Self; 11] = [
        Self::General,
        Self::Connection,
        Self::SaveToCategories,
        Self::ProxyVpn,
        Self::DnsPrivacy,
        Self::SiteLogins,
        Self::BrowserIntegration,
        Self::BitTorrent,
        Self::MediaDebrid,
        Self::AppearanceThemes,
        Self::AdvancedAutomation,
    ];

    pub const fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Connection => "Connection",
            Self::SaveToCategories => "Save To / Categories",
            Self::ProxyVpn => "Proxy / VPN",
            Self::DnsPrivacy => "DNS & Privacy",
            Self::SiteLogins => "Site Logins",
            Self::BrowserIntegration => "Browser Integration",
            Self::BitTorrent => "BitTorrent",
            Self::MediaDebrid => "Media & Debrid",
            Self::AppearanceThemes => "Appearance & Themes",
            Self::AdvancedAutomation => "Advanced & Automation",
        }
    }

    pub const fn id(self) -> &'static str {
        match self {
            Self::General => "opt_general",
            Self::Connection => "opt_connection",
            Self::SaveToCategories => "opt_save_categories",
            Self::ProxyVpn => "opt_proxy_vpn",
            Self::DnsPrivacy => "opt_dns_privacy",
            Self::SiteLogins => "opt_site_logins",
            Self::BrowserIntegration => "opt_browser",
            Self::BitTorrent => "opt_bittorrent",
            Self::MediaDebrid => "opt_media_debrid",
            Self::AppearanceThemes => "opt_appearance",
            Self::AdvancedAutomation => "opt_advanced",
        }
    }

    pub fn from_index(idx: usize) -> Self {
        Self::ALL.get(idx).copied().unwrap_or(Self::General)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OptionsSubModalKind {
    SiteLogin,
    CategoryEditor,
    ProxyBypass,
    FileTypesExclusions,
    DebridAccount,
    BrowserIntegration,
    CustomThemeWcag,
}

#[derive(Debug, Clone, PartialEq)]
pub enum OptionsOutcome {
    Cancelled,
    Applied(Box<AppConfig>),
}

#[derive(Debug, Clone)]
pub struct SiteLoginModal {
    pub edit_index: Option<usize>,
    pub server_input: TextInput,
    pub user_input: TextInput,
    pub password_input: TextInput,
    pub error: Option<String>,
}

impl SiteLoginModal {
    pub fn new(existing: Option<(usize, &SiteLoginCredential)>) -> Self {
        let mut server_input = TextInput::new("login_srv").with_placeholder("example.com/members");
        let mut user_input = TextInput::new("login_user").with_placeholder("Username");
        let mut password_input = TextInput::new("login_pass")
            .with_password_mode(true)
            .with_placeholder("Password");
        let edit_index = existing.map(|(idx, cred)| {
            server_input.set_text(&cred.server_pattern);
            user_input.set_text(&cred.user_name);
            password_input.set_text(cred.password.expose());
            idx
        });
        Self {
            edit_index,
            server_input,
            user_input,
            password_input,
            error: None,
        }
    }

    pub fn apply_to_draft(&mut self, draft: &mut AppConfig) -> Result<(), String> {
        let server = self.server_input.text().trim().to_string();
        let user = self.user_input.text().trim().to_string();
        if server.is_empty() || user.is_empty() {
            let msg = "Server pattern and username are required".to_string();
            self.error = Some(msg.clone());
            return Err(msg);
        }
        let cred = SiteLoginCredential {
            server_pattern: server,
            user_name: user,
            password: SecretString::new_plain(self.password_input.text().to_string()),
            ..Default::default()
        };
        if let Some(idx) = self.edit_index
            && idx < draft.site_logins.len()
        {
            draft.site_logins[idx] = cred;
        } else {
            draft.site_logins.push(cred);
        }
        self.error = None;
        Ok(())
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            if self.edit_index.is_some() {
                "Edit Site Login"
            } else {
                "Add Site Login"
            },
            vec![
                Button::new("login_ok", "Save", ButtonVariant::Primary),
                Button::new("login_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;
        let mut y = content.y + 14.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 132.0;
        let w = (content.width - 146.0).max(140.0);

        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 112.0, 24.0),
            "Server Pattern:",
        );
        self.server_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        y += 32.0;
        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Username:");
        self.user_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        y += 32.0;
        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Password:");
        self.password_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        if let Some(ref e) = self.error {
            draw_validation_banner(
                draw_list,
                RectF::new(x_lbl, content.bottom() - 26.0, content.width - 28.0, 22.0),
                e,
                true,
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct CategoryEditorModal {
    pub edit_index: Option<usize>,
    pub name_input: TextInput,
    pub extensions_input: TextInput,
    pub folder_input: TextInput,
    pub remember_last_path: Checkbox,
    pub error: Option<String>,
}

impl CategoryEditorModal {
    pub fn new(existing: Option<(usize, &CategoryRule)>, default_root: &Path) -> Self {
        let mut name_input = TextInput::new("cat_name").with_placeholder("Category name");
        let mut extensions_input = TextInput::new("cat_exts").with_placeholder("iso img bin");
        let default_root_str = default_root.to_string_lossy().into_owned();
        let mut folder_input =
            TextInput::new("cat_folder").with_placeholder(default_root_str.as_str());
        let mut remember = true;
        let edit_index = existing.map(|(idx, rule)| {
            name_input.set_text(&rule.name);
            extensions_input.set_text(&rule.extensions_space_separated);
            folder_input.set_text(&rule.default_folder);
            remember = rule.remember_last_save_path;
            idx
        });
        if edit_index.is_none() {
            folder_input.set_text(default_root.join("Custom").to_string_lossy().into_owned());
        }
        Self {
            edit_index,
            name_input,
            extensions_input,
            folder_input,
            remember_last_path: Checkbox::new(
                "cat_remember",
                "Remember last save path for this category",
                remember,
            ),
            error: None,
        }
    }

    pub fn apply_to_draft(&mut self, draft: &mut AppConfig) -> Result<(), String> {
        let name = self.name_input.text().trim().to_string();
        if name.is_empty() {
            let msg = "Category name is required".to_string();
            self.error = Some(msg.clone());
            return Err(msg);
        }
        let rule = CategoryRule {
            name,
            extensions_space_separated: self.extensions_input.text().trim().to_string(),
            default_folder: self.folder_input.text().trim().to_string(),
            remember_last_save_path: self.remember_last_path.checked,
            ..Default::default()
        };
        if let Some(idx) = self.edit_index
            && idx < draft.categories.len()
        {
            draft.categories[idx] = rule;
        } else {
            draft.categories.push(rule);
        }
        self.error = None;
        Ok(())
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            if self.edit_index.is_some() {
                "Edit Category"
            } else {
                "New Category"
            },
            vec![
                Button::new("cat_ok", "OK", ButtonVariant::Primary),
                Button::new("cat_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;
        let mut y = content.y + 14.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 132.0;
        let w = (content.width - 146.0).max(140.0);

        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Name:");
        self.name_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        y += 32.0;
        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Extensions:");
        self.extensions_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        y += 32.0;
        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 112.0, 24.0),
            "Default Folder:",
        );
        self.folder_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        y += 32.0;
        self.remember_last_path.build_draw_list(
            RectF::new(x_lbl, y, content.width - 28.0, 22.0),
            palette,
            draw_list,
        );
        if let Some(ref e) = self.error {
            draw_validation_banner(
                draw_list,
                RectF::new(x_lbl, content.bottom() - 26.0, content.width - 28.0, 22.0),
                e,
                true,
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct ProxyBypassModal {
    pub pac_script_input: TextInput,
    pub excluded_sites_input: TextInput,
    pub host_limits: Vec<HostConnectionLimit>,
    pub new_host_input: TextInput,
    pub new_host_conns: i32,
    pub error: Option<String>,
}

impl ProxyBypassModal {
    pub fn new(cfg: &AppConfig) -> Self {
        let mut pac_script_input =
            TextInput::new("prx_pac").with_placeholder("https://corp/proxy.pac");
        pac_script_input.set_text(&cfg.pac_script_url);
        let mut excluded_sites_input =
            TextInput::new("prx_bypass").with_placeholder("localhost 127.0.0.1 *.local");
        excluded_sites_input.set_text(&cfg.excluded_sites_space_separated);
        Self {
            pac_script_input,
            excluded_sites_input,
            host_limits: cfg.host_connection_limits.clone(),
            new_host_input: TextInput::new("prx_host").with_placeholder("cdn.example.com"),
            new_host_conns: 8,
            error: None,
        }
    }

    pub fn add_host_limit(&mut self, host_pattern: &str, max_conns: i32) -> Result<(), String> {
        let pat = host_pattern.trim();
        if pat.is_empty() {
            return Err("Host pattern cannot be empty".to_string());
        }
        if !(1..=128).contains(&max_conns) {
            return Err("Per-host max connections must be in 1..=128".to_string());
        }
        self.host_limits.push(HostConnectionLimit {
            host_pattern: pat.to_string(),
            max_connections: max_conns,
            ..Default::default()
        });
        Ok(())
    }

    pub fn apply_to_draft(&mut self, draft: &mut AppConfig) -> Result<(), String> {
        let pac = self.pac_script_input.text().trim().to_string();
        if !pac.is_empty()
            && let Err(e) = validate_http_only_url(&pac)
        {
            self.error = Some(e.clone());
            return Err(e);
        }
        draft.pac_script_url = pac;
        draft.excluded_sites_space_separated = self.excluded_sites_input.text().trim().to_string();
        draft.host_connection_limits = self.host_limits.clone();
        self.error = None;
        Ok(())
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "Proxy Bypass & Per-Host Limits",
            vec![
                Button::new("prx_ok", "Apply", ButtonVariant::Primary),
                Button::new("prx_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;
        let mut y = content.y + 12.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 138.0;
        let w = (content.width - 152.0).max(140.0);

        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 118.0, 24.0),
            "PAC Script URL:",
        );
        self.pac_script_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        y += 32.0;
        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 118.0, 24.0),
            "Bypass Hosts:",
        );
        self.excluded_sites_input.build_draw_list(
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
        );
        y += 32.0;
        draw_kv_row(
            draw_list,
            x_lbl,
            y,
            content.width - 28.0,
            "Per-Host Rules:",
            &format!("{} configured", self.host_limits.len()),
        );
        if let Some(ref e) = self.error {
            draw_validation_banner(
                draw_list,
                RectF::new(x_lbl, content.bottom() - 26.0, content.width - 28.0, 22.0),
                e,
                true,
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct FileTypesExclusionsModal {
    pub extensions_input: TextInput,
    pub excluded_sites_input: TextInput,
    pub excluded_addresses_input: TextInput,
    pub capture_opened_files: Checkbox,
    pub capture_min_size_kb: i32,
}

impl FileTypesExclusionsModal {
    pub fn new(cfg: &AppConfig) -> Self {
        let mut extensions_input = TextInput::new("ft_exts");
        extensions_input.set_text(&cfg.auto_capture_extensions);
        let mut excluded_sites_input = TextInput::new("ft_excl_sites");
        excluded_sites_input.set_text(&cfg.excluded_sites_space_separated);
        let mut excluded_addresses_input = TextInput::new("ft_excl_addrs");
        excluded_addresses_input.set_text(&cfg.excluded_addresses_space_separated);
        Self {
            extensions_input,
            excluded_sites_input,
            excluded_addresses_input,
            capture_opened_files: Checkbox::new(
                "ft_cap_open",
                "Capture files even when opened inline by browser",
                cfg.capture_opened_files,
            ),
            capture_min_size_kb: cfg.capture_min_size_kb.max(0),
        }
    }

    pub fn apply_to_draft(&self, draft: &mut AppConfig) -> Result<(), String> {
        if self.capture_min_size_kb < 0 {
            return Err("Minimum capture size must be >= 0 KB".to_string());
        }
        draft.auto_capture_extensions = self.extensions_input.text().trim().to_string();
        draft.excluded_sites_space_separated = self.excluded_sites_input.text().trim().to_string();
        draft.excluded_addresses_space_separated =
            self.excluded_addresses_input.text().trim().to_string();
        draft.capture_opened_files = self.capture_opened_files.checked;
        draft.capture_min_size_kb = self.capture_min_size_kb;
        Ok(())
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "File Types & Capture Exclusions",
            vec![
                Button::new("ft_ok", "OK", ButtonVariant::Primary),
                Button::new("ft_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;
        let mut y = content.y + 12.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 146.0;
        let w = (content.width - 160.0).max(140.0);

        draw_field_label(draw_list, RectF::new(x_lbl, y, 126.0, 24.0), "Extensions:");
        self.extensions_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        y += 32.0;
        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 126.0, 24.0),
            "Excluded Sites:",
        );
        self.excluded_sites_input.build_draw_list(
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
        );
        y += 32.0;
        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 126.0, 24.0),
            "Excluded URLs:",
        );
        self.excluded_addresses_input.build_draw_list(
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
        );
        y += 32.0;
        self.capture_opened_files.build_draw_list(
            RectF::new(x_lbl, y, content.width - 28.0, 22.0),
            palette,
            draw_list,
        );
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct DebridAccountModal {
    pub provider_dropdown: Dropdown,
    pub enabled: Checkbox,
    pub username_input: TextInput,
    pub token_input: TextInput,
    pub status_label: String,
    pub error: Option<String>,
}

impl DebridAccountModal {
    pub fn new(provider: &str, existing: Option<&DebridAccount>) -> Self {
        let providers = [
            "Real-Debrid".to_string(),
            "AllDebrid".to_string(),
            "Premiumize".to_string(),
            "TorBox".to_string(),
            "Mega-Debrid".to_string(),
        ];
        let mut dropdown = Dropdown::new("deb_provider", providers.to_vec());
        if let Some(idx) = providers
            .iter()
            .position(|p| p.eq_ignore_ascii_case(provider))
        {
            dropdown.select(Some(idx));
        }
        let mut username_input = TextInput::new("deb_user").with_placeholder("Account username");
        let mut token_input = TextInput::new("deb_tok")
            .with_password_mode(true)
            .with_placeholder("API Token");
        let (enabled, status) = if let Some(acc) = existing {
            username_input.set_text(&acc.username);
            token_input.set_text(acc.encrypted_api_token.expose());
            (acc.enabled, acc.account_status.clone())
        } else {
            (false, "Not signed in".to_string())
        };
        Self {
            provider_dropdown: dropdown,
            enabled: Checkbox::new("deb_enabled", "Enable Debrid provider", enabled),
            username_input,
            token_input,
            status_label: status,
            error: None,
        }
    }

    pub fn apply_to_draft(&mut self, draft: &mut AppConfig) -> Result<(), String> {
        let provider = self
            .provider_dropdown
            .selected_text()
            .unwrap_or("Real-Debrid")
            .to_string();
        let token = self.token_input.text().trim().to_string();
        if self.enabled.checked && token.is_empty() {
            let msg = "API Token is required when Debrid provider is enabled".to_string();
            self.error = Some(msg.clone());
            return Err(msg);
        }
        let status = if !self.enabled.checked {
            "Disabled".to_string()
        } else {
            "Configured (DPAPI sealed on Save)".to_string()
        };
        let entry = DebridAccount {
            provider: provider.clone(),
            enabled: self.enabled.checked,
            username: self.username_input.text().trim().to_string(),
            encrypted_api_token: SecretString::new_plain(token),
            account_status: status.clone(),
            ..Default::default()
        };
        if let Some(slot) = draft
            .debrid_accounts
            .iter_mut()
            .find(|a| a.provider.eq_ignore_ascii_case(&provider))
        {
            *slot = entry;
        } else {
            draft.debrid_accounts.push(entry);
        }
        self.status_label = status;
        self.error = None;
        Ok(())
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "Debrid Account Editor",
            vec![
                Button::new("deb_ok", "Save", ButtonVariant::Primary),
                Button::new("deb_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;
        let mut y = content.y + 14.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 132.0;
        let w = (content.width - 146.0).max(140.0);

        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Provider:");
        self.provider_dropdown
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        y += 32.0;
        self.enabled.build_draw_list(
            RectF::new(x_lbl, y, content.width - 28.0, 22.0),
            palette,
            draw_list,
        );
        y += 28.0;
        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Username:");
        self.username_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        y += 32.0;
        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "API Token:");
        self.token_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        if let Some(ref e) = self.error {
            draw_validation_banner(
                draw_list,
                RectF::new(x_lbl, content.bottom() - 26.0, content.width - 28.0, 22.0),
                e,
                true,
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct BrowserIntegrationModal {
    pub enabled_browsers_input: TextInput,
    pub prevent_key: String,
    pub force_key: String,
    pub context_menu_csv_input: TextInput,
    pub show_video_panel: Checkbox,
    pub panel_mini_mode: Checkbox,
    pub panel_skip_auto_start: Checkbox,
    pub min_video_kb: i32,
    pub extension_id_input: TextInput,
    pub error: Option<String>,
}

impl BrowserIntegrationModal {
    pub fn new(cfg: &AppConfig) -> Self {
        let mut enabled_browsers_input = TextInput::new("br_list");
        enabled_browsers_input.set_text(&cfg.enabled_browsers_csv);
        let mut context_menu_csv_input = TextInput::new("br_ctx");
        context_menu_csv_input.set_text(&cfg.context_menu_items_csv);
        Self {
            enabled_browsers_input,
            prevent_key: cfg.prevent_key_name.clone(),
            force_key: cfg.force_key_name.clone(),
            context_menu_csv_input,
            show_video_panel: Checkbox::new(
                "br_vid_panel",
                "Show floating video capture panel on web players",
                cfg.show_video_floating_panel,
            ),
            panel_mini_mode: Checkbox::new(
                "br_mini",
                "Mini corner video badge mode",
                cfg.panel_mini_mode,
            ),
            panel_skip_auto_start: Checkbox::new(
                "br_skip_auto",
                "Prompt before auto-starting video player capture",
                cfg.panel_skip_auto_start,
            ),
            min_video_kb: cfg.min_video_size_kb.max(0),
            extension_id_input: TextInput::new("br_ext_id")
                .with_placeholder("32-char Chrome/Edge extension ID"),
            error: None,
        }
    }

    pub fn apply_to_draft(&mut self, draft: &mut AppConfig) -> Result<(), String> {
        if self.min_video_kb < 0 {
            let msg = "Minimum video size must be >= 0 KB".to_string();
            self.error = Some(msg.clone());
            return Err(msg);
        }
        draft.enabled_browsers_csv = self.enabled_browsers_input.text().trim().to_string();
        draft.prevent_key_name = self.prevent_key.clone();
        draft.force_key_name = self.force_key.clone();
        draft.context_menu_items_csv = self.context_menu_csv_input.text().trim().to_string();
        draft.show_video_floating_panel = self.show_video_panel.checked;
        draft.panel_mini_mode = self.panel_mini_mode.checked;
        draft.panel_skip_auto_start = self.panel_skip_auto_start.checked;
        draft.min_video_size_kb = self.min_video_kb;
        self.error = None;
        Ok(())
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "Browser Integration & Native Host Setup",
            vec![
                Button::new("br_ok", "OK", ButtonVariant::Primary),
                Button::new("br_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;
        let mut y = content.y + 12.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 146.0;
        let w = (content.width - 160.0).max(140.0);

        draw_field_label(draw_list, RectF::new(x_lbl, y, 126.0, 24.0), "Browsers:");
        self.enabled_browsers_input.build_draw_list(
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
        );
        y += 30.0;
        draw_kv_row(
            draw_list,
            x_lbl,
            y,
            content.width - 28.0,
            "Shortcut Keys:",
            &format!(
                "Prevent: {}  |  Force: {}",
                self.prevent_key, self.force_key
            ),
        );
        y += 26.0;
        self.show_video_panel.build_draw_list(
            RectF::new(x_lbl, y, content.width - 28.0, 22.0),
            palette,
            draw_list,
        );
        y += 26.0;
        self.panel_mini_mode.build_draw_list(
            RectF::new(x_lbl, y, content.width - 28.0, 22.0),
            palette,
            draw_list,
        );
        y += 26.0;
        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 126.0, 24.0),
            "Extension ID:",
        );
        self.extension_id_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct CustomThemeWcagModal {
    pub theme_name_input: TextInput,
    pub bg_main_input: TextInput,
    pub bg_card_input: TextInput,
    pub bg_sidebar_input: TextInput,
    pub accent_input: TextInput,
    pub text_primary_input: TextInput,
    pub text_secondary_input: TextInput,
    pub grid_alt_input: TextInput,
    pub error: Option<String>,
}

impl CustomThemeWcagModal {
    pub fn new(initial_name: &str) -> Self {
        let base = ThemeRegistry::default().resolve(initial_name);
        let mut theme_name_input = TextInput::new("thm_name").with_placeholder("Custom Theme Name");
        theme_name_input.set_text(initial_name);
        let mut bg_main_input = TextInput::new("thm_bg_main");
        bg_main_input.set_text(base.background_main.to_hex());
        let mut bg_card_input = TextInput::new("thm_bg_card");
        bg_card_input.set_text(base.background_card.to_hex());
        let mut bg_sidebar_input = TextInput::new("thm_bg_side");
        bg_sidebar_input.set_text(base.background_sidebar.to_hex());
        let mut accent_input = TextInput::new("thm_accent");
        accent_input.set_text(base.accent_primary.to_hex());
        let mut text_primary_input = TextInput::new("thm_fg1");
        text_primary_input.set_text(base.text_primary.to_hex());
        let mut text_secondary_input = TextInput::new("thm_fg2");
        text_secondary_input.set_text(base.text_secondary.to_hex());
        let mut grid_alt_input = TextInput::new("thm_grid");
        grid_alt_input.set_text(base.grid_alternate.to_hex());

        Self {
            theme_name_input,
            bg_main_input,
            bg_card_input,
            bg_sidebar_input,
            accent_input,
            text_primary_input,
            text_secondary_input,
            grid_alt_input,
            error: None,
        }
    }

    pub fn build_preset(&self) -> Result<ThemePreset, String> {
        let name = self.theme_name_input.text().trim();
        if name.is_empty() {
            return Err("Theme name is required".to_string());
        }
        Ok(ThemePreset {
            name: name.to_string(),
            background_main: RgbColor::from_hex(self.bg_main_input.text())
                .map_err(|e| e.to_string())?,
            background_card: RgbColor::from_hex(self.bg_card_input.text())
                .map_err(|e| e.to_string())?,
            background_sidebar: RgbColor::from_hex(self.bg_sidebar_input.text())
                .map_err(|e| e.to_string())?,
            accent_primary: RgbColor::from_hex(self.accent_input.text())
                .map_err(|e| e.to_string())?,
            text_primary: RgbColor::from_hex(self.text_primary_input.text())
                .map_err(|e| e.to_string())?,
            text_secondary: RgbColor::from_hex(self.text_secondary_input.text())
                .map_err(|e| e.to_string())?,
            grid_alternate: RgbColor::from_hex(self.grid_alt_input.text())
                .map_err(|e| e.to_string())?,
        })
    }

    pub fn primary_contrast_ratio(&self) -> Result<f64, String> {
        let p = self.build_preset()?;
        Ok(p.text_primary.contrast_ratio(p.background_main))
    }

    pub fn secondary_contrast_ratio(&self) -> Result<f64, String> {
        let p = self.build_preset()?;
        Ok(p.text_secondary.contrast_ratio(p.background_card))
    }

    pub fn wcag_status_label(&self) -> String {
        match (
            self.primary_contrast_ratio(),
            self.secondary_contrast_ratio(),
        ) {
            (Ok(r1), Ok(r2)) => {
                let pass = r1 >= MIN_PRIMARY_CONTRAST_RATIO && r2 >= MIN_SECONDARY_CONTRAST_RATIO;
                format!(
                    "WCAG {}: Primary {:.2}:1 (min {:.1}:1) | Secondary {:.2}:1 (min {:.1}:1)",
                    if pass { "PASS AA" } else { "FAIL" },
                    r1,
                    MIN_PRIMARY_CONTRAST_RATIO,
                    r2,
                    MIN_SECONDARY_CONTRAST_RATIO
                )
            }
            (Err(e), _) | (_, Err(e)) => format!("Invalid color: {e}"),
        }
    }

    pub fn validate_wcag(&self) -> Result<ThemePreset, String> {
        let preset = self.build_preset()?;
        validate_wcag_contrast(&preset).map_err(|e| e.to_string())?;
        Ok(preset)
    }

    pub fn to_toml_string(&self) -> Result<String, String> {
        let p = self.validate_wcag()?;
        Ok(format!(
            "name = {:?}\nbg_main = {:?}\nbg_card = {:?}\nbg_sidebar = {:?}\naccent = {:?}\ntext_primary = {:?}\ntext_secondary = {:?}\ngrid_alt = {:?}\n",
            p.name,
            p.background_main.to_hex(),
            p.background_card.to_hex(),
            p.background_sidebar.to_hex(),
            p.accent_primary.to_hex(),
            p.text_primary.to_hex(),
            p.text_secondary.to_hex(),
            p.grid_alternate.to_hex(),
        ))
    }

    pub fn apply_to_draft(&mut self, draft: &mut AppConfig) -> Result<(), String> {
        let preset = match self.validate_wcag() {
            Ok(p) => p,
            Err(e) => {
                self.error = Some(e.clone());
                return Err(e);
            }
        };
        draft.theme_name = preset.name.clone();
        draft.dark_mode = preset.is_dark();
        self.error = None;
        Ok(())
    }

    pub fn build_draw_list(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "Custom Theme Editor & Live WCAG Preview",
            vec![
                Button::new("thm_ok", "Apply Theme", ButtonVariant::Primary),
                Button::new("thm_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;
        let mut y = content.y + 10.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 140.0;
        let w = (content.width - 154.0).max(140.0);

        for (label, input) in [
            ("Theme Name:", &self.theme_name_input),
            ("Main Bg (#hex):", &self.bg_main_input),
            ("Card Bg (#hex):", &self.bg_card_input),
            ("Accent (#hex):", &self.accent_input),
            ("Primary Text:", &self.text_primary_input),
            ("Secondary Text:", &self.text_secondary_input),
        ] {
            draw_field_label(draw_list, RectF::new(x_lbl, y, 120.0, 22.0), label);
            input.build_draw_list(RectF::new(x_val, y, w, 22.0), palette, draw_list);
            y += 28.0;
        }

        let status = self.wcag_status_label();
        let passed = self.validate_wcag().is_ok();
        draw_validation_banner(
            draw_list,
            RectF::new(x_lbl, y + 6.0, content.width - 28.0, 24.0),
            &status,
            !passed,
        );
        Ok(())
    }
}

#[derive(Debug)]
pub struct OptionsDialog {
    pub original: AppConfig,
    pub draft: AppConfig,
    pub tab_strip: TabStrip,
    active_tab: OptionsTab,
    pub theme_names: Vec<String>,
    pub validation_error: Option<String>,
    pub active_sub_modal: Option<OptionsSubModalKind>,
    pub site_login_modal: SiteLoginModal,
    pub category_modal: CategoryEditorModal,
    pub proxy_bypass_modal: ProxyBypassModal,
    pub filetypes_modal: FileTypesExclusionsModal,
    pub debrid_modal: DebridAccountModal,
    pub browser_modal: BrowserIntegrationModal,
    pub custom_theme_modal: CustomThemeWcagModal,
}

impl OptionsDialog {
    pub fn new(live_config: &AppConfig, base_dir: Option<&Path>) -> Self {
        let mut draft = live_config.clone();
        let downloads_root = base_dir
            .map(|p| p.join("Downloads"))
            .unwrap_or_else(|| PathBuf::from("C:\\Users\\Public\\Downloads"));
        if draft.categories.is_empty() {
            draft.categories = AppConfig::default_categories(&downloads_root);
        }
        if draft.debrid_accounts.is_empty() {
            draft.debrid_accounts = AppConfig::default_debrid_accounts();
        }
        let tabs: Vec<TabItem> = OptionsTab::ALL
            .iter()
            .map(|t| TabItem::new(t.id(), t.title()))
            .collect();
        let registry = ThemeRegistry::new(base_dir);
        let theme_names = registry.list_available_theme_names();

        Self {
            original: live_config.clone(),
            tab_strip: TabStrip::new(tabs),
            active_tab: OptionsTab::General,
            theme_names,
            validation_error: None,
            active_sub_modal: None,
            site_login_modal: SiteLoginModal::new(None),
            category_modal: CategoryEditorModal::new(None, &downloads_root),
            proxy_bypass_modal: ProxyBypassModal::new(&draft),
            filetypes_modal: FileTypesExclusionsModal::new(&draft),
            debrid_modal: DebridAccountModal::new("Real-Debrid", draft.debrid_accounts.first()),
            browser_modal: BrowserIntegrationModal::new(&draft),
            custom_theme_modal: CustomThemeWcagModal::new(&draft.theme_name),
            draft,
        }
    }

    pub fn active_tab(&self) -> OptionsTab {
        self.active_tab
    }

    pub fn select_tab(&mut self, tab: OptionsTab) {
        self.active_tab = tab;
        let _ = self
            .tab_strip
            .select(tab as usize, RectF::new(0.0, 0.0, 680.0, 32.0));
    }

    pub fn open_sub_modal(&mut self, kind: OptionsSubModalKind) {
        self.active_sub_modal = Some(kind);
    }

    pub fn close_sub_modal(&mut self) {
        self.active_sub_modal = None;
    }

    /// Deep-copy rollback on Cancel: discards all draft mutations and sub-modal edits completely.
    pub fn cancel(self) -> OptionsOutcome {
        OptionsOutcome::Cancelled
    }

    pub fn validate(&mut self) -> Result<(), String> {
        let cap = self.draft.max_allowed_connections_cap();
        if self.draft.default_max_connections < 1 || self.draft.default_max_connections > cap {
            return Err(format!("Default max connections must be in 1..={cap}"));
        }
        if !(MIN_UI_SCALE_PERCENT..=MAX_UI_SCALE_PERCENT).contains(&self.draft.ui_scale_percent) {
            return Err(format!(
                "UI scale must be in {MIN_UI_SCALE_PERCENT}..={MAX_UI_SCALE_PERCENT}%"
            ));
        }
        if self.draft.use_http_proxy {
            validate_port(self.draft.proxy_port)?;
            if self.draft.proxy_address.trim().is_empty() {
                return Err("HTTP Proxy address is required when HTTP Proxy is enabled".to_string());
            }
        } else {
            validate_port(self.draft.proxy_port)?;
        }
        validate_port(self.draft.socks_port)?;
        if self.draft.use_socks_proxy && self.draft.socks_host.trim().is_empty() {
            return Err("SOCKS host is required when SOCKS proxy is enabled".to_string());
        }
        validate_port(self.draft.local_bridge_port)?;
        validate_port(self.draft.remote_web_port)?;
        validate_port(self.draft.click_n_load_port)?;
        if self.draft.dns_mode.eq_ignore_ascii_case("EncryptedDoH")
            && self.draft.dns_provider.eq_ignore_ascii_case("Custom")
        {
            validate_http_only_url(&self.draft.custom_doh_url)?;
        }
        if !self.draft.pac_script_url.trim().is_empty() {
            validate_http_only_url(&self.draft.pac_script_url)?;
        }
        Ok(())
    }

    pub fn apply(&mut self) -> Result<EngineCommand, String> {
        if let Err(err) = self.validate() {
            self.validation_error = Some(err.clone());
            return Err(err);
        }
        self.validation_error = None;
        Ok(EngineCommand::update_config(self.draft.clone()))
    }

    pub fn build_draw_list(
        &mut self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "Options & Configuration — MHS Download Manager",
            vec![
                Button::new("opt_help", "Help", ButtonVariant::Ghost),
                Button::new("opt_cancel", "Cancel", ButtonVariant::Secondary),
                Button::new("opt_ok", "OK / Apply", ButtonVariant::Primary),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;

        let tab_rect = RectF::new(content.x + 8.0, content.y + 4.0, content.width - 16.0, 32.0);
        self.tab_strip
            .build_draw_list(tab_rect, palette, draw_list)?;

        let body = RectF::from_ltrb(
            content.x + 16.0,
            tab_rect.bottom() + 10.0,
            content.right() - 16.0,
            content.bottom() - 12.0,
        );
        let x = body.x;
        let w = body.width;
        let mut y = body.y;

        draw_list.draw_text(
            RectF::new(x, y, w, 22.0),
            self.active_tab.title(),
            TextDrawStyle::default().with_size(13.5).with_weight(700),
            ColorToken::AccentPrimary,
        );
        y += 28.0;

        match self.active_tab {
            OptionsTab::General => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Language / Scale:",
                    &format!(
                        "{} / {}%",
                        self.draft.language_code, self.draft.ui_scale_percent
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Speed Unit:",
                    &self.draft.default_speed_unit,
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Launch on Startup:",
                    yes_no(self.draft.launch_on_startup),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Tray Behavior:",
                    &format!(
                        "Close->Tray: {} | Min->Tray: {}",
                        yes_no(self.draft.close_to_tray),
                        yes_no(self.draft.minimize_to_tray)
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Clipboard / Hotkey:",
                    &format!(
                        "Clipboard: {} | Hotkey: {}",
                        yes_no(self.draft.monitor_clipboard),
                        if self.draft.global_hotkey_spec.is_empty() {
                            "(None)"
                        } else {
                            &self.draft.global_hotkey_spec
                        }
                    ),
                );
            }
            OptionsTab::Connection => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Profile:",
                    &self.draft.connection_profile,
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Max Connections:",
                    &format!(
                        "{} (unlock >32: {})",
                        self.draft.default_max_connections,
                        yes_no(self.draft.allow_more_than_32_connections)
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Speed Limiter:",
                    &format!(
                        "{} ({} KB/s)",
                        yes_no(self.draft.global_speed_limiter_enabled),
                        self.draft.global_speed_limit_kb
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Rolling Quota:",
                    &format!(
                        "{} ({} MB / {}h)",
                        yes_no(self.draft.quota_enabled),
                        self.draft.quota_limit_megabytes,
                        self.draft.quota_window_hours
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Per-Host Limits:",
                    &format!("{} rules", self.draft.host_connection_limits.len()),
                );
            }
            OptionsTab::SaveToCategories => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Categories:",
                    &format!("{} configured", self.draft.categories.len()),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Temp Directory:",
                    if self.draft.temporary_directory.is_empty() {
                        "(Default)"
                    } else {
                        &self.draft.temporary_directory
                    },
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Auto-Extract:",
                    &format!(
                        "{} (Subfolder: {}, HatchZip: {})",
                        yes_no(self.draft.auto_extract_archives),
                        self.draft.extract_subfolder_mode,
                        yes_no(self.draft.use_hatch_zip_in_place)
                    ),
                );
            }
            OptionsTab::ProxyVpn => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "HTTP Proxy:",
                    &format!(
                        "{} ({}:{})",
                        yes_no(self.draft.use_http_proxy),
                        self.draft.proxy_address,
                        self.draft.proxy_port
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "SOCKS5 Proxy:",
                    &format!(
                        "{} ({}:{})",
                        yes_no(self.draft.use_socks_proxy),
                        self.draft.socks_host,
                        self.draft.socks_port
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "PAC Script:",
                    if self.draft.pac_script_url.is_empty() {
                        "(None)"
                    } else {
                        &self.draft.pac_script_url
                    },
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "VPN Adapter Bind:",
                    if self.draft.bound_network_adapter.is_empty() {
                        "(Any / System Routing)"
                    } else {
                        &self.draft.bound_network_adapter
                    },
                );
            }
            OptionsTab::DnsPrivacy => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "DNS Mode:",
                    &format!("{} ({})", self.draft.dns_mode, self.draft.dns_provider),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "DoH Endpoint:",
                    &self.draft.custom_doh_url,
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Privacy:",
                    &format!(
                        "Keep Private: {} | Mark-of-the-Web: {}",
                        yes_no(self.draft.keep_private_downloads),
                        yes_no(self.draft.write_zone_identifier)
                    ),
                );
            }
            OptionsTab::SiteLogins => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Saved Site Logins:",
                    &format!("{} DPAPI-protected entries", self.draft.site_logins.len()),
                );
                y += 26.0;
                for cred in self.draft.site_logins.iter().take(8) {
                    draw_kv_row(draw_list, x, y, w, &cred.server_pattern, &cred.user_name);
                    y += 20.0;
                }
            }
            OptionsTab::BrowserIntegration => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Integration:",
                    &format!(
                        "{} (Bridge :{})",
                        yes_no(self.draft.browser_integration_enabled),
                        self.draft.local_bridge_port
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Click'n'Load 2:",
                    &format!(
                        "{} (Port :{})",
                        yes_no(self.draft.enable_click_n_load),
                        self.draft.click_n_load_port
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Prevent / Force Keys:",
                    &format!(
                        "{} / {}",
                        self.draft.prevent_key_name, self.draft.force_key_name
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Auto-Capture Exts:",
                    &self.draft.auto_capture_extensions,
                );
            }
            OptionsTab::BitTorrent => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Sequential Default:",
                    yes_no(self.draft.torrent_sequential_default),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Keep Seeding:",
                    yes_no(self.draft.torrent_keep_seeding_default),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "DHT / PEX / LSD:",
                    &format!(
                        "{} / {} / {}",
                        yes_no(self.draft.torrent_enable_dht),
                        yes_no(self.draft.torrent_enable_pex),
                        yes_no(self.draft.torrent_enable_lsd)
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Blocklist URL:",
                    if self.draft.torrent_blocklist_url.is_empty() {
                        "(None)"
                    } else {
                        &self.draft.torrent_blocklist_url
                    },
                );
            }
            OptionsTab::MediaDebrid => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Debrid Accounts:",
                    &format!("{} providers", self.draft.debrid_accounts.len()),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "User yt-dlp Config:",
                    yes_no(self.draft.use_user_ytdlp_config),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Completion Sound:",
                    yes_no(self.draft.play_sound_complete),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Error Sound:",
                    yes_no(self.draft.play_sound_error),
                );
            }
            OptionsTab::AppearanceThemes => {
                draw_kv_row(draw_list, x, y, w, "Active Theme:", &self.draft.theme_name);
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Dark Frame / Scale:",
                    &format!(
                        "{} / {}%",
                        yes_no(self.draft.dark_mode),
                        self.draft.ui_scale_percent
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Available Presets:",
                    &format!("{} presets", self.theme_names.len()),
                );
            }
            OptionsTab::AdvancedAutomation => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Auto Update Check:",
                    &format!(
                        "{} ({})",
                        yes_no(self.draft.auto_check_updates),
                        self.draft.update_repo_slug
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Crash Watchdog:",
                    yes_no(self.draft.crash_monitor_enabled),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "LAN Remote Web UI:",
                    &format!(
                        "{} (Port :{})",
                        yes_no(self.draft.remote_web_enabled),
                        self.draft.remote_web_port
                    ),
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Virus Scanner:",
                    &format!(
                        "{} ({})",
                        yes_no(self.draft.enable_virus_check),
                        self.draft.virus_scanner_exe
                    ),
                );
            }
        }

        if let Some(ref err) = self.validation_error {
            draw_validation_banner(
                draw_list,
                RectF::new(x, body.bottom() - 26.0, w, 22.0),
                err,
                true,
            );
        }

        Ok(())
    }
}

#[inline]
const fn yes_no(v: bool) -> &'static str {
    if v { "Enabled" } else { "Disabled" }
}
