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
    /// Core server URL. Must precede the subcommand so `context create --url`
    /// can keep its source-URL flag.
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
        /// Autonomy level L0-L4 (default L2, or the project policy when
        /// `--project` is set and this flag is omitted).
        #[arg(long)]
        autonomy: Option<String>,
        /// Risk ceiling R0-R3 (default R2, or the project policy when
        /// `--project` is set and this flag is omitted).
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
        /// Attribute the task to an active project (`prj_...`).
        #[arg(long)]
        project: Option<String>,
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

    /// Email drafts and the approval workflow.
    Email {
        #[command(subcommand)]
        command: EmailCommand,
    },

    /// Capture and inspect feedback (ratings, corrections, remember/forget).
    Feedback {
        #[command(subcommand)]
        command: FeedbackCommand,
    },

    /// Follow threads, PRs, mail threads and group topics.
    Subscriptions {
        #[command(subcommand)]
        command: SubscriptionCommand,
    },

    /// Inspect one thread's aggregate view.
    Threads {
        #[command(subcommand)]
        command: ThreadCommand,
    },

    /// Deterministic watch rules over inbound triggers.
    Watches {
        #[command(subcommand)]
        command: WatchCommand,
    },

    /// Projects: goals grouping tasks and related items.
    Projects {
        #[command(subcommand)]
        command: ProjectCommand,
    },

    /// Skills: reviewable trajectories extracted from successful tasks.
    Skills {
        #[command(subcommand)]
        command: SkillCommand,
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
        /// Approval delegation id authorizing this decision.
        #[arg(long)]
        delegation: Option<String>,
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

    /// Context pack commands.
    Context {
        #[command(subcommand)]
        command: ContextCommand,
    },

    /// Workspace list.
    Workspaces,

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

    /// Workspace member commands.
    Member {
        #[command(subcommand)]
        command: MemberCommand,
    },

    /// Approval delegation commands.
    Delegation {
        #[command(subcommand)]
        command: DelegationCommand,
    },

    /// Show server, sync and watchdog health.
    Status,

    /// Show first-run setup progress; `--complete` marks setup finished.
    Onboard {
        /// Mark setup complete (requires a configured or mock model).
        #[arg(long)]
        complete: bool,
    },

    /// Watchdog health and natural-language task diagnosis.
    Watchdog {
        #[command(subcommand)]
        command: WatchdogCommand,
    },

    /// Daily/weekly brief.
    Brief,

    /// Diagnostics bundle commands.
    Diagnostics {
        #[command(subcommand)]
        command: DiagnosticsCommand,
    },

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
pub enum WatchdogCommand {
    /// Show watchdog health and recent alerts.
    Status,
    /// Explain why a task is stuck, failed, waiting or done.
    Diagnose { task_id: String },
    /// Ask the hidden Watchdog bot a question in natural language.
    Ask { message: String },
    /// Inspect and update watchdog rules (two-step confirmation).
    Rules {
        #[command(subcommand)]
        command: WatchdogRulesCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum WatchdogRulesCommand {
    /// Show the runtime rule set.
    Show,
    /// Validate a partial rule update and hold it for confirmation.
    Propose {
        #[arg(long)]
        no_progress_secs: Option<u64>,
        #[arg(long)]
        prompt_secs: Option<u64>,
        #[arg(long)]
        restart_secs: Option<u64>,
        #[arg(long)]
        terminate_secs: Option<u64>,
        #[arg(long)]
        long_task_grace_secs: Option<u64>,
        #[arg(long)]
        loop_repeat_threshold: Option<usize>,
        #[arg(long)]
        error_threshold: Option<u32>,
        #[arg(long)]
        backlog_threshold: Option<usize>,
        #[arg(long)]
        provider_error_threshold: Option<u32>,
        /// Comma-separated replacement allowlist.
        #[arg(long, value_delimiter = ',')]
        long_task_tools: Option<Vec<String>>,
    },
    /// Apply a proposal by id.
    Apply { proposal_id: String },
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
pub enum ContextCommand {
    /// Create a context pack with file, folder and/or URL sources.
    Create {
        /// Human-readable pack name.
        #[arg(long)]
        name: String,
        /// Workspace-relative file source (repeatable).
        #[arg(long = "file")]
        files: Vec<String>,
        /// Workspace-relative folder source (repeatable).
        #[arg(long = "folder")]
        folders: Vec<String>,
        /// HTTP(S) URL source (repeatable).
        #[arg(long = "url")]
        urls: Vec<String>,
    },
    /// List context packs in the workspace.
    List,
    /// Show one context pack.
    Get { context_pack_id: String },
    /// Delete a context pack.
    Delete { context_pack_id: String },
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
pub enum EmailCommand {
    /// Create an email draft without sending it.
    Create {
        #[arg(long)]
        to: String,
        #[arg(long)]
        subject: String,
        #[arg(long)]
        body: String,
        #[arg(long)]
        in_reply_to: Option<String>,
    },
    /// List email drafts.
    List {
        #[arg(long)]
        state: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Submit a draft for approval.
    Submit { draft_id: String },
    /// Approve a submitted draft; it is queued for SMTP delivery.
    Approve {
        draft_id: String,
        #[arg(long)]
        approved_by: Option<String>,
    },
    /// Reject a submitted draft.
    Reject {
        draft_id: String,
        #[arg(long)]
        reason: Option<String>,
    },
    /// Cancel a draft, including one already queued for delivery.
    Cancel {
        draft_id: String,
        #[arg(long)]
        reason: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum FeedbackCommand {
    /// Record feedback for a task.
    Add {
        task_id: String,
        /// Feedback kind: up, down, correction, remember or forget.
        #[arg(long, default_value = "up")]
        kind: String,
        /// Optional explanation; stored with the record.
        #[arg(long)]
        comment: Option<String>,
        /// Optional run id inside the task.
        #[arg(long)]
        run: Option<String>,
    },
    /// List captured feedback, newest first.
    List {
        /// Restrict to one task.
        #[arg(long)]
        task: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Turn remember/forget/correction feedback into a candidate memory.
    Process { feedback_id: String },
}

#[derive(Debug, Subcommand)]
pub enum SubscriptionCommand {
    /// List subscriptions, most recent activity first.
    List {
        /// Only active, muted or archived rows.
        #[arg(long)]
        state: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Follow a thread, PR, mail thread or group topic.
    Add {
        /// Subscription kind: thread, pr, email_thread or group_topic.
        kind: String,
        /// External key owned by the provider (PR number, mail thread id, ...).
        target: String,
        /// Local thread id used to compute direct-pass status.
        #[arg(long)]
        thread: Option<String>,
        /// Human-readable label.
        #[arg(long)]
        label: Option<String>,
    },
    /// Mute a subscription; activity keeps accruing but is excluded from lists.
    Mute { subscription_id: String },
    /// Reactivate a muted or archived subscription.
    Unmute { subscription_id: String },
    /// Archive a subscription without deleting its history.
    Archive { subscription_id: String },
    /// Permanently remove a subscription.
    Delete { subscription_id: String },
}

#[derive(Debug, Subcommand)]
pub enum ThreadCommand {
    /// Show one thread's tasks, triggers, subscriptions and direct-pass task.
    Show { thread_id: String },
}

#[derive(Debug, Subcommand)]
pub enum WatchCommand {
    /// List watch rules, oldest first.
    List {
        /// Only enabled rules.
        #[arg(long)]
        enabled: bool,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Create a deterministic watch rule.
    Add {
        /// Human-readable rule name.
        #[arg(long)]
        name: String,
        /// Action: notify (default), auto_task or ignore.
        #[arg(long, default_value = "notify")]
        action: String,
        /// Channel kind to watch; repeatable. Omit for any channel.
        #[arg(long = "channel")]
        channels: Vec<String>,
        /// Actor to watch; repeatable. Omit for any actor.
        #[arg(long = "actor")]
        actors: Vec<String>,
        /// Required keyword (substring); repeatable. Every term must appear.
        #[arg(long = "all")]
        keywords_all: Vec<String>,
        /// Optional keyword (substring); repeatable. At least one must appear.
        #[arg(long = "any")]
        keywords_any: Vec<String>,
        /// Quiet window after a hit, in seconds.
        #[arg(long, default_value_t = 0)]
        cooldown: u64,
        /// Maximum actionable hits per rolling hour (0 = unlimited).
        #[arg(long = "max-hits-hour", default_value_t = 0)]
        max_hits_hour: u32,
        /// Create the rule disabled; enable later with `watches toggle`.
        #[arg(long)]
        disabled: bool,
        /// Match keywords case-sensitively (default is case-insensitive).
        #[arg(long)]
        case_sensitive: bool,
    },
    /// Evaluate a watch against text without creating hits or notifications.
    Test {
        watch_id: String,
        text: String,
        /// Channel kind to test; omit to skip the channel filter.
        #[arg(long)]
        channel: Option<String>,
        /// Actor to test; omit when the rule has no actor filter.
        #[arg(long)]
        actor: Option<String>,
    },
    /// List recorded watch evaluations, newest first.
    Hits {
        /// Restrict to one watch.
        #[arg(long)]
        watch: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Rate one recorded hit as `useful` or `false-positive`.
    HitFeedback {
        hit_id: String,
        /// Verdict: useful or false-positive (false_positive is accepted).
        feedback: String,
    },
    /// Permanently remove a watch rule and its hit log.
    Delete { watch_id: String },
    /// Enable or disable a watch rule (`on` or `off`).
    Toggle { watch_id: String, state: String },
}

#[derive(Debug, Subcommand)]
pub enum ProjectCommand {
    /// List projects, most recently updated first.
    List {
        /// Only active or archived projects.
        #[arg(long)]
        status: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Create a project; its name is unique per workspace.
    Create {
        name: String,
        #[arg(long)]
        goal: Option<String>,
        /// Default autonomy for tasks that omit one (L0-L4).
        #[arg(long)]
        autonomy: Option<String>,
        /// Default risk ceiling for tasks that omit one (R0-R3).
        #[arg(long)]
        risk_ceiling: Option<String>,
        /// Memory scope hint stored for M2-G2 (e.g. project).
        #[arg(long)]
        memory_scope: Option<String>,
        /// Member user id (repeatable).
        #[arg(long = "member")]
        members: Vec<String>,
    },
    /// Show a project, its policy and its attribution rows.
    Show { project_id: String },
    /// Archive a project; archived projects reject new tasks.
    Archive { project_id: String },
    /// Restore an archived project.
    Restore { project_id: String },
    /// Permanently delete a project; tasks keep their history.
    Delete { project_id: String },
    /// List tasks attributed to a project.
    Tasks {
        project_id: String,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
}

#[derive(Debug, Subcommand)]
pub enum SkillCommand {
    /// Extract a draft skill from a Done task's tool trajectory.
    Extract { task_id: String },
    /// List skill versions, most recently updated first.
    List {
        /// Only draft, active or archived versions.
        #[arg(long)]
        state: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Show one skill version, its steps and permissions.
    Show { skill_id: String },
    /// Create a guided task from an active reviewed skill.
    Run {
        skill_id: String,
        input: String,
        /// Attribute the task to an active project in the same workspace.
        #[arg(long)]
        project: Option<String>,
        /// Bind the task to a registered device.
        #[arg(long)]
        device: Option<String>,
    },
    /// Rename or re-describe a draft skill.
    Update {
        skill_id: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        description: Option<String>,
    },
    /// Activate a draft; the previous active version is archived.
    Activate { skill_id: String },
    /// Fork the next draft version of a skill lineage.
    NewVersion { skill_id: String },
    /// Archive a draft or active skill version.
    Archive { skill_id: String },
}

#[derive(Debug, Subcommand)]
pub enum MemberCommand {
    /// List workspace members.
    List,
    /// Add or update a member (role owner/approver/member).
    Invite {
        user_id: String,
        #[arg(long, default_value = "member")]
        role: String,
    },
    /// Revoke a member.
    Revoke { user_id: String },
}

#[derive(Debug, Subcommand)]
pub enum DelegationCommand {
    /// List approval delegations.
    List {
        /// Include revoked and expired delegations.
        #[arg(long)]
        all: bool,
    },
    /// Delegate approvals to a member.
    Create {
        /// User delegating their approval authority.
        #[arg(long)]
        from: String,
        /// User receiving delegated approvals.
        #[arg(long)]
        to: String,
        /// Scope: approval (default), rule or channel.
        #[arg(long, default_value = "approval")]
        scope: String,
        /// Approval id or policy rule id. Omit for a global approver.
        #[arg(long = "ref")]
        scope_ref: Option<String>,
        /// Expiry as an RFC 3339 timestamp.
        #[arg(long)]
        expires: Option<String>,
    },
    /// Revoke a delegation.
    Revoke { delegation_id: String },
}

#[derive(Debug, Subcommand)]
pub enum DiagnosticsCommand {
    /// Write a redacted diagnostics bundle to a local path.
    Export {
        /// Destination bundle path. Its parent directory must already exist.
        path: String,
    },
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
    fn onboard_parses_status_and_complete_flags() {
        let cli = Cli::try_parse_from(["sbot", "onboard"]).unwrap();
        assert!(matches!(cli.command, Command::Onboard { complete: false }));

        let cli = Cli::try_parse_from(["sbot", "onboard", "--complete", "--json"]).unwrap();
        assert!(cli.json);
        assert!(matches!(cli.command, Command::Onboard { complete: true }));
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

    #[test]
    fn member_and_delegation_commands_parse() {
        let cli = Cli::try_parse_from(["sbot", "member", "list"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Member {
                command: MemberCommand::List
            }
        ));

        let cli = Cli::try_parse_from(["sbot", "member", "invite", "alice"]).unwrap();
        match cli.command {
            Command::Member {
                command: MemberCommand::Invite { user_id, role },
            } => {
                assert_eq!(user_id, "alice");
                assert_eq!(role, "member");
            }
            _ => panic!("expected member invite"),
        }

        let cli = Cli::try_parse_from(["sbot", "member", "invite", "alice", "--role", "approver"])
            .unwrap();
        match cli.command {
            Command::Member {
                command: MemberCommand::Invite { role, .. },
            } => assert_eq!(role, "approver"),
            _ => panic!("expected member invite"),
        }

        let cli = Cli::try_parse_from(["sbot", "member", "revoke", "alice"]).unwrap();
        match cli.command {
            Command::Member {
                command: MemberCommand::Revoke { user_id },
            } => assert_eq!(user_id, "alice"),
            _ => panic!("expected member revoke"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "delegation",
            "create",
            "--from",
            "owner",
            "--to",
            "alice",
            "--scope",
            "approval",
            "--ref",
            "apr_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "--expires",
            "2030-01-01T00:00:00Z",
        ])
        .unwrap();
        match cli.command {
            Command::Delegation {
                command:
                    DelegationCommand::Create {
                        from,
                        to,
                        scope,
                        scope_ref,
                        expires,
                    },
            } => {
                assert_eq!(from, "owner");
                assert_eq!(to, "alice");
                assert_eq!(scope, "approval");
                assert_eq!(scope_ref.as_deref(), Some("apr_01J8Z9V6R6A0M2N4P6Q8S0T2V0"));
                assert_eq!(expires.as_deref(), Some("2030-01-01T00:00:00Z"));
            }
            _ => panic!("expected delegation create"),
        }

        let cli = Cli::try_parse_from(["sbot", "delegation", "list", "--all"]).unwrap();
        match cli.command {
            Command::Delegation {
                command: DelegationCommand::List { all },
            } => assert!(all),
            _ => panic!("expected delegation list"),
        }

        let cli = Cli::try_parse_from(["sbot", "delegation", "revoke", "dlg_1"]).unwrap();
        match cli.command {
            Command::Delegation {
                command: DelegationCommand::Revoke { delegation_id },
            } => assert_eq!(delegation_id, "dlg_1"),
            _ => panic!("expected delegation revoke"),
        }
    }

    #[test]
    fn approve_accepts_a_delegation_id() {
        let cli = Cli::try_parse_from([
            "sbot",
            "approve",
            "apr_1",
            "--approve",
            "--by",
            "alice",
            "--delegation",
            "dlg_1",
        ])
        .unwrap();
        match cli.command {
            Command::Approve { delegation, by, .. } => {
                assert_eq!(delegation.as_deref(), Some("dlg_1"));
                assert_eq!(by, "alice");
            }
            _ => panic!("expected approve"),
        }
    }

    #[test]
    fn context_create_parses_repeated_sources() {
        let cli = Cli::try_parse_from([
            "sbot",
            "context",
            "create",
            "--name",
            "Research",
            "--file",
            "notes.md",
            "--file",
            "a.txt",
            "--folder",
            "docs",
            "--url",
            "https://example.com/a",
        ])
        .unwrap();
        match cli.command {
            Command::Context {
                command:
                    ContextCommand::Create {
                        name,
                        files,
                        folders,
                        urls,
                    },
            } => {
                assert_eq!(name, "Research");
                assert_eq!(files, vec!["notes.md", "a.txt"]);
                assert_eq!(folders, vec!["docs"]);
                assert_eq!(urls, vec!["https://example.com/a"]);
            }
            _ => panic!("expected context create"),
        }
    }

    #[test]
    fn context_list_get_delete_parse() {
        let cli = Cli::try_parse_from(["sbot", "context", "list"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Context {
                command: ContextCommand::List
            }
        ));

        let cli = Cli::try_parse_from(["sbot", "context", "get", "ctx_1"]).unwrap();
        match cli.command {
            Command::Context {
                command: ContextCommand::Get { context_pack_id },
            } => assert_eq!(context_pack_id, "ctx_1"),
            _ => panic!("expected context get"),
        }

        let cli = Cli::try_parse_from(["sbot", "context", "delete", "ctx_1"]).unwrap();
        match cli.command {
            Command::Context {
                command: ContextCommand::Delete { context_pack_id },
            } => assert_eq!(context_pack_id, "ctx_1"),
            _ => panic!("expected context delete"),
        }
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
    fn email_draft_commands_parse() {
        let cli = Cli::try_parse_from([
            "sbot",
            "email",
            "create",
            "--to",
            "owner@example.com",
            "--subject",
            "Status",
            "--body",
            "All good",
        ])
        .unwrap();
        match cli.command {
            Command::Email {
                command:
                    EmailCommand::Create {
                        to, subject, body, ..
                    },
            } => {
                assert_eq!(to, "owner@example.com");
                assert_eq!(subject, "Status");
                assert_eq!(body, "All good");
            }
            _ => panic!("expected email draft create"),
        }

        let cli = Cli::try_parse_from(["sbot", "email", "approve", "emd_1"]).unwrap();
        match cli.command {
            Command::Email {
                command: EmailCommand::Approve { draft_id, .. },
            } => assert_eq!(draft_id, "emd_1"),
            _ => panic!("expected email draft approve"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "email",
            "cancel",
            "emd_1",
            "--reason",
            "changed my mind",
        ])
        .unwrap();
        match cli.command {
            Command::Email {
                command: EmailCommand::Cancel { draft_id, reason },
            } => {
                assert_eq!(draft_id, "emd_1");
                assert_eq!(reason.as_deref(), Some("changed my mind"));
            }
            _ => panic!("expected email draft cancel"),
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
    fn watchdog_status_and_diagnose_parse() {
        let cli = Cli::try_parse_from(["sbot", "watchdog", "status"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Watchdog {
                command: WatchdogCommand::Status
            }
        ));

        let cli = Cli::try_parse_from(["sbot", "watchdog", "diagnose", "tsk_1"]).unwrap();
        match cli.command {
            Command::Watchdog {
                command: WatchdogCommand::Diagnose { task_id },
            } => assert_eq!(task_id, "tsk_1"),
            _ => panic!("expected watchdog diagnose"),
        }

        assert!(Cli::try_parse_from(["sbot", "watchdog", "diagnose"]).is_err());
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
    fn diagnostics_export_parses_path_and_json_flag() {
        let cli = Cli::try_parse_from([
            "sbot",
            "--json",
            "diagnostics",
            "export",
            "/tmp/sbot-diag.json",
        ])
        .unwrap();
        assert!(cli.json);
        match cli.command {
            Command::Diagnostics {
                command: DiagnosticsCommand::Export { path },
            } => assert_eq!(path, "/tmp/sbot-diag.json"),
            _ => panic!("expected diagnostics export"),
        }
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

    #[test]
    fn feedback_add_and_list_parse() {
        let cli = Cli::try_parse_from([
            "sbot",
            "feedback",
            "add",
            "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "--kind",
            "correction",
            "--comment",
            "Use staging",
        ])
        .unwrap();
        match cli.command {
            Command::Feedback {
                command:
                    FeedbackCommand::Add {
                        task_id,
                        kind,
                        comment,
                        run,
                    },
            } => {
                assert_eq!(task_id, "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0");
                assert_eq!(kind, "correction");
                assert_eq!(comment.as_deref(), Some("Use staging"));
                assert!(run.is_none());
            }
            _ => panic!("expected feedback add"),
        }

        let cli = Cli::try_parse_from(["sbot", "feedback", "add", "task_x"]).unwrap();
        match cli.command {
            Command::Feedback {
                command: FeedbackCommand::Add { kind, .. },
            } => assert_eq!(kind, "up"),
            _ => panic!("expected feedback add"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "feedback",
            "list",
            "--task",
            "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "--limit",
            "5",
        ])
        .unwrap();
        match cli.command {
            Command::Feedback {
                command: FeedbackCommand::List { task, limit },
            } => {
                assert_eq!(task.as_deref(), Some("task_01J8Z9V6R6A0M2N4P6Q8S0T2V0"));
                assert_eq!(limit, 5);
            }
            _ => panic!("expected feedback list"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "feedback",
            "process",
            "fb_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
        ])
        .unwrap();
        match cli.command {
            Command::Feedback {
                command: FeedbackCommand::Process { feedback_id },
            } => assert_eq!(feedback_id, "fb_01J8Z9V6R6A0M2N4P6Q8S0T2V0"),
            _ => panic!("expected feedback process"),
        }
    }

    #[test]
    fn subscription_commands_parse() {
        let cli = Cli::try_parse_from([
            "sbot",
            "subscriptions",
            "add",
            "email_thread",
            "mail/thread-1",
            "--thread",
            "th_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "--label",
            "Release watch",
        ])
        .unwrap();
        match cli.command {
            Command::Subscriptions {
                command:
                    SubscriptionCommand::Add {
                        kind,
                        target,
                        thread,
                        label,
                    },
            } => {
                assert_eq!(kind, "email_thread");
                assert_eq!(target, "mail/thread-1");
                assert_eq!(thread.as_deref(), Some("th_01J8Z9V6R6A0M2N4P6Q8S0T2V0"));
                assert_eq!(label.as_deref(), Some("Release watch"));
            }
            _ => panic!("expected subscriptions add"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "subscriptions",
            "list",
            "--state",
            "muted",
            "--limit",
            "5",
        ])
        .unwrap();
        match cli.command {
            Command::Subscriptions {
                command: SubscriptionCommand::List { state, limit },
            } => {
                assert_eq!(state.as_deref(), Some("muted"));
                assert_eq!(limit, 5);
            }
            _ => panic!("expected subscriptions list"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "subscriptions",
            "mute",
            "sub_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
        ])
        .unwrap();
        match cli.command {
            Command::Subscriptions {
                command: SubscriptionCommand::Mute { subscription_id },
            } => assert_eq!(subscription_id, "sub_01J8Z9V6R6A0M2N4P6Q8S0T2V0"),
            _ => panic!("expected subscriptions mute"),
        }

        assert!(Cli::try_parse_from(["sbot", "subscriptions", "add", "thread"]).is_err());
    }

    #[test]
    fn thread_commands_parse() {
        let cli = Cli::try_parse_from(["sbot", "threads", "show", "th_01J8Z9V6R6A0M2N4P6Q8S0T2V0"])
            .unwrap();
        match cli.command {
            Command::Threads {
                command: ThreadCommand::Show { thread_id },
            } => assert_eq!(thread_id, "th_01J8Z9V6R6A0M2N4P6Q8S0T2V0"),
            _ => panic!("expected threads show"),
        }

        assert!(Cli::try_parse_from(["sbot", "threads", "show"]).is_err());
    }

    #[test]
    fn watch_commands_parse() {
        let cli = Cli::try_parse_from([
            "sbot",
            "watches",
            "add",
            "--name",
            "Deploy failures",
            "--action",
            "auto_task",
            "--channel",
            "cli",
            "--channel",
            "webhook",
            "--actor",
            "alice",
            "--all",
            "deploy",
            "--any",
            "failed",
            "--any",
            "error",
            "--cooldown",
            "60",
            "--max-hits-hour",
            "12",
        ])
        .unwrap();
        match cli.command {
            Command::Watches {
                command:
                    WatchCommand::Add {
                        name,
                        action,
                        channels,
                        actors,
                        keywords_all,
                        keywords_any,
                        cooldown,
                        max_hits_hour,
                        disabled,
                        case_sensitive,
                    },
            } => {
                assert_eq!(name, "Deploy failures");
                assert_eq!(action, "auto_task");
                assert_eq!(channels, vec!["cli", "webhook"]);
                assert_eq!(actors, vec!["alice"]);
                assert_eq!(keywords_all, vec!["deploy"]);
                assert_eq!(keywords_any, vec!["failed", "error"]);
                assert_eq!(cooldown, 60);
                assert_eq!(max_hits_hour, 12);
                assert!(!disabled);
                assert!(!case_sensitive);
            }
            _ => panic!("expected watches add"),
        }

        let cli =
            Cli::try_parse_from(["sbot", "watches", "list", "--enabled", "--limit", "5"]).unwrap();
        match cli.command {
            Command::Watches {
                command: WatchCommand::List { enabled, limit },
            } => {
                assert!(enabled);
                assert_eq!(limit, 5);
            }
            _ => panic!("expected watches list"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "watches",
            "test",
            "wh_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "deploy failed",
            "--channel",
            "cli",
            "--actor",
            "alice",
        ])
        .unwrap();
        match cli.command {
            Command::Watches {
                command:
                    WatchCommand::Test {
                        watch_id,
                        text,
                        channel,
                        actor,
                    },
            } => {
                assert_eq!(watch_id, "wh_01J8Z9V6R6A0M2N4P6Q8S0T2V0");
                assert_eq!(text, "deploy failed");
                assert_eq!(channel.as_deref(), Some("cli"));
                assert_eq!(actor.as_deref(), Some("alice"));
            }
            _ => panic!("expected watches test"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "watches",
            "hits",
            "--watch",
            "wh_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "--limit",
            "10",
        ])
        .unwrap();
        match cli.command {
            Command::Watches {
                command: WatchCommand::Hits { watch, limit },
            } => {
                assert_eq!(watch.as_deref(), Some("wh_01J8Z9V6R6A0M2N4P6Q8S0T2V0"));
                assert_eq!(limit, 10);
            }
            _ => panic!("expected watches hits"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "watches",
            "toggle",
            "wh_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "off",
        ])
        .unwrap();
        match cli.command {
            Command::Watches {
                command: WatchCommand::Toggle { watch_id, state },
            } => {
                assert_eq!(watch_id, "wh_01J8Z9V6R6A0M2N4P6Q8S0T2V0");
                assert_eq!(state, "off");
            }
            _ => panic!("expected watches toggle"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "watches",
            "hit-feedback",
            "whh_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "false-positive",
        ])
        .unwrap();
        match cli.command {
            Command::Watches {
                command: WatchCommand::HitFeedback { hit_id, feedback },
            } => {
                assert_eq!(hit_id, "whh_01J8Z9V6R6A0M2N4P6Q8S0T2V0");
                assert_eq!(feedback, "false-positive");
            }
            _ => panic!("expected watches hit-feedback"),
        }

        assert!(Cli::try_parse_from(["sbot", "watches", "add", "--action", "notify"]).is_err());
    }
}

#[cfg(test)]
mod project_tests {
    use super::*;

    #[test]
    fn run_accepts_project_and_optional_policy_flags() {
        let cli = Cli::try_parse_from([
            "sbot",
            "run",
            "--project",
            "prj_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "do it",
        ])
        .unwrap();
        match cli.command {
            Command::Run {
                autonomy,
                risk_ceiling,
                project,
                ..
            } => {
                assert!(autonomy.is_none());
                assert!(risk_ceiling.is_none());
                assert_eq!(project.as_deref(), Some("prj_01J8Z9V6R6A0M2N4P6Q8S0T2V0"));
            }
            _ => panic!("expected run"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "run",
            "--autonomy",
            "L3",
            "--risk-ceiling",
            "R1",
            "do it",
        ])
        .unwrap();
        match cli.command {
            Command::Run {
                autonomy,
                risk_ceiling,
                project,
                ..
            } => {
                assert_eq!(autonomy.as_deref(), Some("L3"));
                assert_eq!(risk_ceiling.as_deref(), Some("R1"));
                assert!(project.is_none());
            }
            _ => panic!("expected run"),
        }
    }

    #[test]
    fn project_commands_parse() {
        let cli =
            Cli::try_parse_from(["sbot", "projects", "list", "--status", "archived"]).unwrap();
        match cli.command {
            Command::Projects {
                command: ProjectCommand::List { status, limit },
            } => {
                assert_eq!(status.as_deref(), Some("archived"));
                assert_eq!(limit, 50);
            }
            _ => panic!("expected projects list"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "projects",
            "create",
            "Release 2.0",
            "--goal",
            "ship",
            "--autonomy",
            "L3",
            "--risk-ceiling",
            "R1",
            "--memory-scope",
            "project",
            "--member",
            "alice",
            "--member",
            "bob",
        ])
        .unwrap();
        match cli.command {
            Command::Projects {
                command:
                    ProjectCommand::Create {
                        name,
                        goal,
                        autonomy,
                        risk_ceiling,
                        memory_scope,
                        members,
                    },
            } => {
                assert_eq!(name, "Release 2.0");
                assert_eq!(goal.as_deref(), Some("ship"));
                assert_eq!(autonomy.as_deref(), Some("L3"));
                assert_eq!(risk_ceiling.as_deref(), Some("R1"));
                assert_eq!(memory_scope.as_deref(), Some("project"));
                assert_eq!(members, vec!["alice", "bob"]);
            }
            _ => panic!("expected projects create"),
        }

        for (action, expected) in [
            ("show", "show"),
            ("archive", "archive"),
            ("restore", "restore"),
            ("delete", "delete"),
        ] {
            let cli =
                Cli::try_parse_from(["sbot", "projects", action, "prj_01J8Z9V6R6A0M2N4P6Q8S0T2V0"])
                    .unwrap();
            match (cli.command, expected) {
                (
                    Command::Projects {
                        command: ProjectCommand::Show { project_id },
                    },
                    "show",
                )
                | (
                    Command::Projects {
                        command: ProjectCommand::Archive { project_id },
                    },
                    "archive",
                )
                | (
                    Command::Projects {
                        command: ProjectCommand::Restore { project_id },
                    },
                    "restore",
                )
                | (
                    Command::Projects {
                        command: ProjectCommand::Delete { project_id },
                    },
                    "delete",
                ) => assert_eq!(project_id, "prj_01J8Z9V6R6A0M2N4P6Q8S0T2V0"),
                _ => panic!("expected projects {expected}"),
            }
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "projects",
            "tasks",
            "prj_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "--limit",
            "5",
        ])
        .unwrap();
        match cli.command {
            Command::Projects {
                command: ProjectCommand::Tasks { project_id, limit },
            } => {
                assert_eq!(project_id, "prj_01J8Z9V6R6A0M2N4P6Q8S0T2V0");
                assert_eq!(limit, 5);
            }
            _ => panic!("expected projects tasks"),
        }

        assert!(Cli::try_parse_from(["sbot", "projects", "create"]).is_err());
    }

    #[test]
    fn skill_commands_parse() {
        let cli = Cli::try_parse_from([
            "sbot",
            "skills",
            "extract",
            "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
        ])
        .unwrap();
        match cli.command {
            Command::Skills {
                command: SkillCommand::Extract { task_id },
            } => assert_eq!(task_id, "task_01J8Z9V6R6A0M2N4P6Q8S0T2V0"),
            _ => panic!("expected skills extract"),
        }

        let cli =
            Cli::try_parse_from(["sbot", "skills", "list", "--state", "draft", "--limit", "5"])
                .unwrap();
        match cli.command {
            Command::Skills {
                command: SkillCommand::List { state, limit },
            } => {
                assert_eq!(state.as_deref(), Some("draft"));
                assert_eq!(limit, 5);
            }
            _ => panic!("expected skills list"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "skills",
            "run",
            "skl_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "ship the release",
            "--project",
            "prj_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "--device",
            "dev_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
        ])
        .unwrap();
        match cli.command {
            Command::Skills {
                command:
                    SkillCommand::Run {
                        skill_id,
                        input,
                        project,
                        device,
                    },
            } => {
                assert_eq!(skill_id, "skl_01J8Z9V6R6A0M2N4P6Q8S0T2V0");
                assert_eq!(input, "ship the release");
                assert_eq!(project.as_deref(), Some("prj_01J8Z9V6R6A0M2N4P6Q8S0T2V0"));
                assert_eq!(device.as_deref(), Some("dev_01J8Z9V6R6A0M2N4P6Q8S0T2V0"));
            }
            _ => panic!("expected skills run"),
        }

        let cli = Cli::try_parse_from([
            "sbot",
            "skills",
            "update",
            "skl_01J8Z9V6R6A0M2N4P6Q8S0T2V0",
            "--name",
            "Reviewed",
            "--description",
            "Reviewed steps",
        ])
        .unwrap();
        match cli.command {
            Command::Skills {
                command:
                    SkillCommand::Update {
                        skill_id,
                        name,
                        description,
                    },
            } => {
                assert_eq!(skill_id, "skl_01J8Z9V6R6A0M2N4P6Q8S0T2V0");
                assert_eq!(name.as_deref(), Some("Reviewed"));
                assert_eq!(description.as_deref(), Some("Reviewed steps"));
            }
            _ => panic!("expected skills update"),
        }

        for (action, expected) in [
            ("show", "show"),
            ("activate", "activate"),
            ("new-version", "new-version"),
            ("archive", "archive"),
        ] {
            let cli =
                Cli::try_parse_from(["sbot", "skills", action, "skl_01J8Z9V6R6A0M2N4P6Q8S0T2V0"])
                    .unwrap();
            match (cli.command, expected) {
                (
                    Command::Skills {
                        command: SkillCommand::Show { skill_id },
                    },
                    "show",
                )
                | (
                    Command::Skills {
                        command: SkillCommand::Activate { skill_id },
                    },
                    "activate",
                )
                | (
                    Command::Skills {
                        command: SkillCommand::NewVersion { skill_id },
                    },
                    "new-version",
                )
                | (
                    Command::Skills {
                        command: SkillCommand::Archive { skill_id },
                    },
                    "archive",
                ) => assert_eq!(skill_id, "skl_01J8Z9V6R6A0M2N4P6Q8S0T2V0"),
                _ => panic!("expected skills {expected}"),
            }
        }

        assert!(Cli::try_parse_from(["sbot", "skills", "extract"]).is_err());
    }
}
