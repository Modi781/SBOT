//! HTTP JSON-RPC client and typed M1 method surface.

use std::future::Future;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use sbot_protocol::params::*;
use sbot_protocol::rpc::{JSONRPC_VERSION, Request, RequestId, Response};
use sbot_protocol::{Push, methods};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use ulid::Ulid;

use crate::config::ClientConfig;
use crate::error::ClientError;
use crate::stream::EventStream;

/// Generate a fresh ULID suitable for `idempotency_key` fields.
pub fn new_idempotency_key() -> String {
    Ulid::new().to_string()
}

fn ensure_idempotency_key(key: &mut Option<String>) {
    if key.is_none() {
        *key = Some(new_idempotency_key());
    }
}

fn empty_params() -> Value {
    Value::Object(serde_json::Map::new())
}

fn request_error(error: reqwest::Error) -> ClientError {
    if error.is_timeout() {
        return ClientError::Timeout;
    }
    ClientError::Http {
        status: error.status().map(|status| status.as_u16()),
        message: error.to_string(),
    }
}

fn truncate_body(body: &str) -> String {
    const MAX_CHARS: usize = 512;
    if body.chars().count() <= MAX_CHARS {
        return body.to_owned();
    }
    let mut truncated: String = body.chars().take(MAX_CHARS).collect();
    truncated.push_str("...");
    truncated
}

/// Cloneable JSON-RPC client for the SBOT daemon and remote API.
///
/// All requests are sent as `POST {base_url}/rpc`. A bearer token from
/// [`ClientConfig::token`] is attached to every request and never appears in
/// error messages or `Debug` output.
#[derive(Debug, Clone)]
pub struct SbotClient {
    http: reqwest::Client,
    config: ClientConfig,
}

impl SbotClient {
    /// Build a client from a validated configuration.
    pub fn new(config: ClientConfig) -> Result<Self, ClientError> {
        let mut headers = HeaderMap::new();
        if let Some(token) = config.token.as_deref() {
            let mut value = HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| {
                ClientError::Config("token is not a valid HTTP header value".into())
            })?;
            value.set_sensitive(true);
            headers.insert(AUTHORIZATION, value);
        }

        let http = reqwest::Client::builder()
            .timeout(config.timeout)
            .default_headers(headers)
            .build()
            .map_err(|error| {
                ClientError::Config(format!("failed to build HTTP client: {error}"))
            })?;

