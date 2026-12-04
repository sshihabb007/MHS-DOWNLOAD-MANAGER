use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use zeroize::{Zeroize, Zeroizing};

/// Strongly typed plaintext secret (never printed in `Debug` and zeroized on drop).
///
/// Distinct from [`SealedSecret`] to prevent the v1.2.4 prefix-collision bug where a
/// plaintext value starting with `"dpapi2:"` bypassed sealing.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct PlainSecret(pub Zeroizing<String>);

impl PlainSecret {
    /// Wraps a plaintext secret string in a zeroizing container.
    pub fn new(s: impl Into<String>) -> Self {
        Self(Zeroizing::new(s.into()))
    }

    /// Exposes the underlying plaintext secret slice.
    pub fn expose(&self) -> &str {
        self.0.as_str()
    }

    /// Consumes the wrapper and returns the inner zeroizing string.
    pub fn into_inner(self) -> Zeroizing<String> {
        self.0
    }

    /// Returns `true` if the plaintext secret is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for PlainSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PlainSecret(\"<redacted>\")")
    }
}

/// Strongly typed sealed/encrypted secret token (e.g. `dpapi2:...` or `aes3:...`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SealedSecret(pub String);

impl SealedSecret {
    /// Wraps a sealed ciphertext string.
    pub fn new(s: impl Into<String>) -> Self {
        Self(s.into())
    }

    /// Returns the sealed ciphertext string slice.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// Consumes the wrapper and returns the inner string.
    pub fn into_inner(self) -> String {
        self.0
    }

    /// Returns `true` if the sealed string is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// In-memory secret holding zeroizing plaintext alongside an optional sealed cache
/// so frequent persistence saves avoid redundant DPAPI `CryptProtectData` syscalls.
#[derive(Clone, Default)]
pub struct SecretString {
    plain: Zeroizing<String>,
    sealed_cache: Option<String>,
}

impl SecretString {
    /// Creates a secret from plaintext with no cached sealed representation.
    pub fn new_plain(s: String) -> Self {
        Self {
            plain: Zeroizing::new(s),
            sealed_cache: None,
        }
    }

    /// Creates a secret from unsealed plaintext and its already-sealed persistence form.
    pub fn from_unsealed_with_cache(plain: String, sealed: String) -> Self {
        Self {
            plain: Zeroizing::new(plain),
            sealed_cache: Some(sealed),
        }
    }

    /// Exposes the in-memory secret string slice.
    pub fn expose(&self) -> &str {
        self.plain.as_str()
    }

    /// Returns the cached sealed string if available.
    pub fn sealed_cache(&self) -> Option<&str> {
        self.sealed_cache.as_deref()
    }

    /// Stores a sealed ciphertext cache entry for fast persistence serialization.
    pub fn set_sealed_cache(&mut self, sealed: String) {
        self.sealed_cache = Some(sealed);
    }

    /// Replaces the plaintext secret and invalidates any cached sealed ciphertext.
    pub fn set_plain(&mut self, plain: String) {
        self.plain.zeroize();
        self.plain = Zeroizing::new(plain);
        self.sealed_cache = None;
    }

    /// Zeroizes the plaintext buffer and clears the sealed cache.
    pub fn clear(&mut self) {
        self.plain.zeroize();
        self.sealed_cache = None;
    }

    /// Returns `true` when the plaintext secret is empty.
    pub fn is_empty(&self) -> bool {
        self.plain.is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString(\"<redacted>\")")
    }
}

impl PartialEq for SecretString {
    fn eq(&self, other: &Self) -> bool {
        self.plain.as_str() == other.plain.as_str()
    }
}

impl Eq for SecretString {}

impl Serialize for SecretString {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.sealed_cache {
            Some(sealed) => serializer.serialize_str(sealed),
            None => serializer.serialize_str(self.plain.as_str()),
        }
    }
}

impl<'de> Deserialize<'de> for SecretString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::new_plain(raw))
    }
}
