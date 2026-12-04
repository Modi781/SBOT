// Refresh a screen's snapshot when the daemon's event log changes.
//
// The first load runs immediately. Pushes from `lib/sync` then schedule a
// coalesced reload: a task step emits several events, and a burst must not
// become several RPCs. Model deltas (`run_delta`) reload only screens that
// opt into streaming, so the cockpit header does not reload on every token.
// The timer is the offline fallback, not the primary path.

import { effect, lifecycle, untracked } from "nsh";
import { onSyncChange } from "./sync";

/** Events arrive faster than a screen can render; one reload per window.
 * 800ms keeps a long task well inside the daemon's per-token request budget
 * (the app header alone issues five RPCs per reload). */
const STRUCTURAL_DELAY_MS = 800;
const STREAMING_DELAY_MS = 1_500;
const DEFAULT_FALLBACK_MS = 60_000;

export interface PollOptions {
  /** Also reload on model-output deltas (task detail views). */
  streaming?: boolean;
}

export function usePolling(
  load: () => void | Promise<void>,
  intervalMs = DEFAULT_FALLBACK_MS,
  options: PollOptions = {},
): void {
  effect(() => {
    // "inactive" still renders (a desktop window that lost focus, a phone
    // app mid-transition); only a backgrounded app pauses its refresh.
    if (lifecycle() === "background") return;
    let stopped = false;
    let running = false;
    let pending = false;
    let scheduled: ReturnType<typeof setTimeout> | null = null;

    const run = () => {
      if (stopped || running) {
        pending = true;
        return;
      }
      running = true;
      untracked(() => {
        Promise.resolve(load())
          .catch(() => {
            // Screens set their own error state inside `load`.
          })
          .finally(() => {
            running = false;
            if (pending && !stopped) {
              pending = false;
              run();
            }
          });
      });
    };

    const schedule = (delay: number) => {
      if (stopped || scheduled) return;
      scheduled = setTimeout(() => {
        scheduled = null;
        run();
      }, delay);
    };

    run();

    const unsubscribe = onSyncChange((change) => {
      if (change.streaming && !options.streaming) return;
      schedule(change.streaming ? STREAMING_DELAY_MS : STRUCTURAL_DELAY_MS);
    });
    // A slow poll still covers data without events (device liveness, clock,
    // provider health) and keeps the screen alive when the stream is down.
    const fallback = setInterval(run, intervalMs);

    return () => {
      stopped = true;
      unsubscribe();
      clearInterval(fallback);
      if (scheduled) {
        clearTimeout(scheduled);
        scheduled = null;
      }
    };
  });
}