        Ok(Self { http, config })
    }

    /// Build a client from `SBOT_URL` / `SBOT_TOKEN`.
    pub fn from_env() -> Result<Self, ClientError> {
        Self::new(ClientConfig::from_env()?)
    }

    /// Access the configuration used by this client.
    pub fn config(&self) -> &ClientConfig {
        &self.config
    }

    /// Send one raw JSON-RPC request and return its `result`.
    ///
    /// The request id is a fresh ULID. Server-side JSON-RPC errors are
    /// converted to [`ClientError::Rpc`] with code, message and optional data.
    pub async fn rpc(
        &self,
        method: impl Into<String>,
        params: Value,
    ) -> Result<Value, ClientError> {
        let request = Request::new(
            RequestId::String(Ulid::new().to_string()),
            method.into(),
            params,
        );

        if let Some(path) = self.config.unix_socket.clone() {
            return self.rpc_unix(&path, &request).await;
        }

        let response = self
            .http
            .post(self.config.rpc_url())
            .json(&request)
            .send()
            .await
            .map_err(request_error)?;

        let status = response.status();
        let body = response.text().await.map_err(request_error)?;

        if !status.is_success() {
            return Err(ClientError::Http {
                status: Some(status.as_u16()),
                message: truncate_body(&body),
            });
        }

        let response: Response = serde_json::from_str(&body).map_err(|error| {
            ClientError::Protocol(format!(
                "invalid JSON-RPC response for `{}`: {error}",
                request.method
            ))
        })?;
        decode_response(&request.method, response)
    }

    /// Request/response RPC over the daemon's Unix socket.
    #[cfg(unix)]
    async fn rpc_unix(
        &self,
        path: &std::path::Path,
        request: &Request,
    ) -> Result<Value, ClientError> {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

        let timeout = self.config.timeout;
        let envelope = serde_json::json!({
            "token": self.config.token.as_deref().unwrap_or(""),
            "request": request,
        });
        let mut encoded = serde_json::to_vec(&envelope).map_err(|error| {
            ClientError::Protocol(format!("failed to encode unix request: {error}"))
        })?;
        encoded.push(b'\n');

        let exchange = async {
            let mut stream = tokio::net::UnixStream::connect(path)
                .await
                .map_err(unix_error)?;
            stream.write_all(&encoded).await.map_err(unix_error)?;
            stream.flush().await.map_err(unix_error)?;
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            let read = reader.read_line(&mut line).await.map_err(unix_error)?;
            if read == 0 {
                return Err(ClientError::Protocol(
                    "unix socket closed before a response".to_owned(),
                ));
            }
            Ok::<String, ClientError>(line)
        };
        let line = tokio::time::timeout(timeout, exchange)
            .await
            .map_err(|_| ClientError::Protocol("unix rpc timed out".to_owned()))??;
        let response: Response = serde_json::from_str(line.trim()).map_err(|error| {
            ClientError::Protocol(format!(
                "invalid unix JSON-RPC response for `{}`: {error}",
                request.method
            ))
        })?;
        decode_response(&request.method, response)
    }

    /// Unix sockets do not exist on this platform; configuring one is an
    /// explicit error rather than a silent fallback to HTTP.
    #[cfg(not(unix))]
    async fn rpc_unix(
        &self,
        _path: &std::path::Path,
        _request: &Request,
    ) -> Result<Value, ClientError> {
        Err(ClientError::Protocol(
            "Unix socket transport is not supported on this platform".to_owned(),
        ))
    }

    async fn call<P, R>(&self, method: &str, params: &P) -> Result<R, ClientError>
    where
        P: Serialize + ?Sized,
        R: DeserializeOwned,
    {
        let params = serde_json::to_value(params).map_err(|error| {
            ClientError::Protocol(format!("failed to serialize `{method}` params: {error}"))
        })?;
        let result = self.rpc(method, params).await?;
        serde_json::from_value(result)
            .map_err(|error| ClientError::Protocol(format!("invalid `{method}` result: {error}")))
    }

    async fn call_unit<P>(&self, method: &str, params: &P) -> Result<(), ClientError>
    where
        P: Serialize + ?Sized,
    {
        let params = serde_json::to_value(params).map_err(|error| {
            ClientError::Protocol(format!("failed to serialize `{method}` params: {error}"))
        })?;
        self.rpc(method, params).await.map(|_| ())
    }

    /// `server.health`.
    pub async fn health(&self) -> Result<ServerHealthResult, ClientError> {
        self.call(methods::SERVER_HEALTH, &empty_params()).await
    }

    /// `server.info`.
    pub async fn info(&self) -> Result<ServerInfoResult, ClientError> {
        self.call(methods::SERVER_INFO, &empty_params()).await
    }

    /// `workspace.list`.
    pub async fn list_workspaces(&self) -> Result<WorkspaceListResult, ClientError> {
        self.call(methods::WORKSPACE_LIST, &empty_params()).await
    }

    /// `workspace.export` (local-only).
    pub async fn export_workspace(
        &self,
        params: WorkspaceExportParams,
    ) -> Result<WorkspaceExportResult, ClientError> {
        self.call(methods::WORKSPACE_EXPORT, &params).await
    }

    /// `workspace.purge` (local-only, exact workspace-name confirmation).
    pub async fn purge_workspace(
        &self,
        params: WorkspacePurgeParams,
    ) -> Result<WorkspacePurgeReport, ClientError> {
        self.call(methods::WORKSPACE_PURGE, &params).await
    }

    /// `task.create`. Adds a ULID idempotency key when the params omit one.
    pub async fn create_task(
        &self,
        mut params: TaskCreateParams,
    ) -> Result<TaskCreateResult, ClientError> {
        ensure_idempotency_key(&mut params.idempotency_key);
        self.call(methods::TASK_CREATE, &params).await
    }

    /// `task.send`. Adds a ULID idempotency key when the params omit one.
    pub async fn send_task(&self, mut params: TaskSendParams) -> Result<(), ClientError> {
        ensure_idempotency_key(&mut params.idempotency_key);
        self.call_unit(methods::TASK_SEND, &params).await
    }

    /// `task.list`.
    pub async fn list_tasks(&self, params: TaskListParams) -> Result<TaskListResult, ClientError> {
        self.call(methods::TASK_LIST, &params).await
    }

    /// `task.get`.
    pub async fn get_task(&self, params: TaskIdParams) -> Result<TaskGetResult, ClientError> {
        self.call(methods::TASK_GET, &params).await
    }

    /// `email.draft.create`.
    pub async fn create_email_draft(
        &self,
        params: EmailDraftCreateParams,
    ) -> Result<EmailDraftResult, ClientError> {
        self.call(methods::EMAIL_DRAFT_CREATE, &params).await
    }

    /// `email.draft.list`.
    pub async fn list_email_drafts(
        &self,
        params: EmailDraftListParams,
    ) -> Result<EmailDraftListResult, ClientError> {
        self.call(methods::EMAIL_DRAFT_LIST, &params).await
    }

    /// `email.draft.submit`.
    pub async fn submit_email_draft(
        &self,
        params: EmailDraftIdParams,
    ) -> Result<EmailDraftResult, ClientError> {
        self.call(methods::EMAIL_DRAFT_SUBMIT, &params).await
    }

    /// `email.draft.approve`.
    pub async fn approve_email_draft(
        &self,
        params: EmailDraftApproveParams,
    ) -> Result<EmailDraftResult, ClientError> {
        self.call(methods::EMAIL_DRAFT_APPROVE, &params).await
    }

    /// `email.draft.reject`.
    pub async fn reject_email_draft(
        &self,
        params: EmailDraftRejectParams,
    ) -> Result<EmailDraftResult, ClientError> {
        self.call(methods::EMAIL_DRAFT_REJECT, &params).await
    }

    /// `email.draft.cancel`. Cancels a draft and, when possible, its queued
    /// outbox delivery. Fails with a conflict if delivery already started.
    pub async fn cancel_email_draft(
        &self,
        params: EmailDraftCancelParams,
    ) -> Result<EmailDraftResult, ClientError> {
        self.call(methods::EMAIL_DRAFT_CANCEL, &params).await
    }

    /// `feedback.create`. Captures a rating, correction or remember/forget
    /// signal; the server fills creator, timestamp and processing state.
    pub async fn create_feedback(
        &self,
        params: FeedbackCreateParams,
    ) -> Result<FeedbackResult, ClientError> {
        self.call(methods::FEEDBACK_CREATE, &params).await
    }

    /// `feedback.list`. Newest first; `task_id` filters one task.
    pub async fn list_feedback(
        &self,
        params: FeedbackListParams,
    ) -> Result<FeedbackListResult, ClientError> {
        self.call(methods::FEEDBACK_LIST, &params).await
    }

    /// `feedback.update` (local-only). Marks feedback processed or dismissed.
    pub async fn update_feedback(
        &self,
        params: FeedbackUpdateParams,
    ) -> Result<FeedbackResult, ClientError> {
        self.call(methods::FEEDBACK_UPDATE, &params).await
    }

    /// `feedback.process` (local-only). Turns remember/forget/correction
    /// feedback into a candidate memory for explicit review.
    pub async fn process_feedback(
        &self,
        params: FeedbackProcessParams,
    ) -> Result<FeedbackProcessResult, ClientError> {
        self.call(methods::FEEDBACK_PROCESS, &params).await
    }

    /// `subscriptions.create`. Follows a thread, PR, mail thread or topic.
    pub async fn create_subscription(
        &self,
        params: SubscriptionCreateParams,
    ) -> Result<SubscriptionResult, ClientError> {
        self.call(methods::SUBSCRIPTIONS_CREATE, &params).await
    }

    /// `subscriptions.list`. Rows include the computed direct-pass task.
    pub async fn list_subscriptions(
        &self,
        params: SubscriptionListParams,
    ) -> Result<SubscriptionListResult, ClientError> {
        self.call(methods::SUBSCRIPTIONS_LIST, &params).await
    }

    /// `subscriptions.update` (local-only). Mutes, unmutes or archives.
    pub async fn update_subscription(
        &self,
        params: SubscriptionUpdateParams,
    ) -> Result<SubscriptionResult, ClientError> {
        self.call(methods::SUBSCRIPTIONS_UPDATE, &params).await
    }

    /// `subscriptions.delete` (local-only). Removes a subscription.
    pub async fn delete_subscription(
        &self,
        params: SubscriptionDeleteParams,
    ) -> Result<SubscriptionResult, ClientError> {
        self.call(methods::SUBSCRIPTIONS_DELETE, &params).await
    }

    /// `threads.get`. One read-only aggregate for a thread: channel, triggers,
    /// tasks, subscriptions, direct-pass task and project attribution.
    pub async fn get_thread(
        &self,
        params: ThreadGetParams,
    ) -> Result<ThreadGetResult, ClientError> {
        self.call(methods::THREADS_GET, &params).await
    }

    /// `watches.create` (local-only). Creates a deterministic watch rule.
    pub async fn create_watch(
        &self,
        params: WatchCreateParams,
    ) -> Result<WatchResult, ClientError> {
        self.call(methods::WATCHES_CREATE, &params).await
    }

    /// `watches.list`. Oldest first; enabled-only filters disabled rules.
    pub async fn list_watches(
        &self,
        params: WatchListParams,
    ) -> Result<WatchListResult, ClientError> {
        self.call(methods::WATCHES_LIST, &params).await
    }

    /// `watches.update` (local-only). Replaces only the supplied fields.
    pub async fn update_watch(
        &self,
        params: WatchUpdateParams,
    ) -> Result<WatchResult, ClientError> {
        self.call(methods::WATCHES_UPDATE, &params).await
    }

    /// `watches.delete` (local-only). Removes a watch and its hit log.
    pub async fn delete_watch(
        &self,
        params: WatchDeleteParams,
    ) -> Result<WatchResult, ClientError> {
        self.call(methods::WATCHES_DELETE, &params).await
    }

    /// `watches.test`. Evaluates a watch against synthetic text only.
    pub async fn test_watch(
        &self,
        params: WatchTestParams,
    ) -> Result<WatchTestResult, ClientError> {
        self.call(methods::WATCHES_TEST, &params).await
    }

    /// `watches.hits`. Newest evaluation first, optionally for one watch.
    pub async fn list_watch_hits(
        &self,
        params: WatchHitsParams,
    ) -> Result<WatchHitsResult, ClientError> {
        self.call(methods::WATCHES_HITS, &params).await
    }

    /// `watches.hit_feedback` (local-only). Rates one hit as useful or a
    /// false positive; the verdict is stored on the hit and audited.
    pub async fn set_watch_hit_feedback(
        &self,
        params: WatchHitFeedbackParams,
    ) -> Result<WatchHitFeedbackResult, ClientError> {
        self.call(methods::WATCHES_HIT_FEEDBACK, &params).await
    }

    /// `projects.create`. The server fills the creator and timestamps.
    pub async fn create_project(
        &self,
        params: ProjectCreateParams,
    ) -> Result<ProjectResult, ClientError> {
        self.call(methods::PROJECTS_CREATE, &params).await
    }

    /// `projects.list`. Newest update first; `status` filters active/archived.
    pub async fn list_projects(
        &self,
        params: ProjectListParams,
    ) -> Result<ProjectListResult, ClientError> {
        self.call(methods::PROJECTS_LIST, &params).await
    }

    /// `projects.get`. Returns the aggregate and its attribution rows.
    pub async fn get_project(
        &self,
        params: ProjectIdParams,
    ) -> Result<ProjectGetResult, ClientError> {
        self.call(methods::PROJECTS_GET, &params).await
    }

    /// `projects.update`. Replaces only the supplied fields.
    pub async fn update_project(
        &self,
        params: ProjectUpdateParams,
    ) -> Result<ProjectResult, ClientError> {
        self.call(methods::PROJECTS_UPDATE, &params).await
    }

    /// `projects.archive`. Rejects new tasks while archived.
    pub async fn archive_project(
        &self,
        params: ProjectIdParams,
    ) -> Result<ProjectResult, ClientError> {
        self.call(methods::PROJECTS_ARCHIVE, &params).await
    }

    /// `projects.restore`. Reopens an archived project.
    pub async fn restore_project(
        &self,
        params: ProjectIdParams,
    ) -> Result<ProjectResult, ClientError> {
        self.call(methods::PROJECTS_RESTORE, &params).await
    }

    /// `projects.delete` (local-only). Tasks keep their history; item rows cascade.
    pub async fn delete_project(
        &self,
        params: ProjectIdParams,
    ) -> Result<ProjectResult, ClientError> {
        self.call(methods::PROJECTS_DELETE, &params).await
    }

    /// `projects.tasks`. Tasks attributed to one project, newest first.
    pub async fn list_project_tasks(
        &self,
        params: ProjectTasksParams,
    ) -> Result<ProjectTasksResult, ClientError> {
        self.call(methods::PROJECTS_TASKS, &params).await
    }

    /// `projects.items`. Attribution rows, optionally filtered by kind.
    pub async fn list_project_items(
        &self,
        params: ProjectItemsParams,
    ) -> Result<ProjectItemsResult, ClientError> {
        self.call(methods::PROJECTS_ITEMS, &params).await
    }

    /// `projects.overview`. Aggregate, bounded tasks, items by kind, project
    /// memories and counts in one response.
    pub async fn project_overview(
        &self,
        params: ProjectOverviewParams,
    ) -> Result<ProjectOverviewResult, ClientError> {
        self.call(methods::PROJECTS_OVERVIEW, &params).await
    }

    /// `skills.extract` (local controller). Persists a reviewable draft from a
    /// Done task's trajectory; repeated calls return the same draft.
    pub async fn extract_skill(
        &self,
        params: SkillExtractParams,
    ) -> Result<SkillResult, ClientError> {
        self.call(methods::SKILLS_EXTRACT, &params).await
    }

    /// `skills.list`. Newest update first, optionally filtered by state.
    pub async fn list_skills(
        &self,
        params: SkillListParams,
    ) -> Result<SkillListResult, ClientError> {
        self.call(methods::SKILLS_LIST, &params).await
    }

    /// `skills.get`. One skill version with steps and permissions.
    pub async fn get_skill(&self, params: SkillIdParams) -> Result<SkillResult, ClientError> {
        self.call(methods::SKILLS_GET, &params).await
    }

    /// `skills.update` (local controller, drafts only). Replaces supplied
    /// fields; absent fields keep their current value.
    pub async fn update_skill(
        &self,
        params: SkillUpdateParams,
    ) -> Result<SkillResult, ClientError> {
        self.call(methods::SKILLS_UPDATE, &params).await
    }

    /// `skills.activate` (local controller). Archives the prior active version.
    pub async fn activate_skill(&self, params: SkillIdParams) -> Result<SkillResult, ClientError> {
        self.call(methods::SKILLS_ACTIVATE, &params).await
    }

    /// `skills.new_version` (local controller). Forks the next draft version of
    /// the same lineage, copying the source content.
    pub async fn new_skill_version(
        &self,
        params: SkillIdParams,
    ) -> Result<SkillResult, ClientError> {
        self.call(methods::SKILLS_NEW_VERSION, &params).await
    }

    /// `skills.archive` (local controller). Keeps the row for history.
    pub async fn archive_skill(&self, params: SkillIdParams) -> Result<SkillResult, ClientError> {
        self.call(methods::SKILLS_ARCHIVE, &params).await
    }

    /// `skills.reuse` (controller). Creates an ordinary task guided by an
    /// active reviewed skill; policy and approvals still apply.
    pub async fn reuse_skill(
        &self,
        params: SkillReuseParams,
    ) -> Result<SkillReuseResult, ClientError> {
        self.call(methods::SKILLS_REUSE, &params).await
    }

    /// `device.register`.
    pub async fn register_device(
        &self,
        params: DeviceRegisterParams,
    ) -> Result<DeviceResult, ClientError> {
        self.call(methods::DEVICE_REGISTER, &params).await
    }

    /// `device.heartbeat`.
    pub async fn heartbeat_device(
        &self,
        params: DeviceHeartbeatParams,
    ) -> Result<DeviceResult, ClientError> {
        self.call(methods::DEVICE_HEARTBEAT, &params).await
    }

    /// `task.trace`.
    pub async fn task_trace(
        &self,
        params: TaskTraceParams,
    ) -> Result<TaskTraceResult, ClientError> {
        self.call(methods::TASK_TRACE, &params).await
    }

    /// `task.stop`.
    pub async fn stop_task(&self, params: TaskIdParams) -> Result<(), ClientError> {
        self.call_unit(methods::TASK_STOP, &params).await
    }

    /// `task.stop_all`. `workspace_id: None` stops the default workspace only.
    pub async fn stop_all_tasks(
        &self,
        params: TaskStopAllParams,
    ) -> Result<TaskStopAllResult, ClientError> {
        self.call(methods::TASK_STOP_ALL, &params).await
    }

    /// `task.pause`.
    pub async fn pause_task(&self, params: TaskIdParams) -> Result<(), ClientError> {
        self.call_unit(methods::TASK_PAUSE, &params).await
    }

    /// `task.resume`.
    pub async fn resume_task(&self, params: TaskIdParams) -> Result<(), ClientError> {
        self.call_unit(methods::TASK_RESUME, &params).await
    }

    /// `task.retry`.
    pub async fn retry_task(&self, params: TaskIdParams) -> Result<TaskCreateResult, ClientError> {
        self.call(methods::TASK_RETRY, &params).await
    }

    /// `task.migrate`.
    pub async fn migrate_task(
        &self,
        params: TaskMigrateParams,
    ) -> Result<TaskCreateResult, ClientError> {
        self.call(methods::TASK_MIGRATE, &params).await
    }

    /// `task.export` (local-only).
    pub async fn export_task(
        &self,
        params: TaskExportParams,
    ) -> Result<TaskExportResult, ClientError> {
        self.call(methods::TASK_EXPORT, &params).await
    }

    /// `task.purge` (local-only, explicit confirmation required).
    pub async fn purge_task(
        &self,
        params: TaskPurgeParams,
    ) -> Result<TaskPurgeReport, ClientError> {
        self.call(methods::TASK_PURGE, &params).await
    }

    /// `approval.list`.
    pub async fn list_approvals(
        &self,
        params: ApprovalListParams,
    ) -> Result<ApprovalListResult, ClientError> {
        self.call(methods::APPROVAL_LIST, &params).await
    }

    /// `approval.respond`.
    pub async fn respond_approval(
        &self,
        params: ApprovalRespondParams,
    ) -> Result<ApprovalRespondResult, ClientError> {
        self.call(methods::APPROVAL_RESPOND, &params).await
    }

    /// `approval.batch_respond`.
    pub async fn batch_respond_approvals(
        &self,
        params: ApprovalBatchRespondParams,
    ) -> Result<ApprovalBatchRespondResult, ClientError> {
        self.call(methods::APPROVAL_BATCH_RESPOND, &params).await
    }

    /// `member.list`.
    pub async fn list_members(
        &self,
        params: MemberListParams,
    ) -> Result<MemberListResult, ClientError> {
        self.call(methods::MEMBER_LIST, &params).await
    }

    /// `member.invite` (local-only).
    pub async fn invite_member(
        &self,
        params: MemberInviteParams,
    ) -> Result<MemberInviteResult, ClientError> {
        self.call(methods::MEMBER_INVITE, &params).await
    }

    /// `member.revoke` (local-only).
    pub async fn revoke_member(
        &self,
        params: MemberRevokeParams,
    ) -> Result<MemberRevokeResult, ClientError> {
        self.call(methods::MEMBER_REVOKE, &params).await
    }

    /// `delegation.list`.
    pub async fn list_delegations(
        &self,
        params: DelegationListParams,
    ) -> Result<DelegationListResult, ClientError> {
        self.call(methods::DELEGATION_LIST, &params).await
    }

    /// `delegation.create` (local-only).
    pub async fn create_delegation(
        &self,
        params: DelegationCreateParams,
    ) -> Result<DelegationCreateResult, ClientError> {
        self.call(methods::DELEGATION_CREATE, &params).await
    }

    /// `delegation.revoke` (local-only).
    pub async fn revoke_delegation(
        &self,
        params: DelegationRevokeParams,
    ) -> Result<DelegationRevokeResult, ClientError> {
        self.call(methods::DELEGATION_REVOKE, &params).await
    }

    /// `receipt.get`.
    pub async fn get_receipt(
        &self,
        params: ReceiptGetParams,
    ) -> Result<ReceiptGetResult, ClientError> {
        self.call(methods::RECEIPT_GET, &params).await
    }

    /// `receipt.undo`.
    pub async fn undo_receipt(
        &self,
        params: ReceiptUndoParams,
    ) -> Result<ReceiptUndoResult, ClientError> {
        self.call(methods::RECEIPT_UNDO, &params).await
    }

    /// `notification.list`.
    pub async fn list_notifications(
        &self,
        params: NotificationListParams,
    ) -> Result<NotificationListResult, ClientError> {
        self.call(methods::NOTIFICATION_LIST, &params).await
    }

    /// `notification.ack`.
    pub async fn ack_notification(&self, params: NotificationAckParams) -> Result<(), ClientError> {
        self.call_unit(methods::NOTIFICATION_ACK, &params).await
    }

    /// `notification.snooze`.
    pub async fn snooze_notification(
        &self,
        params: NotificationSnoozeParams,
    ) -> Result<(), ClientError> {
        self.call_unit(methods::NOTIFICATION_SNOOZE, &params).await
    }

    /// `inbox.summary`.
    pub async fn inbox_summary(
        &self,
        params: InboxSummaryParams,
    ) -> Result<InboxSummaryResult, ClientError> {
        self.call(methods::INBOX_SUMMARY, &params).await
    }

    /// `brief.get`.
    pub async fn brief(&self, params: BriefParams) -> Result<BriefResult, ClientError> {
        self.call(methods::BRIEF_GET, &params).await
    }

    /// `device.list`.
    pub async fn list_devices(
        &self,
        params: DeviceListParams,
    ) -> Result<DeviceListResult, ClientError> {
        self.call(methods::DEVICE_LIST, &params).await
    }

    /// `device.revoke`.
    pub async fn revoke_device(&self, params: DeviceRevokeParams) -> Result<(), ClientError> {
        self.call_unit(methods::DEVICE_REVOKE, &params).await
    }

    /// `device.enroll_ticket`: issue a one-time executor enrollment ticket.
    pub async fn issue_device_enroll_ticket(
        &self,
        params: DeviceEnrollTicketParams,
    ) -> Result<DeviceEnrollTicketResult, ClientError> {
        self.call(methods::DEVICE_ENROLL_TICKET, &params).await
    }

    /// `device.executors`: connected executor sessions.
    pub async fn list_executors(&self) -> Result<DeviceExecutorsResult, ClientError> {
        self.call(methods::DEVICE_EXECUTORS, &serde_json::json!({}))
            .await
    }

    /// `device.quotas.set` (controller). Replaces a device's concurrent and
    /// daily execution quotas.
    pub async fn set_device_quotas(
        &self,
        params: DeviceQuotasSetParams,
    ) -> Result<DeviceResult, ClientError> {
        self.call(methods::DEVICE_QUOTAS_SET, &params).await
    }

    /// `memory.list`.
    pub async fn list_memories(
        &self,
        params: MemoryListParams,
    ) -> Result<MemoryListResult, ClientError> {
        self.call(methods::MEMORY_LIST, &params).await
    }

    /// `memory.search`.
    pub async fn search_memories(
        &self,
        params: MemorySearchParams,
    ) -> Result<MemorySearchResult, ClientError> {
        self.call(methods::MEMORY_SEARCH, &params).await
    }

    /// `memory.episodes`.
    pub async fn memory_episodes(
        &self,
        params: MemoryEpisodesParams,
    ) -> Result<MemoryEpisodesResult, ClientError> {
        self.call(methods::MEMORY_EPISODES, &params).await
    }

    /// `memory.create`.
    pub async fn create_memory(
        &self,
        params: MemoryCreateParams,
    ) -> Result<MemoryCreateResult, ClientError> {
        self.call(methods::MEMORY_CREATE, &params).await
    }

    /// `memory.update`.
    pub async fn update_memory(
        &self,
        params: MemoryUpdateParams,
    ) -> Result<MemoryUpdateResult, ClientError> {
        self.call(methods::MEMORY_UPDATE, &params).await
    }

    /// `memory.delete`.
    pub async fn delete_memory(
        &self,
        params: MemoryDeleteParams,
    ) -> Result<MemoryDeleteResult, ClientError> {
        self.call(methods::MEMORY_DELETE, &params).await
    }

    /// `memory.versions` (requires `memory.read`).
    pub async fn memory_versions(
        &self,
        params: MemoryVersionsParams,
    ) -> Result<MemoryVersionsResult, ClientError> {
        self.call(methods::MEMORY_VERSIONS, &params).await
    }

    /// `memory.conflicts` (requires `memory.read`).
    pub async fn memory_conflicts(
        &self,
        params: MemoryConflictsParams,
    ) -> Result<MemoryConflictsResult, ClientError> {
        self.call(methods::MEMORY_CONFLICTS, &params).await
    }

    /// `memory.promote` (local-only).
    pub async fn promote_memory(
        &self,
        params: MemoryPromoteParams,
    ) -> Result<MemoryPromoteResult, ClientError> {
        self.call(methods::MEMORY_PROMOTE, &params).await
    }

    /// `memory.review` (local-only).
    pub async fn review_memory(
        &self,
        params: MemoryReviewParams,
    ) -> Result<MemoryReviewResult, ClientError> {
        self.call(methods::MEMORY_REVIEW, &params).await
    }

    /// `memory.rollback` (local-only).
    pub async fn rollback_memory(
        &self,
        params: MemoryRollbackParams,
    ) -> Result<MemoryRollbackResult, ClientError> {
        self.call(methods::MEMORY_ROLLBACK, &params).await
    }

    /// `memory.export` (local-only).
    pub async fn memory_export(
        &self,
        params: MemoryExportParams,
    ) -> Result<MemoryExportResult, ClientError> {
        self.call(methods::MEMORY_EXPORT, &params).await
    }

    /// `memory.import` (local-only).
    pub async fn memory_import(
        &self,
        params: MemoryImportParams,
    ) -> Result<MemoryImportResult, ClientError> {
        self.call(methods::MEMORY_IMPORT, &params).await
    }

    /// `context_pack.create` (local-only).
    pub async fn create_context_pack(
        &self,
        params: ContextPackCreateParams,
    ) -> Result<ContextPackCreateResult, ClientError> {
        self.call(methods::CONTEXT_PACK_CREATE, &params).await
    }

    /// `context_pack.list`.
    pub async fn list_context_packs(
        &self,
        params: ContextPackListParams,
    ) -> Result<ContextPackListResult, ClientError> {
        self.call(methods::CONTEXT_PACK_LIST, &params).await
    }

    /// `context_pack.get`.
    pub async fn get_context_pack(
        &self,
        params: ContextPackGetParams,
    ) -> Result<ContextPackGetResult, ClientError> {
        self.call(methods::CONTEXT_PACK_GET, &params).await
    }

    /// `context_pack.update` (local-only).
    pub async fn update_context_pack(
        &self,
        params: ContextPackUpdateParams,
    ) -> Result<ContextPackUpdateResult, ClientError> {
        self.call(methods::CONTEXT_PACK_UPDATE, &params).await
    }

    /// `context_pack.delete` (local-only).
    pub async fn delete_context_pack(
        &self,
        params: ContextPackDeleteParams,
    ) -> Result<ContextPackDeleteResult, ClientError> {
        self.call(methods::CONTEXT_PACK_DELETE, &params).await
    }

    /// `policy.get`.
    pub async fn policy_get(&self) -> Result<PolicyGetResult, ClientError> {
        self.call(methods::POLICY_GET, &empty_params()).await
    }

    /// `cost.summary`.
    pub async fn cost_summary(
        &self,
        params: CostSummaryParams,
    ) -> Result<CostSummaryResult, ClientError> {
        self.call(methods::COST_SUMMARY, &params).await
    }

    /// `cost.budget.get`.
    pub async fn cost_budget_get(
        &self,
        params: CostBudgetGetParams,
    ) -> Result<CostBudgetGetResult, ClientError> {
        self.call(methods::COST_BUDGET_GET, &params).await
    }

    /// `cost.budget.set` (local-only).
    pub async fn cost_budget_set(
        &self,
        params: CostBudgetSetParams,
    ) -> Result<CostBudgetGetResult, ClientError> {
        self.call(methods::COST_BUDGET_SET, &params).await
    }

    /// `cost.export` (local-only).
    pub async fn cost_export(
        &self,
        params: CostExportParams,
    ) -> Result<CostExportResult, ClientError> {
        self.call(methods::COST_EXPORT, &params).await
    }

    /// `settings.get`.
    pub async fn settings_get(&self) -> Result<SettingsGetResult, ClientError> {
        self.call(methods::SETTINGS_GET, &empty_params()).await
    }

    /// `settings.update`.
    pub async fn settings_update(&self, params: SettingsUpdateParams) -> Result<(), ClientError> {
        self.call_unit(methods::SETTINGS_UPDATE, &params).await
    }

    /// `onboarding.status`.
    pub async fn onboarding_status(
        &self,
        params: OnboardingStatusParams,
    ) -> Result<OnboardingStatusResult, ClientError> {
        self.call(methods::ONBOARDING_STATUS, &params).await
    }

    /// `onboarding.start`. Idempotent: keeps the first start timestamp.
    pub async fn onboarding_start(
        &self,
        params: OnboardingStartParams,
    ) -> Result<OnboardingStatusResult, ClientError> {
        self.call(methods::ONBOARDING_START, &params).await
    }

    /// `onboarding.complete`. Requires a configured model (real or mock).
    pub async fn onboarding_complete(
        &self,
        params: OnboardingCompleteParams,
    ) -> Result<OnboardingStatusResult, ClientError> {
        self.call(methods::ONBOARDING_COMPLETE, &params).await
    }

    /// `sync.since`.
    pub async fn sync_since(
        &self,
        params: SyncSinceParams,
    ) -> Result<SyncSinceResult, ClientError> {
        self.call(methods::SYNC_SINCE, &params).await
    }

    /// `sync.status`.
    pub async fn sync_status(&self) -> Result<SyncStatusResult, ClientError> {
        self.call(methods::SYNC_STATUS, &empty_params()).await
    }

    /// `pairing.create`.
    pub async fn pairing_create(
        &self,
        params: PairingCreateParams,
    ) -> Result<PairingCreateResult, ClientError> {
        self.call(methods::PAIRING_CREATE, &params).await
    }

    /// `pairing.claim`.
    pub async fn pairing_claim(
        &self,
        params: PairingClaimParams,
    ) -> Result<PairingClaimResult, ClientError> {
        self.call(methods::PAIRING_CLAIM, &params).await
    }

    /// `pairing.status`.
    pub async fn pairing_status(
        &self,
        params: PairingStatusParams,
    ) -> Result<PairingStatusResult, ClientError> {
        self.call(methods::PAIRING_STATUS, &params).await
    }

    /// `bot.create`.
    pub async fn create_bot(
        &self,
        params: BotCreateParams,
    ) -> Result<BotCreateResult, ClientError> {
        self.call(methods::BOT_CREATE, &params).await
    }

    /// `bot.list`.
    pub async fn list_bots(&self, params: BotListParams) -> Result<BotListResult, ClientError> {
        self.call(methods::BOT_LIST, &params).await
    }

    /// `bot.get`.
    pub async fn get_bot(&self, params: BotIdParams) -> Result<BotGetResult, ClientError> {
        self.call(methods::BOT_GET, &params).await
    }

    /// `bot.update`: patch model, reasoning effort, approval mode or text.
    pub async fn update_bot(
        &self,
        params: BotUpdateParams,
    ) -> Result<BotUpdateResult, ClientError> {
        self.call(methods::BOT_UPDATE, &params).await
    }

    /// `bot.mark_read`: advance the conversation read watermark.
    pub async fn mark_bot_read(
        &self,
        params: BotMarkReadParams,
    ) -> Result<BotMarkReadResult, ClientError> {
        self.call(methods::BOT_MARK_READ, &params).await
    }

    /// `bot.message`: append a user message and start one planning turn.
    pub async fn send_bot_message(
        &self,
        params: BotMessageParams,
    ) -> Result<BotMessageResult, ClientError> {
        self.call(methods::BOT_MESSAGE, &params).await
    }

    /// `bot.set_default`.
    pub async fn set_default_bot(
        &self,
        params: BotSetDefaultParams,
    ) -> Result<BotCreateResult, ClientError> {
        self.call(methods::BOT_SET_DEFAULT, &params).await
    }

    /// `bot.bind`.
    pub async fn bind_bot(&self, params: BotBindParams) -> Result<BotBindResult, ClientError> {
        self.call(methods::BOT_BIND, &params).await
    }

    /// `bot.unbind`.
    pub async fn unbind_bot(&self, params: BotUnbindParams) -> Result<BotBindResult, ClientError> {
        self.call(methods::BOT_UNBIND, &params).await
    }

    /// `bot.bindings.list`.
    pub async fn list_bot_bindings(
        &self,
        params: BotBindingsParams,
    ) -> Result<BotBindingsResult, ClientError> {
        self.call(methods::BOT_BINDINGS_LIST, &params).await
    }

    /// `bot.threads`: thread slices of one bot transcript.
    pub async fn list_bot_threads(
        &self,
        params: BotThreadsParams,
    ) -> Result<BotThreadsResult, ClientError> {
        self.call(methods::BOT_THREADS, &params).await
    }

    /// `bot.delete`: permanently remove one bot and its transcript.
    pub async fn delete_bot(
        &self,
        params: BotDeleteParams,
    ) -> Result<BotDeleteResult, ClientError> {
        self.call(methods::BOT_DELETE, &params).await
    }

    /// `watchdog.status`.
    pub async fn watchdog_status(&self) -> Result<WatchdogStatusResult, ClientError> {
        self.call(methods::WATCHDOG_STATUS, &empty_params()).await
    }

    /// `watchdog.tick`: drive the loop and lease it to this process.
    pub async fn watchdog_tick(
        &self,
        params: WatchdogTickParams,
    ) -> Result<WatchdogStatusResult, ClientError> {
        self.call(methods::WATCHDOG_TICK, &params).await
    }

    /// `watchdog.ask`: talk to the hidden Watchdog bot.
    pub async fn ask_watchdog(
        &self,
        params: WatchdogAskParams,
    ) -> Result<WatchdogAskResult, ClientError> {
        self.call(methods::WATCHDOG_ASK, &params).await
    }

    /// `watchdog.rules.propose`: validate a rule patch.
    pub async fn propose_watchdog_rules(
        &self,
        params: WatchdogRulesProposeParams,
    ) -> Result<WatchdogRulesProposalResult, ClientError> {
        self.call(methods::WATCHDOG_RULES_PROPOSE, &params).await
    }

    /// `watchdog.rules.apply`: apply a confirmed proposal.
    pub async fn apply_watchdog_rules(
        &self,
        params: WatchdogRulesApplyParams,
    ) -> Result<WatchdogRulesApplyResult, ClientError> {
        self.call(methods::WATCHDOG_RULES_APPLY, &params).await
    }

    /// `watchdog.diagnose`.
    pub async fn watchdog_diagnose(
        &self,
        task_id: sbot_domain::TaskId,
    ) -> Result<WatchdogDiagnoseResult, ClientError> {
        self.call(
            methods::WATCHDOG_DIAGNOSE,
            &WatchdogDiagnoseParams { task_id },
        )
        .await
    }

    /// `diagnostics.export` (local-only).
    ///
    /// Writes a redacted JSON bundle on the server host and returns its path,
    /// size and section names.
    pub async fn diagnostics_export(
        &self,
        params: DiagnosticsExportParams,
    ) -> Result<DiagnosticsExportResult, ClientError> {
        self.call(methods::DIAGNOSTICS_EXPORT, &params).await
    }

    /// `privacy.status` (local or paired `task.read`).
    pub async fn privacy_status(&self) -> Result<PrivacyStatus, ClientError> {
        self.call(methods::PRIVACY_STATUS, &PrivacyStatusParams {})
            .await
    }

    /// `health.status` (local or paired `task.read`).
    pub async fn health_status(
        &self,
        params: HealthStatusParams,
    ) -> Result<HealthStatusResult, ClientError> {
        self.call(methods::HEALTH_STATUS, &params).await
    }

    /// `health.test` (local or paired `task.read`; `model` also needs
    /// `task.write` and the controller role).
    pub async fn health_test(
        &self,
        params: HealthTestParams,
    ) -> Result<HealthTestResult, ClientError> {
        self.call(methods::HEALTH_TEST, &params).await
    }

    /// `audit.list` (local or paired `task.read`).
    pub async fn audit_list(
        &self,
        params: AuditListParams,
    ) -> Result<AuditListResult, ClientError> {
        self.call(methods::AUDIT_LIST, &params).await
    }

    /// `audit.verify` (local or paired `task.read`).
    pub async fn audit_verify(
        &self,
        params: AuditVerifyParams,
    ) -> Result<AuditVerifyResult, ClientError> {
        self.call(methods::AUDIT_VERIFY, &params).await
    }

    /// `audit.export` (local-only).
    pub async fn audit_export(
        &self,
        params: AuditExportParams,
    ) -> Result<AuditExportResult, ClientError> {
        self.call(methods::AUDIT_EXPORT, &params).await
    }

    /// `audit.prune` (local-only).
    pub async fn audit_prune(
        &self,
        params: AuditPruneParams,
    ) -> Result<AuditPruneResult, ClientError> {
        self.call(methods::AUDIT_PRUNE, &params).await
    }

    /// Subscribe with automatic exponential-backoff reconnection.
    ///
    /// Each reconnection sends `sync.subscribe` with the last observed
    /// sequence, so missed events can be replayed using `sync.since` on the
    /// server. The callback receives every non-heartbeat push and the current
    /// `last_seq`. This future only returns on a fatal, non-retryable error.
    pub async fn subscribe_with_reconnect<F, Fut>(
        &self,
        last_seq: u64,
        mut on_event: F,
    ) -> Result<(), ClientError>
    where
        F: FnMut(Push, u64) -> Fut,
        Fut: Future<Output = ()>,
    {
        let mut seq = last_seq;
        let mut attempt = 0u32;

        loop {
            match EventStream::connect(self, seq).await {
                Ok(mut stream) => {
                    attempt = 0;
                    loop {
                        match stream.next_event(Duration::from_secs(60)).await {
                            Ok(push) => {
                                seq = stream.last_seq();
                                on_event(push, seq).await;
                            }
                            Err(error) if error.is_retryable() => {
                                seq = stream.last_seq();
                                break;
                            }
                            Err(error) => return Err(error),
                        }
                    }
                }
                Err(error) if error.is_retryable() => {}
                Err(error) => return Err(error),
            }

            attempt = attempt.saturating_add(1);
            tokio::time::sleep(reconnect_delay(attempt)).await;
        }
    }
}

