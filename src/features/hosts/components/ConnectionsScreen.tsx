import { CredentialsDialog } from "./CredentialsDialog";
import { EditConnectionDialog } from "./EditConnectionDialog";
import { isDraftDirty, loadDraft } from "@/app/uiState";
import { selectTransfer } from "@/features/transfers/Transfers";
import { useEffect, useState } from "react";
import { FolderKey, KeyRound, LockKeyhole, Pencil, Plus, RefreshCw, Trash2, TerminalSquare, Upload } from "lucide-react";
import { errorMessage, savedConnections, type AuthMethod, type SavedConnection } from "@/lib/tauri";
import { isLive, useSessions } from "@/features/sessions/store";
import { openSession } from "@/features/terminal/services/terminalRegistry";
import { QuickConnect } from "./QuickConnect";

export function ConnectionsScreen({ onConnected }: { onConnected: () => void }) {
  const [connections, setConnections] = useState<SavedConnection[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  // Reopen a half-filled form after the app returns from the background.
  const [showForm, setShowForm] = useState(() => isDraftDirty(loadDraft()));
  const [busy, setBusy] = useState<string | null>(null);
  const [deleteId, setDeleteId] = useState<string | null>(null);
  const [prompt, setPrompt] = useState<SavedConnection | null>(null);
  const [editing, setEditing] = useState<SavedConnection | null>(null);
  const sessions = useSessions((s) => s.sessions);

  const refresh = async () => {
    setLoading(true); setError(null);
    try { setConnections(await savedConnections.list()); }
    catch (err) { setError(errorMessage(err)); }
    finally { setLoading(false); }
  };
  useEffect(() => { void refresh(); }, []);

  const connect = async (saved: SavedConnection, auth?: AuthMethod) => {
    if (busy) return;
    if (!saved.hasCredentials && !auth) { setPrompt(saved); return; }
    setBusy(saved.id); setError(null); setPrompt(null);
    try {
      await openSession({ title: saved.name, saved, auth });
      onConnected();
    } catch (err) { setError(errorMessage(err)); }
    finally { setBusy(null); }
  };

  const remove = async (id: string) => {
    setBusy(id); setError(null);
    try {
      await savedConnections.delete(id);
      setConnections((items) => items.filter((item) => item.id !== id));
      setDeleteId(null);
    } catch (err) { setError(errorMessage(err)); }
    finally { setBusy(null); }
  };

  return (
    <div className="mx-auto w-full max-w-md">
      <header className="flex items-center justify-between gap-2 px-4 pt-4 pb-2">
        <h1 className="flex items-center gap-2 text-sm font-semibold"><FolderKey size={18} className="text-accent" /> User sessions</h1>
        <button className="flex min-h-9 items-center gap-1 rounded-md px-2 text-xs text-accent active:bg-surface" onClick={() => setShowForm(true)}><Plus size={15} /> New</button>
      </header>
      <button className="mx-4 my-2 flex min-h-11 items-center gap-2 rounded-lg border border-border px-3 text-xs text-accent" onClick={() => { void openSession({ local: true, title: "Local terminal" }).then(onConnected).catch(e => setError(errorMessage(e))); }}><TerminalSquare size={16} /> Local terminal</button>
      {loading && <p className="px-4 py-3 text-xs text-fg-muted" role="status">Loading saved sessions…</p>}
      {error && <div className="mx-4 my-2 rounded-lg border border-danger/40 p-3 text-xs"><p role="alert" className="text-danger">{error}</p><button className="mt-2 flex min-h-8 items-center gap-1 text-fg-muted" onClick={() => void refresh()}><RefreshCw size={13} /> Retry</button></div>}
      {!loading && connections.length > 0 && (
        <ul className="mx-4 overflow-hidden rounded-lg border border-border bg-surface-2" aria-label="Saved sessions">
          {connections.map((connection) => {
            const connected = sessions.some((s) => s.savedConnectionId === connection.id && isLive(s.state));
            return (
              <li key={connection.id} className="border-b border-border last:border-b-0">
                <div className="flex items-stretch">
                  <button disabled={busy !== null} onClick={() => void connect(connection)} className="flex min-h-14 min-w-0 flex-1 items-center gap-2.5 px-3 py-2 text-left active:bg-surface disabled:opacity-50" aria-label={`Connect to ${connection.name}`}>
                    <KeyRound size={16} className="shrink-0 text-warning" />
                    <span className="min-w-0 flex-1"><span className="block truncate text-[13px] font-medium">{connection.name}</span><span className="block truncate text-[11px] text-fg-muted">{connection.username}@{connection.host}{connection.port === 22 ? "" : `:${connection.port}`}</span><span className="block text-[10px] text-fg-muted">{connection.transport === "cloudflareAccess" ? "Cloudflare Tunnel / Access · " : connection.transport === "warp" ? "WARP / Private network · " : ""}{connection.lastUsedAt ? `Last opened ${new Date(connection.lastUsedAt).toLocaleString()}` : "Never opened"}</span></span>
                    {connected && <span className="h-2 w-2 shrink-0 rounded-full bg-success" aria-label="Active session" />}
                    {connection.hasCredentials && <LockKeyhole size={13} className="shrink-0 text-fg-muted" aria-label="Credentials saved securely" />}
                  </button>
                  <button disabled={busy !== null} onClick={() => setEditing(connection)} className="flex min-w-10 items-center justify-center text-fg-muted active:text-accent" aria-label={`Edit ${connection.name}`}><Pencil size={15} /></button>
                  <button disabled={busy !== null} onClick={() => selectTransfer(connection)} className="flex min-w-10 items-center justify-center text-accent" aria-label={`Upload to ${connection.name}`}><Upload size={15} /></button>
                  <button disabled={busy !== null} onClick={() => setDeleteId(deleteId === connection.id ? null : connection.id)} className="flex min-w-10 items-center justify-center text-fg-muted active:text-danger" aria-label={`Delete ${connection.name}`}><Trash2 size={15} /></button>
                </div>
                {deleteId === connection.id && <div className="border-t border-border p-3 text-xs"><p>Delete “{connection.name}” and its saved credentials?</p><div className="mt-2 flex gap-2"><button disabled={busy !== null} className="min-h-9 rounded-md bg-danger px-3 font-semibold text-white" onClick={() => void remove(connection.id)}>Delete</button><button disabled={busy !== null} className="min-h-9 px-3 text-fg-muted" onClick={() => setDeleteId(null)}>Cancel</button></div></div>}
              </li>
            );
          })}
        </ul>
      )}
      {!loading && connections.length === 0 && !error && <p className="px-4 py-2 text-xs text-fg-muted">Save a session below to reconnect from this list.</p>}
      {(showForm || (!loading && connections.length === 0)) && (
        <QuickConnect onConnected={onConnected} onSaved={(saved) => { setConnections((items) => [saved, ...items]); setShowForm(false); }} onCancel={connections.length > 0 ? () => setShowForm(false) : undefined} />
      )}
      {editing && (
        <EditConnectionDialog
          key={editing.id}
          saved={editing}
          onCancel={() => setEditing(null)}
          onSaved={(updated) => { setConnections((items) => items.map((item) => (item.id === updated.id ? updated : item))); setEditing(null); }}
        />
      )}
      {prompt && <CredentialsDialog key={prompt.id} saved={prompt} onCancel={() => setPrompt(null)} onConnect={(auth) => void connect(prompt, auth)} />}
    </div>
  );
}
