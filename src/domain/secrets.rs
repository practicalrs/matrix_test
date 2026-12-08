//! Secret values.

use std::fmt;

/// The passphrase that encrypts a profile's SDK SQLite store.
///
/// It is deliberately awkward to leak: `Debug` prints `<redacted>`, there is
/// no `Display`, no `Clone`, no `Serialize` and no conversion into `String`.
/// The only way to read it is [`StorePassphrase::expose_secret`], used when
/// opening the store and by the session file's (de)serialization in
/// `matrix::session`, which is the only place it is persisted.
pub struct StorePassphrase(String);

impl StorePassphrase {
    /// A new random passphrase: 32 bytes from the thread-local CSPRNG
    /// (ChaCha seeded from the OS), hex-encoded.
    pub fn generate() -> Self {
        let mut bytes = [0u8; 32];
        rand::fill(&mut bytes);
        Self(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Wraps a passphrase read back from the session file. It is taken as
    /// stored, without validation: the store was created with exactly this
    /// value, and changing it would make the store unreadable.
    pub(crate) fn from_persisted(value: String) -> Self {
        Self(value)
    }

    /// The passphrase itself, for opening the store or writing the session
    /// file. Never log or display the result.
    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for StorePassphrase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StorePassphrase(<redacted>)")
    }
}

/// Equality is needed to compare whole sessions in tests and on reload.
impl PartialEq for StorePassphrase {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for StorePassphrase {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_passphrases_are_random_and_long() {
        let a = StorePassphrase::generate();
        let b = StorePassphrase::generate();
        assert_eq!(a.expose_secret().len(), 64);
        assert!(a.expose_secret().chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn debug_does_not_expose_secret() {
        let p = StorePassphrase::from_persisted("test-only-passphrase".to_owned());
        let out = format!("{p:?} {p:#?}");
        assert!(!out.contains("test-only-passphrase"));
        assert!(out.contains("<redacted>"));
    }

    #[test]
    fn explicit_access_returns_the_value() {
        let p = StorePassphrase::from_persisted("test-only-passphrase".to_owned());
        assert_eq!(p.expose_secret(), "test-only-passphrase");
    }
}
