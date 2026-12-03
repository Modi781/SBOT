//! `sbotd` daemon: configuration, local token management and process wiring.

pub mod config;
pub mod feishu;
pub mod model_bootstrap;
pub mod outbox;
pub mod replies;
pub mod scheduler;

pub use config::{DaemonConfig, ModelConfig, TlsConfig, TunnelConfig};
pub use feishu::spawn_feishu_long_connection;
pub use model_bootstrap::{ModelBootstrap, build_gateway, mock_bootstrap};
pub use outbox::{build_channel_registry, spawn_outbox_worker};
pub use replies::{
    EngineEvent, FEISHU_REPLY_MAX_WORDS, ReplyDispatcher, ReplyError, spawn_reply_dispatcher,
};
pub use scheduler::{spawn_calendar_reminders, spawn_timer_scheduler};
