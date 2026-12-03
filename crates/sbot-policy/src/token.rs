//! Short-lived capability tokens bound to a run, tool and argument digest.

use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use sbot_domain::now;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::PolicyError;

/// Default capability-token lifetime for approved actions.
pub const DEFAULT_TOKEN_TTL: Duration = Duration::minutes(10);

/// A signed, short-lived grant to execute one tool call. The signature covers
/// every field except itself, so any tampering invalidates the token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapabilityToken {
    pub id: String,
    pub run_id: String,
    pub tool: String,
    pub arguments_digest: String,
    pub issued_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub signature: String,
}

/// Issues and verifies [`CapabilityToken`]s with a caller-provided secret.
/// Keep the secret in the OS keychain or vault, never in the model context.
pub struct TokenIssuer {
    secret: Vec<u8>,
}

impl TokenIssuer {
    pub fn new(secret: impl AsRef<[u8]>) -> Self {
        Self {
            secret: secret.as_ref().to_vec(),
        }
    }

    /// Issue a token valid for `ttl` from the current time.
    pub fn issue(
        &self,
        run_id: impl Into<String>,
        tool: impl Into<String>,
        arguments_digest: impl Into<String>,
        ttl: Duration,
    ) -> CapabilityToken {
        self.issue_at(
            &run_id.into(),
            &tool.into(),
            &arguments_digest.into(),
            ttl,
            now(),
        )
    }

    /// Issue a token with an injected issue time, for tests and replay.
    pub fn issue_at(
        &self,
        run_id: &str,
        tool: &str,
        arguments_digest: &str,
        ttl: Duration,
        issued_at: DateTime<Utc>,
    ) -> CapabilityToken {
        let mut id_bytes = [0u8; 16];
        rand::rng().fill_bytes(&mut id_bytes);
        let id = hex::encode(id_bytes);
        let expires_at = issued_at
            .checked_add_signed(ttl)
            .unwrap_or(DateTime::<Utc>::MAX_UTC);
        let signature = sign_token(
            &self.secret,
            &id,
            run_id,
            tool,
            arguments_digest,
            issued_at,
            expires_at,
        );
        CapabilityToken {
            id,
            run_id: run_id.to_owned(),
            tool: tool.to_owned(),
            arguments_digest: arguments_digest.to_owned(),
            issued_at,
            expires_at,
            signature,
        }
    }

    /// Verify signature, binding fields and expiry before execution.
    pub fn verify(
        &self,
        token: &CapabilityToken,
        run_id: &str,
        tool: &str,
        arguments_digest: &str,
        at: DateTime<Utc>,
    ) -> Result<(), PolicyError> {
        let expected = sign_token(
            &self.secret,
            &token.id,
            &token.run_id,
            &token.tool,
            &token.arguments_digest,
            token.issued_at,
            token.expires_at,
        );
        if expected
            .as_bytes()
            .ct_eq(token.signature.as_bytes())
            .unwrap_u8()
            != 1
        {
            return Err(PolicyError::InvalidSignature);
        }
        if token.run_id != run_id {
            return Err(PolicyError::RunMismatch(token.run_id.clone()));
        }
        if token.tool != tool {
            return Err(PolicyError::ToolMismatch(token.tool.clone()));
        }
        if token.arguments_digest != arguments_digest {
            return Err(PolicyError::ArgumentsMismatch);
        }
        if at >= token.expires_at {
            return Err(PolicyError::TokenExpired {
                expired_at: token.expires_at,
                now: at,
            });
        }
        Ok(())
    }
}

