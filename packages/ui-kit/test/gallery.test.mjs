import test from "node:test";
import assert from "node:assert/strict";

import { GALLERY_SECTIONS, renderGallery } from "../gallery.mjs";

test("renderGallery returns a complete standalone document", () => {
  const output = renderGallery();
  assert.match(output, /^<!doctype html>/);
  assert.match(output, /<html lang="en">/);
  assert.match(output, /<meta charset="utf-8"/);
  assert.match(output, /<main class="gallery-main">/);
  assert.match(output, /<\/html>$/);
});

test("gallery inlines the ui-tokens CSS variables", () => {
  const output = renderGallery();
  assert.match(output, /--color-bg: #0B0C0E;/);
  assert.match(output, /--color-accent: #F5B544;/);
  assert.match(output, /--space-4: 16px;/);
  assert.match(output, /--radius-md: 8px;/);
  assert.match(output, /--font-family-sans: Inter/);
  assert.match(output, /--motion-duration-fast: 120ms;/);
  assert.equal(output.includes("---color"), false);
  assert.equal(output.includes("---space"), false);
});

test("gallery renders every P0 section", () => {
  const output = renderGallery();
  for (const section of GALLERY_SECTIONS) {
    assert.equal(
      output.includes(`data-gallery-section="${section}"`),
      true,
      `missing gallery section ${section}`,
    );
  }
  assert.equal((output.match(/data-gallery-section="/g) ?? []).length, GALLERY_SECTIONS.length);
  for (const variant of ["default", "empty", "loading", "error"]) {
    assert.equal(output.includes(`data-variant="${variant}"`), true, `missing variant ${variant}`);
  }
});

test("gallery has no unresolved placeholders or injected scripts", () => {
  const output = renderGallery();
  assert.equal(output.includes("${"), false);
  assert.equal(output.includes("undefined"), false);
  assert.equal(output.includes("NaN"), false);
  assert.equal(output.includes("[object Object]"), false);
  assert.equal(/<script\b/i.test(output), false);
  assert.equal(/<link\b/i.test(output), false);
});

test("renderGallery is deterministic", () => {
  assert.equal(renderGallery(), renderGallery());
});
