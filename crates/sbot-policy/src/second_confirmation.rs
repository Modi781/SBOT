//! Second confirmation codes for R3 actions.

use std::fmt;

use chrono::{DateTime, Duration, Utc};
use rand::Rng;
use sbot_domain::now;
use subtle::ConstantTimeEq;

use crate::PolicyError;

/// Single-use six-digit confirmation code for an R3 action. The code is
/// generated from a cryptographically secure RNG, compared in constant time,
/// expires at `expires_at`, and can be successfully verified only once.
pub struct SecondConfirmation {
    pub code: String,
    pub expires_at: DateTime<Utc>,
    used: bool,
}

impl SecondConfirmation {
    /// Generate a code that expires after `ttl`.
    pub fn generate(ttl: Duration) -> Self {
        Self::generate_at(now(), ttl)
    }

    /// Generate a code with an injected issue time, for tests and replay.
    pub fn generate_at(issued_at: DateTime<Utc>, ttl: Duration) -> Self {
        let code = format!("{:06}", rand::rng().random_range(0..1_000_000u32));
        Self {
            code,
            expires_at: issued_at
                .checked_add_signed(ttl)
                .unwrap_or(DateTime::<Utc>::MAX_UTC),
            used: false,
        }
    }

    /// Verify a candidate code. Wrong, expired and already-used codes are
    /// rejected. Only a successful verification consumes the code.
    pub fn verify(&mut self, candidate: &str, at: DateTime<Utc>) -> Result<(), PolicyError> {
        if self.used {
            return Err(PolicyError::SecondConfirmationUsed);
        }
        if at >= self.expires_at {
            return Err(PolicyError::SecondConfirmationExpired(self.expires_at));
        }
        let matches = candidate.as_bytes().ct_eq(self.code.as_bytes()).unwrap_u8() == 1;
        if !matches {
            return Err(PolicyError::InvalidSecondConfirmation);
        }
        self.used = true;
        Ok(())
    }

    pub fn is_expired(&self, at: DateTime<Utc>) -> bool {
        at >= self.expires_at
    }

    pub fn is_used(&self) -> bool {
        self.used
    }
}

impl fmt::Debug for SecondConfirmation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SecondConfirmation")
            .field("code", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .field("used", &self.used)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(secs, 0).unwrap()
    }

    #[test]
    fn generated_code_is_six_digits_and_unexpired() {
        let confirmation = SecondConfirmation::generate_at(at(1_000), Duration::minutes(5));
        assert_eq!(confirmation.code.len(), 6);
        assert!(confirmation.code.chars().all(|c| c.is_ascii_digit()));
        assert!(confirmation.code.parse::<u32>().unwrap() < 1_000_000);
        assert_eq!(confirmation.expires_at, at(1_300));
        assert!(!confirmation.is_expired(at(1_299)));
    }

    #[test]
    fn wrong_code_is_rejected_without_consuming() {
        let mut confirmation = SecondConfirmation::generate_at(at(1_000), Duration::minutes(5));
        let wrong = if confirmation.code == "000000" {
            "000001"
        } else {
            "000000"
        };
        assert!(matches!(
            confirmation.verify(wrong, at(1_001)),
            Err(PolicyError::InvalidSecondConfirmation)
        ));
        assert!(!confirmation.is_used());
        let correct = confirmation.code.clone();
        assert!(confirmation.verify(&correct, at(1_002)).is_ok());
    }

    #[test]
    fn expired_code_is_rejected() {
        let mut confirmation = SecondConfirmation::generate_at(at(1_000), Duration::seconds(30));
        let code = confirmation.code.clone();
        assert!(matches!(
            confirmation.verify(&code, at(1_030)),
            Err(PolicyError::SecondConfirmationExpired(_))
        ));
        assert!(!confirmation.is_used());
    }

    #[test]
    fn successful_code_is_single_use() {
        let mut confirmation = SecondConfirmation::generate_at(at(1_000), Duration::minutes(5));
        let code = confirmation.code.clone();
        assert!(confirmation.verify(&code, at(1_001)).is_ok());
        assert!(confirmation.is_used());
        assert!(matches!(
            confirmation.verify(&code, at(1_002)),
            Err(PolicyError::SecondConfirmationUsed)
        ));
    }

    #[test]
    fn debug_output_redacts_the_code() {
        let confirmation = SecondConfirmation::generate_at(at(1_000), Duration::minutes(5));
        let debug = format!("{confirmation:?}");
        assert!(!debug.contains(&confirmation.code));
        assert!(debug.contains("<redacted>"));
    }
}
