import { TransportField } from "./TransportField";
import type { TransportMode } from "@/lib/tauri";
import { useEffect, useRef, useState } from "react";
import { X, Zap } from "lucide-react";
import { clearDraft, loadDraft, saveDraft } from "@/app/uiState";
import { errorMessage, savedConnections, type AuthMethod, type SavedConnection } from "@/lib/tauri";
import { openSession } from "@/features/terminal/services/terminalRegistry";

type AuthType = "password" | "privateKey";

/** Credentials are transient form state; only native code persists them. */
export function QuickConnect({ onConnected, onSaved, onCancel }: { onConnected: () => void; onSaved?: (connection: SavedConnection) => void; onCancel: () => void }) {
  // Non-secret fields survive the app being minimized or the WebView reloading.
  const [draft] = useState(loadDraft);
  const [transport, setTransport] = useState<TransportMode>(draft?.transport ?? "direct");
  const [host, setHost] = useState(draft?.host ?? "");
  const [port, setPort] = useState(draft?.port ?? "22");
  const [username, setUsername] = useState(draft?.username ?? "");
  const [authType, setAuthType] = useState<AuthType>(draft?.authType ?? "password");
  const [password, setPassword] = useState("");
  const [privateKey, setPrivateKey] = useState("");
  const [passphrase, setPassphrase] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [save, setSave] = useState(draft?.save ?? false);
  const [name, setName] = useState(draft?.name ?? "");
  const [rememberCredentials, setRememberCredentials] = useState(draft?.rememberCredentials ?? true);
  const [busy, setBusy] = useState(false);
  const finished = useRef(false);
  const dialogRef = useRef<HTMLDialogElement>(null);

  useEffect(() => {
    const dialog = dialogRef.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);

  useEffect(() => {
    if (!finished.current) saveDraft({ host, port, username, authType, save, name, rememberCredentials, transport });
  }, [host, port, username, authType, save, name, rememberCredentials, transport]);

  const done = () => { finished.current = true; clearDraft(); };
  const cancel = () => { if (!busy) { done(); onCancel(); } };

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (busy) return;
    const saveOnly = (e.nativeEvent as SubmitEvent).submitter?.getAttribute("value") === "save";
    const portNum = Number(port);
    if (!host.trim()) return setError("Enter a hostname or IP address.");
    if (!Number.isInteger(portNum) || portNum < 1 || portNum > 65535) return setError("Port must be 1–65535.");
    if (!username.trim()) return setError("Enter a username.");
    if (authType === "privateKey" && !privateKey.trim()) return setError("Paste a private key.");
    setError(null);

    const auth: AuthMethod =
      authType === "password"
        ? { type: "password", password }
        : { type: "privateKey", privateKey, passphrase: passphrase || null };

    const target = `${username.trim()}@${host.trim()}`;
    const title = portNum === 22 ? target : `${target}:${portNum}`;
    setBusy(true);
    try {
      if (save) {
        const saved = await savedConnections.save({ name: name.trim() || title, host: host.trim(), port: portNum, username: username.trim(), auth, rememberCredentials, transport });
        // Clear secrets as soon as native storage has accepted them.
        setPassword(""); setPassphrase(""); setPrivateKey("");
        done();
        onSaved?.(saved);
        if (saveOnly) return;
        await openSession({ title: saved.name, saved, auth: rememberCredentials ? undefined : auth });
      } else {
        await openSession({ title, params: { host: host.trim(), port: portNum, username: username.trim(), auth, timeoutSecs: 20, keepaliveSecs: 30, transport } });
        setPassword(""); setPassphrase(""); setPrivateKey("");
        done();
      }
      onConnected();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <dialog ref={dialogRef} aria-labelledby="new-session-title" onCancel={(e) => { e.preventDefault(); cancel(); }}
      className="fixed inset-x-0 bottom-auto mx-auto my-0 w-[calc(100%_-_2rem)] max-w-md overflow-y-auto overscroll-contain rounded-xl border border-border bg-surface-2 p-0 text-fg shadow-xl backdrop:bg-black/70"
      style={{ top: "calc(env(safe-area-inset-top) + 1rem)", maxHeight: "calc(var(--app-height, 100dvh) - env(safe-area-inset-top) - 2rem)" }}>
    <form onSubmit={(e) => void submit(e)} className="mx-auto w-full max-w-md p-4" autoComplete="off">
      <fieldset disabled={busy} className="flex min-w-0 flex-col gap-3">
      <div className="flex items-center justify-between gap-2">
        <h2 id="new-session-title" className="flex items-center gap-2 text-sm font-semibold"><Zap size={18} className="text-accent" /> New session</h2>
        <button type="button" aria-label="Close new session" className="flex min-h-9 min-w-9 items-center justify-center rounded-md text-fg-muted active:bg-surface" onClick={cancel}><X size={18} /></button>
      </div>
      <p className="text-xs text-fg-muted">Connect once, or save a session to open it again from your list.</p>

      <div className="flex gap-2">
        <Field label="Host" className="flex-1">
          <input className="input" value={host} onChange={(e) => setHost(e.target.value)} placeholder="server.example.com" autoFocus autoCapitalize="off" autoCorrect="off" spellCheck={false} inputMode="url" />
        </Field>
        <Field label="Port" className="w-20">
          <input className="input" disabled={transport === "cloudflareAccess"} value={port} onChange={(e) => setPort(e.target.value)} inputMode="numeric" />
        </Field>
      </div>
      <TransportField value={transport} onChange={mode => { setTransport(mode); if (mode === "cloudflareAccess") setPort("22"); }} />
      <Field label="Username">
        <input className="input" value={username} onChange={(e) => setUsername(e.target.value)} placeholder="root" autoCapitalize="off" autoCorrect="off" spellCheck={false} />
      </Field>

      <div className="grid grid-cols-2 gap-1 rounded-lg bg-surface p-1" role="radiogroup" aria-label="Authentication">
        {(["password", "privateKey"] as const).map((t) => (
          <button
            key={t}
            type="button"
            role="radio"
            aria-checked={authType === t}
            onClick={() => setAuthType(t)}
            className={`rounded-md py-1.5 text-sm ${authType === t ? "bg-bg text-fg" : "text-fg-muted"}`}
          >
            {t === "password" ? "Password" : "Private key"}
          </button>
        ))}
      </div>

      {authType === "password" ? (
        <Field label="Password">
          <input className="input" type="password" value={password} onChange={(e) => setPassword(e.target.value)} autoComplete="off" />
        </Field>
      ) : (
        <>
          <Field label="Private key (OpenSSH, PEM or PuTTY)">
            <textarea
              className="input h-28 font-mono text-xs"
              value={privateKey}
              onChange={(e) => setPrivateKey(e.target.value)}
              placeholder="-----BEGIN OPENSSH PRIVATE KEY-----"
              spellCheck={false}
              autoCapitalize="off"
              autoCorrect="off"
            />
          </Field>
          <Field label="Passphrase (if encrypted)">
            <input className="input" type="password" value={passphrase} onChange={(e) => setPassphrase(e.target.value)} autoComplete="off" />
          </Field>
        </>
      )}

      <div className="rounded-lg border border-border bg-surface-2 p-3 text-xs">
        <label className="flex min-h-8 items-center gap-2">
          <input type="checkbox" checked={save} onChange={(e) => setSave(e.target.checked)} className="accent-accent" />
          Save this session
        </label>
        {save && (
          <div className="mt-2 flex flex-col gap-2">
            <Field label="Session name">
              <input className="input" value={name} maxLength={80} onChange={(e) => setName(e.target.value)} placeholder="e.g. Production server" />
            </Field>
            <label className="flex min-h-8 items-center gap-2">
              <input type="checkbox" checked={rememberCredentials} onChange={(e) => setRememberCredentials(e.target.checked)} className="accent-accent" />
              Remember credentials on this device
            </label>
            <p className="text-[11px] leading-relaxed text-fg-muted">
              {rememberCredentials ? "Credentials are encrypted with this device's security service for one-tap connections." : "Only the connection details are saved. You will enter credentials when connecting."}
            </p>
          </div>
        )}
      </div>
      {error && <p role="alert" className="text-xs text-danger">{error}</p>}
      <button type="submit" className="btn-primary mt-1">
        {busy ? "Please wait…" : save ? "Save & connect" : "Connect"}
      </button>
      {save && <button type="submit" value="save" className="btn-secondary">Save without connecting</button>}
      <button type="button" className="btn-secondary" onClick={cancel}>Cancel</button>
      </fieldset>
    </form>
    </dialog>
  );
}

function Field({ label, className, children }: { label: string; className?: string; children: React.ReactNode }) {
  return (
    <label className={`flex flex-col gap-1 text-xs text-fg-muted ${className ?? ""}`}>
      {label}
      {children}
    </label>
  );
}