fn sign_token(
    secret: &[u8],
    id: &str,
    run_id: &str,
    tool: &str,
    arguments_digest: &str,
    issued_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> String {
    let message = canonical_message(id, run_id, tool, arguments_digest, issued_at, expires_at);
    hex::encode(hmac_sha256(secret, &message))
}

fn canonical_message(
    id: &str,
    run_id: &str,
    tool: &str,
    arguments_digest: &str,
    issued_at: DateTime<Utc>,
    expires_at: DateTime<Utc>,
) -> Vec<u8> {
    let mut message = Vec::with_capacity(256);
    message.extend_from_slice(b"sbot.capability.v1\n");
    for field in [id, run_id, tool, arguments_digest] {
        message.extend_from_slice(field.len().to_string().as_bytes());
        message.push(b':');
        message.extend_from_slice(field.as_bytes());
        message.push(b'\n');
    }
    message.extend_from_slice(issued_at.timestamp_millis().to_string().as_bytes());
    message.push(b'\n');
    message.extend_from_slice(expires_at.timestamp_millis().to_string().as_bytes());
    message
}

/// HMAC-SHA256 (RFC 2104) implemented over `sha2` to avoid another
/// dependency. Keys longer than the 64-byte block size are hashed first.
fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;

    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        key_block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut inner_pad = [0x36u8; BLOCK_SIZE];
    let mut outer_pad = [0x5cu8; BLOCK_SIZE];
    for (index, byte) in key_block.iter().enumerate() {
        inner_pad[index] ^= *byte;
        outer_pad[index] ^= *byte;
    }

    let mut inner = Sha256::new();
    inner.update(inner_pad);
    inner.update(message);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(outer_pad);
    outer.update(inner_hash);
    outer.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(secs, 0).unwrap()
    }

    #[test]
    fn hmac_sha256_matches_rfc4231_vector() {
        let key = [0x0bu8; 20];
        let digest = hmac_sha256(&key, b"Hi There");
        assert_eq!(
            hex::encode(digest),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }

    #[test]
    fn issued_token_verifies_with_matching_binding() {
        let issuer = TokenIssuer::new("correct horse battery staple");
        let token = issuer.issue_at(
            "run_01",
            "fs.write",
            "abc123",
            Duration::minutes(5),
            at(1_000),
        );
        assert_eq!(token.id.len(), 32);
        assert_eq!(token.signature.len(), 64);
        assert_eq!(token.expires_at, at(1_300));
        assert!(
            issuer
                .verify(&token, "run_01", "fs.write", "abc123", at(1_001))
                .is_ok()
        );
    }

    #[test]
    fn tampered_fields_invalidate_signature() {
        let issuer = TokenIssuer::new("secret");
        let token = issuer.issue_at(
            "run_01",
            "fs.write",
            "abc123",
            Duration::minutes(5),
            at(1_000),
        );

        let mut tampered_tool = token.clone();
        tampered_tool.tool = "shell.exec".to_owned();
        assert!(matches!(
            issuer.verify(&tampered_tool, "run_01", "shell.exec", "abc123", at(1_001)),
            Err(PolicyError::InvalidSignature)
        ));

        let mut tampered_digest = token.clone();
        tampered_digest.arguments_digest = "other".to_owned();
        assert!(matches!(
            issuer.verify(&tampered_digest, "run_01", "fs.write", "other", at(1_001)),
            Err(PolicyError::InvalidSignature)
        ));

        let mut tampered_expiry = token.clone();
        tampered_expiry.expires_at = at(9_999);
        assert!(matches!(
            issuer.verify(&tampered_expiry, "run_01", "fs.write", "abc123", at(1_001)),
            Err(PolicyError::InvalidSignature)
        ));

        let mut tampered_signature = token.clone();
        tampered_signature.signature.push('0');
        assert!(matches!(
            issuer.verify(
                &tampered_signature,
                "run_01",
                "fs.write",
                "abc123",
                at(1_001)
            ),
            Err(PolicyError::InvalidSignature)
        ));
    }

    #[test]
    fn expired_token_is_rejected() {
        let issuer = TokenIssuer::new("secret");
        let token = issuer.issue_at(
            "run_01",
            "fs.write",
            "abc123",
            Duration::seconds(60),
            at(1_000),
        );
        assert!(
            issuer
                .verify(&token, "run_01", "fs.write", "abc123", at(1_059))
                .is_ok()
        );
        assert!(matches!(
            issuer.verify(&token, "run_01", "fs.write", "abc123", at(1_060)),
            Err(PolicyError::TokenExpired { .. })
        ));
    }

    #[test]
    fn token_is_bound_to_run_tool_and_arguments() {
        let issuer = TokenIssuer::new("secret");
        let token = issuer.issue_at(
            "run_01",
            "fs.write",
            "abc123",
            Duration::minutes(5),
            at(1_000),
        );

        assert!(matches!(
            issuer.verify(&token, "run_02", "fs.write", "abc123", at(1_001)),
            Err(PolicyError::RunMismatch(_))
        ));
        assert!(matches!(
            issuer.verify(&token, "run_01", "shell.exec", "abc123", at(1_001)),
            Err(PolicyError::ToolMismatch(_))
        ));
        assert!(matches!(
            issuer.verify(&token, "run_01", "fs.write", "other", at(1_001)),
            Err(PolicyError::ArgumentsMismatch)
        ));
    }

    #[test]
    fn a_different_secret_cannot_verify() {
        let issuer = TokenIssuer::new("secret");
        let attacker = TokenIssuer::new("guessed");
        let token = issuer.issue_at(
            "run_01",
            "fs.write",
            "abc123",
            Duration::minutes(5),
            at(1_000),
        );
        assert!(matches!(
            attacker.verify(&token, "run_01", "fs.write", "abc123", at(1_001)),
            Err(PolicyError::InvalidSignature)
        ));
    }

    #[test]
    fn token_round_trips_through_json() {
        let issuer = TokenIssuer::new("secret");
        let token = issuer.issue_at(
            "run_01",
            "fs.write",
            "abc123",
            Duration::minutes(5),
            at(1_000),
        );
        let json = serde_json::to_string(&token).unwrap();
        let decoded: CapabilityToken = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, token);
        assert!(
            issuer
                .verify(&decoded, "run_01", "fs.write", "abc123", at(1_001))
                .is_ok()
        );
    }
}
