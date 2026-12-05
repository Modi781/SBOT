import {
  FEEDBACK_KINDS,
  INBOX_GROUPS,
  INBOX_GROUP_LABELS,
  OFFLINE_QUEUE_KEY,
  OFFLINE_QUEUE_MAX,
  SUBSCRIPTION_KINDS,
  WATCH_ACTIONS,
  WATCH_CHANNEL_KINDS,
  WATCH_HIT_FEEDBACKS,
  applyEventsToState,
  applyPushToState,
  backoffDelay,
  budgetPercent,
  budgetStatus,
  canBatchApprove,
  costRows,
  canMigrateTask,
  canRetryTask,
  contextPackSourceCounts,
  countdownUrgency,
  diagnosticsConfirmOptions,
  enqueueOfflineCommand,
  eventKindToPushMethod,
  feedbackCandidateNotice,
  feedbackCreatesCandidate,
  feedbackKindLabel,
  feedbackKindView,
  feedbackStateLabel,
  filterProjects,
  filterSubscriptions,
  formatProjectMembers,
  parseProjectMembers,
  formatCost,
  formatDuration,
  formatJson,
  formatRelativeTime,
  formatRisk,
  formatState,
  formatTimestamp,
  graphEdges,
  graphKindLabel,
  graphNodeLabel,
  groupGraphNodes,
  groupNotifications,
  groupReportCitations,
  healthStatusView,
  isQueueableRpc,
  isTerminalTaskState,
  memoryVersionSummary,
  mergeTaskEvents,
  normalizeCategory,
  normalizeContextSourceKind,
  opsBudgetView,
  opsProviderRows,
  opsWatchdogAlerts,
  parseContextSourceRows,
  parseRpcError,
  privacyStatusView,
  projectItemGroups,
  projectListSummary,
  projectOverviewStats,
  projectPolicySummary,
  projectStatusLabel,
  safeJsonParse,
  SKILL_ARGUMENT_MAX,
  skillPermissionSummary,
  skillReuseBlockReason,
  skillStateLabel,
  skillStepRows,
  sliceTimeline,
  stopAllSummary,
  subscriptionKindLabel,
  subscriptionStateLabel,
  suggestTaskExportPath,
  taskActions,
  threadTaskSummary,
  threadTriggerPreview,
  truncate,
  validateProjectDraft,
  validateSubscriptionDraft,
  watchActionLabel,
  watchConditionSummary,
  watchFeedbackLabel,
  watchHitLabel,
  withoutOfflineCommand,
  workspaceExportSummary,
  workspacePurgeReady,
  workspacePurgeSummary,
} from "./logic.mjs";

const TOKEN_KEY = "sbot.session.token";
const LOCAL_KEY = "sbot.session.local";
const HEARTBEAT_TIMEOUT_MS = 30_000;
const RPC_TIMEOUT_MS = 15_000;
const MAX_TIMELINE = 1000;
const TIMELINE_PAGE = 200;
const DELTA_FLUSH_MS = 16;
const CONTEXT_GRAPH_DEPTH = 2;
const CONTEXT_GRAPH_LIMIT = 10;
const CONTEXT_GRAPH_SOURCE_KINDS = new Set(["artifact", "memory", "approval"]);
const WATCH_LIST_LIMIT = 500;
const WATCH_HITS_LIMIT = 100;
const WATCH_TERM_MAX = 32;
const WATCH_TERM_LENGTH_MAX = 200;
const WATCH_NAME_MAX = 200;
const WATCH_MAX_HITS_PER_HOUR = 1000;
const PROJECT_LIST_LIMIT = 500;
const PROJECT_TASKS_LIMIT = 100;
const SKILL_LIST_LIMIT = 500;

const NAV_ITEMS = [
  { key: "inbox", label: "Inbox", glyph: "In", href: "#/inbox", mobile: true },
  { key: "tasks", label: "Tasks", glyph: "Tk", href: "#/tasks", mobile: true },
  { key: "bots", label: "Bots", glyph: "Bo", href: "#/bots", mobile: true },
  { key: "projects", label: "Projects", glyph: "Pj", href: "#/projects" },
  { key: "skills", label: "Skills", glyph: "Sk", href: "#/skills" },
  { key: "approvals", label: "Approvals", glyph: "Ap", href: "#/approvals", mobile: true },
  { key: "receipts", label: "Receipts", glyph: "Rc", href: "#/receipts" },
  { key: "context-packs", label: "Context", glyph: "Cp", href: "#/context-packs" },
  { key: "memory", label: "Memory", glyph: "Mm", href: "#/memory" },
  { key: "subscriptions", label: "Subscriptions", glyph: "Sb", href: "#/subscriptions" },
  { key: "watches", label: "Watches", glyph: "Wt", href: "#/watches" },
  { key: "devices", label: "Devices", glyph: "Dv", href: "#/devices", mobile: true },
  { key: "watchdog", label: "Watchdog", glyph: "Wd", href: "#/watchdog" },
  { key: "health", label: "Health", glyph: "Hl", href: "#/health" },
  { key: "ops", label: "Ops", glyph: "Op", href: "#/ops" },
  { key: "settings", label: "Settings", glyph: "St", href: "#/settings", mobile: true },
];

const dom = {
  boot: document.getElementById("boot-screen"),
  gate: document.getElementById("gate"),
  app: document.getElementById("app"),
  screen: document.getElementById("screen"),
  main: document.getElementById("main-content"),
  inspector: document.getElementById("inspector"),
  inspectorBody: document.getElementById("inspector-body"),
  inspectorToggle: document.getElementById("inspector-toggle"),
  inspectorClose: document.getElementById("inspector-close"),
  inspectorScrim: document.getElementById("inspector-scrim"),
  navList: document.getElementById("nav-list"),
  bottomNav: document.getElementById("bottom-nav"),
  navToggle: document.getElementById("nav-toggle"),
  navOverlay: document.getElementById("nav-overlay"),
  workspaceName: document.getElementById("workspace-name"),
  modeChip: document.getElementById("mode-chip"),
  connChip: document.getElementById("conn-chip"),
  connText: document.getElementById("conn-text"),
  banner: document.getElementById("conn-banner"),
  bannerText: document.getElementById("conn-banner-text"),
  connRetry: document.getElementById("conn-retry"),
  refreshBtn: document.getElementById("refresh-btn"),
  sidebarBudget: document.getElementById("sidebar-budget"),
  sidebarVersion: document.getElementById("sidebar-version"),
  modalRoot: document.getElementById("modal-root"),
  announcer: document.getElementById("announcer"),
};

let state = {
  isLocal: false,
  authSource: "none",
  connection: "idle",
  hadOnline: false,
  online: navigator.onLine !== false,
  queuedCount: 0,
  lastSeq: 0,
  workspaceId: null,
  workspaces: [],
  route: {
    name: "inbox",
    id: null,
    query: {},
  },
  loading: false,
  screenError: null,
  actionError: null,
  actionNotice: null,
  localOnlyNotice: null,

  tasks: [],
  approvals: [],
  notifications: [],
  receiptsByTask: {},
  eventsByTask: {},
  deltas: {},
  watchdogAlerts: [],
  watchdogInterventions: [],

  inboxSummary: null,
  brief: null,
  taskDetail: null,
  timelineVisible: {},
  messageDrafts: {},
  batchSelected: new Set(),
  batchErrors: [],
  batchNotice: null,
  flashApproval: null,
  approvalErrors: new Map(),
  approvalEdits: new Map(),
  secondCodes: new Map(),
  openSnooze: null,

  memories: [],
  memoryFilter: "active",
  memoryQuery: "",
  memoryQueryDraft: "",

  contextPacks: [],
  contextPacksError: null,
  contextPackDetail: null,

  subscriptions: [],
  subscriptionFilter: "all",
  threadDetail: null,

  watches: [],

  projects: [],
  projectsError: null,
  projectDetail: null,
  projectFilter: "active",

  skills: [],
  skillFilter: "all",
  skillExtractTaskId: "",

  diagnosticsPath: "",
  diagnosticsExport: null,
  diagnosticsError: null,
  auditExportPath: "",
  auditExportResult: null,
  auditExportError: null,

  bots: [],
  botView: null,
  botBindings: [],

  devices: [],
  deviceUsage: [],
  pairedClients: [],
  pairing: null,
  pairingStatus: null,
  pairingClaimed: false,
  pairingPollTimer: null,
  pairingError: null,

  settings: null,
  settingsErrors: {},
  workspaceExportPath: "",
  workspaceExportResult: null,
  workspaceExportError: null,
  purgeNameDraft: "",
  purgeChecked: false,
  purgeResult: null,
  purgeError: null,
  policy: null,
  costs: null,
  costDimension: "task",
  costExportPath: "",
  costExportFormat: "csv",
  costExportResult: null,
  watchdog: null,
  serverInfo: null,
  privacy: null,
  health: null,
  healthProbes: {},
  opsErrors: {},
  opsLoading: {},
  focusedSettingsSection: null,
  onboarding: null,
  onboardingStartRequested: false,
  welcomeChecked: false,

  receiptDetail: null,
  undoFailures: {},

  dirty: false,
  syncing: false,
  routeSeq: 0,
  pendingDeltas: new Map(),
  seenNotifications: new Set(),
  seenApprovals: new Set(),
  focusedApprovalId: null,
};

const navEls = new Map();
let renderQueued = false;
let tickTimer = null;
let deltaTimer = null;
let bannerTimer = null;
let modalToken = 0;
let modalDepth = 0;
let modalCloseCallback = null;
let modalLastFocus = null;
let uid = 0;

class ClientError extends Error {
  constructor(info, cause) {
    super(info?.message || "Request failed.");
    this.name = "ClientError";
    this.info = info || { message: "Request failed." };
    this.cause = cause;
  }
}

function nextUid(prefix = "id") {
  uid += 1;
  return `${prefix}-${uid}`;
}

function isObj(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function extractInfo(error) {
  if (error instanceof ClientError && error.info) return error.info;
  return (
    parseRpcError(error) || {
      code: null,
      kind: "unknown",
      message: "Something went wrong. Retry.",
      localOnly: false,
      authRequired: false,
      retryable: false,
    }
  );
}

/**
 * Classify a replay failure:
 * - stop: auth/policy failures; keep the whole queue for a future session.
 * - resolved: the object/state no longer exists (404/409); server wins.
 * - network: transport still down; keep the remainder and retry later.
 * - error: permanent failure for this entry only; drop it and notify.
 */
function replayDisposition(error) {
  const info = extractInfo(error);
  const status = Number(info.httpStatus) || null;
  const code = Number(info.code) || null;
  if (
    status === 401 ||
    status === 403 ||
    info.authRequired === true ||
    info.policyDenied === true ||
    code === 40101 ||
    code === 40102 ||
    code === 40301
  ) {
    return "stop";
  }
  if (status === 404 || status === 409 || code === 40401 || code === 40901 || code === 40902) {
    return "resolved";
  }
  if (info.kind === "network" || info.kind === "timeout") return "network";
  return "error";
}

function readStored(key) {
  try {
    return sessionStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStored(key, value) {
  try {
    sessionStorage.setItem(key, value);
  } catch {
    /* sessionStorage may be unavailable; keep the token in memory only. */
  }
}

function removeStored(key) {
  try {
    sessionStorage.removeItem(key);
  } catch {
    /* ignore */
  }
}

function readQueueStored() {
  try {
    return localStorage.getItem(OFFLINE_QUEUE_KEY);
  } catch {
    return null;
  }
}

function writeQueueStored(value) {
  try {
    localStorage.setItem(OFFLINE_QUEUE_KEY, value);
  } catch {
    /* Queue persistence is best-effort; the in-memory queue still works. */
  }
}

function removeQueueStored() {
  try {
    localStorage.removeItem(OFFLINE_QUEUE_KEY);
  } catch {
    /* ignore */
  }
}

/** Load and validate the persisted offline queue, dropping malformed entries. */
function loadOfflineQueue() {
  const raw = readQueueStored();
  if (!raw) return [];
  let parsed;
  try {
    parsed = JSON.parse(raw);
  } catch {
    removeQueueStored();
    return [];
  }
  if (!Array.isArray(parsed)) {
    removeQueueStored();
    return [];
  }
  const queue = [];
  for (const item of parsed) {
    if (!isObj(item) || !isQueueableRpc(item.method) || !isObj(item.params)) continue;
    queue.push({
      id: typeof item.id === "string" && item.id ? item.id : nextUid("offline"),
      method: item.method,
      params: item.params,
      queued_at:
        typeof item.queued_at === "string" && item.queued_at
          ? item.queued_at
          : new Date().toISOString(),
    });
  }
  const trimmed = queue.slice(-OFFLINE_QUEUE_MAX);
  if (trimmed.length === 0) {
    if (parsed.length > 0) removeQueueStored();
  } else if (trimmed.length !== parsed.length) {
    writeQueueStored(JSON.stringify(trimmed));
  }
  return trimmed;
}

function consumeUrlToken() {
  let token = null;
  let url;
  try {
    url = new URL(location.href);
  } catch {
    return null;
  }

  if (url.searchParams.has("token")) {
    const value = url.searchParams.get("token");
    if (value) token = value;
    url.searchParams.delete("token");
  }

  const hash = url.hash.startsWith("#") ? url.hash.slice(1) : url.hash;
  if (hash) {
    const [path, query = ""] = hash.split("?");
    if (path.startsWith("token=")) {
      const params = new URLSearchParams(path);
      const value = params.get("token");
      if (value) token = value;
      url.hash = "#/inbox";
    } else if (query.includes("token=")) {
      const params = new URLSearchParams(query);
      if (params.has("token")) {
        const value = params.get("token");
        if (value) token = value;
        params.delete("token");
        url.hash = `#${path}${params.toString() ? `?${params.toString()}` : ""}`;
      }
    }
  }

  if (token) {
    try {
      history.replaceState(null, "", `${url.pathname}${url.search}${url.hash}`);
    } catch {
      /* ignore history restrictions */
    }
  }
  return token;
}

function tokenFromEntry(raw) {
  const value = String(raw ?? "").trim();
  if (!value) return null;
  if (!/^https?:\/\//i.test(value)) return value;
  try {
    const url = new URL(value);
    const fromQuery = url.searchParams.get("token");
    if (fromQuery) return fromQuery;
    const hash = url.hash.startsWith("#") ? url.hash.slice(1) : url.hash;
    if (hash) {
      const params = new URLSearchParams(hash);
      const fromHash = params.get("token");
      if (fromHash) return fromHash;
      const fromHashQuery = new URLSearchParams(hash.split("?")[1] || "").get("token");
      if (fromHashQuery) return fromHashQuery;
    }
  } catch {
    return null;
  }
  return null;
}

class ClientPort {
  constructor() {
    this.token = null;
    this.isLocal = false;
    this.authSource = "none";
    this.bootstrapReason = null;
    this.ws = null;
    this.manualClose = false;
    this.reconnectTimer = null;
    this.heartbeatTimer = null;
    this.reconnectAttempt = 0;
    this.lastMessageAt = 0;
    this.listeners = new Set();
    this.onStatus = null;
    this.onAuthLost = null;
    this.rpcId = 0;
    this.offlineQueue = loadOfflineQueue();
    this.replayingQueue = false;
    this.queueFlushPromise = null;
    this.queueGeneration = 0;
  }

  get hasToken() {
    return typeof this.token === "string" && this.token.length > 0;
  }

  get queuedCount() {
    return this.offlineQueue.length;
  }

  async bootstrap() {
    const urlToken = consumeUrlToken();
    if (urlToken) {
      this.setToken(urlToken, false, "url");
      return;
    }
    const stored = readStored(TOKEN_KEY);
    if (stored) {
      this.token = stored;
      this.isLocal = readStored(LOCAL_KEY) === "1";
      this.authSource = "stored";
      return;
    }
    const result = await this.fetchLocalSession();
    this.authSource = result.ok ? "session" : "none";
    this.bootstrapReason = result.reason || null;
  }

  setToken(token, isLocal, source) {
    this.token = token;
    this.isLocal = Boolean(isLocal);
    this.authSource = source || "manual";
    writeStored(TOKEN_KEY, token);
    writeStored(LOCAL_KEY, this.isLocal ? "1" : "0");
    state.isLocal = this.isLocal;
    state.authSource = this.authSource;
  }

  clearToken() {
    this.token = null;
    // Invalidate any in-flight replay before dropping the queue.
    this.queueGeneration += 1;
    this.offlineQueue = [];
    removeQueueStored();
    removeStored(TOKEN_KEY);
    removeStored(LOCAL_KEY);
    this.setStatus("queued", { queued: 0 });
    this.emit({ type: "queue", queued: 0 });
  }

  persistOfflineQueue() {
    if (this.offlineQueue.length === 0) removeQueueStored();
    else writeQueueStored(JSON.stringify(this.offlineQueue));
  }

  async fetchLocalSession() {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), RPC_TIMEOUT_MS);
    try {
      const response = await fetch("/api/session", {
        method: "GET",
        credentials: "same-origin",
        cache: "no-store",
        headers: { Accept: "application/json" },
        signal: controller.signal,
      });
      if (!response.ok) {
        return { ok: false, reason: response.status === 401 || response.status === 403 ? "unavailable" : "http" };
      }
      const payload = await response.json();
      if (payload && typeof payload.token === "string" && payload.token.length > 0) {
        this.setToken(payload.token, true, "session");
        return { ok: true, reason: null };
      }
      return { ok: false, reason: "malformed" };
    } catch {
      return { ok: false, reason: "network" };
    } finally {
      clearTimeout(timer);
    }
  }

  subscribe(listener) {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  emit(message) {
    for (const listener of this.listeners) {
      try {
        listener(message);
      } catch {
        /* a broken listener must not break the transport */
      }
    }
  }

  setStatus(status, detail) {
    if (typeof this.onStatus === "function") this.onStatus(status, detail || {});
  }

  async rpc(method, params = {}, options = {}) {
    if (!this.hasToken) {
      throw new ClientError({
        code: 40101,
        kind: "unauthenticated",
        message: "No session token is available. Enter a pairing token.",
        authRequired: true,
        localOnly: false,
      });
    }

    this.rpcId += 1;
    const id = `web-${Date.now()}-${this.rpcId}`;
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), RPC_TIMEOUT_MS);
    let response;
    try {
      response = await fetch("/rpc", {
        method: "POST",
        credentials: "same-origin",
        cache: "no-store",
        headers: {
          "Content-Type": "application/json",
          Authorization: `Bearer ${this.token}`,
        },
        body: JSON.stringify({ jsonrpc: "2.0", id, method, params }),
        signal: controller.signal,
      });
    } catch (error) {
      const aborted = error && error.name === "AbortError";
      // Only network/timeout failures reach this branch; HTTP error responses
      // are handled below and never queued. Replay itself never re-queues.
      if (!options.replaying && isQueueableRpc(method)) {
        const result = enqueueOfflineCommand(this.offlineQueue, { method, params });
        if (result.accepted) {
          this.offlineQueue = result.queue;
          this.persistOfflineQueue();
          const entry = this.offlineQueue[this.offlineQueue.length - 1];
          this.setStatus("queued", {
            queued: this.offlineQueue.length,
            dropped: result.dropped,
          });
          this.emit({ type: "queue", queued: this.offlineQueue.length, id: entry.id });
          return { queued: true, id: entry.id };
        }
      }
      throw new ClientError({
        kind: aborted ? "timeout" : "network",
        message: aborted
          ? "The daemon did not respond in time. Retry."
          : navigator.onLine === false
            ? "You are offline. Reconnect, then retry."
            : "Cannot reach the SBOT daemon. Check the tunnel or local server.",
        retryable: true,
        localOnly: false,
        authRequired: false,
      }, error);
    } finally {
      clearTimeout(timer);
    }

    let payload = null;
    try {
      payload = await response.json();
    } catch {
      payload = null;
    }

    if (response.status === 401) {
      const info = this.redact(parseRpcError(payload && payload.error)) || {
        code: 40101,
        kind: "unauthenticated",
        message: "Session token was rejected. Enter a pairing token.",
        authRequired: true,
        localOnly: false,
      };
      info.authRequired = true;
      info.httpStatus = 401;
      this.handleAuthLoss(info);
      throw new ClientError(info);
    }

    if (payload && payload.error) {
      const info = this.redact(parseRpcError(payload.error));
      if (info) {
        info.httpStatus = response.status;
        if (info.authRequired) this.handleAuthLoss(info);
      }
      throw new ClientError(info);
    }

    if (!response.ok) {
      const info = this.redact(parseRpcError({
        code: response.status === 403 ? 40301 : response.status,
        message: `The daemon returned HTTP ${response.status}.`,
      }));
      info.httpStatus = response.status;
      throw new ClientError(info);
    }

    return payload ? payload.result ?? null : null;
  }

  /**
   * Replay the offline queue FIFO. Concurrent callers share the in-flight run.
   * Auth/policy failures stop replay; a 401 additionally goes through the
   * existing auth-loss path, which clears the token and queue. 404/409 are
   * treated as resolved because server state is authoritative; network errors
   * stop and keep the remainder; other errors drop the entry and report a notice.
   */
  flushOfflineQueue() {
    if (this.replayingQueue) return this.queueFlushPromise || Promise.resolve();
    if (!this.hasToken || this.offlineQueue.length === 0) return Promise.resolve();
    this.replayingQueue = true;
    const generation = this.queueGeneration;
    const run = this.replayOfflineQueue(generation)
      .catch(() => {})
      .finally(() => {
        if (this.queueFlushPromise === run) {
          this.replayingQueue = false;
          this.queueFlushPromise = null;
          // If the session changed while a replay was in flight, a queue may
          // have been added under the new token after its open event fired.
          if (
            generation !== this.queueGeneration &&
            this.hasToken &&
            this.offlineQueue.length > 0
          ) {
            void this.flushOfflineQueue();
          }
        }
      });
    this.queueFlushPromise = run;
    return run;
  }

  async replayOfflineQueue(generation) {
    let replayed = 0;
    while (this.offlineQueue.length > 0) {
      if (generation !== this.queueGeneration || !this.hasToken) return;
      const entry = this.offlineQueue[0];
      let disposition = "resolved";
      try {
        await this.rpc(entry.method, entry.params, { replaying: true });
        replayed += 1;
      } catch (error) {
        disposition = replayDisposition(error);
        if (disposition === "stop" || disposition === "network") {
          this.setStatus("queued", {
            queued: this.offlineQueue.length,
            blocked: disposition === "stop",
          });
          return;
        }
        if (disposition === "error") {
          this.emit({ type: "queue-error", entry, error });
        }
      }
      if (generation !== this.queueGeneration) return;
      this.offlineQueue = withoutOfflineCommand(this.offlineQueue, entry.id);
      this.persistOfflineQueue();
      this.emit({ type: "queue", queued: this.offlineQueue.length });
    }
    this.setStatus("queued", { queued: 0, replayed });
  }

  redact(info) {
    if (!info || !this.token) return info;
    for (const key of ["message", "rawMessage"]) {
      if (typeof info[key] === "string" && info[key].includes(this.token)) {
        info[key] = info[key].split(this.token).join("[redacted]");
      }
    }
    return info;
  }

  handleAuthLoss(info) {
    if (typeof this.onAuthLost === "function") this.onAuthLost(info);
  }

  connect() {
    if (!this.hasToken) return;
    if (this.ws && (this.ws.readyState === WebSocket.OPEN || this.ws.readyState === WebSocket.CONNECTING)) {
      return;
    }
    this.manualClose = false;
    this.setStatus("connecting", { reconnect: this.reconnectAttempt > 0 });

    const scheme = location.protocol === "https:" ? "wss:" : "ws:";
    const url = `${scheme}//${location.host}/ws?token=${encodeURIComponent(this.token)}`;
    let socket;
    try {
      socket = new WebSocket(url);
    } catch {
      this.setStatus("offline", { attempt: this.reconnectAttempt });
      this.scheduleReconnect();
      return;
    }
    this.ws = socket;

    socket.addEventListener("open", () => {
      if (this.ws !== socket) return;
      this.reconnectAttempt = 0;
      this.lastMessageAt = Date.now();
      this.setStatus("online", {});
      this.armHeartbeat();
      this.emit({ type: "open" });
      // Replay queued intents before the open handler's sync.since catch-up.
      // flushOfflineQueue is idempotent for concurrent callers.
      void this.flushOfflineQueue();
    });

    socket.addEventListener("message", (event) => {
      if (this.ws !== socket) return;
      this.lastMessageAt = Date.now();
      this.armHeartbeat();
      let message;
      try {
        message = JSON.parse(event.data);
      } catch {
        return;
      }
      if (message && typeof message.method === "string") {
        this.emit({ type: "push", push: message });
      }
    });

    socket.addEventListener("close", () => {
      if (this.ws !== socket) return;
      this.ws = null;
      this.clearHeartbeat();
      this.setStatus("offline", { attempt: this.reconnectAttempt });
      this.emit({ type: "close" });
      this.scheduleReconnect();
    });

    socket.addEventListener("error", () => {
      /* the close event drives reconnection */
    });
  }

  scheduleReconnect() {
    if (this.manualClose || !this.hasToken || this.reconnectTimer) return;
    const attempt = this.reconnectAttempt;
    const delay = backoffDelay(attempt);
    this.reconnectAttempt = Math.min(attempt + 1, 10);
    this.setStatus("connecting", { reconnect: true, delay, attempt: attempt + 1 });
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      this.connect();
    }, delay);
  }

  reconnectNow() {
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    this.reconnectAttempt = 0;
    if (this.ws) {
      try {
        this.ws.close();
      } catch {
        /* ignore */
      }
    }
    this.connect();
  }

  close() {
    this.manualClose = true;
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    this.clearHeartbeat();
    const socket = this.ws;
    this.ws = null;
    if (socket) {
      try {
        socket.close();
      } catch {
        /* ignore */
      }
    }
  }

  armHeartbeat() {
    this.clearHeartbeat();
    this.heartbeatTimer = setTimeout(() => this.checkHeartbeat(), HEARTBEAT_TIMEOUT_MS);
  }

  clearHeartbeat() {
    if (this.heartbeatTimer) {
      clearTimeout(this.heartbeatTimer);
      this.heartbeatTimer = null;
    }
  }

  checkHeartbeat() {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN) return;
    if (document.hidden) {
      this.armHeartbeat();
      return;
    }
    if (Date.now() - this.lastMessageAt >= HEARTBEAT_TIMEOUT_MS) {
      this.setStatus("offline", { stale: true, attempt: this.reconnectAttempt });
      try {
        this.ws.close();
      } catch {
        /* ignore */
      }
      return;
    }
    this.armHeartbeat();
  }

  async syncSince(lastSeq) {
    let seq = Number.isFinite(lastSeq) ? lastSeq : 0;
    const collected = [];
    for (let page = 0; page < 20; page += 1) {
      const result = await this.rpc("sync.since", {
        workspace_id: state.workspaceId || undefined,
        last_seq: seq,
        limit: 100,
      });
      const events = Array.isArray(result?.events) ? result.events : [];
      collected.push(...events);
      const latest = Number(result?.latest_seq);
      if (Number.isFinite(latest) && latest > seq) seq = latest;
      if (!result?.has_more) break;
    }
    return { events: collected, latestSeq: seq };
  }
}

function parseRoute() {
  const raw = location.hash.startsWith("#") ? location.hash.slice(1) : location.hash;
  if (!raw || raw.startsWith("token=")) {
    return { name: "inbox", id: null, query: {} };
  }
  const [pathPart, queryPart = ""] = raw.split("?");
  const query = {};
  try {
    const params = new URLSearchParams(queryPart);
    for (const [key, value] of params) query[key] = value;
  } catch {
    /* ignore malformed query */
  }
  const parts = pathPart
    .split("/")
    .filter(Boolean)
    .map((part) => {
      try {
        return decodeURIComponent(part);
      } catch {
        return part;
      }
    });
  if (parts.length === 0) return { name: "inbox", id: null, query };
  const [head, id] = parts;
  if (head === "inbox") return { name: "inbox", id: null, query };
  if (head === "tasks") return id ? { name: "task", id, query } : { name: "tasks", id: null, query };
  if (head === "projects") return id ? { name: "project", id, query } : { name: "projects", id: null, query };
  if (head === "bots") return id ? { name: "bot", id, query } : { name: "bots", id: null, query };
  if (head === "skills") return { name: "skills", id: null, query };
  if (head === "approvals") return { name: "approvals", id: null, query };
  if (head === "receipts") return id ? { name: "receipt", id, query } : { name: "receipts", id: null, query };
  if (head === "context-packs") {
    return id ? { name: "context-pack", id, query } : { name: "context-packs", id: null, query };
  }
  if (head === "memory") return { name: "memory", id: null, query };
  if (head === "subscriptions") return { name: "subscriptions", id: null, query };
  if (head === "threads") {
    return id ? { name: "thread", id, query } : { name: "subscriptions", id: null, query };
  }
  if (head === "watches") return { name: "watches", id: null, query };
  if (head === "devices") return { name: "devices", id: null, query };
  if (head === "watchdog") return { name: "watchdog", id: null, query };
  if (head === "health") return { name: "health", id: null, query };
  if (head === "ops") return { name: "ops", id: null, query };
  if (head === "settings") return { name: "settings", id: null, query };
  if (head === "welcome") return { name: "welcome", id: null, query };
  return { name: "inbox", id: null, query };
}

function routeKey(route = state.route) {
  if (route.name === "task") return "tasks";
  if (route.name === "project") return "projects";
  if (route.name === "bot") return "bots";
  if (route.name === "receipt") return "receipts";
  if (route.name === "context-pack") return "context-packs";
  if (route.name === "thread") return "subscriptions";
  return route.name;
}

function navigate(hash) {
  if (location.hash === hash) {
    loadRoute({ quiet: false, forceRender: true });
  } else {
    location.hash = hash;
  }
}

function taskHref(id) {
  return `#/tasks/${encodeURIComponent(id)}`;
}

function receiptHref(taskId) {
  return `#/receipts/${encodeURIComponent(taskId)}`;
}

function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props || {})) {
    if (value === undefined || value === null || value === false) continue;
    if (key === "class") node.className = value;
    else if (key === "text") node.textContent = String(value);
    else if (key === "dataset") Object.assign(node.dataset, value);
    else if (key === "value") node.value = value;
    else if (key === "checked") node.checked = Boolean(value);
    else if (key === "disabled") node.disabled = Boolean(value);
    else if (key === "selected") node.selected = Boolean(value);
    else if (key === "open") node.open = Boolean(value);
    else if (key.startsWith("on") && typeof value === "function") {
      node.addEventListener(key.slice(2).toLowerCase(), value);
    } else if (value === true) node.setAttribute(key, "");
    else node.setAttribute(key, String(value));
  }
  appendChildren(node, children);
  return node;
}

function appendChildren(node, children) {
  for (const child of children.flat(Infinity)) {
    if (child === undefined || child === null || child === false || child === true) continue;
    node.append(child instanceof Node ? child : document.createTextNode(String(child)));
  }
}

function button(label, onClick, options = {}) {
  const classes = ["btn"];
  if (options.variant) classes.push(`btn-${options.variant}`);
  if (options.size) classes.push(`btn-${options.size}`);
  if (options.className) classes.push(options.className);
  const node = el("button", {
    type: options.type || "button",
    class: classes.join(" "),
    text: label,
    disabled: options.disabled,
    title: options.title,
    "aria-label": options.ariaLabel,
    dataset: options.dataset,
    onClick,
  });
  for (const [key, value] of Object.entries(options)) {
    if (key.startsWith("aria-") && key !== "aria-label" && value !== undefined) {
      node.setAttribute(key, String(value));
    }
  }
  return node;
}

function field(labelText, input, hint, error) {
  return el(
    "label",
    { class: "field" },
    el("span", { class: "field-label", text: labelText }),
    input,
    hint ? el("span", { class: "field-hint", text: hint }) : null,
    error ? el("span", { class: "field-error", text: error }) : null,
  );
}

function inputField(options) {
  return el("input", {
    class: "input",
    type: options.type || "text",
    value: options.value ?? "",
    placeholder: options.placeholder || "",
    name: options.name,
    autocomplete: options.autocomplete || "off",
    autocapitalize: options.autocapitalize,
    spellcheck: options.spellcheck,
    inputmode: options.inputmode,
    min: options.min,
    max: options.max,
    maxlength: options.maxlength,
    pattern: options.pattern,
    required: options.required,
    "aria-label": options.ariaLabel,
    "aria-invalid": options.invalid ? "true" : undefined,
    onInput: options.onInput,
  });
}

function textareaField(options) {
  return el("textarea", {
    class: "textarea",
    value: options.value ?? "",
    placeholder: options.placeholder || "",
    name: options.name,
    rows: options.rows,
    maxlength: options.maxlength,
    spellcheck: options.spellcheck,
    required: options.required,
    "aria-label": options.ariaLabel,
    "aria-invalid": options.invalid ? "true" : undefined,
    onInput: options.onInput,
    onKeydown: options.onKeydown,
  });
}

function selectField(labelText, options, value, onChange) {
  const select = el(
    "select",
    { class: "select", onChange },
    options.map((option) =>
      el("option", {
        value: option.value,
        text: option.label,
        selected: option.value === value,
      }),
    ),
  );
  return field(labelText, select);
}

function badge(text, className, title) {
  return el("span", { class: ["badge", className].filter(Boolean).join(" "), text, title });
}

function localOnlyTag() {
  return el("span", { class: "local-only", text: "local only" });
}

function riskBadge(risk) {
  const info = formatRisk(risk);
  return badge(info.label, `badge-risk risk-${String(info.level).toLowerCase()}`, info.description);
}

function stateBadge(taskState) {
  const value = String(taskState ?? "unknown");
  return badge(formatState(value), `badge-state state-${value.replace(/[^a-z0-9_]/gi, "_")}`);
}

function priorityBadge(priority) {
  const value = String(priority || "normal");
  return badge(value.toUpperCase(), `badge-priority priority-${value}`);
}

function chip(label, value) {
  return el(
    "span",
    { class: "chip" },
    el("span", { class: "chip-label", text: label }),
    el("span", { text: value ?? "—" }),
  );
}

function kv(key, value, extraClass) {
  return el(
    "div",
    { class: ["kv", extraClass].filter(Boolean).join(" ") },
    el("div", { class: "kv-key", text: key }),
    el("div", { class: "kv-value", text: value ?? "—" }),
  );
}

function screenHead(eyebrowText, title, subtitle, actions = []) {
  return el(
    "header",
    { class: "screen-head" },
    el(
      "div",
      {},
      el("div", { class: "eyebrow", text: eyebrowText }),
      el("h1", { class: "screen-title", text: title }),
      subtitle ? el("p", { class: "screen-sub", text: subtitle }) : null,
    ),
    actions.length ? el("div", { class: "head-actions" }, actions) : null,
  );
}

function loadingBlock(label = "Loading") {
  return el(
    "div",
    { class: "loading", role: "status" },
    el("span", { text: label }),
    el("div", { class: "skeleton-line" }),
    el("div", { class: "skeleton-line short" }),
  );
}

function emptyBlock(title, body, actions = []) {
  return el(
    "div",
    { class: "empty" },
    el("div", { class: "empty-title", text: title }),
    el("div", { text: body }),
    actions.length ? el("div", { class: "card-actions mt-3" }, actions) : null,
  );
}

function errorBlock(info, onRetry) {
  return el(
    "div",
    { class: "error-panel", role: "alert" },
    el(
      "div",
      { class: "row" },
      el("strong", { text: "Could not load" }),
      info?.code ? badge(String(info.code), "mono") : null,
      el("span", { class: "spacer" }),
      onRetry ? button("Retry", onRetry, { size: "sm" }) : null,
    ),
    el("div", { class: "mt-2", text: info?.message || "Request failed." }),
    info?.localOnly
      ? el("div", {
          class: "local-only-note",
          text: "This action is available only from the local desktop console.",
        })
      : null,
  );
}

function screenAlerts() {
  const nodes = [];
  if (!state.online) {
    nodes.push(
      el("div", {
        class: "offline-note",
        role: "status",
        text: "Offline — showing the last data received. Safe task changes are queued; other actions fail until the connection returns.",
      }),
    );
  }
  const queued = Number(state.queuedCount) || 0;
  if (queued > 0) {
    nodes.push(
      el("div", {
        class: "offline-note",
        role: "status",
        "aria-live": "polite",
        text: `${queued} command${queued === 1 ? "" : "s"} queued while offline; ${
          queued === 1 ? "it" : "they"
        } will replay in order after reconnect.`,
      }),
    );
  }
  if (state.actionError) {
    nodes.push(
      el(
        "div",
        { class: "error-panel", role: "alert" },
        el(
          "div",
          { class: "row" },
          el("strong", { text: "Action failed" }),
          el("span", { class: "spacer" }),
          button(
            "Dismiss",
            () => {
              state.actionError = null;
              renderAll({ force: true });
            },
            { size: "sm", variant: "quiet" },
          ),
        ),
        el("div", { class: "mt-2", text: state.actionError.message }),
        state.actionError.localOnly
          ? el("div", {
              class: "local-only-note",
              text: "This action is available only from the local desktop console.",
            })
          : null,
      ),
    );
  }
  if (state.localOnlyNotice) {
    nodes.push(el("div", { class: "local-only-note", text: state.localOnlyNotice }));
  }
  if (state.actionNotice) {
    nodes.push(el("div", { class: "inline-status", role: "status" }, el("span", { text: state.actionNotice })));
  }
  return nodes;
}

function safeExternalUrl(value) {
  try {
    const url = new URL(String(value));
    if (url.protocol === "http:" || url.protocol === "https:") return url.href;
  } catch {
    return null;
  }
  return null;
}

function externalLink(label, value) {
  const href = safeExternalUrl(value);
  if (!href) return el("span", { class: "mono", text: value || "—" });
  return el("a", { href, target: "_blank", rel: "noreferrer noopener", text: label });
}

function announce(message) {
  if (!dom.announcer) return;
  dom.announcer.textContent = "";
  window.setTimeout(() => {
    dom.announcer.textContent = message;
  }, 20);
}

function isEditing() {
  const active = document.activeElement;
  if (!active) return false;
  const tag = active.tagName;
  return tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT";
}

function scheduleRender() {
  if (renderQueued) return;
  renderQueued = true;
  window.requestAnimationFrame(() => {
    renderQueued = false;
    if (isEditing()) {
      state.dirty = true;
      return;
    }
    renderAll();
  });
}

function setNotice(message) {
  state.actionNotice = message;
  state.actionError = null;
  state.localOnlyNotice = null;
}

function isQueuedResult(result) {
  return Boolean(result && result.queued === true);
}

function queuedNotice(label) {
  setNotice(`${label} queued while offline. It will replay in order after reconnect.`);
}

function reportError(error, options = {}) {
  const info = extractInfo(error);
  if (info.authRequired) {
    handleAuthLost(info);
    return;
  }
  state.actionError = {
    message: info.message,
    localOnly: Boolean(info.localOnly),
    code: info.code,
  };
  state.actionNotice = null;
  if (info.localOnly) {
    state.localOnlyNotice = "This action is available only from the local desktop console.";
  } else if (state.route.name !== "devices" && state.route.name !== "settings") {
    state.localOnlyNotice = null;
  }
  announce(info.message);
  if (options.localOnlyTarget) {
    state.localOnlyNotice = options.localOnlyTarget;
  }
  renderAll({ force: true });
}

function setBusy(btn, busy) {
  if (!btn) return;
  if (busy) {
    btn.dataset.wasDisabled = btn.disabled ? "1" : "0";
    btn.disabled = true;
    btn.classList.add("is-busy");
  } else {
    btn.disabled = btn.dataset.wasDisabled === "1";
    btn.classList.remove("is-busy");
    delete btn.dataset.wasDisabled;
  }
}

function showCardError(card, message) {
  if (!card) return;
  let target = card.querySelector(".field-error[data-card-error]");
  if (!target) {
    target = el("div", { class: "field-error mt-2", "data-card-error": "", role: "alert" });
    card.append(target);
  }
  target.textContent = message;
}

function clearCardError(card) {
  const target = card?.querySelector(".field-error[data-card-error]");
  if (target) target.remove();
}

function mergeApproval(approval) {
  if (!approval || !approval.id) return;
  const index = state.approvals.findIndex((item) => item.id === approval.id);
  if (index >= 0) state.approvals[index] = { ...state.approvals[index], ...approval };
  else state.approvals.push(approval);
  if (state.taskDetail && Array.isArray(state.taskDetail.approvals)) {
    const detailIndex = state.taskDetail.approvals.findIndex((item) => item.id === approval.id);
    if (detailIndex >= 0) {
      state.taskDetail.approvals[detailIndex] = {
        ...state.taskDetail.approvals[detailIndex],
        ...approval,
      };
    } else if (approval.task_id === state.taskDetail.task?.id) {
      state.taskDetail.approvals.push(approval);
    }
  }
}

function mergeTask(task) {
  if (!task || !task.id) return;
  const index = state.tasks.findIndex((item) => item.id === task.id);
  if (index >= 0) state.tasks[index] = { ...state.tasks[index], ...task };
  else state.tasks.push(task);
  if (state.taskDetail?.task?.id === task.id) {
    state.taskDetail.task = { ...state.taskDetail.task, ...task };
  }
}

function setupNavigation() {
  dom.navList.replaceChildren();
  dom.bottomNav.replaceChildren();
  navEls.clear();
  for (const item of NAV_ITEMS) {
    const count = el("span", { class: "nav-count", hidden: true });
    const link = el(
      "a",
      { class: "nav-item", href: item.href, "aria-label": item.label, dataset: { navKey: item.key } },
      el("span", { class: "nav-icon", text: item.glyph, "aria-hidden": "true" }),
      el("span", { class: "nav-label", text: item.label }),
      count,
    );
    const bottomLink = item.mobile
      ? el(
          "a",
          { class: "bottom-link", href: item.href, "aria-label": item.label, dataset: { navKey: item.key } },
          el("span", { class: "bottom-glyph", text: item.glyph, "aria-hidden": "true" }),
          el("span", { text: item.label }),
        )
      : null;
    const li = el("li", {}, link);
    dom.navList.append(li);
    if (bottomLink) dom.bottomNav.append(bottomLink);
    navEls.set(item.key, { link, bottomLink, count });
  }
}

function navCounts() {
  const inbox = state.notifications.filter((notification) => {
    const category = normalizeCategory(notification?.category);
    const open =
      notification?.state !== "read" &&
      notification?.state !== "dismissed" &&
      notification?.state !== "snoozed";
    return open && (category === "needs_decision" || category === "needs_input" || category === "pending_approval" || category === "anomaly");
  }).length;
  const approvals = state.approvals.filter((approval) => approval?.state === "pending").length;
  return { inbox, approvals };
}

function updateNavigation() {
  const active = routeKey();
  const counts = navCounts();
  for (const [key, nodes] of navEls) {
    const isActive = key === active;
    nodes.link.classList.toggle("is-active", isActive);
    if (nodes.bottomLink) nodes.bottomLink.classList.toggle("is-active", isActive);
    if (isActive) {
      nodes.link.setAttribute("aria-current", "page");
      if (nodes.bottomLink) nodes.bottomLink.setAttribute("aria-current", "page");
    } else {
      nodes.link.removeAttribute("aria-current");
      if (nodes.bottomLink) nodes.bottomLink.removeAttribute("aria-current");
    }
    const value = key === "inbox" ? counts.inbox : key === "approvals" ? counts.approvals : 0;
    nodes.count.textContent = value > 0 ? String(value) : "";
    nodes.count.hidden = value <= 0;
    nodes.count.classList.toggle("is-attention", value > 0);
  }
}

function updateShell() {
  const workspace = state.workspaces.find((item) => item.id === state.workspaceId);
  dom.workspaceName.textContent = workspace?.name || state.workspaceId || "No workspace";
  dom.modeChip.textContent = state.isLocal ? "LOCAL" : "REMOTE";
  dom.modeChip.title = state.isLocal
    ? "Local loopback session"
    : "Paired remote session — desktop-only actions are marked";
  const summary = state.inboxSummary;
  if (summary) {
    const budget = budgetStatus(summary.interruptions_today, summary.interruption_budget);
    dom.sidebarBudget.textContent = `Interruptions ${budget.text}${summary.do_not_disturb ? " · DND" : ""}`;
  } else {
    dom.sidebarBudget.textContent = "Interruptions —";
  }
  if (state.serverInfo?.version) {
    dom.sidebarVersion.textContent = `v${state.serverInfo.version} · protocol ${state.serverInfo.protocol_version ?? "1"}`;
  }
}

function renderAll(options = {}) {
  const force = options.force === true;
  if (!force && isEditing()) {
    state.dirty = true;
    return;
  }
  state.dirty = false;
  updateShell();
  updateNavigation();
  renderCurrentScreen();
  if (state.route.name === "bot") {
    window.requestAnimationFrame(scrollBotStreamToBottom);
  }
  renderInspector();
  state.pendingDeltas.clear();
  tickCountdowns();
  focusApprovalIfRequested();
  focusSettingsSectionIfRequested();
}

function focusApprovalIfRequested() {
  const focusId = state.route.name === "approvals" ? state.route.query?.focus : null;
  if (!focusId || state.focusedApprovalId === focusId) return;
  window.requestAnimationFrame(() => {
    const cards = Array.from(dom.screen.querySelectorAll("[data-approval-id]"));
    const card = cards.find((node) => node.dataset.approvalId === focusId);
    if (!card) return;
    state.focusedApprovalId = focusId;
    card.scrollIntoView({ block: "center" });
    const target = card.querySelector("button, input, textarea, select");
    if (target) target.focus({ preventScroll: true });
  });
}

const SETTINGS_SECTION_IDS = Object.freeze({
  cost: "settings-cost",
  diagnostics: "settings-diagnostics",
  workspace: "settings-workspace",
  audit: "settings-audit",
});

let settingsFocusTimer = null;

/** Link to a Settings section, scrolling to it when Settings is already open. */
function openSettingsSection(section) {
  const key = String(section || "").trim();
  if (!key) {
    navigate("#/settings");
    return;
  }
  const targetId = SETTINGS_SECTION_IDS[key] || key;
  if (state.route.name === "settings") {
    const target = document.getElementById(targetId);
    if (target) {
      target.scrollIntoView({ block: "start", behavior: "smooth" });
      highlightSettingsSection(target);
      return;
    }
  }
  navigate(`#/settings?focus=${encodeURIComponent(key)}`);
}

function highlightSettingsSection(target) {
  if (!target) return;
  target.classList.add("is-focus-target");
  if (settingsFocusTimer) window.clearTimeout(settingsFocusTimer);
  settingsFocusTimer = window.setTimeout(() => {
    document
      .querySelectorAll(".settings-section.is-focus-target")
      .forEach((node) => node.classList.remove("is-focus-target"));
    settingsFocusTimer = null;
  }, 1600);
}

function focusSettingsSectionIfRequested() {
  if (state.route.name !== "settings") {
    state.focusedSettingsSection = null;
    return;
  }
  const key = String(state.route.query?.focus || "").trim();
  if (!key) {
    state.focusedSettingsSection = null;
    return;
  }
  if (state.focusedSettingsSection === key) return;
  const targetId = SETTINGS_SECTION_IDS[key] || key;
  const target = document.getElementById(targetId);
  if (!target) return;
  state.focusedSettingsSection = key;
  window.requestAnimationFrame(() => {
    target.scrollIntoView({ block: "start", behavior: "smooth" });
    highlightSettingsSection(target);
  });
}

function renderCurrentScreen() {
  const route = state.route;
  let nodes = [];
  switch (route.name) {
    case "inbox":
      nodes = renderInboxScreen();
      break;
    case "tasks":
      nodes = renderTasksScreen();
      break;
    case "task":
      nodes = renderTaskScreen(route.id);
      break;
    case "bots":
      nodes = renderBotsScreen();
      break;
    case "bot":
      nodes = renderBotScreen(route.id);
      break;
    case "projects":
      nodes = renderProjectsScreen();
      break;
    case "project":
      nodes = renderProjectScreen(route.id);
      break;
    case "skills":
      nodes = renderSkillsScreen();
      break;
    case "approvals":
      nodes = renderApprovalsScreen();
      break;
    case "receipts":
      nodes = renderReceiptsScreen();
      break;
    case "receipt":
      nodes = renderReceiptScreen(route.id);
      break;
    case "context-packs":
      nodes = renderContextPacksScreen();
      break;
    case "context-pack":
      nodes = renderContextPackScreen(route.id);
      break;
    case "memory":
      nodes = renderMemoryScreen();
      break;
    case "subscriptions":
      nodes = renderSubscriptionsScreen();
      break;
    case "thread":
      nodes = renderThreadScreen(route.id);
      break;
    case "watches":
      nodes = renderWatchesScreen();
      break;
    case "devices":
      nodes = renderDevicesScreen();
      break;
    case "watchdog":
      nodes = renderWatchdogScreen();
      break;
    case "health":
      nodes = renderHealthScreen();
      break;
    case "ops":
      nodes = renderOpsScreen();
      break;
    case "settings":
      nodes = renderSettingsScreen();
      break;
    case "welcome":
      nodes = renderWelcomeScreen();
      break;
    default:
      nodes = renderInboxScreen();
  }
  dom.screen.replaceChildren(...nodes);
}

function loadingOrError(nodes, hasData) {
  if (state.screenError) {
    nodes.push(errorBlock(state.screenError, () => loadRoute({ quiet: false, forceRender: true })));
    return true;
  }
  if (state.loading && !hasData) {
    nodes.push(loadingBlock());
    return true;
  }
  return false;
}

/* --------------------------------------------------------------- inbox */

function budgetCell(summary) {
  const status = budgetStatus(summary.interruptions_today, summary.interruption_budget);
  const pips = [];
  for (let i = 0; i < status.budget; i += 1) {
    pips.push(
      el("span", {
        class: `budget-pip ${i < status.used ? (status.exceeded ? "is-over" : "is-used") : ""}`,
      }),
    );
  }
  return el(
    "div",
    { class: "summary-cell" },
    el("div", { class: "summary-label", text: "Interruption budget" }),
    el("div", { class: "summary-value", text: status.text }),
    el("div", { class: "budget-bar" }, pips),
    el("div", {
      class: "budget-meta",
      text: status.exceeded
        ? "Budget exceeded — new items are merged into the brief"
        : `${status.remaining} remaining today`,
    }),
  );
}

function renderInboxScreen() {
  const nodes = [
    screenHead(
      "Attention",
      "Inbox",
      "Organized by what needs you, not by session.",
      [button("Daily brief", openBrief)],
    ),
  ];
  nodes.push(...screenAlerts());
  const groups = groupNotifications(state.notifications);
  const total = Object.values(groups).reduce((sum, items) => sum + items.length, 0);
  if (loadingOrError(nodes, state.notifications.length > 0 || state.inboxSummary !== null)) return nodes;

  const summary = state.inboxSummary;
  if (summary) {
    const needCount = groups.needs_decision.length + groups.needs_input.length + groups.anomaly.length;
    nodes.push(
      el(
        "div",
        { class: "summary-strip" },
        el(
          "div",
          { class: "summary-cell" },
          el("div", { class: "summary-label", text: "Needs you" }),
          el("div", { class: "summary-value", text: String(needCount) }),
          el("div", { class: "budget-meta", text: "Decisions, input and anomalies" }),
        ),
        budgetCell(summary),
        el(
          "div",
          { class: "summary-cell" },
          el("div", { class: "summary-label", text: "Focus mode" }),
          el("div", { class: "summary-value", text: summary.do_not_disturb ? "DND" : "Open" }),
          el("div", {
            class: "budget-meta",
            text: summary.do_not_disturb ? "Do not disturb is on" : "Notifications may interrupt",
          }),
        ),
      ),
    );
  }

  let rendered = 0;
  for (const group of INBOX_GROUPS) {
    const items = groups[group.key];
    if (!items.length) continue;
    rendered += items.length;
    nodes.push(renderInboxGroup(group, items));
  }

  if (total === 0 || rendered === 0) {
    nodes.push(
      emptyBlock("Inbox is clear", "Nothing needs your attention right now.", [
        button("Open daily brief", openBrief),
      ]),
    );
  }
  return nodes;
}

function renderInboxGroup(group, items) {
  return el(
    "section",
    { class: "inbox-group", "aria-label": group.label },
    el(
      "div",
      { class: "group-head" },
      el("h2", { class: "group-title", text: group.label }),
      el("span", { class: "group-count", text: String(items.length) }),
    ),
    el(
      "div",
      { class: "statelist", role: "list" },
      items.map((notification) => renderNotificationCard(notification)),
    ),
  );
}

function notificationRelated(notification) {
  const payload = isObj(notification?.payload) ? notification.payload : {};
  const taskId =
    (typeof payload.task_id === "string" && payload.task_id) ||
    (typeof payload.taskId === "string" && payload.taskId) ||
    (isObj(payload.task) && payload.task.id) ||
    null;
  const approvalId =
    (typeof payload.approval_id === "string" && payload.approval_id) ||
    (typeof payload.approvalId === "string" && payload.approvalId) ||
    (isObj(payload.approval) && payload.approval.id) ||
    null;
  return { taskId, approvalId };
}

function renderNotificationCard(notification) {
  const id = notification.id;
  const category = normalizeCategory(notification.category);
  const related = notificationRelated(notification);
  const isNew = !state.seenNotifications.has(id);
  state.seenNotifications.add(id);
  const card = el("article", {
    class: `card notif-card${isNew ? " enter-item" : ""}`,
    role: "listitem",
    dataset: { notificationId: id },
  });
  const main = el("div", {});
  main.append(el("div", { class: "notif-title", text: notification.title || "Notification" }));
  main.append(
    el(
      "div",
      { class: "notif-why" },
      el("strong", { text: "Why you: " }),
      document.createTextNode(notification.why || "No rationale was recorded."),
    ),
  );
  if (notification.body) main.append(el("div", { class: "notif-body", text: notification.body }));
  main.append(
    el(
      "div",
      { class: "notif-meta" },
      badge(INBOX_GROUP_LABELS[category] || formatState(category), `badge-state state-${category || "unknown"}`),
      priorityBadge(notification.priority),
      el("span", { class: "chip", text: formatRelativeTime(notification.created_at) }),
      notification.snoozed_until
        ? el("span", { class: "chip", text: `Snoozed · ${formatRelativeTime(notification.snoozed_until)}` })
        : null,
      notification.state ? el("span", { class: "chip", text: formatState(notification.state) }) : null,
    ),
  );

  const actions = el("div", { class: "notif-actions" });
  if (notification.state !== "read" && notification.state !== "dismissed") {
    actions.append(
      button(
        "Ack",
        async (event) => {
          const btn = event.currentTarget;
          setBusy(btn, true);
          try {
            await client.rpc("notification.ack", { notification_id: notification.id });
            const index = state.notifications.findIndex((item) => item.id === notification.id);
            if (index >= 0) {
              state.notifications[index] = {
                ...state.notifications[index],
                state: "read",
                read_at: new Date().toISOString(),
              };
            }
            setNotice("Notification acknowledged.");
            renderAll({ force: true });
          } catch (error) {
            setBusy(btn, false);
            reportError(error);
          }
        },
        { size: "sm" },
      ),
    );
  }

  const snoozeWrap = el("div", { class: "snooze-wrap" });
  snoozeWrap.append(
    button(
      "Snooze",
      () => {
        state.openSnooze = state.openSnooze === id ? null : id;
        renderAll({ force: true });
      },
      { size: "sm", "aria-expanded": String(state.openSnooze === id), "aria-haspopup": "menu" },
    ),
  );
  if (state.openSnooze === id) {
    const menu = el("div", { class: "snooze-menu", role: "menu", "aria-label": "Snooze until" });
    for (const option of [
      { key: "1h", label: "In 1 hour" },
      { key: "tonight", label: "Tonight" },
      { key: "tomorrow", label: "Tomorrow morning" },
    ]) {
      menu.append(
        el("button", {
          type: "button",
          class: "snooze-option",
          role: "menuitem",
          text: option.label,
          onClick: async (event) => {
            const btn = event.currentTarget;
            setBusy(btn, true);
            const until = snoozeUntil(option.key);
            try {
              await client.rpc("notification.snooze", {
                notification_id: notification.id,
                until: until.toISOString(),
              });
              state.openSnooze = null;
              const index = state.notifications.findIndex((item) => item.id === notification.id);
              if (index >= 0) {
                state.notifications[index] = {
                  ...state.notifications[index],
                  state: "snoozed",
                  snoozed_until: until.toISOString(),
                };
              }
              setNotice(`Snoozed until ${formatRelativeTime(until)}.`);
              renderAll({ force: true });
            } catch (error) {
              setBusy(btn, false);
              reportError(error);
            }
          },
        }),
      );
    }
    snoozeWrap.append(menu);
  }
  actions.append(snoozeWrap);

  if (related.taskId) {
    actions.append(
      el("a", { class: "btn btn-sm btn-ghost", href: taskHref(related.taskId), text: "Open task" }),
    );
  }
  if (related.approvalId) {
    actions.append(
      el("a", {
        class: "btn btn-sm btn-ghost",
        href: `#/approvals?focus=${encodeURIComponent(related.approvalId)}`,
        text: "Open approval",
      }),
    );
  }
  card.append(main, actions);
  return card;
}

function snoozeUntil(kind) {
  const now = new Date();
  if (kind === "1h") return new Date(now.getTime() + 3_600_000);
  if (kind === "tonight") {
    const date = new Date(now);
    date.setHours(22, 0, 0, 0);
    if (date.getTime() <= now.getTime()) return new Date(now.getTime() + 3_600_000);
    return date;
  }
  const date = new Date(now);
  date.setDate(date.getDate() + 1);
  date.setHours(9, 0, 0, 0);
  return date;
}

/* --------------------------------------------------------------- tasks */

function renderTasksScreen() {
  const nodes = [
    screenHead("Work", "Tasks", "Create, inspect and steer runs.", [
      button(
        "Stop all",
        async (event) => {
          const btn = event.currentTarget;
          const confirmed = await confirmDialog({
            title: "Stop all tasks?",
            body: "Every non-terminal task in this workspace will be cancelled. Actions already completed are not undone; use a receipt to revert reversible steps.",
            confirmLabel: "Stop all",
            danger: true,
          });
          if (!confirmed) return;
          setBusy(btn, true);
          try {
            const result = await client.rpc("task.stop_all", {
              workspace_id: state.workspaceId || undefined,
            });
            if (isQueuedResult(result)) {
              setBusy(btn, false);
              queuedNotice("Stop all");
              renderAll({ force: true });
              return;
            }
            const summary = stopAllSummary(result);
            setNotice(summary.text);
            announce(summary.text);
            await loadRoute({ quiet: true });
          } catch (error) {
            setBusy(btn, false);
            reportError(error);
          }
        },
        {
          size: "sm",
          variant: "danger",
          disabled: !state.tasks.some((task) => !isTerminalTaskState(task.state)),
        },
      ),
      button(
        "New task",
        () => {
          const panel = dom.screen.querySelector("#task-create");
          if (panel) {
            panel.open = true;
            panel.querySelector("input")?.focus();
          }
        },
        { variant: "primary" },
      ),
    ]),
  ];
  nodes.push(...screenAlerts());
  nodes.push(renderTaskCreatePanel());
  if (loadingOrError(nodes, state.tasks.length > 0)) return nodes;
  if (!state.tasks.length) {
    nodes.push(
      emptyBlock("No tasks yet", "Create a task here, or send one from the CLI or a channel.", [
        button(
          "Create a task",
          () => {
            const panel = dom.screen.querySelector("#task-create");
            if (panel) {
              panel.open = true;
              panel.querySelector("input")?.focus();
            }
          },
          { variant: "primary" },
        ),
      ]),
    );
    return nodes;
  }
  const sorted = state.tasks
    .slice()
    .sort((a, b) => (Date.parse(b.created_at || "") || 0) - (Date.parse(a.created_at || "") || 0));
  nodes.push(
    el(
      "div",
      { class: "task-list", role: "list" },
      sorted.map((task) => renderTaskCard(task)),
    ),
  );
  return nodes;
}

function renderTaskCreatePanel() {
  const formError = el("div", { class: "field-error", role: "alert" });
  const title = inputField({ placeholder: "Research competitors", required: true, name: "title" });
  const input = textareaField({
    placeholder: "Focus on remote control; compare pricing and approvals.",
    required: true,
    name: "input",
    rows: 3,
  });
  const autonomy = el(
    "select",
    { class: "select", name: "autonomy" },
    [
      el("option", { value: "", text: "Project / engine default" }),
      ...["L0", "L1", "L2", "L3", "L4"].map((level) =>
        el("option", {
          value: level,
          text:
            level === "L0"
              ? "L0 · observe"
              : level === "L1"
                ? "L1 · suggest"
                : level === "L2"
                  ? "L2 · act with approval"
                  : level === "L3"
                    ? "L3 · act within policy"
                    : "L4 · autonomous",
          selected: level === "L2",
        }),
      ),
    ],
  );
  const risk = el(
    "select",
    { class: "select", name: "risk_ceiling" },
    [
      el("option", { value: "", text: "Project / engine default" }),
      ...["R0", "R1", "R2", "R3"].map((level) =>
        el("option", {
          value: level,
          text: formatRisk(level).label,
          selected: level === "R2",
        }),
      ),
    ],
  );
  const memory = el(
    "select",
    { class: "select", name: "memory_mode" },
    [
      ["inherit", "Use and update memory (default)"],
      ["read_only", "Use memory, do not save"],
      ["off", "No memory access"],
      ["ephemeral", "This task only"],
    ].map(([value, text]) =>
      el("option", { value, text, selected: value === "inherit" }),
    ),
  );
  const requestedPack = state.route.query?.context_pack || "";
  const activePacks = state.contextPacks.filter((pack) => pack?.state === "active");
  const packSelect = el(
    "select",
    { class: "select", name: "context_pack_id", disabled: !activePacks.length },
    [
      el("option", {
        value: "",
        text: activePacks.length ? "No context pack" : "No active context packs",
      }),
      ...activePacks.map((pack) =>
        el("option", {
          value: pack.id,
          text: `${pack.name || pack.id} · ${contextPackSourceCounts(pack).total} source${contextPackSourceCounts(pack).total === 1 ? "" : "s"}`,
          selected: pack.id === requestedPack,
        }),
      ),
    ],
  );
  const packField = el(
    "div",
    { class: "field" },
    el("span", { class: "field-label", text: "Context pack" }),
    packSelect,
    el("span", {
      class: "field-hint",
      text: "Optional sources injected into the run and cited in the report.",
    }),
    el(
      "span",
      { class: "field-hint" },
      el("a", { href: "#/context-packs", text: "Manage context packs" }),
    ),
    state.contextPacksError
      ? el("span", { class: "field-hint", text: `Context packs unavailable: ${state.contextPacksError}` })
      : null,
  );
  const activeProjects = state.projects.filter((project) => project?.status === "active");
  const projectSelect = el(
    "select",
    { class: "select", name: "project_id", disabled: !activeProjects.length },
    [
      el("option", {
        value: "",
        text: activeProjects.length ? "No project" : "No active projects",
      }),
      ...activeProjects.map((project) =>
        el("option", { value: project.id, text: `${project.name || project.id}` }),
      ),
    ],
  );
  projectSelect.addEventListener("change", () => {
    // An empty value lets the project policy (or the engine default) decide.
    if (projectSelect.value) {
      autonomy.value = "";
      risk.value = "";
    } else {
      autonomy.value = "L2";
      risk.value = "R2";
    }
  });
  const projectField = el(
    "div",
    { class: "field" },
    el("span", { class: "field-label", text: "Project" }),
    projectSelect,
    el("span", {
      class: "field-hint",
      text: "Optional. Project policy fills autonomy and risk when you use the default option.",
    }),
    el("span", { class: "field-hint" }, el("a", { href: "#/projects", text: "Manage projects" })),
  );
  const submit = button("Create task", null, { type: "submit", variant: "primary" });
  const form = el(
    "form",
    { class: "form-grid", novalidate: true },
    el("div", { class: "span-all" }, field("Title", title)),
    el("div", { class: "span-all" }, field("Goal / input", input)),
    field("Autonomy", autonomy, "L2 asks before acting; L4 runs unattended within policy."),
    field("Risk ceiling", risk, "R2/R3 actions still require approval."),
    field("Memory", memory, "Choose whether this task reads or saves long-term memory."),
    el("div", { class: "span-all" }, projectField),
    el("div", { class: "span-all" }, packField),
    el("div", { class: "form-actions span-all" }, submit, formError),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    formError.textContent = "";
    const titleValue = title.value.trim();
    const inputValue = input.value.trim();
    if (!titleValue || !inputValue) {
      formError.textContent = "Title and goal are required.";
      (titleValue ? input : title).focus();
      return;
    }
    setBusy(submit, true);
    try {
      const params = {
        workspace_id: state.workspaceId || undefined,
        title: titleValue,
        input: inputValue,
        autonomy: autonomy.value || undefined,
        risk_ceiling: risk.value || undefined,
        memory_mode: memory.value,
        project_id: projectSelect.value || undefined,
        context_pack_id: packSelect.value || undefined,
      };
      const result = await client.rpc("task.create", params);
      if (result?.task) {
        mergeTask(result.task);
        state.eventsByTask[result.task.id] = [];
        navigate(taskHref(result.task.id));
      } else {
        navigate("#/tasks");
      }
    } catch (error) {
      const info = extractInfo(error);
      if (info.authRequired) return;
      formError.textContent = info.message;
      setBusy(submit, false);
    }
  });
  return el(
    "details",
    {
      class: "card create-panel",
      id: "task-create",
      open: Boolean(state.route.query?.context_pack),
    },
    el("summary", { class: "create-summary", text: "Create a task" }),
    el("div", { class: "card-body" }, form),
  );
}

function taskCostMicros(task) {
  const direct = Number(task?.cost_micros ?? task?.costMicros);
  if (Number.isFinite(direct) && direct > 0) return direct;
  const detail = state.taskDetail && state.taskDetail.task?.id === task?.id ? state.taskDetail : null;
  if (detail) {
    const receipt = detail.receipt;
    if (receipt && Array.isArray(receipt.actions) && receipt.actions.length) {
      return receipt.actions.reduce((sum, action) => sum + (Number(action.cost_micros) || 0), 0);
    }
    const runs = Array.isArray(detail.runs) ? detail.runs : [];
    const runCost = runs.reduce((sum, run) => sum + (Number(run?.report?.cost_micros) || 0), 0);
    if (runCost > 0) return runCost;
  }
  return 0;
}

function taskDeviceChipValue(task) {
  return (
    task?.device ||
    task?.mandate?.device ||
    (isObj(task?.mandate?.notes) ? task.mandate.notes.device : null) ||
    "auto"
  );
}

function taskProjectChip(task) {
  const projectId = task?.project_id;
  if (!projectId) return null;
  return el(
    "a",
    { class: "chip", href: projectHref(projectId), title: projectId },
    el("span", { class: "chip-label", text: "project" }),
    el("span", { text: projectName(projectId) }),
  );
}

function renderTaskCard(task) {
  const cost = taskCostMicros(task);
  return el(
    "div",
    { role: "listitem" },
    el(
      "a",
      { class: "task-card", href: taskHref(task.id) },
      el(
        "div",
        { class: "task-card-top" },
        task.state === "running" ? el("span", { class: "running-dot", "aria-hidden": "true" }) : null,
        el("span", { class: "task-title", text: task.title || task.id }),
        cost > 0 ? el("span", { class: "task-cost", text: formatCost(cost) }) : null,
      ),
      el(
        "div",
        { class: "task-meta" },
        stateBadge(task.state),
        riskBadge(task.mandate?.risk_ceiling),
        badge(task.mandate?.autonomy || "L2", "mono"),
        chip("source", task.mandate?.source || "web"),
        chip("thread", task.thread_id || "standalone"),
        chip("device", taskDeviceChipValue(task)),
        taskProjectChip(task),
        el("span", {
          class: "chip",
          text: formatRelativeTime(task.created_at),
        }),
      ),
    ),
  );
}

function renderTaskScreen(taskId) {
  const nodes = [];
  const detail = state.taskDetail;
  const isCurrent = detail && detail.task && detail.task.id === taskId;
  const task = isCurrent ? detail.task : state.tasks.find((item) => item.id === taskId) || null;
  nodes.push(
    screenHead("Task", task?.title || taskId || "Task", task ? `Task ${task.id}` : "Loading task", [
      el("a", { class: "btn btn-ghost btn-sm", href: "#/tasks", text: "Back to tasks" }),
    ]),
  );
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, Boolean(task))) return nodes;
  if (!isCurrent && state.loading) {
    nodes.push(loadingBlock("Loading task detail"));
    return nodes;
  }
  if (!task) {
    nodes.push(emptyBlock("Task not found", "It may have been removed, or the id is incorrect."));
    return nodes;
  }

  const actions = taskActions(task.state);
  const actionRow = el("div", { class: "task-actions" });
  if (actions.canPause) {
    actionRow.append(
      button(
        "Pause",
        async (event) => {
          const btn = event.currentTarget;
          setBusy(btn, true);
          try {
            const result = await client.rpc("task.pause", { task_id: task.id });
            if (isQueuedResult(result)) {
              setBusy(btn, false);
              queuedNotice("Pause");
              renderAll({ force: true });
              return;
            }
            setNotice("Pause requested; it takes effect after the current step.");
            await loadRoute({ quiet: true });
          } catch (error) {
            setBusy(btn, false);
            reportError(error);
          }
        },
        { size: "sm" },
      ),
    );
  }
  if (actions.canResume) {
    actionRow.append(
      button(
        "Resume",
        async (event) => {
          const btn = event.currentTarget;
          setBusy(btn, true);
          try {
            const result = await client.rpc("task.resume", { task_id: task.id });
            if (isQueuedResult(result)) {
              setBusy(btn, false);
              queuedNotice("Resume");
              renderAll({ force: true });
              return;
            }
            setNotice("Task resumed.");
            await loadRoute({ quiet: true });
          } catch (error) {
            setBusy(btn, false);
            reportError(error);
          }
        },
        { size: "sm", variant: "primary" },
      ),
    );
  }
  if (canMigrateTask(task.state)) {
    const targets = (Array.isArray(state.devices) ? state.devices : []).filter(
      (device) => device && device.status === "online" && device.id !== task.device_id,
    );
    if (targets.length) {
      const target = el(
        "select",
        { class: "select", "aria-label": "Target device for migration" },
        targets.map((device) =>
          el("option", {
            value: device.id,
            text: device.name ? `${device.name} (${device.id})` : device.id,
          }),
        ),
      );
      actionRow.append(
        el(
          "div",
          { class: "task-migrate" },
          target,
          button(
            "Migrate to device",
            async (event) => {
              const btn = event.currentTarget;
              const confirmed = await confirmDialog({
                title: "Migrate this task?",
                body: "The current run will be cancelled and the task restarted on the selected device.",
                confirmLabel: "Migrate task",
              });
              if (!confirmed) return;
              setBusy(btn, true);
              try {
                const result = await client.rpc("task.migrate", {
                  task_id: task.id,
                  device_id: target.value,
                });
                if (isQueuedResult(result)) {
                  setBusy(btn, false);
                  queuedNotice("Migrate");
                  renderAll({ force: true });
                  return;
                }
                setNotice("Task migrated.");
                await loadRoute({ quiet: true });
              } catch (error) {
                setBusy(btn, false);
                reportError(error);
              }
            },
            {
              size: "sm",
              variant: "quiet",
              title: "Restart this task on another online device",
            },
          ),
        ),
      );
    }
  }
  if (actions.canStop) {
    actionRow.append(
      button(
        "Stop",
        async (event) => {
          const btn = event.currentTarget;
          const confirmed = await confirmDialog({
            title: "Stop this task?",
            body: "The run will be cancelled. This does not undo actions already completed; use the receipt to undo reversible steps.",
            confirmLabel: "Stop task",
            danger: true,
          });
          if (!confirmed) return;
          setBusy(btn, true);
          try {
            const result = await client.rpc("task.stop", { task_id: task.id });
            if (isQueuedResult(result)) {
              setBusy(btn, false);
              queuedNotice("Stop");
              renderAll({ force: true });
              return;
            }
            setNotice("Stop requested; the run may finish before cancellation.");
            await loadRoute({ quiet: true });
          } catch (error) {
            setBusy(btn, false);
            reportError(error);
          }
        },
        { size: "sm", variant: "danger" },
      ),
    );
  }
  if (canRetryTask(task.state)) {
    actionRow.append(
      button(
        "Retry",
        async (event) => {
          const btn = event.currentTarget;
          setBusy(btn, true);
          try {
            const result = await client.rpc("task.retry", { task_id: task.id });
            if (isQueuedResult(result)) {
              setBusy(btn, false);
              queuedNotice("Retry");
              renderAll({ force: true });
              return;
            }
            if (result?.task) {
              mergeTask(result.task);
              state.eventsByTask[result.task.id] = [];
              navigate(taskHref(result.task.id));
            } else {
              setBusy(btn, false);
              setNotice("Retry started, but the new task was not returned.");
              renderAll({ force: true });
            }
          } catch (error) {
            setBusy(btn, false);
            reportError(error);
          }
        },
        { size: "sm", variant: "primary", title: "Create a fresh task from this one" },
      ),
    );
  }
  if (task.state === "done") {
    actionRow.append(
      button(
        "Extract skill",
        async (event) => {
          const btn = event.currentTarget;
          if (!state.isLocal) return;
          const confirmed = await confirmDialog({
            title: "Extract a skill from this task?",
            body: "SBOT will turn this completed task's tool trajectory into an editable draft skill. Arguments are redacted and clipped before they are stored; nothing is executed and no existing version changes.",
            confirmLabel: "Extract skill",
          });
          if (!confirmed) return;
          setBusy(btn, true);
          try {
            const result = await client.rpc("skills.extract", { task_id: task.id });
            const skill = result?.skill || null;
            if (skill) upsertSkill(skill);
            await refreshSkillsQuietly();
            const notice = skill
              ? `Skill draft “${skill.name}” ${skillVersionLabel(skill)} created.`
              : "Skill draft created.";
            setNotice(notice);
            announce(notice);
            renderAll({ force: true });
            if (skill?.id) openSkillDetail(skill.id);
          } catch (error) {
            setBusy(btn, false);
            reportError(error);
          }
        },
        {
          size: "sm",
          variant: "quiet",
          disabled: !state.isLocal,
          title: state.isLocal
            ? "Turn this Done task's tool trajectory into a reviewable draft"
            : "Skill extraction is available only from the local console",
        },
      ),
    );
  }
  actionRow.append(
    button(
      "Export",
      () => openTaskExportDialog(task),
      {
        size: "sm",
        variant: "quiet",
        disabled: !state.isLocal,
        title: state.isLocal
          ? "Write this task's record to a local file"
          : "Task export is available only from the local console",
      },
    ),
  );
  if (!state.isLocal) actionRow.append(localOnlyTag());
  actionRow.append(
    button(
      "Refresh",
      async (event) => {
        const btn = event.currentTarget;
        setBusy(btn, true);
        try {
          await loadRoute({ quiet: true });
        } finally {
          setBusy(btn, false);
        }
      },
      { size: "sm", variant: "quiet" },
    ),
  );

  nodes.push(
    el(
      "div",
      { class: "task-detail-head" },
      el(
        "div",
        { class: "task-detail-meta" },
        stateBadge(task.state),
        riskBadge(task.mandate?.risk_ceiling),
        badge(task.mandate?.autonomy || "L2", "mono"),
        chip("source", task.mandate?.source || "web"),
        chip("thread", task.thread_id || "standalone"),
        chip("device", taskDeviceChipValue(task)),
        taskProjectChip(task),
        el("span", { class: "chip", text: `created ${formatTimestamp(task.created_at)}` }),
      ),
      task.mandate?.goal ? el("p", { class: "card-sub", text: task.mandate.goal }) : null,
      actionRow,
    ),
  );

  if (isCurrent && detail?.receipt) nodes.push(renderReceiptSummaryCard(detail.receipt, task));
  else nodes.push(renderMissingReceiptNote());

  if (isCurrent && Array.isArray(detail.artifacts) && detail.artifacts.length) {
    nodes.push(renderTaskArtifacts(detail.artifacts));
  }
  if (isCurrent) nodes.push(renderTaskFeedback(task, detail.feedback));
  if (isCurrent) nodes.push(renderContextGraphCard(task));
  if (isCurrent) nodes.push(renderTaskReport(detail));
  nodes.push(renderTimeline(taskId, detail));
  nodes.push(renderMessageForm(task));
  return nodes.filter(Boolean);
}

function renderTaskReport(detail) {
  const runs = Array.isArray(detail?.runs) ? detail.runs : [];
  const reports = runs.map((run) => (isObj(run?.report) ? run.report : null)).filter(Boolean);
  const citations = groupReportCitations(runs);
  const summaryReport = reports
    .slice()
    .reverse()
    .find((report) => typeof report.summary === "string" && report.summary.trim() !== "");
  if (!summaryReport && !citations.length) return null;
  const body = [];
  if (summaryReport) body.push(el("p", { class: "report-summary", text: summaryReport.summary.trim() }));
  if (citations.length) {
    body.push(
      el(
        "div",
        { class: "citation-list", "aria-label": "Report citations" },
        el("div", { class: "summary-label", text: "Sources cited" }),
        el(
          "div",
          { class: "chips mt-2" },
          citations.map((citation) =>
            el("span", {
              class: "chip citation-chip",
              text: `[source: ${citation.label}]`,
              title: citation.count > 1 ? `Cited in ${citation.count} runs` : "Cited in the report",
            }),
          ),
        ),
      ),
    );
  }
  return el(
    "section",
    { class: "card mt-3" },
    el("h2", { class: "section-title", text: "Report" }),
    body,
  );
}

function openTaskExportDialog(task) {
  if (!state.isLocal) {
    state.localOnlyNotice = "Task export is available only from the local desktop console.";
    renderAll({ force: true });
    return;
  }
  let suggestion = suggestTaskExportPath(task.id, "markdown");
  const pathInput = inputField({
    value: suggestion,
    placeholder: "/absolute/path/sbot-task.md",
    ariaLabel: "Export destination path",
  });
  const format = el(
    "select",
    { class: "select", name: "export_format" },
    [
      el("option", { value: "markdown", text: "Markdown" }),
      el("option", { value: "json", text: "JSON" }),
    ],
  );
  const error = el("div", { class: "field-error", role: "alert" });
  const result = el("div", { class: "inline-status", role: "status" });
  format.addEventListener("change", () => {
    const next = suggestTaskExportPath(task.id, format.value);
    if (pathInput.value.trim() === suggestion) pathInput.value = next;
    suggestion = next;
  });
  const exportButton = button("Export", () => run(), { variant: "primary" });
  const dialog = openModal({
    title: "Export task",
    subtitle: task.title || task.id,
    body: [
      el(
        "div",
        { class: "stack" },
        field("Destination path", pathInput, "The parent folder must exist. Replace ~ with an absolute path if needed; the daemon does not expand it."),
        field("Format", format),
      ),
      error,
      result,
    ],
    foot: [button("Close", () => closeModal(), { variant: "quiet" }), exportButton],
  });

  async function run() {
    error.textContent = "";
    result.textContent = "";
    const path = pathInput.value.trim();
    if (!path) {
      error.textContent = "Enter a destination path.";
      pathInput.focus();
      return;
    }
    setBusy(exportButton, true);
    result.textContent = "Exporting…";
    try {
      const data = await client.rpc("task.export", {
        task_id: task.id,
        path,
        format: format.value,
      });
      result.textContent = `Exported ${Number(data?.bytes) || 0} bytes to ${data?.path || path} (${data?.format || format.value}).`;
      announce("Task exported.");
    } catch (err) {
      result.textContent = "";
      const info = extractInfo(err);
      if (info.authRequired) return;
      error.textContent = info.message;
      if (info.localOnly) {
        error.append(el("div", { class: "local-only-note", text: "Task export is available only from the local desktop console." }));
      }
      setBusy(exportButton, false);
    } finally {
      if (dialog.modal.isConnected) setBusy(exportButton, false);
    }
  }
}

function renderTaskFeedback(task, feedback) {
  const items = Array.isArray(feedback) ? feedback : [];
  const active = items.filter((item) => item.state === "new" || item.state === "linked");
  const actions = el(
    "div",
    { class: "feedback-actions", role: "group", "aria-label": "Record feedback" },
    FEEDBACK_KINDS.map((kind) =>
      button(
        `${kind.icon} ${kind.label}`,
        (event) => {
          if (kind.requiresComment) {
            openFeedbackDialog(task, kind);
            return;
          }
          submitFeedback(task, kind, "", event.currentTarget);
        },
        {
          size: "sm",
          variant: kind.value === "up" ? "primary" : kind.value === "down" ? "danger" : "quiet",
          title: kind.hint,
        },
      ),
    ),
  );
  return el(
    "section",
    { class: "card mt-3" },
    el(
      "div",
      { class: "row" },
      el("h2", { class: "section-title", text: "Feedback" }),
      badge(`${items.length} recent`, "mono"),
    ),
    el("p", {
      class: "card-sub",
      text: "Capture what worked or what should change. This records intent only; nothing changes rules or memory automatically.",
    }),
    actions,
    active.length && !state.isLocal
      ? el("div", {
          class: "small-note mt-2",
          text: "Marking feedback processed or dismissed is available from the local console.",
        })
      : null,
    items.length
      ? el("div", { class: "statelist mt-3" }, items.map(renderFeedbackRow))
      : el("div", { class: "small-note mt-3", text: "No feedback for this task yet." }),
  );
}

function renderFeedbackRow(item) {
  const kind = feedbackKindView(item.kind);
  const active = item.state === "new" || item.state === "linked";
  const actions = [];
  if (state.isLocal && active && feedbackCreatesCandidate(item.kind)) {
    actions.push(
      button("Process", (event) => processFeedbackCandidate(item, event.currentTarget), {
        size: "sm",
        variant: "primary",
        title: "Create a memory candidate for review; nothing changes until it is approved.",
      }),
    );
  }
  if (state.isLocal && active) {
    actions.push(
      button("Processed", (event) => updateFeedbackState(item, "processed", event.currentTarget), {
        size: "sm",
      }),
      button("Dismiss", (event) => updateFeedbackState(item, "dismissed", event.currentTarget), {
        size: "sm",
        variant: "quiet",
      }),
    );
  }
  return el(
    "div",
    { class: "feedback-row" },
    el(
      "div",
      { class: "row" },
      badge(`${kind.icon} ${kind.label}`, "mono"),
      badge(feedbackStateLabel(item.state), "badge-state"),
      el("span", { class: "spacer" }),
      el("span", {
        class: "small-note",
        text: `${item.created_by || "unknown"} · ${formatRelativeTime(item.created_at)}`,
      }),
    ),
    item.comment ? el("p", { class: "feedback-comment", text: item.comment }) : null,
    actions.length ? el("div", { class: "card-actions mt-2" }, actions) : null,
  );
}

function feedbackPayload(task, kind, comment) {
  const payload = {
    workspace_id: state.workspaceId,
    task_id: task.id,
    kind: kind.value,
    metadata: { surface: "web" },
  };
  const text = String(comment || "").trim();
  if (text) payload.comment = text;
  return payload;
}

function mergeFeedback(created) {
  if (!created || !state.taskDetail || state.taskDetail.task?.id !== created.task_id) return;
  const list = Array.isArray(state.taskDetail.feedback) ? state.taskDetail.feedback : [];
  state.taskDetail.feedback = [created, ...list.filter((item) => item.id !== created.id)];
}

async function submitFeedback(task, kind, comment, btn) {
  if (btn) setBusy(btn, true);
  try {
    const result = await client.rpc("feedback.create", feedbackPayload(task, kind, comment));
    mergeFeedback(result?.feedback);
    setNotice(`Recorded feedback: ${kind.label}.`);
    renderAll({ force: true });
  } catch (error) {
    if (btn?.isConnected) setBusy(btn, false);
    reportError(error);
  }
}

function openFeedbackDialog(task, kind) {
  const input = textareaField({
    placeholder: kind.hint,
    rows: 4,
    maxlength: 8000,
    ariaLabel: `${kind.label} comment`,
  });
  const submit = button(
    "Submit",
    async () => {
      setBusy(submit, true);
      try {
        const result = await client.rpc(
          "feedback.create",
          feedbackPayload(task, kind, input.value),
        );
        const created = result?.feedback;
        closeModal();
        mergeFeedback(created);
        setNotice(`Recorded feedback: ${kind.label}.`);
        renderAll({ force: true });
      } catch (error) {
        setBusy(submit, false);
        reportError(error);
      }
    },
    { variant: "primary" },
  );
  openModal({
    title: kind.label,
    subtitle: kind.hint,
    body: el(
      "div",
      {},
      field("Comment", input, "Optional. Stored with this feedback record only."),
      el("div", {
        class: "small-note mt-2",
        text: "No rule or memory changes until this feedback is reviewed in a later workflow.",
      }),
    ),
    foot: [button("Cancel", () => closeModal(), { variant: "quiet" }), submit],
  });
}

async function processFeedbackCandidate(item, btn) {
  setBusy(btn, true);
  try {
    const result = await client.rpc("feedback.process", { feedback_id: item.id });
    const updated = result?.feedback;
    if (updated && state.taskDetail && state.taskDetail.task?.id === item.task_id) {
      const list = Array.isArray(state.taskDetail.feedback) ? state.taskDetail.feedback : [];
      state.taskDetail.feedback = list.map((entry) => (entry.id === updated.id ? updated : entry));
    }
    setNotice(feedbackCandidateNotice(result?.candidate?.id));
    renderAll({ force: true });
  } catch (error) {
    if (btn?.isConnected) setBusy(btn, false);
    reportError(error);
  }
}

async function updateFeedbackState(item, nextState, btn) {
  setBusy(btn, true);
  try {
    const result = await client.rpc("feedback.update", {
      feedback_id: item.id,
      state: nextState,
    });
    const updated = result?.feedback;
    if (updated && state.taskDetail && state.taskDetail.task?.id === item.task_id) {
      const list = Array.isArray(state.taskDetail.feedback) ? state.taskDetail.feedback : [];
      state.taskDetail.feedback = list.map((entry) => (entry.id === updated.id ? updated : entry));
    }
    setNotice(nextState === "dismissed" ? "Feedback dismissed." : "Feedback marked processed.");
    renderAll({ force: true });
  } catch (error) {
    setBusy(btn, false);
    reportError(error);
  }
}

function renderContextGraphCard(task) {
  return el(
    "section",
    { class: "card mt-3" },
    el(
      "div",
      { class: "row" },
      el("h2", { class: "section-title", text: "Context graph" }),
      badge("read-only", "mono"),
    ),
    el("p", {
      class: "card-sub",
      text: "Chained recall around this task: runs, thread, triggers, artifacts, approvals and derived memories, with stable reference IDs.",
    }),
    el(
      "div",
      { class: "card-actions mt-2" },
      button("Open context graph", () => openContextGraph(task), {
        size: "sm",
        title: `Project the reference graph at depth ${CONTEXT_GRAPH_DEPTH}`,
      }),
    ),
  );
}

function openContextGraph(task) {
  const dialog = openModal({
    title: "Context graph",
    subtitle: task.title || task.id,
    wide: true,
    body: loadingBlock("Projecting context graph"),
    foot: [
      button("Refresh", () => load(), { size: "sm", variant: "quiet" }),
      button("Close", () => closeModal(), { variant: "quiet" }),
    ],
  });
  const token = dialog.token;

  async function load() {
    replaceModalBody(loadingBlock("Projecting context graph"));
    try {
      const result = await client.rpc("memory.episodes", {
        task_id: task.id,
        depth: CONTEXT_GRAPH_DEPTH,
        limit: CONTEXT_GRAPH_LIMIT,
      });
      if (token !== modalToken) return;
      replaceModalBody(renderContextGraph(result, task));
    } catch (error) {
      if (token !== modalToken) return;
      const info = extractInfo(error);
      if (info.authRequired) {
        closeModal();
        handleAuthLost(info);
        return;
      }
      replaceModalBody(errorBlock(info, load));
    }
  }

  load();
}

function renderContextGraph(result, task) {
  const grouped = groupGraphNodes(result?.nodes);
  const edges = graphEdges(result?.edges);
  const nodeCount = grouped.depths.reduce((total, group) => total + group.nodes.length, 0);
  const truncated = result?.truncated === true;
  if (nodeCount === 0 && edges.length === 0) {
    return el(
      "div",
      {},
      emptyBlock(
        "No reference graph yet",
        "This task has no reachable runs, thread, triggers, artifacts, approvals or derived memories. The graph appears after the task produces references.",
      ),
      el("div", {
        class: "small-note mt-3",
        text: `Read-only projection from memory.episodes (depth ${CONTEXT_GRAPH_DEPTH}, limit ${CONTEXT_GRAPH_LIMIT}).`,
      }),
    );
  }
  const deepestDepth = grouped.depths.length ? grouped.depths[grouped.depths.length - 1].depth : 0;
  const counts = Object.entries(grouped.countsByKind).map(([kind, count]) =>
    el(
      "span",
      { class: "chip" },
      el("span", { class: "chip-label", text: graphKindLabel(kind) }),
      el("span", { text: String(count) }),
    ),
  );
  return el(
    "div",
    { class: "context-graph-view" },
    el(
      "div",
      { class: "context-graph-summary" },
      badge(`${nodeCount} node${nodeCount === 1 ? "" : "s"}`, "mono"),
      badge(`${edges.length} edge${edges.length === 1 ? "" : "s"}`, "mono"),
      badge(
        `depth ${CONTEXT_GRAPH_DEPTH}`,
        "mono",
        `Deepest node returned: ${deepestDepth}`,
      ),
      badge(truncated ? "truncated" : "complete", truncated ? "badge-warn" : "badge-ok"),
    ),
    counts.length ? el("div", { class: "chips mt-2" }, counts) : null,
    grouped.depths.length
      ? el(
          "div",
          {
            class: "context-graph",
            role: "group",
            "aria-label": "Context graph nodes grouped by depth",
          },
          grouped.depths.map((group) => renderContextGraphDepth(group, task)),
        )
      : el("div", {
          class: "small-note mt-3",
          text: "The response contained no valid graph nodes.",
        }),
    renderContextGraphEdges(edges),
    renderContextGraphSourceTrace(grouped),
    el("div", {
      class: "small-note mt-3",
      text: `Read-only projection from memory.episodes (depth ${CONTEXT_GRAPH_DEPTH}, limit ${CONTEXT_GRAPH_LIMIT}). Stable kind:id values can be pasted into recall; nothing here mutates the task.`,
    }),
  );
}

function renderContextGraphDepth(group, task) {
  return el(
    "div",
    { class: "context-graph-depth", role: "listitem" },
    el(
      "div",
      { class: "context-graph-depth-head" },
      el("span", { class: "context-graph-depth-label", text: `Depth ${group.depth}` }),
      badge(String(group.nodes.length), "mono"),
    ),
    el(
      "div",
      {
        class: "context-graph-nodes",
        role: "list",
        "aria-label": `Depth ${group.depth} nodes`,
      },
      group.nodes.map((node) => renderContextGraphNode(node, task)),
    ),
  );
}

function renderContextGraphNode(node, task) {
  const kindClass = contextGraphKindClass(node.kind);
  const label = graphNodeLabel(node) || node.id;
  const isTask = node.kind === "task";
  const targetId = isTask ? contextGraphNodeTargetId(node.id) : "";
  const titleNode = isTask
    ? el("a", {
        class: "context-graph-node-title context-graph-node-link",
        href: taskHref(targetId),
        text: truncate(label, 72),
        title: label,
      })
    : el("span", {
        class: ["context-graph-node-title", node.title ? null : "context-graph-node-title--id"]
          .filter(Boolean)
          .join(" "),
        text: truncate(label, 72),
        title: label,
      });
  return el(
    "div",
    {
      class: ["context-graph-node", `context-graph-node--${kindClass}`].join(" "),
      role: "listitem",
    },
    el(
      "div",
      { class: "context-graph-node-head" },
      badge(graphKindLabel(node.kind), `context-graph-kind kind-${kindClass}`),
      isTask && targetId === task?.id ? badge("root", "mono") : null,
    ),
    titleNode,
    el("code", { class: "context-graph-node-id mono", text: node.id, title: node.id }),
  );
}

function renderContextGraphEdges(edges) {
  const section = el(
    "section",
    { class: "context-graph-section" },
    el("h3", { class: "context-graph-heading", text: "Edges" }),
  );
  if (!edges.length) {
    section.append(el("div", { class: "small-note", text: "No directed edges between graph nodes." }));
    return section;
  }
  section.append(
    el(
      "div",
      { class: "table-wrap" },
      el(
        "table",
        { class: "data-table context-graph-edge-table" },
        el(
          "thead",
          {},
          el(
            "tr",
            {},
            el("th", { text: "From" }),
            el("th", { text: "Relation" }),
            el("th", { text: "To" }),
          ),
        ),
        el(
          "tbody",
          {},
          edges.map((edge) =>
            el(
              "tr",
              {},
              el("td", {}, contextGraphEdgeId(edge.from)),
              el(
                "td",
                { class: "context-graph-edge-relation" },
                el("span", { class: "context-graph-arrow", "aria-hidden": "true", text: "→" }),
                badge(edge.relation, "mono"),
              ),
              el("td", {}, contextGraphEdgeId(edge.to)),
            ),
          ),
        ),
      ),
    ),
  );
  return section;
}

function contextGraphEdgeId(id) {
  return el("span", {
    class: "context-graph-edge-id mono",
    text: truncate(id, 48),
    title: id,
  });
}

function renderContextGraphSourceTrace(grouped) {
  const nodes = grouped.depths.reduce((all, group) => all.concat(group.nodes), []).filter((node) =>
    CONTEXT_GRAPH_SOURCE_KINDS.has(node.kind),
  );
  if (!nodes.length) return null;
  return el(
    "section",
    { class: "context-graph-section" },
    el("h3", { class: "context-graph-heading", text: "Source trace" }),
    el("div", {
      class: "small-note",
      text: "Artifacts, memories and approvals referenced by this graph. IDs are stable and can be fed back into recall.",
    }),
    el(
      "div",
      { class: "context-graph-sources mt-2", role: "list" },
      nodes.map((node) =>
        el(
          "div",
          { class: "context-graph-source", role: "listitem" },
          badge(
            graphKindLabel(node.kind),
            `context-graph-kind kind-${contextGraphKindClass(node.kind)}`,
          ),
          el("span", {
            class: "context-graph-source-title",
            text: truncate(graphNodeLabel(node) || node.id, 80),
            title: graphNodeLabel(node) || node.id,
          }),
          // The memory screen has no focus deep link yet, so source nodes stay
          // plain text; ids remain selectable for search and recall.
          el("code", { class: "context-graph-node-id mono", text: node.id, title: node.id }),
        ),
      ),
    ),
  );
}

function contextGraphKindClass(kind) {
  const value = String(kind ?? "")
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-");
  return value || "unknown";
}

function contextGraphNodeTargetId(id) {
  const text = String(id ?? "");
  const index = text.indexOf(":");
  return index >= 0 ? text.slice(index + 1) : text;
}

function renderTaskArtifacts(artifacts) {
  return el(
    "section",
    { class: "card mt-3" },
    el("h2", { class: "section-title", text: "Artifacts" }),
    el(
      "div",
      { class: "statelist" },
      artifacts.map((artifact) =>
        el(
          "div",
          { class: "row" },
          badge(artifact.kind || "artifact", "mono"),
          externalLink(artifact.uri || artifact.id, artifact.uri),
          el("span", { class: "small-note", text: formatRelativeTime(artifact.created_at) }),
        ),
      ),
    ),
  );
}

function renderMissingReceiptNote() {
  return el(
    "div",
    { class: "card card--flat" },
    el("div", { class: "small-note", text: "No receipt recorded yet. Receipts appear after the task performs an action." }),
  );
}

function renderTimeline(taskId, detail) {
  const nodes = [];
  const events = Array.isArray(state.eventsByTask[taskId]) ? state.eventsByTask[taskId] : [];
  const visible = state.timelineVisible[taskId] || TIMELINE_PAGE;
  const windowView = sliceTimeline(events, visible);
  nodes.push(
    el(
      "div",
      { class: "row" },
      el("h2", { class: "section-title", text: "Timeline" }),
      badge(`${events.length} events`, "mono"),
      events.length >= MAX_TIMELINE
        ? el("span", { class: "small-note", text: `Capped at the latest ${MAX_TIMELINE}` })
        : null,
    ),
  );
  if (!events.length) {
    nodes.push(emptyBlock("No events yet", "Streaming output, tool calls and approvals will appear here."));
    return el("section", { class: "mt-3" }, nodes);
  }
  if (windowView.hidden > 0) {
    nodes.push(
      el(
        "div",
        { class: "load-more" },
        button(
          `Load earlier (${Math.min(TIMELINE_PAGE, windowView.hidden)} of ${windowView.hidden})`,
          () => {
            state.timelineVisible[taskId] = visible + TIMELINE_PAGE;
            renderAll({ force: true });
          },
          { size: "sm" },
        ),
      ),
    );
  }
  const timeline = el("div", { class: "timeline", "aria-label": "Task timeline" });
  for (const event of windowView.visible) timeline.append(renderTimelineEvent(event, detail));
  timeline.append(el("div", { id: "live-stream" }));
  nodes.push(timeline);
  return el("section", { class: "mt-3" }, nodes);
}

function renderTimelineEvent(event, detail) {
  const payload = isObj(event?.payload) ? event.payload : {};
  const kind = String(event?.kind || "event");
  const node = el("div", {
    class: `timeline-event kind-${kind.replace(/[^a-z0-9_]/gi, "_")}`,
    dataset: { seq: event?.seq },
  });
  node.append(
    el(
      "div",
      { class: "event-head" },
      el("span", { class: "event-kind", text: kind.replace(/_/g, " ") }),
      el("span", { class: "event-time", text: formatTimestamp(event?.ts) }),
      event?.seq !== undefined ? el("span", { class: "event-time", text: `#${event.seq}` }) : null,
    ),
  );

  if (kind === "run_delta") {
    const text = payload.delta ?? payload.text ?? payload.content ?? payload.chunk;
    if (typeof text === "string" && text) node.append(el("div", { class: "event-text", text }));
    return node;
  }

  if (kind === "tool_call_started" || kind === "tool_call_finished") {
    const tool = payload.tool || payload.name || payload.tool_name || "tool";
    const finished = kind === "tool_call_finished";
    const status = payload.status || (finished ? (payload.error ? "failed" : "finished") : "started");
    const duration = payload.duration_ms ?? payload.duration;
    const args = payload.arguments ?? payload.input ?? payload.args;
    const output = payload.output ?? payload.result ?? payload.error;
    const details = el(
      "details",
      { class: "tool-card" },
      el(
        "summary",
        {},
        el("span", { class: "tool-name", text: tool }),
        el("span", { class: "tool-status", text: String(status) }),
        duration !== undefined && duration !== null
          ? el("span", { class: "tool-status", text: formatDuration(duration) })
          : null,
      ),
    );
    const body = el("div", { class: "tool-body" });
    if (args !== undefined) {
      body.append(
        el("div", { class: "io-label", text: "Input" }),
        el("pre", { class: "code", text: truncate(formatJson(args), 4000) }),
      );
    }
    if (output !== undefined) {
      body.append(
        el("div", { class: "io-label", text: "Output" }),
        el("pre", { class: "code", text: truncate(formatJson(output), 4000) }),
      );
    }
    if (args === undefined && output === undefined) {
      body.append(el("div", { class: "small-note", text: "No capture for this tool call." }));
    }
    details.append(body);
    node.append(details);
    return node;
  }

  if (kind === "approval_requested") {
    const approvalId = payload.approval_id || (isObj(payload.approval) ? payload.approval.id : null);
    const approval =
      state.approvals.find((item) => item.id === approvalId) ||
      (Array.isArray(detail?.approvals) ? detail.approvals.find((item) => item.id === approvalId) : null) ||
      (isObj(payload.approval) ? payload.approval : null) ||
      null;
    if (approval) {
      node.append(renderApprovalCard(approval, { compact: true }));
    } else {
      node.append(
        el("div", {
          class: "event-text",
          text: payload.summary || payload.action?.summary || "Approval requested",
        }),
      );
    }
    return node;
  }

  if (kind === "approval_decided") {
    const decision = payload.decision;
    const decisionKind =
      (isObj(decision) && decision.kind) || payload.state || payload.decision_kind || "decided";
    node.append(
      el("div", {
        class: "event-text",
        text: `Decision: ${formatState(decisionKind)}${payload.decided_by ? ` · ${payload.decided_by}` : ""}`,
      }),
    );
    if (isObj(decision) && decision.reason) {
      node.append(el("div", { class: "event-text", text: `Reason: ${decision.reason}` }));
    }
    return node;
  }

  if (kind === "artifact_created") {
    const artifact =
      (isObj(payload.artifact) ? payload.artifact : null) ||
      (Array.isArray(detail?.artifacts) ? detail.artifacts.find((item) => item.id === event.aggregate_id) : null);
    if (artifact) {
      const row = el(
        "div",
        { class: "row" },
        badge(artifact.kind || "artifact", "mono"),
        externalLink(artifact.uri || artifact.id, artifact.uri),
      );
      node.append(row);
    } else {
      node.append(el("div", { class: "event-text", text: "Artifact created." }));
    }
    return node;
  }

  if (kind === "task_created" || kind === "task_state_changed" || kind === "task_reported") {
    const from = payload.from ? formatState(payload.from) : null;
    const to = payload.to || payload.state;
    node.append(
      el("div", {
        class: "event-text",
        text:
          kind === "task_state_changed" && to
            ? `State: ${from ? `${from} → ` : ""}${formatState(to)}`
            : payload.summary || payload.report?.summary || "Task updated.",
      }),
    );
    return node;
  }

  if (kind === "receipt_created" || kind === "receipt_updated") {
    node.append(
      el(
        "div",
        { class: "row" },
        el("span", { class: "event-text", text: "Receipt updated." }),
        detail?.task?.id ? el("a", { class: "btn btn-sm btn-ghost", href: receiptHref(detail.task.id), text: "Open receipt" }) : null,
      ),
    );
    return node;
  }

  const summary = payload.summary || payload.message || payload.text;
  if (typeof summary === "string" && summary) {
    node.append(el("div", { class: "event-text", text: summary }));
  } else if (Object.keys(payload).length) {
    node.append(
      el(
        "details",
        { class: "tool-card" },
        el("summary", {}, el("span", { class: "tool-name", text: "Event payload" })),
        el("div", { class: "tool-body" }, el("pre", { class: "code", text: truncate(formatJson(payload), 3000) })),
      ),
    );
  }
  return node;
}

function renderMessageForm(task) {
  const draft = state.messageDrafts[task.id] || "";
  const error = el("div", { class: "field-error", role: "alert" });
  const textarea = textareaField({
    placeholder: "Message the task… (Enter sends, Shift+Enter adds a line)",
    rows: 2,
    value: draft,
    ariaLabel: "Message the task",
    onInput: () => {
      state.messageDrafts[task.id] = textarea.value;
    },
    onKeydown: (event) => {
      if (event.key === "Enter" && !event.shiftKey) {
        event.preventDefault();
        form.requestSubmit();
      }
    },
  });
  const send = button("Send", null, { type: "submit", variant: "primary", size: "sm" });
  const form = el(
    "form",
    { class: "message-form" },
    textarea,
    el("div", { class: "stack" }, send, error),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const message = textarea.value.trim();
    if (!message) {
      error.textContent = "Message is empty.";
      return;
    }
    setBusy(send, true);
    error.textContent = "";
    try {
      await client.rpc("task.send", { task_id: task.id, message });
      state.messageDrafts[task.id] = "";
      textarea.value = "";
      setNotice("Message sent.");
      await loadRoute({ quiet: true });
    } catch (err) {
      const info = extractInfo(err);
      if (info.authRequired) return;
      error.textContent = info.message;
      setBusy(send, false);
    }
  });
  return form;
}

/* ----------------------------------------------------------- approvals */

function sortApprovals(approvals) {
  const rank = { R3: 0, R2: 1 };
  return approvals.slice().sort((a, b) => {
    const ar = rank[String(a.risk || "").toUpperCase()] ?? 2;
    const br = rank[String(b.risk || "").toUpperCase()] ?? 2;
    if (ar !== br) return ar - br;
    return (Date.parse(a.expires_at || "") || 0) - (Date.parse(b.expires_at || "") || 0);
  });
}

function renderApprovalsScreen() {
  const nodes = [
    screenHead("Guardrails", "Approvals", "Approve, reject or modify before the TTL expires.", []),
  ];
  nodes.push(...screenAlerts());
  if (state.batchErrors.length) {
    nodes.push(
      el(
        "div",
        { class: "error-panel", role: "alert" },
        el("strong", { text: "Batch approval reported failures" }),
        el(
          "ul",
          { class: "mt-2" },
          state.batchErrors.map((message) => el("li", { text: message })),
        ),
      ),
    );
  }
  if (state.batchNotice) {
    nodes.push(el("div", { class: "inline-status", role: "status" }, el("span", { text: state.batchNotice })));
  }
  if (loadingOrError(nodes, state.approvals.length > 0)) return nodes;

  const pending = sortApprovals(
    state.approvals.filter(
      (approval) => approval.state === "pending" || state.flashApproval?.id === approval.id,
    ),
  );
  if (!pending.length) {
    nodes.push(
      emptyBlock("No pending approvals", "New R2/R3 requests appear here. Expired requests are auto-rejected."),
    );
    return nodes;
  }

  const batchable = pending.filter(canBatchApprove);
  if (batchable.length) {
    const selected = batchable.filter((approval) => state.batchSelected.has(approval.id));
    const approve = button(
      `Approve selected R2 (${selected.length})`,
      async (event) => {
        const btn = event.currentTarget;
        const ids = batchable
          .filter((approval) => state.batchSelected.has(approval.id))
          .map((approval) => approval.id);
        if (!ids.length) return;
        const confirmed = await confirmDialog({
          title: `Approve ${ids.length} low-risk action${ids.length === 1 ? "" : "s"}?`,
          body: "Only pending R2 approvals are included. R3 approvals always require individual confirmation with a second code.",
          confirmLabel: "Approve batch",
        });
        if (!confirmed) return;
        setBusy(btn, true);
        try {
          const params = {
            approvals: ids.map((approvalId) => ({
              approval_id: approvalId,
              decision: { kind: "approve" },
              decided_by: "web-console",
            })),
          };
          const result = await client.rpc("approval.batch_respond", params);
          for (const item of result?.results || []) {
            mergeApproval(item.approval);
            mergeTask(item.task);
          }
          state.batchSelected.clear();
          state.batchErrors = Array.isArray(result?.errors) ? result.errors.slice() : [];
          state.batchNotice = `Batch responded · ${result?.results?.length || 0} approved`;
          state.flashApproval = null;
          renderAll({ force: true });
        } catch (error) {
          setBusy(btn, false);
          reportError(error);
        }
      },
      { size: "sm", variant: "primary", disabled: selected.length === 0 },
    );
    nodes.push(
      el(
        "div",
        { class: "batch-bar" },
        el("span", { class: "batch-note", text: "Batch approve · R2 only" }),
        el("span", { class: "spacer" }),
        button(
          "Select all R2",
          () => {
            for (const approval of batchable) state.batchSelected.add(approval.id);
            renderAll({ force: true });
          },
          { size: "sm", variant: "quiet" },
        ),
        button(
          "Clear",
          () => {
            state.batchSelected.clear();
            renderAll({ force: true });
          },
          { size: "sm", variant: "quiet" },
        ),
        approve,
      ),
    );
  }

  nodes.push(
    el(
      "div",
      { class: "statelist", role: "list" },
      pending.map((approval) => renderApprovalCard(approval, { batchable: true })),
    ),
  );
  return nodes;
}

function renderApprovalCard(approval, options = {}) {
  const risk = formatRisk(approval.risk);
  const urgency = countdownUrgency(approval.expires_at);
  const effectiveState = approval.state === "pending" && urgency.expired ? "expired" : approval.state || "pending";
  const canAct = approval.state === "pending" && !urgency.expired;
  const flash = state.flashApproval && state.flashApproval.id === approval.id ? state.flashApproval.tone : null;
  const isNew = !state.seenApprovals.has(approval.id);
  state.seenApprovals.add(approval.id);
  const card = el(
    "article",
    {
      class: [
        "approval-card",
        `risk-${String(risk.level).toLowerCase()}`,
        approval.state === "pending" ? "" : "is-decided",
        flash === "ok" ? "flash-ok" : "",
        flash === "err" ? "flash-err" : "",
        isNew ? "enter-item" : "",
        options.compact ? "mt-2" : "",
      ]
        .filter(Boolean)
        .join(" "),
      role: options.compact ? undefined : "listitem",
      dataset: { approvalId: approval.id },
    },
    el("span", { class: "flash-overlay", "aria-hidden": "true" }),
  );

  const action = isObj(approval.action) ? approval.action : {};
  const header = el(
    "div",
    { class: "card-head" },
    el(
      "div",
      { class: "stack" },
      el("div", { class: "card-title", text: action.summary || action.tool || `Approval ${approval.id}` }),
      el(
        "div",
        { class: "card-sub" },
        el("span", { class: "mono", text: action.tool || "unknown tool" }),
        approval.task_id ? document.createTextNode(" · task ") : null,
        approval.task_id
          ? el("a", { href: taskHref(approval.task_id), class: "mono", text: approval.task_id })
          : null,
      ),
    ),
    el("span", { class: "spacer" }),
    options.batchable && canBatchApprove(approval)
      ? el(
          "label",
          { class: "checkbox", title: "Include in batch approval" },
          el("input", {
            type: "checkbox",
            checked: state.batchSelected.has(approval.id),
            "aria-label": `Select approval ${approval.id} for batch approval`,
            onChange: (event) => {
              if (event.currentTarget.checked) state.batchSelected.add(approval.id);
              else state.batchSelected.delete(approval.id);
              renderAll({ force: true });
            },
          }),
          el("span", { class: "sr-only", text: "Select for batch" }),
        )
      : null,
    riskBadge(approval.risk),
  );
  card.append(header);

  if (action.impact) card.append(el("div", { class: "approval-impact", text: action.impact }));
  card.append(
    action.reversible && action.compensator
      ? el("div", { class: "small-note mt-2", text: `Undo: ${action.compensator} within the undo window.` })
      : el("div", {
          class: "small-note mt-2",
          text: "No automatic undo for this action; manual repair may be required.",
        }),
  );
  if (action.preview) card.append(el("div", { class: "preview-box", text: action.preview }));

  const ttl = el(
    "span",
    {
      class: `ttl ${urgency.urgent ? "urgent" : ""} ${urgency.expired ? "expired" : ""}`,
      dataset: { expires: approval.expires_at || "" },
      title: approval.expires_at ? `Expires ${formatTimestamp(approval.expires_at)}` : "No expiry reported",
    },
    el("span", { text: "TTL " }),
    el("span", { class: "ttl-text", text: urgency.text }),
  );
  card.append(
    el(
      "div",
      { class: "approval-meta" },
      stateBadge(effectiveState),
      ttl,
      approval.policy_rule_id ? badge(`policy ${approval.policy_rule_id}`, "mono") : null,
      action.reversible ? badge("reversible", "badge-ok") : badge("not reversible", "mono"),
      approval.requested_at ? el("span", { class: "chip", text: `requested ${formatRelativeTime(approval.requested_at)}` }) : null,
    ),
  );

  if (!canAct) {
    if (approval.state && approval.state !== "pending") {
      card.append(renderDecisionDetails(approval));
    } else {
      card.append(el("div", { class: "small-note mt-2", text: "Expired. The daemon rejects this request automatically." }));
    }
    return card;
  }

  const edit = state.approvalEdits.get(approval.id);
  const error = state.approvalErrors.get(approval.id);
  if (error) card.append(el("div", { class: "field-error mt-2", role: "alert", text: error }));

  const buttons = el("div", { class: "card-actions mt-3" });
  const codeId = nextUid("second-code");
  const codeInput = risk.requiresSecondCode
    ? inputField({
        type: "text",
        inputmode: "numeric",
        pattern: "[0-9]{6}",
        maxlength: 6,
        value: state.secondCodes.get(approval.id) || "",
        placeholder: "000000",
        autocomplete: "one-time-code",
        spellcheck: "false",
        ariaLabel: "Six-digit second code for R3 approval",
        onInput: (event) => {
          const digits = event.currentTarget.value.replace(/\D/g, "").slice(0, 6);
          event.currentTarget.value = digits;
          state.secondCodes.set(approval.id, digits);
          syncApprovalCodeState(card, digits.length === 6);
        },
      })
    : null;
  if (codeInput) codeInput.id = codeId;

  if (risk.requiresSecondCode) {
    card.append(
      el(
        "div",
        { class: "field mt-3" },
        el("label", { class: "field-label", for: codeId, text: "Six-digit second code (R3)" }),
        el("div", { class: "row" }, codeInput, el("span", { class: "field-hint", text: "From the local desktop console" })),
      ),
    );
  }

  const approveButton = button(
    "Approve",
    async (event) => {
      const btn = event.currentTarget;
      const code = risk.requiresSecondCode ? (codeInput?.value || "").trim() : "";
      if (risk.requiresSecondCode && !/^\d{6}$/.test(code)) {
        showCardError(card, "Enter the 6-digit second code before approving R3.");
        codeInput?.focus();
        return;
      }
      setBusy(btn, true);
      clearCardError(card);
      try {
        const result = await client.rpc("approval.respond", {
          approval_id: approval.id,
          decision: { kind: "approve" },
          decided_by: "web-console",
          ...(code ? { second_code: code } : {}),
        });
        state.secondCodes.delete(approval.id);
        state.approvalEdits.delete(approval.id);
        state.approvalErrors.delete(approval.id);
        state.batchSelected.delete(approval.id);
        mergeApproval(result?.approval || { ...approval, state: "approved" });
        mergeTask(result?.task);
        state.flashApproval = { id: approval.id, tone: "ok" };
        announce("Approval approved.");
        renderAll({ force: true });
        window.setTimeout(() => {
          if (state.flashApproval?.id === approval.id) {
            state.flashApproval = null;
            scheduleRender();
          }
        }, 900);
      } catch (err) {
        setBusy(btn, false);
        const info = extractInfo(err);
        if (info.authRequired) return;
        if (info.localOnly) state.localOnlyNotice = "This action is available only from the local desktop console.";
        state.approvalErrors.set(approval.id, info.message);
        showCardError(card, info.message);
      }
    },
    {
      size: "sm",
      variant: "primary",
      dataset: { approvalAction: "approve" },
      ariaLabel: `Approve ${action.summary || approval.id}`,
    },
  );
  if (risk.requiresSecondCode) approveButton.disabled = (codeInput?.value || "").length !== 6;

  buttons.append(
    approveButton,
    button(
      "Reject",
      () => {
        state.approvalEdits.set(approval.id, { mode: "reject", reason: edit?.reason || "" });
        renderAll({ force: true });
      },
      {
        size: "sm",
        variant: "danger",
        dataset: { approvalAction: "reject" },
        ariaLabel: `Reject ${action.summary || approval.id}`,
      },
    ),
    button(
      "Modify & approve",
      () => {
        const current = state.approvalEdits.get(approval.id);
        state.approvalEdits.set(approval.id, {
          mode: "edit",
          args: current?.mode === "edit" ? current.args : formatJson(action.arguments ?? {}),
        });
        renderAll({ force: true });
      },
      {
        size: "sm",
        variant: "ghost",
        dataset: { approvalAction: "modify" },
        ariaLabel: `Modify and approve ${action.summary || approval.id}`,
      },
    ),
  );
  card.append(buttons);

  if (edit?.mode === "reject") {
    const reason = inputField({
      placeholder: "Reason (optional)",
      value: edit.reason || "",
      onInput: (event) => {
        state.approvalEdits.set(approval.id, { ...edit, reason: event.currentTarget.value });
      },
    });
    const confirmReject = button(
      "Confirm reject",
      async (event) => {
        const btn = event.currentTarget;
        setBusy(btn, true);
        clearCardError(card);
        const current = state.approvalEdits.get(approval.id) || {};
        try {
          const result = await client.rpc("approval.respond", {
            approval_id: approval.id,
            decision: {
              kind: "reject",
              ...(current.reason ? { reason: current.reason } : {}),
            },
            decided_by: "web-console",
            ...(risk.requiresSecondCode && (codeInput?.value || "").length === 6
              ? { second_code: codeInput.value }
              : {}),
          });
          state.secondCodes.delete(approval.id);
          state.approvalEdits.delete(approval.id);
          state.approvalErrors.delete(approval.id);
          state.batchSelected.delete(approval.id);
          mergeApproval(result?.approval || { ...approval, state: "rejected" });
          mergeTask(result?.task);
          state.flashApproval = { id: approval.id, tone: "ok" };
          announce("Approval rejected.");
          renderAll({ force: true });
          window.setTimeout(() => {
            if (state.flashApproval?.id === approval.id) {
              state.flashApproval = null;
              scheduleRender();
            }
          }, 900);
        } catch (err) {
          setBusy(btn, false);
          const info = extractInfo(err);
          if (info.authRequired) return;
          state.approvalErrors.set(approval.id, info.message);
          showCardError(card, info.message);
        }
      },
      { size: "sm", variant: "danger", dataset: { approvalAction: "reject-confirm" } },
    );
    card.append(
      el(
        "div",
        { class: "approval-edit" },
        field("Rejection reason", reason),
        el(
          "div",
          { class: "card-actions mt-2" },
          confirmReject,
          button("Cancel", () => {
            state.approvalEdits.delete(approval.id);
            renderAll({ force: true });
          }, { size: "sm", variant: "quiet" }),
        ),
      ),
    );
  }

  if (edit?.mode === "edit") {
    const args = textareaField({
      rows: 6,
      value: edit.args,
      spellcheck: "false",
      onInput: (event) => {
        state.approvalEdits.set(approval.id, { mode: "edit", args: event.currentTarget.value });
      },
    });
    const modifiedError = el("div", { class: "field-error", role: "alert" });
    const approveModified = button(
      "Approve with edits",
      async (event) => {
        const btn = event.currentTarget;
        const parsed = safeJsonParse(args.value);
        modifiedError.textContent = "";
        if (!parsed.ok) {
          modifiedError.textContent = `Invalid JSON: ${parsed.error}`;
          args.focus();
          return;
        }
        const code = risk.requiresSecondCode ? (codeInput?.value || "").trim() : "";
        if (risk.requiresSecondCode && !/^\d{6}$/.test(code)) {
          modifiedError.textContent = "Enter the 6-digit second code before approving R3.";
          codeInput?.focus();
          return;
        }
        setBusy(btn, true);
        try {
          const result = await client.rpc("approval.respond", {
            approval_id: approval.id,
            decision: { kind: "modify_approve", arguments: parsed.value },
            decided_by: "web-console",
            ...(code ? { second_code: code } : {}),
          });
          state.secondCodes.delete(approval.id);
          state.approvalEdits.delete(approval.id);
          state.approvalErrors.delete(approval.id);
          state.batchSelected.delete(approval.id);
          mergeApproval(result?.approval || { ...approval, state: "approved" });
          mergeTask(result?.task);
          state.flashApproval = { id: approval.id, tone: "ok" };
          announce("Approval modified and approved.");
          renderAll({ force: true });
          window.setTimeout(() => {
            if (state.flashApproval?.id === approval.id) {
              state.flashApproval = null;
              scheduleRender();
            }
          }, 900);
        } catch (err) {
          setBusy(btn, false);
          const info = extractInfo(err);
          if (info.authRequired) return;
          modifiedError.textContent = info.message;
          if (info.localOnly) state.localOnlyNotice = "This action is available only from the local desktop console.";
        }
      },
      { size: "sm", variant: "primary" },
    );
    card.append(
      el(
        "div",
        { class: "approval-edit" },
        field(
          "Arguments JSON",
          args,
          "Editing arguments records a modify-then-approve decision. Ctrl+Enter checks the JSON.",
        ),
        modifiedError,
        el(
          "div",
          { class: "card-actions mt-2" },
          approveModified,
          button("Cancel", () => {
            state.approvalEdits.delete(approval.id);
            renderAll({ force: true });
          }, { size: "sm", variant: "quiet" }),
        ),
      ),
    );
    args.addEventListener("keydown", (event) => {
      if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
        event.preventDefault();
        approveModified.click();
      }
    });
  }

  return card;
}

function syncApprovalCodeState(card, valid) {
  const approve = card.querySelector('[data-approval-action="approve"]');
  if (approve) approve.disabled = !valid;
}

function renderDecisionDetails(approval) {
  const decision = approval.decision;
  const wrap = el("div", { class: "mt-2" });
  if (isObj(decision)) {
    const kind = decision.kind || "decided";
    wrap.append(el("div", { class: "small-note", text: `Decision: ${formatState(kind)}` }));
    if (decision.reason) wrap.append(el("div", { class: "small-note", text: `Reason: ${decision.reason}` }));
    if (decision.arguments !== undefined && kind === "modify_approve") {
      wrap.append(el("pre", { class: "code mt-2", text: truncate(formatJson(decision.arguments), 2000) }));
    }
  }
  if (approval.decided_at) {
    wrap.append(
      el("div", {
        class: "small-note",
        text: `Decided ${formatRelativeTime(approval.decided_at)}${approval.decided_by ? ` by ${approval.decided_by}` : ""}`,
      }),
    );
  }
  if (approval.second_confirmed) wrap.append(el("div", { class: "small-note ok", text: "Second confirmation recorded." }));
  return wrap;
}

/* ------------------------------------------------------------ receipts */

function receiptTotals(receipt) {
  const actions = Array.isArray(receipt?.actions) ? receipt.actions : [];
  return actions.reduce(
    (totals, action) => {
      totals.cost += Number(action.cost_micros) || 0;
      totals.duration += Number(action.duration_ms) || 0;
      totals.count += 1;
      if (action.reversible && !action.compensated) totals.reversible += 1;
      return totals;
    },
    { cost: 0, duration: 0, count: 0, reversible: 0 },
  );
}

function receiptTask(receipt) {
  return state.tasks.find((task) => task.id === receipt?.task_id) || null;
}

function renderReceiptSummaryCard(receipt, task) {
  const totals = receiptTotals(receipt);
  return el(
    "div",
    { class: "card" },
    el(
      "div",
      { class: "card-head" },
      el("div", {}, el("div", { class: "card-title", text: "Receipt" }), el("div", { class: "card-sub", text: receipt.id })),
      el("span", { class: "spacer" }),
      stateBadge(receipt.state),
    ),
    el(
      "div",
      { class: "chips mt-2" },
      chip("actions", String(totals.count)),
      chip("cost", formatCost(totals.cost)),
      chip("duration", formatDuration(totals.duration)),
    ),
    renderUndoStrip(receipt, task?.id || receipt.task_id),
    el(
      "div",
      { class: "card-actions mt-2" },
      el("a", {
        class: "btn btn-sm",
        href: receiptHref(receipt.task_id),
        text: "Open receipt",
      }),
    ),
  );
}

function renderUndoStrip(receipt, taskId, options = {}) {
  if (!receipt) return null;
  const stateValue = String(receipt.state || "");
  const expires = receipt.undo_expires_at;
  const urgency = countdownUrgency(expires);
  const totals = receiptTotals(receipt);
  if (stateValue === "failed") {
    return el(
      "div",
      { class: "failure-box" },
      el("strong", { text: "Undo failed." }),
      el("div", {
        class: "mt-2",
        text: "Some changes may remain. Repair them manually using the affected paths in the receipt, then re-run or verify the task.",
      }),
    );
  }
  if (stateValue !== "available" || !expires) {
    return el("div", { class: "small-note mt-2", text: `Undo ${formatState(stateValue || "not_reversible")}` });
  }
  if (urgency.expired) {
    return el("div", { class: "small-note mt-2", text: `Undo window expired ${formatRelativeTime(expires)}.` });
  }
  const undoButton = button(
    options.actionIndex === undefined
      ? `Undo ${totals.reversible > 0 ? `${totals.reversible} reversible action${totals.reversible === 1 ? "" : "s"}` : "receipt"}`
      : "Undo this action",
    async (event) => {
      const btn = event.currentTarget;
      const confirmed = await confirmDialog({
        title: options.actionIndex === undefined ? "Undo reversible actions?" : "Undo this action?",
        body: "The daemon will run the recorded compensators. This is recorded in the audit log.",
        confirmLabel: "Undo",
        danger: true,
      });
      if (!confirmed) return;
      await performUndo(taskId, options.actionIndex, btn);
    },
    { size: "sm", variant: "danger", disabled: totals.reversible === 0 },
  );
  return el(
    "div",
    { class: "undo-strip" },
    undoRing(expires, receipt.created_at),
    el(
      "div",
      { class: "stack" },
      el(
        "div",
        { class: "ttl", dataset: { expires } },
        el("span", { text: "Undo window " }),
        el("span", { class: "ttl-text", text: urgency.text }),
      ),
      el("div", { class: "small-note", text: `${totals.reversible} reversible action${totals.reversible === 1 ? "" : "s"} remaining` }),
    ),
    el("span", { class: "spacer" }),
    undoButton,
  );
}

function undoRing(expiresAt, startAt) {
  const svgNs = "http://www.w3.org/2000/svg";
  const radius = 10;
  const circumference = 2 * Math.PI * radius;
  const start = Date.parse(startAt || "") || Date.now();
  const end = Date.parse(expiresAt || "") || Date.now();
  const total = Math.max(1, end - start);
  const remaining = Math.max(0, end - Date.now());
  const fraction = Math.max(0, Math.min(1, remaining / total));
  const svg = document.createElementNS(svgNs, "svg");
  svg.setAttribute("class", "undo-ring");
  svg.setAttribute("viewBox", "0 0 26 26");
  svg.setAttribute("aria-hidden", "true");
  svg.dataset.expires = expiresAt || "";
  svg.dataset.start = startAt || "";
  const track = document.createElementNS(svgNs, "circle");
  track.setAttribute("class", "ring-track");
  track.setAttribute("cx", "13");
  track.setAttribute("cy", "13");
  track.setAttribute("r", String(radius));
  const value = document.createElementNS(svgNs, "circle");
  value.setAttribute("class", "ring-value");
  value.setAttribute("cx", "13");
  value.setAttribute("cy", "13");
  value.setAttribute("r", String(radius));
  value.setAttribute("stroke-dasharray", String(circumference));
  value.setAttribute("stroke-dashoffset", String(circumference * (1 - fraction)));
  svg.append(track, value);
  return svg;
}

async function performUndo(taskId, actionIndex, btn) {
  setBusy(btn, true);
  try {
    const params = { task_id: taskId };
    if (actionIndex !== undefined && actionIndex !== null) params.action_index = actionIndex;
    const result = await client.rpc("receipt.undo", params);
    if (result?.receipt) {
      state.receiptsByTask[taskId] = result.receipt;
      if (state.receiptDetail?.receipt?.task_id === taskId) state.receiptDetail.receipt = result.receipt;
      if (state.taskDetail?.receipt?.task_id === taskId) state.taskDetail.receipt = result.receipt;
    }
    const failures = Array.isArray(result?.failures) ? result.failures : [];
    state.undoFailures[taskId] = failures;
    state.actionNotice = failures.length
      ? `Undid ${result?.undone || 0} action(s); ${failures.length} failed. Review the receipt failure details.`
      : `Undid ${result?.undone || 0} action${result?.undone === 1 ? "" : "s"}.`;
    state.actionError = null;
    announce(state.actionNotice);
    renderAll({ force: true });
  } catch (error) {
    setBusy(btn, false);
    reportError(error);
  }
}

function renderReceiptsScreen() {
  const nodes = [
    screenHead("Audit", "Receipts", "Goal, actions, cost and the undo window for completed work.", []),
  ];
  nodes.push(...screenAlerts());
  nodes.push(renderReceiptLookup());
  if (loadingOrError(nodes, Object.keys(state.receiptsByTask).length > 0)) return nodes;

  const receipts = Object.values(state.receiptsByTask).filter(isObj);
  receipts.sort((a, b) => (Date.parse(b.created_at || "") || 0) - (Date.parse(a.created_at || "") || 0));
  if (!receipts.length) {
    nodes.push(
      emptyBlock(
        "No receipts in the recent window",
        "Receipts appear here after a task performs an action. Tasks without receipts are not listed; open a receipt directly by task id above.",
      ),
    );
    return nodes;
  }
  nodes.push(
    el(
      "div",
      { class: "statelist", role: "list" },
      receipts.map((receipt) => {
        const task = receiptTask(receipt);
        const totals = receiptTotals(receipt);
        return el(
          "article",
          { class: "receipt-card", role: "listitem" },
          el(
            "div",
            { class: "card-head" },
            el(
              "div",
              {},
              el(
                "div",
                { class: "card-title" },
                el("a", { href: receiptHref(receipt.task_id), text: task?.title || receipt.task_id }),
              ),
              el("div", { class: "card-sub", text: `${receipt.id} · ${task?.mandate?.source || "unknown source"}` }),
            ),
            el("span", { class: "spacer" }),
            stateBadge(receipt.state),
          ),
          el(
            "div",
            { class: "chips mt-2" },
            chip("actions", String(totals.count)),
            chip("cost", formatCost(totals.cost)),
            chip("duration", formatDuration(totals.duration)),
            chip("created", formatRelativeTime(receipt.created_at)),
          ),
          renderUndoStrip(receipt, receipt.task_id),
          (state.undoFailures[receipt.task_id] || []).length
            ? el(
                "div",
                { class: "failure-box", role: "alert" },
                el("strong", { text: "Undo reported failures" }),
                el(
                  "ul",
                  { class: "mt-2" },
                  state.undoFailures[receipt.task_id].map((message) => el("li", { text: message })),
                ),
                el("div", {
                  class: "manual-repair",
                  text: "Open the receipt for affected paths, repair manually, then verify. Failures are not retried silently.",
                }),
              )
            : null,
        );
      }),
    ),
  );
  return nodes;
}

function renderReceiptLookup() {
  const input = inputField({
    placeholder: "task_01J8…",
    name: "task_id",
    spellcheck: "false",
  });
  const error = el("div", { class: "field-error", role: "alert" });
  const inputWrap = field("Open receipt by task id", input);
  inputWrap.classList.add("grow");
  const form = el(
    "form",
    { class: "search-row card card--flat" },
    inputWrap,
    button("Open", null, { type: "submit", size: "sm" }),
    error,
  );
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const value = input.value.trim();
    if (!value) {
      error.textContent = "Enter a task id.";
      return;
    }
    navigate(receiptHref(value));
  });
  return form;
}

function renderReceiptScreen(taskId) {
  const nodes = [
    screenHead("Receipt", "Receipt", taskId, [
      el("a", { class: "btn btn-ghost btn-sm", href: "#/receipts", text: "Back to receipts" }),
    ]),
  ];
  nodes.push(...screenAlerts());
  const detail = state.receiptDetail && state.receiptDetail.taskId === taskId ? state.receiptDetail : null;
  if (loadingOrError(nodes, Boolean(detail))) return nodes;
  if (!detail) {
    nodes.push(emptyBlock("Receipt not loaded", "Reload the receipt or open it by task id."));
    return nodes;
  }
  const receipt = detail.receipt;
  if (!receipt) {
    nodes.push(
      emptyBlock(
        "No receipt for this task",
        "The task has not completed an action yet, or the receipt was not created.",
        detail.task?.task ? [el("a", { class: "btn btn-sm", href: taskHref(detail.task.task.id), text: "Open task" })] : [],
      ),
    );
    return nodes;
  }
  const taskRecord = detail.task?.task || receiptTask(receipt);
  const totals = receiptTotals(receipt);
  const actions = Array.isArray(receipt.actions) ? receipt.actions : [];
  const failures = state.undoFailures[taskId] || [];

  nodes.push(
    el(
      "div",
      { class: "card" },
      el(
        "div",
        { class: "card-head" },
        el(
          "div",
          {},
          el("div", { class: "card-title", text: taskRecord?.mandate?.goal || taskRecord?.title || taskId }),
          el("div", { class: "card-sub", text: receipt.id }),
        ),
        el("span", { class: "spacer" }),
        stateBadge(receipt.state),
      ),
      el(
        "div",
        { class: "chips mt-2" },
        chip("source", taskRecord?.mandate?.source || "unknown"),
        chip("created", formatTimestamp(receipt.created_at)),
        chip("actions", String(totals.count)),
        chip("cost", formatCost(totals.cost)),
        chip("duration", formatDuration(totals.duration)),
      ),
      renderUndoStrip(receipt, taskId),
    ),
  );

  if (failures.length) {
    nodes.push(
      el(
        "div",
        { class: "failure-box", role: "alert" },
        el("strong", { text: "Undo reported failures" }),
        el("ul", { class: "mt-2" }, failures.map((message) => el("li", { text: message }))),
        el("div", {
          class: "manual-repair",
          text: "Manual repair required: inspect the affected paths or external objects above, fix them by hand, then verify the task result. Nothing was silently retried.",
        }),
      ),
    );
  }
  if (receipt.state === "failed") {
    nodes.push(
      el(
        "div",
        { class: "failure-box", role: "alert" },
        el("strong", { text: "Receipt state: failed." }),
        el("div", {
          class: "mt-2",
          text: "One or more compensators failed. Manual repair is required; review each action result and affected object below.",
        }),
      ),
    );
  }

  const steps = el("section", { class: "mt-4" });
  steps.append(el("h2", { class: "section-title", text: "Steps and tool calls" }));
  if (!actions.length) {
    steps.append(el("div", { class: "small-note", text: "No recorded actions." }));
  } else {
    const list = el("ol", { class: "receipt-actions-list", role: "list" });
    actions.forEach((action, index) => {
      const item = el("li", { class: "receipt-action", role: "listitem" });
      const main = el("div", {});
      main.append(
        el(
          "div",
          { class: "row" },
          el("span", { class: "action-tool", text: `${index + 1}. ${action.tool || "tool"}` }),
          action.reversible ? badge("reversible", "badge-ok") : badge("not reversible", "mono"),
          action.compensated ? badge("compensated", "mono") : null,
        ),
        el("div", { class: "action-summary", text: action.summary || "—" }),
        action.affected ? el("div", { class: "action-impact", text: `affected: ${action.affected}` }) : null,
        el(
          "div",
          { class: "action-impact" },
          `cost ${formatCost(action.cost_micros)} · ${formatDuration(action.duration_ms)} · ${formatTimestamp(action.at)}`,
        ),
      );
      if (action.preview) {
        main.append(
          el(
            "details",
            { class: "tool-card" },
            el("summary", {}, el("span", { class: "tool-name", text: "Preview / arguments digest" })),
            el(
              "div",
              { class: "tool-body" },
              el("pre", { class: "code", text: action.preview }),
              el("div", { class: "small-note mt-2", text: `digest ${action.arguments_digest || "—"}` }),
            ),
          ),
        );
      }
      if (action.result) {
        main.append(el("div", { class: "action-impact", text: `result: ${truncate(action.result, 320)}` }));
      }
      item.append(main);
      if (receipt.state === "available" && action.reversible && !action.compensated) {
        item.append(
          renderUndoStrip(receipt, taskId, { actionIndex: index, compact: true }),
        );
      }
      list.append(item);
    });
    steps.append(list);
  }
  nodes.push(steps);

  const changes = actions.filter((action) => action.affected);
  const changesSection = el("section", { class: "mt-4" });
  changesSection.append(el("h2", { class: "section-title", text: "File / object changes" }));
  if (!changes.length) {
    changesSection.append(el("div", { class: "small-note", text: "No affected files or objects were recorded." }));
  } else {
    changesSection.append(
      el(
        "ul",
        { class: "receipt-actions-list", role: "list" },
        changes.map((action) =>
          el(
            "li",
            { class: "receipt-action", role: "listitem" },
            el("div", {}, el("div", { class: "action-tool", text: action.tool }), el("div", { class: "action-impact", text: action.affected })),
            action.reversible ? badge("reversible", "badge-ok") : badge("manual", "mono"),
          ),
        ),
      ),
    );
  }
  nodes.push(changesSection);

  const approvals = Array.isArray(detail.task?.approvals)
    ? detail.task.approvals
    : state.approvals.filter((item) => item.task_id === taskId);
  const approvalsSection = el("section", { class: "mt-4" });
  approvalsSection.append(el("h2", { class: "section-title", text: "Approvals" }));
  if (!approvals.length) {
    approvalsSection.append(el("div", { class: "small-note", text: "No approvals recorded for this task." }));
  } else {
    approvalsSection.append(
      el(
        "div",
        { class: "statelist" },
        approvals.map((approval) =>
          el(
            "div",
            { class: "card card--flat" },
            el(
              "div",
              { class: "row" },
              riskBadge(approval.risk),
              stateBadge(approval.state),
              el("span", { class: "card-title", text: approval.action?.summary || approval.action?.tool || approval.id }),
            ),
            approval.decision ? renderDecisionDetails(approval) : null,
          ),
        ),
      ),
    );
  }
  nodes.push(approvalsSection);

  const costSection = el("section", { class: "mt-4" });
  costSection.append(el("h2", { class: "section-title", text: "Cost and duration" }));
  costSection.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Total cost", formatCost(totals.cost)),
      kv("Total duration", formatDuration(totals.duration)),
      kv("Approvals", String(approvals.length)),
      kv("Receipt state", formatState(receipt.state)),
    ),
  );
  nodes.push(costSection);

  return nodes;
}

/* ------------------------------------------------------- context packs */

function contextPackHref(id) {
  return `#/context-packs/${encodeURIComponent(id)}`;
}

function contextPackLabel(pack) {
  return pack?.name || pack?.id || "Untitled pack";
}

function contextPackCountsText(pack) {
  const counts = contextPackSourceCounts(pack);
  if (counts.total === 0) return "No sources";
  const parts = [];
  if (counts.file) parts.push(`${counts.file} file${counts.file === 1 ? "" : "s"}`);
  if (counts.folder) parts.push(`${counts.folder} folder${counts.folder === 1 ? "" : "s"}`);
  if (counts.url) parts.push(`${counts.url} URL${counts.url === 1 ? "" : "s"}`);
  return parts.join(" · ");
}

function renderContextPacksScreen() {
  const nodes = [
    screenHead("Context", "Context Packs", "Workspace sources injected into runs and cited in reports.", [
      button(
        "New pack",
        () => {
          const panel = dom.screen.querySelector("#context-pack-create");
          if (panel) {
            panel.open = true;
            panel.querySelector("input")?.focus();
          }
        },
        { variant: "primary" },
      ),
    ]),
  ];
  nodes.push(...screenAlerts());
  nodes.push(renderContextPackCreatePanel());
  if (loadingOrError(nodes, state.contextPacks.length > 0)) return nodes;
  if (state.contextPacksError) {
    nodes.push(errorBlock({ message: state.contextPacksError }, () => loadRoute({ quiet: true })));
    return nodes;
  }
  if (!state.contextPacks.length) {
    nodes.push(
      emptyBlock(
        "No context packs",
        "Create a pack of workspace files, folders or public URLs to ground runs and reports.",
        state.isLocal
          ? [
              button(
                "Create a pack",
                () => {
                  const panel = dom.screen.querySelector("#context-pack-create");
                  if (panel) {
                    panel.open = true;
                    panel.querySelector("input")?.focus();
                  }
                },
                { variant: "primary" },
              ),
            ]
          : [],
      ),
    );
    return nodes;
  }
  nodes.push(
    el(
      "div",
      { class: "pack-list", role: "list" },
      state.contextPacks.map((pack) => renderContextPackCard(pack)),
    ),
  );
  return nodes;
}

function renderContextPackCard(pack) {
  const counts = contextPackSourceCounts(pack);
  const sourcePreview = Array.isArray(pack.sources) ? pack.sources.slice(0, 3) : [];
  return el(
    "div",
    { role: "listitem" },
    el(
      "a",
      { class: "pack-card", href: contextPackHref(pack.id) },
      el(
        "div",
        { class: "pack-card-top" },
        el("span", { class: "pack-title", text: contextPackLabel(pack) }),
        stateBadge(pack.state),
      ),
      el("div", { class: "pack-id mono", text: pack.id }),
      el(
        "div",
        { class: "pack-meta" },
        badge(contextPackCountsText(pack), "mono"),
        pack.task_id ? el("span", { class: "chip", text: "attached to task" }) : null,
        el("span", { class: "chip", text: formatRelativeTime(pack.created_at) }),
      ),
      sourcePreview.length
        ? el(
            "div",
            { class: "chips mt-2" },
            sourcePreview.map((source) =>
              el("span", {
                class: "chip",
                text: `${normalizeContextSourceKind(source.kind)}: ${source.label || source.uri}`,
              }),
            ),
            counts.total > sourcePreview.length
              ? el("span", { class: "chip", text: `+${counts.total - sourcePreview.length} more` })
              : null,
          )
        : el("div", { class: "small-note mt-2", text: "Empty pack — add sources to make it useful." }),
    ),
  );
}

function renderContextPackCreatePanel() {
  const error = el("div", { class: "field-error", role: "alert" });
  const createPanel = el("details", { class: "card create-panel", id: "context-pack-create" });
  createPanel.append(el("summary", { class: "create-summary", text: "Create context pack" }));
  if (!state.isLocal) {
    createPanel.append(
      el(
        "div",
        { class: "card-body" },
        el("div", { class: "row" }, el("span", { text: "Creating context packs is local-only." }), localOnlyTag()),
        el("div", {
          class: "small-note mt-2",
          text: "You can list and inspect packs from this remote session. Create, edit and delete from the local desktop console.",
        }),
      ),
    );
    return createPanel;
  }
  const name = inputField({ placeholder: "Release research", required: true, name: "pack_name" });
  const editor = renderSourceEditor([]);
  const submit = button("Create pack", null, { type: "submit", variant: "primary", size: "sm" });
  const form = el(
    "form",
    { class: "form-grid", novalidate: true },
    el("div", { class: "span-all" }, field("Name", name)),
    el("div", { class: "span-all" }, editor.node),
    el("div", { class: "form-actions span-all" }, submit, error),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    error.textContent = "";
    const nameValue = name.value.trim();
    if (!nameValue) {
      error.textContent = "Name is required.";
      name.focus();
      return;
    }
    const parsed = parseContextSourceRows(collectSourceRows(editor.rows));
    if (!parsed.ok) {
      error.textContent = parsed.errors.join(" ");
      return;
    }
    if (!parsed.sources.length) {
      error.textContent = "Add at least one source.";
      editor.rows.querySelector("input")?.focus();
      return;
    }
    setBusy(submit, true);
    try {
      const result = await client.rpc("context_pack.create", {
        workspace_id: state.workspaceId || undefined,
        name: nameValue,
        sources: parsed.sources,
      });
      const pack = result?.context_pack;
      if (pack) {
        state.contextPacks = [pack, ...state.contextPacks.filter((item) => item.id !== pack.id)];
        state.contextPackDetail = pack;
        setNotice("Context pack created.");
        navigate(contextPackHref(pack.id));
      } else {
        setBusy(submit, false);
        await loadRoute({ quiet: true });
      }
    } catch (err) {
      setBusy(submit, false);
      const info = extractInfo(err);
      if (info.authRequired) return;
      error.textContent = info.message;
      if (info.localOnly) {
        state.localOnlyNotice = "Creating context packs is available only from the local desktop console.";
        renderAll({ force: true });
      }
    }
  });
  createPanel.append(el("div", { class: "card-body" }, form));
  return createPanel;
}

function renderContextPackScreen(packId) {
  const nodes = [];
  const cached = state.contextPackDetail?.id === packId ? state.contextPackDetail : null;
  const pack = cached || state.contextPacks.find((item) => item.id === packId) || null;
  nodes.push(
    screenHead("Context pack", contextPackLabel(pack || { id: packId }), pack ? `Pack ${pack.id}` : "Loading pack", [
      el("a", { class: "btn btn-ghost btn-sm", href: "#/context-packs", text: "Back to packs" }),
    ]),
  );
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, Boolean(pack))) return nodes;
  if (!cached && state.loading) {
    nodes.push(loadingBlock("Loading context pack"));
    return nodes;
  }
  if (!pack) {
    nodes.push(emptyBlock("Context pack not found", "It may have been deleted, or the id is incorrect."));
    return nodes;
  }

  const counts = contextPackSourceCounts(pack);
  const actions = el("div", { class: "card-actions" });
  actions.append(
    el("a", {
      class: "btn btn-sm",
      href: `#/tasks?context_pack=${encodeURIComponent(pack.id)}`,
      text: "Create task with this pack",
    }),
  );
  if (state.isLocal) {
    actions.append(
      button(
        "Delete pack",
        () => deleteContextPack(pack),
        { size: "sm", variant: "danger" },
      ),
    );
  } else {
    actions.append(localOnlyTag());
  }
  actions.append(
    button("Archive", () => {}, {
      size: "sm",
      disabled: true,
      title: "This daemon build has no context_pack.archive RPC",
    }),
  );

  nodes.push(
    el(
      "section",
      { class: "card" },
      el(
        "div",
        { class: "card-head" },
        el(
          "div",
          {},
          el("div", { class: "card-title", text: contextPackLabel(pack) }),
          el("div", { class: "card-sub mono", text: pack.id }),
        ),
        el("span", { class: "spacer" }),
        stateBadge(pack.state),
      ),
      el(
        "div",
        { class: "pack-meta mt-2" },
        chip("sources", String(counts.total)),
        chip("created", formatTimestamp(pack.created_at)),
        pack.task_id
          ? el("a", { class: "chip", href: taskHref(pack.task_id), text: `task ${pack.task_id}` })
          : null,
      ),
      actions,
      el("div", {
        class: "small-note mt-2",
        text: "Archive is unavailable until the daemon exposes context_pack.archive; delete removes the pack permanently.",
      }),
    ),
  );

  nodes.push(renderContextPackSources(pack));
  if (state.isLocal) nodes.push(renderContextPackUpdatePanel(pack));
  else {
    nodes.push(
      el(
        "section",
        { class: "card mt-3" },
        el("h2", { class: "section-title", text: "Update sources" }),
        el("div", { class: "row mt-2" }, el("span", { text: "Editing packs is local-only." }), localOnlyTag()),
      ),
    );
  }
  return nodes;
}

function renderContextPackSources(pack) {
  const sources = Array.isArray(pack.sources) ? pack.sources : [];
  return el(
    "section",
    { class: "card mt-3" },
    el("h2", { class: "section-title", text: `Sources · ${sources.length}` }),
    sources.length
      ? el(
          "div",
          { class: "statelist" },
          sources.map((source) =>
            el(
              "div",
              { class: "row source-item" },
              badge(normalizeContextSourceKind(source.kind), "mono"),
              el("span", { class: "mono source-uri", text: source.uri }),
              source.label ? chip("label", source.label) : null,
            ),
          ),
        )
      : el("div", { class: "small-note", text: "No sources in this pack." }),
  );
}

function renderContextPackUpdatePanel(pack) {
  const error = el("div", { class: "field-error", role: "alert" });
  const editor = renderSourceEditor(Array.isArray(pack.sources) ? pack.sources : []);
  const submit = button("Save sources", null, { type: "submit", variant: "primary", size: "sm" });
  const form = el(
    "form",
    { class: "form-grid", novalidate: true },
    el("div", { class: "span-all" }, editor.node),
    el("div", { class: "form-actions span-all" }, submit, error),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    error.textContent = "";
    const parsed = parseContextSourceRows(collectSourceRows(editor.rows));
    if (!parsed.ok) {
      error.textContent = parsed.errors.join(" ");
      return;
    }
    setBusy(submit, true);
    try {
      const result = await client.rpc("context_pack.update", {
        context_pack_id: pack.id,
        sources: parsed.sources,
      });
      if (result?.context_pack) {
        state.contextPackDetail = result.context_pack;
        const index = state.contextPacks.findIndex((item) => item.id === result.context_pack.id);
        if (index >= 0) state.contextPacks[index] = result.context_pack;
        setNotice("Context pack sources updated.");
      } else {
        await loadRoute({ quiet: true });
      }
      renderAll({ force: true });
    } catch (err) {
      setBusy(submit, false);
      const info = extractInfo(err);
      if (info.authRequired) return;
      error.textContent = info.message;
      if (info.localOnly) {
        state.localOnlyNotice = "Updating context packs is available only from the local desktop console.";
        renderAll({ force: true });
      }
    }
  });
  return el(
    "section",
    { class: "card mt-3" },
    el("h2", { class: "section-title", text: "Update sources" }),
    el("div", { class: "small-note", text: "Replacing the list replaces every source on the pack. Paths are workspace-relative." }),
    form,
  );
}

async function deleteContextPack(pack) {
  const confirmed = await confirmDialog({
    title: "Delete this context pack?",
    body: `“${contextPackLabel(pack)}” and its source list will be removed. Tasks that used it keep their existing report citations.`,
    confirmLabel: "Delete pack",
    danger: true,
  });
  if (!confirmed) return;
  try {
    await client.rpc("context_pack.delete", { context_pack_id: pack.id });
    state.contextPacks = state.contextPacks.filter((item) => item.id !== pack.id);
    if (state.contextPackDetail?.id === pack.id) state.contextPackDetail = null;
    setNotice("Context pack deleted.");
    navigate("#/context-packs");
  } catch (error) {
    reportError(error);
  }
}

function renderSourceEditor(initialSources) {
  const sources = Array.isArray(initialSources) ? initialSources : [];
  const rows = el("div", { class: "source-rows" });
  const addRowButton = button("Add source", () => addRow({ kind: "file", uri: "", label: "" }), {
    size: "sm",
  });
  const node = el(
    "div",
    { class: "source-editor" },
    el("div", { class: "row" }, el("span", { class: "summary-label", text: "Sources" }), el("span", { class: "spacer" }), addRowButton),
    rows,
    el("div", {
      class: "field-hint",
      text: "Files and folders are workspace-relative; URLs must be public HTTP(S). Blank rows are ignored.",
    }),
  );

  function addRow(source) {
    const kind = el(
      "select",
      { class: "select source-kind", "aria-label": "Source kind" },
      ["file", "folder", "url"].map((value) =>
        el("option", { value, text: value, selected: normalizeContextSourceKind(source?.kind) === value }),
      ),
    );
    const uri = el("input", {
      class: "input source-uri",
      type: "text",
      value: source?.uri || "",
      placeholder: "docs/brief.md or https://example.com",
      "aria-label": "Source URI",
    });
    const label = el("input", {
      class: "input source-label",
      type: "text",
      value: source?.label || "",
      placeholder: "Label (optional)",
      "aria-label": "Source label",
    });
    const remove = button("Remove", () => row.remove(), {
      size: "sm",
      variant: "quiet",
      ariaLabel: "Remove source",
    });
    const row = el("div", { class: "source-row" }, kind, uri, label, remove);
    rows.append(row);
    return row;
  }

  if (sources.length) sources.forEach((source) => addRow(source));
  else addRow({ kind: "file", uri: "", label: "" });
  return { node, rows, addRow };
}

function collectSourceRows(rows) {
  if (!rows) return [];
  return Array.from(rows.querySelectorAll(".source-row")).map((row) => ({
    kind: row.querySelector(".source-kind")?.value,
    uri: row.querySelector(".source-uri")?.value,
    label: row.querySelector(".source-label")?.value,
  }));
}

/* -------------------------------------------------------------- memory */

const MEMORY_KINDS = ["fact", "preference", "decision", "constraint", "summary", "skill"];
const MEMORY_TIERS = ["episodic", "semantic", "core"];

function renderMemoryScreen() {
  const nodes = [
    screenHead("Knowledge", "Memory", "Facts, preferences and decisions the agent may use.", []),
  ];
  nodes.push(...screenAlerts());
  const filters = el(
    "div",
    { class: "memory-filters", role: "tablist", "aria-label": "Memory state" },
    [
      ["active", "Active"],
      ["candidate", "Candidates"],
      ["archived", "Archived"],
    ].map(([key, label]) =>
      el("button", {
        type: "button",
        class: `tab ${state.memoryFilter === key ? "is-active" : ""}`,
        role: "tab",
        "aria-selected": String(state.memoryFilter === key),
        text: label,
        onClick: () => {
          state.memoryFilter = key;
          loadRoute({ quiet: true });
        },
      }),
    ),
  );
  nodes.push(filters);

  const searchInput = inputField({
    placeholder: "Search memory…",
    ariaLabel: "Search memory",
    value: state.memoryQueryDraft || state.memoryQuery,
    name: "memory_query",
    onInput: (event) => {
      state.memoryQueryDraft = event.currentTarget.value;
    },
  });
  const searchForm = el(
    "form",
    { class: "search-row" },
    searchInput,
    button("Search", null, { type: "submit", size: "sm", variant: "primary" }),
    state.memoryQuery
      ? button(
          "Clear",
          () => {
            state.memoryQuery = "";
            state.memoryQueryDraft = "";
            loadRoute({ quiet: true });
          },
          { size: "sm", variant: "quiet" },
        )
      : null,
  );
  searchForm.addEventListener("submit", (event) => {
    event.preventDefault();
    state.memoryQuery = searchInput.value.trim();
    state.memoryQueryDraft = searchInput.value;
    loadRoute({ quiet: true });
  });
  nodes.push(searchForm);

  nodes.push(renderMemoryCreatePanel());
  if (loadingOrError(nodes, state.memories.length > 0)) return nodes;
  if (!state.memories.length) {
    nodes.push(
      emptyBlock(
        state.memoryQuery ? "No matching memories" : `No ${state.memoryFilter} memories`,
        state.memoryQuery
          ? "Try a different query or switch the state filter."
          : "Create a memory here, or let the agent propose candidates.",
      ),
    );
    return nodes;
  }
  nodes.push(el("div", { class: "statelist", role: "list" }, state.memories.map(renderMemoryCard)));
  return nodes;
}

function renderMemoryCreatePanel() {
  const error = el("div", { class: "field-error", role: "alert" });
  const title = inputField({ placeholder: "Deployment target", required: true, name: "title" });
  const content = textareaField({ placeholder: "Use the staging cluster for all pre-release checks.", rows: 3, required: true, name: "content" });
  const kind = el(
    "select",
    { class: "select", name: "kind" },
    MEMORY_KINDS.map((value) => el("option", { value, text: formatState(value), selected: value === "fact" })),
  );
  const tier = el(
    "select",
    { class: "select", name: "tier" },
    MEMORY_TIERS.map((value) => el("option", { value, text: formatState(value), selected: value === "semantic" })),
  );
  const pinned = el("input", { type: "checkbox", name: "pinned" });
  const submit = button("Save memory", null, { type: "submit", variant: "primary", size: "sm" });
  const form = el(
    "form",
    { class: "form-grid" },
    el("div", { class: "span-all" }, field("Title", title)),
    el("div", { class: "span-all" }, field("Content", content)),
    field("Kind", kind),
    field("Tier", tier),
    el("div", { class: "span-all" }, el("label", { class: "checkbox" }, pinned, el("span", { text: "Pin to core context" }))),
    el("div", { class: "form-actions span-all" }, submit, error),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    error.textContent = "";
    const titleValue = title.value.trim();
    const contentValue = content.value.trim();
    if (!titleValue || !contentValue) {
      error.textContent = "Title and content are required.";
      return;
    }
    setBusy(submit, true);
    try {
      const result = await client.rpc("memory.create", {
        workspace_id: state.workspaceId || undefined,
        title: titleValue,
        content: contentValue,
        kind: kind.value,
        tier: tier.value,
        pinned: pinned.checked,
      });
      if (result?.memory) {
        const index = state.memories.findIndex((item) => item.id === result.memory.id);
        if (index >= 0) state.memories[index] = result.memory;
        else state.memories.unshift(result.memory);
      }
      setNotice("Memory created.");
      await loadRoute({ quiet: true });
    } catch (err) {
      setBusy(submit, false);
      const info = extractInfo(err);
      if (info.authRequired) return;
      error.textContent = info.message;
    }
  });
  return el(
    "details",
    { class: "card create-panel mt-3" },
    el("summary", { class: "create-summary", text: "Create memory" }),
    el("div", { class: "card-body" }, form),
  );
}

function renderMemoryCard(memory) {
  const card = el("article", {
    class: `card memory-card ${memory.pinned ? "is-pinned" : ""}`,
    role: "listitem",
  });
  card.append(
    el(
      "div",
      { class: "card-head" },
      el(
        "div",
        {},
        el("div", { class: "card-title", text: memory.title || memory.id }),
        el("div", { class: "card-sub", text: memory.id }),
      ),
      el("span", { class: "spacer" }),
      memory.pinned ? badge("pinned", "badge-pinned") : null,
      stateBadge(memory.state),
    ),
  );
  card.append(el("div", { class: "memory-content", text: memory.content || "" }));
  card.append(
    el(
      "div",
      { class: "memory-meta" },
      badge(formatState(memory.tier), "mono"),
      badge(formatState(memory.kind), "mono"),
      chip("scope", memory.scope || "workspace"),
      chip("confidence", Number.isFinite(Number(memory.confidence)) ? Number(memory.confidence).toFixed(2) : "—"),
      memory.source ? chip("source", memory.source) : null,
      memory.source_ref ? chip("source ref", memory.source_ref) : null,
      chip("updated", formatRelativeTime(memory.updated_at)),
    ),
  );

  const actions = el("div", { class: "card-actions mt-3" });
  actions.append(
    button(
      memory.pinned ? "Unpin" : "Pin",
      async (event) => {
        const btn = event.currentTarget;
        setBusy(btn, true);
        try {
          const result = await client.rpc("memory.update", {
            memory_id: memory.id,
            pinned: !memory.pinned,
          });
          if (isQueuedResult(result)) {
            setBusy(btn, false);
            queuedNotice("Memory change");
            renderAll({ force: true });
            return;
          }
          if (result?.memory) replaceMemory(result.memory);
          setNotice(result?.memory?.pinned ? "Memory pinned." : "Memory unpinned.");
          renderAll({ force: true });
        } catch (error) {
          setBusy(btn, false);
          reportError(error);
        }
      },
      { size: "sm", variant: "ghost" },
    ),
  );
  actions.append(button("Versions", () => openMemoryVersions(memory), { size: "sm", variant: "ghost" }));
  if (memory.state === "active" || memory.state === "candidate") {
    actions.append(
      button("Conflicts", () => openMemoryConflicts(memory), {
        size: "sm",
        variant: "ghost",
        title: "Inspect active or candidate memories that conflict with this one",
      }),
    );
  }
  if (memory.state === "candidate") {
    actions.append(
      memoryReviewButton(memory, true, card),
      memoryReviewButton(memory, false, card),
      memoryStateButton(memory, "active", "Activate"),
      memoryStateButton(memory, "archived", "Archive"),
    );
  } else if (memory.state === "archived") {
    actions.append(memoryStateButton(memory, "active", "Restore"));
  } else {
    actions.append(memoryStateButton(memory, "archived", "Archive"));
  }
  if (
    (memory.state === "active" || memory.state === "candidate") &&
    String(memory.tier || "") !== "core"
  ) {
    actions.append(memoryPromoteButton(memory, card));
  }
  actions.append(
    button(
      "Delete",
      async () => {
        const confirmed = await confirmDialog({
          title: "Permanently delete this memory?",
          body: `“${memory.title || memory.id}” will be removed from future recall. This cannot be undone.`,
          confirmLabel: "Delete permanently",
          danger: true,
          requireCheckbox: "I understand this is a hard delete and cannot be undone.",
        });
        if (!confirmed) return;
        try {
          await client.rpc("memory.delete", { memory_id: memory.id, hard: true });
          state.memories = state.memories.filter((item) => item.id !== memory.id);
          setNotice("Memory deleted.");
          renderAll({ force: true });
        } catch (error) {
          reportError(error);
        }
      },
      { size: "sm", variant: "danger" },
    ),
  );
  card.append(actions);
  return card;
}

function replaceMemory(memory) {
  const index = state.memories.findIndex((item) => item.id === memory.id);
  if (index >= 0) state.memories[index] = memory;
  else state.memories.push(memory);
}

function memoryStateButton(memory, nextState, label) {
  return button(
    label,
    async (event) => {
      const btn = event.currentTarget;
      setBusy(btn, true);
      try {
        const result = await client.rpc("memory.update", {
          memory_id: memory.id,
          state: nextState,
        });
        if (isQueuedResult(result)) {
          setBusy(btn, false);
          queuedNotice("Memory change");
          renderAll({ force: true });
          return;
        }
        if (result?.memory) replaceMemory(result.memory);
        setNotice(`Memory ${formatState(nextState).toLowerCase()}.`);
        await loadRoute({ quiet: true });
      } catch (error) {
        setBusy(btn, false);
        reportError(error);
      }
    },
    { size: "sm" },
  );
}

function memoryReviewButton(memory, approve, card) {
  return button(
    approve ? "Approve" : "Reject",
    async (event) => {
      const btn = event.currentTarget;
      setBusy(btn, true);
      try {
        const result = await client.rpc("memory.review", {
          memory_id: memory.id,
          approve,
        });
        if (result?.memory) replaceMemory(result.memory);
        setNotice(approve ? "Candidate approved." : "Candidate rejected and archived.");
        await loadRoute({ quiet: true });
      } catch (error) {
        setBusy(btn, false);
        const info = extractInfo(error);
        if (info.authRequired) return;
        showCardError(card, info.message);
        if (info.localOnly) {
          state.localOnlyNotice = "Candidate review is available only from the local desktop console.";
          renderAll({ force: true });
        }
      }
    },
    {
      size: "sm",
      variant: approve ? "primary" : "danger",
      disabled: !state.isLocal,
      title: state.isLocal ? undefined : "Candidate review is local-only",
    },
  );
}

function memoryPromoteButton(memory, card) {
  return button(
    "Promote to core",
    async (event) => {
      const btn = event.currentTarget;
      if (!memory.source_ref || !String(memory.source_ref).trim()) {
        showCardError(card, "Promote requires a source reference (source_ref) on this memory.");
        return;
      }
      const confirmed = await confirmDialog({
        title: "Promote this memory to core?",
        body: `“${memory.title || memory.id}” will be pinned and injected as trusted core context. Source: ${memory.source_ref}`,
        confirmLabel: "Promote to core",
      });
      if (!confirmed) return;
      setBusy(btn, true);
      try {
        const result = await client.rpc("memory.promote", { memory_id: memory.id });
        if (result?.memory) replaceMemory(result.memory);
        setNotice("Memory promoted to core.");
        await loadRoute({ quiet: true });
      } catch (error) {
        setBusy(btn, false);
        const info = extractInfo(error);
        if (info.authRequired) return;
        showCardError(card, info.message);
        if (info.localOnly) {
          state.localOnlyNotice = "Promotion to core is available only from the local desktop console.";
          renderAll({ force: true });
        }
      }
    },
    {
      size: "sm",
      disabled: !state.isLocal,
      title: state.isLocal
        ? "Requires source_ref; pins the memory and marks it core"
        : "Promotion to core is local-only",
    },
  );
}

function openMemoryVersions(memory) {
  const dialog = openModal({
    title: "Version history",
    subtitle: memory.title || memory.id,
    wide: true,
    body: loadingBlock("Loading versions"),
    foot: [button("Close", () => closeModal(), { variant: "quiet" })],
  });
  const token = dialog.token;

  async function load() {
    replaceModalBody(loadingBlock("Loading versions"));
    try {
      const result = await client.rpc("memory.versions", { memory_id: memory.id, limit: 100 });
      if (token !== modalToken) return;
      const versions = Array.isArray(result?.versions) ? result.versions : [];
      if (!versions.length) {
        replaceModalBody(emptyBlock("No versions", "This memory has no recorded history yet."));
        return;
      }
      replaceModalBody(
        el(
          "div",
          { class: "version-list", role: "list" },
          versions.map((version) => renderMemoryVersionRow(memory, version)),
        ),
      );
    } catch (error) {
      if (token !== modalToken) return;
      const info = extractInfo(error);
      if (info.authRequired) {
        closeModal();
        handleAuthLost(info);
        return;
      }
      replaceModalBody(errorBlock(info, load));
    }
  }

  load();
}

function openMemoryConflicts(memory) {
  const dialog = openModal({
    title: "Conflicts",
    subtitle: memory.title || memory.id,
    wide: true,
    body: loadingBlock("Loading conflicts"),
    foot: [button("Close", () => closeModal(), { variant: "quiet" })],
  });
  const token = dialog.token;

  async function load() {
    replaceModalBody(loadingBlock("Loading conflicts"));
    try {
      const result = await client.rpc("memory.conflicts", { memory_id: memory.id });
      if (token !== modalToken) return;
      const conflicts = Array.isArray(result?.conflicts) ? result.conflicts : [];
      if (!conflicts.length) {
        replaceModalBody(
          emptyBlock("No significant conflicts", "No active memory crosses the conflict threshold."),
        );
        return;
      }
      replaceModalBody(
        el(
          "div",
          {},
          el("div", {
            class: "small-note",
            text: "Promotion supersedes non-core conflicts; core or pinned conflicts stay unresolved and require a user decision.",
          }),
          el(
            "div",
            { class: "version-list mt-3", role: "list" },
            conflicts.map((conflict) => renderMemoryConflictRow(conflict)),
          ),
        ),
      );
    } catch (error) {
      if (token !== modalToken) return;
      const info = extractInfo(error);
      if (info.authRequired) {
        closeModal();
        handleAuthLost(info);
        return;
      }
      replaceModalBody(errorBlock(info, load));
    }
  }

  load();
}

function renderMemoryConflictRow(conflict) {
  const other = conflict?.memory || {};
  const score = Number(conflict?.score);
  const content = String(other.content || "");
  const preview = content.length > 400 ? `${content.slice(0, 400)}…` : content;
  return el(
    "div",
    { class: "version-row", role: "listitem" },
    el(
      "div",
      { class: "version-head" },
      el("span", { class: "version-title", text: other.title || other.id || "Unknown memory" }),
      el("span", { class: "spacer" }),
      badge(Number.isFinite(score) ? score.toFixed(2) : "—", "mono", "Conflict score"),
      stateBadge(other.state),
      badge(formatState(other.tier), "mono"),
    ),
    el(
      "div",
      { class: "version-meta" },
      chip("id", other.id || "—"),
      chip("kind", formatState(other.kind)),
    ),
    preview ? el("div", { class: "memory-content mt-2", text: preview }) : null,
  );
}

function renderMemoryVersionRow(memory, version) {
  const summary = memoryVersionSummary(version);
  return el(
    "div",
    { class: "version-row", role: "listitem" },
    el(
      "div",
      { class: "version-head" },
      badge(summary.label, "mono"),
      stateBadge(summary.state),
      el("span", { class: "version-title", text: summary.title }),
      el("span", { class: "spacer" }),
      button(
        "Roll back",
        () => openMemoryRollbackDialog(memory, version),
        {
          size: "sm",
          variant: "ghost",
          disabled: !state.isLocal,
          title: state.isLocal ? "Restore this snapshot as a new version" : "Rollback is local-only",
        },
      ),
    ),
    el(
      "div",
      { class: "version-meta" },
      chip("edited by", summary.editedBy),
      chip("created", formatTimestamp(version.created_at)),
      version.source_ref ? chip("source ref", version.source_ref) : null,
    ),
    version.reason
      ? el("div", { class: "small-note mt-2", text: `Reason: ${version.reason}` })
      : null,
  );
}

function openMemoryRollbackDialog(memory, version) {
  const number = Number(version?.version);
  if (!Number.isFinite(number) || number < 1) {
    reportError(new ClientError({
      kind: "bad_params",
      message: "That version cannot be restored.",
      localOnly: false,
      authRequired: false,
    }));
    return;
  }
  const reason = textareaField({
    placeholder: "Optional reason recorded in the new version",
    rows: 2,
    ariaLabel: "Rollback reason",
  });
  const error = el("div", { class: "field-error", role: "alert" });
  const rollback = button("Roll back", async () => {
    error.textContent = "";
    setBusy(rollback, true);
    try {
      const result = await client.rpc("memory.rollback", {
        memory_id: memory.id,
        version: number,
        reason: reason.value.trim() || undefined,
      });
      if (result?.memory) replaceMemory(result.memory);
      closeModal();
      setNotice(`Memory rolled back to v${number}.`);
      await loadRoute({ quiet: true });
    } catch (err) {
      setBusy(rollback, false);
      const info = extractInfo(err);
      if (info.authRequired) return;
      error.textContent = info.message;
      if (info.localOnly) {
        error.append(el("div", { class: "local-only-note", text: "Rollback is available only from the local desktop console." }));
      }
    }
  }, { variant: "danger" });
  openModal({
    title: `Roll back to v${number}?`,
    subtitle: memory.title || memory.id,
    body: [
      el("p", { class: "muted", text: "The snapshot becomes the current memory as a new version. Existing versions are preserved." }),
      el("div", { class: "stack mt-3" },
        el("div", { class: "row" }, badge(`v${number}`, "mono"), el("span", { text: version.title || "Untitled memory" })),
        field("Reason (optional)", reason),
      ),
      error,
    ],
    foot: [button("Cancel", () => closeModal(), { variant: "quiet" }), rollback],
  });
}

/* ------------------------------------------------------------- projects */

function projectHref(id) {
  return `#/projects/${encodeURIComponent(id)}`;
}

function projectById(id) {
  return state.projects.find((project) => project?.id === id) || null;
}

function replaceProject(project) {
  if (!project || typeof project.id !== "string" || !project.id.trim()) return;
  const index = state.projects.findIndex((item) => item?.id === project.id);
  if (index >= 0) state.projects[index] = project;
  else state.projects.push(project);
}

function projectName(id) {
  return projectById(id)?.name || id || "project";
}

function projectStatusBadge(project) {
  const status = String(project?.status || "active").toLowerCase();
  return badge(
    projectStatusLabel(status),
    status === "archived" ? "badge-muted" : "badge-ok",
    status === "archived"
      ? "Archived projects are read-only and reject new tasks"
      : "Active projects accept new tasks",
  );
}

function renderProjectCard(project) {
  const goal = String(project?.goal || "").trim();
  return el(
    "div",
    { role: "listitem" },
    el(
      "a",
      { class: "task-card", href: projectHref(project.id) },
      el(
        "div",
        { class: "task-card-top" },
        el("span", { class: "task-title", text: project.name || project.id }),
        projectStatusBadge(project),
      ),
      goal ? el("p", { class: "card-sub", text: goal }) : null,
      el(
        "div",
        { class: "task-meta" },
        badge(projectPolicySummary(project.policy), "mono"),
        chip("members", String(Array.isArray(project.members) ? project.members.length : 0)),
        el("span", {
          class: "chip",
          text: `updated ${formatRelativeTime(project.updated_at || project.created_at)}`,
        }),
      ),
    ),
  );
}

function renderProjectsScreen() {
  const create = button("Create project", () => openProjectEditor(), {
    variant: "primary",
    size: "sm",
    title: "Group tasks under one goal",
  });
  const nodes = [
    screenHead(
      "Work",
      "Projects",
      "Goals that group tasks, policy defaults and project members. Archived projects stay readable but reject new tasks.",
      [
        button(
          "Refresh",
          async (event) => {
            const btn = event.currentTarget;
            setBusy(btn, true);
            try {
              await loadRoute({ quiet: true, forceRender: true });
              setNotice("Projects refreshed.");
            } finally {
              setBusy(btn, false);
            }
          },
          { size: "sm", variant: "quiet" },
        ),
        create,
      ],
    ),
  ];
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, state.projects.length > 0)) return nodes;
  if (state.projectsError) {
    nodes.push(errorBlock({ message: state.projectsError }, () => loadRoute({ quiet: true })));
  }

  if (state.projects.length) {
    const summary = projectListSummary(state.projects);
    nodes.push(
      renderProjectStatCards([
        { label: "Projects", value: summary.total, hint: "in this workspace" },
        { label: "Active", value: summary.active, hint: "accept new tasks" },
        { label: "Archived", value: summary.archived, hint: "read-only history" },
        {
          label: "With defaults",
          value: summary.withDefaults,
          hint: "policy inherited by new tasks",
        },
        { label: "Members", value: summary.members, hint: "user id slots across projects" },
      ]),
    );
  }

  const filter = state.projectFilter || "active";
  const rows = filterProjects(state.projects, filter);
  nodes.push(
    el(
      "div",
      { class: "card card--flat row watch-toolbar" },
      el(
        "label",
        { class: "row" },
        el("span", { class: "field-label", text: "Status" }),
        el(
          "select",
          {
            class: "select",
            "aria-label": "Filter projects by status",
            onChange: (event) => {
              state.projectFilter = event.target.value;
              renderAll({ force: true });
            },
          },
          [
            ["active", "Active"],
            ["archived", "Archived"],
            ["all", "All"],
          ].map(([value, label]) =>
            el("option", {
              value,
              text: label,
              selected: value === filter,
            }),
          ),
        ),
      ),
      el("span", { class: "spacer" }),
      el("span", {
        class: "small-note",
        text: `${rows.length} of ${state.projects.length} project${state.projects.length === 1 ? "" : "s"}`,
      }),
    ),
  );

  if (!state.projects.length) {
    nodes.push(
      emptyBlock(
        "No projects yet",
        "Create a project to group related tasks, set default autonomy and risk, and keep an archived read-only history.",
        [create],
      ),
    );
    return nodes;
  }
  if (!rows.length) {
    nodes.push(
      emptyBlock(
        `No ${filter} projects`,
        filter === "active"
          ? "Every project is archived. Restore one or create a new project."
          : "No project matches this filter.",
        [create],
      ),
    );
    return nodes;
  }
  const sorted = rows.slice().sort((a, b) => {
    const at = Date.parse(a?.updated_at || a?.created_at || "") || 0;
    const bt = Date.parse(b?.updated_at || b?.created_at || "") || 0;
    if (bt !== at) return bt - at;
    return String(a?.id || "").localeCompare(String(b?.id || ""));
  });
  nodes.push(
    el("div", { class: "task-list", role: "list" }, sorted.map((project) => renderProjectCard(project))),
  );
  return nodes;
}

function projectDetailFromOverview(overview) {
  const project = overview?.project;
  if (!project || typeof project.id !== "string" || !project.id.trim()) return null;
  return {
    project,
    policy: overview.policy || project.policy || {},
    members: parseProjectMembers(overview.members ?? project.members),
    status: overview.status || project.status || "active",
    tasks: (Array.isArray(overview.tasks) ? overview.tasks : []).filter(
      (task) => task && typeof task.id === "string" && task.id.trim(),
    ),
    items: Array.isArray(overview.items) ? overview.items : [],
    itemsByKind: projectItemGroups(overview),
    memories: (Array.isArray(overview.memories) ? overview.memories : []).filter(
      (memory) => memory && typeof memory.id === "string" && memory.id.trim(),
    ),
    counts: overview.counts && typeof overview.counts === "object" ? overview.counts : null,
    generatedAt: overview.generated_at || null,
    source: "overview",
  };
}

/**
 * Older daemons without `projects.overview` still power the cockpit from the
 * existing get/tasks pair; memories and overview counts are simply absent.
 */
function projectDetailFromParts(project, items, tasks) {
  const list = Array.isArray(items) ? items : [];
  return {
    project,
    policy: project.policy || {},
    members: parseProjectMembers(project.members),
    status: project.status || "active",
    tasks: Array.isArray(tasks) ? tasks : [],
    items: list,
    itemsByKind: projectItemGroups({ items: list }),
    memories: [],
    counts: null,
    generatedAt: null,
    source: "detail",
  };
}

function renderProjectStatCards(cells) {
  return el(
    "div",
    { class: "project-stat-grid", role: "list" },
    cells.map((cell) =>
      el(
        "div",
        { class: "project-stat", role: "listitem" },
        el("div", { class: "project-stat-value", text: String(cell.value ?? 0) }),
        el("div", { class: "project-stat-label", text: cell.label }),
        cell.hint ? el("div", { class: "project-stat-hint", text: cell.hint }) : null,
      ),
    ),
  );
}

function projectSectionCard(title, body, options = {}) {
  return el(
    "section",
    { class: ["card", "project-section", options.className].filter(Boolean).join(" ") },
    el(
      "div",
      { class: "card-head" },
      el(
        "div",
        { class: "project-section-heading" },
        el("div", { class: "card-title", text: title }),
        options.note ? el("div", { class: "small-note", text: options.note }) : null,
      ),
      el("span", { class: "spacer" }),
      Number.isFinite(Number(options.count)) ? badge(String(options.count), "mono") : null,
      options.action || null,
    ),
    el("div", { class: "card-body" }, body),
  );
}

function renderProjectTasks(tasks) {
  if (!tasks.length) {
    return el("p", { class: "small-note", text: "No tasks in this project yet." });
  }
  return el(
    "div",
    { class: "task-list", role: "list" },
    tasks.map((task) => {
      const cost = taskCostMicros(task);
      const updated = task.ended_at || task.created_at;
      return el(
        "div",
        { role: "listitem" },
        el(
          "a",
          { class: "task-card", href: taskHref(task.id) },
          el(
            "div",
            { class: "task-card-top" },
            task.state === "running"
              ? el("span", { class: "running-dot", "aria-hidden": "true" })
              : null,
            el("span", { class: "task-title", text: task.title || task.id }),
            cost > 0 ? el("span", { class: "task-cost", text: formatCost(cost) }) : null,
          ),
          el(
            "div",
            { class: "task-meta" },
            stateBadge(task.state),
            riskBadge(task.mandate?.risk_ceiling),
            badge(task.mandate?.autonomy || "L2", "mono"),
            task.thread_id ? chip("thread", truncate(task.thread_id, 18)) : null,
            el("span", {
              class: "chip",
              text: `updated ${formatRelativeTime(updated)}`,
              title: formatTimestamp(updated),
            }),
          ),
        ),
      );
    }),
  );
}

function renderProjectIdList(ids, options = {}) {
  if (!ids.length) {
    return el("p", { class: "small-note", text: options.empty || "None yet." });
  }
  const hrefFor = typeof options.hrefFor === "function" ? options.hrefFor : null;
  return el(
    "ul",
    { class: "project-id-list" },
    ids.map((id) => {
      const href = hrefFor ? hrefFor(id) : null;
      return el(
        "li",
        { class: "project-id-row" },
        options.kind ? badge(options.kind, "mono") : null,
        href
          ? el("a", { class: "project-id mono", href, text: id, title: id })
          : el("span", { class: "project-id mono", text: id, title: id }),
      );
    }),
  );
}

function renderProjectMemories(memories) {
  if (!memories.length) {
    return el("p", {
      class: "small-note",
      text: "No project-scoped memories yet. Task extraction writes candidates here after the project setting is active.",
    });
  }
  return el(
    "div",
    { class: "project-memory-list", role: "list" },
    memories.map((memory) => {
      const confidence = Number(memory.confidence);
      const title = memory.title || memory.id;
      return el(
        "article",
        { class: "project-memory", role: "listitem" },
        el(
          "div",
          { class: "project-memory-head" },
          el("span", { class: "project-memory-title", text: title, title }),
          stateBadge(memory.state),
        ),
        el(
          "div",
          { class: "task-meta" },
          badge(formatState(memory.kind), "mono"),
          badge(formatState(memory.tier), "mono"),
          chip("confidence", Number.isFinite(confidence) ? confidence.toFixed(2) : "—"),
          chip("scope", memory.scope || "project"),
          memory.updated_at ? chip("updated", formatRelativeTime(memory.updated_at)) : null,
        ),
        memory.content
          ? el("p", { class: "project-memory-preview", text: truncate(memory.content, 260) })
          : null,
      );
    }),
  );
}

function renderProjectMembers(members) {
  if (!members.length) {
    return el("p", {
      class: "small-note",
      text: "No members. Members are user ids for grouping; they do not grant workspace access.",
    });
  }
  return el(
    "div",
    { class: "chips" },
    members.map((member) => chip("member", member)),
  );
}

function renderProjectPolicy(policy) {
  return el(
    "div",
    { class: "kv-grid" },
    kv("Default autonomy", policy.autonomy || "inherit"),
    kv("Default risk ceiling", policy.risk_ceiling ? formatRisk(policy.risk_ceiling).label : "inherit"),
    kv("Memory scope", policy.memory_scope || "inherit"),
  );
}

function renderProjectScreen(projectId) {
  const cached = state.projectDetail?.project?.id === projectId ? state.projectDetail : null;
  const project = cached?.project || projectById(projectId) || null;
  const nodes = [
    screenHead("Project", project?.name || projectId || "Project", project ? `Project ${project.id}` : "Loading project", [
      el("a", { class: "btn btn-ghost btn-sm", href: "#/projects", text: "Back to projects" }),
    ]),
  ];
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, Boolean(project))) return nodes;
  if (!project) {
    nodes.push(emptyBlock("Project not found", "It may have been deleted, or the id is incorrect."));
    return nodes;
  }
  if (!cached) {
    nodes.push(loadingBlock("Loading project detail"));
    return nodes;
  }

  const archived = String(project.status).toLowerCase() === "archived";
  const edit = button("Edit", () => openProjectEditor(project), {
    size: "sm",
    variant: "quiet",
    title: "Edit name, goal, policy defaults and members",
  });
  const actions = el(
    "div",
    { class: "task-actions" },
    edit,
    button(
      archived ? "Restore" : "Archive",
      async (event) => {
        const btn = event.currentTarget;
        setBusy(btn, true);
        try {
          await client.rpc(archived ? "projects.restore" : "projects.archive", {
            project_id: project.id,
          });
          setNotice(archived ? "Project restored." : "Project archived; new tasks are rejected.");
          await loadRoute({ quiet: true, forceRender: true });
        } catch (error) {
          setBusy(btn, false);
          reportError(error);
        }
      },
      {
        size: "sm",
        variant: archived ? "primary" : "quiet",
        title: archived ? "Reopen this project" : "Keep history but reject new tasks",
      },
    ),
    button(
      "Delete",
      async (event) => {
        const btn = event.currentTarget;
        const confirmed = await confirmDialog({
          title: "Delete this project?",
          body: "The project and its item links are removed. Tasks keep their history but lose the project attribution.",
          confirmLabel: "Delete project",
          danger: true,
        });
        if (!confirmed) return;
        setBusy(btn, true);
        try {
          await client.rpc("projects.delete", { project_id: project.id });
          setNotice("Project deleted.");
          state.projectDetail = null;
          navigate("#/projects");
        } catch (error) {
          setBusy(btn, false);
          reportError(error);
        }
      },
      {
        size: "sm",
        variant: "danger",
        disabled: !state.isLocal,
        title: state.isLocal
          ? "Permanently delete this project"
          : "Deleting projects is local-only",
      },
    ),
    state.isLocal ? null : localOnlyTag(),
  );

  const overviewNote = cached.generatedAt
    ? `Overview generated ${formatRelativeTime(cached.generatedAt)}.`
    : "Loaded from the fallback detail endpoint; project memories are unavailable.";
  const headerMembers = cached.members.slice(0, 8);
  nodes.push(
    el(
      "div",
      { class: "task-detail-head project-head" },
      el(
        "div",
        { class: "task-detail-meta" },
        projectStatusBadge(project),
        badge(projectPolicySummary(cached.policy), "mono"),
        el("span", {
          class: "chip",
          text: `${cached.members.length} member${cached.members.length === 1 ? "" : "s"}`,
        }),
        el("span", { class: "chip", text: `created by ${project.created_by || "unknown"}` }),
        el("span", {
          class: "chip",
          text: `created ${formatRelativeTime(project.created_at)}`,
          title: formatTimestamp(project.created_at),
        }),
        el("span", {
          class: "chip",
          text: `updated ${formatRelativeTime(project.updated_at)}`,
          title: formatTimestamp(project.updated_at),
        }),
        cached.source === "overview" ? null : badge("detail fallback", "badge-warn"),
      ),
      project.goal ? el("p", { class: "card-sub", text: project.goal }) : null,
      headerMembers.length
        ? el(
            "div",
            { class: "chips project-head-members" },
            headerMembers.map((member) => chip("member", member)),
            cached.members.length > headerMembers.length
              ? badge(`+${cached.members.length - headerMembers.length}`, "mono")
              : null,
          )
        : null,
      el("div", { class: "project-overview-note small-note", text: overviewNote }),
      actions,
    ),
  );

  nodes.push(renderProjectStatCards(projectOverviewStats(cached)));

  const groups = cached.itemsByKind;
  nodes.push(
    projectSectionCard("Tasks", renderProjectTasks(cached.tasks), {
      count: cached.tasks.length,
      note: "Newest first. Cost appears once the client has loaded a receipt for the task.",
    }),
  );
  nodes.push(
    el(
      "div",
      { class: "project-cockpit-grid" },
      projectSectionCard(
        "Deliverables",
        renderProjectIdList(groups.artifact, {
          empty: "No artifacts attributed yet.",
          kind: "artifact",
        }),
        {
          count: groups.artifact.length,
          note: "Artifact ids only; titles are available on the owning task.",
        },
      ),
      projectSectionCard(
        "Decisions",
        renderProjectIdList(groups.decision, {
          empty: "No approval decisions attributed yet.",
          kind: "approval",
        }),
        {
          count: groups.decision.length,
          note: "Approval ids only. Open Approvals to inspect a pending decision.",
        },
      ),
      projectSectionCard(
        "Threads",
        renderProjectIdList(groups.thread, {
          empty: "No threads attributed yet.",
          kind: "thread",
        }),
        {
          count: groups.thread.length,
          note: "Thread ids only; the task list has no thread filter yet.",
        },
      ),
      projectSectionCard(
        "Context packs",
        renderProjectIdList(groups.context_pack, {
          empty: "No context packs attached yet.",
          kind: "context pack",
          hrefFor: contextPackHref,
        }),
        {
          count: groups.context_pack.length,
        },
      ),
    ),
  );
  nodes.push(
    projectSectionCard("Project memories", renderProjectMemories(cached.memories), {
      count: cached.memories.length,
      note: "Project-scoped memories recalled by tasks in this project.",
      action: el("a", { class: "btn btn-ghost btn-sm", href: "#/memory", text: "Open memory" }),
    }),
  );
  nodes.push(
    el(
      "div",
      { class: "project-cockpit-grid" },
      projectSectionCard("Members", renderProjectMembers(cached.members), {
        count: cached.members.length,
        action: button("Edit", () => openProjectEditor(project), { size: "sm", variant: "quiet" }),
      }),
      projectSectionCard("Policy", renderProjectPolicy(cached.policy), {
        note: "Applied only when a task omits its own value; explicit task values always win.",
        action: button("Edit", () => openProjectEditor(project), { size: "sm", variant: "quiet" }),
      }),
    ),
  );
  return nodes;
}

function openProjectEditor(project = null) {
  const editing = Boolean(project && project.id);
  const policy = editing && project.policy && typeof project.policy === "object" ? project.policy : {};
  const formError = el("div", { class: "field-error", role: "alert" });
  const name = inputField({
    placeholder: "Release 2.0",
    required: true,
    name: "name",
    maxlength: 200,
    value: editing ? project.name || "" : "",
  });
  const goal = textareaField({
    placeholder: "Ship the project aggregate and migration.",
    name: "goal",
    rows: 3,
    maxlength: 8000,
    value: editing ? project.goal || "" : "",
  });
  const autonomy = el(
    "select",
    { class: "select", name: "autonomy" },
    [
      el("option", { value: "", text: "Use engine default" }),
      ...["L0", "L1", "L2", "L3", "L4"].map((level) =>
        el("option", { value: level, text: `${level} · project default` }),
      ),
    ],
  );
  autonomy.value = String(policy.autonomy || "");
  const risk = el(
    "select",
    { class: "select", name: "risk_ceiling" },
    [
      el("option", { value: "", text: "Use engine default" }),
      ...["R0", "R1", "R2", "R3"].map((level) =>
        el("option", { value: level, text: `${formatRisk(level).label} · project default` }),
      ),
    ],
  );
  risk.value = String(policy.risk_ceiling || "");
  const memoryScope = inputField({
    placeholder: "project",
    name: "memory_scope",
    maxlength: 64,
    value: policy.memory_scope || "",
  });
  const members = inputField({
    placeholder: "alice, bob",
    name: "members",
    value: editing ? formatProjectMembers(project.members) : "",
  });
  const submit = button(editing ? "Save changes" : "Create project", () => submitProject(), {
    variant: "primary",
  });
  const form = el(
    "form",
    { class: "form-grid", novalidate: true },
    el("div", { class: "span-all" }, field("Name", name, "Unique within this workspace.")),
    el("div", { class: "span-all" }, field("Goal", goal, "Optional context shown on the project page.")),
    field("Default autonomy", autonomy, "Applied only when a task creation request omits autonomy."),
    field("Default risk ceiling", risk, "Applied only when a task creation request omits risk."),
    field(
      "Memory scope",
      memoryScope,
      "Project memory metadata. Leave blank to inherit the workspace setting.",
    ),
    field("Members", members, "Comma separated user ids; they do not grant access by themselves."),
    el("div", { class: "form-actions span-all" }, submit, formError),
  );
  const submitProject = async () => {
    formError.textContent = "";
    const memberList = parseProjectMembers(members.value);
    const error = validateProjectDraft({
      name: name.value,
      goal: goal.value,
      autonomy: autonomy.value,
      risk_ceiling: risk.value,
      memory_scope: memoryScope.value,
      members: memberList,
    });
    if (error) {
      formError.textContent = error;
      name.focus();
      return;
    }
    setBusy(submit, true);
    try {
      const payloadPolicy = {};
      if (autonomy.value) payloadPolicy.autonomy = autonomy.value;
      if (risk.value) payloadPolicy.risk_ceiling = risk.value;
      if (memoryScope.value.trim()) payloadPolicy.memory_scope = memoryScope.value.trim();
      if (editing) {
        const result = await client.rpc("projects.update", {
          project_id: project.id,
          name: name.value.trim(),
          goal: goal.value.trim(),
          policy: payloadPolicy,
          members: memberList,
        });
        const updated = result?.project;
        closeModal();
        if (updated) replaceProject(updated);
        state.projectDetail = null;
        setNotice(updated ? `Project “${updated.name}” updated.` : "Project updated.");
        await loadRoute({ quiet: true, forceRender: true });
        return;
      }
      const result = await client.rpc("projects.create", {
        workspace_id: state.workspaceId || undefined,
        name: name.value.trim(),
        goal: goal.value.trim() || undefined,
        policy: payloadPolicy,
        members: memberList,
      });
      const created = result?.project;
      closeModal();
      if (created) {
        replaceProject(created);
        state.projectDetail = null;
        setNotice(`Project “${created.name}” created.`);
        navigate(projectHref(created.id));
      } else {
        await loadRoute({ quiet: true, forceRender: true });
      }
    } catch (error) {
      const info = extractInfo(error);
      if (info.authRequired) return;
      formError.textContent = info.localOnly
        ? `${info.message} Projects are available only to the controlling client.`
        : info.message;
      setBusy(submit, false);
    }
  };
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    submitProject();
  });
  openModal({
    title: editing ? "Edit project" : "Create a project",
    subtitle: editing
      ? `Update policy defaults and members for ${project.name || project.id}.`
      : "A project groups tasks under one goal and can supply policy defaults.",
    body: form,
    foot: [button("Cancel", () => closeModal(), { variant: "quiet" }), submit],
  });
}

/* --------------------------------------------------------------- skills */

const SKILL_FILTERS = Object.freeze([
  Object.freeze({ value: "all", label: "All" }),
  Object.freeze({ value: "draft", label: "Draft" }),
  Object.freeze({ value: "active", label: "Active" }),
  Object.freeze({ value: "archived", label: "Archived" }),
]);

function skillVersionLabel(skill) {
  const version = Number(skill?.version);
  return Number.isFinite(version) && version > 0 ? `v${Math.trunc(version)}` : "v?";
}

function skillStateBadge(value) {
  const key = String(value ?? "").trim().toLowerCase();
  return badge(skillStateLabel(key), `badge-state state-${key || "unknown"}`);
}

function skillToolNames(skill) {
  const tools = Array.isArray(skill?.permissions?.tools) ? skill.permissions.tools : [];
  const names = [];
  for (const tool of tools) {
    if (typeof tool !== "string") continue;
    const name = tool.trim();
    if (name && !names.includes(name)) names.push(name);
  }
  return names;
}

function upsertSkill(skill) {
  if (!skill || typeof skill.id !== "string" || !skill.id.trim()) return;
  const index = state.skills.findIndex((item) => item?.id === skill.id);
  if (index >= 0) state.skills[index] = skill;
  else state.skills.unshift(skill);
}

async function refreshSkillsQuietly() {
  try {
    await loadSkills();
  } catch (error) {
    const info = extractInfo(error);
    if (info.authRequired) handleAuthLost(info);
  }
}

function skillRows(filter = "all") {
  const wanted = String(filter || "all").trim().toLowerCase();
  return state.skills.filter((skill) => {
    if (!skill || typeof skill.id !== "string" || !skill.id.trim()) return false;
    if (wanted === "all") return true;
    return String(skill.state ?? "").trim().toLowerCase() === wanted;
  });
}

function skillProjectLink(skill, options = {}) {
  const id = typeof skill?.project_id === "string" ? skill.project_id.trim() : "";
  if (!id) return chip("project", "none");
  return el(
    "a",
    {
      class: "chip",
      href: projectHref(id),
      title: id,
      onClick: options.closeOnNavigate ? () => closeModal() : undefined,
    },
    el("span", { class: "chip-label", text: "project" }),
    el("span", { text: truncate(projectName(id), 28) }),
  );
}

function skillSourceTaskLink(skill, options = {}) {
  const id = typeof skill?.source_task_id === "string" ? skill.source_task_id.trim() : "";
  if (!id) return null;
  return el(
    "a",
    {
      class: "chip",
      href: taskHref(id),
      title: id,
      onClick: options.closeOnNavigate ? () => closeModal() : undefined,
    },
    el("span", { class: "chip-label", text: "source task" }),
    el("span", { text: truncate(id, 22) }),
  );
}

function renderSkillCard(skill) {
  const tools = skillToolNames(skill);
  const permissions = skill.permissions && typeof skill.permissions === "object" ? skill.permissions : {};
  const maxRisk = typeof permissions.max_risk === "string" ? permissions.max_risk.trim() : "";
  const actions = [
    button("View", () => openSkillDetail(skill.id), { size: "sm", variant: "quiet" }),
  ];
  if (skill.state === "draft") {
    actions.push(
      button(
        "Activate",
        (event) => runSkillListAction(event.currentTarget, skill, "skills.activate", "activate"),
        {
          size: "sm",
          variant: "primary",
          disabled: !state.isLocal,
          title: state.isLocal
            ? "Make this draft the current version for its lineage"
            : "Activating skills is available only from the local console",
        },
      ),
    );
  }
  if (skill.state === "draft" || skill.state === "active") {
    actions.push(
      button(
        "Archive",
        (event) => runSkillListAction(event.currentTarget, skill, "skills.archive", "archive"),
        {
          size: "sm",
          variant: "quiet",
          disabled: !state.isLocal,
          title: state.isLocal
            ? "Keep the version for history but stop treating it as current"
            : "Archiving skills is available only from the local console",
        },
      ),
    );
  }
  if (skill.state === "active" || skill.state === "archived") {
    actions.push(
      button(
        "New version",
        (event) => runSkillListAction(event.currentTarget, skill, "skills.new_version", "new-version"),
        {
          size: "sm",
          variant: "quiet",
          disabled: !state.isLocal,
          title: state.isLocal
            ? "Fork the next draft version from this one"
            : "Creating skill versions is available only from the local console",
        },
      ),
    );
  }
  return el(
    "article",
    { class: "card skill-card", role: "listitem" },
    el(
      "div",
      { class: "card-head" },
      el(
        "div",
        {},
        el("div", { class: "card-title", text: skill.name || skill.id }),
        el("div", {
          class: "card-sub mono",
          text: `${skill.skill_key || "—"} · ${skillVersionLabel(skill)}`,
        }),
      ),
      el("span", { class: "spacer" }),
      skillStateBadge(skill.state),
    ),
    el(
      "div",
      { class: "task-meta" },
      badge(skillVersionLabel(skill), "mono"),
      skillProjectLink(skill),
      el(
        "span",
        { class: "chip", title: tools.length ? tools.join(", ") : "No tools declared" },
        el("span", { class: "chip-label", text: "tools" }),
        el("span", { text: tools.length ? truncate(tools.join(", "), 42) : "none" }),
      ),
      maxRisk ? riskBadge(maxRisk) : badge("risk —", "mono"),
      permissions.requires_approval === true
        ? badge("approval required", "badge-warn")
        : badge("no approval", "badge-ok"),
      skillSourceTaskLink(skill),
      el("span", {
        class: "chip",
        title: formatTimestamp(skill.updated_at || skill.created_at),
        text: `updated ${formatRelativeTime(skill.updated_at || skill.created_at)}`,
      }),
    ),
    el("div", { class: "card-actions mt-3" }, actions, state.isLocal ? null : localOnlyTag()),
  );
}

function renderSkillExtractPanel() {
  const error = el("div", { class: "field-error", role: "alert" });
  const input = inputField({
    placeholder: "tsk_…",
    ariaLabel: "Task id to extract a skill from",
    name: "skill_task_id",
    value: state.skillExtractTaskId || "",
    onInput: (event) => {
      state.skillExtractTaskId = event.currentTarget.value;
    },
  });
  input.disabled = !state.isLocal;
  const submit = button("Extract skill", null, {
    type: "submit",
    variant: "primary",
    size: "sm",
    disabled: !state.isLocal,
    title: state.isLocal
      ? "Build a draft skill from a completed task's tool trajectory"
      : "Skill extraction is available only from the local console",
  });
  const form = el("form", { class: "inline-form skill-extract-form" }, input, submit);
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    error.textContent = "";
    if (!state.isLocal) return;
    const taskId = input.value.trim();
    if (!taskId) {
      error.textContent = "Enter the id of a Done task.";
      input.focus();
      return;
    }
    setBusy(submit, true);
    try {
      const result = await client.rpc("skills.extract", { task_id: taskId });
      const skill = result?.skill || null;
      if (skill) upsertSkill(skill);
      await refreshSkillsQuietly();
      state.skillExtractTaskId = "";
      setNotice(
        skill
          ? `Skill draft “${skill.name}” ${skillVersionLabel(skill)} created from ${taskId}.`
          : "Skill draft extracted.",
      );
      announce("Skill draft extracted.");
      renderAll({ force: true });
      if (skill?.id) openSkillDetail(skill.id);
    } catch (err) {
      setBusy(submit, false);
      const info = extractInfo(err);
      if (info.authRequired) return;
      error.textContent = info.message;
      if (info.localOnly) {
        error.append(
          el("div", {
            class: "local-only-note",
            text: "Skill extraction is available only from the local console.",
          }),
        );
      }
    }
  });
  return el(
    "details",
    { class: "card create-panel", open: state.skills.length === 0 },
    el("summary", { class: "create-summary", text: "Extract from task" }),
    el(
      "div",
      { class: "card-body" },
      el("p", {
        class: "small-note",
        text: "Only Done tasks with a tool trajectory can produce a draft. Arguments are redacted and clipped before they are stored.",
      }),
      form,
      state.isLocal
        ? null
        : el("div", {
            class: "local-only-note",
            text: "Extraction is available only from the local desktop console.",
          }),
      error,
    ),
  );
}

function renderSkillsScreen() {
  const nodes = [
    screenHead(
      "Reuse",
      "Skills",
      "Skill versions extracted from completed task trajectories. Drafts can be reviewed and edited; activation only changes which version is current.",
      [
        button(
          "Refresh",
          async (event) => {
            const btn = event.currentTarget;
            setBusy(btn, true);
            try {
              await loadRoute({ quiet: true, forceRender: true });
              setNotice("Skills refreshed.");
              renderAll({ force: true });
            } finally {
              setBusy(btn, false);
            }
          },
          { size: "sm", variant: "quiet" },
        ),
      ],
    ),
  ];
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, state.skills.length > 0)) return nodes;

  const extractPanel = renderSkillExtractPanel();
  nodes.push(extractPanel);

  const filter = state.skillFilter || "all";
  const counts = { all: state.skills.length, draft: 0, active: 0, archived: 0 };
  for (const skill of state.skills) {
    const key = String(skill?.state ?? "").trim().toLowerCase();
    if (key in counts) counts[key] += 1;
  }
  nodes.push(
    el(
      "div",
      { class: "memory-filters", role: "tablist", "aria-label": "Filter skills by state" },
      SKILL_FILTERS.map((option) =>
        el("button", {
          type: "button",
          class: `tab ${filter === option.value ? "is-active" : ""}`,
          role: "tab",
          "aria-selected": String(filter === option.value),
          text: `${option.label} (${counts[option.value] || 0})`,
          onClick: () => {
            state.skillFilter = option.value;
            renderAll({ force: true });
          },
        }),
      ),
      state.isLocal ? null : localOnlyTag(),
    ),
  );

  if (!state.skills.length) {
    nodes.push(
      emptyBlock(
        "No skills yet",
        "Finish a task, then extract its tool trajectory into a draft. Drafts stay inert until activated and are never executed from this console.",
        [
          button(
            "Extract from task",
            () => {
              extractPanel.open = true;
              const input = extractPanel.querySelector("input");
              if (input) input.focus();
            },
            { size: "sm" },
          ),
        ],
      ),
    );
    return nodes;
  }

  const rows = skillRows(filter);
  if (!rows.length) {
    nodes.push(
      emptyBlock(
        `No ${filter} skills`,
        filter === "all"
          ? "No skill version matches this view."
          : "Choose another state, or extract a draft from a completed task.",
      ),
    );
    return nodes;
  }
  nodes.push(el("div", { class: "skill-list", role: "list" }, rows.map(renderSkillCard)));
  return nodes;
}

async function runSkillListAction(btn, skill, method, kind) {
  if (!state.isLocal) return;
  setBusy(btn, true);
  try {
    const result = await client.rpc(method, { skill_id: skill.id });
    const updated = result?.skill || null;
    if (updated) upsertSkill(updated);
    await refreshSkillsQuietly();
    let notice = "Skill updated.";
    if (kind === "activate") {
      notice = `Skill “${skill.name}” ${skillVersionLabel(updated || skill)} activated. Other active versions in this lineage were archived.`;
    } else if (kind === "archive") {
      notice = `Skill “${skill.name}” ${skillVersionLabel(updated || skill)} archived.`;
    } else if (kind === "new-version") {
      notice = updated
        ? `Draft ${skillVersionLabel(updated)} created. Edit and activate it when ready.`
        : "New skill draft created.";
    }
    setNotice(notice);
    announce(notice);
    renderAll({ force: true });
    if (kind === "new-version" && updated?.id) openSkillDetail(updated.id);
  } catch (error) {
    setBusy(btn, false);
    reportError(error);
  }
}

async function openSkillDetail(skillId) {
  if (!skillId) return;
  const opened = openModal({
    title: "Skill",
    subtitle: skillId,
    body: loadingBlock("Loading skill"),
    wide: true,
    foot: [button("Close", () => closeModal(), { variant: "quiet" })],
  });
  await renderSkillDetailFromServer(opened, skillId);
}

async function renderSkillDetailFromServer(opened, skillId) {
  let skill = null;
  try {
    const data = await client.rpc("skills.get", { skill_id: skillId });
    skill = data?.skill || null;
    if (!skill) {
      throw new ClientError({
        code: 40401,
        kind: "not_found",
        message: "Skill not found.",
        localOnly: false,
        authRequired: false,
      });
    }
  } catch (error) {
    if (opened.token !== modalToken) return;
    const info = extractInfo(error);
    if (info.authRequired) return;
    replaceModalBody([
      errorBlock(info, () => renderSkillDetailFromServer(opened, skillId)),
    ]);
    return;
  }
  if (opened.token !== modalToken) return;
  upsertSkill(skill);
  const title = opened.modal.querySelector(".modal-title");
  if (title) title.textContent = skill.name || skill.id;
  const subtitle = opened.modal.querySelector(".modal-sub");
  if (subtitle) {
    subtitle.textContent = `${skill.skill_key || "skill"} · ${skillVersionLabel(skill)}`;
  }
  renderSkillDetail(opened, skill);
}

function renderSkillStep(step) {
  const approval =
    step.approved === true
      ? badge("approved", "badge-ok")
      : step.approved === false
        ? badge("approval rejected", "badge-danger")
        : badge("no approval", "mono");
  return el(
    "article",
    { class: "skill-step", role: "listitem" },
    el(
      "div",
      { class: "skill-step-head" },
      el("span", { class: "skill-step-index mono", text: `#${step.index}` }),
      el("span", { class: "tool-name", text: step.tool }),
      el("span", { class: "spacer" }),
      step.risk ? riskBadge(step.risk) : badge("risk —", "mono"),
      approval,
    ),
    el("div", {
      class: "skill-step-summary",
      text: step.summary || "No step summary.",
    }),
    el(
      "details",
      { class: "tool-card" },
      el(
        "summary",
        {},
        el("span", { class: "tool-name", text: "Arguments" }),
        el("span", {
          class: "tool-status",
          text: step.clipped ? "redacted · clipped" : "redacted",
        }),
      ),
      el(
        "div",
        { class: "tool-body" },
        el("pre", { class: "code", text: step.argumentsText }),
        el("div", {
          class: "small-note mt-2",
          text: step.clipped
            ? `Arguments are redacted by the extractor; this preview is clipped to ${SKILL_ARGUMENT_MAX} characters.`
            : "Arguments are redacted by the extractor; raw values are not stored in the skill.",
        }),
      ),
    ),
  );
}

function renderSkillDetail(opened, skill) {
  const error = el("div", { class: "field-error", role: "alert" });
  const permissions =
    skill.permissions && typeof skill.permissions === "object" ? skill.permissions : {};
  const tools = skillToolNames(skill);
  const steps = skillStepRows(skill.steps);
  const description = typeof skill.description === "string" ? skill.description.trim() : "";
  const maxRisk = typeof permissions.max_risk === "string" ? permissions.max_risk.trim() : "";

  const body = el(
    "div",
    { class: "stack skill-detail" },
    el(
      "div",
      { class: "task-meta" },
      skillStateBadge(skill.state),
      badge(skillVersionLabel(skill), "mono"),
      el("span", {
        class: "chip",
        title: skill.skill_key || "No lineage",
        text: `lineage ${truncate(skill.skill_key || "—", 30)}`,
      }),
      skillProjectLink(skill, { closeOnNavigate: true }),
      skillSourceTaskLink(skill, { closeOnNavigate: true }),
      chip("created by", skill.created_by || "unknown"),
      el("span", {
        class: "chip",
        title: formatTimestamp(skill.updated_at || skill.created_at),
        text: `updated ${formatRelativeTime(skill.updated_at || skill.created_at)}`,
      }),
      el("a", {
        class: "chip",
        href: "#/skills",
        text: "all skills",
        onClick: () => closeModal(),
      }),
    ),
    el("div", { class: "small-note mono skill-id", text: skill.id }),
    description
      ? el("p", { class: "card-sub", text: description })
      : el("p", { class: "small-note", text: "No description for this version." }),
    error,
    el(
      "section",
      { class: "skill-detail-section" },
      el(
        "div",
        { class: "row" },
        el("h3", { class: "section-title", text: "Permissions" }),
        badge(skillPermissionSummary(permissions), "mono"),
      ),
      el(
        "div",
        { class: "chips mt-2" },
        tools.length
          ? tools.map((tool) => chip("tool", tool))
          : badge("no tools declared", "mono"),
        maxRisk ? riskBadge(maxRisk) : badge("risk —", "mono"),
        permissions.requires_approval === true
          ? badge("approval required", "badge-warn")
          : badge("no approval required", "badge-ok"),
      ),
      el("div", {
        class: "small-note mt-2",
        text: "Declared envelope only. Activation does not pre-approve any step or make a future run bypass policy.",
      }),
    ),
    el(
      "section",
      { class: "skill-detail-section" },
      el(
        "div",
        { class: "row" },
        el("h3", { class: "section-title", text: "Steps" }),
        badge(String(steps.length), "mono"),
      ),
      steps.length
        ? el("div", { class: "skill-steps", role: "list" }, steps.map(renderSkillStep))
        : el("p", { class: "small-note mt-2", text: "This version has no steps." }),
    ),
  );
  replaceModalBody([body]);

  const foot = opened.modal.querySelector(".modal-foot");
  if (!foot) return;
  const remoteTitle = "Changing skills is available only from the local console.";
  const actionButtons = [
    button("Use skill", () => openSkillReuseDialog(skill), {
      size: "sm",
      variant: skill.state === "active" ? "primary" : "quiet",
      title:
        skill.state === "active"
          ? "Start a new task guided by this reviewed skill"
          : "Only active skill versions can start tasks",
    }),
  ];
  if (skill.state === "draft") {
    actionButtons.push(
      button("Edit", () => openSkillEditDialog(skill), {
        size: "sm",
        variant: "quiet",
        disabled: !state.isLocal,
        title: state.isLocal
          ? "Edit this draft's name and description"
          : remoteTitle,
      }),
    );
    actionButtons.push(
      button(
        "Activate",
        (event) =>
          runDetailSkillAction(opened, skill, error, event.currentTarget, "skills.activate", "activate"),
        {
          size: "sm",
          variant: "primary",
          disabled: !state.isLocal,
          title: state.isLocal
            ? "Make this draft the current version for its lineage"
            : remoteTitle,
        },
      ),
    );
  }
  if (skill.state === "draft" || skill.state === "active") {
    actionButtons.push(
      button(
        "Archive",
        (event) =>
          runDetailSkillAction(opened, skill, error, event.currentTarget, "skills.archive", "archive"),
        {
          size: "sm",
          variant: "quiet",
          disabled: !state.isLocal,
          title: state.isLocal
            ? "Keep this version for history but stop treating it as current"
            : remoteTitle,
        },
      ),
    );
  }
  if (skill.state === "active" || skill.state === "archived") {
    actionButtons.push(
      button(
        "New version",
        (event) =>
          runDetailSkillAction(
            opened,
            skill,
            error,
            event.currentTarget,
            "skills.new_version",
            "new-version",
          ),
        {
          size: "sm",
          variant: "quiet",
          disabled: !state.isLocal,
          title: state.isLocal
            ? "Fork the next draft version from this one"
            : remoteTitle,
        },
      ),
    );
  }
  foot.replaceChildren(
    ...[
      button("Close", () => closeModal(), { variant: "quiet" }),
      el("span", { class: "spacer" }),
      ...actionButtons,
      state.isLocal ? null : localOnlyTag(),
    ].filter(Boolean),
  );
}

function openSkillReuseDialog(skill) {
  const blockReason = skillReuseBlockReason(skill);
  const active = blockReason === null;
  const formError = el("div", { class: "field-error", role: "alert" });
  const input = textareaField({
    placeholder: "What should the new task accomplish?",
    required: true,
    name: "skill_reuse_input",
    rows: 4,
    maxlength: 100000,
    ariaLabel: "Task input for the guided task",
  });
  const activeProjects = state.projects.filter((project) => project?.status === "active");
  const projectSelect = el(
    "select",
    { class: "select", name: "skill_reuse_project", disabled: !activeProjects.length },
    [
      el("option", {
        value: "",
        text: activeProjects.length ? "No project" : "No active projects",
      }),
      ...activeProjects.map((project) =>
        el("option", { value: project.id, text: `${project.name || project.id}` }),
      ),
    ],
  );
  const deviceInput = inputField({
    placeholder: "dev_… (optional)",
    name: "skill_reuse_device",
    ariaLabel: "Optional device id",
  });
  const statusNote = active
    ? el("p", {
        class: "small-note",
        text: "The skill's tool names and step summaries guide the new task. Nothing is replayed: policy, approvals and failure fallback behave exactly like a normal task.",
      })
    : el("p", {
        class: "field-error",
        text: blockReason,
      });
  const submit = button("Use skill", () => submitSkillReuse(), {
    variant: "primary",
    disabled: !active,
  });
  const body = el(
    "div",
    { class: "form-grid" },
    el("div", { class: "span-all" }, statusNote),
    el(
      "div",
      { class: "span-all" },
      field(
        "Task input",
        input,
        "Required. The skill guides the work, but this input defines the concrete goal.",
      ),
    ),
    el(
      "div",
      {},
      field(
        "Project",
        projectSelect,
        "Optional. Project policy supplies autonomy and risk defaults; the skill's own project is never inherited automatically.",
      ),
    ),
    el(
      "div",
      {},
      field(
        "Device",
        deviceInput,
        "Optional. Bind the task to a registered device id; leave blank for the default routing.",
      ),
    ),
    el("div", { class: "form-actions span-all" }, formError),
  );
  openModal({
    title: "Use skill",
    subtitle: `${skill?.name || skill?.id || "Skill"} · ${skillVersionLabel(skill)}`,
    body,
    foot: [button("Cancel", () => closeModal(), { variant: "quiet" }), submit],
  });

  async function submitSkillReuse() {
    formError.textContent = "";
    if (!active) {
      formError.textContent = "Only active skill versions can start tasks.";
      return;
    }
    const inputValue = input.value.trim();
    if (!inputValue) {
      formError.textContent = "Enter what the guided task should do.";
      input.focus();
      return;
    }
    const device = deviceInput.value.trim();
    setBusy(submit, true);
    try {
      const result = await client.rpc("skills.reuse", {
        skill_id: skill.id,
        input: inputValue,
        project_id: projectSelect.value || undefined,
        device: device || undefined,
      });
      const task = result?.task || null;
      if (!task?.id) {
        throw new ClientError({
          code: 50001,
          kind: "internal_error",
          message: "The server did not return the guided task.",
          localOnly: false,
          authRequired: false,
        });
      }
      mergeTask(task);
      state.eventsByTask[task.id] = [];
      closeModal();
      const notice = `Task ${task.id} started from skill “${skill.name || skill.id}” ${skillVersionLabel(skill)}.`;
      setNotice(notice);
      announce(notice);
      navigate(taskHref(task.id));
    } catch (error) {
      setBusy(submit, false);
      const info = extractInfo(error);
      if (info.authRequired) return;
      formError.textContent = info.message;
    }
  }
}

async function runDetailSkillAction(opened, skill, error, btn, method, kind) {
  if (!state.isLocal) return;
  error.textContent = "";
  setBusy(btn, true);
  try {
    const result = await client.rpc(method, { skill_id: skill.id });
    const updated = result?.skill || null;
    if (updated) upsertSkill(updated);
    await refreshSkillsQuietly();
    let notice = "Skill updated.";
    if (kind === "activate") {
      notice = `Skill “${skill.name}” ${skillVersionLabel(updated || skill)} activated. Other active versions in this lineage were archived.`;
    } else if (kind === "archive") {
      notice = `Skill “${skill.name}” ${skillVersionLabel(updated || skill)} archived.`;
    } else if (kind === "new-version") {
      notice = updated
        ? `Draft ${skillVersionLabel(updated)} created. Edit and activate it when ready.`
        : "New skill draft created.";
    }
    setNotice(notice);
    announce(notice);
    renderAll({ force: true });
    const nextId =
      kind === "new-version" && updated?.id ? updated.id : skill.id;
    if (opened.token === modalToken) {
      await renderSkillDetailFromServer(opened, nextId);
    }
  } catch (err) {
    setBusy(btn, false);
    const info = extractInfo(err);
    if (info.authRequired) return;
    error.textContent = info.message;
    if (info.localOnly) {
      error.append(
        el("div", {
          class: "local-only-note",
          text: "Changing skills is available only from the local console.",
        }),
      );
    }
  }
}

function openSkillEditDialog(skill) {
  if (!state.isLocal) {
    state.localOnlyNotice = "Editing skills is available only from the local desktop console.";
    renderAll({ force: true });
    return;
  }
  if (skill.state !== "draft") {
    setNotice("Only draft skill versions can be edited. Create a new version first.");
    renderAll({ force: true });
    return;
  }
  const formError = el("div", { class: "field-error", role: "alert" });
  const stepCount = skillStepRows(skill.steps).length;
  const name = inputField({
    placeholder: "Release checklist",
    required: true,
    name: "skill_name",
    maxlength: 200,
    value: skill.name || "",
  });
  const description = textareaField({
    placeholder: "What this skill does and when to reuse it.",
    name: "skill_description",
    rows: 4,
    maxlength: 8000,
    value: skill.description || "",
  });
  const submit = button("Save changes", () => submitSkillEdit(), { variant: "primary" });
  const form = el(
    "form",
    { class: "form-grid", novalidate: true },
    el("div", { class: "span-all" }, field("Name", name, "Required. Up to 200 characters.")),
    el(
      "div",
      { class: "span-all" },
      field(
        "Description",
        description,
        "Optional. Leave blank to clear the description; up to 8000 characters.",
      ),
    ),
    el(
      "div",
      { class: "span-all skill-edit-readonly" },
      el(
        "div",
        { class: "row" },
        el("span", { class: "field-label", text: "Steps" }),
        badge(`${stepCount} step${stepCount === 1 ? "" : "s"}`, "mono"),
        badge(`read-only`, "badge-warn"),
      ),
      el("p", {
        class: "small-note mt-2",
        text: "Step editing is not available in this console. Use the skills.update API to replace steps (or sbot skills update for name/description), then activate a new version when ready.",
      }),
    ),
    el("div", { class: "form-actions span-all" }, submit, formError),
  );
  const submitSkillEdit = async () => {
    formError.textContent = "";
    const nameValue = name.value.trim();
    if (!nameValue) {
      formError.textContent = "Skill name is required.";
      name.focus();
      return;
    }
    setBusy(submit, true);
    try {
      const result = await client.rpc("skills.update", {
        skill_id: skill.id,
        name: nameValue,
        description: description.value.trim(),
      });
      const updated = result?.skill || null;
      if (updated) upsertSkill(updated);
      await refreshSkillsQuietly();
      closeModal();
      const notice = updated
        ? `Skill draft “${updated.name}” updated.`
        : "Skill draft updated.";
      setNotice(notice);
      announce(notice);
      renderAll({ force: true });
      if (updated?.id) openSkillDetail(updated.id);
      else openSkillDetail(skill.id);
    } catch (err) {
      setBusy(submit, false);
      const info = extractInfo(err);
      if (info.authRequired) return;
      formError.textContent = info.message;
      if (info.localOnly) {
        formError.append(
          el("div", {
            class: "local-only-note",
            text: "Editing skills is available only from the local console.",
          }),
        );
      }
    }
  };
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    submitSkillEdit();
  });
  openModal({
    title: "Edit skill draft",
    subtitle: `${skill.name || skill.id} · ${skillVersionLabel(skill)}`,
    body: form,
    foot: [button("Cancel", () => closeModal(), { variant: "quiet" }), submit],
  });
}

/* -------------------------------------------------------- subscriptions */

const SUBSCRIPTION_FILTERS = Object.freeze([
  Object.freeze({ value: "all", label: "All" }),
  Object.freeze({ value: "active", label: "Active" }),
  Object.freeze({ value: "muted", label: "Muted" }),
  Object.freeze({ value: "archived", label: "Archived" }),
]);

function renderSubscriptionsScreen() {
  const nodes = [
    screenHead(
      "Follow",
      "Subscriptions",
      "Followed threads, PRs, mail threads and group topics. Activity arrives from inbound triggers; SBOT never polls the provider.",
      [
        button("New subscription", openSubscriptionCreateDialog, {
          variant: "primary",
          size: "sm",
        }),
      ],
    ),
  ];
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, state.subscriptions.length > 0)) return nodes;

  const filter = state.subscriptionFilter || "all";
  const rows = filterSubscriptions(state.subscriptions, filter);
  const counts = { all: state.subscriptions.length };
  for (const item of state.subscriptions) {
    const key = String(item?.state || "");
    if (key) counts[key] = (counts[key] || 0) + 1;
  }
  const filterSelect = el(
    "select",
    {
      class: "select",
      "aria-label": "Filter subscriptions by state",
      onChange: (event) => {
        state.subscriptionFilter = event.target.value;
        renderAll({ force: true });
      },
    },
    SUBSCRIPTION_FILTERS.map((option) =>
      el("option", {
        value: option.value,
        text: `${option.label}${counts[option.value] ? ` (${counts[option.value]})` : ""}`,
        selected: option.value === filter,
      }),
    ),
  );
  nodes.push(
    el(
      "div",
      { class: "card card--flat row subscription-toolbar" },
      el("label", { class: "row" }, el("span", { class: "field-label", text: "State" }), filterSelect),
      el("span", { class: "spacer" }),
      el("span", {
        class: "small-note",
        text: `Showing ${rows.length} of ${state.subscriptions.length}`,
      }),
      state.isLocal ? null : localOnlyTag(),
    ),
  );

  if (!rows.length) {
    nodes.push(
      emptyBlock(
        state.subscriptions.length ? "No subscriptions match this filter" : "No subscriptions yet",
        state.subscriptions.length
          ? "Choose another state or create a new subscription."
          : "Follow an external thread, PR, mail thread or group topic to track its activity and direct-pass status here.",
        [button("New subscription", openSubscriptionCreateDialog, { size: "sm" })],
      ),
    );
    return nodes;
  }

  nodes.push(
    el(
      "div",
      { class: "statelist", role: "list" },
      rows.map((view) => renderSubscriptionCard(view)),
    ),
  );
  return nodes;
}

function renderSubscriptionCard(view) {
  const subscription = view;
  const stateName = String(subscription.state || "");
  const stateLabel = subscriptionStateLabel(stateName);
  const kindLabel = subscriptionKindLabel(subscription.kind);
  const label = String(subscription.label || "").trim();
  const target = String(subscription.target || "").trim() || subscription.id;
  const title = label || target;
  const threadId = typeof subscription.thread_id === "string" ? subscription.thread_id : null;
  const taskId = typeof view.task_id === "string" ? view.task_id : null;
  const directPass = view.direct_pass === true && Boolean(taskId);
  const lastActivity = subscription.last_activity_at
    ? formatRelativeTime(subscription.last_activity_at)
    : "No activity yet";

  const actions = [];
  if (state.isLocal) {
    if (stateName === "active") {
      actions.push(
        button("Mute", (event) => updateSubscriptionState(subscription.id, "muted", event.currentTarget), {
          size: "sm",
          variant: "quiet",
        }),
      );
    } else {
      actions.push(
        button(
          stateName === "archived" ? "Activate" : "Unmute",
          (event) => updateSubscriptionState(subscription.id, "active", event.currentTarget),
          { size: "sm", variant: "quiet" },
        ),
      );
    }
    if (stateName !== "archived") {
      actions.push(
        button("Archive", (event) => updateSubscriptionState(subscription.id, "archived", event.currentTarget), {
          size: "sm",
          variant: "quiet",
        }),
      );
    }
    actions.push(
      button("Delete", (event) => deleteSubscription(subscription, event.currentTarget), {
        size: "sm",
        variant: "danger",
      }),
    );
  } else {
    actions.push(localOnlyTag());
  }

  return el(
    "article",
    { class: "receipt-card subscription-card", role: "listitem" },
    el(
      "div",
      { class: "card-head" },
      el(
        "div",
        {},
        el("div", { class: "card-title", text: title, title }),
        el(
          "div",
          { class: "card-sub" },
          el("span", { class: "mono", text: kindLabel }),
          label ? el("span", { text: ` · ${target}` }) : null,
        ),
      ),
      el("span", { class: "spacer" }),
      badge(stateLabel, `badge-state state-${stateName.replace(/[^a-z0-9_]/gi, "_")}`),
    ),
    el(
      "div",
      { class: "chips mt-2" },
      chip("kind", kindLabel),
      chip("thread", threadId ? truncate(threadId, 22) : "unlinked"),
      chip("activity", lastActivity),
    ),
    el(
      "div",
      { class: "row mt-3" },
      directPass
        ? badge("direct pass", "badge-ok", "This thread currently routes new messages to an active task")
        : badge("no active task", "mono", "No active task is bound to this thread right now"),
      taskId ? el("a", { class: "btn btn-ghost btn-sm", href: taskHref(taskId), text: "Open active task" }) : null,
      threadId
        ? button("Open thread", () => openThreadDetail(threadId), {
            size: "sm",
            variant: "quiet",
            title: "Tasks, recent triggers, subscriptions and the context graph for this thread",
          })
        : null,
      el("span", { class: "spacer" }),
      ...actions,
    ),
  );
}

async function updateSubscriptionState(subscriptionId, nextState, btn) {
  setBusy(btn, true);
  try {
    const result = await client.rpc("subscriptions.update", {
      subscription_id: subscriptionId,
      state: nextState,
    });
    const updated = result?.subscription;
    if (updated?.id) {
      state.subscriptions = state.subscriptions.map((row) =>
        row.id === updated.id
          ? { ...row, ...updated, direct_pass: row.direct_pass, task_id: row.task_id }
          : row,
      );
    }
    setNotice(`Subscription ${subscriptionStateLabel(nextState).toLowerCase()}.`);
    await loadRoute({ quiet: true });
  } catch (error) {
    setBusy(btn, false);
    reportError(error);
  }
}

async function deleteSubscription(subscription, btn) {
  const target = subscription.label || subscription.target || subscription.id;
  const confirmed = await confirmDialog({
    title: "Delete subscription?",
    body: `“${target}” will no longer be tracked. The event log keeps the audit trail.`,
    confirmLabel: "Delete",
    danger: true,
  });
  if (!confirmed) return;
  setBusy(btn, true);
  try {
    await client.rpc("subscriptions.delete", { subscription_id: subscription.id });
    setNotice("Subscription deleted.");
    await loadRoute({ quiet: true });
  } catch (error) {
    setBusy(btn, false);
    reportError(error);
  }
}

function openSubscriptionCreateDialog() {
  const kind = el(
    "select",
    { class: "select", name: "kind", "aria-label": "Subscription kind" },
    SUBSCRIPTION_KINDS.map((option) =>
      el("option", { value: option.value, text: option.label, title: option.hint }),
    ),
  );
  const target = inputField({
    placeholder: "acme/repo#42 or mail/thread-1",
    name: "target",
    spellcheck: "false",
    maxlength: 2048,
    required: true,
    ariaLabel: "Subscription target",
  });
  const thread = inputField({
    placeholder: "th_… (optional)",
    name: "thread_id",
    spellcheck: "false",
    maxlength: 64,
    ariaLabel: "Local thread id",
  });
  const label = inputField({
    placeholder: "Release watch (optional)",
    name: "label",
    maxlength: 200,
    ariaLabel: "Subscription label",
  });
  const error = el("div", { class: "field-error", role: "alert" });
  const submit = button("Subscribe", async () => {
    error.textContent = "";
    const draft = {
      kind: kind.value,
      target: target.value,
      thread_id: thread.value,
      label: label.value,
    };
    const problem = validateSubscriptionDraft(draft);
    if (problem) {
      error.textContent = problem;
      return;
    }
    setBusy(submit, true);
    try {
      await client.rpc("subscriptions.create", {
        workspace_id: state.workspaceId,
        kind: draft.kind,
        target: draft.target.trim(),
        thread_id: draft.thread_id.trim() || undefined,
        label: draft.label.trim() || undefined,
      });
      closeModal();
      setNotice("Subscription created.");
      await loadRoute({ quiet: true });
    } catch (err) {
      setBusy(submit, false);
      const info = extractInfo(err);
      if (info.authRequired) {
        closeModal();
        handleAuthLost(info);
        return;
      }
      error.textContent = info.message;
      if (info.localOnly) {
        error.append(
          el("div", {
            class: "local-only-note",
            text: "This action is available only from the local desktop console.",
          }),
        );
      }
    }
  }, { variant: "primary" });

  openModal({
    title: "New subscription",
    subtitle: "Activity is driven by inbound triggers; no provider polling is started.",
    body: [
      field("Kind", kind, "What the target key identifies."),
      field("Target", target, "External key owned by the provider, for example acme/repo#42."),
      field(
        "Thread id (optional)",
        thread,
        "Links this subscription to a local thread so the list can compute direct-pass status.",
      ),
      field("Label (optional)", label, "Shown in the console instead of the raw target."),
      error,
    ],
    foot: [button("Cancel", () => closeModal(), { variant: "quiet" }), submit],
  });
}

/* -------------------------------------------------------------- threads */

function renderThreadScreen(threadId) {
  const detail =
    state.threadDetail && state.threadDetail.thread?.id === threadId
      ? state.threadDetail
      : null;
  const title =
    detail?.thread?.title || detail?.thread?.external_id || threadId || "Thread";
  const nodes = [
    screenHead(
      "Thread",
      title,
      "One read-only view of a thread: attached workspace tasks, recent inbound triggers, subscriptions and the context graph.",
      [
        el("a", {
          class: "btn btn-ghost btn-sm",
          href: "#/subscriptions",
          text: "Subscriptions",
        }),
      ],
    ),
  ];
  nodes.push(...screenAlerts());
  if (!threadId) {
    nodes.push(emptyBlock("No thread selected", "Open a subscription with a linked thread to view it."));
    return nodes;
  }
  if (loadingOrError(nodes, Boolean(detail))) return nodes;
  if (!detail) {
    nodes.push(emptyBlock("Thread not found", "The thread may have been deleted or belongs to another workspace."));
    return nodes;
  }
  nodes.push(
    renderThreadDetail(detail, null, () =>
      loadRoute({ quiet: false, forceRender: true }),
    ),
  );
  return nodes;
}

function openThreadDetail(threadId) {
  const dialog = openModal({
    title: "Thread",
    subtitle: truncate(threadId, 32),
    wide: true,
    body: loadingBlock("Loading thread"),
    foot: [
      button("Refresh", () => load(), { size: "sm", variant: "quiet" }),
      button("Close", () => closeModal(), { variant: "quiet" }),
    ],
  });
  const token = dialog.token;

  async function load() {
    if (token !== modalToken) return;
    replaceModalBody(loadingBlock("Loading thread"));
    try {
      const result = await client.rpc("threads.get", { thread_id: threadId });
      if (token !== modalToken) return;
      replaceModalBody(renderThreadDetail(result, token, load));
    } catch (error) {
      if (token !== modalToken) return;
      const info = extractInfo(error);
      if (info.authRequired) {
        closeModal();
        handleAuthLost(info);
        return;
      }
      replaceModalBody(errorBlock(info, load));
    }
  }

  load();
}

function renderThreadDetail(result, token, reload) {
  const thread = result?.thread && typeof result.thread === "object" ? result.thread : null;
  if (!thread || typeof thread.id !== "string" || !thread.id) {
    return errorBlock({ message: "The thread response was empty or malformed." });
  }
  const tasks = Array.isArray(result.tasks)
    ? result.tasks.filter(
        (task) => task && typeof task === "object" && typeof task.id === "string" && task.id,
      )
    : [];
  const triggers = Array.isArray(result.triggers)
    ? result.triggers.filter((trigger) => trigger && typeof trigger === "object")
    : [];
  const subscriptions = Array.isArray(result.subscriptions)
    ? result.subscriptions.filter(
        (subscription) =>
          subscription &&
          typeof subscription === "object" &&
          typeof subscription.id === "string" &&
          subscription.id,
      )
    : [];
  const summary = threadTaskSummary(tasks);
  const directPassTaskId =
    typeof result.direct_pass_task === "string" ? result.direct_pass_task : null;
  const activeTask =
    tasks.find((task) => task.id === directPassTaskId) ||
    tasks.find((task) => !isTerminalTaskState(task.state)) ||
    null;
  const graphTask = activeTask || tasks[0] || null;
  const project =
    result.project && typeof result.project === "object" && result.project.id
      ? result.project
      : null;
  const channel =
    result.channel && typeof result.channel === "object" ? result.channel : null;
  const title = String(thread.title || thread.external_id || thread.id);
  const createdAt = thread.created_at;

  const header = el(
    "section",
    { class: "card card--flat" },
    el(
      "div",
      { class: "card-head" },
      el(
        "div",
        {},
        el("div", { class: "card-title", text: title, title }),
        el("div", {
          class: "card-sub",
          text: `${thread.id} · ${thread.external_id || "no external id"}`,
        }),
      ),
      el("span", { class: "spacer" }),
      directPassTaskId
        ? badge("direct pass", "badge-ok", "This thread currently routes new messages to an active task")
        : badge("no active task", "mono", "No active task is bound to this thread right now"),
    ),
    el(
      "div",
      { class: "chips mt-2" },
      chip("channel", channel ? `${channel.kind || "unknown"} · ${channel.id || thread.channel_id}` : thread.channel_id || "unknown"),
      chip("created", formatRelativeTime(createdAt)),
      chip("tasks", `${summary.total} · ${summary.active} active · latest ${summary.latestLabel}`),
    ),
    el(
      "div",
      { class: "row mt-3" },
      directPassTaskId
        ? el("a", {
            class: "btn btn-ghost btn-sm",
            href: taskHref(directPassTaskId),
            text: "Open active task",
          })
        : null,
      project
        ? el("a", {
            class: "btn btn-ghost btn-sm",
            href: projectHref(project.id),
            text: `Project: ${project.name || project.id}`,
          })
        : null,
      graphTask
        ? button("Context graph", () => openContextGraph(graphTask), {
            size: "sm",
            variant: "quiet",
            title: "Project the read-only context graph around the active or newest task",
          })
        : null,
      el("span", { class: "spacer" }),
      el("a", {
        class: "btn btn-ghost btn-sm",
        href: "#/subscriptions",
        text: "All subscriptions",
      }),
    ),
    el("div", {
      class: "small-note mt-2",
      text: createdAt ? `Created ${formatTimestamp(createdAt)}` : "",
    }),
  );

  const tasksSection = el(
    "section",
    { class: "card mt-3" },
    el(
      "div",
      { class: "card-head" },
      el("div", { class: "card-title", text: "Tasks" }),
      el("span", { class: "spacer" }),
      badge(String(tasks.length), "mono"),
    ),
    tasks.length
      ? el(
          "div",
          { class: "table-wrap mt-2" },
          el(
            "table",
            { class: "data-table" },
            el(
              "thead",
              {},
              el(
                "tr",
                {},
                ["Task", "State", "Created", "Ended"].map((heading) =>
                  el("th", { scope: "col", text: heading }),
                ),
              ),
            ),
            el(
              "tbody",
              {},
              tasks.map((task) =>
                el(
                  "tr",
                  {},
                  el(
                    "td",
                    {},
                    el("a", {
                      class: "mono",
                      href: taskHref(task.id),
                      text: task.title || task.id,
                      title: task.id,
                    }),
                  ),
                  el("td", {}, stateBadge(task.state)),
                  el("td", {
                    class: "mono",
                    text: formatRelativeTime(task.created_at),
                    title: formatTimestamp(task.created_at),
                  }),
                  el("td", {
                    class: "mono",
                    text: task.ended_at ? formatRelativeTime(task.ended_at) : "—",
                    title: task.ended_at ? formatTimestamp(task.ended_at) : undefined,
                  }),
                ),
              ),
            ),
          ),
        )
      : el("p", {
          class: "small-note mt-2",
          text: "No workspace task is attached to this thread yet.",
        }),
  );

  const triggersSection = el(
    "section",
    { class: "card mt-3" },
    el(
      "div",
      { class: "card-head" },
      el(
        "div",
        {},
        el("div", { class: "card-title", text: "Recent triggers" }),
        el("div", {
          class: "small-note",
          text: "Inbound text is untrusted. Rendered as plain text, last 50 triggers, clipped to 500 characters.",
        }),
      ),
      el("span", { class: "spacer" }),
      badge("untrusted input", "badge-warn"),
      badge(String(triggers.length), "mono"),
    ),
    triggers.length
      ? el(
          "div",
          { class: "statelist mt-2", role: "list" },
          triggers.map((trigger) => {
            const preview = threadTriggerPreview(trigger);
            return el(
              "div",
              { class: "card card--flat", role: "listitem" },
              el(
                "div",
                { class: "row" },
                badge(preview.actor, "mono", "Trigger actor"),
                el("span", {
                  class: "small-note",
                  text: preview.timeLabel,
                  title: formatTimestamp(preview.receivedAt),
                }),
                preview.externalId
                  ? el("span", { class: "mono small-note", text: preview.externalId })
                  : null,
                el("span", { class: "spacer" }),
                preview.clipped ? badge("clipped", "badge-warn", "Only an excerpt is shown") : null,
              ),
              el("div", { class: "mt-1", text: preview.excerpt }),
            );
          }),
        )
      : el("p", {
          class: "small-note mt-2",
          text: "No triggers have been received for this thread.",
        }),
  );

  const subscriptionsSection = el(
    "section",
    { class: "card mt-3" },
    el(
      "div",
      { class: "card-head" },
      el("div", { class: "card-title", text: "Subscriptions" }),
      el("span", { class: "spacer" }),
      badge(String(subscriptions.length), "mono"),
      state.isLocal ? null : localOnlyTag(),
    ),
    subscriptions.length
      ? el(
          "div",
          { class: "table-wrap mt-2" },
          el(
            "table",
            { class: "data-table" },
            el(
              "thead",
              {},
              el(
                "tr",
                {},
                ["Kind", "State", "Label", "Target", "Actions"].map((heading) =>
                  el("th", { scope: "col", text: heading }),
                ),
              ),
            ),
            el(
              "tbody",
              {},
              subscriptions.map((subscription) => {
                const stateName = String(subscription.state || "");
                const actions = [];
                if (state.isLocal) {
                  if (stateName === "active") {
                    actions.push(
                      button(
                        "Mute",
                        (event) =>
                          updateThreadSubscription(
                            subscription.id,
                            "muted",
                            event.currentTarget,
                            token,
                            reload,
                          ),
                        { size: "sm", variant: "quiet" },
                      ),
                    );
                  } else {
                    actions.push(
                      button(
                        stateName === "archived" ? "Activate" : "Unmute",
                        (event) =>
                          updateThreadSubscription(
                            subscription.id,
                            "active",
                            event.currentTarget,
                            token,
                            reload,
                          ),
                        { size: "sm", variant: "quiet" },
                      ),
                    );
                  }
                  if (stateName !== "archived") {
                    actions.push(
                      button(
                        "Archive",
                        (event) =>
                          updateThreadSubscription(
                            subscription.id,
                            "archived",
                            event.currentTarget,
                            token,
                            reload,
                          ),
                        { size: "sm", variant: "quiet" },
                      ),
                    );
                  }
                }
                actions.push(
                  el("a", {
                    class: "btn btn-ghost btn-sm",
                    href: "#/subscriptions",
                    text: "Manage",
                  }),
                );
                return el(
                  "tr",
                  {},
                  el("td", { class: "mono", text: subscriptionKindLabel(subscription.kind) }),
                  el("td", {}, badge(subscriptionStateLabel(stateName), `badge-state state-${stateName.replace(/[^a-z0-9_]/gi, "_")}`)),
                  el("td", { text: subscription.label || "—" }),
                  el("td", { class: "mono", text: subscription.target || "—" }),
                  el("td", {}, el("div", { class: "row" }, ...actions)),
                );
              }),
            ),
          ),
        )
      : el("p", {
          class: "small-note mt-2",
          text: "No subscription is bound to this thread. Create one from the Subscriptions screen to track activity.",
        }),
  );

  return el(
    "div",
    { class: "thread-detail" },
    header,
    tasksSection,
    triggersSection,
    subscriptionsSection,
    el("div", {
      class: "small-note mt-3",
      text: `Read-only aggregate from threads.get${result.generated_at ? ` · generated ${formatRelativeTime(result.generated_at)}` : ""}. Trigger text and actor labels come from inbound channels.`,
    }),
  );
}

async function updateThreadSubscription(subscriptionId, nextState, btn, token, reload) {
  setBusy(btn, true);
  try {
    await client.rpc("subscriptions.update", {
      subscription_id: subscriptionId,
      state: nextState,
    });
    if (token !== null && token !== modalToken) return;
    setNotice(`Subscription ${subscriptionStateLabel(nextState).toLowerCase()}.`);
    await reload();
  } catch (error) {
    if (token !== null && token !== modalToken) return;
    setBusy(btn, false);
    reportError(error);
  }
}

/* --------------------------------------------------------------- watches */

function watchSafeKey(value) {
  const key = String(value ?? "")
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9_-]+/g, "-");
  return key || "unknown";
}

function watchCooldownLabel(secs) {
  const value = Number(secs);
  if (!Number.isFinite(value) || value <= 0) return "None";
  return formatDuration(value * 1000);
}

function watchHourlyCapLabel(cap) {
  const value = Number(cap);
  if (!Number.isFinite(value) || value <= 0) return "No hourly cap";
  return `${value}/h cap`;
}

function watchHitReason(hit) {
  const payload = hit?.payload;
  if (!payload || typeof payload !== "object" || Array.isArray(payload)) return "";
  return String(payload.reason ?? "").trim();
}

function watchToggle(watch) {
  const name = String(watch?.name || "").trim() || watch?.id || "watch";
  const enabled = watch?.enabled === true;
  return el(
    "button",
    {
      type: "button",
      class: ["watch-toggle", enabled ? "is-on" : ""].filter(Boolean).join(" "),
      role: "switch",
      "aria-checked": enabled ? "true" : "false",
      "aria-label": `${enabled ? "Disable" : "Enable"} ${name}`,
      disabled: !state.isLocal,
      title: state.isLocal ? "Toggle this watch" : "Changing watches is local-only",
      onClick: async (event) => {
        const control = event.currentTarget;
        setBusy(control, true);
        try {
          await client.rpc("watches.update", { watch_id: watch.id, enabled: !enabled });
          setNotice(`“${name}” ${enabled ? "disabled" : "enabled"}.`);
          await loadRoute({ quiet: true, forceRender: true });
        } catch (error) {
          setBusy(control, false);
          reportError(error);
        }
      },
    },
    el(
      "span",
      { class: "watch-toggle-track", "aria-hidden": "true" },
      el("span", { class: "watch-toggle-thumb" }),
    ),
    el("span", { class: "watch-toggle-label", text: enabled ? "On" : "Off" }),
  );
}

function renderWatchRow(watch) {
  const id = String(watch?.id || "");
  const name = String(watch?.name || "").trim() || id || "Untitled watch";
  const actionKey = watchSafeKey(watch?.action);
  const summary = watchConditionSummary(watch?.condition);
  const updatedAt = watch?.updated_at || watch?.created_at;
  const actions = el(
    "div",
    { class: "card-actions watch-row-actions" },
    button("Edit", () => openWatchEditor(watch), {
      size: "sm",
      variant: "quiet",
      disabled: !state.isLocal,
      title: state.isLocal ? "Edit this watch" : "Editing watches is local-only",
    }),
    button("Test", () => openWatchTest(watch), {
      size: "sm",
      variant: "quiet",
      title: "Evaluate synthetic text without side effects",
    }),
    button("Hits", () => openWatchHits(watch), {
      size: "sm",
      variant: "quiet",
      title: "Open the hit history",
    }),
    button("Delete", () => deleteWatch(watch), {
      size: "sm",
      variant: "danger",
      disabled: !state.isLocal,
      title: state.isLocal ? "Delete this watch and its hit log" : "Deleting watches is local-only",
    }),
  );
  return el(
    "tr",
    { class: watch?.enabled === true ? undefined : "is-disabled" },
    el(
      "td",
      { dataset: { label: "Watch" } },
      el("div", { class: "watch-name", text: name, title: name }),
      el("div", { class: "small-note mono", text: id }),
    ),
    el("td", { dataset: { label: "Enabled" } }, watchToggle(watch)),
    el(
      "td",
      { dataset: { label: "Action" } },
      badge(watchActionLabel(watch?.action), `watch-action watch-action-${actionKey}`),
    ),
    el(
      "td",
      { dataset: { label: "Condition" } },
      el("div", { class: "watch-condition", text: summary, title: summary }),
    ),
    el(
      "td",
      { dataset: { label: "Cooldown" } },
      el("span", { class: "small-note mono", text: watchCooldownLabel(watch?.cooldown_secs) }),
      el("div", {
        class: "small-note mono watch-hourly-cap",
        text: watchHourlyCapLabel(watch?.max_hits_per_hour),
      }),
    ),
    el(
      "td",
      { dataset: { label: "Updated" } },
      el("span", {
        class: "small-note",
        text: formatRelativeTime(updatedAt),
        title: formatTimestamp(updatedAt),
      }),
    ),
    el("td", { dataset: { label: "Actions" } }, actions),
  );
}

function renderWatchesScreen() {
  const enabledCount = state.watches.filter((watch) => watch?.enabled === true).length;
  const create = button("Create watch", () => openWatchEditor(null), {
    variant: "primary",
    size: "sm",
    disabled: !state.isLocal,
    title: state.isLocal ? "Create a deterministic watch rule" : "Creating watches is local-only",
  });
  const nodes = [
    screenHead(
      "Monitoring",
      "Watches",
      "Deterministic rules over inbound triggers: notify, auto-task or ignore. Conditions are testable and every hit is logged for replay.",
      [
        button(
          "Refresh",
          async (event) => {
            const btn = event.currentTarget;
            setBusy(btn, true);
            await loadRoute({ quiet: true, forceRender: true });
            setBusy(btn, false);
            setNotice("Watches refreshed.");
            renderAll({ force: true });
          },
          { size: "sm", variant: "quiet" },
        ),
        create,
      ],
    ),
  ];
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, state.watches.length > 0)) return nodes;

  nodes.push(
    el(
      "div",
      { class: "card card--flat row watch-toolbar" },
      el("span", {
        class: "small-note",
        text: `${state.watches.length} watch${state.watches.length === 1 ? "" : "es"} · ${enabledCount} enabled · ${state.watches.length - enabledCount} disabled`,
      }),
      el("span", { class: "spacer" }),
      state.isLocal
        ? el("span", {
            class: "small-note",
            text: "Notify keeps routing; auto task bypasses it; ignore drops the trigger.",
          })
        : localOnlyTag(),
    ),
  );

  if (!state.watches.length) {
    nodes.push(
      emptyBlock(
        "No watches yet",
        "Create a deterministic rule that watches channel kinds, actors and keywords, then notifies, creates a task or ignores the trigger. Test it before enabling.",
        [create],
      ),
    );
    return nodes;
  }

  const sorted = state.watches.slice().sort((a, b) => {
    const at = Date.parse(a?.updated_at || a?.created_at || "") || 0;
    const bt = Date.parse(b?.updated_at || b?.created_at || "") || 0;
    if (bt !== at) return bt - at;
    return String(a?.id || "").localeCompare(String(b?.id || ""));
  });
  const headings = ["Watch", "Enabled", "Action", "Condition", "Cooldown", "Updated", "Actions"];
  nodes.push(
    el(
      "div",
      { class: "table-wrap watch-table-wrap" },
      el(
        "table",
        { class: "data-table watch-table" },
        el(
          "thead",
          {},
          el(
            "tr",
            {},
            headings.map((heading) => el("th", { scope: "col", text: heading })),
          ),
        ),
        el("tbody", {}, sorted.map((watch) => renderWatchRow(watch))),
      ),
    ),
  );
  return nodes;
}

async function deleteWatch(watch) {
  const name = String(watch?.name || "").trim() || watch?.id || "this watch";
  const confirmed = await confirmDialog({
    title: "Delete watch?",
    body: `“${name}” and its hit log will be removed. Existing notifications and tasks are kept.`,
    confirmLabel: "Delete",
    danger: true,
  });
  if (!confirmed) return;
  try {
    await client.rpc("watches.delete", { watch_id: watch.id });
    setNotice("Watch deleted.");
    await loadRoute({ quiet: true, forceRender: true });
  } catch (error) {
    reportError(error);
  }
}

function watchParseTerms(value) {
  const terms = [];
  for (const raw of String(value ?? "").split(",")) {
    const term = raw.trim();
    if (!term) continue;
    if (term.length > WATCH_TERM_LENGTH_MAX) {
      return { error: `Each entry must be ${WATCH_TERM_LENGTH_MAX} characters or fewer.`, terms: [] };
    }
    if (!terms.includes(term)) terms.push(term);
  }
  if (terms.length > WATCH_TERM_MAX) {
    return { error: `Use at most ${WATCH_TERM_MAX} entries.`, terms: [] };
  }
  return { error: null, terms };
}

function openWatchEditor(watch) {
  const editing = Boolean(watch?.id);
  const condition =
    watch?.condition && typeof watch.condition === "object" && !Array.isArray(watch.condition)
      ? watch.condition
      : {};
  const selectedChannels = new Set(
    (Array.isArray(condition.channel_kinds) ? condition.channel_kinds : [])
      .filter((kind) => typeof kind === "string")
      .map((kind) => kind.trim().toLowerCase()),
  );
  const termsValue = (values) =>
    (Array.isArray(values) ? values : [])
      .filter((value) => typeof value === "string")
      .map((value) => value.trim())
      .filter(Boolean)
      .join(", ");

  const name = inputField({
    value: editing ? watch.name || "" : "",
    placeholder: "VIP production alerts",
    name: "watch_name",
    maxlength: WATCH_NAME_MAX,
    required: true,
    ariaLabel: "Watch name",
  });
  const enabled = el("input", {
    type: "checkbox",
    checked: editing ? watch.enabled !== false : true,
  });
  const action = el(
    "select",
    { class: "select", name: "watch_action", "aria-label": "Watch action" },
    WATCH_ACTIONS.map((option) =>
      el("option", {
        value: option.value,
        text: option.label,
        title: option.hint,
        selected: option.value === (editing ? watch.action : "notify"),
      }),
    ),
  );
  const cooldown = inputField({
    type: "number",
    value: String(editing ? Number(watch.cooldown_secs) || 0 : 0),
    min: "0",
    step: "1",
    inputmode: "numeric",
    name: "watch_cooldown",
    ariaLabel: "Cooldown seconds",
  });
  const maxHits = inputField({
    type: "number",
    value: String(editing ? Number(watch.max_hits_per_hour) || 0 : 0),
    min: "0",
    max: String(WATCH_MAX_HITS_PER_HOUR),
    step: "1",
    inputmode: "numeric",
    name: "watch_max_hits_hour",
    ariaLabel: "Maximum hits per hour",
  });
  const actors = inputField({
    value: termsValue(condition.actors),
    placeholder: "alice, bob",
    name: "watch_actors",
    ariaLabel: "Watch actors",
  });
  const keywordsAll = inputField({
    value: termsValue(condition.keywords_all),
    placeholder: "deploy, release",
    name: "watch_keywords_all",
    ariaLabel: "Required keywords",
  });
  const keywordsAny = inputField({
    value: termsValue(condition.keywords_any),
    placeholder: "failed, error",
    name: "watch_keywords_any",
    ariaLabel: "Any keywords",
  });
  const caseInsensitive = el("input", {
    type: "checkbox",
    checked: condition.case_insensitive !== false,
  });
  const channels = el(
    "div",
    { class: "field" },
    el("span", { class: "field-label", text: "Channel kinds" }),
    el(
      "div",
      { class: "watch-channel-grid", role: "group", "aria-label": "Watch channel kinds" },
      WATCH_CHANNEL_KINDS.map((kind) =>
        el(
          "label",
          { class: "checkbox watch-channel-option" },
          el("input", {
            type: "checkbox",
            value: kind.value,
            checked: selectedChannels.has(kind.value),
          }),
          el("span", { text: kind.label }),
        ),
      ),
    ),
    el("span", { class: "field-hint", text: "Leave all unchecked to match any channel." }),
  );
  const error = el("div", { class: "field-error", role: "alert" });
  const save = button(
    editing ? "Save watch" : "Create watch",
    async () => {
      error.textContent = "";
      for (const node of [name, cooldown, maxHits, actors, keywordsAll, keywordsAny]) {
        node.removeAttribute("aria-invalid");
      }
      const fail = (message, node) => {
        error.textContent = message;
        if (node) {
          node.setAttribute("aria-invalid", "true");
          node.focus();
        }
      };
      const nameValue = name.value.trim();
      if (!nameValue) {
        fail("Name is required.", name);
        return;
      }
      if (nameValue.length > WATCH_NAME_MAX) {
        fail(`Name must be ${WATCH_NAME_MAX} characters or fewer.`, name);
        return;
      }
      const cooldownRaw = String(cooldown.value ?? "").trim();
      const cooldownValue = cooldownRaw ? Number(cooldownRaw) : 0;
      if (!Number.isSafeInteger(cooldownValue) || cooldownValue < 0) {
        fail("Cooldown must be a whole number of seconds (0 = none).", cooldown);
        return;
      }
      const maxHitsRaw = String(maxHits.value ?? "").trim();
      const maxHitsValue = maxHitsRaw ? Number(maxHitsRaw) : 0;
      if (
        !Number.isSafeInteger(maxHitsValue) ||
        maxHitsValue < 0 ||
        maxHitsValue > WATCH_MAX_HITS_PER_HOUR
      ) {
        fail(
          `Max hits per hour must be a whole number from 0 to ${WATCH_MAX_HITS_PER_HOUR} (0 = unlimited).`,
          maxHits,
        );
        return;
      }
      const parsedActors = watchParseTerms(actors.value);
      if (parsedActors.error) {
        fail(`Actors: ${parsedActors.error}`, actors);
        return;
      }
      const parsedAll = watchParseTerms(keywordsAll.value);
      if (parsedAll.error) {
        fail(`Required keywords: ${parsedAll.error}`, keywordsAll);
        return;
      }
      const parsedAny = watchParseTerms(keywordsAny.value);
      if (parsedAny.error) {
        fail(`Any keywords: ${parsedAny.error}`, keywordsAny);
        return;
      }
      const channelKinds = [...channels.querySelectorAll("input[type=checkbox]:checked")].map(
        (input) => input.value,
      );
      const payload = {
        name: nameValue,
        condition: {
          channel_kinds: channelKinds,
          actors: parsedActors.terms,
          keywords_all: parsedAll.terms,
          keywords_any: parsedAny.terms,
          case_insensitive: caseInsensitive.checked,
        },
        action: action.value,
        cooldown_secs: cooldownValue,
        max_hits_per_hour: maxHitsValue,
        enabled: enabled.checked,
      };
      setBusy(save, true);
      try {
        if (editing) {
          await client.rpc("watches.update", { watch_id: watch.id, ...payload });
        } else {
          await client.rpc("watches.create", {
            workspace_id: state.workspaceId || undefined,
            ...payload,
          });
        }
        closeModal();
        setNotice(editing ? "Watch updated." : "Watch created.");
        await loadRoute({ quiet: true, forceRender: true });
      } catch (err) {
        setBusy(save, false);
        const info = extractInfo(err);
        if (info.authRequired) {
          closeModal();
          handleAuthLost(info);
          return;
        }
        error.textContent = info.message;
        if (info.localOnly) {
          error.append(
            el("div", {
              class: "local-only-note",
              text: "Creating and editing watches is available only from the local desktop console.",
            }),
          );
        }
      }
    },
    { variant: "primary" },
  );

  const body = el(
    "div",
    { class: "form-grid watch-form" },
    el("div", { class: "span-all" }, field("Name", name, "Shown in notifications and auto-created task titles.")),
    field("Action", action, "Notify keeps routing; auto task bypasses the router; ignore drops the trigger."),
    field("Cooldown seconds", cooldown, "0 = no cooldown. Cooldown counts from the latest hit, including suppressed hits."),
    field(
      "Max hits per hour",
      maxHits,
      "0 = unlimited. Counts actionable hits (notified, task created, ignored) in the last rolling hour; suppressed hits never consume the cap.",
    ),
    el(
      "div",
      { class: "span-all row watch-form-switches" },
      el("label", { class: "checkbox" }, enabled, el("span", { text: "Enabled" })),
      el("label", { class: "checkbox" }, caseInsensitive, el("span", { text: "Case-insensitive keywords" })),
    ),
    el("div", { class: "span-all" }, channels),
    field("Actors (comma-separated)", actors, "Empty = any actor. Comparison is exact and always case-insensitive."),
    field("Required keywords", keywordsAll, "Every term must appear. Empty = no requirement."),
    field("Any keywords", keywordsAny, "At least one term must appear. Empty = no requirement."),
    el("div", { class: "span-all" }, error),
  );

  openModal({
    title: editing ? "Edit watch" : "New watch",
    subtitle:
      "Conditions are AND across fields and OR inside each list. Keywords are substrings, not tokens.",
    body,
    foot: [button("Cancel", () => closeModal(), { variant: "quiet" }), save],
  });
}

function openWatchTest(watch) {
  const text = textareaField({
    placeholder: "Deploy failed on production; rolling back.",
    rows: 3,
    required: true,
    ariaLabel: "Sample text",
  });
  const channel = el(
    "select",
    { class: "select", "aria-label": "Sample channel kind" },
    [
      el("option", { value: "", text: "Any channel (skip channel filter)" }),
      ...WATCH_CHANNEL_KINDS.map((kind) =>
        el("option", { value: kind.value, text: kind.label }),
      ),
    ],
  );
  const actor = inputField({
    placeholder: "alice (optional)",
    name: "watch_test_actor",
    ariaLabel: "Sample actor",
  });
  const error = el("div", { class: "field-error", role: "alert" });
  const result = el("div", { class: "watch-test-result", role: "status", "aria-live": "polite" });
  const run = button(
    "Run test",
    async () => {
      error.textContent = "";
      result.replaceChildren();
      const textValue = text.value.trim();
      if (!textValue) {
        error.textContent = "Sample text is required.";
        text.setAttribute("aria-invalid", "true");
        text.focus();
        return;
      }
      text.removeAttribute("aria-invalid");
      const params = { watch_id: watch.id, text: textValue };
      if (channel.value) params.channel_kind = channel.value;
      const actorValue = actor.value.trim();
      if (actorValue) params.actor = actorValue;
      setBusy(run, true);
      try {
        const outcome = await client.rpc("watches.test", params);
        const matched = outcome?.matched === true;
        result.replaceChildren(
          el(
            "div",
            { class: "watch-test-result-card", dataset: { matched: matched ? "true" : "false" } },
            el(
              "div",
              { class: "row" },
              badge(matched ? "Matched" : "Not matched", matched ? "badge-ok" : "badge-danger"),
              el("span", { class: "spacer" }),
              el("span", { class: "small-note mono", text: watch.id }),
            ),
            el("div", {
              class: "small-note mt-2",
              text: `Reason: ${String(outcome?.reason ?? "").trim() || "—"}`,
            }),
          ),
        );
      } catch (err) {
        const info = extractInfo(err);
        if (info.authRequired) {
          closeModal();
          handleAuthLost(info);
          return;
        }
        error.textContent = info.message;
      } finally {
        setBusy(run, false);
      }
    },
    { variant: "primary" },
  );

  openModal({
    title: "Test watch",
    subtitle: `Evaluate “${watch.name || watch.id}” against synthetic text. No hit, notification or task is created.`,
    body: [
      field("Sample text", text, "A representative inbound message. Required."),
      field("Channel kind", channel, "Blank skips the channel filter."),
      field("Actor (optional)", actor, "Blank leaves the actor filter to fail if the watch requires one."),
      error,
      result,
    ],
    foot: [button("Close", () => closeModal(), { variant: "quiet" }), run],
  });
}

function watchFeedbackCell(hit, reload) {
  const current = hit?.feedback ?? null;
  const label = watchFeedbackLabel(current);
  const nodes = [];
  if (label) {
    nodes.push(
      badge(label, `watch-feedback watch-feedback-${watchSafeKey(current)}`),
    );
  }
  if (state.isLocal) {
    const actions = el("div", {
      class: "watch-feedback-actions",
      role: "group",
      "aria-label": "Rate this watch hit",
    });
    for (const option of WATCH_HIT_FEEDBACKS) {
      const active = current === option.value;
      actions.append(
        button(
          option.label,
          async (event) => {
            const control = event.currentTarget;
            setBusy(control, true);
            try {
              await client.rpc("watches.hit_feedback", {
                hit_id: hit.id,
                feedback: option.value,
              });
              setNotice(`Hit marked as ${option.label.toLowerCase()}.`);
              await reload();
            } catch (error) {
              setBusy(control, false);
              const info = extractInfo(error);
              if (info.authRequired) {
                closeModal();
                handleAuthLost(info);
                return;
              }
              setNotice(info.message);
            }
          },
          {
            size: "sm",
            variant: active ? "primary" : "quiet",
            disabled: active,
            title: active
              ? `This hit is already marked ${option.label.toLowerCase()}`
              : `Mark this hit as ${option.label.toLowerCase()}`,
          },
        ),
      );
    }
    nodes.push(actions);
  }
  if (!nodes.length) nodes.push(el("span", { class: "small-note", text: "—" }));
  return el("div", { class: "watch-feedback-cell" }, ...nodes);
}

function openWatchHits(watch) {
  const dialog = openModal({
    title: "Watch hits",
    subtitle: `${watch.name || watch.id} · newest evaluations first`,
    wide: true,
    body: loadingBlock("Loading hits"),
    foot: [
      button("Refresh", () => load(), { size: "sm", variant: "quiet" }),
      button("Close", () => closeModal(), { variant: "quiet" }),
    ],
  });
  const token = dialog.token;

  async function load() {
    replaceModalBody(loadingBlock("Loading hits"));
    try {
      const result = await client.rpc("watches.hits", {
        workspace_id: state.workspaceId || undefined,
        watch_id: watch.id,
        limit: WATCH_HITS_LIMIT,
      });
      if (token !== modalToken) return;
      const hits = Array.isArray(result?.hits) ? result.hits : [];
      if (!hits.length) {
        replaceModalBody(
          emptyBlock(
            "No hits yet",
            "This watch has not matched an inbound trigger yet. Use Test to try a rule without writing a hit.",
          ),
        );
        return;
      }
      const headings = ["Time", "Outcome", "Action", "Trigger", "Task", "Reason", "Feedback"];
      replaceModalBody(
        el(
          "div",
          { class: "stack" },
          el("div", {
            class: "small-note",
            text: `Up to ${WATCH_HITS_LIMIT} evaluations, newest first. Suppressed rows explain cooldown, hourly-cap, priority and notification-cap decisions. Rate a hit to flag rules that fire too broadly.`,
          }),
          el(
            "div",
            { class: "table-wrap" },
            el(
              "table",
              { class: "data-table watch-hits-table" },
              el(
                "thead",
                {},
                el(
                  "tr",
                  {},
                  headings.map((heading) => el("th", { scope: "col", text: heading })),
                ),
              ),
              el(
                "tbody",
                {},
                hits.map((hit) => {
                  const reason = watchHitReason(hit);
                  const taskId = typeof hit?.task_id === "string" ? hit.task_id : null;
                  return el(
                    "tr",
                    {},
                    el("td", {
                      class: "small-note",
                      text: formatTimestamp(hit?.matched_at),
                      title: formatTimestamp(hit?.matched_at),
                    }),
                    el(
                      "td",
                      {},
                      badge(
                        watchHitLabel(hit?.outcome),
                        `watch-outcome watch-outcome-${watchSafeKey(hit?.outcome)}`,
                      ),
                    ),
                    el("td", { text: watchActionLabel(hit?.action) }),
                    el("td", {
                      class: "mono small-note",
                      text: String(hit?.trigger_id || "—"),
                    }),
                    el(
                      "td",
                      {},
                      taskId
                        ? el("a", {
                            class: "mono small-note",
                            href: taskHref(taskId),
                            text: truncate(taskId, 22),
                            title: taskId,
                          })
                        : "—",
                    ),
                    el("td", { class: "small-note", text: reason || "—" }),
                    el("td", {}, watchFeedbackCell(hit, load)),
                  );
                }),
              ),
            ),
          ),
        ),
      );
    } catch (error) {
      if (token !== modalToken) return;
      const info = extractInfo(error);
      if (info.authRequired) {
        closeModal();
        handleAuthLost(info);
        return;
      }
      replaceModalBody(errorBlock(info, load));
    }
  }

  load();
}

/* -------------------------------------------------------------- devices */

/* ---------------------------------------------------------------- bots */

async function loadBots() {
  requireWorkspace();
  const [botsResult, bindingsResult] = await Promise.allSettled([
    client.rpc("bot.list", { workspace_id: state.workspaceId }),
    client.rpc("bot.bindings.list", { workspace_id: state.workspaceId }),
  ]);
  if (botsResult.status === "rejected") throw botsResult.reason;
  state.bots = Array.isArray(botsResult.value?.bots) ? botsResult.value.bots : [];
  state.botBindings =
    bindingsResult.status === "fulfilled" && Array.isArray(bindingsResult.value?.bindings)
      ? bindingsResult.value.bindings
      : [];
}

async function loadBotDetail(botId) {
  requireWorkspace();
  const [viewResult, bindingsResult] = await Promise.allSettled([
    client.rpc("bot.get", { bot_id: botId }),
    client.rpc("bot.bindings.list", { workspace_id: state.workspaceId, bot_id: botId }),
  ]);
  if (viewResult.status === "rejected") throw viewResult.reason;
  state.botView = isObj(viewResult.value) ? viewResult.value : null;
  state.botBindings =
    bindingsResult.status === "fulfilled" && Array.isArray(bindingsResult.value?.bindings)
      ? bindingsResult.value.bindings
      : [];
}

function botHref(id) {
  return `#/bots/${encodeURIComponent(id)}`;
}

function botKindLabel(kind) {
  return kind === "watchdog" ? "watchdog" : "user bot";
}

function renderBotsScreen() {
  const nodes = [
    screenHead(
      "Orchestration",
      "Bots",
      "Each bot is an independent super-agent: it owns its conversation, inbound routing and worker pool. Bind a bot to a channel or thread to route inbound events.",
      [button("New bot", () => openCreateBotDialog(), { variant: "primary" })],
    ),
  ];
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, state.bots.length > 0)) return nodes;
  if (!state.bots.length) {
    nodes.push(
      emptyBlock(
        "No bots yet",
        "Create a bot to start a long-lived conversation and route inbound events to it.",
        [button("New bot", () => openCreateBotDialog(), { variant: "primary" })],
      ),
    );
    return nodes;
  }

  const grid = el("div", { class: "device-grid", role: "list" }, state.bots.map(renderBotCard));
  nodes.push(grid);

  if (state.botBindings.length) {
    const section = el("section", { class: "mt-4" });
    section.append(el("h2", { class: "section-title", text: "Inbound bindings" }));
    section.append(renderBotBindingsTable(state.botBindings, { showBot: true }));
    nodes.push(section);
  }
  return nodes;
}

function renderBotCard(bot) {
  const defaultBadge = bot.is_default ? badge("default", "badge-ok") : null;
  const bindings = state.botBindings.filter((binding) => binding.bot_id === bot.id);
  return el(
    "article",
    { class: "device-card", role: "listitem" },
    el(
      "div",
      { class: "card-head" },
      el(
        "div",
        {},
        el(
          "div",
          { class: "row" },
          el("span", { class: "card-title", text: bot.name || bot.id }),
          defaultBadge,
        ),
        el("div", { class: "card-sub mono", text: bot.id }),
      ),
      el("span", { class: "spacer" }),
      badge(botKindLabel(bot.kind), "mono"),
    ),
    el(
      "div",
      { class: "chips mt-2" },
      chip("model", bot.model || "role default"),
      chip("bindings", String(bindings.length)),
      bot.created_at ? chip("created", formatRelativeTime(bot.created_at)) : null,
    ),
    bot.instructions
      ? el("div", { class: "small-note mt-2", text: truncate(bot.instructions, 180) })
      : el("div", { class: "small-note mt-2", text: "No custom instructions." }),
    el(
      "div",
      { class: "card-actions mt-3" },
      button("Open conversation", () => navigate(botHref(bot.id)), { size: "sm" }),
      !bot.is_default
        ? button("Set default", () => setDefaultBot(bot), { size: "sm" })
        : null,
      button("Bind", () => openBindBotDialog(bot), { size: "sm" }),
      button("Delete", () => deleteBot(bot), { size: "sm", variant: "danger" }),
    ),
  );
}

function renderBotScreen(botId) {
  const view = state.botView;
  const nodes = [];
  const bot = isObj(view?.bot) ? view.bot : null;
  nodes.push(
    screenHead(
      "Bot conversation",
      bot ? bot.name : "Bot",
      bot
        ? `${bot.id} · ${botKindLabel(bot.kind)}${bot.is_default ? " · workspace default" : ""}`
        : "Loading the bot transcript…",
      [
        button("Back to bots", () => navigate("#/bots"), { variant: "quiet" }),
        bot && !bot.is_default
          ? button("Set default", () => setDefaultBot(bot))
          : null,
        bot ? button("Bind inbound", () => openBindBotDialog(bot)) : null,
        bot ? button("Delete", () => deleteBot(bot), { variant: "danger" }) : null,
      ].filter(Boolean),
    ),
  );
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, Boolean(bot))) return nodes;
  if (!bot) {
    nodes.push(emptyBlock("Bot not found", "The bot may have been deleted or belongs to another workspace."));
    return nodes;
  }

  if (bot.instructions) {
    const instructions = el(
      "section",
      { class: "card mt-3" },
      el("div", { class: "card-title", text: "Instructions" }),
      el("div", { class: "small-note mt-2", text: bot.instructions }),
    );
    nodes.push(instructions);
  }

  const messages = Array.isArray(view?.messages) ? view.messages : [];
  const tasks = Array.isArray(view?.tasks) ? view.tasks : [];
  nodes.push(renderBotTranscript(messages, view?.thinking === true));
  nodes.push(renderBotComposer(bot.id, view?.thinking === true));
  if (tasks.length) nodes.push(renderBotWorkers(tasks));
  if (state.botBindings.length) {
    const section = el("section", { class: "mt-4" });
    section.append(el("h2", { class: "section-title", text: "Inbound bindings" }));
    section.append(renderBotBindingsTable(state.botBindings, { showBot: false }));
    nodes.push(section);
  }
  return nodes;
}

function renderBotTranscript(messages, thinking) {
  const stream = el("div", { class: "bot-stream mt-3", role: "log", "aria-label": "Bot transcript" });
  if (!messages.length) {
    stream.append(
      el(
        "div",
        { class: "empty" },
        el("div", { class: "empty-title", text: "No messages yet" }),
        el("div", { text: "Send a message to start the conversation. Inbound events appear here as compact cards." }),
      ),
    );
  }
  for (const message of messages) {
    const role = String(message?.role || "system");
    const tag =
      role === "user"
        ? "you"
        : role === "assistant"
          ? "bot"
          : role === "event"
            ? "event"
            : role === "report"
              ? "worker"
              : "system";
    stream.append(
      el(
        "article",
        { class: `bot-msg ${role}` },
        el(
          "div",
          { class: "bot-msg-meta" },
          el("span", { class: "bot-msg-role", text: tag }),
          message.task_state ? badge(formatState(message.task_state), "mono") : null,
          message.created_at ? el("span", { text: formatRelativeTime(message.created_at) }) : null,
        ),
        el("div", { class: "bot-msg-body", text: message.content || "" }),
      ),
    );
  }
  if (thinking) {
    stream.append(
      el("article", { class: "bot-msg assistant thinking" }, el("div", { class: "bot-msg-meta" }, el("span", { text: "bot is thinking…" }))),
    );
  }
  return stream;
}

function renderBotComposer(botId, thinking) {
  const text = textareaField({
    placeholder: "Message this bot…",
    name: "bot_message",
    ariaLabel: "Message this bot",
  });
  text.rows = 2;
  const send = button(
    thinking ? "Bot is thinking…" : "Send",
    async () => {
      const content = text.value.trim();
      if (!content) {
        text.focus();
        return;
      }
      send.disabled = true;
      try {
        await client.rpc("bot.message", { bot_id: botId, content });
        text.value = "";
        await loadRoute({ quiet: true, forceRender: false });
      } catch (error) {
        reportError(error);
      } finally {
        send.disabled = false;
      }
    },
    { variant: "primary", disabled: thinking },
  );
  text.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) {
      event.preventDefault();
      send.click();
    }
  });
  return el(
    "div",
    { class: "bot-composer mt-2" },
    el("div", { class: "form-grid" }, el("div", { class: "span-all" }, text)),
    el(
      "div",
      { class: "row mt-2" },
      send,
      el("span", { class: "small-note", text: "Ctrl/⌘ + Enter sends. Replies arrive as the bot turn completes." }),
    ),
  );
}

function renderBotWorkers(tasks) {
  const section = el("section", { class: "mt-4" });
  section.append(el("h2", { class: "section-title", text: "Workers" }));
  section.append(
    el(
      "div",
      { class: "table-wrap" },
      el(
        "table",
        { class: "data-table" },
        el(
          "thead",
          {},
          el(
            "tr",
            {},
            ["Task", "State", "Created"].map((heading) =>
              el("th", { scope: "col", text: heading }),
            ),
          ),
        ),
        el(
          "tbody",
          {},
          tasks.map((task) =>
            el(
              "tr",
              {},
              el(
                "td",
                {},
                el(
                  "a",
                  { href: taskHref(task.id), class: "mono", text: truncate(task.title || task.id, 80) },
                ),
              ),
              el("td", {}, badge(formatState(task.state), "mono")),
              el("td", { class: "mono", text: task.created_at ? formatRelativeTime(task.created_at) : "—" }),
            ),
          ),
        ),
      ),
    ),
  );
  return section;
}

function renderBotBindingsTable(bindings, options = {}) {
  return el(
    "div",
    { class: "table-wrap" },
    el(
      "table",
      { class: "data-table" },
      el(
        "thead",
        {},
        el(
          "tr",
          {},
          ["Target", options.showBot ? "Bot" : null, "Created", ""]
            .filter(Boolean)
            .map((heading) => el("th", { scope: "col", text: heading })),
        ),
      ),
      el(
        "tbody",
        {},
        bindings.map((binding) => {
          const target = binding.thread_id
            ? `thread ${binding.thread_id}`
            : binding.channel_id
              ? `channel ${binding.channel_id}`
              : "workspace";
          return el(
            "tr",
            {},
            el("td", { class: "mono", text: target }),
            options.showBot ? el("td", { class: "mono", text: binding.bot_id }) : null,
            el("td", { class: "mono", text: binding.created_at ? formatRelativeTime(binding.created_at) : "—" }),
            el(
              "td",
              {},
              button("Remove", () => removeBotBinding(binding), { size: "sm", variant: "quiet" }),
            ),
          );
        }),
      ),
    ),
  );
}

function openCreateBotDialog() {
  const formError = el("div", { class: "field-error", role: "alert" });
  const name = inputField({
    placeholder: "Research assistant",
    name: "bot_name",
    required: true,
    ariaLabel: "Bot name",
  });
  const instructions = textareaField({
    placeholder: "How this bot should behave, who it serves and what it should avoid.",
    name: "bot_instructions",
    ariaLabel: "Bot instructions",
  });
  const model = inputField({
    placeholder: "worker (default) or provider/model",
    name: "bot_model",
    ariaLabel: "Bot model override",
  });
  const submit = button("Create bot", () => create(), { variant: "primary" });
  openModal({
    title: "New bot",
    subtitle: "A bot is a long-lived super-agent. You can bind it to inbound channels after creation.",
    body: el(
      "div",
      { class: "form-grid" },
      el("div", {}, field("Name", name)),
      el("div", { class: "span-all" }, field("Instructions", instructions, "Optional. Appended to the bot's system prompt.")),
      el("div", {}, field("Model", model, "Optional role or provider/model override.")),
      el("div", { class: "form-actions span-all" }, formError),
    ),
    foot: [button("Cancel", () => closeModal(), { variant: "quiet" }), submit],
  });

  async function create() {
    formError.textContent = "";
    const botName = name.value.trim();
    if (!botName) {
      formError.textContent = "A bot name is required.";
      name.focus();
      return;
    }
    submit.disabled = true;
    try {
      const result = await client.rpc("bot.create", {
        workspace_id: state.workspaceId,
        name: botName,
        instructions: instructions.value.trim(),
        model: model.value.trim() || undefined,
      });
      closeModal();
      setNotice(`Bot ${botName} created.`);
      const botId = result?.bot?.id;
      if (botId) navigate(botHref(botId));
      else await loadRoute({ quiet: true });
    } catch (error) {
      formError.textContent = extractInfo(error).message || "Failed to create the bot.";
      submit.disabled = false;
    }
  }
}

function openBindBotDialog(bot) {
  const formError = el("div", { class: "field-error", role: "alert" });
  const channel = inputField({
    placeholder: "chn_…",
    name: "bot_bind_channel",
    ariaLabel: "Channel id",
  });
  const thread = inputField({
    placeholder: "thr_…",
    name: "bot_bind_thread",
    ariaLabel: "Thread id",
  });
  const submit = button("Bind", () => bind(), { variant: "primary" });
  openModal({
    title: "Bind inbound events",
    subtitle: `${bot.name || bot.id} · thread bindings win over channel bindings, which win over the workspace default.`,
    body: el(
      "div",
      { class: "form-grid" },
      el(
        "p",
        { class: "small-note span-all", text: "Fill exactly one target. Use a channel id for a whole channel or a thread id for one conversation." },
      ),
      el(
        "div",
        {},
        field("Channel", channel, "The channel must already exist in this workspace."),
      ),
      el(
        "div",
        {},
        field("Thread", thread, "The thread must already exist in this workspace."),
      ),
      el("div", { class: "form-actions span-all" }, formError),
    ),
    foot: [button("Cancel", () => closeModal(), { variant: "quiet" }), submit],
  });

  async function bind() {
    formError.textContent = "";
    const channelId = channel.value.trim();
    const threadId = thread.value.trim();
    if (Boolean(channelId) === Boolean(threadId)) {
      formError.textContent = "Provide exactly one of a channel id or a thread id.";
      return;
    }
    submit.disabled = true;
    try {
      await client.rpc("bot.bind", {
        bot_id: bot.id,
        channel_id: channelId || undefined,
        thread_id: threadId || undefined,
      });
      closeModal();
      setNotice("Inbound binding added.");
      await loadRoute({ quiet: true });
    } catch (error) {
      formError.textContent = extractInfo(error).message || "Failed to bind the bot.";
      submit.disabled = false;
    }
  }
}

async function setDefaultBot(bot) {
  try {
    await client.rpc("bot.set_default", { bot_id: bot.id });
    setNotice(`${bot.name || bot.id} is now the workspace default bot.`);
    await loadRoute({ quiet: true });
  } catch (error) {
    reportError(error);
  }
}

async function removeBotBinding(binding) {
  const confirmed = await confirmDialog({
    title: "Remove this inbound binding?",
    body: "Events for this channel/thread will fall back to the next binding or the workspace default bot.",
    confirmLabel: "Remove binding",
    danger: true,
  });
  if (!confirmed) return;
  try {
    await client.rpc("bot.unbind", { binding_id: binding.id });
    setNotice("Binding removed.");
    await loadRoute({ quiet: true });
  } catch (error) {
    reportError(error);
  }
}

async function deleteBot(bot) {
  const confirmed = await confirmDialog({
    title: `Delete ${bot.name || bot.id}?`,
    body: "This permanently removes the bot, its transcript and inbound bindings. Worker tasks keep their history but lose the bot link. Stop active workers first.",
    confirmLabel: "Delete bot",
    danger: true,
  });
  if (!confirmed) return;
  try {
    const result = await client.rpc("bot.delete", { bot_id: bot.id, confirm: true });
    setNotice(
      result?.promoted_default
        ? `Bot deleted; ${result.promoted_default} is now the workspace default.`
        : "Bot deleted.",
    );
    if (state.route.name === "bot" && state.route.id === bot.id) navigate("#/bots");
    else await loadRoute({ quiet: true });
  } catch (error) {
    reportError(error);
  }
}

function scrollBotStreamToBottom() {
  const stream = dom.screen.querySelector(".bot-stream");
  if (!stream) return;
  stream.scrollTop = stream.scrollHeight;
}

function renderDevicesScreen() {
  const nodes = [
    screenHead("Fleet", "Devices", "Paired clients, execution devices and remote pairing.", []),
  ];
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, state.devices.length > 0 || state.pairedClients.length > 0 || state.pairing !== null)) {
    return nodes;
  }

  const createSection = renderPairingCreate();
  nodes.push(createSection);
  if (state.pairing) nodes.push(renderPairingPanel(state.pairing));

  const devicesSection = el("section", { class: "mt-4" });
  devicesSection.append(el("h2", { class: "section-title", text: "Execution devices" }));
  if (!state.devices.length) {
    devicesSection.append(
      emptyBlock("No devices registered", "Start sbotd on a machine to expose PTY, file, Git and browser capabilities."),
    );
  } else {
    devicesSection.append(
      el(
        "div",
        { class: "device-grid", role: "list" },
        state.devices.map(renderDeviceCard),
      ),
    );
  }
  nodes.push(devicesSection);

  const clientsSection = el("section", { class: "mt-4" });
  clientsSection.append(el("h2", { class: "section-title", text: "Paired clients" }));
  if (!state.pairedClients.length) {
    clientsSection.append(emptyBlock("No paired clients", "Pair a phone or browser from the remote control panel."));
  } else {
    clientsSection.append(
      el(
        "div",
        { class: "table-wrap" },
        el(
          "table",
          { class: "data-table" },
          el(
            "thead",
            {},
            el(
              "tr",
              {},
              ["Name", "Platform", "Session", "Created", "Last seen", "Status", ""].map((heading) =>
                el("th", { scope: "col", text: heading }),
              ),
            ),
          ),
          el(
            "tbody",
            {},
            state.pairedClients.map((clientItem) =>
              el(
                "tr",
                {},
                el("td", { text: clientItem.name || "Paired client" }),
                el("td", { text: clientItem.platform || "—" }),
                el("td", { class: "mono", text: truncate(clientItem.sid, 18) }),
                el("td", { class: "mono", text: formatRelativeTime(clientItem.created_at) }),
                el("td", { class: "mono", text: clientItem.last_seen_at ? formatRelativeTime(clientItem.last_seen_at) : "—" }),
                el("td", {}, clientItem.revoked ? badge("revoked", "badge-danger") : badge("active", "badge-ok")),
                el(
                  "td",
                  {},
                  !clientItem.revoked
                    ? el(
                        "span",
                        { class: "row" },
                        el("span", { class: "local-only", text: "local only" }),
                        button(
                          "Revoke",
                          async () => {
                            const confirmed = await confirmDialog({
                              title: "Revoke this paired client?",
                              body: "Its capability token stops working immediately. The client must pair again.",
                              confirmLabel: "Revoke",
                              danger: true,
                            });
                            if (!confirmed) return;
                            try {
                              await client.rpc("pairing.revoke", { sid: clientItem.sid });
                              setNotice("Paired client revoked.");
                              await loadRoute({ quiet: true });
                            } catch (error) {
                              reportError(error);
                            }
                          },
                          { size: "sm", variant: "danger" },
                        ),
                      )
                    : null,
                ),
              ),
            ),
          ),
        ),
      ),
    );
  }
  nodes.push(clientsSection);
  return nodes;
}

function renderPairingCreate() {
  const endpoint = inputField({
    placeholder: location.origin,
    name: "endpoint",
    value: "",
    spellcheck: "false",
  });
  const mode = el(
    "select",
    { class: "select", name: "mode" },
    [
      { value: "quick", label: "Quick tunnel (demo)" },
      { value: "named", label: "Named tunnel (stable)" },
    ].map((option) => el("option", { value: option.value, text: option.label, selected: option.value === "quick" })),
  );
  const error = el("div", { class: "field-error", role: "alert" });
  const submit = button("Create pairing code", null, { type: "submit", variant: "primary", size: "sm" });
  const form = el(
    "form",
    { class: "form-grid" },
    el("div", { class: "span-all" }, field("Remote endpoint", endpoint, "Leave blank to use this origin. Quick tunnels are for demos.")),
    field("Tunnel mode", mode),
    el(
      "div",
      { class: "form-actions span-all" },
      submit,
      el("span", { class: "local-only", text: "local only" }),
      error,
    ),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    error.textContent = "";
    setBusy(submit, true);
    try {
      const params = { connection_mode: mode.value };
      const endpointValue = endpoint.value.trim();
      if (endpointValue) params.endpoint = endpointValue;
      const result = await client.rpc("pairing.create", params);
      state.pairing = result;
      state.pairingStatus = null;
      state.pairingClaimed = false;
      state.pairingError = null;
      state.localOnlyNotice = null;
      renderAll({ force: true });
      schedulePairingPoll(1200);
    } catch (err) {
      setBusy(submit, false);
      const info = extractInfo(err);
      if (info.authRequired) return;
      error.textContent = info.message;
      if (info.localOnly) {
        state.localOnlyNotice = "Pairing is a desktop-only action. Pair from the local console or ask the desktop operator.";
        renderAll({ force: true });
      }
    }
  });
  return el(
    "section",
    { class: "card create-panel" },
    el("div", { class: "card-head" }, el("h2", { class: "card-title", text: "Remote pairing" }), el("span", { class: "spacer" }), el("span", { class: "local-only", text: "local only" })),
    el("p", { class: "card-sub", text: "Creates a 5-minute pairing session with a 6-digit code. The token is never shown here." }),
    el("div", { class: "card-body" }, form),
  );
}

function renderPairingPanel(session) {
  const panel = el("section", { class: "pairing-panel mt-3" });
  const expires = session.expires_at;
  const urgency = countdownUrgency(expires);
  const base = typeof session.endpoint === "string" ? session.endpoint.replace(/\/+$/, "") : "";
  const sid = typeof session.sid === "string" ? session.sid : "";
  const pairingHref =
    base && sid
      ? `${base}/m/?sid=${encodeURIComponent(sid)}&v=${encodeURIComponent(String(session.protocol_version || 1))}`
      : "";
  const link = safeExternalUrl(pairingHref);
  const info = el("div", {});
  info.append(
    el("div", { class: "eyebrow", text: `Pairing session ${session.sid || ""}` }),
    el("div", { class: "pair-code", text: session.code || "——————" }),
    el(
      "div",
      { class: "chips mt-2" },
      el(
        "span",
        { class: "ttl", dataset: { expires: expires || "" } },
        el("span", { text: "Expires in " }),
        el("span", { class: "ttl-text", text: urgency.text }),
      ),
      badge(session.protocol_version ? `protocol ${session.protocol_version}` : "protocol 1", "mono"),
      stateBadge(state.pairingClaimed ? "claimed" : urgency.expired ? "expired" : "pending"),
    ),
    el(
      "div",
      { class: "mt-2" },
      el("span", { class: "small-note", text: "Open on the phone: " }),
      link
        ? el("a", { href: link, target: "_blank", rel: "noreferrer noopener", text: pairingHref })
        : el("span", { class: "mono", text: session.endpoint || "endpoint unavailable" }),
    ),
    state.pairingStatus?.claimed || state.pairingClaimed
      ? el("div", { class: "inline-status mt-2", text: "Paired. The client can now use its capability token." })
      : el("div", { class: "small-note mt-2", text: "Waiting for the phone to claim the code…" }),
    state.pairingError ? el("div", { class: "field-error mt-2", text: state.pairingError }) : null,
    el(
      "div",
      { class: "card-actions mt-3" },
      button(
        "Copy code",
        async () => {
          try {
            await navigator.clipboard.writeText(String(session.code || ""));
            setNotice("Pairing code copied.");
            renderAll({ force: true });
          } catch {
            setNotice("Copy unavailable. Select the code manually.");
            renderAll({ force: true });
          }
        },
        { size: "sm" },
      ),
      !state.pairingClaimed && !urgency.expired
        ? button(
            "Cancel pairing",
            async () => {
              const confirmed = await confirmDialog({
                title: "Cancel this pairing session?",
                body: "The code stops working and the session is revoked.",
                confirmLabel: "Cancel pairing",
                danger: true,
              });
              if (!confirmed) return;
              try {
                await client.rpc("pairing.revoke", { sid: session.sid });
                stopPairingPoll();
                state.pairing = null;
                state.pairingStatus = null;
                state.pairingClaimed = false;
                setNotice("Pairing session revoked.");
                renderAll({ force: true });
              } catch (error) {
                reportError(error);
              }
            },
            { size: "sm", variant: "danger" },
          )
        : null,
    ),
  );

  const qrWrap = el("div", { class: "qr-wrap" });
  const qrUrl = sid ? `/api/pairing/${encodeURIComponent(sid)}/qr.svg` : "";
  const svg = session.qr_svg || session.qrSvg;
  if (qrUrl) {
    qrWrap.append(
      el("img", { src: qrUrl, alt: "Pairing QR code", width: "148", height: "148" }),
    );
  } else if (typeof svg === "string" && svg.length > 0 && svg.length < 500_000) {
    const dataUrl = svgToDataUrl(svg);
    if (dataUrl) {
      qrWrap.append(el("img", { src: dataUrl, alt: "Pairing QR code", width: "148", height: "148" }));
    } else {
      qrWrap.append(qrFallback());
    }
  } else {
    qrWrap.append(qrFallback());
  }
  panel.append(info, qrWrap);
  return panel;
}

function qrFallback() {
  return el("div", {
    class: "qr-fallback",
    text: "QR unavailable. Open the link on the phone and enter the 6-digit code shown here. The code is the source of truth.",
  });
}

function svgToDataUrl(svg) {
  const trimmed = svg.trim();
  if (!/^<svg[\s>]/i.test(trimmed)) return null;
  if (/<script|<foreignObject|on[a-z]+\s*=/i.test(trimmed)) return null;
  try {
    const bytes = new TextEncoder().encode(trimmed);
    let binary = "";
    const chunk = 0x8000;
    for (let index = 0; index < bytes.length; index += chunk) {
      binary += String.fromCharCode(...bytes.subarray(index, index + chunk));
    }
    return `data:image/svg+xml;base64,${btoa(binary)}`;
  } catch {
    return null;
  }
}

function deviceQuotaView(device) {
  const usage = state.deviceUsage.find((entry) => entry && entry.device_id === device.id) || {};
  const maxConcurrent = Number(device.max_concurrent_tasks) > 0 ? Number(device.max_concurrent_tasks) : 1;
  const maxDaily = Number(device.max_daily_tasks) || 0;
  const active = Number(usage.active_tasks) || 0;
  const createdToday = Number(usage.tasks_created_today) || 0;
  return {
    active,
    maxConcurrent,
    createdToday,
    maxDaily,
    concurrencyLabel: `${active}/${maxConcurrent}`,
    dailyLabel: maxDaily > 0 ? `${createdToday}/${maxDaily}` : `${createdToday}/unlimited`,
    atCapacity: active >= maxConcurrent,
    dailyFull: maxDaily > 0 && createdToday >= maxDaily,
  };
}

function openDeviceQuotaDialog(device) {
  const quota = deviceQuotaView(device);
  const formError = el("div", { class: "field-error", role: "alert" });
  const concurrentInput = inputField({
    type: "number",
    value: String(quota.maxConcurrent),
    name: "device_max_concurrent",
    min: 1,
    max: 64,
    required: true,
    ariaLabel: "Maximum concurrent tasks",
  });
  const dailyInput = inputField({
    type: "number",
    value: String(quota.maxDaily),
    name: "device_max_daily",
    min: 0,
    max: 10000,
    required: true,
    ariaLabel: "Maximum tasks per UTC day",
  });
  const submit = button("Save quotas", () => submitQuotas(), { variant: "primary" });
  const body = el(
    "div",
    { class: "form-grid" },
    el("p", {
      class: "small-note span-all",
      text: `Current usage: ${quota.active} running of ${quota.maxConcurrent} concurrent slots; ${quota.createdToday} task(s) created today. Daily quotas reset at 00:00 UTC. Running tasks are never preempted.`,
    }),
    el(
      "div",
      {},
      field("Max concurrent tasks", concurrentInput, "1-64. Queued tasks start FIFO when a slot frees."),
    ),
    el(
      "div",
      {},
      field("Max daily tasks", dailyInput, "0 = unlimited, otherwise 1-10000 tasks created per UTC day."),
    ),
    el("div", { class: "form-actions span-all" }, formError),
  );
  openModal({
    title: "Device quotas",
    subtitle: `${device.name || device.id} · ${device.id}`,
    body,
    foot: [button("Cancel", () => closeModal(), { variant: "quiet" }), submit],
  });

  async function submitQuotas() {
    formError.textContent = "";
    const maxConcurrent = Number(concurrentInput.value);
    const maxDaily = Number(dailyInput.value);
    if (!Number.isInteger(maxConcurrent) || maxConcurrent < 1 || maxConcurrent > 64) {
      formError.textContent = "Max concurrent tasks must be an integer between 1 and 64.";
      return;
    }
    if (!Number.isInteger(maxDaily) || maxDaily < 0 || maxDaily > 10000) {
      formError.textContent = "Max daily tasks must be an integer between 0 (unlimited) and 10000.";
      return;
    }
    submit.disabled = true;
    try {
      await client.rpc("device.quotas.set", {
        device_id: device.id,
        max_concurrent_tasks: maxConcurrent,
        max_daily_tasks: maxDaily,
      });
      closeModal();
      setNotice("Device quotas updated.");
      await loadRoute({ quiet: true });
    } catch (error) {
      formError.textContent = extractInfo(error).message || "Failed to update device quotas.";
      submit.disabled = false;
    }
  }
}

function renderDeviceCard(device) {
  const status = String(device.status || "offline");
  const quota = deviceQuotaView(device);
  return el(
    "article",
    { class: "device-card", role: "listitem" },
    el(
      "div",
      { class: "card-head" },
      el("div", {}, el("div", { class: "card-title", text: device.name || device.id }), el("div", { class: "card-sub", text: device.id })),
      el("span", { class: "spacer" }),
      el("span", { class: `device-status ${status}`, text: formatState(status) }),
    ),
    el(
      "div",
      { class: "chips mt-2" },
      chip("platform", device.platform || "—"),
      device.last_seen_at ? chip("last seen", formatRelativeTime(device.last_seen_at)) : null,
      chip("concurrency", quota.concurrencyLabel),
      chip("today", quota.dailyLabel),
      ...(Array.isArray(device.capabilities) ? device.capabilities.slice(0, 6).map((cap) => badge(cap, "mono")) : []),
    ),
    quota.atCapacity || quota.dailyFull
      ? el("div", {
          class: "small-note mt-2",
          text: quota.dailyFull
            ? "Daily quota reached: new tasks for this device queue until 00:00 UTC."
            : "Concurrent quota reached: new tasks for this device queue FIFO.",
        })
      : null,
    el(
      "div",
      { class: "card-actions mt-3" },
      status !== "revoked"
        ? el(
            "span",
            { class: "row" },
            button("Edit quotas", () => openDeviceQuotaDialog(device), {
              size: "sm",
              title: "Set the concurrent and daily task quotas for this device",
            }),
            el("span", { class: "local-only", text: "local only" }),
            button(
              "Revoke device",
              async () => {
                const confirmed = await confirmDialog({
                  title: "Revoke this device?",
                  body: "Tasks routed to it will pause or fail over. The device must register again.",
                  confirmLabel: "Revoke device",
                  danger: true,
                });
                if (!confirmed) return;
                try {
                  await client.rpc("device.revoke", { device_id: device.id });
                  setNotice("Device revoked.");
                  await loadRoute({ quiet: true });
                } catch (error) {
                  reportError(error);
                }
              },
              { size: "sm", variant: "danger" },
            ),
          )
        : badge("revoked", "badge-danger"),
    ),
  );
}

function schedulePairingPoll(delay = 2500) {
  stopPairingPoll();
  if (!state.pairing || state.pairingClaimed) return;
  if (state.route.name !== "devices") return;
  if (document.hidden) return;
  const expires = Date.parse(state.pairing.expires_at || "");
  if (Number.isFinite(expires) && expires <= Date.now()) return;
  state.pairingPollTimer = window.setTimeout(pollPairing, delay);
}

function stopPairingPoll() {
  if (state.pairingPollTimer) {
    window.clearTimeout(state.pairingPollTimer);
    state.pairingPollTimer = null;
  }
}

async function pollPairing() {
  state.pairingPollTimer = null;
  if (!state.pairing || state.pairingClaimed || state.route.name !== "devices") return;
  try {
    const status = await client.rpc("pairing.status", { sid: state.pairing.sid });
    state.pairingStatus = status;
    if (status?.claimed) {
      state.pairingClaimed = true;
      setNotice("Pairing claimed.");
      announce("Pairing claimed.");
      await loadRoute({ quiet: true });
      return;
    }
  } catch (error) {
    const info = extractInfo(error);
    if (info.authRequired) {
      handleAuthLost(info);
      return;
    }
    if (info.kind === "not_found") {
      state.pairingError = "Pairing session is no longer available.";
      renderAll({ force: true });
      return;
    }
    state.pairingError = info.message;
    renderAll({ force: true });
  }
  schedulePairingPoll(3000);
}

/* ------------------------------------------------------------- watchdog */

function renderHealthScreen() {
  const nodes = [
    screenHead(
      "Operations",
      "Health",
      "Server, model, channels, devices, watchdog, storage and pairing status.",
      [
        button("Refresh", () => loadRoute({ quiet: true, forceRender: true }), {
          size: "sm",
          title: "Reload the health snapshot and recent watchdog alerts",
        }),
      ],
    ),
  ];
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, Boolean(state.health))) return nodes;
  if (!state.health) {
    nodes.push(
      emptyBlock(
        "Health unavailable",
        "No health snapshot was returned by the daemon.",
        [button("Retry", () => loadRoute({ quiet: false, forceRender: true }))],
      ),
    );
    return nodes;
  }

  const view = healthStatusView(state.health);

  if (view.warnings.length) {
    nodes.push(
      el("div", {
        class: "demo-warning",
        role: "status",
        text: `Some checks are unavailable: ${view.warnings.join(", ")}.`,
      }),
    );
  }

  const statusSection = el("section", { class: "settings-section" });
  statusSection.append(el("h2", { class: "settings-title", text: "Status" }));
  statusSection.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Uptime", view.uptimeLabel),
      kv("Version", view.version),
      kv("TLS", view.tlsLabel),
      kv("Tunnel", view.tunnelLabel),
      kv("Model", view.modelLabel),
      kv("Generated", view.generatedAt ? formatRelativeTime(view.generatedAt) : "—"),
    ),
  );
  nodes.push(statusSection);
  nodes.push(
    el("div", {
      class: "small-note mt-2",
      text: "If a check fails, run `sbotd --doctor` for local remediation hints.",
    }),
  );

  const providersSection = el("section", { class: "settings-section" });
  providersSection.append(el("h2", { class: "settings-title", text: "Model providers" }));
  if (!view.providers.length) {
    providersSection.append(
      el("div", { class: "small-note", text: "No model roles were reported by the engine." }),
    );
  } else {
    providersSection.append(
      el(
        "div",
        { class: "table-wrap" },
        el(
          "table",
          { class: "data-table" },
          el(
            "thead",
            {},
            el("tr", {}, el("th", { scope: "col", text: "Role" }), el("th", { scope: "col", text: "Model" })),
          ),
          el(
            "tbody",
            {},
            ...view.providers.map((provider) =>
              el(
                "tr",
                {},
                el("td", {}, badge(provider.role, "mono")),
                el("td", { class: "mono", text: provider.model }),
              ),
            ),
          ),
        ),
      ),
    );
  }
  providersSection.append(
    el(
      "div",
      { class: "card-actions mt-2" },
      button("Test model", () => runHealthProbe("model"), {
        size: "sm",
        disabled: state.healthProbes.model?.loading === true,
        title: "Send one tiny completion with the worker model (may cost tokens)",
      }),
      healthProbeBlock("model"),
    ),
  );
  nodes.push(providersSection);

  const channelsSection = el("section", { class: "settings-section" });
  channelsSection.append(el("h2", { class: "settings-title", text: "Channels" }));
  channelsSection.append(
    el("div", {
      class: "small-note",
      text: `${view.channels.length} channel${view.channels.length === 1 ? "" : "s"} configured. Channel probes check configuration only; they never send a message.`,
    }),
  );
  if (!view.channels.length) {
    channelsSection.append(el("div", { class: "small-note mt-2", text: "No channels in this workspace." }));
  } else {
    channelsSection.append(
      el(
        "div",
        { class: "stack mt-2" },
        ...view.channels.map((channel) => {
          const target = `channel:${channel.id}`;
          return el(
            "div",
            { class: "card" },
            el(
              "div",
              { class: "row" },
              badge(channel.kind, "mono"),
              el("span", { class: "spacer" }),
              badge(channel.status, channel.enabled ? "badge-ok" : "badge-danger"),
            ),
            el("div", { class: "card-title mt-2", text: channel.name }),
            el("div", { class: "small-note mono mt-1", text: channel.id }),
            el(
              "div",
              { class: "card-actions mt-2" },
              button("Probe", () => runHealthProbe(target), {
                size: "sm",
                variant: "quiet",
                disabled: state.healthProbes[target]?.loading === true,
                title: "Check channel configuration without sending anything",
              }),
            ),
            healthProbeBlock(target),
          );
        }),
      ),
    );
  }
  nodes.push(channelsSection);

  const devicesSection = el("section", { class: "settings-section" });
  devicesSection.append(el("h2", { class: "settings-title", text: "Devices" }));
  devicesSection.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Total", String(view.deviceCounts.total)),
      kv("Online", String(view.deviceCounts.online)),
      kv("Offline", String(view.deviceCounts.offline)),
      kv("Stale", String(view.deviceCounts.stale)),
      kv("Revoked", String(view.deviceCounts.revoked)),
    ),
  );
  devicesSection.append(
    el("div", {
      class: "small-note mt-2",
      text: `Stale means marked online with no heartbeat for more than ${view.staleAfterSecs}s. Listing the first ${view.deviceItems.length} of ${view.deviceCounts.total}.`,
    }),
  );
  if (!view.deviceItems.length) {
    devicesSection.append(el("div", { class: "small-note mt-2", text: "No devices registered." }));
  } else {
    devicesSection.append(
      el(
        "div",
        { class: "stack mt-2" },
        ...view.deviceItems.map((device) => {
          const target = `device:${device.id}`;
          const statusClass =
            device.status === "online" ? "badge-ok" : device.status === "revoked" ? "badge-danger" : "";
          return el(
            "div",
            { class: "card" },
            el(
              "div",
              { class: "row" },
              badge(device.status, statusClass),
              el("span", { class: "spacer" }),
              el("span", {
                class: "muted",
                text: device.lastSeenAt ? formatRelativeTime(device.lastSeenAt) : "never seen",
              }),
            ),
            el("div", { class: "card-title mt-2", text: device.name }),
            el("div", { class: "small-note mono mt-1", text: device.id }),
            el("div", { class: "chips mt-2" }, ...device.capabilities.map((capability) =>
              el("span", { class: "chip", text: capability }),
            )),
            el(
              "div",
              { class: "card-actions mt-2" },
              button("Probe", () => runHealthProbe(target), {
                size: "sm",
                variant: "quiet",
                disabled: state.healthProbes[target]?.loading === true,
                title: "Check device liveness and heartbeat age",
              }),
            ),
            healthProbeBlock(target),
          );
        }),
      ),
    );
  }
  nodes.push(devicesSection);

  const watchdogSection = el("section", { class: "settings-section" });
  watchdogSection.append(el("h2", { class: "settings-title", text: "Watchdog" }));
  watchdogSection.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Running", view.watchdogLabel),
      kv("Last tick", view.watchdogLastTick ? formatRelativeTime(view.watchdogLastTick) : "—"),
      kv("Active runs", String(view.activeRuns)),
      kv("Alerts", String(view.alertCount)),
    ),
  );
  const alerts = Array.isArray(state.watchdog?.alerts) ? state.watchdog.alerts : [];
  watchdogSection.append(
    el(
      "div",
      { class: "card-actions mt-2" },
      button("Open Watchdog", () => navigate("#/watchdog"), { size: "sm", variant: "quiet" }),
    ),
  );
  if (!state.watchdog) {
    watchdogSection.append(
      el("div", { class: "small-note mt-2", text: "Alert details are unavailable; counts came from the health snapshot." }),
    );
  } else if (!alerts.length) {
    watchdogSection.append(el("div", { class: "small-note mt-2", text: "No watchdog alerts." }));
  } else {
    watchdogSection.append(
      el(
        "div",
        { class: "stack mt-2", role: "list" },
        ...alerts
          .slice()
          .reverse()
          .slice(0, 10)
          .map((alert) => renderWatchdogAlertCard(alert)),
      ),
    );
    watchdogSection.append(
      el("div", {
        class: "small-note mt-2",
        text: "Use Diagnose on an alert to explain why its task is stuck, failed or waiting.",
      }),
    );
  }
  nodes.push(watchdogSection);

  const storageSection = el("section", { class: "settings-section" });
  storageSection.append(el("h2", { class: "settings-title", text: "Storage" }));
  storageSection.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Integrity", view.storageLabel),
      kv("Foreign key violations", String(view.foreignKeyViolations)),
      kv("Database size", view.dbBytesLabel),
      kv("Data directory", view.dataDir),
      kv("Workspace root", view.workspaceRoot),
    ),
  );
  storageSection.append(
    el(
      "div",
      { class: "card-actions mt-2" },
      button("Check storage", () => runHealthProbe("storage"), {
        size: "sm",
        variant: "quiet",
        disabled: state.healthProbes.storage?.loading === true,
        title: "Run PRAGMA quick_check and foreign key validation",
      }),
      healthProbeBlock("storage"),
    ),
  );
  nodes.push(storageSection);

  const tunnelSection = el("section", { class: "settings-section" });
  tunnelSection.append(el("h2", { class: "settings-title", text: "Tunnel" }));
  tunnelSection.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Mode", view.tunnelLabel),
      kv("Demo only", view.tunnelDemo ? "yes" : "no"),
      kv("Endpoint", view.tunnelLabel === "off" ? "off" : "run Test tunnel"),
    ),
  );
  if (view.tunnelDemo) {
    tunnelSection.append(
      el("div", {
        class: "demo-warning",
        text: "Quick Tunnel is demo-only: random URL, no SLA, no uptime guarantee. Use a Named Tunnel for everyday remote access.",
      }),
    );
  }
  tunnelSection.append(
    el(
      "div",
      { class: "card-actions mt-2" },
      button("Test tunnel", () => runHealthProbe("tunnel"), {
        size: "sm",
        disabled: state.healthProbes.tunnel?.loading === true,
        title: "Check the selected tunnel mode and public endpoint",
      }),
      healthProbeBlock("tunnel"),
    ),
  );
  nodes.push(tunnelSection);

  const pairingSection = el("section", { class: "settings-section" });
  pairingSection.append(el("h2", { class: "settings-title", text: "Pairing" }));
  pairingSection.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Your role", view.pairingRole),
      kv("Controller", view.pairingController),
      kv("Viewers", String(view.pairingViewers)),
      kv("Controller stale", view.pairingStale ? "yes" : "no"),
    ),
  );
  nodes.push(pairingSection);

  return nodes;
}

async function runHealthProbe(target) {
  state.healthProbes[target] = { loading: true };
  renderAll({ force: true });
  try {
    const result = await client.rpc("health.test", { target });
    state.healthProbes[target] = result;
  } catch (error) {
    const info = extractInfo(error);
    if (info.authRequired) {
      handleAuthLost(info);
      return;
    }
    state.healthProbes[target] = { ok: false, detail: info.message || "Probe failed." };
  }
  renderAll({ force: true });
}

function healthProbeBlock(target) {
  const probe = state.healthProbes[target];
  if (!probe) return null;
  if (probe.loading === true) {
    return el("div", { class: "small-note mt-2", role: "status", text: "Probing…" });
  }
  const ok = probe.ok === true;
  const latency = Number.isFinite(Number(probe.latency_ms)) ? ` · ${Number(probe.latency_ms)} ms` : "";
  return el(
    "div",
    { class: `inline-status mt-2${ok ? "" : " is-error"}`, role: "status" },
    badge(ok ? "ok" : "failed", ok ? "badge-ok" : "badge-danger"),
    el("span", { text: `${probe.detail || (ok ? "ok" : "failed")}${latency}` }),
  );
}

/* ------------------------------------------------------------ operations */

function opsCard(title, subtitle, body, actions = []) {
  return el(
    "section",
    { class: "card ops-card" },
    el(
      "div",
      { class: "ops-card-head" },
      el(
        "div",
        { class: "ops-card-heading" },
        el("h2", { class: "ops-card-title", text: title }),
        subtitle ? el("div", { class: "small-note", text: subtitle }) : null,
      ),
      el("span", { class: "spacer" }),
      actions.length ? el("div", { class: "card-actions" }, actions) : null,
    ),
    el("div", { class: "ops-card-body" }, body),
  );
}

function opsErrorBlock(key) {
  const info = state.opsErrors[key];
  if (!info) return [];
  const nodes = [errorBlock(info, () => retryOpsSection(key))];
  if (state.opsLoading[key]) {
    nodes.push(el("div", { class: "small-note", role: "status", text: "Retrying…" }));
  }
  return nodes;
}

function opsStaleNote(key) {
  if (!state.opsErrors[key]) return null;
  return el("div", {
    class: "small-note",
    text: "Showing the last successful snapshot; the latest refresh failed.",
  });
}

function renderOpsScreen() {
  const nodes = [
    screenHead(
      "Operations",
      "Ops",
      "Health, budget, providers, watchdog and local exports in one overview.",
      [
        button("Refresh", () => loadRoute({ quiet: true, forceRender: true }), {
          size: "sm",
          title: "Reload all operations sections",
        }),
      ],
    ),
  ];
  nodes.push(...screenAlerts());
  if (state.screenError) {
    nodes.push(errorBlock(state.screenError, () => loadRoute({ quiet: false, forceRender: true })));
    return nodes;
  }
  const hasData = Boolean(state.health || state.costs || state.watchdog || state.serverInfo);
  if (state.loading && !hasData) {
    nodes.push(loadingBlock("Loading operations overview"));
    return nodes;
  }
  nodes.push(
    el(
      "div",
      { class: "ops-grid" },
      renderOpsHealthCard(),
      renderOpsCostCard(),
      renderOpsProvidersCard(),
      renderOpsWatchdogCard(),
      renderOpsExportsCard(),
      renderOpsLinksCard(),
    ),
  );
  return nodes;
}

function renderOpsHealthCard() {
  const body = el("div", { class: "stack" });
  body.append(...opsErrorBlock("health"));
  const view = state.health ? healthStatusView(state.health) : null;
  if (!view) {
    if (state.serverInfo) {
      const quickTunnelDemo =
        Boolean(state.serverInfo.tunnel_demo_only) || state.serverInfo.tunnel_mode === "quick";
      body.append(
        el(
          "div",
          { class: "kv-grid" },
          kv("Server", state.serverInfo.version || "running"),
          kv("Model", state.serverInfo.model || "default"),
          kv("TLS", state.serverInfo.tls ? "enabled" : "disabled"),
          kv(
            "Tunnel",
            `${state.serverInfo.tunnel_mode || state.serverInfo.tunnel || "direct"}${
              quickTunnelDemo ? " (demo-only)" : ""
            }`,
          ),
        ),
      );
      body.append(
        el("div", {
          class: "small-note mt-2",
          text: "Full health, uptime, storage, channels and devices are unavailable; showing server.info only.",
        }),
      );
    }
    if (!state.opsErrors.health) {
      body.append(
        state.serverInfo
          ? el(
              "div",
              { class: "card-actions mt-2" },
              button("Retry health", () => retryOpsSection("health"), { size: "sm" }),
            )
          : emptyBlock("Health unavailable", "No health snapshot was returned by the daemon.", [
              button("Retry", () => retryOpsSection("health"), { size: "sm" }),
            ]),
      );
    }
    if (state.opsErrors.server) body.append(...opsErrorBlock("server"));
    return opsCard("Health", "Server, TLS, tunnel, storage, channels and devices.", body);
  }
  const stale = opsStaleNote("health");
  if (stale) body.append(stale);
  if (view.warnings.length) {
    body.append(
      el("div", {
        class: "demo-warning",
        role: "status",
        text: `Some checks are unavailable: ${view.warnings.join(", ")}.`,
      }),
    );
  }
  body.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Running", "yes"),
      kv("Uptime", view.uptimeLabel),
      kv("Version", view.version),
      kv("Model", view.modelLabel),
      kv("TLS", view.tlsLabel),
      kv("Tunnel", view.tunnelLabel),
      kv("Storage", view.storageLabel),
      kv("Channels", String(view.channels.length)),
      kv("Devices", view.deviceSummary),
    ),
  );
  if (view.tunnelDemo) {
    body.append(
      el("div", {
        class: "demo-warning",
        text: "Quick Tunnel is demo-only: random URL, no SLA, no uptime guarantee. Use a Named Tunnel for everyday remote access.",
      }),
    );
  }
  body.append(
    el(
      "div",
      { class: "card-actions mt-2" },
      button("Open Health", () => navigate("#/health"), { size: "sm", variant: "quiet" }),
      button("Run model test", () => runHealthProbe("model"), {
        size: "sm",
        disabled: state.healthProbes.model?.loading === true,
        title: "Send one tiny completion with the worker model (may cost tokens)",
      }),
      healthProbeBlock("model"),
    ),
  );
  const actions = [];
  if (view.tunnelDemo) actions.push(badge("demo tunnel", "badge-warning"));
  if (!view.storageOk) actions.push(badge("storage needs attention", "badge-danger"));
  if (state.opsErrors.server) {
    body.append(
      el("div", {
        class: "small-note mt-2",
        text: "server.info failed; the server fields above came from health.status.",
      }),
      ...opsErrorBlock("server"),
    );
  }
  return opsCard("Health", "Server, TLS, tunnel, storage, channels and devices.", body, actions);
}

function renderOpsCostCard() {
  const body = el("div", { class: "stack" });
  body.append(...opsErrorBlock("costs"));
  if (!state.costs) {
    if (!state.opsErrors.costs) {
      body.append(
        emptyBlock("Cost summary unavailable", "No cost summary was returned by the daemon.", [
          button("Retry", () => retryOpsSection("costs"), { size: "sm" }),
        ]),
      );
    }
    return opsCard("Cost & budget", "Receipted action cost, UTC day and month.", body);
  }
  const stale = opsStaleNote("costs");
  if (stale) body.append(stale);
  const view = opsBudgetView(state.costs);
  if (view.alert) {
    body.append(
      el("div", {
        class: "cost-alert",
        role: "alert",
        text: view.alertText || "Budget alert: threshold reached.",
      }),
    );
  }
  body.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Total", view.totalLabel),
      kv("Today", view.todayLabel),
      kv("This month", view.monthLabel),
      kv("Daily budget", view.dailyBudgetLabel),
      kv("Monthly budget", view.monthlyBudgetLabel),
      kv("Alert at", `${view.alertAtPercent}%`),
    ),
  );
  body.append(
    el(
      "div",
      { class: "card-actions mt-2" },
      button("Open Cost settings", () => openSettingsSection("cost"), {
        size: "sm",
        variant: "quiet",
      }),
      button("Export cost CSV", () => openCostExportDialog("csv"), { size: "sm" }),
      button("Export cost JSON", () => openCostExportDialog("json"), {
        size: "sm",
        variant: "quiet",
      }),
    ),
  );
  body.append(
    el("div", {
      class: "small-note mt-2",
      text: "Amounts are receipted action cost from micros, shown in USD; today/month use UTC boundaries. Budget edits and exports are local-only.",
    }),
  );
  const actions = [];
  if (view.alert) actions.push(badge("budget alert", "badge-warning"));
  if (!state.isLocal) actions.push(localOnlyTag());
  return opsCard("Cost & budget", "Receipted action cost, UTC day and month.", body, actions);
}

function renderOpsProvidersCard() {
  const body = el("div", { class: "stack" });
  const healthError = state.opsErrors.health;
  const view = state.health ? healthStatusView(state.health) : null;
  if (!view) {
    if (healthError) {
      body.append(
        el("div", {
          class: "small-note",
          text: `Provider roles are unavailable while health is failing: ${healthError.message || "request failed"}.`,
        }),
      );
      body.append(
        el(
          "div",
          { class: "card-actions mt-2" },
          button("Retry health", () => retryOpsSection("health"), { size: "sm" }),
        ),
      );
    } else {
      body.append(
        emptyBlock("Providers unavailable", "No health snapshot was returned by the daemon.", [
          button("Retry", () => retryOpsSection("health"), { size: "sm" }),
        ]),
      );
    }
    return opsCard("Providers", "Model roles reported by the engine.", body);
  }
  const stale = opsStaleNote("health");
  if (stale) body.append(stale);
  body.append(
    el(
      "div",
      { class: "table-wrap" },
      el(
        "table",
        { class: "data-table" },
        el(
          "thead",
          {},
          el(
            "tr",
            {},
            el("th", { scope: "col", text: "Role" }),
            el("th", { scope: "col", text: "Model" }),
          ),
        ),
        el(
          "tbody",
          {},
          ...opsProviderRows(view.providers).map((row) =>
            el(
              "tr",
              {},
              el("td", {}, badge(row.role, "mono")),
              el("td", {
                class: row.model === "not configured" ? "muted" : "mono",
                text: row.model,
              }),
            ),
          ),
        ),
      ),
    ),
  );
  body.append(
    el("div", {
      class: "small-note mt-2",
      text: "Missing roles show as not configured. Use Run model test on the Health card to verify the worker/default model.",
    }),
  );
  return opsCard("Providers", "default / worker / router / utility / judge.", body);
}

function renderOpsWatchdogCard() {
  const body = el("div", { class: "stack" });
  body.append(...opsErrorBlock("watchdog"));
  if (!state.watchdog) {
    if (!state.opsErrors.watchdog) {
      body.append(
        emptyBlock("Watchdog unavailable", "No watchdog status was returned by the daemon.", [
          button("Retry", () => retryOpsSection("watchdog"), { size: "sm" }),
        ]),
      );
    }
    return opsCard("Watchdog", "Ticks, active runs and the latest alerts.", body);
  }
  const stale = opsStaleNote("watchdog");
  if (stale) body.append(stale);
  const watchdog = state.watchdog;
  const alerts = Array.isArray(watchdog.alerts) ? watchdog.alerts : [];
  body.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Running", watchdog.running ? "yes" : "no"),
      kv("Last tick", watchdog.last_tick_at ? formatRelativeTime(watchdog.last_tick_at) : "—"),
      kv("Active runs", String(watchdog.active_runs ?? 0)),
      kv("Alerts", String(alerts.length)),
    ),
  );
  const latest = opsWatchdogAlerts(watchdog, 3);
  if (!latest.length) {
    body.append(el("div", { class: "small-note mt-2", text: "No watchdog alerts." }));
  } else {
    body.append(
      el(
        "div",
        { class: "stack mt-2", role: "list" },
        ...latest.map((alert) => opsAlertRow(alert)),
      ),
    );
  }
  body.append(
    el(
      "div",
      { class: "card-actions mt-2" },
      button("Open Watchdog", () => navigate("#/watchdog"), { size: "sm", variant: "quiet" }),
    ),
  );
  return opsCard("Watchdog", "Ticks, active runs and the latest alerts.", body);
}

function opsAlertRow(alert) {
  const meta = [
    alert.taskId ? `task ${alert.taskId}` : null,
    alert.runId ? `run ${alert.runId}` : null,
  ]
    .filter(Boolean)
    .join(" · ");
  return el(
    "div",
    { class: "ops-alert-row", role: "listitem" },
    el(
      "div",
      { class: "row" },
      badge(alert.action, "badge-warning"),
      el("span", { class: "spacer" }),
      el("span", { class: "muted", text: alert.at ? formatRelativeTime(alert.at) : "—" }),
    ),
    el("div", { class: "card-title mt-2", text: alert.reason }),
    el("div", { class: "small-note mono mt-1", text: meta || "No task or run reference." }),
    alert.taskId
      ? el(
          "div",
          { class: "card-actions mt-2" },
          button("Diagnose", () => openDiagnosis(alert.taskId), {
            size: "sm",
            variant: "quiet",
            title: "Explain why this task is stuck, failed or waiting",
          }),
        )
      : null,
  );
}

function renderOpsExportsCard() {
  const body = el("div", { class: "stack" });
  body.append(
    el("div", {
      class: "small-note",
      text: "All exports write a local file and are available only from the local desktop console; secrets are removed where applicable. Review bundles before sharing.",
    }),
  );
  const entries = [
    {
      label: "Diagnostics export",
      section: "diagnostics",
      detail: "Redacted JSON bundle with health, logs and configuration summaries.",
    },
    {
      label: "Workspace export",
      section: "workspace",
      detail: "Portable JSON manifest without events, audit entries or secrets.",
    },
    {
      label: "Audit export",
      section: "audit",
      detail: "Append-only audit chain as redacted JSON Lines.",
    },
  ];
  for (const entry of entries) {
    body.append(
      el(
        "div",
        { class: "ops-link-row" },
        el(
          "div",
          { class: "ops-link-copy" },
          el("div", { class: "card-title", text: entry.label }),
          el("div", { class: "small-note", text: entry.detail }),
        ),
        el(
          "div",
          { class: "card-actions" },
          button("Open", () => openSettingsSection(entry.section), {
            size: "sm",
            variant: "quiet",
            title: `Open ${entry.label} in Settings`,
          }),
        ),
      ),
    );
  }
  return opsCard("Exports & diagnostics", "Local-only backup and evidence files.", body);
}

function renderOpsLinksCard() {
  const links = [
    { label: "Health", href: "#/health" },
    { label: "Watchdog", href: "#/watchdog" },
    { label: "Cost settings", href: "#/settings?focus=cost" },
    { label: "Diagnostics", href: "#/settings?focus=diagnostics" },
    { label: "Workspace data", href: "#/settings?focus=workspace" },
    { label: "Audit", href: "#/settings?focus=audit" },
    { label: "Receipts", href: "#/receipts" },
  ];
  return opsCard(
    "Quick links",
    "Open the existing screens; this overview does not duplicate their controls.",
    el(
      "div",
      { class: "ops-links" },
      ...links.map((link) =>
        el("a", { class: "btn btn-sm", href: link.href, text: link.label }),
      ),
    ),
  );
}

function openCostExportDialog(format) {
  const normalized = format === "json" ? "json" : "csv";
  const label = normalized.toUpperCase();
  const initialPath = state.costExportFormat === normalized ? state.costExportPath || "" : "";
  const pathInput = inputField({
    value: initialPath,
    placeholder: `/home/you/sbot-cost.${normalized}`,
    ariaLabel: `Cost ${label} export path`,
  });
  const message = el("div", { class: "small-note", role: "status" });
  const submit = button(`Export ${label}`, null, { type: "submit", variant: "primary", size: "sm" });
  const form = el(
    "form",
    { class: "form-grid", novalidate: true },
    el(
      "div",
      { class: "span-all" },
      field(
        "Path",
        pathInput,
        "Absolute path recommended. The parent directory must already exist; the file is written locally and is not uploaded.",
      ),
    ),
    el("div", { class: "form-actions span-all" }, submit, message),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (submit.disabled) return;
    message.className = "small-note";
    message.textContent = "";
    const path = String(pathInput.value || "").trim();
    if (!path) {
      message.textContent = "Enter a destination path.";
      message.classList.add("field-error");
      return;
    }
    setBusy(submit, true);
    try {
      const result = await client.rpc("cost.export", {
        workspace_id: state.workspaceId,
        path,
        format: normalized,
      });
      state.costExportPath = result?.path || path;
      state.costExportFormat = normalized;
      state.costExportResult = result || null;
      message.className = "small-note";
      message.textContent = `Wrote ${result?.bytes ?? 0} bytes to ${
        result?.path || path
      } (${result?.format || normalized}).`;
      setNotice(`Cost ${label} export written to ${result?.path || path}.`);
      scheduleRender();
    } catch (error) {
      const info = extractInfo(error);
      if (info.authRequired) {
        handleAuthLost(info);
        return;
      }
      message.textContent = info.localOnly
        ? "Cost export is available only from the local desktop console."
        : info.message || "Could not write the cost export.";
      message.classList.add("field-error");
    } finally {
      setBusy(submit, false);
    }
  });
  openModal({
    title: `Export cost ${label}`,
    subtitle: "Local-only file export",
    body: form,
    foot: [button("Close", () => closeModal(), { variant: "quiet" })],
  });
}

function renderWatchdogScreen() {
  const nodes = [
    screenHead("Operations", "Watchdog", "Health, alerts, interventions and thresholds.", [
      button("Refresh", () => loadRoute({ quiet: true, forceRender: true }), {
        size: "sm",
        title: "Reload watchdog status and recent interventions",
      }),
    ]),
  ];
  nodes.push(...screenAlerts());
  if (
    loadingOrError(
      nodes,
      Boolean(state.watchdog) || state.watchdogInterventions.length > 0,
    )
  ) {
    return nodes;
  }

  const watchdog = state.watchdog;
  if (!watchdog) {
    nodes.push(
      emptyBlock(
        "Watchdog unavailable",
        "No watchdog status was returned by the daemon.",
        [button("Retry", () => loadRoute({ quiet: false, forceRender: true }))],
      ),
    );
    return nodes;
  }

  const alerts = Array.isArray(watchdog.alerts) ? watchdog.alerts : [];

  const statusSection = el("section", { class: "settings-section" });
  statusSection.append(el("h2", { class: "settings-title", text: "Status" }));
  statusSection.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Running", watchdog.running ? "yes" : "no"),
      kv("Last tick", watchdog.last_tick_at ? formatRelativeTime(watchdog.last_tick_at) : "—"),
      kv("Active runs", String(watchdog.active_runs ?? 0)),
      kv("Alerts", String(alerts.length)),
    ),
  );
  nodes.push(statusSection);

  const alertsSection = el("section", { class: "settings-section" });
  alertsSection.append(el("h2", { class: "settings-title", text: "Alerts" }));
  if (!alerts.length) {
    alertsSection.append(el("div", { class: "small-note", text: "No watchdog alerts." }));
  } else {
    alertsSection.append(
      el(
        "div",
        { class: "stack", role: "list" },
        alerts
          .slice()
          .reverse()
          .map((alert) => renderWatchdogAlertCard(alert)),
      ),
    );
  }
  nodes.push(alertsSection);

  const interventionsSection = el("section", { class: "settings-section" });
  interventionsSection.append(el("h2", { class: "settings-title", text: "Interventions" }));
  interventionsSection.append(
    el("div", {
      class: "small-note",
      text: 'Latest 50 audit entries whose action starts with "watchdog".',
    }),
  );
  if (state.settingsErrors.watchdog) {
    interventionsSection.append(
      errorBlock({ message: state.settingsErrors.watchdog }, () =>
        loadRoute({ quiet: true, forceRender: true }),
      ),
    );
  } else if (!state.watchdogInterventions.length) {
    interventionsSection.append(
      el("div", { class: "small-note mt-2", text: "No watchdog interventions recorded." }),
    );
  } else {
    interventionsSection.append(
      el(
        "div",
        { class: "table-wrap mt-2" },
        el(
          "table",
          { class: "data-table" },
          el(
            "thead",
            {},
            el(
              "tr",
              {},
              ["Time", "Action", "Actor", "Target", "Summary"].map((heading) =>
                el("th", { scope: "col", text: heading }),
              ),
            ),
          ),
          el(
            "tbody",
            {},
            state.watchdogInterventions.map((entry) =>
              el(
                "tr",
                {},
                el("td", { class: "mono", text: entry.ts ? formatRelativeTime(entry.ts) : "—" }),
                el("td", {}, badge(String(entry.action || "—"), "mono")),
                el("td", { text: entry.actor || "—" }),
                el("td", { class: "mono", text: truncate(entry.target || "—", 24) }),
                el("td", { text: watchdogInterventionSummary(entry) }),
              ),
            ),
          ),
        ),
      ),
    );
  }
  nodes.push(interventionsSection);

  nodes.push(renderWatchdogRulesSection(watchdog.config));
  return nodes;
}

function renderWatchdogAlertCard(alert) {
  const taskId = typeof alert?.task_id === "string" && alert.task_id ? alert.task_id : null;
  const runId = typeof alert?.run_id === "string" && alert.run_id ? alert.run_id : null;
  const action = String(alert?.action || "alert").replace(/_/g, " ");
  const meta = [
    taskId ? `task ${taskId}` : null,
    runId ? `run ${runId}` : null,
  ]
    .filter(Boolean)
    .join(" · ");
  const actions = [];
  if (taskId) {
    actions.push(button("Open task", () => navigate(taskHref(taskId)), { size: "sm" }));
    actions.push(
      button("Diagnose", () => openDiagnosis(taskId), {
        size: "sm",
        variant: "quiet",
        title: "Explain why this task is stuck, failed or waiting",
      }),
    );
  }
  return el(
    "div",
    { class: "alert-card", role: "listitem" },
    el(
      "div",
      { class: "row" },
      badge(action, "badge-warning"),
      el("span", { class: "muted", text: alert?.at ? formatRelativeTime(alert.at) : "—" }),
      el("span", { class: "spacer" }),
    ),
    el("div", { class: "card-title mt-2", text: String(alert?.reason || "No reason recorded.") }),
    el("div", {
      class: "small-note mono mt-1",
      text: meta || "No task or run reference.",
    }),
    actions.length ? el("div", { class: "card-actions mt-2" }, actions) : null,
  );
}

function watchdogInterventionSummary(entry) {
  const detail = entry?.detail;
  if (detail && typeof detail === "object") {
    for (const key of ["reason", "summary", "message"]) {
      const value = detail[key];
      if (typeof value === "string" && value.trim()) return truncate(value.trim(), 140);
    }
    return truncate(formatJson(detail), 140);
  }
  if (typeof detail === "string" && detail.trim()) return truncate(detail.trim(), 140);
  return "—";
}

function renderWatchdogRulesSection(config) {
  const rules = config && typeof config === "object" ? config : {};
  const section = el("section", { class: "settings-section" });
  section.append(el("h2", { class: "settings-title", text: "Rules & grace" }));
  section.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("No progress", formatThresholdSecs(rules.no_progress_secs)),
      kv("Prompt after", formatThresholdSecs(rules.prompt_secs)),
      kv("Restart after", formatThresholdSecs(rules.restart_secs)),
      kv("Terminate after", formatThresholdSecs(rules.terminate_secs)),
      kv("Long-task grace", formatThresholdSecs(rules.long_task_grace_secs)),
      kv("Loop repeat threshold", thresholdText(rules.loop_repeat_threshold)),
      kv("Model error threshold", thresholdText(rules.error_threshold)),
      kv("Provider error threshold", thresholdText(rules.provider_error_threshold)),
      kv("Backlog threshold", thresholdText(rules.backlog_threshold)),
    ),
  );
  const tools = Array.isArray(rules.long_task_tools) ? rules.long_task_tools : [];
  section.append(el("div", { class: "kv-key mt-3", text: "Long-task tools" }));
  section.append(
    tools.length
      ? el(
          "div",
          { class: "chips mt-2" },
          tools.map((tool) => el("span", { class: "chip", text: String(tool) })),
        )
      : el("div", { class: "small-note mt-1", text: "No long-task tools configured." }),
  );
  section.append(
    el("div", {
      class: "small-note mt-3",
      text: "Threshold changes are configuration-only in M1; a local restart and operator approval are required.",
    }),
  );
  return section;
}

function formatThresholdSecs(value) {
  const seconds = Number(value);
  if (!Number.isFinite(seconds) || seconds < 0) return "—";
  if (seconds === 0) return "0s";
  if (seconds % 3600 === 0) return `${seconds / 3600}h`;
  if (seconds % 60 === 0) return `${seconds / 60}m`;
  if (seconds < 60) return `${seconds}s`;
  return `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
}

function thresholdText(value) {
  return value === undefined || value === null ? "—" : String(value);
}

/* ------------------------------------------------------------- welcome */

function renderWelcomeScreen() {
  const nodes = [
    screenHead(
      "Welcome",
      "Set up SBOT",
      "Finish the required steps; channels and remote are optional.",
      [],
    ),
    el("div", {
      class: "small-note",
      text: "About 10 minutes. A model is required; a channel and a paired device are optional.",
    }),
    el("div", {
      class: "small-note mt-2",
      text: "If a step fails, run `sbotd --doctor` on the daemon host for local remediation hints.",
    }),
  ];
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, Boolean(state.onboarding))) return nodes;

  const status = state.onboarding;
  if (!status) {
    nodes.push(
      emptyBlock("No setup status", "First-run progress could not be read.", [
        button("Retry", () => loadRoute({ quiet: true, forceRender: true })),
      ]),
    );
    return nodes;
  }

  if (status.completed) {
    nodes.push(renderWelcomeComplete(status));
    return nodes;
  }

  const steps = Array.isArray(status.steps) ? status.steps : [];
  const modelReady = steps.some((step) => step.id === "model" && step.status === "done");
  nodes.push(
    el(
      "div",
      { class: "kv-grid" },
      kv("Started", status.started_at ? formatTimestamp(status.started_at) : "not started"),
      kv(
        "Elapsed",
        status.elapsed_secs !== null && status.elapsed_secs !== undefined
          ? formatDuration(status.elapsed_secs * 1000)
          : "—",
      ),
    ),
  );
  for (const step of steps) nodes.push(renderWelcomeStep(step));
  nodes.push(
    el(
      "div",
      { class: "card-actions mt-3" },
      button("Open Settings", () => navigate("#/settings")),
      button("Open Devices", () => navigate("#/devices")),
      button("Refresh", () => loadRoute({ quiet: true, forceRender: true }), { variant: "quiet" }),
      button("Finish setup", (event) => finishWelcome(event.currentTarget), {
        variant: "primary",
        disabled: !modelReady,
        title: modelReady ? "Mark first-run setup complete" : "Configure a model first",
      }),
    ),
  );
  return nodes;
}

function renderWelcomeStep(step) {
  const stateName = String(step.status || "pending");
  const badgeClass = stateName === "done" ? "badge-ok" : stateName === "pending" ? "badge-danger" : "";
  const nodes = [
    el(
      "div",
      { class: "card-head" },
      el(
        "div",
        {},
        el("div", { class: "card-title", text: step.title }),
        el("div", { class: "card-sub", text: step.detail }),
      ),
      el("span", { class: "spacer" }),
      badge(stateName.toUpperCase(), badgeClass),
    ),
  ];
  if (step.action) nodes.push(el("div", { class: "mt-2", text: step.action }));
  if (step.degraded) {
    nodes.push(el("div", { class: "small-note mt-2", text: welcomeFallback(step) }));
  }
  return el("section", { class: "card" }, nodes);
}

function welcomeFallback(step) {
  switch (step.id) {
    case "model":
      return "Offline fallback: start `sbotd --mock` to use the deterministic mock model without an API key.";
    case "channel":
      return "Fallback: the CLI works without a channel; connect Feishu or email later in Settings.";
    case "remote":
      return "Fallback: local/loopback control works without a public domain; the Quick Tunnel demo remains available.";
    case "complete":
      return "Fallback: setup can finish as soon as the required model step is ready.";
    default:
      return "A local/offline fallback is available for this step.";
  }
}

function renderWelcomeComplete(status) {
  const elapsed =
    status.elapsed_secs !== null && status.elapsed_secs !== undefined
      ? formatDuration(status.elapsed_secs * 1000)
      : "—";
  return el(
    "section",
    { class: "card" },
    el(
      "div",
      { class: "card-head" },
      el(
        "div",
        {},
        el("div", { class: "card-title", text: "Setup complete" }),
        el("div", { class: "card-sub", text: `Finished in ${elapsed}.` }),
      ),
      el("span", { class: "spacer" }),
      badge("DONE", "badge-ok"),
    ),
    el(
      "div",
      { class: "card-actions mt-3" },
      button("Go to inbox", () => navigate("#/inbox"), { variant: "primary" }),
      button("Refresh", () => loadRoute({ quiet: true, forceRender: true }), { variant: "quiet" }),
    ),
  );
}

async function finishWelcome(btn) {
  setBusy(btn, true);
  try {
    const result = await client.rpc("onboarding.complete", { workspace_id: state.workspaceId });
    state.onboarding = result?.status || state.onboarding;
    state.actionError = null;
    announce("Setup complete.");
    navigate("#/inbox");
  } catch (error) {
    reportError(error);
  } finally {
    setBusy(btn, false);
  }
}

/* ------------------------------------------------------------- settings */

function renderWorkspaceDataSection() {
  const section = el("section", { class: "settings-section", id: "settings-workspace" });
  section.append(el("h2", { class: "settings-title", text: "Workspace data" }));
  section.append(
    el("div", {
      class: "small-note",
      text: "Export a portable JSON manifest for inspection or partial migration, or permanently delete this workspace and everything in it. Both actions are local-only.",
    }),
  );
  const workspace = state.workspaces.find((item) => item.id === state.workspaceId) || null;
  const workspaceName = workspace?.name || "";

  const exportCard = el("div", { class: "card mt-2" });
  exportCard.append(
    el(
      "div",
      { class: "row gap" },
      el("h3", { class: "settings-subtitle", text: "Export manifest" }),
      el("span", { class: "spacer" }),
      localOnlyTag(),
    ),
  );
  exportCard.append(
    el("div", {
      class: "small-note",
      text: "Includes the workspace record and settings, channels without configuration/secrets, up to 5000 tasks with runs, approvals, artifacts, receipts, memories without vectors, context packs, threads and triggers. Raw events, audit entries and channel secrets are excluded.",
    }),
  );
  exportCard.append(
    el("div", {
      class: "small-note mt-1",
      text: "This is not a restorable backup. For a full local migration use `sbotd --backup-to` and `sbotd --restore-from`.",
    }),
  );
  const exportPath = inputField({
    value: state.workspaceExportPath || "",
    placeholder: "/home/you/sbot-workspace.json",
    ariaLabel: "Workspace export path",
    onInput: (event) => {
      state.workspaceExportPath = event.currentTarget.value;
    },
  });
  const exportMessage = el("div", { class: "small-note", role: "status" });
  if (state.workspaceExportResult) {
    exportMessage.textContent = workspaceExportSummary(state.workspaceExportResult);
  } else if (state.workspaceExportError) {
    exportMessage.textContent = state.workspaceExportError;
    exportMessage.classList.add("field-error");
  }
  const exportSubmit = button("Export manifest", null, {
    type: "submit",
    variant: "primary",
    size: "sm",
  });
  const exportForm = el(
    "form",
    { class: "form-grid mt-2", novalidate: true },
    field("Path", exportPath, "The parent directory must already exist."),
    el("div", { class: "form-actions span-all" }, exportSubmit, exportMessage),
  );
  exportForm.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (exportSubmit.disabled) return;
    exportMessage.className = "small-note";
    exportMessage.textContent = "";
    state.workspaceExportError = null;
    const path = String(exportPath.value || "").trim();
    if (!path) {
      exportMessage.textContent = "Enter a destination path.";
      exportMessage.classList.add("field-error");
      return;
    }
    setBusy(exportSubmit, true);
    try {
      const result = await client.rpc("workspace.export", {
        workspace_id: state.workspaceId,
        path,
      });
      state.workspaceExportResult = result || null;
      state.workspaceExportError = null;
      state.workspaceExportPath = result?.path || path;
      state.actionNotice = `Workspace manifest written to ${result?.path || path}.`;
      scheduleRender();
    } catch (error) {
      const info = extractInfo(error);
      if (info.authRequired) {
        handleAuthLost(info);
        return;
      }
      state.workspaceExportError = info.localOnly
        ? "Workspace export is available only from the local desktop console."
        : info.message || "Could not write the workspace manifest.";
      state.workspaceExportResult = null;
      scheduleRender();
    } finally {
      setBusy(exportSubmit, false);
    }
  });
  exportCard.append(exportForm);
  section.append(exportCard);

  const dangerCard = el("div", { class: "card mt-3" });
  dangerCard.append(el("h3", { class: "settings-subtitle", text: "Danger zone" }));
  dangerCard.append(
    el("div", {
      class: "demo-warning",
      role: "alert",
      text: `Purge workspace "${workspaceName || state.workspaceId || "?"}" permanently deletes its tasks, runs, approvals, artifacts, receipts, memories, context packs, channels, devices, settings, events and audit entries. Other workspaces are not affected. If this is the last workspace, a new empty default workspace is created.`,
    }),
  );
  dangerCard.append(
    el("div", {
      class: "small-note mt-2",
      text: "Running or paused tasks block the purge; stop every task first. The purge itself cannot be undone.",
    }),
  );
  const nameConfirm = inputField({
    value: state.purgeNameDraft || "",
    placeholder: workspaceName || "workspace name",
    ariaLabel: "Type the workspace name to confirm purge",
    autocomplete: "off",
    onInput: (event) => {
      state.purgeNameDraft = event.currentTarget.value;
      updatePurgeButton();
    },
  });
  const checkbox = el("input", {
    type: "checkbox",
    checked: state.purgeChecked,
    onChange: (event) => {
      state.purgeChecked = event.currentTarget.checked;
      updatePurgeButton();
    },
  });
  const checkboxLabel = el(
    "label",
    { class: "checkbox mt-2" },
    checkbox,
    el("span", {
      text: "I understand this permanently deletes this workspace's local data and audit entries.",
    }),
  );
  const purgeMessage = el("div", { class: "small-note mt-2", role: "status" });
  if (state.purgeResult) {
    purgeMessage.textContent = workspacePurgeSummary(state.purgeResult);
  } else if (state.purgeError) {
    purgeMessage.textContent = state.purgeError;
    purgeMessage.classList.add("field-error");
  }
  const purgeButton = button(
    "Purge workspace",
    async () => {
      if (
        !workspacePurgeReady(workspaceName, nameConfirm.value, checkbox.checked) ||
        !state.workspaceId
      ) {
        return;
      }
      purgeMessage.className = "small-note mt-2";
      purgeMessage.textContent = "";
      state.purgeError = null;
      setBusy(purgeButton, true);
      try {
        const result = await client.rpc("workspace.purge", {
          workspace_id: state.workspaceId,
          confirm_name: nameConfirm.value,
        });
        state.purgeResult = result || null;
        state.purgeError = null;
        state.purgeNameDraft = "";
        state.purgeChecked = false;
        state.workspaceExportPath = "";
        state.workspaceExportResult = null;
        state.workspaceExportError = null;
        try {
          const listed = await client.rpc("workspace.list", {});
          state.workspaces = Array.isArray(listed?.workspaces) ? listed.workspaces : [];
          state.workspaceId =
            result?.new_default_workspace || state.workspaces[0]?.id || null;
        } catch (error) {
          const info = extractInfo(error);
          if (info.authRequired) {
            handleAuthLost(info);
            return;
          }
        }
        setNotice(`Workspace ${result?.name || ""} purged.`);
        await loadRoute({ quiet: true });
      } catch (error) {
        const info = extractInfo(error);
        if (info.authRequired) {
          handleAuthLost(info);
          return;
        }
        state.purgeError = info.localOnly
          ? "Workspace purge is available only from the local desktop console."
          : info.message || "Could not purge the workspace.";
        scheduleRender();
      } finally {
        setBusy(purgeButton, false);
      }
    },
    { variant: "danger", size: "sm", disabled: true },
  );
  function updatePurgeButton() {
    purgeButton.disabled = !workspacePurgeReady(
      workspaceName,
      nameConfirm.value,
      checkbox.checked,
    );
  }
  updatePurgeButton();
  dangerCard.append(
    el(
      "div",
      { class: "form-grid mt-2" },
      field(
        "Type the workspace name",
        nameConfirm,
        "Must match exactly, including capitalization.",
      ),
      checkboxLabel,
      el("div", { class: "form-actions span-all" }, purgeButton, purgeMessage),
    ),
  );
  section.append(dangerCard);
  return section;
}

function renderSettingsScreen() {
  const nodes = [
    screenHead("System", "Settings", "Local cockpit configuration, policy, cost and health.", []),
  ];
  nodes.push(...screenAlerts());
  if (loadingOrError(nodes, Boolean(state.serverInfo || state.settings || state.policy || state.costs || state.watchdog || state.privacy))) {
    return nodes;
  }

  const server = el("section", { class: "settings-section" });
  server.append(el("h2", { class: "settings-title", text: "Server" }));
  if (state.settingsErrors.server) {
    server.append(errorBlock({ message: state.settingsErrors.server }, () => loadRoute({ quiet: true })));
  } else if (state.serverInfo) {
    const quickTunnelDemo =
      Boolean(state.serverInfo.tunnel_demo_only) || state.serverInfo.tunnel_mode === "quick";
    server.append(
      el(
        "div",
        { class: "kv-grid" },
        kv("Version", state.serverInfo.version),
        kv("Protocol", String(state.serverInfo.protocol_version ?? "—")),
        kv("Workspace", state.serverInfo.workspace_id || "—"),
        kv("Model", state.serverInfo.model || "default"),
        kv("TLS", state.serverInfo.tls ? "enabled" : "disabled"),
        kv("Tunnel", state.serverInfo.tunnel || "direct"),
      ),
    );
    if (quickTunnelDemo) {
      server.append(
        el("div", {
          class: "demo-warning",
          role: "note",
          text: "Quick Tunnel is demo-only: random URL, no SLA, no uptime guarantee. Use a Named Tunnel for everyday remote access.",
        }),
      );
    }
  } else {
    server.append(el("div", { class: "small-note", text: "No server information." }));
  }
  nodes.push(server);

  const watchdog = el("section", { class: "settings-section" });
  watchdog.append(el("h2", { class: "settings-title", text: "Watchdog" }));
  watchdog.append(
    el("div", {
      class: "small-note",
      text: "Rule and grace changes are configuration-only in M1 and require a local restart/operator approval.",
    }),
  );
  if (state.settingsErrors.watchdog) {
    watchdog.append(errorBlock({ message: state.settingsErrors.watchdog }, () => loadRoute({ quiet: true })));
  } else if (state.watchdog) {
    watchdog.append(
      el(
        "div",
        { class: "kv-grid" },
        kv("Running", state.watchdog.running ? "yes" : "no"),
        kv("Last tick", state.watchdog.last_tick_at ? formatRelativeTime(state.watchdog.last_tick_at) : "—"),
        kv("Alerts", String((state.watchdog.alerts || []).length)),
      ),
    );
    for (const alert of state.watchdog.alerts || []) {
      const card = el(
        "div",
        { class: "alert-card mt-2" },
        el("pre", { class: "code", text: truncate(formatJson(alert), 1600) }),
      );
      if (alert?.task_id) {
        card.append(
          button("Diagnose", () => openDiagnosis(alert.task_id), {
            size: "sm",
            variant: "quiet",
            title: "Explain why this task is stuck, failed or waiting",
          }),
        );
      }
      watchdog.append(card);
    }
    if (!(state.watchdog.alerts || []).length) {
      watchdog.append(el("div", { class: "small-note mt-2", text: "No watchdog alerts." }));
    }
  }
  nodes.push(watchdog);

  const costs = el("section", { class: "settings-section", id: "settings-cost" });
  costs.append(el("h2", { class: "settings-title", text: "Cost" }));
  if (state.settingsErrors.costs) {
    costs.append(errorBlock({ message: state.settingsErrors.costs }, () => loadRoute({ quiet: true })));
  } else if (state.costs) {
    costs.append(renderCostConsole(state.costs));
  }
  nodes.push(costs);

  const policy = el("section", { class: "settings-section" });
  policy.append(el("h2", { class: "settings-title", text: "Policy" }));
  if (state.settingsErrors.policy) {
    policy.append(errorBlock({ message: state.settingsErrors.policy }, () => loadRoute({ quiet: true })));
  } else if (state.policy) {
    const rules = Array.isArray(state.policy.rules) ? state.policy.rules : [];
    const table = el(
      "table",
      { class: "table" },
      el(
        "thead",
        {},
        el(
          "tr",
          {},
          el("th", { text: "Rule" }),
          el("th", { text: "Effect" }),
          el("th", { text: "Risk" }),
          el("th", { text: "Hits" }),
          el("th", { text: "Reason / approvers" }),
        ),
      ),
      el(
        "tbody",
        {},
        ...rules.map((rule) =>
          el(
            "tr",
            {},
            el("td", { class: "mono", text: rule.id }),
            el("td", {}, badge(rule.effect, rule.effect === "deny" ? "danger" : rule.effect === "ask" ? "warning" : "success")),
            el("td", {}, riskBadge(rule.risk)),
            el("td", { text: String(rule.hits ?? 0) }),
            el("td", {
              text:
                [rule.reason, (rule.approvers || []).length ? `approvers: ${rule.approvers.join(", ")}` : null]
                  .filter(Boolean)
                  .join(" · ") || "—",
            }),
          ),
        ),
      ),
    );
    const previewResult = el("div", { class: "muted mt-2", text: "No preview yet." });
    const toolInput = el("input", { class: "input", value: "fs.write", "aria-label": "Tool" });
    const riskSelect = el(
      "select",
      { class: "select", "aria-label": "Risk" },
      ...["R0", "R1", "R2", "R3"].map((risk) => el("option", { value: risk, text: risk })),
    );
    riskSelect.value = "R2";
    const autonomySelect = el(
      "select",
      { class: "select", "aria-label": "Autonomy" },
      ...["L0", "L1", "L2", "L3", "L4"].map((level) => el("option", { value: level, text: level })),
    );
    autonomySelect.value = "L2";
    const previewButton = el("button", { class: "btn", type: "button", text: "Simulate" });
    previewButton.addEventListener("click", async () => {
      previewButton.disabled = true;
      try {
        const preview = await client.rpc("policy.preview", {
          tool: toolInput.value.trim(),
          arguments: {},
          risk: riskSelect.value,
          autonomy: autonomySelect.value,
        });
        previewResult.textContent = `${String(preview.decision || "unknown").toUpperCase()} · rule ${preview.rule_id || "—"}${
          preview.reason ? ` · ${preview.reason}` : ""
        }${preview.ttl_secs ? ` · ttl ${preview.ttl_secs}s` : ""}`;
      } catch (error) {
        previewResult.textContent = `Preview failed: ${error?.message || String(error)}`;
      } finally {
        previewButton.disabled = false;
      }
    });
    policy.append(
      el(
        "div",
        { class: "card" },
        el("div", { class: "create-summary", text: `Read-only policy · version ${state.policy.version ?? "—"}` }),
        rules.length ? table : el("div", { class: "muted", text: "No policy rules configured." }),
        el("h3", { class: "settings-subtitle", text: "Preview" }),
        el("div", { class: "row gap" }, toolInput, riskSelect, autonomySelect, previewButton),
        previewResult,
      ),
      el(
        "details",
        { class: "card mt-2" },
        el("summary", { class: "create-summary", text: "Raw policy JSON" }),
        el("pre", { class: "code raw-json mt-2", text: truncate(formatJson(state.policy.policy), 12000) }),
      ),
    );
  }
  nodes.push(policy);

  nodes.push(renderPrivacySection());
  nodes.push(renderDiagnosticsExportCard());
  nodes.push(renderAuditExportCard());
  nodes.push(renderMetricsCard());
  nodes.push(renderSettingsEditor());
  nodes.push(renderWorkspaceDataSection());
  return nodes;
}

function openDiagnosis(taskId) {
  const dialog = openModal({
    title: "Task diagnosis",
    subtitle: String(taskId),
    body: loadingBlock("Diagnosing task"),
    foot: [button("Close", () => closeModal(), { variant: "quiet" })],
  });
  const token = dialog.token;

  async function load() {
    replaceModalBody(loadingBlock("Diagnosing task"));
    try {
      const diagnosis = await client.rpc("watchdog.diagnose", { task_id: taskId });
      if (token !== modalToken) return;
      const facts = Array.isArray(diagnosis?.facts) ? diagnosis.facts : [];
      const actions = Array.isArray(diagnosis?.suggested_actions) ? diagnosis.suggested_actions : [];
      const generated =
        diagnosis?.generated_by === "model"
          ? `Generated by model ${diagnosis.model || "unknown"} from redacted facts.`
          : "Generated by deterministic rules from redacted facts.";
      replaceModalBody(
        el(
          "div",
          { class: "stack" },
          el("p", { text: diagnosis?.summary || "No diagnosis summary." }),
          diagnosisList("Facts", facts),
          diagnosisList("Suggested actions", actions),
          el("div", { class: "small-note mt-2", text: generated }),
          el("div", {
            class: "small-note mt-2",
            text: "Rule and grace changes are configuration-only in M1 and require a local restart/operator approval.",
          }),
        ),
      );
    } catch (error) {
      if (token !== modalToken) return;
      const info = extractInfo(error);
      if (info.authRequired) {
        closeModal();
        handleAuthLost(info);
        return;
      }
      replaceModalBody(errorBlock(info, load));
    }
  }

  load();
}

function diagnosisList(title, items) {
  if (!items.length) {
    return el("div", { class: "small-note mt-2", text: `${title}: none.` });
  }
  return el(
    "div",
    { class: "mt-3" },
    el("div", { class: "kv-key", text: title }),
    el("ul", { class: "stack" }, ...items.map((item) => el("li", { text: String(item) }))),
  );
}

function renderPrivacySection() {
  const section = el(
    "section",
    { class: "settings-section" },
    el("h2", { class: "settings-title", text: "Privacy" }),
  );
  if (state.settingsErrors.privacy) {
    section.append(errorBlock({ message: state.settingsErrors.privacy }, () => loadRoute({ quiet: true })));
    return section;
  }
  if (!state.privacy) {
    section.append(el("div", { class: "small-note", text: "No privacy status." }));
    return section;
  }
  const privacy = privacyStatusView(state.privacy);
  section.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Local first", privacy.localFirst ? "yes" : "no"),
      kv("Telemetry", privacy.telemetryLabel),
      kv("Retention", privacy.retentionLabel),
      kv("Diagnostics", privacy.diagnosticsLabel),
    ),
    el("p", { class: "small-note mt-2", text: `Model data policy: ${privacy.modelDataPolicy}` }),
  );
  const targetList = (title, targets) =>
    el(
      "div",
      { class: "mt-3" },
      el("div", { class: "kv-key", text: title }),
      targets.length
        ? el("div", { class: "chips mt-2" }, targets.map((target) => el("span", { class: "chip", text: target })))
        : el("div", { class: "small-note", text: "none" }),
    );
  section.append(
    targetList("Export (local copies)", privacy.exportTargets),
    targetList("Delete (irreversible)", privacy.deleteTargets),
    el("div", {
      class: "small-note mt-2",
      text: "Audit entries are retained after a task purge so the accountability chain stays verifiable.",
    }),
  );
  return section;
}

function renderDiagnosticsExportCard() {
  const section = el(
    "section",
    { class: "settings-section", id: "settings-diagnostics" },
    el(
      "h2",
      { class: "settings-title" },
      el("span", { text: "Diagnostics" }),
      state.isLocal ? null : localOnlyTag(),
    ),
  );
  const error = el("div", { class: "field-error", role: "alert", text: state.diagnosticsError || "" });
  const pathInput = inputField({
    value: state.diagnosticsPath,
    placeholder: "sbot-diagnostics.json",
    ariaLabel: "Diagnostics bundle path",
    onInput: (event) => {
      state.diagnosticsPath = event.currentTarget.value;
    },
  });
  if (!state.isLocal) pathInput.disabled = true;
  const submit = button("Export diagnostics", null, {
    type: "submit",
    variant: "primary",
    size: "sm",
    disabled: !state.isLocal,
  });
  const form = el(
    "form",
    { class: "form-grid" },
    el(
      "div",
      { class: "span-all" },
      field(
        "Bundle path",
        pathInput,
        "Absolute path, or relative to the daemon working directory. The parent folder must exist. The bundle is redacted (tokens/secrets removed) and is written locally; nothing is uploaded.",
      ),
    ),
    el("div", { class: "form-actions span-all" }, submit, error),
  );
  if (!state.isLocal) {
    form.prepend(
      el("div", {
        class: "local-only-note span-all",
        text: "Diagnostics export is available only from the local desktop console. Listing and viewing remain available remotely.",
      }),
    );
  }
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    error.textContent = "";
    const path = pathInput.value.trim();
    if (!path) {
      error.textContent = "Enter a destination path.";
      pathInput.focus();
      return;
    }
    const confirmed = await confirmDialog(diagnosticsConfirmOptions());
    if (!confirmed) return;
    setBusy(submit, true);
    try {
      const result = await client.rpc("diagnostics.export", {
        workspace_id: state.workspaceId || undefined,
        path,
      });
      state.diagnosticsPath = path;
      state.diagnosticsExport = result;
      state.diagnosticsError = null;
      setNotice("Diagnostics bundle exported.");
      renderAll({ force: true });
    } catch (err) {
      setBusy(submit, false);
      const info = extractInfo(err);
      if (info.authRequired) return;
      state.diagnosticsError = info.message;
      state.actionNotice = null;
      state.localOnlyNotice = info.localOnly
        ? "Diagnostics export is available only from the local desktop console."
        : null;
      renderAll({ force: true });
    }
  });

  section.append(form);
  if (!state.isLocal) section.append(el("div", { class: "small-note mt-2", text: "The path field is disabled for remote sessions." }));
  if (state.diagnosticsExport) {
    const data = state.diagnosticsExport;
    const sections = Array.isArray(data.sections) ? data.sections : [];
    section.append(
      el(
        "div",
        { class: "diagnostics-result mt-3", role: "status" },
        el(
          "div",
          { class: "kv-grid" },
          kv("Path", data.path),
          kv("Bytes", String(data.bytes ?? "—")),
          kv("Generated", data.generated_at ? formatTimestamp(data.generated_at) : "—"),
          kv("Sections", String(sections.length)),
        ),
        sections.length
          ? el(
              "div",
              { class: "chips mt-2" },
              sections.map((name) => el("span", { class: "chip", text: name })),
            )
          : null,
      ),
    );
  }
  return section;
}

function renderAuditExportCard() {
  const section = el(
    "section",
    { class: "settings-section", id: "settings-audit" },
    el(
      "h2",
      { class: "settings-title" },
      el("span", { text: "Audit" }),
      state.isLocal ? null : localOnlyTag(),
    ),
  );
  section.append(
    el("div", {
      class: "small-note",
      text: "Export the append-only audit chain as JSON Lines. Secrets are removed, but the file may still contain local metadata such as actor names, task ids and paths. Review it before sharing.",
    }),
  );
  const error = el("div", { class: "field-error", role: "alert", text: state.auditExportError || "" });
  const pathInput = inputField({
    value: state.auditExportPath,
    placeholder: "sbot-audit.jsonl",
    ariaLabel: "Audit export path",
    onInput: (event) => {
      state.auditExportPath = event.currentTarget.value;
    },
  });
  if (!state.isLocal) pathInput.disabled = true;
  const submit = button("Export audit", null, {
    type: "submit",
    variant: "primary",
    size: "sm",
    disabled: !state.isLocal,
  });
  const form = el(
    "form",
    { class: "form-grid" },
    el(
      "div",
      { class: "span-all" },
      field(
        "Path",
        pathInput,
        "Absolute path, or relative to the daemon working directory. The parent folder must exist. The file is written locally; nothing is uploaded.",
      ),
    ),
    el("div", { class: "form-actions span-all" }, submit, error),
  );
  if (!state.isLocal) {
    form.prepend(
      el("div", {
        class: "local-only-note span-all",
        text: "Audit export is available only from the local desktop console.",
      }),
    );
  }
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    error.textContent = "";
    const path = pathInput.value.trim();
    if (!path) {
      error.textContent = "Enter a destination path.";
      pathInput.focus();
      return;
    }
    const confirmed = await confirmDialog({
      title: "Export audit log?",
      body: "The JSON Lines export is redacted, but it may still contain local metadata such as actor names, task ids and paths. Review it before sharing.",
      confirmLabel: "Export audit",
    });
    if (!confirmed) return;
    setBusy(submit, true);
    try {
      const result = await client.rpc("audit.export", {
        workspace_id: state.workspaceId || undefined,
        path,
      });
      state.auditExportPath = result?.path || path;
      state.auditExportResult = result || null;
      state.auditExportError = null;
      setNotice(`Audit export written to ${result?.path || path}.`);
      renderAll({ force: true });
    } catch (err) {
      const info = extractInfo(err);
      if (info.authRequired) {
        handleAuthLost(info);
        return;
      }
      state.auditExportError = info.localOnly
        ? "Audit export is available only from the local desktop console."
        : info.message || "Could not write the audit export.";
      renderAll({ force: true });
    } finally {
      setBusy(submit, false);
    }
  });
  section.append(form);
  if (!state.isLocal) {
    section.append(
      el("div", {
        class: "small-note mt-2",
        text: "The path field is disabled for remote sessions.",
      }),
    );
  }
  if (state.auditExportResult) {
    const data = state.auditExportResult;
    section.append(
      el(
        "div",
        { class: "diagnostics-result mt-3", role: "status" },
        el(
          "div",
          { class: "kv-grid" },
          kv("Path", data.path),
          kv("Bytes", String(data.bytes ?? "—")),
          kv("Entries", String(data.entries ?? "—")),
          kv("Generated", data.generated_at ? formatTimestamp(data.generated_at) : "—"),
        ),
      ),
    );
  }
  return section;
}

function renderMetricsCard() {
  const section = el(
    "section",
    { class: "settings-section" },
    el("h2", { class: "settings-title", text: "Metrics" }),
    el("p", {
      class: "small-note",
      text: "Prometheus text exposition for task, approval, notification, watchdog and cost gauges.",
    }),
    el(
      "div",
      { class: "card-actions mt-2" },
      button("View metrics", openMetricsModal, { size: "sm", variant: "primary" }),
      el("a", {
        class: "btn btn-sm",
        href: "/metrics",
        target: "_blank",
        rel: "noreferrer noopener",
        text: "Open /metrics in a new tab",
      }),
    ),
    el("div", {
      class: "small-note mt-2",
      text: "Metrics accept the local token or a paired token with task.read. A new tab cannot attach the Authorization header, so it may return 401 on remote sessions — use View metrics instead.",
    }),
  );
  return section;
}

function openMetricsModal() {
  const dialog = openModal({
    title: "Metrics",
    subtitle: "/metrics · Prometheus text format",
    wide: true,
    body: loadingBlock("Fetching /metrics"),
    foot: [button("Close", () => closeModal(), { variant: "quiet" })],
  });
  const token = dialog.token;

  async function load() {
    replaceModalBody(loadingBlock("Fetching /metrics"));
    try {
      const headers = { Accept: "text/plain" };
      if (client.token) headers.Authorization = `Bearer ${client.token}`;
      const response = await fetch("/metrics", {
        method: "GET",
        credentials: "same-origin",
        cache: "no-store",
        headers,
      });
      const text = await response.text();
      if (token !== modalToken) return;
      if (!response.ok) {
        const parsed = safeJsonParse(text);
        const message =
          parsed.ok && isObj(parsed.value)
            ? parsed.value.error || `HTTP ${response.status}`
            : truncate(text || `HTTP ${response.status}`, 300);
        replaceModalBody(
          el(
            "div",
            { class: "error-panel", role: "alert" },
            el(
              "div",
              { class: "row" },
              el("strong", { text: "Metrics unavailable" }),
              badge(String(response.status), "mono"),
              el("span", { class: "spacer" }),
              button("Retry", load, { size: "sm" }),
            ),
            el("div", { class: "mt-2", text: message }),
            el("div", {
              class: "local-only-note",
              text: "The daemon requires the local token or a paired token with task.read. This console sent its session token; a plain new-tab link cannot.",
            }),
          ),
        );
        return;
      }
      replaceModalBody(
        el("pre", { class: "code metrics-text", text: text || "(empty metrics body)" }),
      );
    } catch (err) {
      if (token !== modalToken) return;
      replaceModalBody(
        el(
          "div",
          { class: "error-panel", role: "alert" },
          el(
            "div",
            { class: "row" },
            el("strong", { text: "Could not load metrics" }),
            el("span", { class: "spacer" }),
            button("Retry", load, { size: "sm" }),
          ),
          el("div", { class: "mt-2", text: err?.message || "Network request failed." }),
        ),
      );
    }
  }

  load();
}

const COST_DIMENSIONS = [
  ["task", "Tasks"],
  ["model", "Models"],
  ["tool", "Tools"],
  ["workspace", "Workspaces"],
  ["day", "Days"],
];

function costDollarsInput(micros) {
  const n = Number(micros);
  if (!Number.isFinite(n) || n <= 0) return "";
  return String(n / 1_000_000);
}

function costMicrosFromDollars(raw) {
  const text = String(raw ?? "").trim();
  if (!text) return { value: null };
  const dollars = Number(text);
  if (!Number.isFinite(dollars) || dollars <= 0) {
    return { error: "Enter a positive dollar amount, or leave blank to unset." };
  }
  return { value: Math.round(dollars * 1_000_000) };
}

function formatPercent(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return "—";
  return `${n >= 100 ? n.toFixed(0) : n.toFixed(1)}%`;
}

function renderCostConsole(costs) {
  const wrap = el("div", { class: "stack" });
  const budget = costs?.budget || {};
  const threshold = Number(budget.alert_at_percent ?? 80);
  const todayPercent = budgetPercent(budget.today_micros, budget.daily_micros);
  const monthPercent = budgetPercent(budget.month_micros, budget.monthly_micros);
  if (budget.alert === true) {
    const reached = [];
    if (todayPercent !== null && todayPercent >= threshold) {
      reached.push(`daily ${formatPercent(todayPercent)}`);
    }
    if (monthPercent !== null && monthPercent >= threshold) {
      reached.push(`monthly ${formatPercent(monthPercent)}`);
    }
    wrap.append(
      el("div", {
        class: "cost-alert",
        role: "alert",
        text: `Budget alert: ${reached.length ? reached.join(" and ") : "threshold reached"} of the configured budget (alert at ${threshold}%).`,
      }),
    );
  }
  wrap.append(
    el(
      "div",
      { class: "kv-grid" },
      kv("Total", formatCost(costs.total_micros)),
      kv("Tasks", String(costs.tasks ?? 0)),
      kv(
        "Today",
        `${formatCost(budget.today_micros)}${
          budget.today_percent !== null && budget.today_percent !== undefined
            ? ` · ${formatPercent(budget.today_percent)}`
            : ""
        }`,
      ),
      kv(
        "This month",
        `${formatCost(budget.month_micros)}${
          budget.month_percent !== null && budget.month_percent !== undefined
            ? ` · ${formatPercent(budget.month_percent)}`
            : ""
        }`,
      ),
    ),
  );
  wrap.append(renderCostBudgetForm(budget));
  wrap.append(renderCostBreakdown(costs));
  wrap.append(renderCostExportForm());
  return wrap;
}

function renderCostBudgetForm(budget) {
  const wrap = el("div", { class: "card mt-3" });
  wrap.append(el("h3", { class: "settings-subtitle", text: "Budget" }));
  wrap.append(
    el("div", {
      class: "small-note",
      text: "Limits are enforced on receipted action cost, using UTC day and month boundaries. Blank limits are unset.",
    }),
  );
  const daily = inputField({
    type: "number",
    value: costDollarsInput(budget.daily_micros),
    placeholder: "unset",
    min: "0.01",
    step: "0.01",
    ariaLabel: "Daily budget in USD",
  });
  const monthly = inputField({
    type: "number",
    value: costDollarsInput(budget.monthly_micros),
    placeholder: "unset",
    min: "0.01",
    step: "0.01",
    ariaLabel: "Monthly budget in USD",
  });
  const alert = inputField({
    type: "number",
    value: String(budget.alert_at_percent ?? 80),
    min: "1",
    max: "100",
    step: "1",
    ariaLabel: "Budget alert threshold percent",
  });
  const message = el("div", { class: "small-note", role: "status" });
  const save = button("Save budget", null, { type: "submit", variant: "primary", size: "sm" });
  const form = el(
    "form",
    { class: "form-grid mt-2", novalidate: true },
    field("Daily (USD)", daily, "Daily limit; blank disables it."),
    field("Monthly (USD)", monthly, "Monthly limit; blank disables it."),
    field("Alert at (%)", alert, "1–100. Dashboard warning only in M2."),
    el("div", { class: "form-actions span-all" }, save, message),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (save.disabled) return;
    message.className = "small-note";
    message.textContent = "";
    const dailyParsed = costMicrosFromDollars(daily.value);
    const monthlyParsed = costMicrosFromDollars(monthly.value);
    const percent = Number(alert.value);
    if (dailyParsed.error || monthlyParsed.error) {
      message.textContent = dailyParsed.error || monthlyParsed.error;
      message.classList.add("field-error");
      return;
    }
    if (!Number.isInteger(percent) || percent < 1 || percent > 100) {
      message.textContent = "Alert percent must be a whole number between 1 and 100.";
      message.classList.add("field-error");
      return;
    }
    setBusy(save, true);
    try {
      const result = await client.rpc("cost.budget.set", {
        workspace_id: state.workspaceId,
        daily_micros: dailyParsed.value,
        monthly_micros: monthlyParsed.value,
        alert_at_percent: percent,
      });
      state.costs = { ...state.costs, budget: result?.status || budget };
      state.actionNotice = "Cost budget saved.";
      scheduleRender();
    } catch (error) {
      const info = extractInfo(error);
      if (info.authRequired) {
        handleAuthLost(info);
        return;
      }
      message.textContent = info.localOnly
        ? "Cost budgets can be changed only from the local desktop console."
        : info.message || "Could not save the cost budget.";
      message.classList.add("field-error");
    } finally {
      setBusy(save, false);
    }
  });
  wrap.append(form);
  return wrap;
}

function renderCostBreakdown(costs) {
  const wrap = el("div", { class: "mt-3" });
  wrap.append(el("h3", { class: "settings-subtitle", text: "Breakdown" }));
  const dimension = COST_DIMENSIONS.some(([key]) => key === state.costDimension)
    ? state.costDimension
    : "task";
  const tabs = el(
    "div",
    { class: "memory-filters", role: "tablist", "aria-label": "Cost dimension" },
    COST_DIMENSIONS.map(([key, label]) =>
      el("button", {
        type: "button",
        class: `tab ${dimension === key ? "is-active" : ""}`,
        role: "tab",
        "aria-selected": String(dimension === key),
        text: label,
        onClick: () => {
          state.costDimension = key;
          scheduleRender();
        },
      }),
    ),
  );
  wrap.append(tabs);
  const rows = costRows(costs, dimension);
  if (!rows.length) {
    wrap.append(el("div", { class: "small-note", text: "No cost data for this dimension." }));
    return wrap;
  }
  wrap.append(
    el(
      "div",
      { class: "table-wrap" },
      el(
        "table",
        { class: "data-table" },
        el(
          "thead",
          {},
          el(
            "tr",
            {},
            el("th", { text: dimension === "day" ? "Date" : "Name" }),
            el("th", { text: "Cost" }),
            el("th", { text: "Calls" }),
          ),
        ),
        el(
          "tbody",
          {},
          ...rows.map((row) =>
            el(
              "tr",
              {},
              el("td", { class: "mono", text: row.name }),
              el("td", { text: formatCost(row.micros) }),
              el("td", { text: String(row.calls) }),
            ),
          ),
        ),
      ),
    ),
  );
  return wrap;
}

function renderCostExportForm() {
  const wrap = el("div", { class: "card mt-3" });
  wrap.append(el("h3", { class: "settings-subtitle", text: "Export" }));
  wrap.append(el("div", { class: "row gap" }, el("span", { text: "Write a local CSV or JSON summary." }), localOnlyTag()));
  wrap.append(
    el("div", {
      class: "small-note",
      text: "The parent directory must already exist. CSV is a flat dimension,name,micros,calls table; JSON contains the full summary.",
    }),
  );
  const pathInput = inputField({
    value: state.costExportPath || "",
    placeholder: "/home/you/sbot-cost.csv",
    ariaLabel: "Cost export path",
    onInput: (event) => {
      state.costExportPath = event.currentTarget.value;
    },
  });
  const formatSelect = el(
    "select",
    {
      class: "select",
      "aria-label": "Cost export format",
      onChange: (event) => {
        state.costExportFormat = event.currentTarget.value;
      },
    },
    el("option", { value: "csv", text: "CSV", selected: state.costExportFormat !== "json" }),
    el("option", { value: "json", text: "JSON", selected: state.costExportFormat === "json" }),
  );
  const message = el("div", { class: "small-note", role: "status" });
  if (state.costExportResult) {
    const result = state.costExportResult;
    message.textContent = `Wrote ${result.bytes ?? 0} bytes to ${result.path || "the export path"} (${
      result.format || "csv"
    }).`;
  }
  const submit = button("Export", null, { type: "submit", variant: "primary", size: "sm" });
  const form = el(
    "form",
    { class: "form-grid mt-2", novalidate: true },
    field("Path", pathInput, "Absolute path recommended."),
    field("Format", formatSelect),
    el("div", { class: "form-actions span-all" }, submit, message),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (submit.disabled) return;
    message.className = "small-note";
    message.textContent = "";
    const path = String(pathInput.value || "").trim();
    if (!path) {
      message.textContent = "Enter a destination path.";
      message.classList.add("field-error");
      return;
    }
    setBusy(submit, true);
    try {
      const result = await client.rpc("cost.export", {
        workspace_id: state.workspaceId,
        path,
        format: formatSelect.value,
      });
      state.costExportResult = result || null;
      state.costExportPath = result?.path || path;
      state.actionNotice = `Cost export written to ${result?.path || path}.`;
      scheduleRender();
    } catch (error) {
      const info = extractInfo(error);
      if (info.authRequired) {
        handleAuthLost(info);
        return;
      }
      message.textContent = info.localOnly
        ? "Cost export is available only from the local desktop console."
        : info.message || "Could not write the cost export.";
      message.classList.add("field-error");
    } finally {
      setBusy(submit, false);
    }
  });
  wrap.append(form);
  return wrap;
}

function renderSettingsEditor() {
  const error = el("div", { class: "field-error", role: "alert" });
  const textarea = textareaField({
    value: formatJson(state.settings ?? {}),
    rows: 14,
    spellcheck: "false",
    ariaLabel: "Settings JSON",
  });
  textarea.classList.add("json-editor");
  const save = button("Save settings", null, { type: "submit", variant: "primary", size: "sm" });
  const form = el(
    "form",
    { class: "mt-2" },
    el("div", { class: "row" }, el("span", { class: "local-only", text: "local only" })),
    textarea,
    el("div", { class: "form-actions" }, save, error),
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    error.textContent = "";
    const parsed = safeJsonParse(textarea.value);
    if (!parsed.ok) {
      error.textContent = `Invalid JSON: ${parsed.error}`;
      textarea.focus();
      return;
    }
    if (!isObj(parsed.value)) {
      error.textContent = "Settings must be a JSON object.";
      return;
    }
    setBusy(save, true);
    try {
      const result = await client.rpc("settings.update", { settings: parsed.value });
      if (isQueuedResult(result)) {
        setBusy(save, false);
        queuedNotice("Settings update");
        return;
      }
      state.settings = result?.settings ?? parsed.value;
      setNotice("Settings saved.");
      renderAll({ force: true });
    } catch (err) {
      setBusy(save, false);
      const info = extractInfo(err);
      if (info.authRequired) return;
      error.textContent = info.message;
      if (info.localOnly) {
        state.localOnlyNotice = "Settings can be changed only from the local desktop console.";
        renderAll({ force: true });
      }
    }
  });
  return el(
    "section",
    { class: "settings-section" },
    el(
      "h2",
      { class: "settings-title" },
      el("span", { text: "Settings JSON" }),
      state.isLocal ? null : el("span", { class: "local-only", text: "local only" }),
    ),
    form,
  );
}

/* ------------------------------------------------------------- inspector */

function inspectorSection(title, children) {
  return el(
    "section",
    { class: "card" },
    el("h2", { class: "card-title", text: title }),
    el("div", { class: "card-body" }, children),
  );
}

function renderInspector() {
  const nodes = [];
  if (state.watchdogAlerts.length) {
    const alerts = state.watchdogAlerts.slice(-3);
    nodes.push(
      inspectorSection(
        "Watchdog alerts",
        alerts.map((alert) =>
          el("div", { class: "alert-card is-danger" }, el("div", { text: alert.message || alert.kind || "Watchdog alert" })),
        ),
      ),
    );
  }
  const route = state.route;
  if (route.name === "inbox") {
    nodes.push(
      inspectorSection("Daily brief", [
        el("p", { class: "small-note", text: "A compact summary of completed work, decisions, anomalies and cost." }),
        el("div", { class: "card-actions mt-2" }, button("Open brief", openBrief, { size: "sm", variant: "primary" })),
      ]),
    );
    if (state.inboxSummary) {
      nodes.push(
        inspectorSection("Attention budget", [
          el("div", { class: "kv-grid" }, kv("Used", budgetStatus(state.inboxSummary.interruptions_today, state.inboxSummary.interruption_budget).text)),
          el("div", { class: "kv-grid mt-2" }, kv("DND", state.inboxSummary.do_not_disturb ? "on" : "off")),
        ]),
      );
    }
    nodes.push(inspectorSection("Interruptions", [el("div", { class: "small-note", text: "Ack clears an item. Snooze returns it at the chosen time. The daily brief merges overflow." })]));
  } else if (route.name === "tasks") {
    const counts = state.tasks.reduce((acc, task) => {
      acc[task.state] = (acc[task.state] || 0) + 1;
      return acc;
    }, {});
    nodes.push(
      inspectorSection(
        "Task states",
        Object.entries(counts).map(([key, value]) => kv(formatState(key), String(value))),
      ),
    );
    nodes.push(inspectorSection("Create", [el("div", { class: "small-note", text: "Autonomy controls how often the agent asks. Risk ceiling caps what it may request; R2/R3 still require approval." })]));
  } else if (route.name === "task" && state.taskDetail?.task?.id === route.id) {
    const detail = state.taskDetail;
    const runs = Array.isArray(detail.runs) ? detail.runs : [];
    if (runs.length) {
      nodes.push(
        inspectorSection(
          "Runs",
          runs.map((run) =>
            el(
              "div",
              { class: "kv" },
              el("div", { class: "kv-key", text: run.model || "model" }),
              el("div", { class: "kv-value", text: formatState(run.state) }),
              run.report ? el("div", { class: "small-note", text: `${formatCost(run.report.cost_micros)} · ${formatDuration(run.report.duration_ms)}` }) : null,
            ),
          ),
        ),
      );
    }
    if (detail.receipt) {
      nodes.push(
        inspectorSection("Receipt", [
          el("div", { class: "row" }, stateBadge(detail.receipt.state), el("span", { class: "mono small-note", text: detail.receipt.id })),
          renderUndoStrip(detail.receipt, detail.task.id),
          el("div", { class: "card-actions mt-2" }, el("a", { class: "btn btn-sm", href: receiptHref(detail.task.id), text: "Open receipt" })),
        ]),
      );
    }
    const artifacts = Array.isArray(detail.artifacts) ? detail.artifacts : [];
    nodes.push(
      inspectorSection(
        "Artifacts",
        artifacts.length
          ? artifacts.map((artifact) =>
              el(
                "div",
                { class: "row" },
                badge(artifact.kind || "artifact", "mono"),
                externalLink(artifact.uri || artifact.id, artifact.uri),
              ),
            )
          : [el("div", { class: "small-note", text: "No artifacts." })],
      ),
    );
    const approvals = Array.isArray(detail.approvals) ? detail.approvals : [];
    nodes.push(
      inspectorSection(
        "Approvals",
        approvals.length
          ? approvals.map((approval) =>
              el(
                "div",
                { class: "stack" },
                el(
                  "div",
                  { class: "row" },
                  riskBadge(approval.risk),
                  stateBadge(approval.state),
                  el("span", { class: "small-note", text: approval.action?.tool || "" }),
                ),
              ),
            )
          : [el("div", { class: "small-note", text: "No approvals." })],
      ),
    );
    const cost = taskCostMicros(detail.task);
    nodes.push(
      inspectorSection("Cost / context", [
        kv("Cost so far", formatCost(cost)),
        kv("Source", detail.task.mandate?.source || "web"),
        kv("Device", taskDeviceChipValue(detail.task)),
      ]),
    );
  } else if (route.name === "approvals") {
    const pending = state.approvals.filter((approval) => approval.state === "pending");
    nodes.push(
      inspectorSection("Guardrails", [
        el("div", { class: "stack" },
          el("div", { class: "small-note", text: `${pending.length} pending. TTL countdown refreshes every second.` }),
          el("div", { class: "small-note", text: "R3 needs the 6-digit second code. Batch approval is R2 only; R3 is never batched." }),
          el("div", { class: "small-note", text: "Modify-then-approve sends edited arguments with the decision." }),
        ),
      ]),
    );
  } else if (route.name === "receipts" || route.name === "receipt") {
    nodes.push(
      inspectorSection("Undo rules", [
        el("div", { class: "stack" },
          el("div", { class: "small-note", text: "Undo is available inside the receipt window. The countdown turns red in the final 60 seconds." }),
          el("div", { class: "small-note", text: "Failures are never silent: inspect affected paths and repair manually." }),
        ),
      ]),
    );
  } else if (route.name === "context-packs" || route.name === "context-pack") {
    const packs = state.contextPacks;
    const active = packs.filter((pack) => pack?.state === "active").length;
    nodes.push(
      inspectorSection("Context packs", [
        el("div", { class: "small-note", text: `${packs.length} pack${packs.length === 1 ? "" : "s"} · ${active} active.` }),
        el("div", { class: "small-note", text: "Packs are injected into runs; reports cite each source label as [source: label]." }),
        el("div", { class: "small-note", text: "Creating, editing and deleting are local-only. Archive is not exposed by this daemon build." }),
      ]),
    );
  } else if (route.name === "memory") {
    nodes.push(
      inspectorSection("Memory governance", [
        el("div", { class: "small-note", text: "Candidates need review (approve/reject). Promote needs a source reference and marks a memory core. Rollback restores a snapshot as a new version." }),
        el("div", { class: "small-note", text: "Pin core facts. Archive unused memories. Hard delete is permanent and removes recall." }),
      ]),
    );
  } else if (route.name === "watches") {
    const enabled = state.watches.filter((watch) => watch?.enabled === true).length;
    nodes.push(
      inspectorSection("Watch evaluation", [
        el("div", { class: "small-note", text: `${state.watches.length} rule${state.watches.length === 1 ? "" : "s"} · ${enabled} enabled.` }),
        el("div", { class: "small-note", text: "Conditions are deterministic: channel, actor and keyword filters must all match. Empty filters mean any." }),
        el("div", { class: "small-note", text: "Cooldown counts from the latest hit, including suppressed hits. 0 means no cooldown." }),
        el("div", { class: "small-note", text: "Notify keeps routing; auto task bypasses it; ignore drops the trigger. Create, edit and delete are local-only." }),
      ]),
    );
  } else if (route.name === "devices") {
    nodes.push(
      inspectorSection("Pairing", [
        el("div", { class: "small-note", text: `Paired clients: ${state.pairedClients.length}. Devices: ${state.devices.length}. Pairing and revocation are desktop-only actions.` }),
      ]),
    );
    if (state.pairing) {
      nodes.push(
        inspectorSection("Active code", [
          el("div", { class: "pair-code-small", text: state.pairing.code || "—" }),
          el("div", { class: "small-note", text: state.pairing.expires_at ? `Expires ${formatRelativeTime(state.pairing.expires_at)}` : "" }),
        ]),
      );
    }
  } else if (route.name === "ops") {
    const health = state.health ? healthStatusView(state.health) : null;
    const budget = state.costs ? opsBudgetView(state.costs) : null;
    nodes.push(
      inspectorSection("Operations", [
        el("div", {
          class: "small-note",
          text: health
            ? `Uptime ${health.uptimeLabel} · TLS ${health.tlsLabel} · tunnel ${health.tunnelLabel}.`
            : "Health snapshot unavailable.",
        }),
        el("div", {
          class: "small-note",
          text: budget
            ? `Today ${budget.todayLabel} · this month ${budget.monthLabel}.`
            : "Cost summary unavailable.",
        }),
        el("div", {
          class: "small-note",
          text: "This overview links to Health, Watchdog and Settings; exports and budget edits stay in their existing screens.",
        }),
      ]),
    );
  } else if (route.name === "settings") {
    nodes.push(
      inspectorSection("Health", [
        el("div", { class: "small-note", text: state.serverInfo?.version ? `SBOT ${state.serverInfo.version} · protocol ${state.serverInfo.protocol_version}` : "Server info unavailable." }),
        el("div", { class: "small-note", text: "Metrics: /metrics accepts the local token or a remote token with task.read." }),
        el("div", { class: "small-note", text: "Diagnostics bundles are redacted and local-only." }),
        el("div", {
          class: "small-note",
          text: state.watchdog
            ? state.watchdog.running
              ? "Watchdog running."
              : "Watchdog not running."
            : "Watchdog status unavailable.",
        }),
      ]),
    );
  }
  if (!nodes.length) {
    nodes.push(inspectorSection("Context", [el("div", { class: "small-note", text: "Context appears here for the current screen." })]));
  }
  dom.inspectorBody.replaceChildren(...nodes);
}

/* --------------------------------------------------------------- modals */

function openModal(options) {
  closeModal();
  modalLastFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  modalToken += 1;
  modalDepth += 1;
  const titleId = nextUid("modal-title");
  const closeBtn = button("Close", () => closeModal(), {
    size: "sm",
    variant: "quiet",
    ariaLabel: "Close dialog",
    className: "modal-close",
  });
  const title = el("h2", { class: "modal-title", id: titleId, text: options.title || "Dialog" });
  const head = el(
    "div",
    { class: "modal-head" },
    el("div", {}, title, options.subtitle ? el("div", { class: "modal-sub", text: options.subtitle }) : null),
    closeBtn,
  );
  const body = el("div", { class: "modal-body" }, options.body || []);
  const foot = options.foot ? el("div", { class: "modal-foot" }, options.foot) : null;
  const modal = el(
    "div",
    { class: `modal ${options.wide ? "modal--wide" : ""}`, role: "dialog", "aria-modal": "true", "aria-labelledby": titleId },
    head,
    body,
    foot,
  );
  const scrim = el("div", { class: "modal-scrim" }, modal);
  scrim.addEventListener("click", (event) => {
    if (event.target === scrim) closeModal();
  });
  modalCloseCallback = typeof options.onClose === "function" ? options.onClose : null;
  dom.modalRoot.replaceChildren(scrim);
  const focusTarget = modal.querySelector("input, textarea, select, button, a[href]") || closeBtn;
  window.requestAnimationFrame(() => focusTarget.focus());
  return { modal, body, scrim, token: modalToken };
}

function closeModal() {
  const open = dom.modalRoot.querySelector(".modal-scrim");
  const callback = modalCloseCallback;
  const restore = modalLastFocus;
  modalCloseCallback = null;
  modalLastFocus = null;
  if (open) open.remove();
  modalToken += 1;
  if (modalDepth > 0) modalDepth -= 1;
  if (callback) callback();
  if (restore && restore.isConnected) {
    window.requestAnimationFrame(() => restore.focus({ preventScroll: true }));
  }
}

function replaceModalBody(nodes) {
  const body = dom.modalRoot.querySelector(".modal-body");
  if (body) body.replaceChildren(...[nodes].flat());
}

function confirmDialog(options) {
  return new Promise((resolve) => {
    let settled = false;
    let confirmButton = null;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      closeModal();
      resolve(value);
    };
    const bodyNodes = [];
    if (options.body) bodyNodes.push(el("p", { class: "muted", text: options.body }));
    if (options.requireCheckbox) {
      const checkbox = el("input", { type: "checkbox" });
      const label = el(
        "label",
        { class: "checkbox mt-3" },
        checkbox,
        el("span", { text: options.requireCheckbox }),
      );
      checkbox.addEventListener("change", () => {
        if (confirmButton) confirmButton.disabled = !checkbox.checked;
      });
      bodyNodes.push(label);
    }
    const cancel = button("Cancel", () => finish(false), { variant: "quiet" });
    confirmButton = button(options.confirmLabel || "Confirm", () => finish(true), {
      variant: options.danger ? "danger" : "primary",
      disabled: Boolean(options.requireCheckbox),
    });
    openModal({
      title: options.title || "Confirm",
      body: bodyNodes,
      foot: [cancel, confirmButton],
      onClose: () => {
        if (!settled) {
          settled = true;
          resolve(false);
        }
      },
    });
  });
}

async function openBrief() {
  const result = openModal({
    title: "Daily brief",
    subtitle: "Completed work, decisions, anomalies and cost.",
    body: loadingBlock("Building brief"),
    wide: false,
  });
  try {
    const brief = await client.rpc("brief.get", { workspace_id: state.workspaceId || undefined });
    if (modalToken !== result.token) return;
    state.brief = brief;
    const body = el(
      "div",
      { class: "stack" },
      el(
        "div",
        { class: "kv-grid" },
        el("div", { class: "kv" }, el("div", { class: "kv-key", text: "Generated" }), el("div", { class: "kv-value", text: formatTimestamp(brief.generated_at) })),
        kv("Completed", String(brief.completed ?? 0)),
        kv("Pending decisions", String(brief.pending_decisions ?? 0)),
        kv("Anomalies", String(brief.anomalies ?? 0)),
        kv("Cost", formatCost(brief.cost_micros)),
      ),
      el("div", { class: "brief-summary", text: brief.summary || "No summary text." }),
      el("div", { class: "card-actions mt-3" },
        button("Refresh", () => openBrief(), { size: "sm" }),
        button("Close", () => closeModal(), { size: "sm", variant: "quiet" }),
      ),
    );
    replaceModalBody([body]);
  } catch (error) {
    if (modalToken !== result.token) return;
    const info = extractInfo(error);
    replaceModalBody([
      errorBlock(info, () => {
        closeModal();
        openBrief();
      }),
    ]);
  }
}

function closeNav() {
  dom.app.classList.remove("nav-open");
  dom.navToggle.setAttribute("aria-expanded", "false");
  dom.navOverlay.hidden = true;
}

function openNav() {
  dom.app.classList.add("nav-open");
  dom.navToggle.setAttribute("aria-expanded", "true");
  dom.navOverlay.hidden = false;
}

function closeInspector() {
  dom.app.classList.remove("inspector-open");
  dom.inspectorToggle.setAttribute("aria-expanded", "false");
  dom.inspectorScrim.hidden = true;
}

function openInspector() {
  dom.app.classList.add("inspector-open");
  dom.inspectorToggle.setAttribute("aria-expanded", "true");
  dom.inspectorScrim.hidden = false;
}

/* ------------------------------------------------------------ connection */

function updateConnectionUI(status, detail = {}) {
  state.connection = status;
  const online = status === "online";
  dom.connChip.classList.toggle("is-online", online);
  dom.connChip.classList.toggle("is-offline", status === "offline");
  dom.connChip.classList.toggle("is-connecting", status === "connecting" || status === "idle");
  dom.connText.textContent = online ? "Live" : status === "connecting" ? "Connecting" : status === "offline" ? "Offline" : "Idle";

  if (online) {
    if (state.hadOnline && dom.banner.classList.contains("is-hidden") === false) {
      dom.bannerText.textContent = "Connection restored.";
      dom.banner.classList.remove("is-offline", "is-connecting");
      dom.banner.classList.add("is-online");
      dom.banner.setAttribute("aria-hidden", "false");
      dom.banner.toggleAttribute("inert", false);
      dom.banner.classList.remove("is-hidden");
      if (bannerTimer) clearTimeout(bannerTimer);
      bannerTimer = window.setTimeout(() => {
        dom.banner.classList.add("is-hidden");
        dom.banner.setAttribute("aria-hidden", "true");
        dom.banner.toggleAttribute("inert", true);
      }, 1800);
    } else if (dom.banner.classList.contains("is-hidden")) {
      dom.banner.setAttribute("aria-hidden", "true");
      dom.banner.toggleAttribute("inert", true);
    }
    state.hadOnline = true;
    return;
  }

  if (status === "offline" || (status === "connecting" && detail.reconnect)) {
    const message =
      status === "offline"
        ? "Connection lost. Reconnecting…"
        : `Reconnecting attempt ${detail.attempt || 1}…`;
    dom.bannerText.textContent = detail.stale ? "Heartbeat timed out. Reconnecting…" : message;
    dom.banner.classList.remove("is-online", "is-hidden");
    dom.banner.classList.add(status === "offline" ? "is-offline" : "is-connecting");
    dom.banner.setAttribute("aria-hidden", "false");
    dom.banner.toggleAttribute("inert", false);
    if (bannerTimer) {
      clearTimeout(bannerTimer);
      bannerTimer = null;
    }
  } else if (status === "idle") {
    dom.banner.classList.add("is-hidden");
    dom.banner.setAttribute("aria-hidden", "true");
    dom.banner.toggleAttribute("inert", true);
  }
}

function resetSessionData() {
  state.workspaces = [];
  state.workspaceId = null;
  state.lastSeq = 0;
  state.tasks = [];
  state.approvals = [];
  state.notifications = [];
  state.receiptsByTask = {};
  state.eventsByTask = {};
  state.deltas = {};
  state.taskDetail = null;
  state.inboxSummary = null;
  state.memories = [];
  state.contextPacks = [];
  state.contextPacksError = null;
  state.contextPackDetail = null;
  state.skills = [];
  state.skillFilter = "all";
  state.skillExtractTaskId = "";
  state.threadDetail = null;
  state.watches = [];
  state.diagnosticsPath = "";
  state.diagnosticsExport = null;
  state.diagnosticsError = null;
  state.auditExportPath = "";
  state.auditExportResult = null;
  state.auditExportError = null;
  state.devices = [];
  state.pairedClients = [];
  state.pairing = null;
  state.pairingStatus = null;
  state.pairingClaimed = false;
  state.settings = null;
  state.settingsErrors = {};
  state.policy = null;
  state.costs = null;
  state.costDimension = "task";
  state.costExportPath = "";
  state.costExportFormat = "csv";
  state.costExportResult = null;
  state.watchdog = null;
  state.serverInfo = null;
  state.privacy = null;
  state.health = null;
  state.healthProbes = {};
  state.opsErrors = {};
  state.opsLoading = {};
  state.focusedSettingsSection = null;
  state.onboarding = null;
  state.onboardingStartRequested = false;
  state.welcomeChecked = false;
  state.watchdogAlerts = [];
  state.watchdogInterventions = [];
  state.receiptDetail = null;
  state.brief = null;
  state.undoFailures = {};
  state.flashApproval = null;
  state.actionError = null;
  state.actionNotice = null;
  state.localOnlyNotice = null;
  state.timelineVisible = {};
  state.messageDrafts = {};
  state.openSnooze = null;
  state.focusedApprovalId = null;
  state.syncing = false;
  state.batchSelected.clear();
  state.seenNotifications.clear();
  state.seenApprovals.clear();
  state.batchErrors = [];
  state.batchNotice = null;
  state.approvalErrors.clear();
  state.approvalEdits.clear();
  state.secondCodes.clear();
  state.pendingDeltas.clear();
}

function handleAuthLost(info) {
  if (!dom.gate.hidden) return;
  stopPairingPoll();
  stopTicker();
  client.close();
  client.clearToken();
  state.isLocal = false;
  state.authSource = "none";
  state.online = false;
  state.connection = "offline";
  resetSessionData();
  updateConnectionUI("offline", {});
  dom.screen.replaceChildren();
  dom.inspectorBody.replaceChildren();
  showGate(info?.message || "Session expired. Enter a pairing token.");
}

/* ------------------------------------------------------------ token gate */

function showGate(message) {
  stopPairingPoll();
  stopTicker();
  closeModal();
  closeNav();
  closeInspector();
  client.close();
  dom.boot.hidden = true;
  dom.app.hidden = true;
  dom.gate.hidden = false;
  dom.banner.classList.add("is-hidden");
  dom.banner.setAttribute("aria-hidden", "true");
  dom.banner.toggleAttribute("inert", true);
  const error = el("div", { class: "gate-error", role: "alert", text: message || "" });
  const tokenInput = inputField({
    type: "password",
    placeholder: "Paste pairing token",
    name: "token",
    autocomplete: "off",
    spellcheck: "false",
    autofocus: true,
  });
  const submit = button("Connect", null, { type: "submit", variant: "primary" });
  const retry = button(
    "Retry local session",
    async () => {
      error.textContent = "";
      setBusy(retry, true);
      const result = await client.fetchLocalSession();
      setBusy(retry, false);
      if (result.ok) {
        await startSession();
      } else {
        error.textContent =
          result.reason === "network"
            ? "Could not reach the local daemon. Check that sbotd is running and the origin is reachable."
            : "No local session was offered. Paste the pairing token from the desktop console.";
      }
    },
    { variant: "ghost" },
  );
  const form = el(
    "form",
    { class: "gate-form", novalidate: true },
    field(
      "Session or pairing token",
      tokenInput,
      "Kept in sessionStorage for this tab only. It is never rendered or logged.",
    ),
    el("div", { class: "card-actions" }, submit, retry),
    error,
  );
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    error.textContent = "";
    const token = tokenFromEntry(tokenInput.value);
    tokenInput.value = "";
    if (!token) {
      error.textContent = "Enter the token from the pairing flow.";
      tokenInput.focus();
      return;
    }
    setBusy(submit, true);
    // A gate login starts a fresh session; never replay an older token's queue.
    client.clearToken();
    client.setToken(token, false, "manual");
    const ok = await startSession();
    setBusy(submit, false);
    if (!ok && !dom.gate.hidden) {
      error.textContent = "The token was rejected or the daemon is unreachable. Check the token and retry.";
    }
  });

  dom.gate.replaceChildren(
    el(
      "div",
      { class: "gate-card" },
      el(
        "div",
        { class: "brand" },
        el("span", { class: "brand-mark", "aria-hidden": "true", text: "SB" }),
        el("span", { class: "brand-text", text: "SBOT" }),
      ),
      el("h1", { class: "gate-title", text: "Connect to SBOT" }),
      el("p", {
        class: "gate-sub",
        text: "The local session endpoint was not available. On a paired phone or remote browser, paste the token shown by the desktop pairing flow.",
      }),
      form,
      el("div", {
        class: "gate-foot",
        text: "Remote sessions expire. If the token is rejected, create a new pairing session on the desktop console.",
      }),
    ),
  );
  window.requestAnimationFrame(() => tokenInput.focus());
}

async function startSession() {
  dom.boot.hidden = false;
  dom.gate.hidden = true;
  try {
    const result = await client.rpc("workspace.list", {});
    const workspaces = Array.isArray(result?.workspaces) ? result.workspaces : [];
    state.workspaces = workspaces;
    state.workspaceId = workspaces[0]?.id || null;
    state.isLocal = client.isLocal;
    state.authSource = client.authSource;
  } catch (error) {
    const info = extractInfo(error);
    if (info.authRequired) {
      client.clearToken();
      state.isLocal = false;
      showGate(info.message);
      return false;
    }
    dom.boot.hidden = true;
    showGate(info.message);
    return false;
  }

  dom.boot.hidden = true;
  dom.gate.hidden = true;
  dom.app.hidden = false;
  state.online = navigator.onLine !== false;
  updateShell();
  updateConnectionUI("idle", {});
  client.connect();
  await loadRoute({ quiet: false, forceRender: true });
  startTicker();
  return true;
}

/* --------------------------------------------------------------- loading */

function requireWorkspace() {
  if (!state.workspaceId) {
    throw new ClientError({
      kind: "no_workspace",
      message: "No workspace is available. Create one with the CLI or desktop console.",
      localOnly: false,
      authRequired: false,
    });
  }
}

function isDefaultInboxHash() {
  const raw = location.hash.startsWith("#") ? location.hash.slice(1) : location.hash;
  if (raw.startsWith("token=")) return false;
  return raw === "" || raw === "/inbox" || raw.startsWith("/inbox?");
}

async function loadRoute(options = {}) {
  const quiet = options.quiet === true;
  const route = parseRoute();
  const previous = state.route;

  // First-run wizard: only the default inbox entry redirects, and only once
  // per session. Later navigation back to the inbox is always allowed.
  if (!state.welcomeChecked && route.name === "inbox" && isDefaultInboxHash()) {
    state.welcomeChecked = true;
    try {
      const result = await client.rpc("onboarding.status", { workspace_id: state.workspaceId });
      state.onboarding = result?.status || null;
      if (state.onboarding && !state.onboarding.completed) {
        location.hash = "#/welcome";
        return;
      }
    } catch (error) {
      const info = extractInfo(error);
      if (info.authRequired) {
        handleAuthLost(info);
        return;
      }
      // An older daemon or a transient failure must not block the inbox.
    }
  }

  state.route = route;
  if (route.name !== "approvals") state.focusedApprovalId = null;
  if (previous.name !== route.name || previous.id !== route.id) state.openSnooze = null;
  if (route.name !== "devices") stopPairingPoll();
  if (previous.name !== route.name || previous.id !== route.id) {
    state.actionError = null;
    state.actionNotice = null;
    if (state.localOnlyNotice && route.name !== "devices" && route.name !== "settings") {
      state.localOnlyNotice = null;
    }
  }
  state.loading = true;
  state.screenError = null;
  const sequence = ++state.routeSeq;
  if (!quiet) renderAll({ force: true });
  try {
    await loadForRoute(route);
    if (sequence !== state.routeSeq) return;
    state.loading = false;
    if (options.forceRender === false) scheduleRender();
    else renderAll({ force: true });
  } catch (error) {
    if (sequence !== state.routeSeq) return;
    state.loading = false;
    const info = extractInfo(error);
    if (info.authRequired) {
      handleAuthLost(info);
      return;
    }
    state.screenError = info;
    renderAll({ force: true });
  }
}

async function loadForRoute(route) {
  switch (route.name) {
    case "inbox":
      await loadInbox();
      break;
    case "tasks":
      await loadTasks();
      break;
    case "task":
      await loadTaskDetail(route.id);
      break;
    case "bots":
      await loadBots();
      break;
    case "bot":
      await loadBotDetail(route.id);
      break;
    case "projects":
      await loadProjects();
      break;
    case "project":
      await loadProjectDetail(route.id);
      break;
    case "skills":
      await loadSkills();
      break;
    case "approvals":
      await loadApprovals();
      break;
    case "receipts":
      await loadReceipts();
      break;
    case "receipt":
      await loadReceiptDetail(route.id);
      break;
    case "context-packs":
      await loadContextPacks();
      break;
    case "context-pack":
      await loadContextPackDetail(route.id);
      break;
    case "memory":
      await loadMemories();
      break;
    case "subscriptions":
      await loadSubscriptions();
      break;
    case "thread":
      await loadThreadDetail(route.id);
      break;
    case "watches":
      await loadWatches();
      break;
    case "devices":
      await loadDevices();
      break;
    case "watchdog":
      await loadWatchdog();
      break;
    case "health":
      await loadHealth();
      break;
    case "ops":
      await loadOps();
      break;
    case "settings":
      await loadSettings();
      break;
    case "welcome":
      await loadWelcome();
      break;
    default:
      await loadInbox();
  }
}

async function loadInbox() {
  requireWorkspace();
  const [listResult, summaryResult] = await Promise.allSettled([
    client.rpc("notification.list", {
      workspace_id: state.workspaceId,
      include_dismissed: false,
      limit: 100,
    }),
    client.rpc("inbox.summary", { workspace_id: state.workspaceId }),
  ]);
  if (listResult.status === "rejected") throw listResult.reason;
  state.notifications = Array.isArray(listResult.value?.notifications) ? listResult.value.notifications : [];
  if (summaryResult.status === "fulfilled") {
    state.inboxSummary = summaryResult.value;
  }
}

async function loadTasks() {
  requireWorkspace();
  const [taskResult, packResult, projectResult] = await Promise.allSettled([
    client.rpc("task.list", { workspace_id: state.workspaceId, limit: 100 }),
    client.rpc("context_pack.list", { workspace_id: state.workspaceId }),
    client.rpc("projects.list", { workspace_id: state.workspaceId, limit: PROJECT_LIST_LIMIT }),
  ]);
  if (taskResult.status === "rejected") throw taskResult.reason;
  state.tasks = Array.isArray(taskResult.value?.tasks) ? taskResult.value.tasks : [];
  if (projectResult.status === "fulfilled") {
    state.projects = Array.isArray(projectResult.value?.projects) ? projectResult.value.projects : [];
  }
  if (packResult.status === "fulfilled") {
    state.contextPacks = Array.isArray(packResult.value?.context_packs)
      ? packResult.value.context_packs
      : [];
    state.contextPacksError = null;
  } else {
    const info = extractInfo(packResult.reason);
    if (info.authRequired) throw packResult.reason;
    state.contextPacksError = info.message;
  }
}

async function loadTaskDetail(taskId) {
  requireWorkspace();
  if (!taskId) throw new ClientError({ message: "Missing task id.", kind: "bad_params", localOnly: false, authRequired: false });
  const data = await client.rpc("task.get", { task_id: taskId });
  if (!data || !data.task) {
    throw new ClientError({ code: 40401, kind: "not_found", message: "Task not found.", localOnly: false, authRequired: false });
  }
  const merged = mergeTaskEvents(state.eventsByTask[taskId] || [], Array.isArray(data.events) ? data.events : [], {
    cap: MAX_TIMELINE,
  });
  state.eventsByTask[taskId] = merged;
  // Device migration targets are decorative until the operator asks for them;
  // a token without device.read still renders the task screen.
  try {
    const result = await client.rpc("device.list", { workspace_id: state.workspaceId });
    state.devices = Array.isArray(result?.devices) ? result.devices : state.devices;
  } catch (error) {
    const info = extractInfo(error);
    if (info.authRequired) throw error;
  }
  let feedback = [];
  try {
    const result = await client.rpc("feedback.list", {
      workspace_id: state.workspaceId,
      task_id: taskId,
      limit: 50,
    });
    feedback = Array.isArray(result?.feedback) ? result.feedback : [];
  } catch (error) {
    // An older daemon may not expose feedback yet; the task screen still works.
    const info = extractInfo(error);
    if (info.authRequired) throw error;
  }
  // Project names are decorative on the task screen; never fail the page for
  // an older daemon or a read-only token that cannot list projects.
  try {
    const result = await client.rpc("projects.list", {
      workspace_id: state.workspaceId,
      limit: PROJECT_LIST_LIMIT,
    });
    state.projects = Array.isArray(result?.projects) ? result.projects : state.projects;
  } catch (error) {
    const info = extractInfo(error);
    if (info.authRequired) throw error;
  }
  state.taskDetail = { ...data, events: merged, feedback };
  mergeTask(data.task);
  state.timelineVisible[taskId] = state.timelineVisible[taskId] || TIMELINE_PAGE;
}

async function loadContextPacks() {
  requireWorkspace();
  const result = await client.rpc("context_pack.list", { workspace_id: state.workspaceId });
  state.contextPacks = Array.isArray(result?.context_packs) ? result.context_packs : [];
  state.contextPacksError = null;
}

async function loadContextPackDetail(packId) {
  requireWorkspace();
  if (!packId) {
    throw new ClientError({
      message: "Missing context pack id.",
      kind: "bad_params",
      localOnly: false,
      authRequired: false,
    });
  }
  let pack = null;
  try {
    const result = await client.rpc("context_pack.get", { context_pack_id: packId });
    pack = result?.context_pack || null;
  } catch (error) {
    const info = extractInfo(error);
    if (info.authRequired) throw error;
    if (info.code !== 40401) throw error;
  }
  if (!pack) {
    throw new ClientError({
      code: 40401,
      kind: "not_found",
      message: "Context pack not found.",
      localOnly: false,
      authRequired: false,
    });
  }
  state.contextPackDetail = pack;
  const index = state.contextPacks.findIndex((item) => item.id === pack.id);
  if (index >= 0) state.contextPacks[index] = pack;
  else state.contextPacks.push(pack);
}

async function loadApprovals() {
  requireWorkspace();
  const result = await client.rpc("approval.list", {
    workspace_id: state.workspaceId,
    state: "pending",
    limit: 100,
  });
  state.approvals = Array.isArray(result?.approvals) ? result.approvals : [];
  state.approvalErrors.clear();
  state.batchErrors = [];
  state.batchNotice = null;
  const valid = new Set(state.approvals.filter(canBatchApprove).map((approval) => approval.id));
  for (const id of Array.from(state.batchSelected)) {
    if (!valid.has(id)) state.batchSelected.delete(id);
  }
  if (state.route.query?.focus) state.focusApprovalId = state.route.query.focus;
}

async function loadReceipts() {
  requireWorkspace();
  const result = await client.rpc("task.list", { workspace_id: state.workspaceId, limit: 100 });
  state.tasks = Array.isArray(result?.tasks) ? result.tasks : [];
  const candidates = state.tasks.slice(0, 24);
  const found = {};
  await mapLimit(candidates, 4, async (task) => {
    try {
      const receiptResult = await client.rpc("receipt.get", { task_id: task.id });
      if (receiptResult?.receipt) found[task.id] = receiptResult.receipt;
    } catch (error) {
      const info = extractInfo(error);
      if (info.authRequired) throw error;
    }
  });
  state.receiptsByTask = { ...state.receiptsByTask, ...found };
}

async function loadReceiptDetail(taskId) {
  requireWorkspace();
  if (!taskId) throw new ClientError({ message: "Missing task id.", kind: "bad_params", localOnly: false, authRequired: false });
  const [taskResult, receiptResult] = await Promise.allSettled([
    client.rpc("task.get", { task_id: taskId }),
    client.rpc("receipt.get", { task_id: taskId }),
  ]);
  const task = taskResult.status === "fulfilled" ? taskResult.value : null;
  const receipt =
    receiptResult.status === "fulfilled" && receiptResult.value?.receipt
      ? receiptResult.value.receipt
      : task?.receipt || null;
  if (!task && !receipt) {
    const reason = taskResult.status === "rejected" ? taskResult.reason : receiptResult.reason;
    throw reason;
  }
  state.receiptDetail = { taskId, task, receipt };
  if (receipt) state.receiptsByTask[taskId] = receipt;
  if (task?.task) mergeTask(task.task);
}

async function loadMemories() {
  requireWorkspace();
  let result;
  if (state.memoryQuery) {
    result = await client.rpc("memory.search", {
      workspace_id: state.workspaceId,
      query: state.memoryQuery,
      limit: 100,
    });
  } else {
    result = await client.rpc("memory.list", {
      workspace_id: state.workspaceId,
      state: state.memoryFilter,
      limit: 100,
    });
  }
  let memories = Array.isArray(result?.memories) ? result.memories : [];
  if (state.memoryQuery && state.memoryFilter) {
    memories = memories.filter((memory) => memory.state === state.memoryFilter);
  }
  state.memories = memories;
}

async function loadSubscriptions() {
  requireWorkspace();
  const result = await client.rpc("subscriptions.list", {
    workspace_id: state.workspaceId,
    limit: 200,
  });
  state.subscriptions = Array.isArray(result?.subscriptions) ? result.subscriptions : [];
}

async function loadThreadDetail(threadId) {
  requireWorkspace();
  if (!threadId) throw new ClientError({ message: "Missing thread id." });
  if (state.threadDetail?.thread?.id !== threadId) state.threadDetail = null;
  const result = await client.rpc("threads.get", { thread_id: threadId });
  if (!result || typeof result !== "object" || !result.thread) {
    throw new ClientError({ message: "The daemon returned an empty thread aggregate." });
  }
  state.threadDetail = result;
}

async function loadWatches() {
  requireWorkspace();
  const result = await client.rpc("watches.list", {
    workspace_id: state.workspaceId,
    enabled_only: false,
    limit: WATCH_LIST_LIMIT,
  });
  state.watches = Array.isArray(result?.watches) ? result.watches : [];
}

async function loadProjects() {
  requireWorkspace();
  const result = await client.rpc("projects.list", {
    workspace_id: state.workspaceId,
    limit: PROJECT_LIST_LIMIT,
  });
  state.projects = Array.isArray(result?.projects) ? result.projects : [];
  state.projectsError = null;
}

async function loadSkills() {
  requireWorkspace();
  const [skillResult, projectResult] = await Promise.allSettled([
    client.rpc("skills.list", {
      workspace_id: state.workspaceId,
      limit: SKILL_LIST_LIMIT,
    }),
    client.rpc("projects.list", {
      workspace_id: state.workspaceId,
      limit: PROJECT_LIST_LIMIT,
    }),
  ]);
  if (skillResult.status === "rejected") throw skillResult.reason;
  state.skills = Array.isArray(skillResult.value?.skills) ? skillResult.value.skills : [];
  if (projectResult.status === "fulfilled") {
    state.projects = Array.isArray(projectResult.value?.projects)
      ? projectResult.value.projects
      : state.projects;
    state.projectsError = null;
  }
}

async function loadProjectDetail(projectId) {
  requireWorkspace();
  if (!projectId) {
    throw new ClientError({
      message: "Missing project id.",
      kind: "bad_params",
      localOnly: false,
      authRequired: false,
    });
  }
  let overview = null;
  try {
    overview = await client.rpc("projects.overview", { project_id: projectId });
  } catch (error) {
    const info = extractInfo(error);
    // Older daemons predate projects.overview; keep the cockpit usable from
    // the existing get/tasks pair. Every other failure is surfaced with a
    // scoped Retry instead of silently hiding the error.
    if (info.kind !== "method_not_found") throw error;
  }
  if (overview) {
    const detail = projectDetailFromOverview(overview);
    if (!detail) {
      throw new ClientError({
        code: 40401,
        kind: "not_found",
        message: "Project not found.",
        localOnly: false,
        authRequired: false,
      });
    }
    state.projectDetail = detail;
    replaceProject(detail.project);
    return;
  }

  const [detail, tasks] = await Promise.all([
    client.rpc("projects.get", { project_id: projectId }),
    client.rpc("projects.tasks", { project_id: projectId, limit: PROJECT_TASKS_LIMIT }),
  ]);
  const project = detail?.project || null;
  if (!project) {
    throw new ClientError({
      code: 40401,
      kind: "not_found",
      message: "Project not found.",
      localOnly: false,
      authRequired: false,
    });
  }
  state.projectDetail = projectDetailFromParts(
    project,
    detail?.items,
    tasks?.tasks,
  );
  replaceProject(project);
}

async function loadDevices() {
  requireWorkspace();
  const result = await client.rpc("device.list", { workspace_id: state.workspaceId });
  state.devices = Array.isArray(result?.devices) ? result.devices : [];
  state.deviceUsage = Array.isArray(result?.usage) ? result.usage : [];
  state.pairedClients = Array.isArray(result?.paired_clients) ? result.paired_clients : [];
  if (state.pairing && !state.pairingClaimed) schedulePairingPoll(2500);
}

async function loadWelcome() {
  requireWorkspace();
  const result = await client.rpc("onboarding.status", { workspace_id: state.workspaceId });
  state.onboarding = result?.status || null;
  if (!state.onboarding?.completed) kickOnboardingStart();
}

function kickOnboardingStart() {
  if (state.onboardingStartRequested || state.onboarding?.completed) return;
  state.onboardingStartRequested = true;
  client
    .rpc("onboarding.start", { workspace_id: state.workspaceId })
    .then((result) => {
      if (state.route.name === "welcome" && result?.status) {
        state.onboarding = result.status;
        scheduleRender();
      }
    })
    .catch(() => {
      // Starting is best effort; the checklist already renders without it.
    });
}

async function loadSettings() {
  requireWorkspace();
  const [settingsResult, policyResult, costResult, watchdogResult, infoResult, privacyResult] =
    await Promise.allSettled([
      client.rpc("settings.get", {}),
      client.rpc("policy.get", {}),
      client.rpc("cost.summary", { workspace_id: state.workspaceId }),
      client.rpc("watchdog.status", {}),
      client.rpc("server.info", {}),
      client.rpc("privacy.status", {}),
    ]);
  const errors = {};
  const read = (result, key) => {
    if (result.status === "fulfilled") return result.value;
    const info = extractInfo(result.reason);
    if (info.authRequired) throw result.reason;
    errors[key] = info.message;
    return null;
  };
  const settings = read(settingsResult, "settings");
  const policy = read(policyResult, "policy");
  const costs = read(costResult, "costs");
  const watchdog = read(watchdogResult, "watchdog");
  const server = read(infoResult, "server");
  const privacy = read(privacyResult, "privacy");
  state.settings = settings?.settings ?? state.settings;
  state.policy = policy;
  state.costs = costs;
  state.watchdog = watchdog;
  state.serverInfo = server;
  state.privacy = privacy;
  state.settingsErrors = errors;
}

async function loadWatchdog() {
  const [statusResult, auditResult] = await Promise.allSettled([
    client.rpc("watchdog.status", {}),
    client.rpc("audit.list", {
      workspace_id: state.workspaceId || undefined,
      action: "watchdog",
      limit: 50,
    }),
  ]);
  if (statusResult.status === "rejected") throw statusResult.reason;
  state.watchdog = statusResult.value;

  const errors = { ...state.settingsErrors };
  delete errors.watchdog;
  if (auditResult.status === "fulfilled") {
    state.watchdogInterventions = Array.isArray(auditResult.value?.entries)
      ? auditResult.value.entries
      : [];
  } else {
    const info = extractInfo(auditResult.reason);
    if (info.authRequired) throw auditResult.reason;
    state.watchdogInterventions = [];
    errors.watchdog = info.message;
  }
  state.settingsErrors = errors;
}

async function loadHealth() {
  requireWorkspace();
  const [healthResult, watchdogResult] = await Promise.allSettled([
    client.rpc("health.status", { workspace_id: state.workspaceId }),
    client.rpc("watchdog.status", {}),
  ]);
  if (healthResult.status === "rejected") throw healthResult.reason;
  state.health = healthResult.value;
  if (watchdogResult.status === "fulfilled") {
    state.watchdog = watchdogResult.value;
  } else {
    const info = extractInfo(watchdogResult.reason);
    if (info.authRequired) throw watchdogResult.reason;
    // The health snapshot still carries watchdog counts; alert details are
    // simply unavailable on this load.
    state.watchdog = null;
  }
}

const OPS_SECTION_KEYS = Object.freeze(["health", "costs", "watchdog", "server"]);

function fetchOpsSection(key) {
  switch (key) {
    case "health":
      return client.rpc("health.status", { workspace_id: state.workspaceId });
    case "costs":
      return client.rpc("cost.summary", { workspace_id: state.workspaceId });
    case "watchdog":
      return client.rpc("watchdog.status", {});
    case "server":
      return client.rpc("server.info", {});
    default:
      return Promise.reject(new Error(`Unknown operations section: ${key}`));
  }
}

function assignOpsSection(key, value) {
  switch (key) {
    case "health":
      state.health = value;
      break;
    case "costs":
      state.costs = value;
      break;
    case "watchdog":
      state.watchdog = value;
      break;
    case "server":
      state.serverInfo = value;
      break;
    default:
      break;
  }
}

/** Load the overview sections independently so one failure never blanks the screen. */
async function loadOps() {
  requireWorkspace();
  const results = await Promise.allSettled(OPS_SECTION_KEYS.map((key) => fetchOpsSection(key)));
  const errors = {};
  for (let index = 0; index < OPS_SECTION_KEYS.length; index += 1) {
    const key = OPS_SECTION_KEYS[index];
    const result = results[index];
    if (result.status === "fulfilled") {
      assignOpsSection(key, result.value);
      continue;
    }
    const info = extractInfo(result.reason);
    if (info.authRequired) throw result.reason;
    errors[key] = info;
  }
  state.opsErrors = errors;
  state.opsLoading = {};
}

async function retryOpsSection(key) {
  if (state.opsLoading[key]) return;
  state.opsLoading = { ...state.opsLoading, [key]: true };
  renderAll({ force: true });
  try {
    const value = await fetchOpsSection(key);
    assignOpsSection(key, value);
    const errors = { ...state.opsErrors };
    delete errors[key];
    state.opsErrors = errors;
  } catch (error) {
    const info = extractInfo(error);
    if (info.authRequired) {
      handleAuthLost(info);
      return;
    }
    state.opsErrors = { ...state.opsErrors, [key]: info };
  } finally {
    const loading = { ...state.opsLoading };
    delete loading[key];
    state.opsLoading = loading;
  }
  renderAll({ force: true });
}

async function mapLimit(items, limit, worker) {
  let cursor = 0;
  const workers = Array.from({ length: Math.min(Math.max(1, limit), items.length) }, async () => {
    while (cursor < items.length) {
      const index = cursor;
      cursor += 1;
      await worker(items[index], index);
    }
  });
  await Promise.all(workers);
}

/* --------------------------------------------------------------- deltas */

function queueDelta(taskId, text) {
  if (!taskId || !text) return;
  if (state.route.name !== "task" || state.route.id !== taskId) return;
  if (!state.pendingDeltas.has(taskId)) state.pendingDeltas.set(taskId, "");
  state.pendingDeltas.set(taskId, state.pendingDeltas.get(taskId) + text);
  if (deltaTimer) return;
  deltaTimer = window.setTimeout(() => {
    deltaTimer = null;
    flushDeltas();
  }, DELTA_FLUSH_MS);
}

function flushDeltas() {
  if (state.route.name !== "task") {
    state.pendingDeltas.clear();
    return;
  }
  const taskId = state.route.id;
  const text = state.pendingDeltas.get(taskId);
  if (!text) return;
  state.pendingDeltas.delete(taskId);
  const host = document.getElementById("live-stream");
  if (!host) return;
  let block = host.querySelector(".delta-block");
  const nearBottom = dom.main.scrollHeight - dom.main.scrollTop - dom.main.clientHeight < 120;
  if (!block) {
    block = el(
      "div",
      { class: "delta-block", dataset: { liveDelta: taskId } },
      document.createTextNode(""),
      el("span", { class: "delta-caret", "aria-hidden": "true" }),
    );
    host.append(block);
  }
  const textNode = block.firstChild && block.firstChild.nodeType === Node.TEXT_NODE ? block.firstChild : null;
  if (textNode) textNode.appendData(text);
  else block.insertBefore(document.createTextNode(text), block.firstChild);
  if (nearBottom) dom.main.scrollTop = dom.main.scrollHeight;
}

function extractDeltaInfo(push) {
  const params = isObj(push?.params) ? push.params : {};
  const envelope = isObj(params.event) ? params.event : null;
  const payload = isObj(envelope?.payload) ? envelope.payload : {};
  const taskId =
    (typeof payload.task_id === "string" && payload.task_id) ||
    (typeof payload.taskId === "string" && payload.taskId) ||
    (typeof params.task_id === "string" && params.task_id) ||
    (typeof envelope?.aggregate_id === "string" && envelope.aggregate_id.startsWith("task_")
      ? envelope.aggregate_id
      : null);
  const text =
    (typeof payload.delta === "string" && payload.delta) ||
    (typeof payload.text === "string" && payload.text) ||
    (typeof payload.content === "string" && payload.content) ||
    (typeof payload.chunk === "string" && payload.chunk) ||
    (typeof params.delta === "string" && params.delta) ||
    (typeof params.text === "string" && params.text) ||
    null;
  return { taskId, text };
}

function handlePush(push) {
  if (!isObj(push) || typeof push.method !== "string") return;
  const method = push.method;
  const deltaInfo = method === "run.delta" ? extractDeltaInfo(push) : { taskId: null, text: null };
  state = applyPushToState(state, push, { cap: MAX_TIMELINE });
  const seq = Number(push.params?.seq);
  if (Number.isFinite(seq)) state.lastSeq = Math.max(state.lastSeq, seq);
  updateNavigation();

  if (state.taskDetail?.task?.id) {
    const freshTask = state.tasks.find((task) => task.id === state.taskDetail.task.id);
    if (freshTask) state.taskDetail.task = { ...state.taskDetail.task, ...freshTask };
    const freshReceipt = state.receiptsByTask[state.taskDetail.task.id];
    if (freshReceipt) state.taskDetail.receipt = freshReceipt;
  }

  if (method === "heartbeat") return;
  if (method === "run.delta" && deltaInfo.taskId && deltaInfo.text) {
    queueDelta(deltaInfo.taskId, deltaInfo.text);
    return;
  }
  if (method === "bot.updated") {
    if (state.route.name === "bots" || state.route.name === "bot") {
      loadRoute({ quiet: true, forceRender: false }).catch((error) => reportError(error));
    }
    return;
  }
  if (method === "notification.updated") {
    if (state.route.name === "inbox") scheduleRender();
    return;
  }
  if (method === "approval.requested" || method === "approval.decided") {
    if (state.route.name === "approvals" || state.route.name === "task") scheduleRender();
    return;
  }
  if (method === "receipt.updated") {
    if (state.route.name === "receipts" || state.route.name === "receipt" || state.route.name === "task") {
      scheduleRender();
    }
    return;
  }
  scheduleRender();
}

async function applySyncResult(events, latestSeq) {
  if (Array.isArray(events) && events.length) {
    state = applyEventsToState(state, events, { cap: MAX_TIMELINE });
  }
  if (Number.isFinite(latestSeq)) state.lastSeq = Math.max(state.lastSeq, latestSeq);
}

async function onSocketOpen() {
  if (state.syncing) return;
  state.syncing = true;
  try {
    // Queued intents go first so sync.since observes their server-side effects.
    await client.flushOfflineQueue();
    const { events, latestSeq } = await client.syncSince(state.lastSeq);
    await applySyncResult(events, latestSeq);
    await loadRoute({ quiet: true, forceRender: false });
  } catch (error) {
    const info = extractInfo(error);
    if (info.authRequired) handleAuthLost(info);
  } finally {
    state.syncing = false;
  }
}

/* ------------------------------------------------------------ countdowns */

function tickCountdowns() {
  const nodes = document.querySelectorAll("[data-expires]");
  for (const node of nodes) {
    if (node.classList.contains("undo-ring")) continue;
    const expires = node.dataset.expires;
    if (!expires) continue;
    const urgency = countdownUrgency(expires);
    const textTarget = node.querySelector(".ttl-text") || node;
    if (textTarget.textContent !== urgency.text) textTarget.textContent = urgency.text;
    node.classList.toggle("urgent", urgency.urgent);
    node.classList.toggle("is-urgent", urgency.urgent);
    node.classList.toggle("expired", urgency.expired);
    const card = node.closest(".approval-card");
    if (card) {
      if (urgency.expired) {
        card.querySelectorAll("button[data-approval-action]").forEach((btn) => {
          btn.disabled = true;
        });
      }
    }
  }
  const rings = document.querySelectorAll(".undo-ring[data-expires]");
  for (const ring of rings) {
    const expires = Date.parse(ring.dataset.expires || "");
    const start = Date.parse(ring.dataset.start || "");
    if (!Number.isFinite(expires)) continue;
    const total = Number.isFinite(start) ? Math.max(1, expires - start) : 1;
    const remaining = Math.max(0, expires - Date.now());
    const fraction = Math.max(0, Math.min(1, remaining / total));
    const circle = ring.querySelector(".ring-value");
    if (circle) {
      const radius = Number(circle.getAttribute("r")) || 10;
      const circumference = 2 * Math.PI * radius;
      circle.setAttribute("stroke-dashoffset", String(circumference * (1 - fraction)));
    }
    ring.classList.toggle("is-urgent", remaining > 0 && remaining <= 60_000);
  }
  const pairingTtl = document.querySelector(".pairing-panel [data-expires]");
  if (pairingTtl && countdownUrgency(pairingTtl.dataset.expires).expired) {
    stopPairingPoll();
  }
}

function startTicker() {
  if (tickTimer) return;
  tickTimer = window.setInterval(tickCountdowns, 1000);
  tickCountdowns();
}

function stopTicker() {
  if (!tickTimer) return;
  window.clearInterval(tickTimer);
  tickTimer = null;
}

/* ---------------------------------------------------------------- events */

function bindGlobalEvents() {
  window.addEventListener("hashchange", () => {
    const incomingToken = consumeUrlToken();
    if (incomingToken) {
      stopPairingPoll();
      stopTicker();
      client.close();
      resetSessionData();
      // A new identity must not inherit another session's queued intents.
      client.clearToken();
      client.setToken(incomingToken, false, "url");
      state.isLocal = false;
      state.authSource = "url";
      dom.app.hidden = true;
      dom.screen.replaceChildren();
      dom.inspectorBody.replaceChildren();
      startSession();
      return;
    }
    if (location.hash === "#main-content") {
      dom.main.focus();
      return;
    }
    closeNav();
    closeInspector();
    closeModal();
    loadRoute({ quiet: false, forceRender: true });
  });

  dom.refreshBtn.addEventListener("click", async () => {
    const btn = dom.refreshBtn;
    setBusy(btn, true);
    try {
      const routeBefore = state.route.name;
      await loadRoute({ quiet: true, forceRender: true });
      if (state.route.name === routeBefore) setNotice("Refreshed.");
      renderAll({ force: true });
    } finally {
      setBusy(btn, false);
    }
  });

  dom.navToggle.addEventListener("click", () => {
    if (dom.app.classList.contains("nav-open")) closeNav();
    else openNav();
  });
  dom.navOverlay.addEventListener("click", closeNav);
  dom.inspectorToggle.addEventListener("click", () => {
    if (dom.app.classList.contains("inspector-open")) closeInspector();
    else openInspector();
  });
  dom.inspectorClose.addEventListener("click", closeInspector);
  dom.inspectorScrim.addEventListener("click", closeInspector);
  dom.connRetry.addEventListener("click", () => {
    state.online = navigator.onLine !== false;
    client.reconnectNow();
  });

  document.addEventListener("click", (event) => {
    if (!state.openSnooze) return;
    const target = event.target;
    if (!(target instanceof Element) || !target.closest(".snooze-wrap")) {
      state.openSnooze = null;
      scheduleRender();
    }
  });

  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape") {
      const hasModal = Boolean(dom.modalRoot.querySelector(".modal-scrim"));
      if (hasModal) {
        closeModal();
        return;
      }
      if (dom.app.classList.contains("inspector-open")) {
        closeInspector();
        return;
      }
      if (dom.app.classList.contains("nav-open")) {
        closeNav();
        return;
      }
      if (state.openSnooze) {
        state.openSnooze = null;
        scheduleRender();
      }
    }
    if (event.key === "Tab") {
      const modal = dom.modalRoot.querySelector(".modal");
      if (!modal) return;
      const focusables = Array.from(
        modal.querySelectorAll(
          'a[href], button:not([disabled]), input:not([disabled]), textarea:not([disabled]), select:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      );
      if (!focusables.length) return;
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      if (event.shiftKey && document.activeElement === first) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && document.activeElement === last) {
        event.preventDefault();
        first.focus();
      }
    }
  });

  document.addEventListener("focusout", () => {
    window.setTimeout(() => {
      if (!isEditing() && state.dirty) {
        state.dirty = false;
        renderAll();
      }
    }, 0);
  });

  window.addEventListener("online", () => {
    state.online = true;
    announce("Back online.");
    if (!client.hasToken || dom.app.hidden) {
      scheduleRender();
      return;
    }
    client.flushOfflineQueue();
    client.reconnectNow();
    loadRoute({ quiet: true, forceRender: false });
  });
  window.addEventListener("offline", () => {
    state.online = false;
    updateConnectionUI("offline", {});
    scheduleRender();
  });

  document.addEventListener("visibilitychange", () => {
    document.documentElement.classList.toggle("app-paused", document.hidden);
    if (document.hidden) {
      stopTicker();
      stopPairingPoll();
      return;
    }
    startTicker();
    if (state.pairing && !state.pairingClaimed) schedulePairingPoll(1000);
    if (state.connection !== "online") client.reconnectNow();
    else client.checkHeartbeat();
    if (!dom.app.hidden) scheduleRender();
  });
}

/* ------------------------------------------------------------------ boot */

const client = new ClientPort();

client.onStatus = (status, detail) => {
  if (status === "queued") {
    state.queuedCount = Number(detail?.queued) || 0;
    scheduleRender();
    return;
  }
  updateConnectionUI(status, detail);
  if (status === "offline") {
    state.hadOnline = true;
  }
};

client.onAuthLost = (info) => {
  handleAuthLost(info);
};

client.subscribe((message) => {
  if (!message) return;
  if (message.type === "open") {
    state.online = true;
    state.hadOnline = true;
    onSocketOpen();
  } else if (message.type === "push") {
    handlePush(message.push);
  } else if (message.type === "queue") {
    state.queuedCount = Number(message.queued) || 0;
    scheduleRender();
  } else if (message.type === "queue-error") {
    const info = extractInfo(message.error);
    setNotice(
      `Queued ${message.entry?.method || "command"} could not be replayed: ${info.message}`,
    );
    scheduleRender();
  }
});

async function boot() {
  state.queuedCount = client.queuedCount;
  document.documentElement.classList.toggle("app-paused", document.hidden);
  setupNavigation();
  bindGlobalEvents();
  updateConnectionUI("idle", {});
  await client.bootstrap();
  if (!client.hasToken) {
    showGate(
      client.bootstrapReason === "network"
        ? "Could not reach the local daemon. Start sbotd or enter a pairing token."
        : "The local loopback session is unavailable. Enter a pairing token from the desktop console.",
    );
    return;
  }
  await startSession();
}

boot();
