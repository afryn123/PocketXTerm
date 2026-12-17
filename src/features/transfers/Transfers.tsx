import { useEffect, useRef, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { create } from "zustand";
import { Upload, X, ChevronDown, ChevronUp } from "lucide-react";
import { errorMessage, savedConnections, type AuthMethod, type SavedConnection } from "@/lib/tauri";
import { CredentialsDialog } from "@/features/hosts/components/CredentialsDialog";

// Mirrors TransferState in src-tauri/src/transfers.rs.
type TransferState = "queued" | "connecting" | "transferring" | "cancelling" | "completed" | "cleaned" | "cancelled" | "needsLogin" | "interrupted" | "failed";
interface Transfer { id: string; profileId: string; name: string; state: TransferState; bytesSent: number; totalBytes: number | null; filesDone: number; bytesPerSecond: number; destination: string; partial: string | null; message: string | null; finalized: boolean }
interface Selection { id: string; name: string; directory: boolean; size: number | null; cancelled?: boolean }
const ACTIVE: readonly TransferState[] = ["queued", "connecting", "transferring", "cancelling"];
const active = (job: Transfer) => ACTIVE.includes(job.state);
const useTransfers = create<{ jobs: Transfer[]; selected: SavedConnection | null; expanded: boolean }>(() => ({ jobs: [], selected: null, expanded: false }));
export const selectTransfer = (selected: SavedConnection) => useTransfers.setState({ selected });
const sourceCall = <T,>(command: string, args: Record<string, unknown>) => invoke<T>(command === "pick" ? "file_pick" : "file_release", args);
const size = (bytes: number) => bytes >= 1048576 ? `${(bytes / 1048576).toFixed(1)} MiB` : `${Math.floor(bytes / 1024)} KiB`;

export function Transfers() {
  const { jobs, selected, expanded } = useTransfers();
  const [error, setError] = useState<string | null>(null);
  const [cleanup, setCleanup] = useState<{ id: string; profile: SavedConnection } | null>(null);
  const login = async (job: Transfer) => {
    try { const profile = (await savedConnections.list()).find(p => p.id === job.profileId); if (!profile) throw new Error("Saved connection unavailable"); await invoke("cloudflare_login", { host: profile.host, remember: false }); } catch(e) { setError(errorMessage(e)); }
  };
  const clean = async (job: Transfer) => {
    try {
      const profile = (await savedConnections.list()).find(p => p.id === job.profileId);
      if (!profile) throw new Error("Saved connection is unavailable");
      if (profile.hasCredentials) await invoke("transfer_cleanup", { id: job.id, auth: null });
      else setCleanup({ id: job.id, profile });
    } catch (error) { setError(errorMessage(error)); }
  };
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false; let timer = 0;
    const poll = async () => {
      if (!document.hidden) try { const jobs = await invoke<Transfer[]>("transfer_list"); if (!disposed) { useTransfers.setState({ jobs }); } }
      catch (error) { if (!disposed) setError(errorMessage(error)); }
      if (!disposed) timer = window.setTimeout(() => void poll(), 500);
    };
    void poll(); return () => { disposed = true; clearTimeout(timer); };
  }, []);
  const running = jobs.filter(active);
  return <>
    {(jobs.length > 0 || error) && <section className="shrink-0 border-b border-border bg-surface-2 text-xs" aria-label="Transfers">
      <button className="flex min-h-9 w-full items-center gap-2 px-3 text-left" onClick={() => useTransfers.setState({ expanded: !expanded })} aria-expanded={expanded}><Upload size={14} className="text-accent" /><span className="flex-1">{running.length ? `${running.length} transfers running` : "Transfer history"}</span>{expanded ? <ChevronUp size={14} /> : <ChevronDown size={14} />}</button>
      {running.length > 0 && !expanded && <progress className="block h-1 w-full accent-accent" aria-label="Transfer progress" max={running[0]!.totalBytes || undefined} value={running[0]!.totalBytes ? running[0]!.bytesSent : undefined} />}
      {expanded && <div className="max-h-48 overflow-y-auto overscroll-contain px-3 pb-2">{error && <p className="text-danger" role="alert">{error}</p>}{jobs.slice().reverse().map(job => <div key={job.id} className="border-t border-border py-2">
        <div className="flex items-center gap-2"><span className="min-w-0 flex-1 truncate font-medium">{job.name}</span><span className="text-fg-muted">{job.state}</span>{active(job) && <button className="min-h-9 px-2 text-danger disabled:opacity-40" disabled={job.state === "cancelling"} onClick={() => void invoke("transfer_cancel", { id: job.id }).catch(e => setError(errorMessage(e)))}>Cancel</button>}</div>
        <progress className="block h-1.5 w-full accent-accent" aria-label={`${job.name} progress`} max={job.totalBytes || 1} value={job.state === "completed" ? job.totalBytes || 1 : job.totalBytes ? Math.min(job.bytesSent, job.totalBytes) : undefined} />
        <p className="mt-1 text-[10px] text-fg-muted">{size(job.bytesSent)}{job.totalBytes !== null ? ` / ${size(job.totalBytes)}` : " · total not yet known"} · {job.filesDone} files{job.bytesPerSecond ? ` · ${size(job.bytesPerSecond)}/s` : ""}</p>
        {job.state === "needsLogin" && <button className="min-h-9 text-accent" onClick={() => void login(job)}>Sign in to Cloudflare</button>}
        {job.message && <p className="mt-1 text-[11px] text-fg-muted">{job.message}</p>}{job.partial && !active(job) && <p className="mt-1 break-all text-[11px] text-warning">Temporary remote file pending cleanup: {job.partial}</p>}
        {!active(job) && job.finalized && <button className="mt-1 min-h-8 text-accent" onClick={() => { if (job.partial) void clean(job); else void invoke("transfer_forget", { id: job.id }).catch(e => setError(errorMessage(e))); }}>{job.partial ? "Clean temporary file" : "Dismiss"}</button>}
      </div>)}</div>}
    </section>}
    {selected && <TransferComposer key={selected.id} profile={selected} close={() => useTransfers.setState({ selected: null })} />}
    {cleanup && <CredentialsDialog saved={cleanup.profile} onCancel={() => setCleanup(null)} onConnect={auth => { void invoke("transfer_cleanup", { id: cleanup.id, auth }).catch(e => setError(errorMessage(e))); setCleanup(null); }} />}
  </>;
}

