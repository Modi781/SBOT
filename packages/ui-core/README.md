# @sbot/ui-core

Transport-agnostic state and view-model layer for every SBOT M1 UI shell
(Web console, GPUI desktop, NSH mobile). Nothing in this package opens a
socket, reads a file or imports a platform SDK: shells provide a `ClientPort`,
feed events into an `EventMerger`, and render the view models produced here.

## Modules

| Module | Purpose |
| --- | --- |
| `src/port.mjs` | JSDoc `ClientPort` contract (`call`, `subscribe`, `status`) and shape validation. |
| `src/events.mjs` | `mergeEvents` / `EventMerger`: seq ordering, de-duplication, gap detection and normalized snapshots. |
| `src/viewmodels.mjs` | Pure builders for inbox, task timeline, approval, receipt, pairing and device views. |
| `src/format.mjs` | Deterministic, locale-neutral cost/duration/timestamp/countdown formatting. |

## ClientPort

```js
/** @type {import("@sbot/ui-core/port").ClientPort} */
const port = createWebSocketPort({ url, token });

const task = await port.call("task.get", { task_id: "task_x" });
const unsubscribe = port.subscribe((push) => merger.add(push));
```

`ClientPort` deliberately has no transport types. A WebSocket, Tauri command
bridge or in-memory test double can all satisfy it. `status.state` is one of
`connecting`, `online`, `offline` or `error`.

## Event merging

```js
import { EventMerger } from "@sbot/ui-core/events";

const merger = new EventMerger();
const { added, dropped, gap } = merger.add(push);
const view = merger.snapshot();
```

`mergeEvents(existing, incoming)` returns `{ events, gap, gaps, added, dropped,
truncated }`. Events are ordered by `seq` (events without a sequence follow,
ordered by timestamp then id); duplicate sequences are dropped; a missing
sequence range produces `gap: { from, to }` (the first gap) and every gap in
`gaps`. `EventMerger` additionally exposes `reset()` and `snapshot()`, where
the snapshot contains normalized `tasks`, `runs`, `approvals`, `receipts`,
`receiptsByTask`, `notifications`, `devices`, `watchdogAlerts`, `events`,
`eventsByTask`, `deltas`, `lastSeq` and `gaps`.

The merger keeps every event it is given (pass `cap` to bound retention) so
late, out-of-order events always replay into a deterministic snapshot.

## View models

All builders are pure and accept missing or malformed fields:

- `buildInboxViewModel(notifications)` → six groups with counts.
- `buildTaskTimeline(events, { task })` → ordered model/tool/approval/budget/state steps,
  per-step durations and costs, totals and `whyText` rationale.
- `buildApprovalView(approval, { now, role })` → risk label, TTL countdown and
  role-gated approve/reject/modify actions.
- `buildReceiptView(receipt, { now })` → actions, undo window and irreversible
  warnings.
- `buildPairingView(session, { now })` → code, TTL and state.
- `buildDeviceView(device)` → online/offline state and capabilities.

## Tests

```sh
node --test packages/ui-core/test
```
