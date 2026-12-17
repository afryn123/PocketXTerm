import { useEffect, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { errorMessage } from "@/lib/tauri";

interface AuthStatus { host: string; loginRequired: boolean; busy: boolean; authenticated: boolean; expiresAt: number | null; message: string | null }
export function CloudflareAuthPanel() {
  const [rows, setRows] = useState<AuthStatus[]>([]);
  const [remember, setRemember] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [starting, setStarting] = useState<string | null>(null);
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false; let timer = 0;
    const poll = async () => {
      if (!document.hidden) try { const rows = await invoke<AuthStatus[]>("cloudflare_status"); if (!disposed) setRows(rows); } catch { /* The initiating operation reports native errors. */ }
      if (!disposed) timer = window.setTimeout(() => void poll(), 600);
    };
    void poll(); return () => { disposed = true; clearTimeout(timer); };
  }, []);
  const signIn = async (host: string) => {
    setError(null); setStarting(host);
    try { await invoke("cloudflare_login", { host, remember }); }
    catch (e) { setError(errorMessage(e)); }
    finally { setStarting(null); }
  };
  const pending = rows.filter(row => row.loginRequired || row.busy);
  if (!pending.length) return null;
  return <section className="max-h-48 shrink-0 overflow-y-auto overscroll-contain border-b border-border bg-surface-2 px-3 py-2 text-xs" aria-label="Cloudflare sign-in">
    {pending.map(row => <div key={row.host} className="flex flex-col gap-1">
      <p className="break-all font-medium">Cloudflare: {row.host}</p>
      <p className="text-fg-muted">{row.busy || starting === row.host ? "Complete sign-in in your browser, then return here." : "Sign in to open this tunnel. Waiting terminal sessions continue after authentication."}</p>
      <label className="flex min-h-8 items-center gap-2"><input type="checkbox" className="accent-accent" checked={remember} onChange={e => setRemember(e.target.checked)} /> Remember Access login securely on this device</label>
      {(row.message || error) && <p className="text-danger" role="alert">{row.message || error}</p>}
      <div className="flex gap-2"><button className="btn-primary min-h-9" disabled={row.busy || starting === row.host} onClick={() => void signIn(row.host)}>Sign in with browser</button><button className="btn-secondary min-h-9" onClick={() => void invoke("cloudflare_cancel_login", { host: row.host }).catch(e => setError(errorMessage(e)))}>Cancel</button></div>
    </div>)}
  </section>;
}
