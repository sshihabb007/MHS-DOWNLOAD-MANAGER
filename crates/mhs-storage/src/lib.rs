//! Layer 1 v1.2.4-compatible secrets vault, atomic JSON state store, EF2 codec, and theme registry.

pub mod ef2;
pub mod state_store;
pub mod themes;
pub mod vault;

pub use ef2::{Ef2Entry, MAX_EF2_BYTES, export_ef2, parse_ef2};
pub use state_store::StateStore;
pub use themes::{
    MAX_THEME_TOML_BYTES, MIN_PRIMARY_CONTRAST_RATIO, MIN_SECONDARY_CONTRAST_RATIO, RgbColor,
    ThemePreset, ThemeRegistry, parse_custom_theme_toml, validate_wcag_contrast,
};
pub use vault::{
    SecretsVault, VAULT_ENTROPY, generate_random_eight_digit_code, generate_secure_random_hex_token,
};
