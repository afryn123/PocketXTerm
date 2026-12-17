import type { SavedConnection } from "@/lib/tauri";

export interface ConnectionTarget {
  transport?: SavedConnection["transport"];
  host: string;
  port: number;
  username: string;
  authType: SavedConnection["authType"];
}

function normalizeHost(host: string): string {
  return host.trim().replace(/^\[/, "").replace(/\]$/, "").toLowerCase();
}

/**
 * Mirrors the backend rule (storage::update): remembered credentials may only
 * be kept while the server, account and auth type stay the same, so an edit
 * can never send a saved secret to a different server. The backend enforces
 * it; this only lets the form explain it before saving.
 */
export function canKeepCredentials(saved: SavedConnection, next: ConnectionTarget): boolean {
  return (
    saved.hasCredentials &&
    (saved.transport ?? "direct") === (next.transport ?? "direct") &&
    normalizeHost(saved.host) === normalizeHost(next.host) &&
    saved.port === next.port &&
    saved.username === next.username.trim() &&
    saved.authType === next.authType
  );
}
