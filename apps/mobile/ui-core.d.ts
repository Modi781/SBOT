// Ambient declarations for the pure, transport-free helpers reused from
// packages/ui-core. The package ships plain ESM with JSDoc types; NSH resolves
// the relative import at bundle time.
declare module "*.mjs" {
  export function formatCost(micros: unknown): string;
  export function formatDuration(ms: unknown): string;
  export function formatCount(value: unknown): string;
  export function countdown(
    expiresAt: unknown,
    now?: unknown,
  ): {
    text: string;
    remainingMs: number | null;
    expired: boolean;
    urgent: boolean;
    tone: string;
    missing: boolean;
  };
  export function toTime(value: unknown): number | null;
}
