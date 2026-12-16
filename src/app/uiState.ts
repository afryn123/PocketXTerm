import type { TransportMode } from "@/lib/tauri";
/**
 * UI state that must survive the WebView being hidden or reloaded while the
 * app is in the background. Uses sessionStorage: kept in memory for the life
 * of the WebView, never written to disk, gone when the app process ends.
 *
 * Secrets (password, private key, passphrase) are never stored here.
 */

export type Tab = "connect" | "sessions";

export interface ConnectDraft {
  transport?: TransportMode;
  host: string;
  port: string;
  username: string;
  authType: "password" | "privateKey";
  save: boolean;
  name: string;
  rememberCredentials: boolean;
}

const TAB_KEY = "px.ui.tab";
const DRAFT_KEY = "px.ui.connectDraft";

function store(): Storage | null {
  try {
    return window.sessionStorage;
  } catch {
    return null;
  }
}

export function loadTab(): Tab | null {
  const value = store()?.getItem(TAB_KEY);
  return value === "connect" || value === "sessions" ? value : null;
}

export function saveTab(tab: Tab) {
  try {
    store()?.setItem(TAB_KEY, tab);
  } catch {
    // Storage full or blocked: losing the remembered tab is harmless.
  }
}

export function loadDraft(): ConnectDraft | null {
  const raw = store()?.getItem(DRAFT_KEY);
  if (!raw) return null;
  try {
    const d = JSON.parse(raw) as Record<string, unknown>;
    if (
      typeof d.host !== "string" ||
      typeof d.port !== "string" ||
      typeof d.username !== "string" ||
      (d.authType !== "password" && d.authType !== "privateKey") ||
      typeof d.save !== "boolean" ||
      typeof d.name !== "string" ||
      typeof d.rememberCredentials !== "boolean"
    ) {
      return null;
    }
    return {
      transport: d.transport === "warp" || d.transport === "cloudflareAccess" ? d.transport : "direct",
      host: d.host,
      port: d.port,
      username: d.username,
      authType: d.authType,
      save: d.save,
      name: d.name,
      rememberCredentials: d.rememberCredentials,
    };
  } catch {
    return null;
  }
}

/** True when the draft holds something the user typed. */
export function isDraftDirty(d: ConnectDraft | null): boolean {
  return !!d && ((d.transport !== undefined && d.transport !== "direct") || d.host.trim() !== "" || d.username.trim() !== "" || d.name.trim() !== "" || (d.port.trim() !== "" && d.port.trim() !== "22"));
}

export function saveDraft(d: ConnectDraft) {
  // Copy only the allowed fields so nothing else (e.g. a password passed by
  // mistake) can ever be written.
  const safe: ConnectDraft = {
    transport: d.transport === "warp" || d.transport === "cloudflareAccess" ? d.transport : "direct",
    host: d.host,
    port: d.port,
    username: d.username,
    authType: d.authType,
    save: d.save,
    name: d.name,
    rememberCredentials: d.rememberCredentials,
  };
  try {
    if (isDraftDirty(safe)) store()?.setItem(DRAFT_KEY, JSON.stringify(safe));
    else store()?.removeItem(DRAFT_KEY);
  } catch {
    // Ignore: the form still works, it just won't survive a reload.
  }
}

export function clearDraft() {
  try {
    store()?.removeItem(DRAFT_KEY);
  } catch {
    // Ignore.
  }
}
