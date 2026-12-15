import { ShieldAlert, ShieldQuestion } from "lucide-react";
import { errorMessage, ssh } from "@/lib/tauri";
import { useSessions, type SessionInfo } from "@/features/sessions/store";

/** Explicit Trust On First Use confirmation, and a hard block on key changes. */
export function HostKeyDialog({ session }: { session: SessionInfo }) {
  const prompt = session.hostKeyPrompt;
  if (!prompt) return null;

  const respond = async (accept: boolean) => {
    const { update } = useSessions.getState();
    update(session.key, { hostKeyPrompt: null });
    if (!session.sessionId) return;
    try {
      await ssh.respondHostKey(session.sessionId, accept);
    } catch (e) {
      update(session.key, { message: errorMessage(e) });
    }
  };

  const endpoint = prompt.port === 22 ? prompt.host : `${prompt.host}:${prompt.port}`;

  return (
    <div className="fixed inset-0 z-50 flex items-end sm:items-center justify-center bg-black/60 p-3" role="dialog" aria-modal="true">
      <div className="w-full max-w-md rounded-xl border border-border bg-surface-2 p-4 shadow-xl">
        {prompt.kind === "unknown" ? (
          <>
            <div className="flex items-center gap-2 text-warning">
              <ShieldQuestion size={20} />
              <h2 className="text-base font-semibold text-fg">Unknown host</h2>
            </div>
            <p className="mt-2 text-sm text-fg-muted">
              The authenticity of <span className="font-mono text-fg">{endpoint}</span> can't be established. Compare the
              fingerprint with one obtained from the server administrator before trusting it.
            </p>
            <Fingerprint label={prompt.key.algorithm} value={prompt.key.fingerprint} />
            <div className="mt-4 flex gap-2">
              <button className="btn-secondary flex-1" onClick={() => void respond(false)}>
                Reject
              </button>
              <button className="btn-primary flex-1" onClick={() => void respond(true)}>
                Trust and connect
              </button>
            </div>
          </>
        ) : (
          <>
            <div className="flex items-center gap-2 text-danger">
              <ShieldAlert size={20} />
              <h2 className="text-base font-semibold text-danger">Host key changed — connection blocked</h2>
            </div>
            <p className="mt-2 text-sm text-fg-muted">
              The key presented by <span className="font-mono text-fg">{endpoint}</span> does not match the trusted key.
              This can mean the server was reinstalled, or that someone is intercepting the connection. PocketXterm does
              not accept changed keys automatically.
            </p>
            <Fingerprint label={`Trusted (${prompt.expected.algorithm})`} value={prompt.expected.fingerprint} />
            <Fingerprint label={`Presented (${prompt.presented.algorithm})`} value={prompt.presented.fingerprint} danger />
            <button className="btn-secondary mt-4 w-full" onClick={() => useSessions.getState().update(session.key, { hostKeyPrompt: null })}>
              Close
            </button>
          </>
        )}
      </div>
    </div>
  );
}

function Fingerprint({ label, value, danger }: { label: string; value: string; danger?: boolean }) {
  return (
    <div className="mt-3 rounded-lg border border-border bg-bg p-2">
      <div className="text-xs text-fg-muted">{label}</div>
      <div className={`mt-1 break-all font-mono text-xs ${danger ? "text-danger" : "text-fg"}`}>{value}</div>
    </div>
  );
}