#[cfg(unix)]
fn unix_error(error: std::io::Error) -> ClientError {
    ClientError::Http {
        status: None,
        message: format!("unix socket: {error}"),
    }
}

fn decode_response(method: &str, response: Response) -> Result<Value, ClientError> {
    if response.jsonrpc != JSONRPC_VERSION {
        return Err(ClientError::Protocol(format!(
            "unsupported JSON-RPC version `{}`",
            response.jsonrpc
        )));
    }
    if let Some(error) = response.error {
        return Err(error.into());
    }
    response.result.ok_or_else(|| {
        ClientError::Protocol(format!(
            "JSON-RPC response for `{method}` contained no result"
        ))
    })
}

fn reconnect_delay(attempt: u32) -> Duration {
    const BASE_MILLIS: u64 = 250;
    const MAX_MILLIS: u64 = 30_000;
    let factor = 1u64 << attempt.min(7);
    Duration::from_millis(BASE_MILLIS.saturating_mul(factor).min(MAX_MILLIS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_valid_idempotency_keys() {
        let first = new_idempotency_key();
        let second = new_idempotency_key();
        assert!(first.parse::<Ulid>().is_ok());
        assert!(second.parse::<Ulid>().is_ok());
        assert_ne!(first, second);
    }

    #[test]
    fn fills_only_missing_idempotency_keys() {
        let mut key = None;
        ensure_idempotency_key(&mut key);
        assert!(key.as_deref().unwrap().parse::<Ulid>().is_ok());

        let existing = Some("caller-supplied-key".to_owned());
        let mut key = existing.clone();
        ensure_idempotency_key(&mut key);
        assert_eq!(key, existing);
    }

    #[test]
    fn reconnect_backoff_grows_and_caps() {
        assert_eq!(reconnect_delay(1), Duration::from_millis(500));
        assert_eq!(reconnect_delay(2), Duration::from_millis(1000));
        assert_eq!(reconnect_delay(100), Duration::from_millis(30_000));
    }
}
