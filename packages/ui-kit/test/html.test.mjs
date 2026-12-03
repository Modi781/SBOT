import test from "node:test";
import assert from "node:assert/strict";

import {
  SafeHtml,
  attrs,
  classNames,
  escapeHtml,
  html,
  isSafeHtml,
  raw,
  renderHtml,
} from "../src/html.mjs";

test("escapeHtml neutralizes XSS strings", () => {
  assert.equal(escapeHtml(`<script>alert("x")</script>`), "&lt;script&gt;alert(&quot;x&quot;)&lt;/script&gt;");
  assert.equal(escapeHtml("a & b < c > d"), "a &amp; b &lt; c &gt; d");
  assert.equal(escapeHtml(`" onmouseover="alert(1)`), "&quot; onmouseover=&quot;alert(1)");
  assert.equal(escapeHtml("' onfocus='x"), "&#39; onfocus=&#39;x");
  assert.equal(escapeHtml("`"), "&#96;");
  assert.equal(escapeHtml(null), "");
});

test("html escapes interpolated values but preserves static markup", () => {
  const output = renderHtml(html`<p class="note">${`<img src=x onerror="alert(1)">`}</p>`);
  assert.equal(output, `<p class="note">&lt;img src=x onerror=&quot;alert(1)&quot;&gt;</p>`);
  assert.equal(output.includes("<img"), false);
});

test("html escapes attributes and rejects quote break-outs", () => {
  const output = renderHtml(html`<div title="${`"><script>alert(1)</script>`}">safe</div>`);
  assert.equal(output.includes("<script"), false);
  assert.match(output, /title="&quot;&gt;&lt;script&gt;alert\(1\)&lt;\/script&gt;"/);
});

test("raw marks trusted HTML and composes with html", () => {
  const child = html`<strong>${"<unsafe>"}</strong>`;
  const output = renderHtml(html`<div>${raw(child)}</div>`);
  assert.equal(output, "<div><strong>&lt;unsafe&gt;</strong></div>");
  assert.equal(isSafeHtml(child), true);
  assert.equal(isSafeHtml("<b>"), false);
  assert.equal(String(raw("<b>ok</b>")), "<b>ok</b>");
});

test("html handles arrays and omits null, undefined and false", () => {
  const output = renderHtml(html`<ul>${[html`<li>one</li>`, null, false, html`<li>two</li>`]}</ul>`);
  assert.equal(output, "<ul><li>one</li><li>two</li></ul>");
});

test("attrs builds escaped attributes and booleans", () => {
  const output = String(
    attrs({
      class: "a b",
      disabled: true,
      hidden: false,
      title: null,
      "aria-label": `x "quoted" & y`,
      "data-testid": "thing",
    }),
  );
  assert.equal(output, ` class="a b" disabled aria-label="x &quot;quoted&quot; &amp; y" data-testid="thing"`);
});

test("attrs returns an empty safe string when everything is omitted", () => {
  const output = attrs({ a: null, b: false });
  assert.equal(isSafeHtml(output), true);
  assert.equal(String(output), "");
});

test("classNames flattens arrays and object maps", () => {
  assert.equal(classNames("a", ["b", null, "c"], { d: true, e: false }, ""), "a b c d");
  assert.equal(classNames(), "");
});

test("renderHtml converts SafeHtml, arrays and primitives", () => {
  assert.equal(renderHtml(html`<b>x</b>`), "<b>x</b>");
  assert.equal(renderHtml([html`<i>a</i>`, "b"]), "<i>a</i>b");
  assert.equal(renderHtml(null), "");
  assert.equal(new SafeHtml(42).toString(), "42");
});
