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
use serde::Serialize;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;
use ulid::Ulid;

use sbot_domain::{RiskLevel, WorkspaceId};

pub const PAIRING_TTL_SECS: i64 = 300;
pub const CAPABILITY_TTL_SECS: i64 = 15 * 60;
pub const PROTOCOL_VERSION: u32 = 1;
/// A controller idle for longer than this may be taken over by a viewer.
pub const CONTROL_STALE_AFTER_SECS: i64 = 300;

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
    "device.write",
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
    #[error("capability token expired; re-pair to continue")]
    ReauthRequired,
    #[error("pairing session is revoked")]
    Revoked,
    #[error("too many pairing attempts")]
    TooManyAttempts,
    #[error("caller is not the controller and the controller is not stale")]
    NotController,
}

/// Who may mutate workspace state. Local callers are always controllers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientRole {
    #[default]
    Controller,
    Viewer,
}

impl ClientRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Controller => "controller",
            Self::Viewer => "viewer",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PairingSession {
    pub sid: String,
    pub code: String,
    pub endpoint: String,
    pub connection_mode: String,
    /// Workspace the resulting capability token is bound to.
    pub workspace_id: WorkspaceId,
    /// Highest risk the token may authorize.
    pub max_risk: RiskLevel,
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
    pub role: ClientRole,
    /// Workspace the token is bound to; RPCs may only target this workspace.
    pub workspace_id: WorkspaceId,
    /// Highest risk the token may authorize for tasks and approvals.
    pub max_risk: RiskLevel,
    /// When the client most recently became the controller.
    pub controller_since: Option<DateTime<Utc>>,
    pub revoked: bool,
}

#[derive(Debug, Clone)]
pub struct ClaimedPairing {
    pub token: String,
    pub sid: String,
    pub expires_at: DateTime<Utc>,
    pub capabilities: Vec<String>,
    pub role: ClientRole,
    pub workspace_id: WorkspaceId,
    pub max_risk: RiskLevel,
}

/// Public identity of the workspace controller.
#[derive(Debug, Clone, Serialize)]
pub struct ControllerInfo {
    pub client_id: String,
    pub name: String,
    pub since: DateTime<Utc>,
}

/// Read-only view of the single-controller state.
#[derive(Debug, Clone, Serialize)]
pub struct ControlSnapshot {
    pub controller: Option<ControllerInfo>,
    pub viewers: usize,
    pub stale: bool,
}

