//! SBOT control-plane server: JSON-RPC, authentication, pairing and web assets.

pub mod auth;
pub mod pairing;

pub use auth::{AuthContext, AuthError, Authorizer};
pub use pairing::{PairedClient, PairingManager, PairingSession};
