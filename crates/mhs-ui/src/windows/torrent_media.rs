use std::path::Path;

use mhs_app::{
    AddDownloadRequest, BatchCaptureRequest, BatchLinkEntry, EngineCommand, TorrentInspectSummary,
};
use mhs_core::error::MhsResult;
use mhs_core::models::AppConfig;

use crate::theme_runtime::{ColorToken, ThemePaletteRuntime};
use crate::widgets::{
    Button, ButtonVariant, Checkbox, DrawList, Dropdown, ModalDialogFrame, PieceState, RectF,
    SegmentMapBar, TabItem, TabStrip, TextDrawStyle, TextInput,
};

use super::{
    draw_field_label, draw_kv_row, draw_validation_banner, format_bytes_compact,
    validate_download_url, validate_http_only_url,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum TorrentInspectorTab {
    General = 0,
    Files = 1,
    PeersTrackersPieceMap = 2,
}

#[derive(Debug, Clone)]
pub struct TorrentFileChoice {
    pub index: i32,
    pub relative_path: String,
    pub size_bytes: i64,
    pub selected: bool,
}

#[derive(Debug)]
pub struct TorrentInspectorDialog {
    pub source_input: TextInput,
    pub save_dir_input: TextInput,
    pub rename_input: TextInput,
    pub info_hash_hex: String,
    pub torrent_name: String,
    pub total_bytes: i64,
    pub is_private: bool,
    pub sequential: Checkbox,
    pub keep_seeding: Checkbox,
    pub create_subfolder: Checkbox,
    pub accelerate_via_debrid: Checkbox,
    pub files: Vec<TorrentFileChoice>,
    pub peers: Vec<(String, String)>,
    pub trackers: Vec<(String, String)>,
    pub pieces: Vec<PieceState>,
    pub segment_bar: SegmentMapBar,
    pub tabs: TabStrip,
    pub active_tab: TorrentInspectorTab,
    pub error: Option<String>,
}

impl TorrentInspectorDialog {
    pub fn new(initial_source: &str) -> Self {
        let mut source_input = TextInput::new("tor_src")
            .with_placeholder("magnet:?xt=urn:btih:... or path to .torrent");
        source_input.set_text(initial_source);
        let tabs = TabStrip::new(vec![
            TabItem::new("tor_gen", "General"),
            TabItem::new("tor_files", "Files"),
            TabItem::new("tor_peers", "Peers / Trackers / PieceMap"),
        ]);
        Self {
            source_input,
            save_dir_input: TextInput::new("tor_save").with_placeholder("Save directory"),
            rename_input: TextInput::new("tor_rename").with_placeholder("Optional rename"),
            info_hash_hex: String::new(),
            torrent_name: String::new(),
            total_bytes: -1,
            is_private: false,
            sequential: Checkbox::new("tor_seq", "Sequential piece download", true),
            keep_seeding: Checkbox::new("tor_seed", "Keep seeding after completion", false),
            create_subfolder: Checkbox::new(
                "tor_sub",
                "Create subfolder for multi-file torrent",
                true,
            ),
            accelerate_via_debrid: Checkbox::new(
                "tor_debrid",
                "Accelerate via Debrid Cloud",
                false,
            ),
            files: Vec::new(),
            peers: Vec::new(),
            trackers: Vec::new(),
            pieces: Vec::new(),
            segment_bar: SegmentMapBar::new(),
            tabs,
            active_tab: TorrentInspectorTab::General,
            error: None,
        }
    }

    pub fn select_tab(&mut self, tab: TorrentInspectorTab) {
        self.active_tab = tab;
        let _ = self
            .tabs
            .select(tab as usize, RectF::new(0.0, 0.0, 620.0, 32.0));
    }

    pub fn load_summary(&mut self, summary: &TorrentInspectSummary) {
        self.torrent_name = summary.name.clone();
        self.info_hash_hex = summary.info_hash_hex.clone();
        self.total_bytes = summary.total_bytes;
        self.is_private = summary.is_private;
        self.rename_input.set_text(&summary.name);
        self.files = summary
            .files
            .iter()
            .map(|f| TorrentFileChoice {
                index: f.index as i32,
                relative_path: f.relative_path.clone(),
                size_bytes: f.size_bytes,
                selected: true,
            })
            .collect();
    }

    pub fn selected_file_indices(&self) -> Vec<i32> {
        if self.files.is_empty() || self.files.iter().all(|f| f.selected) {
            return Vec::new();
        }
        self.files
            .iter()
            .filter(|f| f.selected)
            .map(|f| f.index)
            .collect()
    }

    pub fn to_engine_command(
        &mut self,
        start_immediately: bool,
        cfg: &AppConfig,
    ) -> Result<EngineCommand, String> {
        let src = self.source_input.text().trim();
        let validated = if src.to_ascii_lowercase().starts_with("magnet:?")
            || src.to_ascii_lowercase().starts_with("http://")
            || src.to_ascii_lowercase().starts_with("https://")
        {
            validate_download_url(src)?
        } else if !src.is_empty() && !src.chars().any(|c| c.is_control()) {
            src.to_string()
        } else {
            let err = "Enter a valid magnet:? URI or .torrent path".to_string();
            self.error = Some(err.clone());
            return Err(err);
        };

        if !self.files.is_empty() && self.files.iter().all(|f| !f.selected) {
            let err = "Select at least one file inside the torrent".to_string();
            self.error = Some(err.clone());
            return Err(err);
        }

        let save_dir = self.save_dir_input.text().trim();
        let file_name = self.rename_input.text().trim();
        self.error = None;

        Ok(EngineCommand::add_download(AddDownloadRequest {
            url: validated,
            file_name: (!file_name.is_empty()).then(|| file_name.to_string()),
            save_directory: (!save_dir.is_empty()).then(|| save_dir.to_string()),
            category: Some("Torrents".to_string()),
            kind: Some("torrent".to_string()),
            start_immediately,
            keep_seeding: Some(self.keep_seeding.checked || cfg.torrent_keep_seeding_default),
            sequential: Some(self.sequential.checked),
            create_subfolder: Some(self.create_subfolder.checked),
            selected_torrent_files: self.selected_file_indices(),
            ..Default::default()
        }))
    }

    pub fn build_draw_list(
        &mut self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "BitTorrent / Magnet Inspector",
            vec![
                Button::new("tor_queue", "Add to Queue", ButtonVariant::Secondary),
                Button::new("tor_start", "Download Now", ButtonVariant::Primary),
                Button::new("tor_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;
        let tab_rect = RectF::new(content.x + 8.0, content.y + 4.0, content.width - 16.0, 32.0);
        self.tabs.build_draw_list(tab_rect, palette, draw_list)?;

        let x = content.x + 14.0;
        let w = content.width - 28.0;
        let mut y = tab_rect.bottom() + 10.0;

        match self.active_tab {
            TorrentInspectorTab::General => {
                draw_field_label(draw_list, RectF::new(x, y, 120.0, 24.0), "Source:");
                self.source_input.build_draw_list(
                    RectF::new(x + 126.0, y, w - 126.0, 24.0),
                    palette,
                    draw_list,
                );
                y += 30.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Info-Hash:",
                    if self.info_hash_hex.is_empty() {
                        "Pending"
                    } else {
                        &self.info_hash_hex
                    },
                );
                y += 22.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Total / Private:",
                    &format!(
                        "{} | {}",
                        format_bytes_compact(self.total_bytes),
                        if self.is_private {
                            "Private (BEP-27)"
                        } else {
                            "Public"
                        }
                    ),
                );
                y += 26.0;
                self.sequential
                    .build_draw_list(RectF::new(x, y, w, 22.0), palette, draw_list);
                y += 24.0;
                self.keep_seeding
                    .build_draw_list(RectF::new(x, y, w, 22.0), palette, draw_list);
            }
            TorrentInspectorTab::Files => {
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Files:",
                    &format!("{} files in torrent", self.files.len()),
                );
                y += 24.0;
                for f in self.files.iter().take(10) {
                    draw_kv_row(
                        draw_list,
                        x,
                        y,
                        w,
                        if f.selected { "[x]" } else { "[ ]" },
                        &format!(
                            "{} ({})",
                            f.relative_path,
                            format_bytes_compact(f.size_bytes)
                        ),
                    );
                    y += 20.0;
                }
            }
            TorrentInspectorTab::PeersTrackersPieceMap => {
                self.segment_bar.build_torrent_draw_list(
                    RectF::new(x, y, w, 24.0),
                    &self.pieces,
                    palette,
                    draw_list,
                );
                y += 32.0;
                draw_kv_row(
                    draw_list,
                    x,
                    y,
                    w,
                    "Peers / Trackers:",
                    &format!(
                        "{} peers | {} trackers",
                        self.peers.len(),
                        self.trackers.len()
                    ),
                );
            }
        }
        if let Some(ref e) = self.error {
            draw_validation_banner(
                draw_list,
                RectF::new(x, content.bottom() - 26.0, w, 22.0),
                e,
                true,
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct CreateTorrentDialog {
    pub source_path_input: TextInput,
    pub output_path_input: TextInput,
    pub piece_size_bytes: u32,
    pub private_flag: Checkbox,
    pub trackers: Vec<String>,
    pub webseeds: Vec<String>,
    pub new_tracker_input: TextInput,
    pub error: Option<String>,
}

impl Default for CreateTorrentDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl CreateTorrentDialog {
    pub fn new() -> Self {
        Self {
            source_path_input: TextInput::new("ctor_src").with_placeholder("Source file or folder"),
            output_path_input: TextInput::new("ctor_out").with_placeholder("Output .torrent path"),
            piece_size_bytes: 262_144,
            private_flag: Checkbox::new("ctor_priv", "Private torrent (disable DHT/PEX)", false),
            trackers: vec!["udp://tracker.opentrackr.org:1337/announce".to_string()],
            webseeds: Vec::new(),
            new_tracker_input: TextInput::new("ctor_trk").with_placeholder("Tracker announce URL"),
            error: None,
        }
    }

    pub fn validate(&mut self) -> Result<(), String> {
        let src = self.source_path_input.text().trim();
        let out = self.output_path_input.text().trim();
        if src.is_empty() || out.is_empty() {
            let err = "Source path and output .torrent path are required".to_string();
            self.error = Some(err.clone());
            return Err(err);
        }
        if !self.piece_size_bytes.is_power_of_two()
            || !(16_384..=16_777_216).contains(&self.piece_size_bytes)
        {
            let err = "Piece size must be a power of 2 between 16 KiB and 16 MiB".to_string();
            self.error = Some(err.clone());
            return Err(err);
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
            "Create .torrent File",
            vec![
                Button::new("ctor_ok", "Create .torrent", ButtonVariant::Primary),
                Button::new("ctor_cancel", "Cancel", ButtonVariant::Ghost),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;
        let x_lbl = content.x + 14.0;
        let x_val = content.x + 136.0;
        let w = (content.width - 150.0).max(140.0);
        let mut y = content.y + 14.0;

        draw_field_label(draw_list, RectF::new(x_lbl, y, 116.0, 24.0), "Source Path:");
        self.source_path_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        y += 32.0;
        draw_field_label(draw_list, RectF::new(x_lbl, y, 116.0, 24.0), "Output File:");
        self.output_path_input
            .build_draw_list(RectF::new(x_val, y, w, 24.0), palette, draw_list);
        y += 32.0;
        draw_kv_row(
            draw_list,
            x_lbl,
            y,
            content.width - 28.0,
            "Piece Size / Trackers:",
            &format!(
                "{} KiB | {} trackers",
                self.piece_size_bytes / 1024,
                self.trackers.len()
            ),
        );
        y += 26.0;
        self.private_flag.build_draw_list(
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum MediaHelpersTab {
    VideoExtractor = 0,
    GalleryExtractor = 1,
    ManagedHelpers = 2,
}

#[derive(Debug, Clone)]
pub struct ManagedHelperStatusRow {
    pub tool_name: String,
    pub exe_name: String,
    pub installed: bool,
    pub local_path: String,
}

#[derive(Debug)]
pub struct MediaHelpersDialog {
    pub tabs: TabStrip,
    pub active_tab: MediaHelpersTab,
    pub video_url_input: TextInput,
    pub subtitle_langs_input: TextInput,
    pub embed_subtitles: Checkbox,
    pub embed_chapters: Checkbox,
    pub audio_format_dropdown: Dropdown,
    pub gallery_url_input: TextInput,
    pub discovered_items: Vec<(String, String, bool)>,
    pub helper_rows: Vec<ManagedHelperStatusRow>,
    pub status_message: String,
    pub error: Option<String>,
}

impl MediaHelpersDialog {
    pub fn new(base_dir: &Path) -> Self {
        let tabs = TabStrip::new(vec![
            TabItem::new("med_yt", "YouTube / Video Extractor"),
            TabItem::new("med_gal", "Gallery / Bulk Media"),
            TabItem::new("med_hlp", "Managed Helpers"),
        ]);
        let tools_dir = base_dir.join("tools");
        let helper_rows = ["yt-dlp", "ffmpeg", "deno", "gallery-dl"]
            .into_iter()
            .map(|name| {
                let exe = format!("{name}.exe");
                let path = tools_dir.join(&exe);
                let installed = path.is_file();
                ManagedHelperStatusRow {
                    tool_name: name.to_string(),
                    exe_name: exe,
                    installed,
                    local_path: path.to_string_lossy().into_owned(),
                }
            })
            .collect();

        let audio_opts = vec![
            "Keep Video+Audio (MP4)".to_string(),
            "mp3".to_string(),
            "m4a".to_string(),
            "opus".to_string(),
            "wav".to_string(),
        ];
        Self {
            tabs,
            active_tab: MediaHelpersTab::VideoExtractor,
            video_url_input: TextInput::new("med_vid_url")
                .with_placeholder("https://www.youtube.com/watch?v=..."),
            subtitle_langs_input: TextInput::new("med_sub_langs"),
            embed_subtitles: Checkbox::new("med_sub_emb", "Embed subtitles", true),
            embed_chapters: Checkbox::new("med_chap_emb", "Embed chapters", true),
            audio_format_dropdown: Dropdown::new("med_aud_fmt", audio_opts),
            gallery_url_input: TextInput::new("med_gal_url")
                .with_placeholder("https://example.org/gallery/"),
            discovered_items: Vec::new(),
            helper_rows,
            status_message: "Select a helper to install/update with SHA-256 verification."
                .to_string(),
            error: None,
        }
    }

    pub fn select_tab(&mut self, tab: MediaHelpersTab) {
        self.active_tab = tab;
        let _ = self
            .tabs
            .select(tab as usize, RectF::new(0.0, 0.0, 680.0, 32.0));
    }

    pub fn validate_current_url(&mut self) -> Result<String, String> {
        let raw = match self.active_tab {
            MediaHelpersTab::GalleryExtractor => self.gallery_url_input.text(),
            _ => self.video_url_input.text(),
        };
        validate_http_only_url(raw).inspect_err(|e| {
            self.error = Some(e.clone());
        })
    }

    pub fn to_engine_command(&mut self) -> Result<EngineCommand, String> {
        if !self.discovered_items.is_empty() {
            let links: Vec<BatchLinkEntry> = self
                .discovered_items
                .iter()
                .filter(|(_, _, checked)| *checked)
                .map(|(url, title, _)| BatchLinkEntry {
                    url: url.clone(),
                    text: title.clone(),
                    ..Default::default()
                })
                .collect();
            if !links.is_empty() {
                return Ok(EngineCommand::add_batch(BatchCaptureRequest {
                    links,
                    start_immediately: true,
                    ..Default::default()
                }));
            }
        }
        let url = self.validate_current_url()?;
        let is_gallery = self.active_tab == MediaHelpersTab::GalleryExtractor;
        let audio_only = self.audio_format_dropdown.selected_index().unwrap_or(0) > 0;
        self.error = None;
        Ok(EngineCommand::add_download(AddDownloadRequest {
            url,
            kind: Some(if is_gallery { "gallery" } else { "ytdlp" }.to_string()),
            audio_only,
            start_immediately: true,
            ..Default::default()
        }))
    }

    pub fn build_draw_list(
        &mut self,
        bounds: RectF,
        palette: &ThemePaletteRuntime,
        draw_list: &mut DrawList,
    ) -> MhsResult<()> {
        let frame = ModalDialogFrame::new(
            "Video / Gallery Extractor & Managed Helpers",
            vec![
                Button::new("med_fetch", "Fetch Info", ButtonVariant::Secondary),
                Button::new("med_dl", "Download Checked", ButtonVariant::Primary),
                Button::new("med_close", "Close", ButtonVariant::Ghost),
            ],
        );
        let (content, _) = frame.build_draw_list(bounds, palette, draw_list)?;
        let tab_rect = RectF::new(content.x + 8.0, content.y + 4.0, content.width - 16.0, 32.0);
        self.tabs.build_draw_list(tab_rect, palette, draw_list)?;

        let x = content.x + 14.0;
        let w = content.width - 28.0;
        let mut y = tab_rect.bottom() + 10.0;

        match self.active_tab {
            MediaHelpersTab::VideoExtractor => {
                draw_field_label(draw_list, RectF::new(x, y, 120.0, 24.0), "Video URL:");
                self.video_url_input.build_draw_list(
                    RectF::new(x + 126.0, y, w - 126.0, 24.0),
                    palette,
                    draw_list,
                );
                y += 32.0;
                self.embed_subtitles.build_draw_list(
                    RectF::new(x, y, 150.0, 22.0),
                    palette,
                    draw_list,
                );
                self.embed_chapters.build_draw_list(
                    RectF::new(x + 160.0, y, 150.0, 22.0),
                    palette,
                    draw_list,
                );
                self.audio_format_dropdown.build_draw_list(
                    RectF::new(x + 320.0, y, (w - 320.0).max(120.0), 24.0),
                    palette,
                    draw_list,
                );
            }
            MediaHelpersTab::GalleryExtractor => {
                draw_field_label(draw_list, RectF::new(x, y, 120.0, 24.0), "Gallery URL:");
                self.gallery_url_input.build_draw_list(
                    RectF::new(x + 126.0, y, w - 126.0, 24.0),
                    palette,
                    draw_list,
                );
            }
            MediaHelpersTab::ManagedHelpers => {
                for helper in &self.helper_rows {
                    draw_kv_row(
                        draw_list,
                        x,
                        y,
                        w,
                        &helper.exe_name,
                        if helper.installed {
                            "Installed & Ready"
                        } else {
                            "Not Installed (Click Install)"
                        },
                    );
                    y += 24.0;
                }
                draw_list.draw_text(
                    RectF::new(x, y + 6.0, w, 22.0),
                    &self.status_message,
                    TextDrawStyle::default().with_size(11.5),
                    ColorToken::TextSecondary,
                );
            }
        }
        if let Some(ref e) = self.error {
            draw_validation_banner(
                draw_list,
                RectF::new(x, content.bottom() - 26.0, w, 22.0),
                e,
                true,
            );
        }
        Ok(())
    }
}
