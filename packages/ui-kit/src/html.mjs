/**
 * Safe HTML primitives for the framework-free component kit.
 *
 * `html` escapes every interpolation unless it is explicitly wrapped with
 * `raw()` (or is a `SafeHtml` value produced by another template/component).
 * Components return plain strings, so they can be embedded anywhere.
 *
 * @module @sbot/ui-kit/html
 */

const SAFE_HTML = Symbol("sbot.safeHtml");

const ESCAPES = Object.freeze({
  "&": "&amp;",
  "<": "&lt;",
  ">": "&gt;",
  '"': "&quot;",
  "'": "&#39;",
  "`": "&#96;",
});

/** A string that is already safe to insert without escaping. */
export class SafeHtml {
  /** @param {unknown} value */
  constructor(value) {
    Object.defineProperty(this, SAFE_HTML, { value: true });
    this.value = String(value ?? "");
    Object.freeze(this);
  }

  toString() {
    return this.value;
  }

  [Symbol.toPrimitive]() {
    return this.value;
  }
}

/**
 * Escape text for HTML text or quoted attribute values.
 *
 * @param {unknown} value
 * @returns {string}
 */
export function escapeHtml(value) {
  return String(value ?? "").replace(/[&<>"'`]/g, (character) => ESCAPES[character]);
}

/** @param {unknown} value @returns {value is SafeHtml} */
export function isSafeHtml(value) {
  return value instanceof SafeHtml;
}

/**
 * Mark a value as trusted HTML. Only use this for output produced by this
 * kit or by another trusted renderer.
 *
 * @param {unknown} value
 * @returns {SafeHtml}
 */
export function raw(value) {
  return value instanceof SafeHtml ? value : new SafeHtml(value);
}

function renderValue(value) {
  if (value === null || value === undefined || value === false) return "";
  if (value instanceof SafeHtml) return value.value;
  if (Array.isArray(value)) return value.map(renderValue).join("");
  return escapeHtml(value);
}

/**
 * Tagged template that escapes values by default.
 *
 * @param {TemplateStringsArray} strings
 * @param {...unknown} values
 * @returns {SafeHtml}
 */
export function html(strings, ...values) {
  let output = "";
  for (let index = 0; index < strings.length; index += 1) {
    output += strings[index];
    if (index < values.length) output += renderValue(values[index]);
  }
  return new SafeHtml(output);
}

/**
 * Convert a template result (or array of results) to a primitive string.
 *
 * @param {unknown} value
 * @returns {string}
 */
export function renderHtml(value) {
  if (value instanceof SafeHtml) return value.value;
  if (Array.isArray(value)) return value.map(renderHtml).join("");
  return String(value ?? "");
}

/**
 * Build an attribute string from a plain object. `null`, `undefined` and
 * `false` are omitted, `true` renders a boolean attribute, and every value is
 * escaped.
 *
 * @param {Record<string, unknown>} values
 * @returns {SafeHtml}
 */
export function attrs(values = {}) {
  const parts = [];
  for (const [name, value] of Object.entries(values)) {
    if (value === null || value === undefined || value === false) continue;
    if (value === true) {
      parts.push(name);
      continue;
    }
    parts.push(`${name}="${escapeHtml(value)}"`);
  }
  return new SafeHtml(parts.length ? ` ${parts.join(" ")}` : "");
}

/**
 * Join truthy class names. Objects contribute keys whose values are truthy;
 * arrays are flattened one level.
 *
 * @param {...unknown} values
 * @returns {string}
 */
export function classNames(...values) {
  const output = [];
  for (const value of values) {
    if (!value) continue;
    if (typeof value === "string") {
      output.push(value);
      continue;
    }
    if (Array.isArray(value)) {
      const nested = classNames(...value);
      if (nested) output.push(nested);
      continue;
    }
    if (typeof value === "object") {
      for (const [key, enabled] of Object.entries(value)) {
        if (enabled) output.push(key);
      }
    }
  }
  return output.join(" ");
}
