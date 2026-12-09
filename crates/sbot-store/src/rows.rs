//! Typed row mappers. Column names mirror the migration schema.

use rusqlite::Row;
use sbot_domain::{
    Approval, ApprovalDelegation, Artifact, Bot, BotMessage, Channel, ContextPack, Device,
    EventEnvelope, EventKind, Memory, Notification, OutboxEntry, Project, ProjectItem, Receipt,
    Run, Skill, Task, Thread, Trigger, Workspace, WorkspaceMember,
};

use crate::codec;
use crate::memories::MemoryVersion;
use crate::{AuditEntry, StoreError};

pub(crate) fn workspace(row: &Row<'_>) -> Result<Workspace, StoreError> {
    let id: String = row.get("id")?;
    let settings_json: String = row.get("settings_json")?;
    Ok(Workspace {
        id: codec::parse_id(&id, "workspace")?,
        name: row.get("name")?,
        settings: codec::from_json(&settings_json, "workspace.settings")?,
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn channel(row: &Row<'_>) -> Result<Channel, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let kind: String = row.get("kind")?;
    let config_json: String = row.get("config_json")?;
    Ok(Channel {
        id: codec::parse_id(&id, "channel")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        kind: codec::decode_wire(&kind, "channel.kind")?,
        config: codec::from_json(&config_json, "channel.config")?,
        enabled: row.get::<_, i64>("enabled")? != 0,
        read_position: row.get("read_position")?,
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn thread(row: &Row<'_>) -> Result<Thread, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let channel_id: String = row.get("channel_id")?;
    let state: String = row.get("state")?;
    Ok(Thread {
        id: codec::parse_id(&id, "thread")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        channel_id: codec::parse_id(&channel_id, "channel")?,
        external_id: row.get("external_id")?,
        title: row.get("title")?,
        state: codec::decode_wire(&state, "thread.state")?,
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn trigger(row: &Row<'_>) -> Result<Trigger, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let channel_id: String = row.get("channel_id")?;
    let thread_id: String = row.get("thread_id")?;
    let content_json: String = row.get("content_json")?;
    let disposition: String = row.get("disposition")?;
    Ok(Trigger {
        id: codec::parse_id(&id, "trigger")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        channel_id: codec::parse_id(&channel_id, "channel")?,
        thread_id: codec::parse_id(&thread_id, "thread")?,
        external_id: row.get("external_id")?,
        actor: row.get("actor")?,
        content: codec::from_json(&content_json, "trigger.content")?,
        disposition: codec::decode_wire(&disposition, "trigger.disposition")?,
        received_at: codec::time(row.get("received_at")?),
    })
}

pub(crate) fn bot(row: &Row<'_>) -> Result<Bot, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let kind: String = row.get("kind")?;
    Ok(Bot {
        id: codec::parse_id(&id, "bot")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        name: row.get("name")?,
        instructions: row.get("instructions")?,
        model: row.get("model")?,
        worker_model: row.get("worker_model")?,
        reasoning_effort: row
            .get::<_, Option<String>>("reasoning_effort")?
            .map(|value| codec::decode_wire(&value, "bot.reasoning_effort"))
            .transpose()?,
        approval_mode: codec::decode_wire(
            &row.get::<_, String>("approval_mode")?,
            "bot.approval_mode",
        )?,
        is_default: row.get::<_, i64>("is_default")? != 0,
        kind: codec::decode_wire(&kind, "bot.kind")?,
        created_at: codec::time(row.get("created_at")?),
        updated_at: codec::time(row.get("updated_at")?),
    })
}

pub(crate) fn bot_message(row: &Row<'_>) -> Result<BotMessage, StoreError> {
    let id: String = row.get("id")?;
    let bot_id: String = row.get("bot_id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let role: String = row.get("role")?;
    let task_id: Option<String> = row.get("task_id")?;
    let task_state: Option<String> = row.get("task_state")?;
    let thread_id: Option<String> = row.get("thread_id")?;
    let channel_id: Option<String> = row.get("channel_id")?;
    let trigger_id: Option<String> = row.get("trigger_id")?;
    let metadata_json: String = row.get("metadata_json")?;
    Ok(BotMessage {
        id: codec::parse_id(&id, "bot_message")?,
        bot_id: codec::parse_id(&bot_id, "bot")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        role: codec::decode_wire(&role, "bot_message.role")?,
        content: row.get("content")?,
        task_id: codec::parse_opt_id(task_id, "task")?,
        task_state: task_state
            .map(|value| codec::decode_wire(&value, "bot_message.task_state"))
            .transpose()?,
        thread_id: codec::parse_opt_id(thread_id, "thread")?,
        channel_id: codec::parse_opt_id(channel_id, "channel")?,
        trigger_id: codec::parse_opt_id(trigger_id, "trigger")?,
        dedupe_key: row.get("dedupe_key")?,
        metadata: codec::from_json(&metadata_json, "bot_message.metadata")?,
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn task(row: &Row<'_>) -> Result<Task, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let thread_id: Option<String> = row.get("thread_id")?;
    let state: String = row.get("state")?;
    let mandate_json: String = row.get("mandate_json")?;
    let policy_version: i64 = row.get("policy_version")?;
    let device_id: Option<String> = row.get("device_id")?;
    let project_id: Option<String> = row.get("project_id")?;
    let skill_id: Option<String> = row.get("skill_id")?;
    let memory_mode: String = row.get("memory_mode")?;
    Ok(Task {
        id: codec::parse_id(&id, "task")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        thread_id: codec::parse_opt_id(thread_id, "thread")?,
        title: row.get("title")?,
        state: codec::decode_wire(&state, "task.state")?,
        mandate: codec::from_json(&mandate_json, "task.mandate")?,
        policy_version: codec::to_u64(policy_version, "task.policy_version")?,
        device_id: codec::parse_opt_id(device_id, "device")?,
        project_id: codec::parse_opt_id(project_id, "project")?,
        skill_id: codec::parse_opt_id(skill_id, "skill")?,
        bot_id: codec::parse_opt_id(row.get("bot_id")?, "bot")?,
        memory_mode: codec::decode_wire(&memory_mode, "task.memory_mode")?,
        created_at: codec::time(row.get("created_at")?),
        ended_at: codec::opt_time(row.get("ended_at")?),
    })
}

pub(crate) fn project(row: &Row<'_>) -> Result<Project, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let status: String = row.get("status")?;
    let policy_json: String = row.get("policy_json")?;
    let members_json: String = row.get("members_json")?;
    Ok(Project {
        id: codec::parse_id(&id, "project")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        name: row.get("name")?,
        goal: row.get("goal")?,
        status: codec::decode_wire(&status, "project.status")?,
        policy: codec::from_json(&policy_json, "project.policy")?,
        members: codec::from_json(&members_json, "project.members")?,
        created_by: row.get("created_by")?,
        created_at: codec::time(row.get("created_at")?),
        updated_at: codec::time(row.get("updated_at")?),
    })
}

pub(crate) fn project_item(row: &Row<'_>) -> Result<ProjectItem, StoreError> {
    let project_id: String = row.get("project_id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let kind: String = row.get("kind")?;
    Ok(ProjectItem {
        id: row.get("id")?,
        project_id: codec::parse_id(&project_id, "project")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        kind: codec::decode_wire(&kind, "project_item.kind")?,
        item_id: row.get("item_id")?,
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn skill(row: &Row<'_>) -> Result<Skill, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let project_id: Option<String> = row.get("project_id")?;
    let version: i64 = row.get("version")?;
    let state: String = row.get("state")?;
    let steps_json: String = row.get("steps_json")?;
    let permissions_json: String = row.get("permissions_json")?;
    let source_task_id: Option<String> = row.get("source_task_id")?;
    Ok(Skill {
        id: codec::parse_id(&id, "skill")?,
        skill_key: row.get("skill_key")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        project_id: codec::parse_opt_id(project_id, "project")?,
        name: row.get("name")?,
        description: row.get("description")?,
        version: codec::to_u32(version, "skill.version")?,
        state: codec::decode_wire(&state, "skill.state")?,
        steps: codec::from_json(&steps_json, "skill.steps")?,
        permissions: codec::from_json(&permissions_json, "skill.permissions")?,
        source_task_id: codec::parse_opt_id(source_task_id, "task")?,
        created_by: row.get("created_by")?,
        created_at: codec::time(row.get("created_at")?),
        updated_at: codec::time(row.get("updated_at")?),
    })
}

pub(crate) fn run(row: &Row<'_>) -> Result<Run, StoreError> {
    let id: String = row.get("id")?;
    let task_id: String = row.get("task_id")?;
    let state: String = row.get("state")?;
    let report_json: Option<String> = row.get("report_json")?;
    Ok(Run {
        id: codec::parse_id(&id, "run")?,
        task_id: codec::parse_id(&task_id, "task")?,
        state: codec::decode_wire(&state, "run.state")?,
        model: row.get("model")?,
        started_at: codec::time(row.get("started_at")?),
        ended_at: codec::opt_time(row.get("ended_at")?),
        report: match report_json {
            Some(raw) => Some(codec::from_json(&raw, "run.report")?),
            None => None,
        },
    })
}

pub(crate) fn approval(row: &Row<'_>) -> Result<Approval, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let task_id: String = row.get("task_id")?;
    let run_id: String = row.get("run_id")?;
    let action_json: String = row.get("action_json")?;
    let risk: String = row.get("risk")?;
    let state: String = row.get("state")?;
    let decision_json: Option<String> = row.get("decision_json")?;
    Ok(Approval {
        id: codec::parse_id(&id, "approval")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        task_id: codec::parse_id(&task_id, "task")?,
        run_id: codec::parse_id(&run_id, "run")?,
        action: codec::from_json(&action_json, "approval.action")?,
        risk: codec::decode_wire(&risk, "approval.risk")?,
        policy_rule_id: row.get("policy_rule_id")?,
        state: codec::decode_wire(&state, "approval.state")?,
        requested_at: codec::time(row.get("requested_at")?),
        expires_at: codec::time(row.get("expires_at")?),
        decided_at: codec::opt_time(row.get("decided_at")?),
        decided_by: row.get("decided_by")?,
        delegation_id: row.get("delegation_id")?,
        decision: match decision_json {
            Some(raw) => Some(codec::from_json(&raw, "approval.decision")?),
            None => None,
        },
        second_confirmed: row.get::<_, i64>("second_confirmed")? != 0,
    })
}

pub(crate) fn workspace_member(row: &Row<'_>) -> Result<WorkspaceMember, StoreError> {
    let workspace_id: String = row.get("workspace_id")?;
    let role: String = row.get("role")?;
    let status: String = row.get("status")?;
    Ok(WorkspaceMember {
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        user_id: row.get("user_id")?,
        role: codec::decode_wire(&role, "member.role")?,
        status: codec::decode_wire(&status, "member.status")?,
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn approval_delegation(row: &Row<'_>) -> Result<ApprovalDelegation, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let scope: String = row.get("scope")?;
    let state: String = row.get("state")?;
    Ok(ApprovalDelegation {
        id: codec::parse_id(&id, "delegation")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        from_user: row.get("from_user")?,
        to_user: row.get("to_user")?,
        scope: codec::decode_wire(&scope, "delegation.scope")?,
        scope_ref: row.get("scope_ref")?,
        state: codec::decode_wire(&state, "delegation.state")?,
        expires_at: codec::opt_time(row.get("expires_at")?),
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn artifact(row: &Row<'_>) -> Result<Artifact, StoreError> {
    let id: String = row.get("id")?;
    let task_id: String = row.get("task_id")?;
    let metadata_json: String = row.get("metadata_json")?;
    Ok(Artifact {
        id: codec::parse_id(&id, "artifact")?,
        task_id: codec::parse_id(&task_id, "task")?,
        kind: row.get("kind")?,
        uri: row.get("uri")?,
        metadata: codec::from_json(&metadata_json, "artifact.metadata")?,
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn receipt(row: &Row<'_>) -> Result<Receipt, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let task_id: String = row.get("task_id")?;
    let actions_json: String = row.get("actions_json")?;
    let state: String = row.get("state")?;
    Ok(Receipt {
        id: codec::parse_id(&id, "receipt")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        task_id: codec::parse_id(&task_id, "task")?,
        actions: codec::from_json(&actions_json, "receipt.actions")?,
        state: codec::decode_wire(&state, "receipt.state")?,
        undo_expires_at: codec::opt_time(row.get("undo_expires_at")?),
        undone_at: codec::opt_time(row.get("undone_at")?),
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn notification(row: &Row<'_>) -> Result<Notification, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let category: String = row.get("category")?;
    let priority: String = row.get("priority")?;
    let state: String = row.get("state")?;
    let payload_json: String = row.get("payload_json")?;
    Ok(Notification {
        id: codec::parse_id(&id, "notification")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        user_id: row.get("user_id")?,
        category: codec::decode_wire(&category, "notification.category")?,
        priority: codec::decode_wire(&priority, "notification.priority")?,
        state: codec::decode_wire(&state, "notification.state")?,
        title: row.get("title")?,
        body: row.get("body")?,
        why: row.get("why")?,
        payload: codec::from_json(&payload_json, "notification.payload")?,
        created_at: codec::time(row.get("created_at")?),
        read_at: codec::opt_time(row.get("read_at")?),
        snoozed_until: codec::opt_time(row.get("snoozed_until")?),
        batch_id: row.get("batch_id")?,
    })
}

pub(crate) fn outbox_entry(row: &Row<'_>) -> Result<OutboxEntry, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let channel_id: Option<String> = row.get("channel_id")?;
    let payload_json: String = row.get("payload_json")?;
    let state: String = row.get("state")?;
    let attempts: i64 = row.get("attempts")?;
    Ok(OutboxEntry {
        id: codec::parse_id(&id, "outbox")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        channel_id: codec::parse_opt_id(channel_id, "channel")?,
        idempotency_key: row.get("idempotency_key")?,
        payload: codec::from_json(&payload_json, "outbox.payload")?,
        state: codec::decode_wire(&state, "outbox.state")?,
        attempts: codec::to_u32(attempts, "outbox.attempts")?,
        next_attempt_at: codec::opt_time(row.get("next_attempt_at")?),
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn device(row: &Row<'_>) -> Result<Device, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let capabilities_json: String = row.get("capabilities_json")?;
    let status: String = row.get("status")?;
    let max_concurrent_tasks: i64 = row.get("max_concurrent_tasks")?;
    let max_daily_tasks: i64 = row.get("max_daily_tasks")?;
    Ok(Device {
        id: codec::parse_id(&id, "device")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        name: row.get("name")?,
        platform: row.get("platform")?,
        public_key: row.get("public_key")?,
        capabilities: codec::from_json(&capabilities_json, "device.capabilities")?,
        status: codec::decode_wire(&status, "device.status")?,
        last_seen_at: codec::opt_time(row.get("last_seen_at")?),
        max_concurrent_tasks: codec::to_u32(max_concurrent_tasks, "device.max_concurrent_tasks")?,
        max_daily_tasks: codec::to_u32(max_daily_tasks, "device.max_daily_tasks")?,
    })
}

pub(crate) fn memory(row: &Row<'_>) -> Result<Memory, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let project_id: Option<String> = row.get("project_id")?;
    let scope_type: String = row.get("scope_type")?;
    let tier: String = row.get("tier")?;
    let kind: String = row.get("kind")?;
    let source_type: String = row.get("source_type")?;
    let sensitivity: String = row.get("sensitivity")?;
    let state: String = row.get("state")?;
    let superseded_by: Option<String> = row.get("superseded_by")?;
    Ok(Memory {
        id: codec::parse_id(&id, "memory")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        project_id: codec::parse_opt_id(project_id, "project")?,
        scope: codec::decode_wire(&scope_type, "memory.scope")?,
        scope_id: row.get("scope_id")?,
        tier: codec::decode_wire(&tier, "memory.tier")?,
        kind: codec::decode_wire(&kind, "memory.kind")?,
        title: row.get("title")?,
        content: row.get("content")?,
        source: codec::decode_wire(&source_type, "memory.source")?,
        source_ref: row.get("source_ref")?,
        confidence: row.get::<_, f64>("confidence")? as f32,
        sensitivity: codec::decode_wire(&sensitivity, "memory.sensitivity")?,
        state: codec::decode_wire(&state, "memory.state")?,
        pinned: row.get::<_, i64>("pinned")? != 0,
        superseded_by: codec::parse_opt_id(superseded_by, "memory")?,
        valid_from: codec::opt_time(row.get("valid_from")?),
        valid_to: codec::opt_time(row.get("valid_to")?),
        created_at: codec::time(row.get("created_at")?),
        updated_at: codec::time(row.get("updated_at")?),
    })
}

pub(crate) fn memory_version(row: &Row<'_>) -> Result<MemoryVersion, StoreError> {
    let tier: String = row.get("tier")?;
    let kind: String = row.get("kind")?;
    let state: String = row.get("state")?;
    Ok(MemoryVersion {
        id: row.get("id")?,
        version: row.get("version")?,
        title: row.get("title")?,
        content: row.get("content")?,
        tier: codec::decode_wire(&tier, "memory_version.tier")?,
        kind: codec::decode_wire(&kind, "memory_version.kind")?,
        state: codec::decode_wire(&state, "memory_version.state")?,
        confidence: row.get::<_, f64>("confidence")? as f32,
        pinned: row.get::<_, i64>("pinned")? != 0,
        source_ref: row.get("source_ref")?,
        edited_by: row.get("edited_by")?,
        reason: row.get("reason")?,
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn context_pack(row: &Row<'_>) -> Result<ContextPack, StoreError> {
    let id: String = row.get("id")?;
    let workspace_id: String = row.get("workspace_id")?;
    let task_id: Option<String> = row.get("task_id")?;
    let sources_json: String = row.get("sources_json")?;
    let state: String = row.get("state")?;
    Ok(ContextPack {
        id: codec::parse_id(&id, "context_pack")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        task_id: codec::parse_opt_id(task_id, "task")?,
        name: row.get("name")?,
        sources: codec::from_json(&sources_json, "context_pack.sources")?,
        state: codec::decode_wire(&state, "context_pack.state")?,
        created_at: codec::time(row.get("created_at")?),
    })
}

pub(crate) fn event(row: &Row<'_>) -> Result<EventEnvelope, StoreError> {
    let id: String = row.get("id")?;
    let v: i64 = row.get("v")?;
    let workspace_id: String = row.get("workspace_id")?;
    let seq: i64 = row.get("seq")?;
    let kind: String = row.get("kind")?;
    let causation_id: Option<String> = row.get("causation_id")?;
    let payload_json: String = row.get("payload_json")?;
    Ok(EventEnvelope {
        v: codec::to_u16(v, "event.v")?,
        id: codec::parse_id(&id, "event")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        seq: codec::to_u64(seq, "event.seq")?,
        ts: codec::time(row.get("created_at")?),
        kind: EventKind::from_wire(&kind)
            .ok_or_else(|| StoreError::Corrupt(format!("unknown event kind `{kind}`")))?,
        aggregate_id: row.get("aggregate_id")?,
        causation_id: codec::parse_opt_id(causation_id, "event")?,
        correlation_id: row.get("correlation_id")?,
        payload: codec::from_json(&payload_json, "event.payload")?,
    })
}

pub(crate) fn audit_entry(row: &Row<'_>) -> Result<AuditEntry, StoreError> {
    let workspace_id: String = row.get("workspace_id")?;
    let detail_json: String = row.get("detail_json")?;
    Ok(AuditEntry {
        id: row.get("id")?,
        workspace_id: codec::parse_id(&workspace_id, "workspace")?,
        ts: codec::time(row.get("ts")?),
        actor: row.get("actor")?,
        action: row.get("action")?,
        target: row.get("target")?,
        detail: codec::from_json(&detail_json, "audit.detail")?,
        prev_hash: row.get("prev_hash")?,
        hash: row.get("hash")?,
    })
}
