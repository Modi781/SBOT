/**
 * Public surface of `@sbot/ui-core`.
 *
 * @module @sbot/ui-core
 */

export {
  CLIENT_PORT_METHODS,
  isClientPort,
} from "./port.mjs";

export {
  DEFAULT_EVENT_CAP,
  EventMerger,
  mergeEvents,
} from "./events.mjs";

export {
  INBOX_GROUPS,
  INBOX_GROUP_KEYS,
  RISK_LEVELS,
  buildApprovalView,
  buildDeviceView,
  buildInboxViewModel,
  buildPairingView,
  buildReceiptView,
  buildTaskTimeline,
  normalizeInboxCategory,
  riskMeta,
  stateTone,
  whyText,
} from "./viewmodels.mjs";

export {
  countdown,
  formatCost,
  formatCount,
  formatDate,
  formatDuration,
  formatRelativeTime,
  formatState,
  formatTimestamp,
  toTime,
} from "./format.mjs";
