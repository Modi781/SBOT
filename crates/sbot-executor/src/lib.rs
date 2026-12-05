//! Remote executor: Core-side session hub plus the `sbot-executor` process.
//!
//! Core keeps all policy, approvals and task state. An executor owns only a
//! tool registry and a workspace root, connects out to the dedicated mTLS
//! listener, and executes the calls Core sends.

pub mod client;
pub mod hub;
pub mod server;
pub mod tls;

pub use client::{
    EnrolledMaterial, EnrollmentConfig, ExecutorRuntimeConfig, enroll_executor, run_executor,
};
pub use hub::{
    ENROLLMENT_TICKET_TTL, EnrollmentTicketIssued, ExecutorDirectory, ExecutorHub,
    RevokedCertificate,
};
pub use server::{serve_executor_listener, serve_executor_listener_on};
pub use tls::{ExecutorAuthority, ExecutorTlsError, SignedDeviceCertificate};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ExecutorError {
    #[error("executor io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("executor tls error: {0}")]
    Tls(#[from] ExecutorTlsError),
    #[error("executor websocket error: {0}")]
    WebSocket(#[from] tokio_tungstenite::tungstenite::Error),
    #[error("executor protocol error: {0}")]
    Protocol(String),
    #[error("executor authentication failed: {0}")]
    Auth(String),
    #[error("executor unreachable: {0}")]
    Unreachable(String),
}
