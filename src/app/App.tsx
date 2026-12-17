import { CloudflareAuthPanel } from "@/features/hosts/components/CloudflareAuthPanel";
import { isTauri } from "@tauri-apps/api/core";
import { recoverSessions } from "@/features/terminal/services/terminalRegistry";
import { Transfers } from "@/features/transfers/Transfers";
import { useEffect, useState } from "react";
import { Server, TerminalSquare } from "lucide-react";
import { ConnectionsScreen } from "@/features/hosts/components/ConnectionsScreen";
import { TerminalScreen } from "@/features/terminal/components/TerminalScreen";
import { useSessions } from "@/features/sessions/store";
import { useAppViewport } from "./useAppViewport";
import { loadTab, saveTab, type Tab } from "./uiState";

// Read once per WebView load: null means the app process just started, as
// opposed to a WebView reloaded while the app was in the background.
const rememberedTab = loadTab();

export function App() {
  useAppViewport();
  const [tab, setTab] = useState<Tab>(rememberedTab ?? "connect");
  const count = useSessions((s) => s.sessions.length);
  const inTerminal = tab === "sessions" && count > 0;

  useEffect(() => {
    saveTab(tab);
  }, [tab]);

  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    // Returning from the background must keep the user where they were (e.g.
    // half-way through the connect form). Only a fresh start jumps to the
    // sessions that are still running in the background service.
    const restore = () => {
      if (document.hidden) return;
      void recoverSessions().then((restored) => {
        if (!disposed && restored > 0 && rememberedTab === null) setTab("sessions");
      }).catch(() => {});
    };
    restore(); document.addEventListener("visibilitychange", restore);
    return () => { disposed = true; document.removeEventListener("visibilitychange", restore); };
  }, []);
  return (
    <div className="flex h-full flex-col">
      <CloudflareAuthPanel />
      <Transfers />
      <main className={`min-h-0 flex-1 ${inTerminal ? "overflow-hidden" : "overflow-y-auto overscroll-contain"}`}>
        {tab === "connect" ? (
          <ConnectionsScreen onConnected={() => setTab("sessions")} />
        ) : (
          <TerminalScreen onBack={() => setTab("connect")} onNew={() => setTab("connect")} />
        )}
      </main>
      {/* The terminal gets the full height; navigation returns via its back button. */}
      {!inTerminal && (
        <nav className="grid shrink-0 grid-cols-2 border-t border-border bg-surface-2 pb-[env(safe-area-inset-bottom)]">
          <NavButton icon={<Server size={20} />} label="Connect" active={tab === "connect"} onClick={() => setTab("connect")} />
          <NavButton
            icon={<TerminalSquare size={20} />}
            label={count > 0 ? `Sessions (${count})` : "Sessions"}
            active={tab === "sessions"}
            onClick={() => setTab("sessions")}
          />
        </nav>
      )}
    </div>
  );
}

function NavButton(props: { icon: React.ReactNode; label: string; active: boolean; onClick: () => void }) {
  return (
    <button
      onClick={props.onClick}
      className={`flex flex-col items-center gap-0.5 py-2 text-[11px] ${props.active ? "text-accent" : "text-fg-muted"}`}
      aria-current={props.active ? "page" : undefined}
    >
      {props.icon}
      {props.label}
    </button>
  );
}
