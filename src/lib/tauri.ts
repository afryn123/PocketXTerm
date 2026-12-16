/**
 * Typed bridge to the Rust backend. All SSH work happens in Rust; the
 * frontend never sees anything beyond what the user typed in a form.
 */
import { Channel, invoke } from "@tauri-apps/api/core";

export type ConnectionState =
  | "disconnected"
  | "connecting"
  | "awaitingHostVerification"
  | "awaitingAuthentication"
  | "connected"
  | "reconnecting"
  | "failed"
  | "closed";

export interface HostKeyInfo {
  algorithm: string;
  fingerprint: string;
}

export type SessionEvent =
  | { type: "state"; state: ConnectionState; message: string | null }
  | { type: "hostKeyUnknown"; host: string; port: number; key: HostKeyInfo }
  | { type: "hostKeyMismatch"; host: string; port: number; expected: HostKeyInfo; presented: HostKeyInfo }
  | { type: "banner"; text: string }
  | { type: "exit"; exitStatus: number | null };

export type AuthMethod =
  | { type: "password"; password: string }
  | { type: "privateKey"; privateKey: string; passphrase: string | null };

export type TransportMode = "direct" | "warp" | "cloudflareAccess";

export interface ConnectParams {
  transport?: TransportMode;
  host: string;
  port: number;
  username: string;
  auth: AuthMethod;
  timeoutSecs?: number;
  keepaliveSecs?: number;
  cols: number;
  rows: number;
  term?: string;
}

export interface AppErrorPayload {
  kind: string;
  message: string;
}

/** Metadata only. Stored credentials are never returned to JavaScript. */
export interface SavedConnection {
  transport?: TransportMode;
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  authType: "password" | "privateKey";
  hasCredentials: boolean;
  createdAt: number;
  lastUsedAt: number | null;
}

export interface SaveConnectionRequest {
  transport?: TransportMode;
  name: string;
  host: string;
  port: number;
  username: string;
  auth: AuthMethod;
  rememberCredentials: boolean;
}

/** Stored secrets never reach JavaScript, so an edit can only keep, replace or forget them. */
export type CredentialChange =
  | { action: "keep" }
  | { action: "replace"; auth: AuthMethod }
  | { action: "forget" };

export interface UpdateConnectionRequest {
  transport?: TransportMode;
  id: string;
  name: string;
  host: string;
  port: number;
  username: string;
  authType: SavedConnection["authType"];
  credentials: CredentialChange;
}

export const savedConnections = {
  list: () => invoke<SavedConnection[]>("saved_list"),
  save: (request: SaveConnectionRequest) => invoke<SavedConnection>("saved_save", { request }),
  update: (request: UpdateConnectionRequest) => invoke<SavedConnection>("saved_update", { request }),
  delete: (id: string) => invoke<void>("saved_delete", { id }),
};

export function errorMessage(e: unknown): string {
  if (typeof e === "object" && e !== null && "message" in e && typeof (e as AppErrorPayload).message === "string") {
    return (e as AppErrorPayload).message;
  }
  return String(e);
}

export const ssh = {
  list: () => invoke<{ id: string; host: string; port: number; username: string }[]>("session_list"),
  attach(sessionId: string, onEvent: (e: SessionEvent) => void, onOutput: (data: ArrayBuffer) => void): Promise<void> {
    const events = new Channel<SessionEvent>(); events.onmessage = onEvent;
    const output = new Channel<ArrayBuffer>(); output.onmessage = onOutput;
    return invoke("session_attach", { sessionId, events, output });
  },
  connectSaved(id: string, cols: number, rows: number, auth: AuthMethod | undefined, onEvent: (e: SessionEvent) => void, onOutput: (data: ArrayBuffer) => void): Promise<string> {
    const events = new Channel<SessionEvent>();
    events.onmessage = onEvent;
    const output = new Channel<ArrayBuffer>();
    output.onmessage = onOutput;
    return invoke<string>("saved_connect", { request: { id, cols, rows, auth: auth ?? null }, events, output });
  },
  connect(params: ConnectParams, onEvent: (e: SessionEvent) => void, onOutput: (data: ArrayBuffer) => void): Promise<string> {
    const events = new Channel<SessionEvent>();
    events.onmessage = onEvent;
    const output = new Channel<ArrayBuffer>();
    output.onmessage = onOutput;
    return invoke<string>("ssh_connect", { params, events, output });
  },
  write: (sessionId: string, data: Uint8Array) => invoke<void>("ssh_write", { sessionId, data: Array.from(data) }),
  resize: (sessionId: string, cols: number, rows: number) => invoke<void>("ssh_resize", { sessionId, cols, rows }),
  ack: (sessionId: string, bytes: number) => invoke<void>("ssh_ack", { sessionId, bytes }),
  respondHostKey: (sessionId: string, accept: boolean) => invoke<void>("ssh_host_key_respond", { sessionId, accept }),
  disconnect: (sessionId: string) => invoke<void>("ssh_disconnect", { sessionId }),
};
