# ui-tokens

`tokens.json` is the single source of truth for SBOT's M1 visual and motion
tokens. The web console mirrors these values in
`crates/sbot-server/web/tokens.css`; future GPUI/NSH shells must generate their
themes from this file rather than duplicating literals.

Rules:

- New colors, durations, radii and spacing values must be added here first.
- Motion references `motion.duration.*` and `motion.ease.*`; no magic numbers.
- Risk color is reserved for R2/R3, errors and undo expiry; it is not decorative.
- `reduce motion` maps to `motion.duration.reduced` (80ms opacity) or an
  instant state change.
