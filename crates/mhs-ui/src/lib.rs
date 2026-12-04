//! Layer 3 native Win32 + Direct2D 1.1 + DirectWrite + taffy flexbox desktop UI with automatic WARP fallback.

// Consumed by Task 6.2 (`widgets/`) and Task 6.3 (`windows/`); keep manifest lint clean.
use mhs_app as _;
use taffy as _;

pub mod chrome_window;
pub mod d2d_device;
pub mod font_cache;
pub mod theme_runtime;

pub use chrome_window::{
    CaptionButton, CaptionLayout, ChromeAction, ChromeHitZone, ChromeWindow, ChromeWindowConfig,
    DEFAULT_CAPTION_BUTTON_WIDTH_DIP, DEFAULT_CAPTION_HEIGHT_DIP, DEFAULT_RESIZE_BORDER_DIP,
    PointPx, RectPx, classify_nc_hit_test, compute_caption_layout, is_background_minimize_hotkey,
    maximized_work_rect_inset, scale_dip_to_px_for_dpi,
};
pub use d2d_device::{
    BrushCache, D2dDeviceManager, DEFAULT_DPI, HwndRenderTarget, color_from_rgba_u32,
    color_to_rgba_u32,
};
pub use font_cache::{
    FONT_FAMILY_SEGOE_UI, FONT_FAMILY_SEGOE_UI_VARIABLE, FontCache, TextAlignment, TextMetrics,
    TextStyle, contains_rtl_script,
};
pub use theme_runtime::{
    ColorToken, MAX_UI_SCALE_PERCENT, MIN_UI_SCALE_PERCENT, ThemePaletteRuntime, blend_rgb,
};
