//! Request authentication for local and paired remote clients.
//!
//! Local loopback requests may use the daemon-issued local token (or, when
//! explicitly enabled, loopback trust). Remote requests must present a
//! capability token obtained through pairing. Remote clients never receive the
//! local token.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use chrono::{DateTime, Utc};
use subtle::ConstantTimeEq;
use thiserror::Error;

use sbot_domain::{RiskLevel, WorkspaceId};

use crate::pairing::{ClientRole, PairingError, PairingManager, generate_token};

#[derive(Debug, Error)]
pub enum AuthError {
    #[error("missing credentials")]
    Missing,
    #[error("invalid credentials")]
    Invalid,
    #[error("capability token expired; re-pair to continue")]
    ReauthRequired,
    #[error("capability not granted: {0}")]
    Capability(String),
    #[error("local-only operation")]
    LocalOnly,
}

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub principal_id: String,
    pub local: bool,
    pub sid: Option<String>,
    pub capabilities: Vec<String>,
    pub expires_at: Option<DateTime<Utc>>,
    pub role: ClientRole,
    /// Workspace the capability token is bound to. `None` for local callers
    /// (unrestricted) and for the public pairing-claim context.
    pub workspace_id: Option<WorkspaceId>,
    /// Highest risk the capability token may authorize. `None` is unrestricted.
    pub max_risk: Option<RiskLevel>,
    /// Token hash of the paired client, used for per-RPC liveness tracking.
    pub pairing_key: Option<String>,
}

impl AuthContext {
    pub fn local() -> Self {
        Self {
            principal_id: "local".to_owned(),
            local: true,
            sid: None,
            capabilities: crate::pairing::DEFAULT_CAPABILITIES
                .iter()
                .map(|s| s.to_string())
                .chain(std::iter::once("admin".to_owned()))
                .collect(),
            expires_at: None,
            role: ClientRole::Controller,
            workspace_id: None,
            max_risk: None,
            pairing_key: None,
        }
    }

    /// Anonymous context used only for the public pairing claim endpoint.
    pub fn public() -> Self {
        Self {
            principal_id: "public".to_owned(),
            local: false,
            sid: None,
            capabilities: Vec::new(),
            expires_at: None,
            role: ClientRole::Viewer,
            workspace_id: None,
            max_risk: None,
            pairing_key: None,
        }
    }

    pub fn require(&self, capability: &str) -> Result<(), AuthError> {
        if self.local || self.capabilities.iter().any(|c| c == capability) {
            Ok(())
        } else {
            Err(AuthError::Capability(capability.to_owned()))
        }
    }

    pub fn require_local(&self) -> Result<(), AuthError> {
        if self.local {
            Ok(())
        } else {
            Err(AuthError::LocalOnly)
        }
    }

    /// Local callers and the paired controller may mutate workspace state.
    pub fn is_controller(&self) -> bool {
        self.local || self.role == ClientRole::Controller
    }

    pub fn is_public(&self) -> bool {
        self.principal_id == "public"
    }

    /// Label used by `control.status`: local, controller or viewer.
    pub fn role_label(&self) -> &'static str {
        if self.local {
            "local"
        } else {
            self.role.as_str()
        }
    }
}

#[derive(Debug)]
pub struct Authorizer {
    local_token: String,
    allow_loopback_without_token: bool,
    pairing: PairingManager,
}

impl Authorizer {
    pub fn new(local_token: impl Into<String>, allow_loopback_without_token: bool) -> Self {
        Self {
            local_token: local_token.into(),
            allow_loopback_without_token,
            pairing: PairingManager::new(),
        }
    }

    pub fn with_generated_token() -> Self {
        Self::new(generate_token(), false)
    }

    pub fn local_token(&self) -> &str {
        &self.local_token
    }

    pub fn pairing(&self) -> &PairingManager {
        &self.pairing
    }

