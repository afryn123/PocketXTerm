import { create } from "zustand";
import type { ConnectionState, HostKeyInfo } from "@/lib/tauri";

export type HostKeyPrompt =
  | { kind: "unknown"; host: string; port: number; key: HostKeyInfo }
  | { kind: "mismatch"; host: string; port: number; expected: HostKeyInfo; presented: HostKeyInfo };

export interface SessionInfo {
  kind?: "ssh" | "local";
  /** Local key, known before the backend returns its session id. */
  key: string;
  /** Backend session id; null until `ssh_connect` resolves. */
  sessionId: string | null;
  savedConnectionId?: string;
  title: string;
  host: string;
  port: number;
  username: string;
  state: ConnectionState;
  message: string | null;
  connectedAt: number | null;
  hostKeyPrompt: HostKeyPrompt | null;
  unread: boolean;
}

interface SessionsStore {
  sessions: SessionInfo[];
  activeKey: string | null;
  add: (s: SessionInfo) => void;
  update: (key: string, patch: Partial<SessionInfo>) => void;
  remove: (key: string) => void;
  setActive: (key: string | null) => void;
}

export const useSessions = create<SessionsStore>((set) => ({
  sessions: [],
  activeKey: null,
  add: (s) => set((st) => ({ sessions: [...st.sessions, s], activeKey: s.key })),
  update: (key, patch) =>
    set((st) => ({ sessions: st.sessions.map((s) => (s.key === key ? { ...s, ...patch } : s)) })),
  remove: (key) =>
    set((st) => {
      const sessions = st.sessions.filter((s) => s.key !== key);
      const activeKey = st.activeKey === key ? (sessions[sessions.length - 1]?.key ?? null) : st.activeKey;
      return { sessions, activeKey };
    }),
  setActive: (key) =>
    set((st) => ({
      activeKey: key,
      sessions: st.sessions.map((s) => (s.key === key ? { ...s, unread: false } : s)),
    })),
}));

export function getSession(key: string): SessionInfo | undefined {
  return useSessions.getState().sessions.find((s) => s.key === key);
}

export function isLive(state: ConnectionState): boolean {
  return state !== "closed" && state !== "failed" && state !== "disconnected";
}
