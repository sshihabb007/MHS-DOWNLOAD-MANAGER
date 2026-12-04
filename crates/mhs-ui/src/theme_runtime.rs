use mhs_core::error::MhsResult;
use mhs_storage::{RgbColor, ThemePreset, ThemeRegistry, parse_custom_theme_toml};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;

/// Minimum allowed UI scale percentage (`90%`).
pub const MIN_UI_SCALE_PERCENT: i32 = 90;

/// Maximum allowed UI scale percentage (`200%`).
pub const MAX_UI_SCALE_PERCENT: i32 = 200;

/// Semantic color token identifiers resolved exclusively through [`ThemePaletteRuntime`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum ColorToken {
    BackgroundMain = 0,
    BackgroundCard = 1,
    BackgroundSidebar = 2,
    AccentPrimary = 3,
    TextPrimary = 4,
    TextSecondary = 5,
    GridAlternate = 6,
    Border = 7,
    BorderInactive = 8,
    CaptionBackground = 9,
    CaptionDivider = 10,
    CaptionText = 11,
    CaptionMutedText = 12,
    CaptionButtonHover = 13,
    CaptionButtonPressed = 14,
    CaptionBgMinimizeHover = 15,
    CaptionBgMinimizePressed = 16,
    CaptionBgMinimizeArrow = 17,
    CloseHover = 18,
    ClosePressed = 19,
    CloseTextHot = 20,
    AccentCyan = 21,
    AccentGreen = 22,
    AccentAmber = 23,
    AccentRed = 24,
}

impl ColorToken {
    const COUNT: usize = 25;

    #[inline]
    const fn index(self) -> usize {
        self as usize
    }
}

/// Pre-computed Direct2D `D2D1_COLOR_F` and Win32 `COLORREF` theme runtime built from any
/// [`ThemePreset`] (all 10 built-in presets or validated custom TOML themes) plus a UI scale
/// clamped to `90..=200`.
#[derive(Debug, Clone)]
pub struct ThemePaletteRuntime {
    preset: ThemePreset,
    is_dark: bool,
    scale_percent: i32,
    rgbs: [RgbColor; ColorToken::COUNT],
    d2d_colors: [D2D1_COLOR_F; ColorToken::COUNT],
    colorrefs: [u32; ColorToken::COUNT],
    rgba_u32s: [u32; ColorToken::COUNT],
}

impl ThemePaletteRuntime {
    /// Builds a runtime palette from a validated [`ThemePreset`] and UI scale percentage.
    pub fn from_preset(preset: ThemePreset, scale_percent: i32) -> Self {
        let is_dark = preset.is_dark();
        let clamped_scale = clamp_scale_percent(scale_percent);
        let rgbs = derive_token_rgbs(&preset, is_dark);

        let mut d2d_colors = [D2D1_COLOR_F::default(); ColorToken::COUNT];
        let mut colorrefs = [0u32; ColorToken::COUNT];
        let mut rgba_u32s = [0u32; ColorToken::COUNT];

        for i in 0..ColorToken::COUNT {
            let rgb = rgbs[i];
            let [r, g, b, a] = rgb.to_f32_rgba();
            d2d_colors[i] = D2D1_COLOR_F { r, g, b, a };
            colorrefs[i] = rgb.to_colorref();
            rgba_u32s[i] =
                ((rgb.r as u32) << 24) | ((rgb.g as u32) << 16) | ((rgb.b as u32) << 8) | 0xFF;
        }

        Self {
            preset,
            is_dark,
            scale_percent: clamped_scale,
            rgbs,
            d2d_colors,
            colorrefs,
            rgba_u32s,
        }
    }

    /// Resolves `theme_name` from `registry` (custom TOML first, then built-in presets,
    /// defaulting to `"Obsidian Dark"`).
    pub fn from_registry(registry: &ThemeRegistry, theme_name: &str, scale_percent: i32) -> Self {
        let preset = registry.resolve(theme_name);
        Self::from_preset(preset, scale_percent)
    }

    /// Parses and validates a custom TOML theme document into a [`ThemePaletteRuntime`].
    pub fn from_toml(fallback_name: &str, toml_text: &str, scale_percent: i32) -> MhsResult<Self> {
        let preset = parse_custom_theme_toml(fallback_name, toml_text)?;
        Ok(Self::from_preset(preset, scale_percent))
    }

    /// Returns the underlying [`ThemePreset`].
    pub fn preset(&self) -> &ThemePreset {
        &self.preset
    }

    /// Returns the active theme name.
    pub fn theme_name(&self) -> &str {
        &self.preset.name
    }

    /// Returns `true` when the active preset is dark (`background_main` luminance `< 0.5`).
    pub fn is_dark(&self) -> bool {
        self.is_dark
    }

    /// Returns the clamped UI scale percentage in `90..=200`.
    pub fn scale_percent(&self) -> i32 {
        self.scale_percent
    }

    /// Returns the UI scale multiplier (`scale_percent as f32 / 100.0`, in `0.90..=2.00`).
    pub fn scale_factor(&self) -> f32 {
        self.scale_percent as f32 / 100.0
    }

    /// Updates the UI scale percentage, clamped to `90..=200`.
    pub fn set_scale_percent(&mut self, scale_percent: i32) {
        self.scale_percent = clamp_scale_percent(scale_percent);
    }

