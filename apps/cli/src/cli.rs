//! CLI surface for `sbot`.
//!
//! Commands map one-to-one to JSON-RPC methods; `--json` prints raw results for
//! scripts. Human output is rendered in `main.rs`.

use clap::{Parser, Subcommand};

#[derive(Debug, Parser)]
#[command(
    name = "sbot",
    version,
    about = "SBOT local agent control CLI",
    long_about = "Control a running sbotd instance. Defaults to http://127.0.0.1:8787 and the local admin token."
)]
pub struct Cli {
    /// Core server URL. Must precede the subcommand.
    #[arg(long, env = "SBOT_URL", default_value = "http://127.0.0.1:8787")]
    pub url: String,

    /// Capability or local admin token. Defaults to SBOT_TOKEN or the local token file.
    #[arg(long, env = "SBOT_TOKEN", global = true)]
    pub token: Option<String>,

    /// Local Unix socket for JSON-RPC (request/response only).
    #[arg(long, env = "SBOT_UNIX_SOCKET", global = true)]
    pub unix_socket: Option<String>,

    /// Print JSON instead of human-readable output.
    #[arg(long, global = true)]
    pub json: bool,

    /// Workspace id; defaults to the first workspace.
    #[arg(long, global = true, env = "SBOT_WORKSPACE")]
    pub workspace: Option<String>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Create a task from a prompt and stream its progress.
    Run {
        /// Task input / prompt.
        prompt: String,
        /// Optional short title (defaults to the first line of the prompt).
        #[arg(long)]
        title: Option<String>,
        /// Autonomy level L0-L4 (default L2).
        #[arg(long)]
        autonomy: Option<String>,
        /// Risk ceiling R0-R3 (default R2).
        #[arg(long)]
        risk_ceiling: Option<String>,
        /// Model or role override for this task (e.g. `worker`,
        /// `openai/gpt-4o`). Defaults to the configured worker model.
        #[arg(long)]
        model: Option<String>,
        /// Execute on a registered device (blocks while it is offline).
        #[arg(long)]
        device: Option<String>,
        /// Required device capability for routing (repeatable).
        #[arg(long = "capability")]
        capabilities: Vec<String>,
        /// Memory mode: inherit (default), read_only, off or ephemeral.
        #[arg(long, default_value = "inherit")]
        memory: String,
        /// Do not follow the run; print the task id and exit.
        #[arg(long)]
        detach: bool,
    },

    /// Bots: create, chat, default selection and channel/thread bindings.
    Bot {
        #[command(subcommand)]
        command: BotCommand,
    },

    /// List or inspect tasks.
    Task {
        #[command(subcommand)]
        command: TaskCommand,
    },

    /// Stop every non-terminal task in the workspace.
    StopAll,

    /// List and respond to approvals.
    Approve {
        /// Approval id. Omit to list pending approvals.
        approval_id: Option<String>,
        /// Approve the action.
        #[arg(long, conflicts_with_all = ["reject", "modify_args"])]
        approve: bool,
        /// Reject the action.
        #[arg(long, conflicts_with_all = ["approve", "modify_args"])]
        reject: bool,
        /// Approve with modified JSON arguments.
        #[arg(long)]
        modify_args: Option<String>,
        /// Decision author (default local user).
        #[arg(long, default_value = "local")]
        by: String,
        /// R3 second-confirmation code.
        #[arg(long, env = "SBOT_SECOND_CODE")]
        second_code: Option<String>,
    },

    /// Inbox and notification commands.
    Inbox {
        #[command(subcommand)]
        command: InboxCommand,
    },

    /// Receipts and undo.
    Receipt {
        #[command(subcommand)]
        command: ReceiptCommand,
    },

    /// Workspace export and permanent deletion.
    Workspace {
        #[command(subcommand)]
        command: WorkspaceCommand,
    },

    /// Memory commands.
    Memory {
        #[command(subcommand)]
        command: MemoryCommand,
    },

    /// Device and pairing commands.
    Device {
        #[command(subcommand)]
        command: DeviceCommand,
    },

    /// Show server and sync health.
    Status,

