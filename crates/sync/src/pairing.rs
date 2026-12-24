//! Five-minute, in-memory, single-use QR & 6-digit short-code grants. No secret is persisted or formatted for logs.
use crate::device_trust::{EnableGate, Result, TrustError};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::{RngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PairingQr {
    pub schema_version: u32,
    pub endpoint: String,
    pub certificate_der: String,
    pub certificate_sha256: String,
    pub token: String,
    #[serde(default)]
    pub short_code: String,
    pub expires_in_seconds: u32,
}
struct Window {
    digest: [u8; 32],
    short_digest: [u8; 32],
    deadline: Instant,
    attempts: u8,
}
pub struct PairingWindow {
    current: Mutex<Option<Window>>,
    gate: EnableGate,
}

fn ct_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter()
        .zip(b.iter())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

fn generate_short_code() -> String {
    const RANGE: u32 = 1_000_000;
    const LIMIT: u32 = (u32::MAX / RANGE) * RANGE;
    let mut bytes = [0u8; 4];
    loop {
        OsRng.fill_bytes(&mut bytes);
        let raw = u32::from_le_bytes(bytes);
        if raw >= LIMIT {
            continue;
        }
        let code = raw % RANGE;
        // Reject trivial all-identical digits (000000, 111111, ..., 999999).
        if code % 111_111 == 0 {
            continue;
        }
        return format!("{code:06}");
    }
}

fn normalize_short_code(input: &str) -> Option<String> {
    let cleaned: String = input
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '\t' | '\r' | '\n'))
        .collect();
    if cleaned.len() == 6 && cleaned.bytes().all(|b| b.is_ascii_digit()) {
        Some(cleaned)
    } else {
        None
    }
}

impl PairingWindow {
    pub fn new(gate: EnableGate) -> Self {
        Self {
            current: Mutex::new(None),
            gate,
        }
    }
    pub fn issue(&self, endpoint: String, certificate: &[u8]) -> Result<PairingQr> {
        self.issue_at(endpoint, certificate, Instant::now())
    }
    fn issue_at(&self, endpoint: String, certificate: &[u8], now: Instant) -> Result<PairingQr> {
        if !(self.gate)() {
            return Err(TrustError::Rejected);
        }
        let mut token = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(token.as_mut());
        let encoded = URL_SAFE_NO_PAD.encode(token.as_ref());
        let digest = Sha256::digest(encoded.as_bytes()).into();
        let short_code = generate_short_code();
        let short_digest = Sha256::digest(short_code.as_bytes()).into();
        *self.current.lock().map_err(|_| TrustError::Storage)? = Some(Window {
            digest,
            short_digest,
            deadline: now + Duration::from_secs(300),
            attempts: 0,
        });
        Ok(PairingQr {
            schema_version: 1,
            endpoint,
            certificate_der: URL_SAFE_NO_PAD.encode(certificate),
            certificate_sha256: format!("{:x}", Sha256::digest(certificate)),
            token: encoded,
            short_code,
            expires_in_seconds: 300,
        })
    }
    pub fn is_active(&self) -> bool {
        self.is_active_at(Instant::now())
    }
    fn is_active_at(&self, now: Instant) -> bool {
        if !(self.gate)() {
            return false;
        }
        let Ok(slot) = self.current.lock() else {
            return false;
        };
        slot.as_ref()
            .is_some_and(|w| now < w.deadline && w.attempts < 8)
    }
    /// Consumed even if trust persistence subsequently fails. A new explicit QR/code is required.
    pub(crate) fn consume(&self, token: &str) -> Result<()> {
        self.consume_at(token, Instant::now())
    }
    fn consume_at(&self, token: &str, now: Instant) -> Result<()> {
        let mut slot = self.current.lock().map_err(|_| TrustError::Storage)?;
        let Some(window) = slot.as_mut() else {
            return Err(TrustError::Rejected);
        };
        window.attempts = window.attempts.saturating_add(1);
        let supplied: [u8; 32] = Sha256::digest(token.as_bytes()).into();
        let full_match = token.len() == 43 && ct_eq(&window.digest, &supplied);
        let normalized_short = normalize_short_code(token);
        let short_supplied: [u8; 32] = Sha256::digest(
            normalized_short
                .as_deref()
                .unwrap_or("")
                .as_bytes(),
        )
        .into();
        let short_match =
            normalized_short.is_some() && ct_eq(&window.short_digest, &short_supplied);
        let valid = (self.gate)()
            && now < window.deadline
            && window.attempts <= 8
            && (full_match || short_match);
        if valid || now >= window.deadline || window.attempts >= 8 {
            *slot = None;
        }
        if valid {
            Ok(())
        } else {
            Err(TrustError::Rejected)
        }
    }
    pub fn close(&self) {
        if let Ok(mut current) = self.current.lock() {
            *current = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    #[test]
    fn expiry_replay_and_attempt_budget_are_monotonic() {
        let w = PairingWindow::new(Arc::new(|| true));
        let now = Instant::now();
        assert!(!w.is_active_at(now));
        let qr = w.issue_at("127.0.0.1:1".into(), b"cert", now).unwrap();
        assert!(w.is_active_at(now));
        assert!(!w.is_active_at(now + Duration::from_secs(300)));
        assert_eq!(qr.short_code.len(), 6);
        assert!(qr.short_code.bytes().all(|b| b.is_ascii_digit()));
        assert!(
            w.consume_at(&qr.token, now + Duration::from_secs(300))
                .is_err()
        );
        let qr = w.issue_at("127.0.0.1:1".into(), b"cert", now).unwrap();
        w.consume_at(&qr.token, now).unwrap();
        assert!(!w.is_active_at(now));
        assert!(w.consume_at(&qr.token, now).is_err());
        assert!(w.consume_at(&qr.short_code, now).is_err());
        let qr = w.issue_at("127.0.0.1:1".into(), b"cert", now).unwrap();
        for _ in 0..8 {
            assert!(w.consume_at("wrong", now).is_err());
        }
        assert!(!w.is_active_at(now));
        assert!(w.consume_at(&qr.token, now).is_err());
        assert!(w.consume_at(&qr.short_code, now).is_err());
    }

    #[test]
    fn short_code_supports_formatted_input_single_use_and_non_trivial_digits() {
        let w = PairingWindow::new(Arc::new(|| true));
        let now = Instant::now();
        for _ in 0..32 {
            let code = generate_short_code();
            assert_eq!(code.len(), 6);
            assert!(code.bytes().all(|b| b.is_ascii_digit()));
            let first = code.as_bytes()[0];
            assert!(
                code.as_bytes().iter().any(|&b| b != first),
                "trivial repeated code generated: {code}"
            );
        }
        // Formatted short code with hyphen/spaces succeeds and consumes window atomically.
        let qr = w.issue_at("127.0.0.1:1".into(), b"cert", now).unwrap();
        let formatted = format!(" {} - {} ", &qr.short_code[..3], &qr.short_code[3..]);
        assert!(w.is_active_at(now));
        w.consume_at(&formatted, now).unwrap();
        assert!(!w.is_active_at(now));
        // Neither short code nor 43-char token can replay after consumption.
        assert!(w.consume_at(&qr.short_code, now).is_err());
        assert!(w.consume_at(&qr.token, now).is_err());
    }
}
