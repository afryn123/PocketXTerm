import { useState } from "react";
import type { AuthMethod, SavedConnection } from "@/lib/tauri";

export function CredentialsDialog({ saved, onConnect, onCancel }: { saved: SavedConnection; onConnect: (auth: AuthMethod) => void; onCancel: () => void }) {
  const [password, setPassword] = useState("");
  const [privateKey, setPrivateKey] = useState("");
  const [passphrase, setPassphrase] = useState("");
  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center overflow-y-auto bg-black/70 p-4" role="dialog" aria-modal="true" aria-labelledby="saved-login-title">
      <form autoComplete="off" className="flex w-full max-w-sm flex-col gap-3 rounded-xl border border-border bg-surface-2 p-4 text-xs" onSubmit={(e) => {
        e.preventDefault();
        const auth: AuthMethod = saved.authType === "password" ? { type: "password", password } : { type: "privateKey", privateKey, passphrase: passphrase || null };
        setPassword(""); setPrivateKey(""); setPassphrase("");
        onConnect(auth);
      }}>
        <h2 id="saved-login-title" className="truncate text-sm font-semibold">Connect to {saved.name}</h2>
        <p className="text-fg-muted">Credentials were not saved for this session.</p>
        {saved.authType === "password" ? <label className="flex flex-col gap-1">Password<input autoFocus className="input" type="password" autoComplete="off" value={password} onChange={(e) => setPassword(e.target.value)} /></label> : <>
          <label className="flex flex-col gap-1">Private key<textarea autoFocus required className="input h-28 font-mono text-xs" autoCapitalize="off" autoCorrect="off" spellCheck={false} value={privateKey} onChange={(e) => setPrivateKey(e.target.value)} /></label>
          <label className="flex flex-col gap-1">Passphrase<input className="input" type="password" autoComplete="off" value={passphrase} onChange={(e) => setPassphrase(e.target.value)} /></label>
        </>}
        <button type="submit" className="btn-primary">Connect</button>
        <button type="button" className="btn-secondary" onClick={onCancel}>Cancel</button>
      </form>
    </div>
  );
}
