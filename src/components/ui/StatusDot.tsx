import type { ConnectionState } from "@/lib/tauri";

const COLOR: Record<ConnectionState, string> = {
  connected: "bg-success",
  connecting: "bg-warning animate-pulse",
  awaitingHostVerification: "bg-warning",
  awaitingAuthentication: "bg-warning animate-pulse",
  reconnecting: "bg-warning animate-pulse",
  failed: "bg-danger",
  closed: "bg-fg-muted",
  disconnected: "bg-fg-muted",
};

export function StatusDot({ state }: { state: ConnectionState }) {
  return <span className={`inline-block h-2 w-2 shrink-0 rounded-full ${COLOR[state]}`} aria-label={state} />;
}
