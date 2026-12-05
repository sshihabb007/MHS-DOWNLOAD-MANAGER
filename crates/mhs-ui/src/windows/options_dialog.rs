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
    TabStrip, TextDrawStyle, TextInput, ThemeColor,
};

use super::{
    DialogHit, draw_field_label, draw_kv_row, draw_validation_banner, render_action_button,
    render_checkbox, render_dropdown, render_modal_frame_with_hits, render_tab_strip,
    render_text_input, validate_http_only_url, validate_port,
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
        self.render_into(bounds, palette, draw_list, None)
    }

    pub(crate) fn render_into(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
        mut hits: Option<&mut Vec<DialogHit>>,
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
        let (content, _) =
            render_modal_frame_with_hits(&frame, bounds, palette, draw_list, &mut hits)?;
        let mut y = content.y + 14.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 132.0;
        let w = (content.width - 146.0).max(140.0);

        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 112.0, 24.0),
            "Server Pattern:",
        );
        render_text_input(
            &self.server_input,
            "login_srv",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 32.0;
        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Username:");
        render_text_input(
            &self.user_input,
            "login_user",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 32.0;
        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Password:");
        render_text_input(
            &self.password_input,
            "login_pass",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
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
        self.render_into(bounds, palette, draw_list, None)
    }

    pub(crate) fn render_into(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
        mut hits: Option<&mut Vec<DialogHit>>,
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
        let (content, _) =
            render_modal_frame_with_hits(&frame, bounds, palette, draw_list, &mut hits)?;
        let mut y = content.y + 14.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 132.0;
        let w = (content.width - 146.0).max(140.0);

        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Name:");
        render_text_input(
            &self.name_input,
            "cat_name",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 32.0;
        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Extensions:");
        render_text_input(
            &self.extensions_input,
            "cat_exts",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 32.0;
        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 112.0, 24.0),
            "Default Folder:",
        );
        render_text_input(
            &self.folder_input,
            "cat_folder",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 32.0;
        render_checkbox(
            &self.remember_last_path,
            "cat_remember",
            RectF::new(x_lbl, y, content.width - 28.0, 22.0),
            palette,
            draw_list,
            &mut hits,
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
        self.render_into(bounds, palette, draw_list, None)
    }

    pub(crate) fn render_into(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
        mut hits: Option<&mut Vec<DialogHit>>,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "Proxy Bypass & Per-Host Limits",
            vec![
                Button::new("prx_ok", "Apply", ButtonVariant::Primary),
                Button::new("prx_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) =
            render_modal_frame_with_hits(&frame, bounds, palette, draw_list, &mut hits)?;
        let mut y = content.y + 12.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 138.0;
        let w = (content.width - 152.0).max(140.0);

        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 118.0, 24.0),
            "PAC Script URL:",
        );
        render_text_input(
            &self.pac_script_input,
            "prx_pac",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 32.0;
        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 118.0, 24.0),
            "Bypass Hosts:",
        );
        render_text_input(
            &self.excluded_sites_input,
            "prx_bypass",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 32.0;
        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 118.0, 24.0),
            "Host Pattern:",
        );
        let host_w = (w - 94.0).max(80.0);
        render_text_input(
            &self.new_host_input,
            "prx_host",
            RectF::new(x_val, y, host_w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        render_action_button(
            "prx_add_host",
            "+ Limit",
            ButtonVariant::Secondary,
            RectF::new(x_val + host_w + 6.0, y, 88.0, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 30.0;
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
        self.render_into(bounds, palette, draw_list, None)
    }

    pub(crate) fn render_into(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
        mut hits: Option<&mut Vec<DialogHit>>,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "File Types & Capture Exclusions",
            vec![
                Button::new("ft_ok", "OK", ButtonVariant::Primary),
                Button::new("ft_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) =
            render_modal_frame_with_hits(&frame, bounds, palette, draw_list, &mut hits)?;
        let mut y = content.y + 12.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 146.0;
        let w = (content.width - 160.0).max(140.0);

        draw_field_label(draw_list, RectF::new(x_lbl, y, 126.0, 24.0), "Extensions:");
        render_text_input(
            &self.extensions_input,
            "ft_exts",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 32.0;
        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 126.0, 24.0),
            "Excluded Sites:",
        );
        render_text_input(
            &self.excluded_sites_input,
            "ft_excl_sites",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 32.0;
        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 126.0, 24.0),
            "Excluded URLs:",
        );
        render_text_input(
            &self.excluded_addresses_input,
            "ft_excl_addrs",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 32.0;
        render_checkbox(
            &self.capture_opened_files,
            "ft_cap_open",
            RectF::new(x_lbl, y, content.width - 28.0, 22.0),
            palette,
            draw_list,
            &mut hits,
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
        self.render_into(bounds, palette, draw_list, None)
    }

    pub(crate) fn render_into(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
        mut hits: Option<&mut Vec<DialogHit>>,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "Debrid Account Editor",
            vec![
                Button::new("deb_ok", "Save", ButtonVariant::Primary),
                Button::new("deb_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) =
            render_modal_frame_with_hits(&frame, bounds, palette, draw_list, &mut hits)?;
        let mut y = content.y + 14.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 132.0;
        let w = (content.width - 146.0).max(140.0);

        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Provider:");
        let dd_rect = RectF::new(x_val, y, w, 24.0);
        y += 32.0;
        render_checkbox(
            &self.enabled,
            "deb_enabled",
            RectF::new(x_lbl, y, content.width - 28.0, 22.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 28.0;
        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "Username:");
        render_text_input(
            &self.username_input,
            "deb_user",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 32.0;
        draw_field_label(draw_list, RectF::new(x_lbl, y, 112.0, 24.0), "API Token:");
        render_text_input(
            &self.token_input,
            "deb_tok",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
        render_dropdown(
            &self.provider_dropdown,
            "deb_provider",
            dd_rect,
            palette,
            draw_list,
            &mut hits,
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
        self.render_into(bounds, palette, draw_list, None)
    }

    pub(crate) fn render_into(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
        mut hits: Option<&mut Vec<DialogHit>>,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "Browser Integration & Native Host Setup",
            vec![
                Button::new("br_ok", "OK", ButtonVariant::Primary),
                Button::new("br_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) =
            render_modal_frame_with_hits(&frame, bounds, palette, draw_list, &mut hits)?;
        let mut y = content.y + 12.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 146.0;
        let w = (content.width - 160.0).max(140.0);

        draw_field_label(draw_list, RectF::new(x_lbl, y, 126.0, 24.0), "Browsers:");
        render_text_input(
            &self.enabled_browsers_input,
            "br_list",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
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
        render_checkbox(
            &self.show_video_panel,
            "br_vid_panel",
            RectF::new(x_lbl, y, content.width - 28.0, 22.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 26.0;
        render_checkbox(
            &self.panel_mini_mode,
            "br_mini",
            RectF::new(x_lbl, y, content.width - 28.0, 22.0),
            palette,
            draw_list,
            &mut hits,
        );
        y += 26.0;
        draw_field_label(
            draw_list,
            RectF::new(x_lbl, y, 126.0, 24.0),
            "Extension ID:",
        );
        render_text_input(
            &self.extension_id_input,
            "br_ext_id",
            RectF::new(x_val, y, w, 24.0),
            palette,
            draw_list,
            &mut hits,
        );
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
        self.render_into(bounds, palette, draw_list, None)
    }

    pub(crate) fn render_into(
        &self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
        mut hits: Option<&mut Vec<DialogHit>>,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "Custom Theme Editor & Live WCAG Preview",
            vec![
                Button::new("thm_ok", "Apply Theme", ButtonVariant::Primary),
                Button::new("thm_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) =
            render_modal_frame_with_hits(&frame, bounds, palette, draw_list, &mut hits)?;
        let mut y = content.y + 10.0;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 140.0;
        let w = (content.width - 154.0).max(140.0);

        for (label, id, input) in [
            ("Theme Name:", "thm_name", &self.theme_name_input),
            ("Main Bg (#hex):", "thm_bg_main", &self.bg_main_input),
            ("Card Bg (#hex):", "thm_bg_card", &self.bg_card_input),
            ("Accent (#hex):", "thm_accent", &self.accent_input),
            ("Primary Text:", "thm_fg1", &self.text_primary_input),
            ("Secondary Text:", "thm_fg2", &self.text_secondary_input),
        ] {
            draw_field_label(draw_list, RectF::new(x_lbl, y, 120.0, 22.0), label);
            render_text_input(
                input,
                id,
                RectF::new(x_val, y, w, 22.0),
                palette,
                draw_list,
                &mut hits,
            );
            y += 28.0;
        }

        let status = self.wcag_status_label();
        let passed = self.validate_wcag().is_ok();
        draw_validation_banner(
            draw_list,
            RectF::new(x_lbl, y + 6.0, content.width - 28.0, 24.0),
            self.error.as_deref().unwrap_or(&status),
            !passed || self.error.is_some(),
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
    downloads_root: PathBuf,
}

impl OptionsDialog {
    pub fn new(live_config: &AppConfig, base_dir: Option<&Path>) -> Self {
        let mut draft = live_config.clone();
        let downloads_root = base_dir.map(|p| p.join("Downloads")).unwrap_or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .map(|p| p.join("Downloads"))
                .unwrap_or_else(|| PathBuf::from("Downloads"))
        });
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
            downloads_root,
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

    pub(crate) fn perform_action(&mut self, action_id: &str) -> bool {
        match action_id {
            "opt_tog:monitor_clipboard" => {
                self.draft.monitor_clipboard = !self.draft.monitor_clipboard;
                true
            }
            "opt_tog:launch_on_startup" => {
                self.draft.launch_on_startup = !self.draft.launch_on_startup;
                true
            }
            "opt_tog:close_to_tray" => {
                self.draft.close_to_tray = !self.draft.close_to_tray;
                true
            }
            "opt_tog:minimize_to_tray" => {
                self.draft.minimize_to_tray = !self.draft.minimize_to_tray;
                true
            }
            "opt_tog:allow_more_32" => {
                self.draft.allow_more_than_32_connections =
                    !self.draft.allow_more_than_32_connections;
                true
            }
            "opt_tog:speed_limiter" => {
                self.draft.global_speed_limiter_enabled = !self.draft.global_speed_limiter_enabled;
                true
            }
            "opt_tog:quota" => {
                self.draft.quota_enabled = !self.draft.quota_enabled;
                true
            }
            "opt_tog:auto_extract" => {
                self.draft.auto_extract_archives = !self.draft.auto_extract_archives;
                true
            }
            "opt_tog:hatch_zip" => {
                self.draft.use_hatch_zip_in_place = !self.draft.use_hatch_zip_in_place;
                true
            }
            "opt_tog:use_http_proxy" => {
                self.draft.use_http_proxy = !self.draft.use_http_proxy;
                true
            }
            "opt_tog:use_socks_proxy" => {
                self.draft.use_socks_proxy = !self.draft.use_socks_proxy;
                true
            }
            "opt_tog:keep_private" => {
                self.draft.keep_private_downloads = !self.draft.keep_private_downloads;
                true
            }
            "opt_tog:zone_id" => {
                self.draft.write_zone_identifier = !self.draft.write_zone_identifier;
                true
            }
            "opt_tog:browser_int" => {
                self.draft.browser_integration_enabled = !self.draft.browser_integration_enabled;
                true
            }
            "opt_tog:cnl2" => {
                self.draft.enable_click_n_load = !self.draft.enable_click_n_load;
                true
            }
            "opt_tog:tor_seq" => {
                self.draft.torrent_sequential_default = !self.draft.torrent_sequential_default;
                true
            }
            "opt_tog:tor_seed" => {
                self.draft.torrent_keep_seeding_default = !self.draft.torrent_keep_seeding_default;
                true
            }
            "opt_tog:tor_dht" => {
                self.draft.torrent_enable_dht = !self.draft.torrent_enable_dht;
                true
            }
            "opt_tog:tor_pex" => {
                self.draft.torrent_enable_pex = !self.draft.torrent_enable_pex;
                true
            }
            "opt_tog:tor_lsd" => {
                self.draft.torrent_enable_lsd = !self.draft.torrent_enable_lsd;
                true
            }
            "opt_tog:ytdlp_cfg" => {
                self.draft.use_user_ytdlp_config = !self.draft.use_user_ytdlp_config;
                true
            }
            "opt_tog:sound_done" => {
                self.draft.play_sound_complete = !self.draft.play_sound_complete;
                true
            }
            "opt_tog:sound_err" => {
                self.draft.play_sound_error = !self.draft.play_sound_error;
                true
            }
            "opt_tog:dark_mode" => {
                self.draft.dark_mode = !self.draft.dark_mode;
                true
            }
            "opt_tog:auto_update" => {
                self.draft.auto_check_updates = !self.draft.auto_check_updates;
                true
            }
            "opt_tog:crash_mon" => {
                self.draft.crash_monitor_enabled = !self.draft.crash_monitor_enabled;
                true
            }
            "opt_tog:remote_web" => {
                self.draft.remote_web_enabled = !self.draft.remote_web_enabled;
                true
            }
            "opt_tog:virus_check" => {
                self.draft.enable_virus_check = !self.draft.enable_virus_check;
                true
            }
            "opt_unit_toggle" => {
                self.draft.default_speed_unit =
                    if self.draft.default_speed_unit.eq_ignore_ascii_case("Mbps") {
                        "MBps".to_string()
                    } else {
                        "Mbps".to_string()
                    };
                true
            }
            "opt_conn_dec" => {
                self.draft.default_max_connections =
                    (self.draft.default_max_connections - 1).max(1);
                true
            }
            "opt_conn_inc" => {
                let cap = self.draft.max_allowed_connections_cap();
                self.draft.default_max_connections =
                    (self.draft.default_max_connections + 1).min(cap);
                true
            }
            "opt_dns_cycle" => {
                self.draft.dns_mode = match self.draft.dns_mode.as_str() {
                    "System" => "PlainDNS".to_string(),
                    "PlainDNS" => "EncryptedDoH".to_string(),
                    _ => "System".to_string(),
                };
                true
            }
            "opt_scale_dec" => {
                self.draft.ui_scale_percent =
                    (self.draft.ui_scale_percent - 25).max(MIN_UI_SCALE_PERCENT);
                true
            }
            "opt_scale_inc" => {
                self.draft.ui_scale_percent =
                    (self.draft.ui_scale_percent + 25).min(MAX_UI_SCALE_PERCENT);
                true
            }
            "opt_cycle_theme" => {
                if !self.theme_names.is_empty() {
                    let cur = self
                        .theme_names
                        .iter()
                        .position(|n| n.eq_ignore_ascii_case(&self.draft.theme_name))
                        .unwrap_or(0);
                    let next = (cur + 1) % self.theme_names.len();
                    self.draft.theme_name = self.theme_names[next].clone();
                }
                true
            }
            "opt_sub:SiteLogin" => {
                self.site_login_modal = SiteLoginModal::new(None);
                self.open_sub_modal(OptionsSubModalKind::SiteLogin);
                true
            }
            "opt_sub:CategoryEditor" => {
                self.category_modal = CategoryEditorModal::new(None, &self.downloads_root);
                self.open_sub_modal(OptionsSubModalKind::CategoryEditor);
                true
            }
            "opt_sub:ProxyBypass" => {
                self.proxy_bypass_modal = ProxyBypassModal::new(&self.draft);
                self.open_sub_modal(OptionsSubModalKind::ProxyBypass);
                true
            }
            "opt_sub:FileTypesExclusions" => {
                self.filetypes_modal = FileTypesExclusionsModal::new(&self.draft);
                self.open_sub_modal(OptionsSubModalKind::FileTypesExclusions);
                true
            }
            "opt_sub:DebridAccount" => {
                self.debrid_modal =
                    DebridAccountModal::new("Real-Debrid", self.draft.debrid_accounts.first());
                self.open_sub_modal(OptionsSubModalKind::DebridAccount);
                true
            }
            "opt_sub:BrowserIntegration" => {
                self.browser_modal = BrowserIntegrationModal::new(&self.draft);
                self.open_sub_modal(OptionsSubModalKind::BrowserIntegration);
                true
            }
            "opt_sub:CustomThemeWcag" => {
                self.custom_theme_modal = CustomThemeWcagModal::new(&self.draft.theme_name);
                self.open_sub_modal(OptionsSubModalKind::CustomThemeWcag);
                true
            }
            _ => false,
        }
    }

    pub fn build_draw_list(
        &mut self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        self.render_into(bounds, palette, draw_list, None)
    }

    pub(crate) fn render_into(
        &mut self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
        mut hits: Option<&mut Vec<DialogHit>>,
    ) -> MhsResult<()> {
        let mut bg_hits = if self.active_sub_modal.is_none() {
            hits.take()
        } else {
            None
        };

        let frame = ModalDialogFrame::new(
            "Options & Configuration — MHS Download Manager",
            vec![
                Button::new("opt_help", "Help", ButtonVariant::Ghost),
                Button::new("opt_cancel", "Cancel", ButtonVariant::Secondary),
                Button::new("opt_ok", "OK / Apply", ButtonVariant::Primary),
            ],
        );
        let (content, _) =
            render_modal_frame_with_hits(&frame, bounds, palette, draw_list, &mut bg_hits)?;

        let tab_rect = RectF::new(content.x + 8.0, content.y + 4.0, content.width - 16.0, 32.0);
        render_tab_strip(
            &mut self.tab_strip,
            tab_rect,
            palette,
            draw_list,
            &mut bg_hits,
        )?;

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
                    w - 140.0,
                    "Speed Unit:",
                    &self.draft.default_speed_unit,
                );
                render_action_button(
                    "opt_unit_toggle",
                    "Toggle Unit",
                    ButtonVariant::Secondary,
                    RectF::new(x + w - 126.0, y - 2.0, 126.0, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 26.0;
                render_draft_toggle(
                    "opt_tog:launch_on_startup",
                    "Launch on Windows startup",
                    self.draft.launch_on_startup,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:close_to_tray",
                    "Close button hides window to system tray",
                    self.draft.close_to_tray,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:minimize_to_tray",
                    "Minimize to system tray",
                    self.draft.minimize_to_tray,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:monitor_clipboard",
                    "Monitor clipboard for download links",
                    self.draft.monitor_clipboard,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 28.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Global Hotkey / Lang:",
                    &format!(
                        "{} | {}",
                        self.draft.global_hotkey_spec, self.draft.language_code
                    ),
                );
            }
            OptionsTab::Connection => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w - 90.0,
                    "Max Connections:",
                    &format!(
                        "{} ({}, cap={})",
                        self.draft.default_max_connections,
                        self.draft.connection_profile,
                        self.draft.max_allowed_connections_cap()
                    ),
                );
                render_action_button(
                    "opt_conn_dec",
                    "-",
                    ButtonVariant::Secondary,
                    RectF::new(x + w - 68.0, y - 2.0, 28.0, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                render_action_button(
                    "opt_conn_inc",
                    "+",
                    ButtonVariant::Secondary,
                    RectF::new(x + w - 34.0, y - 2.0, 28.0, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 26.0;
                render_draft_toggle(
                    "opt_tog:allow_more_32",
                    "Allow >32 connections per download (up to 128)",
                    self.draft.allow_more_than_32_connections,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:speed_limiter",
                    &format!(
                        "Global Speed Limiter ({} KB/s)",
                        self.draft.global_speed_limit_kb
                    ),
                    self.draft.global_speed_limiter_enabled,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:quota",
                    &format!(
                        "Rolling Quota ({} MB / {}h)",
                        self.draft.quota_limit_megabytes, self.draft.quota_window_hours
                    ),
                    self.draft.quota_enabled,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 30.0;
                render_action_button(
                    "opt_sub:ProxyBypass",
                    "Per-Host Limits & Proxy Bypass...",
                    ButtonVariant::Secondary,
                    RectF::new(x, y, 250.0, 26.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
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
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:auto_extract",
                    "Auto-extract archives on completion",
                    self.draft.auto_extract_archives,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:hatch_zip",
                    "Use HatchZip in-place extraction",
                    self.draft.use_hatch_zip_in_place,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 30.0;
                render_action_button(
                    "opt_sub:CategoryEditor",
                    "Add / Edit Category...",
                    ButtonVariant::Secondary,
                    RectF::new(x, y, 190.0, 26.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                render_action_button(
                    "opt_sub:FileTypesExclusions",
                    "File Types & Exclusions...",
                    ButtonVariant::Secondary,
                    RectF::new(x + 202.0, y, 200.0, 26.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
            }
            OptionsTab::ProxyVpn => {
                render_draft_toggle(
                    "opt_tog:use_http_proxy",
                    &format!(
                        "Enable HTTP Proxy ({}:{})",
                        self.draft.proxy_address, self.draft.proxy_port
                    ),
                    self.draft.use_http_proxy,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:use_socks_proxy",
                    &format!(
                        "Enable SOCKS5 Proxy ({}:{})",
                        self.draft.socks_host, self.draft.socks_port
                    ),
                    self.draft.use_socks_proxy,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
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
                y += 30.0;
                render_action_button(
                    "opt_sub:ProxyBypass",
                    "Edit Proxy Bypass & PAC Script...",
                    ButtonVariant::Secondary,
                    RectF::new(x, y, 250.0, 26.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
            }
            OptionsTab::DnsPrivacy => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w - 140.0,
                    "DNS Mode:",
                    &format!("{} ({})", self.draft.dns_mode, self.draft.dns_provider),
                );
                render_action_button(
                    "opt_dns_cycle",
                    "Cycle DNS Mode",
                    ButtonVariant::Secondary,
                    RectF::new(x + w - 130.0, y - 2.0, 130.0, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 26.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "DoH Endpoint:",
                    &self.draft.custom_doh_url,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:keep_private",
                    "Keep downloads private by default (Incognito)",
                    self.draft.keep_private_downloads,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:zone_id",
                    "Write NTFS Mark-of-the-Web (Zone.Identifier)",
                    self.draft.write_zone_identifier,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
            }
            OptionsTab::SiteLogins => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w - 150.0,
                    "Saved Site Logins:",
                    &format!("{} DPAPI-protected entries", self.draft.site_logins.len()),
                );
                render_action_button(
                    "opt_sub:SiteLogin",
                    "+ Add Site Login...",
                    ButtonVariant::Secondary,
                    RectF::new(x + w - 144.0, y - 2.0, 144.0, 24.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 28.0;
                for cred in self.draft.site_logins.iter().take(7) {
                    draw_kv_row(draw_list, x, y, w, &cred.server_pattern, &cred.user_name);
                    y += 20.0;
                }
            }
            OptionsTab::BrowserIntegration => {
                render_draft_toggle(
                    "opt_tog:browser_int",
                    &format!(
                        "Enable Browser Integration (Bridge :{})",
                        self.draft.local_bridge_port
                    ),
                    self.draft.browser_integration_enabled,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:cnl2",
                    &format!(
                        "Enable Click'n'Load 2 Server (Port :{})",
                        self.draft.click_n_load_port
                    ),
                    self.draft.enable_click_n_load,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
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
                y += 30.0;
                render_action_button(
                    "opt_sub:BrowserIntegration",
                    "Browser Keys & Video Panel...",
                    ButtonVariant::Secondary,
                    RectF::new(x, y, 240.0, 26.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                render_action_button(
                    "opt_sub:FileTypesExclusions",
                    "Auto-Capture File Types...",
                    ButtonVariant::Secondary,
                    RectF::new(x + 250.0, y, 210.0, 26.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
            }
            OptionsTab::BitTorrent => {
                for (id, lbl, val) in [
                    (
                        "opt_tog:tor_seq",
                        "Sequential piece download default",
                        self.draft.torrent_sequential_default,
                    ),
                    (
                        "opt_tog:tor_seed",
                        "Keep seeding after torrent completes",
                        self.draft.torrent_keep_seeding_default,
                    ),
                    (
                        "opt_tog:tor_dht",
                        "Enable Mainline DHT",
                        self.draft.torrent_enable_dht,
                    ),
                    (
                        "opt_tog:tor_pex",
                        "Enable Peer Exchange (PEX)",
                        self.draft.torrent_enable_pex,
                    ),
                    (
                        "opt_tog:tor_lsd",
                        "Enable Local Service Discovery (LSD)",
                        self.draft.torrent_enable_lsd,
                    ),
                ] {
                    render_draft_toggle(
                        id,
                        lbl,
                        val,
                        RectF::new(x, y, w, 22.0),
                        palette,
                        draw_list,
                        &mut bg_hits,
                    );
                    y += 24.0;
                }
            }
            OptionsTab::MediaDebrid => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w - 170.0,
                    "Debrid Accounts:",
                    &format!("{} providers", self.draft.debrid_accounts.len()),
                );
                render_action_button(
                    "opt_sub:DebridAccount",
                    "Configure Debrid...",
                    ButtonVariant::Secondary,
                    RectF::new(x + w - 160.0, y - 2.0, 160.0, 24.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 28.0;
                render_draft_toggle(
                    "opt_tog:ytdlp_cfg",
                    "Respect user yt-dlp config file",
                    self.draft.use_user_ytdlp_config,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:sound_done",
                    "Play sound on download completion",
                    self.draft.play_sound_complete,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 24.0;
                render_draft_toggle(
                    "opt_tog:sound_err",
                    "Play sound on download error",
                    self.draft.play_sound_error,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
            }
            OptionsTab::AppearanceThemes => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w - 140.0,
                    "Active Theme:",
                    &self.draft.theme_name,
                );
                render_action_button(
                    "opt_cycle_theme",
                    "Next Preset",
                    ButtonVariant::Secondary,
                    RectF::new(x + w - 130.0, y - 2.0, 130.0, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 26.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w - 84.0,
                    "DPI Scale Percent:",
                    &format!("{}%", self.draft.ui_scale_percent),
                );
                render_action_button(
                    "opt_scale_dec",
                    "-",
                    ButtonVariant::Secondary,
                    RectF::new(x + w - 68.0, y - 2.0, 28.0, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                render_action_button(
                    "opt_scale_inc",
                    "+",
                    ButtonVariant::Secondary,
                    RectF::new(x + w - 34.0, y - 2.0, 28.0, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 26.0;
                render_draft_toggle(
                    "opt_tog:dark_mode",
                    "Use dark window frame / DWM backdrop",
                    self.draft.dark_mode,
                    RectF::new(x, y, w, 22.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
                y += 30.0;
                render_action_button(
                    "opt_sub:CustomThemeWcag",
                    "Custom Theme & WCAG Contrast Editor...",
                    ButtonVariant::Secondary,
                    RectF::new(x, y, 290.0, 26.0),
                    palette,
                    draw_list,
                    &mut bg_hits,
                );
            }
            OptionsTab::AdvancedAutomation => {
                for (id, lbl, val) in [
                    (
                        "opt_tog:auto_update",
                        "Automatically check for GitHub updates",
                        self.draft.auto_check_updates,
                    ),
                    (
                        "opt_tog:crash_mon",
                        "Enable out-of-process crash recovery watchdog",
                        self.draft.crash_monitor_enabled,
                    ),
                    (
                        "opt_tog:remote_web",
                        "Enable LAN Remote Web UI & REST API",
                        self.draft.remote_web_enabled,
                    ),
                    (
                        "opt_tog:virus_check",
                        "Run external antivirus scanner on completed files",
                        self.draft.enable_virus_check,
                    ),
                ] {
                    render_draft_toggle(
                        id,
                        lbl,
                        val,
                        RectF::new(x, y, w, 22.0),
                        palette,
                        draw_list,
                        &mut bg_hits,
                    );
                    y += 24.0;
                }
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

        if let Some(sub) = self.active_sub_modal {
            draw_list.fill_rect(
                bounds,
                ThemeColor::with_alpha(ColorToken::BackgroundMain, 0.70),
            );
            let sub_bounds = bounds.inset(
                (bounds.width * 0.08).clamp(20.0, 48.0),
                (bounds.height * 0.08).clamp(20.0, 44.0),
            );
            match sub {
                OptionsSubModalKind::SiteLogin => {
                    self.site_login_modal
                        .render_into(sub_bounds, palette, draw_list, hits)?;
                }
                OptionsSubModalKind::CategoryEditor => {
                    self.category_modal
                        .render_into(sub_bounds, palette, draw_list, hits)?;
                }
                OptionsSubModalKind::ProxyBypass => {
                    self.proxy_bypass_modal
                        .render_into(sub_bounds, palette, draw_list, hits)?;
                }
                OptionsSubModalKind::FileTypesExclusions => {
                    self.filetypes_modal
                        .render_into(sub_bounds, palette, draw_list, hits)?;
                }
                OptionsSubModalKind::DebridAccount => {
                    self.debrid_modal
                        .render_into(sub_bounds, palette, draw_list, hits)?;
                }
                OptionsSubModalKind::BrowserIntegration => {
                    self.browser_modal
                        .render_into(sub_bounds, palette, draw_list, hits)?;
                }
                OptionsSubModalKind::CustomThemeWcag => {
                    self.custom_theme_modal
                        .render_into(sub_bounds, palette, draw_list, hits)?;
                }
            }
        }

        Ok(())
    }
}

fn render_draft_toggle(
    action_id: &str,
    label: &str,
    checked: bool,
    rect: RectF,
    palette: &ThemePaletteRuntime,
    draw_list: &mut DrawList,
    hits: &mut Option<&mut Vec<DialogHit>>,
) {
    let cb = Checkbox::new(action_id, label, checked);
    cb.build_draw_list(rect, palette, draw_list);
    super::record_action_hit(hits, rect, action_id);
}

#[allow(dead_code)]
#[inline]
const fn yes_no(v: bool) -> &'static str {
    if v { "Enabled" } else { "Disabled" }
}
