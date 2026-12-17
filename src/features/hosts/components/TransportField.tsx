import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { errorMessage, type TransportMode } from "@/lib/tauri";

export function TransportField({ value, onChange }: { value: TransportMode; onChange: (value: TransportMode) => void }) {
  const [error, setError] = useState<string | null>(null);
  return <div className="flex flex-col gap-1 text-xs text-fg-muted">
    <label className="flex flex-col gap-1">Connection route
      <select className="input" value={value} onChange={e => { setError(null); onChange(e.target.value as TransportMode); }}>
        <option value="direct">Direct SSH</option><option value="warp">WARP / Private network</option><option value="cloudflareAccess">Cloudflare Tunnel / Access</option>
      </select>
    </label>
    {value === "warp" && <><p>Activate Cloudflare One Client for your organization. Private routes and DNS must allow this server.</p><button type="button" className="btn-secondary" onClick={() => void invoke("cloudflare_open_warp").catch(e => setError(errorMessage(e)))}>Open Cloudflare / VPN settings</button></>}
    {value === "cloudflareAccess" && <p>Enter the public tunnel hostname. Sign-in opens your browser when Cloudflare Access requires it. The SSH origin port is configured in Cloudflare.</p>}
    {error && <p role="alert" className="text-danger">{error}</p>}
  </div>;
}
