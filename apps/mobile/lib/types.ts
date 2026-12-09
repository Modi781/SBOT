// Wire types used by the mobile screens. They mirror the JSON the daemon
// returns from `/rpc`; optional fields keep older daemons renderable.

export type TaskState =
  | "proposed"
  | "running"
  | "paused"
  | "waiting_approval"
  | "waiting_input"
  | "blocked"
  | "done"
  | "failed"
  | "cancelled"
  | "rejected"
  | "discarded";

export type ApprovalState = "pending" | "approved" | "rejected" | "expired" | "revoked";
export type RiskLevel = "R0" | "R1" | "R2" | "R3" | string;

export interface Mandate {
  goal?: string;
  autonomy?: string;
  risk_ceiling?: string;
  [key: string]: unknown;
}

export interface Task {
  id: string;
  workspace_id?: string;
  title: string;
  state: TaskState;
  mandate?: Mandate | null;
  created_at?: string;
  ended_at?: string | null;
}

export interface Run {
  id: string;
  task_id?: string;
  state: string;
  model?: string | null;
  started_at?: string;
  ended_at?: string | null;
}

export interface ActionRequest {
  tool?: string;
  arguments?: unknown;
  summary?: string;
  impact?: string;
  preview?: string | null;
  reversible?: boolean;
  compensator?: string | null;
}

export interface Approval {
  id: string;
  task_id: string;
  run_id?: string;
  action?: ActionRequest;
  risk: RiskLevel;
  state: ApprovalState;
  requested_at?: string;
  expires_at?: string;
  decided_at?: string | null;
  decided_by?: string | null;
  second_confirmed?: boolean;
}

export interface ReceiptAction {
  tool?: string;
  summary?: string;
  affected?: string | null;
  preview?: string | null;
  result?: string | null;
  cost_micros?: number;
  duration_ms?: number;
  reversible?: boolean;
  compensated?: boolean;
  at?: string;
}

export interface Receipt {
  id: string;
  task_id: string;
  actions: ReceiptAction[];
  state: "not_reversible" | "available" | "undone" | "expired" | "failed" | string;
  undo_expires_at?: string | null;
  undone_at?: string | null;
  created_at?: string;
}

export interface ReceiptUndoResult {
  receipt: Receipt;
  undone: number;
  failures: string[];
}

export interface EventEnvelope {
  id: string;
  seq: number;
  ts: string;
  kind: string;
  aggregate_id?: string;
  payload?: Record<string, unknown>;
}

export interface TaskGetResult {
  task: Task;
  runs: Run[];
  artifacts: unknown[];
  approvals: Approval[];
  receipt?: Receipt | null;
  events: EventEnvelope[];
}

export interface TaskListResult {
  tasks: Task[];
}

export interface ApprovalListResult {
  approvals: Approval[];
}

export interface ApprovalRespondResult {
  approval: Approval;
  task: Task;
}

export interface TaskCreateResult {
  task: Task;
  run: Run;
}

export type BotMessageRole = "user" | "assistant" | "report" | "system" | "event";

/** User-facing approval preset for the bot's workers. */
export type ApprovalMode = "confirm" | "autonomous" | "full_access";
/** Requested model reasoning effort. */
export type ReasoningEffort =
  | "off"
  | "minimal"
  | "low"
  | "medium"
  | "high"
  | "xhigh"
  | "max";

export interface Bot {
  id: string;
  workspace_id: string;
  name: string;
  instructions: string;
  model?: string | null;
  worker_model?: string | null;
  reasoning_effort?: ReasoningEffort | null;
  approval_mode?: ApprovalMode;
  is_default?: boolean;
  kind?: "user" | "watchdog";
  created_at: string;
  updated_at: string;
}

/** One conversation-rail row with its unread badge. */
export interface BotConversationSummary {
  bot_id: string;
  last_message_at?: string | null;
  last_role?: BotMessageRole | null;
  preview?: string;
  unread?: number;
}

export interface BotMessage {
  id: string;
  bot_id: string;
  workspace_id: string;
  role: BotMessageRole;
  content: string;
  task_id?: string | null;
  task_state?: TaskState | null;
  thread_id?: string | null;
  channel_id?: string | null;
  trigger_id?: string | null;
  metadata?: Record<string, unknown>;
  created_at: string;
}

export interface BotBinding {
  id: string;
  workspace_id: string;
  bot_id: string;
  channel_id?: string | null;
  thread_id?: string | null;
  created_at: string;
}

export interface BotBindingsResult {
  bindings: BotBinding[];
}

export interface BotThreadSummary {
  thread_id: string;
  channel_id?: string | null;
  message_count: number;
  last_role: BotMessageRole;
  preview: string;
  last_at: string;
}

export interface BotThreadsResult {
  threads: BotThreadSummary[];
}

export interface BotListResult {
  bots: Bot[];
  conversations?: BotConversationSummary[];
}

export interface BotCreateResult {
  bot: Bot;
}

export interface BotGetResult {
  bot: Bot;
  messages: BotMessage[];
  tasks: Task[];
  thinking: boolean;
  has_more?: boolean;
  last_read_message_id?: string | null;
  unread?: number;
}

/** Patch payload for `bot.update`; absent fields stay unchanged. */
export interface BotUpdateParams {
  bot_id: string;
  name?: string;
  instructions?: string;
  model?: string;
  reasoning_effort?: string;
  approval_mode?: ApprovalMode;
}

export interface BotUpdateResult {
  bot: Bot;
}

export interface BotMarkReadParams {
  bot_id: string;
  message_id?: string;
}

export interface BotMarkReadResult {
  last_read_message_id?: string | null;
  unread: number;
}

export interface BotMessageResult {
  message: BotMessage;
}

export interface InboxGroup {
  category: string;
  count: number;
}

export interface InboxSummary {
  groups: InboxGroup[];
  interruptions_today: number;
  interruption_budget: number;
  do_not_disturb: boolean;
}

export interface Brief {
  generated_at: string;
  completed: number;
  pending_decisions: number;
  anomalies: number;
  cost_micros: number;
  summary: string;
}

export interface Device {
  id: string;
  name: string;
  platform: string;
  status: string;
  last_seen_at?: string | null;
  capabilities?: string[];
}

export interface PairedClient {
  sid: string;
  name: string;
  platform: string;
  created_at?: string;
  last_seen_at?: string;
  expires_at?: string;
  role?: string;
  max_risk?: RiskLevel;
  revoked?: boolean;
}

export interface DeviceListResult {
  devices: Device[];
  paired_clients?: PairedClient[];
}

export interface ServerInfo {
  version: string;
  protocol_version: number;
  workspace_id?: string | null;
  model?: string | null;
  tls: boolean;
  tunnel?: string | null;
  tunnel_mode?: string | null;
  tunnel_demo_only?: boolean;
}

export interface PairingCreateResult {
  sid: string;
  code: string;
  endpoint: string;
  protocol_version: number;
  expires_at: string;
  workspace_id?: string;
  max_risk?: RiskLevel;
}

export interface PairingClaimResult {
  token: string;
  workspace_id?: string;
  max_risk?: RiskLevel;
  expires_at?: string;
  capabilities?: string[];
}

export interface PairingStatusResult {
  sid: string;
  claimed: boolean;
  expires_at: string;
}
