//! Versioned policy evaluation, approval TTLs, second confirmation and
//! short-lived capability tokens.
//!
//! Evaluation precedence is `deny > ask > allow > default`. An `allow` can
//! never override an `ask`. Risk above the workspace ceiling is always
//! denied, and L0/L1 may only execute R0 actions.
//!
//! Every decision depends on an immutable [`PolicyConfig`] version; bind
//! approvals and [`CapabilityToken`]s to [`PolicyEngine::version`].

mod config;
mod decision;
mod digest;
mod engine;
mod error;
mod second_confirmation;
mod token;

#[cfg(test)]
mod test_support;

pub use config::{
    DEFAULT_CONFIG_TOML, DEFAULT_TTL_R2_SECS, DEFAULT_TTL_R3_SECS, MatchSpec, PolicyConfig,
    PolicyDefaults, PolicyEffect, PolicyRule,
};
pub use decision::{PolicyContext, PolicyDecision};
pub use digest::arguments_digest;
pub use engine::{
    DEFAULT_ALLOW_RULE_ID, DEFAULT_RISK_RULE_ID, DEFAULT_UNKNOWN_TOOL_RULE_ID, PolicyEngine,
    RISK_CEILING_RULE_ID,
};
pub use error::PolicyError;
pub use second_confirmation::SecondConfirmation;
pub use token::{CapabilityToken, DEFAULT_TOKEN_TTL, TokenIssuer};
