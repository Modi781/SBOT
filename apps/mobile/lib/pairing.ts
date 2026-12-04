// Pairing helpers shared by the phone page and the desktop cockpit.
//
// The QR (served by the daemon at /api/pairing/{sid}/qr.svg) opens
// `{endpoint}/m/?sid=...&v=1`; the phone reads the sid from its own URL and
// asks for the 6-digit code shown on the desktop before claiming a token.

import { UrlScheme } from "nsh";

export interface PairingQuery {
  sid: string;
  version: string;
}

function queryValue(url: string, name: string): string {
  const query = url.indexOf("?");
  if (query < 0) return "";
  const hash = url.indexOf("#", query);
  const body = url.slice(query + 1, hash < 0 ? undefined : hash);
  for (const pair of body.split("&")) {
    if (!pair) continue;
    const equals = pair.indexOf("=");
    const key = equals < 0 ? pair : pair.slice(0, equals);
    if (key !== name) continue;
    const value = equals < 0 ? "" : pair.slice(equals + 1);
    try {
      return decodeURIComponent(value.replace(/\+/g, " "));
    } catch {
      return value;
    }
  }
  return "";
}

/** `sid`/`v` from the address the phone was opened with, if any. */
export function currentPairing(): PairingQuery | null {
  let url = "";
  try {
    url = UrlScheme.url() ?? "";
  } catch {
    return null;
  }
  const sid = queryValue(url, "sid");
  if (!sid) return null;
  return { sid, version: queryValue(url, "v") };
}

/** Remove the pairing query after a successful claim, keeping the path. */
export function clearPairingQuery(): void {
  try {
    const url = UrlScheme.url();
    if (!url) return;
    const query = url.indexOf("?");
    const clean = query < 0 ? url : url.slice(0, query);
    UrlScheme.setUrl(clean);
  } catch {
    // Native hosts without an address simply keep their in-memory route.
  }
}

/** The address the QR represents; also useful for copy/share. */
export function pairingLink(endpoint: string, sid: string, version: number | string): string {
  const base = endpoint.replace(/\/+$/, "");
  return `${base}/m/?sid=${encodeURIComponent(sid)}&v=${encodeURIComponent(String(version))}`;
}

/** The QR image URL served by the daemon for a live session. */
export function pairingQrUrl(endpoint: string, sid: string): string {
  const base = endpoint.replace(/\/+$/, "");
  return `${base}/api/pairing/${encodeURIComponent(sid)}/qr.svg`;
}

export function formatPairingCode(code: string): string {
  const digits = code.replace(/\s+/g, "");
  if (digits.length === 6) return `${digits.slice(0, 3)} ${digits.slice(3)}`;
  return digits;
}

/** Points at loopback, which a phone cannot reach without a tunnel. */
export function isLoopbackEndpoint(endpoint: string): boolean {
  return /^https?:\/\/(127\.0\.0\.1|localhost|\[::1\])(:\d+)?/i.test(endpoint);
}

/** The host the page was served from, when the runtime exposes its address. */
export function currentAddressHost(): string | null {
  try {
    const url = UrlScheme.url() ?? "";
    const match = /^https?:\/\/([^/?#]+)/i.exec(url);
    return match ? match[1] : null;
  } catch {
    return null;
  }
}
