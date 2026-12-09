#!/usr/bin/env node
// Generate the NSH mobile theme from the canonical design tokens.
//
// Usage:
//   node scripts/gen-nsh-theme.mjs [--check] [--tokens PATH] [--out-dir DIR]
//
// Writes apps/mobile/theme.ts (typed values for TSX styles) and
// apps/mobile/theme.json (the `theme` file `nsh.json` names). `--check`
// compares the generated output with what is on disk and exits 1 when it
// differs, so CI can catch hand edits.

import { readFileSync, writeFileSync, mkdirSync, existsSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(here, "..");

function parseArgs(argv) {
  const options = {
    check: false,
    tokens: resolve(repoRoot, "packages/ui-tokens/tokens.json"),
    outDir: resolve(repoRoot, "apps/mobile"),
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--check") options.check = true;
    else if (arg === "--tokens") options.tokens = resolve(argv[++index]);
    else if (arg === "--out-dir") options.outDir = resolve(argv[++index]);
    else if (arg === "--help" || arg === "-h") {
      console.log("usage: gen-nsh-theme.mjs [--check] [--tokens PATH] [--out-dir DIR]");
      process.exit(0);
    } else {
      console.error(`unknown argument: ${arg}`);
      process.exit(2);
    }
  }
  return options;
}

function px(value, field) {
  const match = /^(\d+(?:\.\d+)?)px$/.exec(String(value ?? ""));
  if (!match) throw new Error(`tokens.${field} is not a px length: ${value}`);
  return Number(match[1]);
}

function ms(value, field) {
  const match = /^(\d+(?:\.\d+)?)ms$/.exec(String(value ?? ""));
  if (!match) throw new Error(`tokens.${field} is not a ms duration: ${value}`);
  return Number(match[1]);
}

function build(tokens) {
  const c = tokens.color;
  const required = [
    "bg",
    "surface",
    "surface-2",
    "surface-3",
    "line",
    "text",
    "text-2",
    "text-3",
    "accent",
    "accent-soft",
    "green",
    "red",
    "risk-r2",
    "risk-r3",
    "focus",
    "line-strong",
    "accent-ink",
    "blue",
    "blue-soft",
    "green-soft",
    "red-soft",
  ];
  for (const key of required) {
    if (typeof c?.[key] !== "string") throw new Error(`tokens.color.${key} is missing`);
  }

  const dark = {
    background: c.bg,
    foreground: c.text,
    card: c.surface,
    "card-foreground": c.text,
    popover: c["surface-2"],
    "popover-foreground": c.text,
    primary: c["accent-fill"],
    "primary-foreground": c["accent-ink"],
    secondary: c["surface-3"],
    "secondary-foreground": c.text,
    muted: c["surface-2"],
    "muted-foreground": c["text-2"],
    accent: c["accent-soft"],
    "accent-foreground": c.text,
    destructive: c.red,
    "destructive-foreground": c.text,
    border: c.line,
    input: c.line,
    ring: c.focus,
    radius: tokens.radius.lg,
    "chart-1": c.accent,
    "chart-2": c.green,
    "chart-3": c.red,
    "chart-4": c["risk-r2"],
    "chart-5": c["risk-r3"],
    sidebar: c.surface,
    "sidebar-foreground": c.text,
    "sidebar-primary": c["accent-fill"],
    "sidebar-primary-foreground": c["accent-ink"],
    "sidebar-accent": c["surface-3"],
    "sidebar-accent-foreground": c.text,
    "sidebar-border": c.line,
    "sidebar-ring": c.focus,
    "font-sans": tokens.font["family-sans"],
    "font-mono": tokens.font["family-mono"],
    "text-display": tokens.font["size-display"],
    "text-title": tokens.font["size-title"],
    "text-body": tokens.font["size-body"],
    "text-caption": tokens.font["size-caption"],
    "text-mono": tokens.font["size-mono"],
    "sb-bg": c.bg,
    "sb-surface": c.surface,
    "sb-surface-2": c["surface-2"],
    "sb-surface-3": c["surface-3"],
    "sb-line": c.line,
    "sb-text": c.text,
    "sb-text-2": c["text-2"],
    "sb-text-3": c["text-3"],
    "sb-accent": c.accent,
    "sb-accent-soft": c["accent-soft"],
    "sb-accent-fill": c["accent-fill"],
    "sb-accent-line": c["accent-line"],
    "sb-green": c.green,
    "sb-green-line": c["green-line"],
    "sb-red": c.red,
    "sb-red-line": c["red-line"],
    "sb-wait": c.wait,
    "sb-wait-soft": c["wait-soft"],
    "sb-wait-line": c["wait-line"],
    "sb-risk-r2": c["risk-r2"],
    "sb-risk-r3": c["risk-r3"],
    "sb-focus": c.focus,
    "sb-motion-fast": tokens.motion.duration.fast,
    "sb-motion-base": tokens.motion.duration.base,
    "sb-motion-slow": tokens.motion.duration.slow,
    "sb-ease-standard": tokens.motion.ease.standard,
  };

  const themeJson = {
    cssVars: {
      theme: dark,
      dark,
    },
  };

  // The runtime palette can switch to a light cockpit without regenerating the
  // design tokens; the generated theme.json stays the dark reference palette.
  const light = {
    bg: "#F6F7F9",
    surface: "#FFFFFF",
    surface2: "#F1F3F5",
    surface3: "#E7EAEE",
    line: "#D8DCE2",
    text: "#14171C",
    text2: "#4B5563",
    text3: "#6B7280",
    accent: "#2B3FBF",
    accentSoft: "#E6EAFF",
    accentInk: "#FFFFFF",
    accentFill: "#3C55D6",
    accentFillHover: "#2B3FBF",
    accentLine: "#C3CDF7",
    lineStrong: "#C3C8D0",
    blue: "#2563EB",
    blueSoft: "#E0EAFF",
    green: "#0F8F5F",
    greenSoft: "#E3F7EE",
    greenLine: "#B7E3CE",
    redSoft: "#FDE8E6",
    redLine: "#F3C6C1",
    red: "#C0392B",
    wait: "#B45309",
    waitSoft: "#FFF1D6",
    waitLine: "#EBCB9C",
    riskR2: "#B45309",
    riskR3: "#C0392B",
    focus: "#2B3FBF",
  };

  const themeTs = `// Generated by scripts/gen-nsh-theme.mjs from packages/ui-tokens/tokens.json.
// Do not edit by hand: run \`node scripts/gen-nsh-theme.mjs\` (or \`--check\` in CI).

import { signal } from "nsh";

export type ThemeMode = "dark" | "light";
export const themeMode = signal<ThemeMode>("dark");
export function setThemeMode(mode: ThemeMode): void {
  themeMode.set(mode);
}

export const tokens = ${JSON.stringify(tokens, null, 2)} as const;

const darkPalette = {
  bg: ${JSON.stringify(c.bg)},
  surface: ${JSON.stringify(c.surface)},
  surface2: ${JSON.stringify(c["surface-2"])},
  surface3: ${JSON.stringify(c["surface-3"])},
  line: ${JSON.stringify(c.line)},
  text: ${JSON.stringify(c.text)},
  text2: ${JSON.stringify(c["text-2"])},
  text3: ${JSON.stringify(c["text-3"])},
  accent: ${JSON.stringify(c.accent)},
  accentSoft: ${JSON.stringify(c["accent-soft"])},
  accentInk: ${JSON.stringify(c["accent-ink"])},
  accentFill: ${JSON.stringify(c["accent-fill"])},
  accentFillHover: ${JSON.stringify(c["accent-fill-hover"])},
  accentLine: ${JSON.stringify(c["accent-line"])},
  lineStrong: ${JSON.stringify(c["line-strong"])},
  blue: ${JSON.stringify(c.blue)},
  blueSoft: ${JSON.stringify(c["blue-soft"])},
  green: ${JSON.stringify(c.green)},
  greenSoft: ${JSON.stringify(c["green-soft"])},
  greenLine: ${JSON.stringify(c["green-line"])},
  redSoft: ${JSON.stringify(c["red-soft"])},
  redLine: ${JSON.stringify(c["red-line"])},
  red: ${JSON.stringify(c.red)},
  wait: ${JSON.stringify(c.wait)},
  waitSoft: ${JSON.stringify(c["wait-soft"])},
  waitLine: ${JSON.stringify(c["wait-line"])},
  riskR2: ${JSON.stringify(c["risk-r2"])},
  riskR3: ${JSON.stringify(c["risk-r3"])},
  focus: ${JSON.stringify(c.focus)},
} as const;

const lightPalette: Record<keyof typeof darkPalette, string> = ${JSON.stringify(light, null, 2)};

export const palette = new Proxy(darkPalette, {
  get(target, property, receiver) {
    const source = themeMode() === "light" ? lightPalette : target;
    return Reflect.get(source, property, receiver);
  },
}) as typeof darkPalette;

export const fontFamily = ${JSON.stringify(tokens.font["family-sans"])};
export const displayFamily = ${JSON.stringify(tokens.font["family-display"])};
export const monoFamily = ${JSON.stringify(tokens.font["family-mono"])};

export const fontSize = {
  hero: ${px(tokens.font["size-hero"], "font.size-hero")},
  screen: ${px(tokens.font["size-screen"], "font.size-screen")},
  display: ${px(tokens.font["size-display"], "font.size-display")},
  title: ${px(tokens.font["size-title"], "font.size-title")},
  wordmark: ${px(tokens.font["size-wordmark"], "font.size-wordmark")},
  card: ${px(tokens.font["size-card"], "font.size-card")},
  subtitle: ${px(tokens.font["size-subtitle"], "font.size-subtitle")},
  body: ${px(tokens.font["size-body"], "font.size-body")},
  meta: ${px(tokens.font["size-meta"], "font.size-meta")},
  label: ${px(tokens.font["size-label"], "font.size-label")},
  caption: ${px(tokens.font["size-caption"], "font.size-caption")},
  micro: ${px(tokens.font["size-micro"], "font.size-micro")},
  mono: ${px(tokens.font["size-mono"], "font.size-mono")},
} as const;

export const space = {
  xs: ${px(tokens.space["1"], "space.1")},
  sm: ${px(tokens.space["2"], "space.2")},
  md: ${px(tokens.space["3"], "space.3")},
  lg: ${px(tokens.space["4"], "space.4")},
  xl: ${px(tokens.space["5"], "space.5")},
  xxl: ${px(tokens.space["6"], "space.6")},
} as const;

export const radius = {
  xs: ${px(tokens.radius.xs, "radius.xs")},
  sm: ${px(tokens.radius.sm, "radius.sm")},
  md: ${px(tokens.radius.md, "radius.md")},
  lg: ${px(tokens.radius.lg, "radius.lg")},
  xl: ${px(tokens.radius.xl, "radius.xl")},
  pill: ${px(tokens.radius.pill, "radius.pill")},
} as const;

export const motion = {
  fast: ${ms(tokens.motion.duration.fast, "motion.duration.fast")},
  base: ${ms(tokens.motion.duration.base, "motion.duration.base")},
  slow: ${ms(tokens.motion.duration.slow, "motion.duration.slow")},
  deliberate: ${ms(tokens.motion.duration.deliberate, "motion.duration.deliberate")},
  reduced: ${ms(tokens.motion.duration.reduced, "motion.duration.reduced")},
  easeStandard: ${JSON.stringify(tokens.motion.ease.standard)},
} as const;

/** M1 minimum touch target, in points. */
export const touchTarget = 44;

/** Default horizontal page padding, in points. */
export const pagePadding = ${px(tokens.space["4"], "space.4")};
`;

  return {
    "theme.json": `${JSON.stringify(themeJson, null, 2)}\n`,
    "theme.ts": themeTs,
  };
}

function main() {
  const options = parseArgs(process.argv.slice(2));
  let tokens;
  try {
    tokens = JSON.parse(readFileSync(options.tokens, "utf8"));
  } catch (error) {
    console.error(`cannot read design tokens at ${options.tokens}: ${error.message}`);
    process.exit(1);
  }
  let outputs;
  try {
    outputs = build(tokens);
  } catch (error) {
    console.error(error.message);
    process.exit(1);
  }

  let stale = false;
  for (const [name, content] of Object.entries(outputs)) {
    const target = resolve(options.outDir, name);
    const current = existsSync(target) ? readFileSync(target, "utf8") : null;
    if (current === content) continue;
    stale = true;
    if (options.check) {
      console.error(`stale: ${target}`);
    } else {
      mkdirSync(dirname(target), { recursive: true });
      writeFileSync(target, content);
      console.log(`wrote ${target}`);
    }
  }
  if (options.check) {
    if (stale) {
      console.error("NSH theme is stale; run: node scripts/gen-nsh-theme.mjs");
      process.exit(1);
    }
    console.log("NSH theme is up to date");
    return;
  }
  if (!stale) console.log("NSH theme is up to date");
}

main();
