import { invoke } from "@tauri-apps/api/core";
import { TransportField } from "./TransportField";
import type { TransportMode } from "@/lib/tauri";
import { useState } from "react";
import { Pencil } from "lucide-react";
import { errorMessage, savedConnections, type AuthMethod, type CredentialChange, type SavedConnection } from "@/lib/tauri";
import { canKeepCredentials } from "../editConnection";

type AuthType = SavedConnection["authType"];
type Mode = "keep" | "replace" | "forget";

/**
 * Edits a saved connection. Saved secrets are never loaded into this form:
 * they can be kept (same server only), replaced, or forgotten.
 */
export function EditConnectionDialog({ saved, onSaved, onCancel }: { saved: SavedConnection; onSaved: (updated: SavedConnection) => void; onCancel: () => void }) {
  const [transport, setTransport] = useState<TransportMode>(saved.transport ?? "direct");
  const [name, setName] = useState(saved.name);
  const [host, setHost] = useState(saved.host);
  const [port, setPort] = useState(String(saved.port));
  const [username, setUsername] = useState(saved.username);
  const [authType, setAuthType] = useState<AuthType>(saved.authType);
  const [mode, setMode] = useState<Mode>(saved.hasCredentials ? "keep" : "forget");
  const [password, setPassword] = useState("");
  const [privateKey, setPrivateKey] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const portNum = Number(port);
  const keepAllowed = canKeepCredentials(saved, { host, port: portNum, username, authType, transport });
  // Changing the server or auth type silently turns "keep" into "enter new".
  const effectiveMode: Mode = mode === "keep" && !keepAllowed ? "replace" : mode;

  const clearSecrets = () => { setPassword(""); setPrivateKey(""); setPassphrase(""); };

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (busy) return;
    if (!name.trim()) return setError("Enter a session name.");
    if (!host.trim()) return setError("Enter a hostname or IP address.");
    if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) return setError("Port must be 1–65535.");
    if (!username.trim()) return setError("Enter a username.");
    let credentials: CredentialChange;
    if (effectiveMode === "replace") {
      if (authType === "privateKey" && !privateKey.trim()) return setError("Paste the private key.");
      const auth: AuthMethod = authType === "password" ? { type: "password", password } : { type: "privateKey", privateKey, passphrase: passphrase || null };
      credentials = { action: "replace", auth };
    } else {
      credentials = { action: effectiveMode };
    }
    setError(null);
    setBusy(true);
    try {
      const updated = await savedConnections.update({ id: saved.id, name: name.trim(), host: host.trim(), port: portNum, username: username.trim(), authType, credentials, transport });
      clearSecrets();
      onSaved(updated);
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="fixed inset-0 z-50 flex items-start justify-center overflow-y-auto bg-black/70 p-4" role="dialog" aria-modal="true" aria-labelledby="edit-connection-title">
      <form autoComplete="off" onSubmit={(e) => void submit(e)} className="w-full max-w-sm rounded-xl border border-border bg-surface-2 p-4 text-xs">
        <fieldset disabled={busy} className="flex min-w-0 flex-col gap-3">
          <h2 id="edit-connection-title" className="flex items-center gap-2 text-sm font-semibold"><Pencil size={15} className="text-accent" /> Edit session</h2>

          <Field label="Session name"><input className="input" value={name} maxLength={80} onChange={(e) => setName(e.target.value)} /></Field>
          <div className="flex gap-2">
            <Field label="Host" className="flex-1"><input className="input" value={host} onChange={(e) => setHost(e.target.value)} autoCapitalize="off" autoCorrect="off" spellCheck={false} inputMode="url" /></Field>
            <Field label="Port" className="w-20"><input className="input" disabled={transport === "cloudflareAccess"} value={port} onChange={(e) => setPort(e.target.value)} inputMode="numeric" /></Field>
          </div>
          <TransportField value={transport} onChange={value => { setTransport(value); if (value === "cloudflareAccess") setPort("22"); }} />
          {transport === "cloudflareAccess" && <button type="button" className="btn-secondary" onClick={() => void invoke("cloudflare_forget", { host: saved.host }).catch(e => setError(errorMessage(e)))}>Forget Access login and close its tunnels</button>}
          <Field label="Username"><input className="input" value={username} onChange={(e) => setUsername(e.target.value)} autoCapitalize="off" autoCorrect="off" spellCheck={false} /></Field>

          <div className="grid grid-cols-2 gap-1 rounded-lg bg-surface p-1" role="radiogroup" aria-label="Authentication">
            {(["password", "privateKey"] as const).map((t) => (
              <button key={t} type="button" role="radio" aria-checked={authType === t} onClick={() => setAuthType(t)} className={`rounded-md py-1.5 text-sm ${authType === t ? "bg-bg text-fg" : "text-fg-muted"}`}>
                {t === "password" ? "Password" : "Private key"}
              </button>
            ))}
          </div>

          <div className="flex flex-col gap-1 rounded-lg border border-border p-3" role="radiogroup" aria-label="Saved credentials">
            {saved.hasCredentials && (
              <Choice checked={effectiveMode === "keep"} disabled={!keepAllowed} onChange={() => setMode("keep")}>Keep saved credentials</Choice>
            )}
            <Choice checked={effectiveMode === "replace"} onChange={() => setMode("replace")}>{saved.hasCredentials ? "Enter new credentials" : "Save credentials"}</Choice>
            <Choice checked={effectiveMode === "forget"} onChange={() => setMode("forget")}>{saved.hasCredentials ? "Forget saved credentials" : "Don't save credentials"}</Choice>
            {saved.hasCredentials && !keepAllowed && (
              <p className="mt-1 text-[11px] leading-relaxed text-warning">
                The route, server, username or login type changed, so the saved credentials can't be reused. Enter them again or forget them.
              </p>
            )}
            {effectiveMode === "forget" && (
              <p className="mt-1 text-[11px] text-fg-muted">You will be asked for credentials each time you connect.</p>
            )}
          </div>

          {effectiveMode === "replace" && (authType === "password" ? (
            <Field label="New password"><input className="input" type="password" autoComplete="off" value={password} onChange={(e) => setPassword(e.target.value)} /></Field>
          ) : (
            <>
              <Field label="Private key (OpenSSH, PEM or PuTTY)"><textarea className="input h-28 font-mono text-xs" value={privateKey} onChange={(e) => setPrivateKey(e.target.value)} placeholder="-----BEGIN OPENSSH PRIVATE KEY-----" spellCheck={false} autoCapitalize="off" autoCorrect="off" /></Field>
              <Field label="Passphrase (if encrypted)"><input className="input" type="password" autoComplete="off" value={passphrase} onChange={(e) => setPassphrase(e.target.value)} /></Field>
            </>
          ))}

          {error && <p role="alert" className="text-danger">{error}</p>}
          <button type="submit" className="btn-primary">{busy ? "Saving…" : "Save changes"}</button>
          <button type="button" className="btn-secondary" onClick={() => { clearSecrets(); onCancel(); }}>Cancel</button>
        </fieldset>
      </form>
    </div>
  );
}

function Field({ label, className, children }: { label: string; className?: string; children: React.ReactNode }) {
  return <label className={`flex flex-col gap-1 text-xs text-fg-muted ${className ?? ""}`}>{label}{children}</label>;
}

function Choice({ checked, disabled, onChange, children }: { checked: boolean; disabled?: boolean; onChange: () => void; children: React.ReactNode }) {
  return (
    <label className={`flex min-h-8 items-center gap-2 ${disabled ? "opacity-40" : ""}`}>
      <input type="radio" className="accent-accent" checked={checked} disabled={disabled} onChange={onChange} />
      {children}
    </label>
  );
}
