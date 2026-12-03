//! Pairing sessions and short-lived capability tokens.
//!
//! M1 pairing is a 5-minute session with a 6-digit confirmation code. Remote
//! clients exchange the code for an opaque capability token kept in memory.
//! E2EE and long-term device keys are M2 concerns; this module deliberately
//! makes no cryptographic claims beyond TLS transport.

use std::collections::HashMap;
use std::sync::Mutex;

use base64::Engine as _;
use chrono::{DateTime, Duration, Utc};
use rand::Rng as _;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;
use ulid::Ulid;

pub const PAIRING_TTL_SECS: i64 = 300;
pub const CAPABILITY_TTL_SECS: i64 = 15 * 60;
pub const PROTOCOL_VERSION: u32 = 1;

pub const DEFAULT_CAPABILITIES: &[&str] = &[
    "task.read",
    "task.write",
    "task.stop",
    "approval.respond",
    "receipt.read",
    "receipt.undo",
    "memory.read",
    "settings.read",
    "device.read",
];

#[derive(Debug, Error)]
pub enum PairingError {
    #[error("pairing session not found")]
    NotFound,
    #[error("pairing session expired")]
    Expired,
    #[error("pairing code mismatch")]
    CodeMismatch,
    #[error("pairing session already claimed")]
    AlreadyClaimed,
    #[error("invalid or expired capability token")]
    InvalidToken,
    #[error("pairing session is revoked")]
    Revoked,
    #[error("too many pairing attempts")]
    TooManyAttempts,
}

#[derive(Debug, Clone)]
pub struct PairingSession {
    pub sid: String,
    pub code: String,
    pub endpoint: String,
    pub connection_mode: String,
    pub protocol_version: u32,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub claimed: bool,
    pub revoked: bool,
    pub attempts: u32,
    pub device_name: Option<String>,
    pub platform: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PairedClient {
    pub sid: String,
    pub token_hash: String,
    pub name: String,
    pub platform: String,
    pub created_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub capabilities: Vec<String>,
    pub revoked: bool,
}

#[derive(Debug, Clone)]
pub struct ClaimedPairing {
    pub token: String,
    pub sid: String,
    pub expires_at: DateTime<Utc>,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Default)]
struct Inner {
    sessions: HashMap<String, PairingSession>,
    clients: HashMap<String, PairedClient>,
}

/// In-memory pairing manager. The daemon owns one instance.
#[derive(Debug, Default)]
pub struct PairingManager {
    inner: Mutex<Inner>,
}