/// Result of a successful takeover.
#[derive(Debug, Clone)]
pub struct TakeOverOutcome {
    pub controller: ControllerInfo,
    pub previous_controller: Option<ControllerInfo>,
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
        workspace_id: WorkspaceId,
        max_risk: RiskLevel,
    ) -> Result<PairingSession, PairingError> {
        let now = Utc::now();
        let sid = format!("pair_{}", Ulid::new());
        let code = generate_code();
        let session = PairingSession {
            sid: sid.clone(),
            code,
            endpoint: endpoint.into(),
            connection_mode: connection_mode.into(),
            workspace_id,
            max_risk,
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
        let workspace_id = session.workspace_id;
        let max_risk = session.max_risk;

        // The first active pairing claim owns the workspace controller role;
        // every later claim starts as a read-only viewer.
        let role = if active_controller_key(&inner, now).is_some() {
            ClientRole::Viewer
        } else {
            ClientRole::Controller
        };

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
            role,
            workspace_id,
            max_risk,
            controller_since: (role == ClientRole::Controller).then_some(now),
            revoked: false,
        };
        inner.clients.insert(token_hash, client);

        Ok(ClaimedPairing {
            token,
            sid: sid.to_owned(),
            expires_at,
            capabilities,
            role,
            workspace_id,
            max_risk,
        })
    }

    pub fn authorize(&self, token: &str) -> Result<PairedClient, PairingError> {
        let now = Utc::now();
        let mut inner = self.lock()?;
        let client = inner
            .clients
            .get_mut(&hash_token(token))
            .ok_or(PairingError::InvalidToken)?;
        if client.revoked {
            return Err(PairingError::InvalidToken);
        }
        if now >= client.expires_at {
            return Err(PairingError::ReauthRequired);
        }
        client.last_seen_at = now;
        Ok(client.clone())
    }

    /// Mark a paired client as active for staleness purposes.
    pub fn touch(&self, token_hash: &str) -> Result<(), PairingError> {
        let now = Utc::now();
        let mut inner = self.lock()?;
        if let Some(client) = inner.clients.get_mut(token_hash)
            && is_active(client, now)
        {
            client.last_seen_at = now;
        }
        Ok(())
    }

    /// Current role of an active paired client, if the token still exists.
    pub fn role_of(&self, token_hash: &str) -> Result<Option<ClientRole>, PairingError> {
        let now = Utc::now();
        let inner = self.lock()?;
        Ok(inner
            .clients
            .get(token_hash)
            .filter(|client| is_active(client, now))
            .map(|client| client.role))
    }

    /// Current controller and viewer counts. Read-only.
    pub fn control_snapshot(&self) -> Result<ControlSnapshot, PairingError> {
        let now = Utc::now();
        let inner = self.lock()?;
        let controller_key = active_controller_key(&inner, now);
        let controller = controller_key
            .as_ref()
            .map(|key| controller_info(&inner.clients[key]));
        let stale = controller_key
            .as_ref()
            .is_some_and(|key| is_stale(&inner.clients[key], now));
        let viewers = inner
            .clients
            .values()
            .filter(|client| client.role == ClientRole::Viewer && is_active(client, now))
            .count();
        Ok(ControlSnapshot {
            controller,
            viewers,
            stale,
        })
    }

    /// Promote a paired client to controller when there is no controller or the
    /// current controller has been idle past [`CONTROL_STALE_AFTER_SECS`].
    pub fn take_over(&self, token_hash: &str) -> Result<TakeOverOutcome, PairingError> {
        let now = Utc::now();
        let mut inner = self.lock()?;
        let caller = inner
            .clients
            .get_mut(token_hash)
            .ok_or(PairingError::InvalidToken)?;
        if !is_active(caller, now) {
            return Err(PairingError::InvalidToken);
        }
        caller.last_seen_at = now;
        let caller_is_controller = caller.role == ClientRole::Controller;
        if caller_is_controller {
            let controller = controller_info(caller);
            return Ok(TakeOverOutcome {
                controller,
                previous_controller: None,
            });
        }

        let controller_key = active_controller_key(&inner, now);
        if let Some(key) = &controller_key
            && !is_stale(&inner.clients[key], now)
        {
            return Err(PairingError::NotController);
        }

        let previous_controller = controller_key.as_ref().map(|key| {
            let controller = inner
                .clients
                .get_mut(key)
                .expect("controller key came from the map");
            let info = controller_info(controller);
            controller.role = ClientRole::Viewer;
            controller.controller_since = None;
            info
        });

        let caller = inner
            .clients
            .get_mut(token_hash)
            .ok_or(PairingError::InvalidToken)?;
        caller.role = ClientRole::Controller;
        caller.controller_since = Some(now);
        let controller = controller_info(caller);
        Ok(TakeOverOutcome {
            controller,
            previous_controller,
        })
    }

    /// Local callers are always controllers; demote any paired controller so
    /// the desktop/CLI keeps sole control.
    pub fn take_over_local(&self) -> Result<Option<ControllerInfo>, PairingError> {
        let now = Utc::now();
        let mut inner = self.lock()?;
        let keys: Vec<String> = inner
            .clients
            .iter()
            .filter(|(_, client)| client.role == ClientRole::Controller && is_active(client, now))
            .map(|(key, _)| key.clone())
            .collect();
        let mut previous = None;
        for key in keys {
            if let Some(controller) = inner.clients.get_mut(&key) {
                if previous.is_none() {
                    previous = Some(controller_info(controller));
                }
                controller.role = ClientRole::Viewer;
                controller.controller_since = None;
            }
        }
        Ok(previous)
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

    /// Test-only helper: move a client's expiry into the past so tests can
    /// exercise re-pairing without sleeping for the full capability TTL. It is
    /// not reachable from RPC and is hidden from generated documentation.
    #[doc(hidden)]
    pub fn expire_client_for_test(&self, token: &str) {
        let mut inner = self.lock().unwrap();
        let client = inner
            .clients
            .get_mut(&hash_token(token))
            .expect("client exists");
        client.expires_at = Utc::now() - Duration::seconds(1);
    }
}

