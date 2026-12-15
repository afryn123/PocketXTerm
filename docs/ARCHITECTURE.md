# Architecture

PocketXterm is a Tauri 2 app: a Rust core that owns every network connection
and secret, and a React WebView that renders UI. There is no backend server.

```
┌──────────────── WebView (React + xterm.js) ────────────────┐
│ QuickConnect ── openSession() ── terminalRegistry          │
│                                   │  xterm.js per session  │
│  invoke(ssh_write/resize/ack) ────┤  (kept outside React)  │
│  Channel<SessionEvent>  ◄─────────┤                        │
│  Channel<ArrayBuffer>   ◄─────────┘                        │
└──────────────────────────┬─────────────────────────────────┘
                           │ Tauri IPC
┌──────────────────────────▼──────── Rust ───────────────────┐
│ commands/ssh.rs   validate + route                         │
│ sessions/         SessionManager: id → {input tx, flow,    │
│                   host-key prompt}; one task per session   │
│ ssh/client.rs     russh Handler, host key check, auth      │
│ ssh/host_key.rs   TOFU decision logic + trust store        │
│ ssh/terminal.rs   PTY shell pump, ordered input, flow ctl  │
└────────────────────────────────────────────────────────────┘
```

## Session lifecycle

1. `ssh_connect` validates parameters, registers a session and spawns its task,
   returning the id immediately. The UI keys sessions by a local id because
   channel events can arrive before the invoke resolves.
2. The task connects (`Connecting`). In `check_server_key` the presented key is
   compared with the trust store:
   - trusted → continue;
   - unknown → `AwaitingHostVerification`; a `hostKeyUnknown` event shows the
     fingerprint; the task waits (max 180 s) on a one-shot answered by
     `ssh_host_key_respond`. No answer means reject;
   - mismatch → `hostKeyMismatch` event and the connection is refused. There is
     no "accept anyway" path.
3. `AwaitingAuthentication`: password (with keyboard-interactive fallback that
   answers only a single hidden prompt) or private key. Invalid credentials end
   the session; there is no automatic retry.
4. A PTY (`xterm-256color`, current cols/rows) and an interactive shell are
   requested (`Connected`).
5. The pump runs until the remote closes (`Closed` + `exit`) or the user
   disconnects. Errors end in `Failed` with a sanitized message.

## Terminal data path

- **Output**: SSH data is coalesced (≤64 KiB) and sent as raw bytes over a
  `Channel<InvokeResponseBody::Raw>`; JS receives an `ArrayBuffer` and writes
  it to xterm.js without decoding (xterm handles UTF-8 split across chunks).
- **Flow control**: Rust counts bytes sent but not yet acknowledged. The
  frontend acknowledges after xterm's write callback (batched every 64 KiB or
  16 ms). Above 1 MiB unacknowledged, Rust stops reading the SSH channel;
  russh's bounded channel then applies TCP backpressure. Memory is bounded even
  if the WebView stalls.
- **Input**: keystrokes, resizes and close requests share one bounded queue
  consumed by the session task, so they cannot be reordered. The frontend also
  serializes its `invoke` calls per session. Input has priority over output in
  the task's `select!`, so Ctrl+C gets through during heavy output.
- **TAB** sends byte 0x09; completion is done by the remote shell.
- **Untrusted output**: xterm.js renders to canvas/DOM text, never HTML.
  OSC 52 clipboard writes are not enabled (no clipboard addon), and no link
  handler is registered yet. Local status messages strip control characters
  before being written into the terminal.

## Security notes (current state)

- Secrets are only in the connect request; `Debug` for `AuthMethod` redacts
  them and nothing logs request bodies. Quick Connect clears its form state.
- The capability file grants only `core:default`; no shell/fs/http plugins are
  exposed to the WebView. CSP restricts scripts to the app bundle.
- `freezePrototype` remains disabled (Tauri's default): xterm.js assigns an own
  `toString` property during module initialization, which throws when the
  inherited `Object.prototype.toString` is frozen and prevents the UI loading.
- **Phase 0 limitation**: the host key trust store is in memory, so trusted
  keys are forgotten when the app restarts (you are asked again, never
  silently trusted). Phase 1 moves it to SQLite.