    /// Audit log commands.
    Audit {
        #[command(subcommand)]
        command: AuditCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum TaskCommand {
    /// List tasks.
    List {
        #[arg(long)]
        state: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Show a task's timeline, approvals, artifacts and receipt.
    Get { task_id: String },
    /// Explain what a task did (tools, approvals, policy rules, cost).
    Trace { task_id: String },
    /// Follow a task's events until it reaches a terminal state.
    Attach { task_id: String },
    /// Stop a task.
    Stop { task_id: String },
    /// Pause a task.
    Pause { task_id: String },
    /// Resume a paused task.
    Resume { task_id: String },
    /// Retry a failed, cancelled, rejected or blocked task as a new task.
    Retry { task_id: String },
    /// Move a non-running task to another online device.
    Migrate {
        task_id: String,
        /// Target device id (must be online in the same workspace).
        #[arg(long)]
        device: String,
    },
    /// Export a task record to a markdown or JSON file (local only).
    Export {
        task_id: String,
        /// Destination file path; its parent directory must already exist.
        path: String,
        /// Output format: `markdown` (default) or `json`.
        #[arg(long, default_value = "markdown")]
        format: String,
    },
    /// Permanently delete a terminal task's local data (local only).
    Purge {
        task_id: String,
        /// Confirm the irreversible deletion. Required.
        #[arg(long)]
        yes: bool,
    },
    /// Send a follow-up message to a task.
    Send { task_id: String, message: String },
}

#[derive(Debug, Subcommand)]
pub enum WorkspaceCommand {
    /// Export a portable JSON manifest of one workspace (local only).
    Export {
        workspace_id: String,
        /// Destination file path; its parent directory must already exist.
        path: String,
    },
    /// Permanently delete a workspace and all of its data (local only).
    Purge {
        workspace_id: String,
        /// Exact workspace name, matched case-sensitively.
        #[arg(long)]
        name: String,
        /// Confirm the irreversible deletion. Required.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum InboxCommand {
    /// List notifications grouped by inbox category.
    List {
        #[arg(long)]
        all: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Mark a notification as read.
    Ack { notification_id: String },
    /// Snooze a notification for N hours.
    Snooze {
        notification_id: String,
        #[arg(default_value_t = 1)]
        hours: u64,
    },
    /// Show interruption budget and group counts.
    Summary,
}

#[derive(Debug, Subcommand)]
pub enum ReceiptCommand {
    /// Show a task receipt.
    Get { task_id: String },
    /// Undo reversible actions for a task.
    Undo {
        task_id: String,
        /// Undo only this action index (default: all reversible).
        #[arg(long)]
        action: Option<usize>,
    },
}

#[derive(Debug, Subcommand)]
pub enum MemoryCommand {
    /// List memories.
    List {
        #[arg(long)]
        state: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Search memories.
    Search { query: String },
    /// Search task history or show a task's episode chain.
    Episodes {
        /// Search text over task titles, goals and report summaries.
        query: Option<String>,
        #[arg(long)]
        thread: Option<String>,
        #[arg(long)]
        task: Option<String>,
        #[arg(long, default_value_t = 10)]
        limit: usize,
        /// Chain traversal depth (1-3) when `--task` is set.
        #[arg(long, default_value_t = 2)]
        depth: usize,
    },
    /// List past interactions for a person/project in chronological order.
    Timeline {
        /// Entity id, email/IM handle or exact name.
        entity: String,
        /// Inclusive start time (RFC 3339).
        #[arg(long)]
        from: Option<String>,
        /// Inclusive end time (RFC 3339).
        #[arg(long)]
        to: Option<String>,
        /// Event kind filter (email_sent, chat_message, commit...).
        #[arg(long)]
        kind: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Resolve an entity by id, alias or exact name.
    Entity { query: String },
    /// Project existing triggers and sent email drafts into memory events.
    Backfill {
        #[arg(long, default_value_t = 5_000)]
        limit: usize,
    },
    /// Create a memory (user-confirmed, active).
    Create {
        title: String,
        content: String,
        #[arg(long, default_value = "fact")]
        kind: String,
        #[arg(long, default_value = "semantic")]
        tier: String,
        #[arg(long)]
        pinned: bool,
    },
    /// Pin or unpin a memory.
    Pin {
        memory_id: String,
        #[arg(long)]
        off: bool,
    },
    /// Delete a memory (hard delete by default).
    Delete {
        memory_id: String,
        /// Archive instead of hard delete.
        #[arg(long)]
        archive: bool,
    },
    /// Show a memory's version history (newest first).
    Versions {
        memory_id: String,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Show significant incoming conflicts for a memory.
    Conflicts { memory_id: String },
    /// Promote a memory to core (requires a source reference).
    Promote { memory_id: String },
    /// Approve or reject a candidate memory.
    Review {
        memory_id: String,
        /// Approve the candidate (moves it to active).
        #[arg(long, conflicts_with = "reject")]
        approve: bool,
        /// Reject the candidate (archives it).
        #[arg(long, conflicts_with = "approve")]
        reject: bool,
    },
    /// Restore a historical version (appends a new version).
    Rollback {
        memory_id: String,
        version: i64,
        /// Human-readable reason recorded in the new version.
        #[arg(long)]
        reason: Option<String>,
    },
    /// Export memories to a `.sbotmem` archive.
    Export {
        /// Destination archive path.
        path: String,
        /// Include secret memories (excluded by default).
        #[arg(long)]
        include_secret: bool,
        /// Exclude archived memories (included by default).
        #[arg(long)]
        exclude_archived: bool,
    },
    /// Import memories from a `.sbotmem` archive (dry run by default).
    Import {
        /// Source archive path.
        path: String,
        /// Validate and preview only; never write.
        #[arg(long, conflicts_with_all = ["merge", "replace"])]
        dry_run: bool,
        /// De-duplicate by content hash and insert new memories.
        #[arg(long, conflicts_with = "replace")]
        merge: bool,
        /// Hard-delete non-secret memories in the workspace, then import.
        #[arg(long, conflicts_with = "merge")]
        replace: bool,
        /// Preserve archived active/archived state instead of quarantining.
        #[arg(long)]
        promote: bool,
        /// Include secret memories (excluded by default).
        #[arg(long)]
        include_secret: bool,
        /// Workspace id required to confirm `--replace`.
        #[arg(long)]
        confirm: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum BotCommand {
    /// List bots in the workspace.
    List,
    /// Create a bot.
    Create {
        #[arg(long)]
        name: String,
        #[arg(long, default_value = "")]
        instructions: String,
        #[arg(long)]
        model: Option<String>,
    },
    /// Show one bot's transcript and workers.
    Get {
        bot_id: String,
        /// Only the transcript for this thread.
        #[arg(long)]
        thread: Option<String>,
    },
    /// Send a message and print the bot's reply.
    Say { bot_id: String, message: String },
    /// Make a bot the workspace default for unbound inbound events.
    SetDefault { bot_id: String },
    /// Bind a bot to a channel or thread.
    Bind {
        bot_id: String,
        #[arg(long)]
        channel: Option<String>,
        #[arg(long)]
        thread: Option<String>,
    },
    /// Remove a binding.
    Unbind { binding_id: String },
    /// List bindings.
    Bindings {
        #[arg(long)]
        bot_id: Option<String>,
    },
    /// List the thread slices of one bot transcript.
    Threads { bot_id: String },
    /// Permanently delete a bot and its transcript.
    Delete {
        bot_id: String,
        /// Confirm the irreversible deletion.
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum DeviceCommand {
    /// List devices and paired clients.
    List,
    /// Register a local execution device.
    Register {
        #[arg(long)]
        name: String,
        #[arg(long)]
        platform: String,
        /// Declared capability (repeatable), e.g. `fs`, `shell`, `browser`.
        #[arg(long = "capability")]
        capabilities: Vec<String>,
    },
    /// Send a heartbeat for a registered device and resume its blocked tasks.
    Heartbeat { device_id: String },
    /// Issue a one-time ticket so `sbot-executor` can enroll this device.
    EnrollTicket {
        /// Restrict the ticket to this device id.
        #[arg(long)]
        device_id: Option<String>,
        /// Ticket lifetime in seconds (default 900, max 3600).
        #[arg(long)]
        ttl_secs: Option<u64>,
        /// Write the Core executor CA certificate here.
        #[arg(long)]
        ca_out: Option<std::path::PathBuf>,
    },
    /// List connected executor sessions.
    Executors,
    /// Update a device's concurrent and daily task quotas.
    Quota {
        /// Device id (`dev_…`).
        device_id: String,
        /// Maximum tasks occupying the device at the same time (1-64).
        #[arg(long)]
        max_concurrent: u32,
        /// Maximum tasks created per UTC day (0 = unlimited, max 10000).
        #[arg(long)]
        max_daily: u32,
    },
    /// Create a pairing session (QR/link + 6-digit code).
    Pair {
        #[arg(long, default_value = "quick")]
        mode: String,
        #[arg(long)]
        endpoint: Option<String>,
    },
    /// Poll a pairing session.
    Status { sid: String },
    /// Revoke a pairing session / paired client.
    Revoke { sid: String },
}

#[derive(Debug, Subcommand)]
pub enum AuditCommand {
    /// List retained audit entries, oldest first.
    List {
        /// Inclusive lower bound as an RFC 3339 timestamp.
        #[arg(long)]
        since: Option<String>,
        /// Inclusive upper bound as an RFC 3339 timestamp.
        #[arg(long)]
        until: Option<String>,
        /// Case-insensitive substring matched against the action name.
        #[arg(long)]
        action: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Verify the audit chain against its retention anchor.
    Verify,
    /// Write the redacted audit chain as JSON Lines (local only).
    Export {
        /// Destination JSONL path. Its parent directory must already exist.
        #[arg(long = "out")]
        out: String,
    },
    /// Prune audit entries older than a timestamp (local only).
    Prune {
        /// Prune the chain prefix strictly older than this RFC 3339 timestamp.
        #[arg(long)]
        before: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn run_parses_defaults() {
        let cli = Cli::try_parse_from(["sbot", "run", "do the thing"]).unwrap();
        match cli.command {
            Command::Run {
                prompt,
                autonomy,
                risk_ceiling,
                detach,
                ..
            } => {
                assert_eq!(prompt, "do the thing");
                // Defaults are applied at execution time so `--project` can
                // leave the values to the project policy.
                assert!(autonomy.is_none());
                assert!(risk_ceiling.is_none());
                assert!(!detach);
            }
            _ => panic!("expected run command"),
        }
    }

    #[test]
    fn stop_all_parses_global_workspace_and_json() {
        let cli = Cli::try_parse_from(["sbot", "stop-all"]).unwrap();
        assert!(matches!(cli.command, Command::StopAll));
        assert!(cli.workspace.is_none());
        assert!(!cli.json);

        let cli = Cli::try_parse_from([
            "sbot",
            "stop-all",
            "--workspace",
            "ws_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "--json",
        ])
        .unwrap();
        assert!(cli.json);
        assert_eq!(
            cli.workspace.as_deref(),
            Some("ws_01J8Z9V6R6A0M2N4P6Q8S0T2V0")
        );
        assert!(matches!(cli.command, Command::StopAll));
    }

    #[test]
    fn run_accepts_model_override() {
        let cli = Cli::try_parse_from(["sbot", "run", "do the thing", "--model", "openai/gpt-4o"])
            .unwrap();
        let memory = match cli.command {
            Command::Run { model, .. } => {
                assert_eq!(model.as_deref(), Some("openai/gpt-4o"));
                "inherit".to_owned()
            }
            _ => panic!("expected run command"),
        };
        assert_eq!(memory, "inherit");

        let cli = Cli::try_parse_from(["sbot", "run", "work", "--memory", "read_only"]).unwrap();
        match cli.command {
            Command::Run { memory, .. } => assert_eq!(memory, "read_only"),
            _ => panic!("expected run with memory"),
        }
    }

    #[test]
    fn global_flags_can_precede_subcommand() {
        let cli =
            Cli::try_parse_from(["sbot", "--json", "--url", "http://x", "task", "list"]).unwrap();
        assert!(cli.json);
        assert_eq!(cli.url, "http://x");
    }

    #[test]
    fn approve_requires_one_decision_shape() {
        assert!(
            Cli::try_parse_from(["sbot", "approve", "apr_1", "--approve", "--reject"]).is_err()
        );
    }

    fn memory_command(args: &[&str]) -> MemoryCommand {
        let cli = Cli::try_parse_from(args).unwrap();
        match cli.command {
            Command::Memory { command } => command,
            _ => panic!("expected memory command"),
        }
    }

    #[test]
    fn memory_export_defaults_include_archived_and_exclude_secret() {
        match memory_command(&["sbot", "memory", "export", "/tmp/memories.sbotmem"]) {
            MemoryCommand::Export {
                path,
                include_secret,
                exclude_archived,
            } => {
                assert_eq!(path, "/tmp/memories.sbotmem");
                assert!(!include_secret);
                assert!(!exclude_archived);
            }
            _ => panic!("expected export"),
        }

        match memory_command(&[
            "sbot",
            "memory",
            "export",
            "/tmp/memories.sbotmem",
            "--include-secret",
            "--exclude-archived",
        ]) {
            MemoryCommand::Export {
                include_secret,
                exclude_archived,
                ..
            } => {
                assert!(include_secret);
                assert!(exclude_archived);
            }
            _ => panic!("expected export"),
        }
    }

    #[test]
    fn memory_import_defaults_to_dry_run() {
        match memory_command(&["sbot", "memory", "import", "/tmp/memories.sbotmem"]) {
            MemoryCommand::Import {
                dry_run,
                merge,
                replace,
                promote,
                include_secret,
                confirm,
                ..
            } => {
                assert!(!dry_run);
                assert!(!merge);
                assert!(!replace);
                assert!(!promote);
                assert!(!include_secret);
                assert!(confirm.is_none());
            }
            _ => panic!("expected import"),
        }
    }

    #[test]
    fn memory_import_parses_merge_and_replace_flags() {
        match memory_command(&[
            "sbot",
            "memory",
            "import",
            "/tmp/memories.sbotmem",
            "--merge",
            "--promote",
            "--include-secret",
        ]) {
            MemoryCommand::Import {
                merge,
                promote,
                include_secret,
                ..
            } => {
                assert!(merge);
                assert!(promote);
                assert!(include_secret);
            }
            _ => panic!("expected import"),
        }

        match memory_command(&[
            "sbot",
            "memory",
            "import",
            "/tmp/memories.sbotmem",
            "--replace",
            "--confirm",
            "ws_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
        ]) {
            MemoryCommand::Import {
                replace, confirm, ..
            } => {
                assert!(replace);
                assert_eq!(confirm.as_deref(), Some("ws_01J8Z9V6R6A0M2N4P6Q8S0T2V0"));
            }
            _ => panic!("expected import"),
        }
    }

    #[test]
    fn memory_import_rejects_conflicting_modes() {
        assert!(
            Cli::try_parse_from([
                "sbot",
                "memory",
                "import",
                "/tmp/memories.sbotmem",
                "--dry-run",
                "--merge",
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "sbot",
                "memory",
                "import",
                "/tmp/memories.sbotmem",
                "--dry-run",
                "--replace",
            ])
            .is_err()
        );
        assert!(
            Cli::try_parse_from([
                "sbot",
                "memory",
                "import",
                "/tmp/memories.sbotmem",
                "--merge",
                "--replace",
            ])
            .is_err()
        );
    }

    #[test]
    fn memory_versions_promote_review_and_rollback_parse() {
        match memory_command(&["sbot", "memory", "versions", "mem_1"]) {
            MemoryCommand::Versions { memory_id, limit } => {
                assert_eq!(memory_id, "mem_1");
                assert_eq!(limit, 50);
            }
            _ => panic!("expected memory versions"),
        }

        match memory_command(&["sbot", "memory", "conflicts", "mem_1"]) {
            MemoryCommand::Conflicts { memory_id } => assert_eq!(memory_id, "mem_1"),
            _ => panic!("expected memory conflicts"),
        }

        match memory_command(&["sbot", "memory", "promote", "mem_1"]) {
            MemoryCommand::Promote { memory_id } => assert_eq!(memory_id, "mem_1"),
            _ => panic!("expected memory promote"),
        }

        match memory_command(&["sbot", "memory", "review", "mem_1", "--approve"]) {
            MemoryCommand::Review {
                memory_id,
                approve,
                reject,
            } => {
                assert_eq!(memory_id, "mem_1");
                assert!(approve);
                assert!(!reject);
            }
            _ => panic!("expected memory review"),
        }

        match memory_command(&["sbot", "memory", "review", "mem_1", "--reject"]) {
            MemoryCommand::Review {
                approve, reject, ..
            } => {
                assert!(!approve);
                assert!(reject);
            }
            _ => panic!("expected memory review"),
        }

        assert!(
            Cli::try_parse_from(["sbot", "memory", "review", "mem_1", "--approve", "--reject"])
                .is_err()
        );

        match memory_command(&[
            "sbot",
            "memory",
            "rollback",
            "mem_1",
            "2",
            "--reason",
            "revert bad edit",
        ]) {
            MemoryCommand::Rollback {
                memory_id,
                version,
                reason,
            } => {
                assert_eq!(memory_id, "mem_1");
                assert_eq!(version, 2);
                assert_eq!(reason.as_deref(), Some("revert bad edit"));
            }
            _ => panic!("expected memory rollback"),
        }
    }

    #[test]
    fn device_register_and_run_device_parse() {
        let cli = Cli::try_parse_from([
            "sbot",
            "device",
            "register",
            "--name",
            "builder",
            "--platform",
            "linux",
            "--capability",
            "shell",
        ])
        .unwrap();
        match cli.command {
            Command::Device {
                command:
                    DeviceCommand::Register {
                        name,
                        platform,
                        capabilities,
                    },
            } => {
                assert_eq!(name, "builder");
                assert_eq!(platform, "linux");
                assert_eq!(capabilities, vec!["shell"]);
            }
            _ => panic!("expected device register"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "device",
            "quota",
            "dev_1",
            "--max-concurrent",
            "2",
            "--max-daily",
            "10",
        ])
        .unwrap();
        match cli.command {
            Command::Device {
                command:
                    DeviceCommand::Quota {
                        device_id,
                        max_concurrent,
                        max_daily,
                    },
            } => {
                assert_eq!(device_id, "dev_1");
                assert_eq!(max_concurrent, 2);
                assert_eq!(max_daily, 10);
            }
            _ => panic!("expected device quota"),
        }

        let cli = Cli::try_parse_from(["sbot", "run", "work", "--device", "dev_1"]).unwrap();
        match cli.command {
            Command::Run { device, .. } => assert_eq!(device.as_deref(), Some("dev_1")),
            _ => panic!("expected run with device"),
        }
    }

    #[test]
    fn memory_episodes_parse() {
        let cli =
            Cli::try_parse_from(["sbot", "memory", "episodes", "deploy", "--limit", "5"]).unwrap();
        match cli.command {
            Command::Memory {
                command:
                    MemoryCommand::Episodes {
                        query,
                        limit,
                        task,
                        thread,
                        depth,
                    },
            } => {
                assert_eq!(query.as_deref(), Some("deploy"));
                assert_eq!(limit, 5);
                assert_eq!(depth, 2);
                assert!(task.is_none());
                assert!(thread.is_none());
            }
            _ => panic!("expected memory episodes"),
        }

        let cli = Cli::try_parse_from([
            "sbot", "memory", "episodes", "--task", "task_1", "--depth", "3",
        ])
        .unwrap();
        match cli.command {
            Command::Memory {
                command: MemoryCommand::Episodes { task, depth, .. },
            } => {
                assert_eq!(task.as_deref(), Some("task_1"));
                assert_eq!(depth, 3);
            }
            _ => panic!("expected memory episodes"),
        }
    }

    #[test]
    fn task_trace_parses() {
        let cli = Cli::try_parse_from(["sbot", "task", "trace", "tsk_1"]).unwrap();
        match cli.command {
            Command::Task {
                command: TaskCommand::Trace { task_id },
            } => assert_eq!(task_id, "tsk_1"),
            _ => panic!("expected task trace"),
        }
    }

    #[test]
    fn task_retry_and_export_parse() {
        let cli = Cli::try_parse_from(["sbot", "task", "retry", "tsk_1"]).unwrap();
        match cli.command {
            Command::Task {
                command: TaskCommand::Retry { task_id },
            } => assert_eq!(task_id, "tsk_1"),
            _ => panic!("expected task retry"),
        }

        let cli = Cli::try_parse_from(["sbot", "task", "export", "tsk_1", "/tmp/task.md"]).unwrap();
        match cli.command {
            Command::Task {
                command:
                    TaskCommand::Export {
                        task_id,
                        path,
                        format,
                    },
            } => {
                assert_eq!(task_id, "tsk_1");
                assert_eq!(path, "/tmp/task.md");
                assert_eq!(format, "markdown");
            }
            _ => panic!("expected task export"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "task",
            "export",
            "tsk_1",
            "/tmp/task.json",
            "--format",
            "json",
        ])
        .unwrap();
        match cli.command {
            Command::Task {
                command: TaskCommand::Export { format, .. },
            } => assert_eq!(format, "json"),
            _ => panic!("expected task export"),
        }
    }

    #[test]
    fn task_migrate_parses_device_flag() {
        let cli =
            Cli::try_parse_from(["sbot", "task", "migrate", "tsk_1", "--device", "dev_1"]).unwrap();
        match cli.command {
            Command::Task {
                command: TaskCommand::Migrate { task_id, device },
            } => {
                assert_eq!(task_id, "tsk_1");
                assert_eq!(device, "dev_1");
            }
            _ => panic!("expected task migrate"),
        }

        assert!(
            Cli::try_parse_from(["sbot", "task", "migrate", "tsk_1"]).is_err(),
            "the target device is required"
        );
    }

    #[test]
    fn task_purge_parses_yes_flag() {
        let cli = Cli::try_parse_from(["sbot", "task", "purge", "tsk_1"]).unwrap();
        match cli.command {
            Command::Task {
                command: TaskCommand::Purge { task_id, yes },
            } => {
                assert_eq!(task_id, "tsk_1");
                assert!(!yes);
            }
            _ => panic!("expected task purge"),
        }

        let cli =
            Cli::try_parse_from(["sbot", "--json", "task", "purge", "tsk_1", "--yes"]).unwrap();
        assert!(cli.json);
        match cli.command {
            Command::Task {
                command: TaskCommand::Purge { task_id, yes },
            } => {
                assert_eq!(task_id, "tsk_1");
                assert!(yes);
            }
            _ => panic!("expected task purge"),
        }
    }

    #[test]
    fn workspace_purge_and_export_parse() {
        let cli = Cli::try_parse_from([
            "sbot",
            "workspace",
            "purge",
            "ws_1",
            "--name",
            "Personal",
            "--yes",
        ])
        .unwrap();
        match cli.command {
            Command::Workspace {
                command:
                    WorkspaceCommand::Purge {
                        workspace_id,
                        name,
                        yes,
                    },
            } => {
                assert_eq!(workspace_id, "ws_1");
                assert_eq!(name, "Personal");
                assert!(yes);
            }
            _ => panic!("expected workspace purge"),
        }

        let cli =
            Cli::try_parse_from(["sbot", "workspace", "export", "ws_1", "/tmp/ws.json"]).unwrap();
        match cli.command {
            Command::Workspace {
                command: WorkspaceCommand::Export { workspace_id, path },
            } => {
                assert_eq!(workspace_id, "ws_1");
                assert_eq!(path, "/tmp/ws.json");
            }
            _ => panic!("expected workspace export"),
        }

        assert!(
            Cli::try_parse_from(["sbot", "workspace", "purge", "ws_1", "--yes"]).is_err(),
            "--name is required"
        );
    }

    #[test]
    fn audit_commands_parse() {
        let cli = Cli::try_parse_from([
            "sbot",
            "audit",
            "list",
            "--since",
            "2026-01-01T00:00:00Z",
            "--until",
            "2026-02-01T00:00:00Z",
            "--action",
            "memory",
            "--limit",
            "25",
        ])
        .unwrap();
        match cli.command {
            Command::Audit {
                command:
                    AuditCommand::List {
                        since,
                        until,
                        action,
                        limit,
                    },
            } => {
                assert_eq!(since.as_deref(), Some("2026-01-01T00:00:00Z"));
                assert_eq!(until.as_deref(), Some("2026-02-01T00:00:00Z"));
                assert_eq!(action.as_deref(), Some("memory"));
                assert_eq!(limit, 25);
            }
            _ => panic!("expected audit list"),
        }

        let defaults = Cli::try_parse_from(["sbot", "audit", "list"]).unwrap();
        match defaults.command {
            Command::Audit {
                command: AuditCommand::List { limit, .. },
            } => assert_eq!(limit, 50),
            _ => panic!("expected audit list"),
        }

        let cli = Cli::try_parse_from(["sbot", "--json", "audit", "verify"]).unwrap();
        assert!(cli.json);
        assert!(matches!(
            cli.command,
            Command::Audit {
                command: AuditCommand::Verify
            }
        ));

        let cli =
            Cli::try_parse_from(["sbot", "audit", "export", "--out", "/tmp/audit.jsonl"]).unwrap();
        match cli.command {
            Command::Audit {
                command: AuditCommand::Export { out },
            } => assert_eq!(out, "/tmp/audit.jsonl"),
            _ => panic!("expected audit export"),
        }

        let cli =
            Cli::try_parse_from(["sbot", "audit", "prune", "--before", "2026-01-01T00:00:00Z"])
                .unwrap();
        match cli.command {
            Command::Audit {
                command: AuditCommand::Prune { before },
            } => assert_eq!(before, "2026-01-01T00:00:00Z"),
            _ => panic!("expected audit prune"),
        }
        assert!(Cli::try_parse_from(["sbot", "audit", "prune"]).is_err());
        assert!(Cli::try_parse_from(["sbot", "audit", "export"]).is_err());
    }
}
