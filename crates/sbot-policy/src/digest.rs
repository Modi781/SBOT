//! Canonical argument digests used by capability tokens and audit records.

use serde_json::Value;
use sha2::{Digest, Sha256};

/// Digest tool arguments as SHA-256 over canonical JSON. `serde_json`
/// serializes object keys deterministically, so equivalent argument maps
/// produce the same digest.
pub fn arguments_digest(arguments: &Value) -> String {
    let canonical = serde_json::to_string(arguments).unwrap_or_else(|_| "null".to_owned());
    hex::encode(Sha256::digest(canonical.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn digest_is_stable_and_key_order_independent() {
        let first = json!({ "path": "src/lib.rs", "mode": "rw", "lines": [1, 2, 3] });
        let second = json!({ "lines": [1, 2, 3], "mode": "rw", "path": "src/lib.rs" });
        assert_eq!(arguments_digest(&first), arguments_digest(&second));
        assert_eq!(arguments_digest(&first).len(), 64);
        assert!(
            arguments_digest(&first)
                .chars()
                .all(|c| c.is_ascii_hexdigit())
        );
    }

    #[test]
    fn digest_changes_when_arguments_change() {
        assert_ne!(
            arguments_digest(&json!({ "path": "a" })),
            arguments_digest(&json!({ "path": "b" }))
        );
    }
}