    /// Scales a DIP value by the active UI scale factor.
    pub fn scaled_dip(&self, dip: f32) -> f32 {
        dip * self.scale_factor()
    }

    /// Returns the raw [`RgbColor`] for `token`.
    #[inline]
    pub fn rgb(&self, token: ColorToken) -> RgbColor {
        self.rgbs[token.index()]
    }

    /// Returns the pre-computed Direct2D `D2D1_COLOR_F` for `token`.
    #[inline]
    pub fn color(&self, token: ColorToken) -> D2D1_COLOR_F {
        self.d2d_colors[token.index()]
    }

    /// Returns the pre-computed Win32 `COLORREF` (`0x00BBGGRR`) for `token`.
    #[inline]
    pub fn colorref(&self, token: ColorToken) -> u32 {
        self.colorrefs[token.index()]
    }

    /// Returns the packed `0xRRGGBBAA` key for `BrushCache`.
    #[inline]
    pub fn rgba_u32(&self, token: ColorToken) -> u32 {
        self.rgba_u32s[token.index()]
    }
}

#[inline]
fn clamp_scale_percent(scale_percent: i32) -> i32 {
    scale_percent.clamp(MIN_UI_SCALE_PERCENT, MAX_UI_SCALE_PERCENT)
}

fn derive_token_rgbs(preset: &ThemePreset, is_dark: bool) -> [RgbColor; ColorToken::COUNT] {
    let border = blend_rgb(
        preset.background_card,
        preset.text_secondary,
        if is_dark { 0.22 } else { 0.35 },
    );
    let border_inactive = blend_rgb(border, preset.background_main, 0.35);
    let caption_bg = preset.background_sidebar;
    let caption_hover = blend_rgb(
        caption_bg,
        preset.text_primary,
        if is_dark { 0.12 } else { 0.10 },
    );
    let caption_pressed = blend_rgb(
        caption_bg,
        preset.text_primary,
        if is_dark { 0.20 } else { 0.18 },
    );
    let bg_min_hover = blend_rgb(
        caption_bg,
        preset.accent_primary,
        if is_dark { 0.22 } else { 0.18 },
    );
    let bg_min_pressed = blend_rgb(
        caption_bg,
        preset.accent_primary,
        if is_dark { 0.35 } else { 0.28 },
    );

    let mut out = [preset.background_main; ColorToken::COUNT];
    out[ColorToken::BackgroundMain.index()] = preset.background_main;
    out[ColorToken::BackgroundCard.index()] = preset.background_card;
    out[ColorToken::BackgroundSidebar.index()] = preset.background_sidebar;
    out[ColorToken::AccentPrimary.index()] = preset.accent_primary;
    out[ColorToken::TextPrimary.index()] = preset.text_primary;
    out[ColorToken::TextSecondary.index()] = preset.text_secondary;
    out[ColorToken::GridAlternate.index()] = preset.grid_alternate;
    out[ColorToken::Border.index()] = border;
    out[ColorToken::BorderInactive.index()] = border_inactive;
    out[ColorToken::CaptionBackground.index()] = caption_bg;
    out[ColorToken::CaptionDivider.index()] = border;
    out[ColorToken::CaptionText.index()] = preset.text_primary;
    out[ColorToken::CaptionMutedText.index()] = preset.text_secondary;
    out[ColorToken::CaptionButtonHover.index()] = caption_hover;
    out[ColorToken::CaptionButtonPressed.index()] = caption_pressed;
    out[ColorToken::CaptionBgMinimizeHover.index()] = bg_min_hover;
    out[ColorToken::CaptionBgMinimizePressed.index()] = bg_min_pressed;
    out[ColorToken::CaptionBgMinimizeArrow.index()] = preset.accent_primary;
    out[ColorToken::CloseHover.index()] = RgbColor::new(196, 43, 28);
    out[ColorToken::ClosePressed.index()] = RgbColor::new(168, 34, 24);
    out[ColorToken::CloseTextHot.index()] = RgbColor::new(255, 255, 255);
    out[ColorToken::AccentCyan.index()] = RgbColor::new(56, 189, 248);
    out[ColorToken::AccentGreen.index()] = RgbColor::new(16, 185, 129);
    out[ColorToken::AccentAmber.index()] = RgbColor::new(245, 158, 11);
    out[ColorToken::AccentRed.index()] = RgbColor::new(239, 68, 68);
    out
}

/// Linear RGB channel blend matching `ShihabThemePalette.BlendThemeColor`.
pub fn blend_rgb(a: RgbColor, b: RgbColor, weight_b: f64) -> RgbColor {
    let w = weight_b.clamp(0.0, 1.0);
    let inv = 1.0 - w;
    let r = (f64::from(a.r) * inv + f64::from(b.r) * w).round();
    let g = (f64::from(a.g) * inv + f64::from(b.g) * w).round();
    let bl = (f64::from(a.b) * inv + f64::from(b.b) * w).round();
    RgbColor::new(
        r.clamp(0.0, 255.0) as u8,
        g.clamp(0.0, 255.0) as u8,
        bl.clamp(0.0, 255.0) as u8,
    )
}
