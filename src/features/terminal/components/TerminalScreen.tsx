import { useEffect, useState } from "react";
import { ArrowLeft, Ellipsis, Plus, Power, X } from "lucide-react";
import { isLive, useSessions, type SessionInfo } from "@/features/sessions/store";
import { closeSession, disposeSession } from "../services/terminalRegistry";
import { TerminalView } from "./TerminalView";
import { KeyToolbar } from "./KeyToolbar";
import { HostKeyDialog } from "./HostKeyDialog";
import { StatusDot } from "@/components/ui/StatusDot";

export function TerminalScreen({ onBack, onNew }: { onBack: () => void; onNew: () => void }) {
  const [extraKeys, setExtraKeys] = useState(false);
  const sessions = useSessions((s) => s.sessions);
  const activeKey = useSessions((s) => s.activeKey);
  const setActive = useSessions((s) => s.setActive);
  const active = sessions.find((s) => s.key === activeKey) ?? null;

  if (!active) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center text-fg-muted">
        <p>No open sessions.</p>
        <button className="btn-primary" onClick={onNew}>
          New connection
        </button>
      </div>
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col overflow-hidden bg-bg">
      <header className="flex h-11 shrink-0 items-center gap-1 border-b border-border bg-surface-2 px-1">
        <IconButton title="Back" onClick={onBack}>
          <ArrowLeft size={18} />
        </IconButton>
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-1.5">
            <StatusDot state={active.state} />
            <span className="truncate text-sm font-semibold">{active.title}</span>
          </div>
          <div className="truncate text-[11px] text-fg-muted">
            <StatusText session={active} />
          </div>
        </div>
        <IconButton title={extraKeys ? "Hide extra terminal keys" : "More terminal keys"} expanded={extraKeys} onClick={() => setExtraKeys((shown) => !shown)}>
          <Ellipsis size={20} />
        </IconButton>
        {isLive(active.state) ? (
          <IconButton title="Disconnect" onClick={() => void closeSession(active.key)}>
            <Power size={18} />
          </IconButton>
        ) : (
          <IconButton title="Close tab" onClick={() => void disposeSession(active.key)}>
            <X size={18} />
          </IconButton>
        )}
        <IconButton title="New session" onClick={onNew}>
          <Plus size={18} />
        </IconButton>
      </header>

      {sessions.length > 1 && (
        <nav className="flex shrink-0 gap-1 overflow-x-auto border-b border-border bg-surface-2 px-1 py-1 no-scrollbar" aria-label="Sessions">
          {sessions.map((s) => (
            <button
              key={s.key}
              onClick={() => setActive(s.key)}
              className={`flex shrink-0 items-center gap-1.5 rounded-md px-2 py-1 text-xs ${
                s.key === activeKey ? "bg-surface text-fg" : "text-fg-muted"
              }`}
            >
              <StatusDot state={s.state} />
              <span className="max-w-28 truncate">{s.title}</span>
              {s.unread && <span className="h-1.5 w-1.5 rounded-full bg-accent" aria-label="new output" />}
            </button>
          ))}
        </nav>
      )}

      <div className="relative min-h-0 flex-1">
        {sessions.map((s) => (
          <TerminalView key={s.key} sessionKey={s.key} active={s.key === activeKey} />
        ))}
      </div>

      <KeyToolbar key={active.key} sessionKey={active.key} disabled={active.state !== "connected"} expanded={extraKeys} />
      <HostKeyDialog session={active} />
    </div>
  );
}

function StatusText({ session }: { session: SessionInfo }) {
  const [now, setNow] = useState(() => Date.now());
  const connected = session.state === "connected" && session.connectedAt !== null;
  useEffect(() => {
    if (!connected) return;
    const t = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(t);
  }, [connected]);

  const label: Record<SessionInfo["state"], string> = {
    disconnected: "Disconnected",
    connecting: "Connecting…",
    awaitingHostVerification: "Verify host key",
    awaitingAuthentication: "Authenticating…",
    connected: "Connected",
    reconnecting: "Reconnecting…",
    failed: "Failed",
    closed: "Closed",
  };
  const who = session.kind === "local" ? "On this device" : `${session.username}@${session.host}${session.port === 22 ? "" : `:${session.port}`}`;
  const extra = connected ? ` · ${formatDuration(now - (session.connectedAt ?? now))}` : session.message ? ` · ${session.message}` : "";
  return (
    <>
      {who} · {label[session.state]}
      {extra}
    </>
  );
}

export function formatDuration(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  const mm = String(m).padStart(2, "0");
  const ss = String(sec).padStart(2, "0");
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

function IconButton({ title, onClick, children, expanded }: { title: string; onClick: () => void; children: React.ReactNode; expanded?: boolean }) {
  return (
    <button title={title} aria-label={title} aria-expanded={expanded} onClick={onClick} className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-md active:bg-surface ${expanded ? "text-accent" : "text-fg-muted"}`}>
      {children}
    </button>
  );
}
