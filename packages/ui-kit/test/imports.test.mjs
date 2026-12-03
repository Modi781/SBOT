import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";

import {
  REPO_ROOT,
  extractImports,
  isForbiddenSpecifier,
  scanFile,
  scanTree,
} from "../scripts/check-imports.mjs";

const SCRIPT = path.join(REPO_ROOT, "packages/ui-kit/scripts/check-imports.mjs");

test("the dependency guard passes on the real tree", () => {
  const result = spawnSync(process.execPath, [SCRIPT], {
    cwd: REPO_ROOT,
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr || result.stdout);
  assert.match(result.stdout, /ui dependency guard: \d+ files scanned, 0 violations/);
});

test("scanTree finds source files and no violations in ui-core/ui-kit", () => {
  const result = scanTree();
  assert.ok(result.files.length >= 7);
  assert.deepEqual(result.violations, []);
});

test("forbidden transport and platform specifiers are rejected", () => {
  const file = path.join(REPO_ROOT, "packages/ui-kit/src/example.mjs");
  for (const specifier of [
    "http",
    "https",
    "http2",
    "ws",
    "wss",
    "electron",
    "fs",
    "node:fs",
    "fs/promises",
    "child_process",
    "node:child_process",
    "net",
    "tls",
    "https://esm.example/pkg.mjs",
    "ws://localhost:9000",
    "@tauri-apps/api",
    "@tauri-apps/api/core",
    "../../crates/sbot-core/src/lib.rs",
    "../../../apps/mobile/src/index.ts",
  ]) {
    assert.ok(isForbiddenSpecifier(specifier, file), `expected ${specifier} to be forbidden`);
  }
});

test("allowed local and package specifiers pass", () => {
  const file = path.join(REPO_ROOT, "packages/ui-kit/src/example.mjs");
  for (const specifier of [
    "./html.mjs",
    "../src/components.mjs",
    "../../ui-core/src/index.mjs",
    "@sbot/ui-core",
    "@sbot/ui-kit",
    "node:test",
    "path",
  ]) {
    assert.equal(isForbiddenSpecifier(specifier, file), null, `expected ${specifier} to pass`);
  }
});

test("extractImports finds static, re-export, dynamic and require specifiers", () => {
  const source = [
    'import value from "fs";',
    'export { thing } from "./thing.mjs";',
    'const lazy = await import("ws");',
    'const legacy = require("electron");',
    '// import "http";',
    '/* import "https"; */',
    'const text = "not an import";',
  ].join("\n");
  const found = extractImports(source);
  assert.deepEqual(found.map((item) => item.specifier), ["fs", "./thing.mjs", "ws", "electron"]);
  assert.deepEqual(found.map((item) => item.line), [1, 2, 3, 4]);
});

test("scanFile reports violations with line numbers", () => {
  const directory = mkdtempSync(path.join(os.tmpdir(), "sbot-ui-guard-"));
  const file = path.join(directory, "bad.mjs");
  try {
    writeFileSync(file, 'import "fs";\nimport x from "../../crates/x.mjs";\n', "utf8");
    const violations = scanFile(file);
    assert.equal(violations.length, 2);
    assert.equal(violations[0].line, 1);
    assert.equal(violations[0].specifier, "fs");
    assert.equal(violations[1].line, 2);
    assert.match(violations[1].reason, /crates/);
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
