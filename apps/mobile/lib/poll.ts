// Refresh data every `intervalMs` while the app is active and the component
// is mounted. The first load runs immediately. Timers are cleared when the
// effect re-runs (lifecycle changes) or the screen unmounts.

import { effect, lifecycle, untracked } from "nsh";

export function usePolling(load: () => void | Promise<void>, intervalMs = 3_000): void {
  effect(() => {
    if (lifecycle() !== "active") return;
    let stopped = false;
    let running = false;
    const tick = () => {
      if (stopped || running) return;
      running = true;
      untracked(() => {
        Promise.resolve(load())
          .catch(() => {
            // Screens set their own error state inside `load`.
          })
          .finally(() => {
            running = false;
          });
      });
    };
    tick();
    const timer = setInterval(tick, intervalMs);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
  });
}
