use serde::{Deserialize, Deserializer};

/// Strips a leading UTF-8 BOM (`0xEF 0xBB 0xBF`) without allocating.
pub fn strip_utf8_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

/// Deserializes a value where an explicit JSON `null` falls back to `T::default()`.
///
/// Combined with `#[serde(default = "...")]`, this matches C# `DataContractJsonSerializer`
/// semantics where absent keys retain `[OnDeserializing]` defaults while explicit `null`
/// values become empty strings/vectors instead of triggering a parse error.
pub fn deserialize_null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    T: Default + Deserialize<'de>,
    D: Deserializer<'de>,
{
    let opt = Option::<T>::deserialize(deserializer)?;
    Ok(opt.unwrap_or_default())
}