impl PairingManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create_session(
        &self,
        endpoint: impl Into<String>,
        connection_mode: impl Into<String>,
    ) -> Result<PairingSession, PairingError> {
        let now = Utc::now();
        let sid = format!("pair_{}", Ulid::new());
        let code = generate_code();
        let session = PairingSession {
            sid: sid.clone(),
            code,
            endpoint: endpoint.into(),
            connection_mode: connection_mode.into(),
            protocol_version: PROTOCOL_VERSION,
            created_at: now,
            expires_at: now + Duration::seconds(PAIRING_TTL_SECS),
            claimed: false,
            revoked: false,
            attempts: 0,
            device_name: None,
            platform: None,
        };
        let mut inner = self.lock()?;
        inner.sessions.insert(sid, session.clone());
        Ok(session)
    }

    /// Verify the 6-digit code and return a capability token.
    pub fn claim(
        &self,
        sid: &str,
        code: &str,
        device_name: Option<String>,
        platform: Option<String>,
    ) -> Result<ClaimedPairing, PairingError> {
        let now = Utc::now();
        let mut inner = self.lock()?;
        let session = inner.sessions.get_mut(sid).ok_or(PairingError::NotFound)?;
        if session.revoked {
            return Err(PairingError::Revoked);
        }
        if now >= session.expires_at {
            return Err(PairingError::Expired);
        }
        if session.claimed {
            return Err(PairingError::AlreadyClaimed);
        }
        if session.attempts >= 5 {
            return Err(PairingError::TooManyAttempts);
        }
        session.attempts += 1;
        if !constant_time_eq(session.code.as_bytes(), code.as_bytes()) {
            return Err(PairingError::CodeMismatch);
        }

        session.claimed = true;
        session.device_name = device_name.clone();
        session.platform = platform.clone();

        let token = generate_token();
        let token_hash = hash_token(&token);
        let expires_at = now + Duration::seconds(CAPABILITY_TTL_SECS);
        let capabilities: Vec<String> =
            DEFAULT_CAPABILITIES.iter().map(|s| s.to_string()).collect();
        let client = PairedClient {
            sid: sid.to_owned(),
            token_hash: token_hash.clone(),
            name: device_name.unwrap_or_else(|| "Paired browser".to_owned()),
            platform: platform.unwrap_or_else(|| "web".to_owned()),
            created_at: now,
            last_seen_at: now,
            expires_at,
            capabilities: capabilities.clone(),
            revoked: false,
        };
        inner.clients.insert(token_hash, client);

        Ok(ClaimedPairing {
            token,
            sid: sid.to_owned(),
            expires_at,
            capabilities,
        })
    }

    pub fn authorize(&self, token: &str) -> Result<PairedClient, PairingError> {
        let now = Utc::now();
        let mut inner = self.lock()?;
        let client = inner
            .clients
            .get_mut(&hash_token(token))
            .ok_or(PairingError::InvalidToken)?;
        if client.revoked || now >= client.expires_at {
            return Err(PairingError::InvalidToken);
        }
        client.last_seen_at = now;
        Ok(client.clone())
    }

    pub fn session(&self, sid: &str) -> Result<PairingSession, PairingError> {
        let inner = self.lock()?;
        inner
            .sessions
            .get(sid)
            .cloned()
            .ok_or(PairingError::NotFound)
    }

    pub fn revoke(&self, sid: &str) -> Result<(), PairingError> {
        let mut inner = self.lock()?;
        let session = inner.sessions.get_mut(sid).ok_or(PairingError::NotFound)?;
        session.revoked = true;
        for client in inner.clients.values_mut() {
            if client.sid == sid {
                client.revoked = true;
            }
        }
        Ok(())
    }

    pub fn clients(&self) -> Result<Vec<PairedClient>, PairingError> {
        let inner = self.lock()?;
        Ok(inner.clients.values().cloned().collect())
    }

    pub fn latest_session(&self) -> Result<Option<PairingSession>, PairingError> {
        let inner = self.lock()?;
        Ok(inner
            .sessions
            .values()
            .max_by_key(|session| session.created_at)
            .cloned())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>, PairingError> {
        self.inner.lock().map_err(|_| PairingError::InvalidToken)
    }
}

pub fn generate_code() -> String {
    let mut rng = rand::rng();
    format!("{:06}", rng.random_range(0..1_000_000u32))
}

pub fn generate_token() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.ct_eq(right).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_create_and_claim() {
        let manager = PairingManager::new();
        let session = manager
            .create_session("https://example.test", "named")
            .unwrap();
        assert_eq!(session.code.len(), 6);
        assert_eq!(session.protocol_version, 1);
        let claimed = manager
            .claim(
                &session.sid,
                &session.code,
                Some("Phone".into()),
                Some("ios".into()),
            )
            .unwrap();
        assert!(
            claimed
                .capabilities
                .contains(&"approval.respond".to_owned())
        );
        assert!(manager.authorize(&claimed.token).is_ok());
        assert!(
            manager
                .claim(&session.sid, &session.code, None, None)
                .is_err()
        );
    }

    #[test]
    fn wrong_code_is_rejected_and_counted() {
        let manager = PairingManager::new();
        let session = manager.create_session("http://localhost", "quick").unwrap();
        assert!(matches!(
            manager.claim(&session.sid, "000000", None, None),
            Err(PairingError::CodeMismatch)
        ));
        assert_eq!(manager.session(&session.sid).unwrap().attempts, 1);
    }

    #[test]
    fn revoke_invalidates_tokens() {
        let manager = PairingManager::new();
        let session = manager.create_session("http://localhost", "quick").unwrap();
        let claimed = manager
            .claim(&session.sid, &session.code, None, None)
            .unwrap();
        manager.revoke(&session.sid).unwrap();
        assert!(matches!(
            manager.authorize(&claimed.token),
            Err(PairingError::InvalidToken)
        ));
        assert!(matches!(
            manager.claim(&session.sid, &session.code, None, None),
            Err(PairingError::Revoked)
        ));
    }

    #[test]
    fn tokens_are_hashed_at_rest() {
        let manager = PairingManager::new();
        let session = manager.create_session("http://localhost", "quick").unwrap();
        let claimed = manager
            .claim(&session.sid, &session.code, None, None)
            .unwrap();
        let clients = manager.clients().unwrap();
        assert_eq!(clients.len(), 1);
        assert_ne!(clients[0].token_hash, claimed.token);
        assert_eq!(clients[0].token_hash.len(), 64);
    }
}
