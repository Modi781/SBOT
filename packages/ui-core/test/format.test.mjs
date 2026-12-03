import test from "node:test";
import assert from "node:assert/strict";

import {
  countdown,
  formatCost,
  formatCount,
  formatDate,
  formatDuration,
  formatRelativeTime,
  formatState,
  formatTimestamp,
  toTime,
} from "../src/format.mjs";

test("formatCost converts micros to USD with stable precision", () => {
  assert.equal(formatCost(null), "—");
  assert.equal(formatCost(undefined), "—");
  assert.equal(formatCost("not-a-number"), "—");
  assert.equal(formatCost(0), "$0.00");
  assert.equal(formatCost(1234), "$0.0012");
  assert.equal(formatCost(10_000), "$0.010");
  assert.equal(formatCost(123_456), "$0.123");
  assert.equal(formatCost(1_000_000), "$1.00");
  assert.equal(formatCost("2500000"), "$2.50");
  assert.equal(formatCost(-1_500_000), "-$1.50");
});

test("formatDuration renders milliseconds, seconds, minutes and hours", () => {
  assert.equal(formatDuration(null), "—");
  assert.equal(formatDuration(-1), "—");
  assert.equal(formatDuration(0), "0ms");
  assert.equal(formatDuration(999), "999ms");
  assert.equal(formatDuration(1500), "1.5s");
  assert.equal(formatDuration(15_000), "15s");
  assert.equal(formatDuration(65_000), "1m 05s");
  assert.equal(formatDuration(3_600_000), "1h 00m");
  assert.equal(formatDuration(90_000_000), "1d 01h");
});

test("formatTimestamp and formatDate are UTC and locale-neutral", () => {
  assert.equal(formatTimestamp("2026-12-03T17:14:05Z"), "2026-12-03 17:14:05 UTC");
  assert.equal(formatTimestamp("2026-12-03T17:14:05.123Z"), "2026-12-03 17:14:05 UTC");
  assert.equal(formatTimestamp("nope"), "—");
  assert.equal(formatDate("2026-12-03T23:59:59Z"), "2026-12-03");
  assert.equal(formatDate(null), "—");
});

test("formatRelativeTime uses fixed English thresholds", () => {
  const now = "2026-12-03T12:00:00Z";
  assert.equal(formatRelativeTime("2026-12-03T11:59:30Z", now), "just now");
  assert.equal(formatRelativeTime("2026-12-03T11:59:30Z", now), "just now");
  assert.equal(formatRelativeTime("2026-12-03T11:55:00Z", now), "5m ago");
  assert.equal(formatRelativeTime("2026-12-03T10:00:00Z", now), "2h ago");
  assert.equal(formatRelativeTime("2026-11-30T12:00:00Z", now), "3d ago");
  assert.equal(formatRelativeTime("2026-11-23T12:00:00Z", now), "2026-11-23");
  assert.equal(formatRelativeTime("2026-12-03T12:01:30Z", now), "in 1m");
  assert.equal(formatRelativeTime("nope", now), "—");
  assert.equal(formatRelativeTime(now, "nope"), "—");
});

test("countdown reports urgency only in the final minute", () => {
  const now = "2026-12-03T12:00:00Z";
  const soon = countdown("2026-12-03T12:00:30Z", now);
  assert.equal(soon.text, "30s");
  assert.equal(soon.urgent, true);
  assert.equal(soon.tone, "danger");
  assert.equal(soon.expired, false);
  assert.equal(soon.missing, false);

  const later = countdown("2026-12-03T12:02:05Z", now);
  assert.equal(later.text, "2m 05s");
  assert.equal(later.urgent, false);
  assert.equal(later.tone, "calm");

  const hours = countdown("2026-12-03T14:00:00Z", now);
  assert.equal(hours.text, "2h 00m");

  const expired = countdown("2026-12-03T11:59:00Z", now);
  assert.equal(expired.text, "expired");
  assert.equal(expired.expired, true);
  assert.equal(expired.tone, "expired");

  const missing = countdown(null, now);
  assert.equal(missing.text, "—");
  assert.equal(missing.missing, true);
  assert.equal(missing.expired, false);
});

test("formatCount groups digits without Intl", () => {
  assert.equal(formatCount(0), "0");
  assert.equal(formatCount(1234567), "1,234,567");
  assert.equal(formatCount(-1000), "-1,000");
  assert.equal(formatCount(null), "0");
});

test("formatState title-cases unknown values", () => {
  assert.equal(formatState("waiting_approval"), "Waiting approval");
  assert.equal(formatState("custom_thing"), "Custom Thing");
  assert.equal(formatState(""), "Unknown");
  assert.equal(formatState(null), "Unknown");
});

test("toTime accepts Date, epoch numbers and ISO strings", () => {
  assert.equal(toTime(new Date("2026-12-03T00:00:00Z")), Date.parse("2026-12-03T00:00:00Z"));
  assert.equal(toTime(1000), 1000);
  assert.equal(toTime("2026-12-03T00:00:00Z"), Date.parse("2026-12-03T00:00:00Z"));
  assert.equal(toTime(" "), null);
  assert.equal(toTime({}), null);
  assert.equal(toTime(Number.NaN), null);
});
