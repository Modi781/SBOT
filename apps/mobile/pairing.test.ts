import { expect, test } from "nsh/test";
import { formatPairingCode, isLoopbackEndpoint, pairingLink, pairingQrUrl } from "./lib/pairing";

test("pairing links target the mobile page with the sid", () => {
  expect(pairingLink("https://sbot.example.com/", "pair_1", 1)).toBe(
    "https://sbot.example.com/m/?sid=pair_1&v=1",
  );
  expect(pairingQrUrl("https://sbot.example.com/", "pair_1")).toBe(
    "https://sbot.example.com/api/pairing/pair_1/qr.svg",
  );
});

test("pairing codes are grouped and loopback is detected", () => {
  expect(formatPairingCode("482913")).toBe("482 913");
  expect(isLoopbackEndpoint("http://127.0.0.1:8787")).toBe(true);
  expect(isLoopbackEndpoint("https://sbot.example.com")).toBe(false);
});
