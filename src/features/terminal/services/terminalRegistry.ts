/**
 * Owns one xterm.js instance per session, outside React, so switching tabs
 * never destroys a terminal or its scrollback. Wires terminal I/O to Rust:
 *  - output: raw bytes from a Tauri channel, acknowledged after xterm has
 *    parsed them (drives backend flow control, see terminal.rs)
 *  - input: serialized writes so keystrokes are never reordered
 */
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { errorMessage, ssh, type AuthMethod, type ConnectParams, type SavedConnection, type SessionEvent } from "@/lib/tauri";
import { getSession, isLive, useSessions } from "@/features/sessions/store";
import { applyModifiers, type Modifiers, NO_MODIFIERS } from "../keys";
import { darkTerminalTheme } from "../theme";
import { localShell, decodeLocalOutput } from "./localShell";

interface Entry {
  term: Terminal;
  fit: FitAddon;
  search: SearchAddon;
  /** Sticky toolbar modifiers, consumed by the next typed character. */
  modifiers: Modifiers;
  onModifiersConsumed: (() => void) | null;
  writeChain: Promise<void>;
  pendingAck: number;
  ackTimer: number | null;
  resizeTimer: number | null;
  reader: number | null;
  generation: number;
}

const entries = new Map<string, Entry>();
const encoder = new TextEncoder();
const ACK_THRESHOLD = 64 * 1024;

export function getTerminal(key: string): Entry | undefined {
  return entries.get(key);
}

function backendId(key: string): string | null {
  return getSession(key)?.sessionId ?? null;
}

function flushAck(key: string, e: Entry) {
  e.ackTimer = null;
  const id = backendId(key);
  const bytes = e.pendingAck;
  e.pendingAck = 0;
  if (id && bytes > 0) void ssh.ack(id, bytes).catch(() => undefined);
}

function onOutput(key: string, data: ArrayBuffer) {
  const e = entries.get(key);
  if (!e) return;
  const bytes = new Uint8Array(data);
  const generation = e.generation;
  e.term.write(bytes, () => {
    if (entries.get(key) !== e || e.generation !== generation) return;
    e.pendingAck += bytes.length;
    if (e.pendingAck >= ACK_THRESHOLD) flushAck(key, e);
    else if (e.ackTimer === null) e.ackTimer = window.setTimeout(() => flushAck(key, e), 16);
  });
  const st = useSessions.getState();
  if (st.activeKey !== key && !getSession(key)?.unread) st.update(key, { unread: true });
}

/** Sends bytes to the remote shell, strictly in call order. */
export function sendToSession(key: string, data: string) {
  const e = entries.get(key);
  const id = backendId(key);
  if (!e || !id || data.length === 0) return;
  const bytes = encoder.encode(data);
  e.writeChain = e.writeChain
    .then(async () => {
      for (let offset = 0; offset < bytes.length; offset += 64 * 1024) {
        const chunk = bytes.subarray(offset, offset + 64 * 1024);
        if (getSession(key)?.kind === "local") await localShell.write(id, chunk);
        else await ssh.write(id, chunk);
      }
    })
    .catch((err: unknown) => {
      e.term.write(`\r\n\x1b[31m[PocketXterm] input not delivered: ${sanitize(errorMessage(err))}\x1b[0m\r\n`);
    });
}

export function setModifiers(key: string, modifiers: Modifiers, onConsumed: (() => void) | null) {
  const e = entries.get(key);
  if (!e) return;
  e.modifiers = modifiers;
  e.onModifiersConsumed = onConsumed;
}

/** Strips control characters before echoing local messages into the terminal. */
function sanitize(text: string): string {
  return text.replace(/[\x00-\x1f\x7f-\x9f]/g, " ");
}

function handleEvent(key: string, ev: SessionEvent) {
  const { update } = useSessions.getState();
  const e = entries.get(key);
  switch (ev.type) {
    case "state":
      // Once the user has closed a tab, late events from a cancelled
      // handshake must not bring it back to "connecting".
      if (!isLive(getSession(key)?.state ?? "closed")) break;
      update(key, {
        state: ev.state,
        message: ev.message,
        ...(ev.state === "connected" ? { connectedAt: Date.now(), hostKeyPrompt: null } : {}),
      });
      if (e && (ev.state === "failed" || ev.state === "closed")) {
        const color = ev.state === "failed" ? "31" : "33";
        const text = ev.message ? `: ${sanitize(ev.message)}` : "";
        e.term.write(`\r\n\x1b[${color}m[PocketXterm] session ${ev.state}${text}\x1b[0m\r\n`);
      }
      break;
    case "hostKeyUnknown":
      update(key, { hostKeyPrompt: { kind: "unknown", host: ev.host, port: ev.port, key: ev.key } });
      break;
    case "hostKeyMismatch":
      update(key, {
        hostKeyPrompt: { kind: "mismatch", host: ev.host, port: ev.port, expected: ev.expected, presented: ev.presented },
      });
      break;
    case "banner":
      // Banners are untrusted remote text: show it without control sequences.
      e?.term.write(sanitize(ev.text).replace(/ {2,}/g, " ") + "\r\n");
      break;
    case "exit":
      break;
  }
}