function TransferComposer({ profile, close }: { profile: SavedConnection; close: () => void }) {
  const [selection, setSelection] = useState<Selection | null>(null);
  const [destination, setDestination] = useState(".");
  const [busy, setBusy] = useState(false); const [error, setError] = useState<string | null>(null);
  const [password, setPassword] = useState(""); const [privateKey, setPrivateKey] = useState(""); const [passphrase, setPassphrase] = useState("");
  const owned = useRef<string | null>(null); const mounted = useRef(true);
  useEffect(() => { mounted.current = true; return () => { mounted.current = false; if (owned.current) void sourceCall("release", { id: owned.current }).catch(() => {}); }; }, []);
  const pick = async (directory: boolean) => {
    setBusy(true); setError(null);
    try { const result = await sourceCall<Selection>("pick", { directory }); if (result.cancelled) return; if (!mounted.current) { void sourceCall("release", { id: result.id }); return; } if (owned.current) await sourceCall("release", { id: owned.current }); owned.current = result.id; setSelection(result); }
    catch (error) { if (mounted.current) setError(errorMessage(error)); } finally { if (mounted.current) setBusy(false); }
  };
  const start = async () => {
    if (!selection) return;
    setBusy(true); setError(null);
    const auth: AuthMethod | null = profile.hasCredentials ? null : profile.authType === "password" ? { type: "password", password } : { type: "privateKey", privateKey, passphrase: passphrase || null };
    setPassword(""); setPrivateKey(""); setPassphrase("");
    try { await invoke("transfer_start", { request: { profileId: profile.id, selectionId: selection.id, destination, auth } }); owned.current = null; useTransfers.setState({ expanded: true }); close(); }
    catch (error) { setError(errorMessage(error)); if (owned.current) void sourceCall("release", { id: owned.current }).catch(() => {}); owned.current = null; setSelection(null); setBusy(false); }
  };
  return <div className="fixed inset-0 z-50 flex items-center justify-center overflow-y-auto bg-black/75 p-4" role="dialog" aria-modal="true" aria-labelledby="transfer-title"><form autoComplete="off" className="flex w-full max-w-sm flex-col gap-3 rounded-xl border border-border bg-surface-2 p-4 text-xs" onSubmit={e => { e.preventDefault(); void start(); }}>
    <div className="flex items-center gap-2"><h2 id="transfer-title" className="min-w-0 flex-1 truncate text-sm font-semibold">Upload to {profile.name}</h2><button type="button" disabled={busy} className="min-h-9 px-2" aria-label="Close transfer" onClick={close}><X size={16} /></button></div>
    <p className="text-fg-muted">Uses a separate SFTP connection. Existing destination files are kept. Connect once to verify this server's host key first.</p>
    <p className="text-fg-muted">Android grants read access to your chosen file or folder for this transfer.</p>
    <div className="flex gap-2"><button type="button" disabled={busy} className="btn-secondary flex-1" onClick={() => void pick(false)}>Choose file</button><button type="button" disabled={busy} className="btn-secondary flex-1" onClick={() => void pick(true)}>Choose folder</button></div>
    {selection && <p className="break-all">{selection.name}{selection.size !== null && !selection.directory ? ` · ${size(selection.size)}` : ""}</p>}
    <label className="flex flex-col gap-1">Remote destination folder<input className="input" required disabled={busy} value={destination} onChange={e => setDestination(e.target.value)} autoCapitalize="off" autoCorrect="off" spellCheck={false} /></label>
    {!profile.hasCredentials && (profile.authType === "password" ? <label className="flex flex-col gap-1">Password<input type="password" autoComplete="off" className="input" value={password} onChange={e => setPassword(e.target.value)} /></label> : <><label className="flex flex-col gap-1">Private key<textarea required className="input h-24 font-mono" value={privateKey} onChange={e => setPrivateKey(e.target.value)} autoCapitalize="off" autoCorrect="off" spellCheck={false} /></label><label className="flex flex-col gap-1">Passphrase<input className="input" type="password" autoComplete="off" value={passphrase} onChange={e => setPassphrase(e.target.value)} /></label></>)}
    {error && <p role="alert" className="text-danger">{error}</p>}<button type="submit" disabled={busy || !selection} className="btn-primary disabled:opacity-40">{busy ? "Working…" : "Start background upload"}</button>
  </form></div>;
}
