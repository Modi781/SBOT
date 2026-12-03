#!/usr/bin/env node
/**
 * Dependency guard for the shared UI packages.
 *
 * Fails when `packages/ui-core/src` or `packages/ui-kit/src` imports a
 * transport/platform API (http(s), ws, electron, @tauri-apps, fs,
 * child_process) or reaches into `crates/*` / `apps/*`. Those belong in a
 * shell, not in shared UI.
 *
 * Usage: node packages/ui-kit/scripts/check-imports.mjs
 */

import { readdirSync, readFileSync } from "node:fs";
import path from "node:path";
import { pathToFileURL } from "node:url";

export const REPO_ROOT = path.resolve(import.meta.dirname, "../../..");
export const TARGETS = Object.freeze(["packages/ui-core/src", "packages/ui-kit/src"]);

const FORBIDDEN_BARE = Object.freeze([
  "http",
  "https",
  "http2",
  "ws",
  "wss",
  "electron",
  "fs",
  "fs/promises",
  "child_process",
  "net",
  "tls",
  "dgram",
]);

const SOURCE_EXTENSIONS = new Set([".js", ".mjs", ".cjs"]);

function stripComments(source) {
  let output = "";
  let index = 0;
  let mode = "code";
  let quote = "";
  while (index < source.length) {
    const character = source[index];
    const next = source[index + 1];
    if (mode === "code") {
      if (character === "/" && next === "/") {
        mode = "line";
        index += 2;
        continue;
      }
      if (character === "/" && next === "*") {
        mode = "block";
        index += 2;
        continue;
      }
      if (character === "'" || character === '"' || character === "`") {
        mode = "string";
        quote = character;
      }
      output += character;
      index += 1;
      continue;
    }
    if (mode === "line") {
      if (character === "\n") {
        output += "\n";
        mode = "code";
      }
      index += 1;
      continue;
    }
    if (mode === "block") {
      if (character === "*" && next === "/") {
        mode = "code";
        index += 2;
        continue;
      }
      if (character === "\n") output += "\n";
      index += 1;
      continue;
    }
    output += character;
    if (character === "\\") {
      if (next !== undefined) output += next;
      index += 2;
      continue;
    }
    if (character === quote) {
      mode = "code";
      quote = "";
    }
    index += 1;
  }
  return output;
}

/**
 * @param {string} source
 * @returns {{specifier: string, line: number}[]}
 */
export function extractImports(source) {
  const code = stripComments(String(source ?? ""));
  const patterns = [
    /(?:^|[^\w$])(?:import|export)\s+(?:[^'";]*?\s+from\s+)?['"]([^'"]+)['"]/g,
    /import\s*\(\s*['"]([^'"]+)['"]\s*\)/g,
    /require\s*\(\s*['"]([^'"]+)['"]\s*\)/g,
  ];
  const found = [];
  const seen = new Set();
  for (const pattern of patterns) {
    for (const match of code.matchAll(pattern)) {
      const raw = match[0] ?? "";
      const keywordOffset = Math.max(0, raw.search(/[A-Za-z_$]/));
      const index = (match.index ?? 0) + keywordOffset;
      const line = code.slice(0, index).split("\n").length;
      const key = `${line}:${match[1]}`;
      if (seen.has(key)) continue;
      seen.add(key);
      found.push({ specifier: match[1], line });
    }
  }
  return found.sort((left, right) => left.line - right.line || left.specifier.localeCompare(right.specifier));
}

function barePackageName(specifier) {
  const clean = specifier.replace(/^node:/, "");
  if (clean.startsWith("@")) return clean.split("/").slice(0, 2).join("/");
  return clean.split("/")[0];
}

/**
 * @param {string} specifier
 * @param {string} [filePath]
 * @returns {{forbidden: true, reason: string} | null}
 */
export function isForbiddenSpecifier(specifier, filePath = "") {
  if (typeof specifier !== "string" || specifier === "") return null;
  if (/^(https?|wss?):\/\//i.test(specifier)) {
    return { forbidden: true, reason: "network URL import" };
  }
  if (specifier === "@tauri-apps" || specifier.startsWith("@tauri-apps/")) {
    return { forbidden: true, reason: "Tauri platform API" };
  }
  const clean = specifier.replace(/^node:/, "");
  const packageName = barePackageName(specifier);
  if (FORBIDDEN_BARE.includes(clean) || FORBIDDEN_BARE.includes(packageName)) {
    return { forbidden: true, reason: "transport/platform API" };
  }
  if (specifier.startsWith(".") || path.isAbsolute(specifier)) {
    const normalized = specifier.replace(/\\/g, "/");
    if (/(^|\/)\.\.?\/.*(^|\/)(crates|apps)(\/|$)/.test(normalized) || /(^|\/)(crates|apps)(\/|$)/.test(normalized)) {
      return { forbidden: true, reason: "relative path reaches crates/ or apps/" };
    }
    if (filePath) {
      const resolved = path.resolve(path.dirname(filePath), specifier);
      const relative = path.relative(REPO_ROOT, resolved).replace(/\\/g, "/");
      if (
        relative === "crates" ||
        relative.startsWith("crates/") ||
        relative === "apps" ||
        relative.startsWith("apps/")
      ) {
        return { forbidden: true, reason: "relative path reaches crates/ or apps/" };
      }
    }
  }
  return null;
}

/**
 * @param {string} directory
 * @returns {string[]}
 */
export function listSourceFiles(directory) {
  const files = [];
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const full = path.join(directory, entry.name);
    if (entry.isDirectory()) {
      files.push(...listSourceFiles(full));
      continue;
    }
    if (entry.isFile() && SOURCE_EXTENSIONS.has(path.extname(entry.name))) files.push(full);
  }
  return files.sort();
}

/**
 * @param {string} filePath
 * @returns {{file: string, line: number, specifier: string, reason: string}[]}
 */
export function scanFile(filePath) {
  const source = readFileSync(filePath, "utf8");
  const violations = [];
  for (const { specifier, line } of extractImports(source)) {
    const verdict = isForbiddenSpecifier(specifier, filePath);
    if (verdict) {
      violations.push({ file: filePath, line, specifier, reason: verdict.reason });
    }
  }
  return violations;
}

/**
 * @param {string[]} [targets]
 * @returns {{files: string[], violations: {file: string, line: number, specifier: string, reason: string}[]}}
 */
export function scanTree(targets = TARGETS) {
  const files = targets.flatMap((target) => listSourceFiles(path.join(REPO_ROOT, target)));
  const violations = files.flatMap((file) => scanFile(file));
  return { files, violations };
}

export function main() {
  const { files, violations } = scanTree();
  if (violations.length > 0) {
    for (const violation of violations) {
      const relative = path.relative(REPO_ROOT, violation.file).replace(/\\/g, "/");
      console.error(`${relative}:${violation.line} forbidden import "${violation.specifier}" (${violation.reason})`);
    }
    console.error(`ui dependency guard: ${files.length} files scanned, ${violations.length} violations`);
    process.exitCode = 1;
    return;
  }
  console.log(`ui dependency guard: ${files.length} files scanned, 0 violations`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  main();
}
