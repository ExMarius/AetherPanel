//! NIP-44 v2 encryption, as used by the Fabric client (`EncryptedPayloads`).
//! Ported from `interop/rust-peer`, which is checked against the Java client in CI.

use anyhow::{Result, anyhow, bail};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chacha20::ChaCha20;
use chacha20::cipher::{KeyIvInit, StreamCipher};
use hkdf::Hkdf;
use hmac::digest::KeyInit;
use hmac::{Hmac, Mac};
use k256::{PublicKey, SecretKey};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

pub(crate) fn conversation_key(secret: &[u8; 32], peer_hex: &str) -> Result<[u8; 32]> {
    let secret_key = SecretKey::from_slice(secret).map_err(|e| anyhow!("bad secret: {e}"))?;
    let peer_bytes = hex_decode(&format!("02{peer_hex}"))?;
    let peer = PublicKey::from_sec1_bytes(&peer_bytes).map_err(|e| anyhow!("bad peer key: {e}"))?;
    let shared = k256::ecdh::diffie_hellman(secret_key.to_nonzero_scalar(), peer.as_affine());
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(b"nip44-v2")?;
    mac.update(shared.raw_secret_bytes());
    Ok(mac.finalize().into_bytes().into())
}

fn message_keys(conversation: &[u8; 32], nonce: &[u8; 32]) -> Result<([u8; 32], [u8; 12], [u8; 32])> {
    let hk = Hkdf::<Sha256>::from_prk(conversation).map_err(|_| anyhow!("bad conversation key"))?;
    let mut okm = [0u8; 76];
    hk.expand(nonce, &mut okm).map_err(|_| anyhow!("hkdf expand failed"))?;
    let mut chacha_key = [0u8; 32];
    chacha_key.copy_from_slice(&okm[0..32]);
    let mut chacha_nonce = [0u8; 12];
    chacha_nonce.copy_from_slice(&okm[32..44]);
    let mut mac_key = [0u8; 32];
    mac_key.copy_from_slice(&okm[44..76]);
    Ok((chacha_key, chacha_nonce, mac_key))
}

/// NIP-44 padded length of an unpadded message of `len` bytes (len >= 1).
pub(crate) fn calc_padded_len(len: usize) -> usize {
    if len <= 32 {
        return 32;
    }
    let n = len - 1;
    let next_power = 1usize << (usize::BITS - n.leading_zeros());
    let chunk = if next_power <= 256 { 32 } else { next_power / 8 };
    chunk * (n / chunk + 1)
}

pub(crate) fn encrypt_with_nonce(plaintext: &str, conversation: &[u8; 32], nonce: &[u8; 32]) -> Result<String> {
    let bytes = plaintext.as_bytes();
    if bytes.is_empty() || bytes.len() > 65_535 {
        bail!("invalid plaintext length");
    }
    let (chacha_key, chacha_nonce, mac_key) = message_keys(conversation, nonce)?;
    let padded = calc_padded_len(bytes.len());
    let mut buffer = vec![0u8; 2 + padded];
    buffer[0..2].copy_from_slice(&(bytes.len() as u16).to_be_bytes());
    buffer[2..2 + bytes.len()].copy_from_slice(bytes);
    ChaCha20::new(&chacha_key.into(), &chacha_nonce.into()).apply_keystream(&mut buffer);
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(&mac_key)?;
    mac.update(nonce);
    mac.update(&buffer);
    let tag = mac.finalize().into_bytes();
    let mut payload = Vec::with_capacity(1 + 32 + buffer.len() + 32);
    payload.push(2u8);
    payload.extend_from_slice(nonce);
    payload.extend_from_slice(&buffer);
    payload.extend_from_slice(&tag);
    Ok(STANDARD.encode(payload))
}

pub(crate) fn encrypt(plaintext: &str, conversation: &[u8; 32]) -> Result<String> {
    let mut nonce = [0u8; 32];
    getrandom::getrandom(&mut nonce).map_err(|e| anyhow!("cannot read OS randomness: {e}"))?;
    encrypt_with_nonce(plaintext, conversation, &nonce)
}

pub(crate) fn decrypt(conversation: &[u8; 32], payload: &str) -> Result<String> {
    let raw = STANDARD.decode(payload).map_err(|e| anyhow!("bad base64: {e}"))?;
    if raw.len() < 99 || raw.len() > 65_603 || raw[0] != 2 {
        bail!("unsupported NIP-44 payload");
    }
    let mut nonce = [0u8; 32];
    nonce.copy_from_slice(&raw[1..33]);
    let body = &raw[33..raw.len() - 32];
    let tag = &raw[raw.len() - 32..];
    let (chacha_key, chacha_nonce, mac_key) = message_keys(conversation, &nonce)?;
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(&mac_key)?;
    mac.update(&nonce);
    mac.update(body);
    mac.verify_slice(tag).map_err(|_| anyhow!("NIP-44 MAC mismatch"))?;
    let mut buffer = body.to_vec();
    ChaCha20::new(&chacha_key.into(), &chacha_nonce.into()).apply_keystream(&mut buffer);
    let len = u16::from_be_bytes([buffer[0], buffer[1]]) as usize;
    if len == 0 || 2 + len > buffer.len() {
        bail!("bad NIP-44 padding");
    }
    Ok(String::from_utf8(buffer[2..2 + len].to_vec())?)
}

fn hex_decode(value: &str) -> Result<Vec<u8>> {
    if value.len() % 2 != 0 {
        bail!("odd hex length");
    }
    (0..value.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&value[i..i + 2], 16).map_err(|e| anyhow!("bad hex: {e}")))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padding_matches_nip44_examples() {
        assert_eq!(calc_padded_len(1), 32);
        assert_eq!(calc_padded_len(32), 32);
        assert_eq!(calc_padded_len(33), 64);
        assert_eq!(calc_padded_len(37), 64);
        assert_eq!(calc_padded_len(65), 96);
        assert_eq!(calc_padded_len(256), 256);
        assert_eq!(calc_padded_len(257), 320);
    }

    #[test]
    fn round_trips_across_padding_sizes() {
        let key = [7u8; 32];
        for size in [1usize, 31, 32, 33, 100, 1000, 65_000] {
            let text = "a".repeat(size);
            let payload = encrypt(&text, &key).expect("encrypt");
            assert_eq!(decrypt(&key, &payload).expect("decrypt"), text);
        }
    }

    #[test]
    fn rejects_tampered_payloads() {
        let key = [9u8; 32];
        let payload = encrypt("hello", &key).expect("encrypt");
        let mut raw = STANDARD.decode(&payload).expect("base64");
        let last = raw.len() - 1;
        raw[last] ^= 1;
        assert!(decrypt(&key, &STANDARD.encode(raw)).is_err());
    }
}