export type OpenOptions = {
  title: string;
  fontSize?: number;
} & (
  | { params: Omit<ConnectParams, "cols" | "rows">; saved?: never; auth?: never }
  | { saved: SavedConnection; auth?: AuthMethod; params?: never }
  | { local: true }
  | { resume: { id: string; host: string; port: number; username: string; kind?: "local" | "ssh" } }
);

export async function openSession(options: OpenOptions): Promise<string> {
  // Keep closed terminals bounded as well as the native active-session limit.
  if (entries.size >= 16) {
    const old = useSessions.getState().sessions.find(s => s.state === "closed" || s.state === "failed");
    if (old) await disposeSession(old.key);
    if (entries.size >= 16) throw new Error("Close a terminal tab before opening another (maximum 16)");
  }
  const { title, fontSize = 10 } = options;
  const saved = "saved" in options ? options.saved : undefined;
  const params = "params" in options ? options.params : undefined;
  const resume = "resume" in options ? options.resume : undefined;
  const local = ("local" in options && options.local) || resume?.kind === "local";
  const target = saved ?? params ?? resume ?? { host: "This device", port: 0, username: "local" };
  const key = crypto.randomUUID();
  const term = new Terminal({
    fontFamily: '"JetBrains Mono", "Fira Code", "Roboto Mono", "Droid Sans Mono", monospace',
    fontSize,
    cursorBlink: true,
    scrollback: 5000,
    allowProposedApi: false,
    convertEol: false,
    macOptionIsMeta: true,
    theme: darkTerminalTheme,
  });
  const fit = new FitAddon();
  const search = new SearchAddon();
  term.loadAddon(fit);
  term.loadAddon(search);

  const entry: Entry = {
    term,
    fit,
    search,
    modifiers: NO_MODIFIERS,
    onModifiersConsumed: null,
    writeChain: Promise.resolve(),
    pendingAck: 0,
    ackTimer: null,
    resizeTimer: null,
    reader: null,
    generation: 0,
  };
  entries.set(key, entry);

  term.onData((data) => {
    const out = applyModifiers(data, entry.modifiers);
    const m = entry.modifiers;
    if ((m.ctrl || m.alt || m.shift) && [...data].length === 1) {
      entry.modifiers = NO_MODIFIERS;
      entry.onModifiersConsumed?.();
    }
    sendToSession(key, out);
  });
  term.onBinary((data) => {
    // Binary strings (e.g. some mouse reports) carry one byte per char.
    const id = backendId(key);
    if (!id) return;
    const bytes = Uint8Array.from(data, (c) => c.charCodeAt(0) & 0xff);
    entry.writeChain = entry.writeChain.then(() => local ? localShell.write(id, bytes).then(() => {}) : ssh.write(id, bytes)).catch(() => undefined);
  });
  term.onResize(({ cols, rows }) => {
    if (entry.resizeTimer !== null) window.clearTimeout(entry.resizeTimer);
    entry.resizeTimer = window.setTimeout(() => {
      entry.resizeTimer = null;
      const id = backendId(key);
      if (id) void (local ? localShell.resize(id, cols, rows) : ssh.resize(id, cols, rows)).catch(() => undefined);
    }, 60);
  });

  useSessions.getState().add({
    key,
    sessionId: null,
    title,
    savedConnectionId: saved?.id,
    kind: local ? "local" : "ssh",
    host: target.host,
    port: target.port,
    username: target.username,
    state: "connecting",
    message: null,
    connectedAt: null,
    hostKeyPrompt: null,
    unread: false,
  });

  try {
    if (local) {
      const id = resume?.id ?? (await localShell.open(term.cols, term.rows)).id;
      useSessions.getState().update(key, { sessionId: id, state: "connected", connectedAt: Date.now() });
      startLocalReader(key, id);
      return key;
    }
    const generation = entry.generation;
    const onEvent = (ev: SessionEvent) => { if (entries.get(key) === entry && entry.generation === generation) handleEvent(key, ev); };
    const onData = (data: ArrayBuffer) => { if (entries.get(key) === entry && entry.generation === generation) onOutput(key, data); };
    const sessionId = resume?.id ?? (saved
      ? await ssh.connectSaved(saved.id, term.cols, term.rows, "auth" in options ? options.auth : undefined, onEvent, onData)
      : await ssh.connect({ ...params!, cols: term.cols, rows: term.rows }, onEvent, onData));
    useSessions.getState().update(key, { sessionId });
    // Power was pressed before the backend returned the session id.
    if (!isLive(getSession(key)?.state ?? "closed")) {
      await ssh.disconnect(sessionId).catch(() => undefined);
      return key;
    }
    if (resume) await ssh.attach(sessionId, onEvent, onData);
    // The view may have been fitted before the id existed.
    void ssh.resize(sessionId, term.cols, term.rows).catch(() => undefined);
  } catch (err) {
    useSessions.getState().update(key, { state: "failed", message: errorMessage(err) });
    term.write(`\x1b[31m[PocketXterm] ${sanitize(errorMessage(err))}\x1b[0m\r\n`);
  }
  return key;
}