fn is_active(client: &PairedClient, now: DateTime<Utc>) -> bool {
    !client.revoked && now < client.expires_at
}

fn is_stale(client: &PairedClient, now: DateTime<Utc>) -> bool {
    now.signed_duration_since(client.last_seen_at) > Duration::seconds(CONTROL_STALE_AFTER_SECS)
}

fn active_controller_key(inner: &Inner, now: DateTime<Utc>) -> Option<String> {
    inner
        .clients
        .iter()
        .filter(|(_, client)| client.role == ClientRole::Controller && is_active(client, now))
        .max_by_key(|(_, client)| client.controller_since)
        .map(|(key, _)| key.clone())
}

fn controller_info(client: &PairedClient) -> ControllerInfo {
    ControllerInfo {
        client_id: client.sid.clone(),
        name: client.name.clone(),
        since: client.controller_since.unwrap_or(client.created_at),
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

    fn ws() -> WorkspaceId {
        WorkspaceId::new()
    }

    #[test]
    fn pairing_create_and_claim() {
        let manager = PairingManager::new();
        let workspace_id = ws();
        let session = manager
            .create_session("https://example.test", "named", workspace_id, RiskLevel::R2)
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
        assert_eq!(claimed.workspace_id, workspace_id);
        assert_eq!(claimed.max_risk, RiskLevel::R2);
        assert!(manager.authorize(&claimed.token).is_ok());
        assert!(
            manager
                .claim(&session.sid, &session.code, None, None)
                .is_err()
        );
    }

    #[test]
    fn claim_copies_workspace_and_risk_to_the_client() {
        let manager = PairingManager::new();
        let workspace_id = ws();
        let session = manager
            .create_session("http://localhost", "quick", workspace_id, RiskLevel::R1)
            .unwrap();
        let claimed = manager
            .claim(&session.sid, &session.code, None, None)
            .unwrap();
        assert_eq!(claimed.workspace_id, workspace_id);
        assert_eq!(claimed.max_risk, RiskLevel::R1);

        let clients = manager.clients().unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0].workspace_id, workspace_id);
        assert_eq!(clients[0].max_risk, RiskLevel::R1);
    }

    #[test]
    fn expired_token_requires_repairing() {
        let manager = PairingManager::new();
        let session = manager
            .create_session("http://localhost", "quick", ws(), RiskLevel::R2)
            .unwrap();
        let claimed = manager
            .claim(&session.sid, &session.code, None, None)
            .unwrap();
        manager.expire_client_for_test(&claimed.token);
        assert!(matches!(
            manager.authorize(&claimed.token),
            Err(PairingError::ReauthRequired)
        ));
    }

    #[test]
    fn wrong_code_is_rejected_and_counted() {
        let manager = PairingManager::new();
        let session = manager
            .create_session("http://localhost", "quick", ws(), RiskLevel::R2)
            .unwrap();
        assert!(matches!(
            manager.claim(&session.sid, "000000", None, None),
            Err(PairingError::CodeMismatch)
        ));
        assert_eq!(manager.session(&session.sid).unwrap().attempts, 1);
    }

    #[test]
    fn revoke_invalidates_tokens() {
        let manager = PairingManager::new();
        let session = manager
            .create_session("http://localhost", "quick", ws(), RiskLevel::R2)
            .unwrap();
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
        let session = manager
            .create_session("http://localhost", "quick", ws(), RiskLevel::R2)
            .unwrap();
        let claimed = manager
            .claim(&session.sid, &session.code, None, None)
            .unwrap();
        let clients = manager.clients().unwrap();
        assert_eq!(clients.len(), 1);
        assert_ne!(clients[0].token_hash, claimed.token);
        assert_eq!(clients[0].token_hash.len(), 64);
    }

    fn pair(manager: &PairingManager, name: &str) -> (String, String, ClientRole) {
        let session = manager
            .create_session("http://localhost", "quick", ws(), RiskLevel::R2)
            .unwrap();
        let claimed = manager
            .claim(&session.sid, &session.code, Some(name.to_owned()), None)
            .unwrap();
        (session.sid, claimed.token, claimed.role)
    }

    #[test]
    fn first_claim_is_controller_and_later_claims_are_viewers() {
        let manager = PairingManager::new();
        let (first_sid, first_token, first_role) = pair(&manager, "Desktop");
        let (_, second_token, second_role) = pair(&manager, "Phone");

        assert_eq!(first_role, ClientRole::Controller);
        assert_eq!(second_role, ClientRole::Viewer);

        let snapshot = manager.control_snapshot().unwrap();
        let controller = snapshot.controller.expect("controller present");
        assert_eq!(controller.client_id, first_sid);
        assert_eq!(controller.name, "Desktop");
        assert_eq!(snapshot.viewers, 1);
        assert!(!snapshot.stale);

        let clients = manager.clients().unwrap();
        let first = clients
            .iter()
            .find(|client| client.token_hash == hash_token(&first_token))
            .unwrap();
        let second = clients
            .iter()
            .find(|client| client.token_hash == hash_token(&second_token))
            .unwrap();
        assert_eq!(first.role, ClientRole::Controller);
        assert!(first.controller_since.is_some());
        assert_eq!(second.role, ClientRole::Viewer);
        assert!(second.controller_since.is_none());
    }

    #[test]
    fn revoking_the_controller_leaves_no_controller() {
        let manager = PairingManager::new();
        let (controller_sid, _controller_token, _) = pair(&manager, "Desktop");
        let (_, viewer_token, _) = pair(&manager, "Phone");

        manager.revoke(&controller_sid).unwrap();
        let snapshot = manager.control_snapshot().unwrap();
        assert!(snapshot.controller.is_none());
        assert_eq!(snapshot.viewers, 1);
        assert!(!snapshot.stale);

        // With no controller a viewer can take over immediately.
        let outcome = manager.take_over(&hash_token(&viewer_token)).unwrap();
        assert_eq!(outcome.controller.name, "Phone");
        assert!(outcome.previous_controller.is_none());
        assert_eq!(manager.control_snapshot().unwrap().viewers, 0);
    }

    #[test]
    fn takeover_requires_a_stale_controller_and_demotes_it() {
        let manager = PairingManager::new();
        let (controller_sid, controller_token, _) = pair(&manager, "Desktop");
        let (_, viewer_token, _) = pair(&manager, "Phone");
        let viewer_key = hash_token(&viewer_token);
        let controller_key = hash_token(&controller_token);

        // A fresh controller cannot be taken over.
        assert!(matches!(
            manager.take_over(&viewer_key),
            Err(PairingError::NotController)
        ));

        // Backdate the controller beyond the stale window.
        {
            let mut inner = manager.lock().unwrap();
            let controller = inner.clients.get_mut(&controller_key).unwrap();
            controller.last_seen_at = Utc::now() - Duration::seconds(CONTROL_STALE_AFTER_SECS + 1);
        }
        assert!(manager.control_snapshot().unwrap().stale);

        let outcome = manager.take_over(&viewer_key).unwrap();
        let previous = outcome.previous_controller.expect("demoted controller");
        assert_eq!(previous.client_id, controller_sid);
        assert_ne!(outcome.controller.client_id, controller_sid);

        let snapshot = manager.control_snapshot().unwrap();
        assert_eq!(snapshot.controller.unwrap().name, "Phone");
        assert_eq!(snapshot.viewers, 1);
        assert!(!snapshot.stale);

        let clients = manager.clients().unwrap();
        let old = clients
            .iter()
            .find(|client| client.token_hash == controller_key)
            .unwrap();
        assert_eq!(old.role, ClientRole::Viewer);
        assert!(old.controller_since.is_none());
        assert!(matches!(
            manager.take_over(&controller_key),
            Err(PairingError::NotController)
        ));
    }

    #[test]
    fn local_takeover_demotes_the_paired_controller() {
        let manager = PairingManager::new();
        let (_, _controller_token, _) = pair(&manager, "Desktop");
        let (_, viewer_token, _) = pair(&manager, "Phone");

        let previous = manager.take_over_local().unwrap().expect("controller");
        assert_eq!(previous.name, "Desktop");
        let snapshot = manager.control_snapshot().unwrap();
        assert!(snapshot.controller.is_none());
        assert_eq!(snapshot.viewers, 2);

        // The caller that used to be a viewer can now take control.
        let outcome = manager.take_over(&hash_token(&viewer_token)).unwrap();
        assert_eq!(outcome.controller.name, "Phone");
    }
}
