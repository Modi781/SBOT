# @sbot/ui-kit

Framework-free P0 components, screens and a buildable gallery. Components are
pure functions that return HTML strings; they use semantic class names
(`sb-button`, `sb-approval-card`, …) and CSS custom properties from
`packages/ui-tokens`. There is no DOM dependency, no JSX, no runtime framework
and no transport or platform import.

## Usage

```js
import { ScreenApprovals } from "@sbot/ui-kit";
import { buildApprovalView } from "@sbot/ui-core";

const html = ScreenApprovals({
  approvals: approvals.map((approval) => buildApprovalView(approval, { role })),
  role,
});
```

Every component accepts `testId` and emits `data-testid`. Complex components
accept `{ loading, error, empty }` options and render the shared loading, error
or empty state instead of their normal content. Interpolated data is escaped by
the `html` tagged template; compose nested components with `raw()`:

```js
import { html, raw } from "@sbot/ui-kit/html";

const page = html`<div>${raw(Button({ label: "Approve", variant: "primary" }))}</div>`;
```

Never pass untrusted strings to `raw()`.

## Components

Primitives: `Button`, `Badge`, `RiskBadge`, `Card`, `EmptyState`,
`LoadingState`, `ErrorState`.

Domain: `ApprovalCard`, `ReceiptCard`, `TaskCard`, `InboxGroup`,
`NotificationCard`, `PairingCode`, `DeviceRow`, `TimelineStep`.

Screens: `ScreenInbox`, `ScreenTask`, `ScreenApprovals`, `ScreenPairing`.

## Gallery

```sh
node -e "import('./packages/ui-kit/gallery.mjs').then((m) => process.stdout.write(m.renderGallery())" > /tmp/ui-kit.html
```

`renderGallery()` returns a complete HTML document with every P0 component in
default, empty, loading and error variants, plus the token CSS variables.

## Dependency guard

```sh
node packages/ui-kit/scripts/check-imports.mjs
```

The guard fails if `ui-core/src` or `ui-kit/src` imports `http(s)`, `ws`,
`electron`, `@tauri-apps`, `fs`, `child_process`, `../../crates` or
`../../apps`. Transport and platform code belongs in a shell.

## Tests

```sh
node --test packages/ui-kit/test/*.test.mjs
```