export async function closeSession(key: string) {
  const session = getSession(key);
  const id = backendId(key);
  if (id) {
    if (session?.kind === "local") { await localShell.close(id).catch(() => undefined); }
    else await ssh.disconnect(id).catch(() => undefined);
  }
  // The backend stops a session as soon as it is asked to (or it already
  // ended, e.g. while the UI was rebuilt during a browser sign-in). Do not
  // depend on a "closed" event that may never reach this WebView.
  if (session && isLive(getSession(key)?.state ?? "closed")) {
    useSessions.getState().update(key, { state: "closed", message: null, hostKeyPrompt: null });
    entries.get(key)?.term.write("\r\n\x1b[33m[PocketXterm] session closed\x1b[0m\r\n");
  }
}

/** Disconnects (if needed) and frees the terminal. */
export async function disposeSession(key: string) {
  await closeSession(key);
  const e = entries.get(key);
  if (e) {
    if (e.ackTimer !== null) window.clearTimeout(e.ackTimer);
    if (e.resizeTimer !== null) window.clearTimeout(e.resizeTimer);
    if (e.reader !== null) window.clearTimeout(e.reader);
    e.generation++;
    e.term.dispose();
    entries.delete(key);
  }
  useSessions.getState().remove(key);
}

function startLocalReader(key: string, id: string) {
  const entry = entries.get(key); if (!entry) return;
  const generation = ++entry.generation;
  if (entry.reader !== null) clearTimeout(entry.reader);
  let cursor = 0;
  const poll = async () => {
    if (entries.get(key) !== entry || entry.generation !== generation) return;
    if (document.hidden) { entry.reader = window.setTimeout(() => void poll(), 250); return; }
    try {
      const result = await localShell.read(id, cursor);
      if (entries.get(key) !== entry || entry.generation !== generation) return;
      cursor = result.cursor;
      if (result.gap) entry.term.write("\r\n[Earlier output was truncated]\r\n");
      if (result.data) entry.term.write(decodeLocalOutput(result.data));
      if (result.eof) { useSessions.getState().update(key, { state: "closed" }); void localShell.list().catch(() => {}); return; }
    } catch (error) {
      if (entry.generation !== generation || entries.get(key) !== entry) return;
      useSessions.getState().update(key, { state: "failed", message: errorMessage(error) });
      return;
    }
    entry.reader = window.setTimeout(() => void poll(), 50);
  };
  void poll();
}

let recovering: Promise<number> | null = null;
/**
 * Reattaches live backend sessions. Resolves to the number of sessions that
 * were missing from the UI (i.e. restored after the WebView was recreated);
 * sessions the UI already shows are only re-attached and not counted.
 */
export function recoverSessions(): Promise<number> {
  if (recovering) return recovering;
  recovering = (async () => {
    const remote = await ssh.list();
    const local = await localShell.list().then((r) => r.sessions.filter((s) => s.running).map((s) => ({ ...s, host: "This device", port: 0, username: "local", kind: "local" as const }))).catch(() => []);
    const live = [...remote, ...local];
    let restored = 0;
    for (const session of live) {
      const existing = useSessions.getState().sessions.find((s) => s.sessionId === session.id);
      if (!existing) {
        restored += 1;
        await openSession({ title: "kind" in session ? "Local terminal" : session.host, resume: session });
      } else {
        const entry = entries.get(existing.key); if (!entry) continue;
        entry.term.reset(); entry.pendingAck = 0;
        if (existing.kind === "local") startLocalReader(existing.key, session.id);
        else {
          const generation = ++entry.generation;
          await ssh.attach(session.id,
            (event) => { if (entry.generation === generation) handleEvent(existing.key, event); },
            (data) => { if (entry.generation === generation) onOutput(existing.key, data); });
        }
      }
    }
    const ids = new Set(live.map((s) => s.id));
    for (const s of useSessions.getState().sessions) {
      if (s.sessionId && !ids.has(s.sessionId) && isLive(s.state)) {
        useSessions.getState().update(s.key, { state: "closed", message: "the session ended while the app was in the background", hostKeyPrompt: null });
      }
    }
    return restored;
  })().finally(() => { recovering = null; });
  return recovering;
}