    pub fn authorize(
        &self,
        token: Option<&str>,
        remote: Option<IpAddr>,
    ) -> Result<AuthContext, AuthError> {
        if let Some(token) = token {
            if constant_time_eq(token.as_bytes(), self.local_token.as_bytes()) {
                return Ok(AuthContext::local());
            }
            let client = self.pairing.authorize(token).map_err(|err| match err {
                PairingError::InvalidToken => AuthError::Invalid,
                PairingError::ReauthRequired => AuthError::ReauthRequired,
                _ => AuthError::Invalid,
            })?;
            return Ok(AuthContext {
                principal_id: format!("device:{}", client.sid),
                local: false,
                sid: Some(client.sid),
                capabilities: client.capabilities,
                expires_at: Some(client.expires_at),
                role: client.role,
                workspace_id: Some(client.workspace_id),
                max_risk: Some(client.max_risk),
                pairing_key: Some(crate::pairing::hash_token(token)),
            });
        }

        if self.allow_loopback_without_token && remote.is_some_and(is_loopback) {
            return Ok(AuthContext::local());
        }
        Err(AuthError::Missing)
    }

    pub fn is_local_token(&self, token: &str) -> bool {
        constant_time_eq(token.as_bytes(), self.local_token.as_bytes())
    }

    /// Refresh the paired client's last-seen time and role for every
    /// authenticated RPC. Long-lived WebSocket contexts pick up takeovers here.
    pub fn touch(&self, context: &mut AuthContext) {
        if let Some(key) = &context.pairing_key {
            let _ = self.pairing.touch(key);
            if let Ok(Some(role)) = self.pairing.role_of(key) {
                context.role = role;
            }
        }
    }
}

pub fn is_loopback(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4 == Ipv4Addr::LOCALHOST,
        IpAddr::V6(v6) => v6.is_loopback() || v6 == Ipv6Addr::LOCALHOST,
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.ct_eq(right).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn local_token_grants_admin() {
        let authorizer = Authorizer::new("secret", false);
        let context = authorizer
            .authorize(
                Some("secret"),
                Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9))),
            )
            .unwrap();
        assert!(context.local);
        assert!(context.require_local().is_ok());
    }

    #[test]
    fn remote_without_token_is_denied() {
        let authorizer = Authorizer::new("secret", false);
        assert!(matches!(
            authorizer.authorize(None, Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9)))),
            Err(AuthError::Missing)
        ));
    }

    #[test]
    fn loopback_can_be_trusted_only_when_enabled() {
        let strict = Authorizer::new("secret", false);
        assert!(
            strict
                .authorize(None, Some(IpAddr::V4(Ipv4Addr::LOCALHOST)))
                .is_err()
        );
        let relaxed = Authorizer::new("secret", true);
        assert!(
            relaxed
                .authorize(None, Some(IpAddr::V4(Ipv4Addr::LOCALHOST)))
                .is_ok()
        );
    }

    #[test]
    fn paired_token_has_capabilities_but_not_admin() {
        let authorizer = Authorizer::new("secret", false);
        let workspace_id = WorkspaceId::new();
        let session = authorizer
            .pairing()
            .create_session("http://localhost", "quick", workspace_id, RiskLevel::R2)
            .unwrap();
        let claimed = authorizer
            .pairing()
            .claim(&session.sid, &session.code, None, None)
            .unwrap();
        let context = authorizer
            .authorize(
                Some(&claimed.token),
                Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9))),
            )
            .unwrap();
        assert!(!context.local);
        assert!(context.require("approval.respond").is_ok());
        assert!(context.require_local().is_err());
        assert_eq!(context.workspace_id, Some(workspace_id));
        assert_eq!(context.max_risk, Some(RiskLevel::R2));
    }

    #[test]
    fn expired_token_requires_repairing() {
        let authorizer = Authorizer::new("secret", false);
        let workspace_id = WorkspaceId::new();
        let session = authorizer
            .pairing()
            .create_session("http://localhost", "quick", workspace_id, RiskLevel::R1)
            .unwrap();
        let claimed = authorizer
            .pairing()
            .claim(&session.sid, &session.code, None, None)
            .unwrap();
        authorizer.pairing().expire_client_for_test(&claimed.token);
        assert!(matches!(
            authorizer.authorize(
                Some(&claimed.token),
                Some(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9)))
            ),
            Err(AuthError::ReauthRequired)
        ));
    }
}
