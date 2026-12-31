//! Local panel login. One account is stored in `<data>/login.json`.
//!
//! This protects the panel window only on this PC. It is not a remote login:
//! the panel does not listen on the network for it. The password is stored as a
//! salted, iterated SHA-256 hash, never in plain text.

use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const ITERATIONS: u32 = 120_000;
const MIN_PASSWORD: usize = 4;
const MAX_USERNAME: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Account {
    pub username: String,
    /// Hex-encoded random salt.
    pub salt: String,
    /// Hex-encoded hash of the password.
    pub hash: String,
    pub iterations: u32,
}

pub fn load(path: &Path) -> Option<Account> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

#[allow(dead_code)]
pub fn save(path: &Path, account: &Account) -> Result<()> {
    let text = serde_json::to_string_pretty(account)?;
    std::fs::write(path, text).with_context(|| format!("cannot write {}", path.display()))
}

/// Creates the account. Checks the name and the password length first.
#[allow(dead_code)]
pub fn create(username: &str, password: &str) -> Result<Account> {
    let username = username.trim();
    if username.is_empty() {
        bail!("Enter a user name.");
    }
    if username.chars().count() > MAX_USERNAME {
        bail!("The user name is too long (max {MAX_USERNAME} characters).");
    }
    if password.chars().count() < MIN_PASSWORD {
        bail!("The password must have at least {MIN_PASSWORD} characters.");
    }
    let mut salt = [0u8; 16];
    getrandom::getrandom(&mut salt).map_err(|err| anyhow::anyhow!("no random source: {err}"))?;
    let salt_hex = to_hex(&salt);
    Ok(Account {
        username: username.to_string(),
        hash: hash_password(&salt_hex, password, ITERATIONS),
        salt: salt_hex,
        iterations: ITERATIONS,
    })
}

/// Checks a user name and password against the stored account.
#[allow(dead_code)]
pub fn verify(account: &Account, username: &str, password: &str) -> bool {
    if username.trim() != account.username {
        // Still hash, so a wrong name takes about as long as a wrong password.
        let _ = hash_password(&account.salt, password, account.iterations);
        return false;
    }
    let candidate = hash_password(&account.salt, password, account.iterations);
    constant_time_eq(candidate.as_bytes(), account.hash.as_bytes())
}

fn hash_password(salt_hex: &str, password: &str, iterations: u32) -> String {
    let mut state = Sha256::digest(format!("{salt_hex}:{password}").as_bytes()).to_vec();
    for _ in 0..iterations {
        let mut hasher = Sha256::new();
        hasher.update(&state);
        hasher.update(salt_hex.as_bytes());
        hasher.update(password.as_bytes());
        state = hasher.finalize().to_vec();
    }
    to_hex(&state)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_is_checked_and_not_stored_in_plain_text() {
        let account = create("ExMarius", "secret1").unwrap();
        assert!(!account.hash.contains("secret1"));
        assert!(verify(&account, "ExMarius", "secret1"));
        assert!(!verify(&account, "ExMarius", "secret2"));
        assert!(!verify(&account, "someone", "secret1"));
    }

    #[test]
    fn same_password_gets_different_salts() {
        let a = create("user", "pass1234").unwrap();
        let b = create("user", "pass1234").unwrap();
        assert_ne!(a.salt, b.salt);
        assert_ne!(a.hash, b.hash);
    }

    #[test]
    fn short_password_and_empty_name_are_refused() {
        assert!(create("", "pass1234").is_err());
        assert!(create("user", "abc").is_err());
    }
}
