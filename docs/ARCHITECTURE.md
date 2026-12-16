# Architecture

PocketXterm is a Tauri 2 app: a Rust core that owns every network connection
and secret, and a React WebView that renders UI. There is no backend server.

```
┌──────────────── WebView (React + xterm.js) ────────────────┐
│ Saved sessions / QuickConnect ── terminalRegistry         │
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
│ storage/         encrypted SQLite + platform protection   │
│ ssh/host_key.rs   persistent TOFU trust store              │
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

## Android terminal layout

- `MainActivity.onWebViewCreate` installs `TerminalLayout`: native content
  padding handles system bars, cutouts and the docked IME. Insets already
  applied by the container are forwarded as zero to prevent double padding.
- The WebView uses `adjustResize`, fixed 100% text zoom and no built-in zoom
  controls. `useAppViewport` follows the visible viewport height; document
  scrolling is disabled. Connection forms keep their own scrolling region.
- The terminal uses a bounded flex layout. Its output area shrinks when the
  keyboard opens; the two-row toolbar stays outside the terminal scrollback.
  A resize observer refits xterm and updates the remote PTY dimensions.
- xterm 6.0's virtual scrollbar lacks touch panning (upstream issue #5489).
  `touchScroll` batches vertical finger movement once per animation frame.
  Normal history uses public `scrollLines` with fractional-row accumulation;
  alternate-screen/mouse protocols use modern pixel wheel events with legacy
  browser delta fields suppressed. Finger up reveals later lines; finger down
  reveals older lines. Only normal scrollback receives decaying
  momentum; interactive programs receive no momentum-generated input. Touch
  handling is detached on tab changes and never attaches to the key toolbar.

## Security notes (current state)

- Quick Connect clears its credential fields after handing a request to native
  code. Saving is explicit; remembering credentials can be unchecked.
- Saved-session lists contain metadata only. There is no command to read stored
  credentials back into the WebView. `saved_connect` takes a profile ID and
  decrypts credentials in native code; the saved target cannot be overridden.
- Profile metadata, credentials, and trusted host keys are encrypted separately
  before entering SQLite. Listing profiles does not decrypt credential records.
  Record IDs and timestamps are readable; this is record-level authenticated
  encryption, not whole-file SQLCipher encryption.
- Android uses AES-256-GCM with fresh random IVs and a non-exportable Android
  Keystore key. Record type and ID are authenticated as associated data. Native
  crypto commands reject calls originating from a WebView, even if invoked via
  the plugin command bridge. Keystore work runs outside the UI thread.
- Windows development builds use DPAPI scoped to the current Windows user with
  record type and ID bound as optional entropy. Other desktop platforms refuse
  saved storage until an OS protector is implemented; there is no plaintext fallback.
- On Android, `connections.sqlite3` lives inside the application's internal
  `noBackupFilesDir/connection-vault`. It is not written to shared storage.
  Cloud backup, device transfer and WebView form autofill are disabled. Normal
  Android uninstall removes the private app data and its Keystore keys; reinstall
  starts with an empty list. No uninstall receiver or background cleanup service
  is needed. Windows app-data cleanup is not covered by this Android guarantee.
- SQLite queries bind parameters. `secure_delete` is enabled, rollback journaling
  avoids a persistent WAL, and automatic vacuum reclaims deleted records.
- Storage errors are generic and never include payloads. Auth debug output is
  redacted; raw key parsing/SSH errors are not propagated. SSH trace logging is
  not enabled by environment variables. Owned Rust credential strings and native
  crypto byte buffers are erased when no longer needed. Managed runtime and IPC
  string copies cannot be guaranteed to be immediately erased from memory.
- One-tap access trusts the current device user. An attacker who controls the
  unlocked app, injects frontend code, roots the device, or compromises the OS
  can still act as that user. Encryption at rest does not eliminate those risks.
- The capability file grants only `core:default`; no shell/fs/http plugins are
  exposed to the WebView. CSP restricts scripts to the app bundle.
- `freezePrototype` remains disabled (Tauri's default): xterm.js assigns an own
  `toString` property during module initialization, which throws when the
  inherited `Object.prototype.toString` is frozen and prevents the UI loading.
- Host keys persist in the encrypted SQLite store. A changed key is still blocked;
  concurrent trust prompts cannot overwrite an already trusted different key.

## Background ownership and local isolation (16 December 2026)

- The native registry owns live SSH connections independently of an Activity.
  UI channels detach on pause, native output history is bounded to 256 KiB per
  session, and a recreated WebView reattaches from this history. Cancellation
  interrupts pending network operations as well as an idle shell. Active native
  SSH sessions are capped at eight; terminal tabs, including closed tabs, at 16.
- Local PTYs run in the signature-protected `com.pocketxterm.local` companion
  service under a separate UID. The Binder service also checks the caller UID
  against the exact main package. The main bridge verifies matching certificates.
  No shared UID, main-app environment, credentials or arbitrary shell RPC runs
  inside the vault process. Process groups, children, descriptors and bounded
  output rings are cleaned when sessions end or the controlling Binder dies.
- An Android foreground service owns interactive sessions and notifications.
  API 34+ transfers use a user-initiated data-transfer JobService; older Android
  versions use the foreground service. Jobs wait for OS ownership before IO.
  No automatic restart or reauthentication occurs after process death.

## File and folder permission boundary

- SAF ACTION_OPEN_DOCUMENT / ACTION_OPEN_DOCUMENT_TREE requests READ and
  PERSISTABLE flags, without WRITE, READ_EXTERNAL_STORAGE or MANAGE_EXTERNAL_STORAGE.
  Grants cover the selection, not the entire device. Normal cleanup releases
  them; a new process revokes orphaned grants because uploads do not auto-resume.
- Kotlin keeps URI/cursor traversal native. A random selection ID is claimed by
  one native owner token; UI dismissal cannot revoke an already claimed upload.
  Cursors have cancellation signals, a maximum depth of 32 and 100,000 entries.
  Detached file descriptors transfer ownership exactly once into Rust File.
- SFTP uploads use independent SSH connections and the same strict saved host-key
  checks. Credentials are loaded from the encrypted vault only when a queue slot
  is available. There are at most eight queued/active jobs and two concurrent
  uploads/read workers. Chunks are 64 KiB; IO has timeouts and cancellation.
  Android source pipes use nonblocking reads and polling so a silent provider
  cannot retain a blocked worker after cancellation.
- Remote directories reject symlink/conflicting entries. Existing files are
  never intentionally replaced. Uploads use an exclusive mode-0600 UUID partial
  file and rename after completion. Completed files remain on cancellation.
  Servers without atomic no-replace rename still control remote filesystem races;
  the SSH server is trusted for remote filesystem semantics.
- Transfer metadata and partial paths are authenticated/encrypted in SQLite,
  without storing credentials or source URIs in the ledger. On restart unfinished
  jobs become interrupted; a retained partial can be cleaned explicitly before
  its saved profile is removed. Recent completed history is bounded to 50.
- Notification PendingIntents are immutable and target nonexported components.
  Notifications omit credentials, hostnames and file paths, and use private
  lock-screen visibility. Production APKs for both packages must share the same
  signing certificate. Uninstall both packages to remove both private sandboxes.

These bounds and tests reduce specific resource and credential risks; they do
not guarantee protection from a rooted/compromised device, a malicious document
provider stuck inside kernel IO, OEM process killing, or undiscovered defects.


## Cloudflare connection routes

Saved profiles now include `transport`: direct, warp or cloudflareAccess. Missing
fields in existing encrypted profiles default to direct. Both SSH and SFTP call
the same native connector before `russh::client::connect_stream`. Changing a
profile route requires replacing or forgetting stored SSH credentials, just like
changing a host/account. Cloudflare host-key trust is namespaced separately from
direct TCP trust and never uses a forwarding localhost address.

On Android the WARP route checks that this app has an active VPN network before
opening TCP. A generic VPN flag cannot prove Cloudflare organization enrollment,
correct Split Tunnels configuration, Gateway policy or private DNS. The official
Cloudflare One Agent manages those settings and credentials; PocketXterm opens
that app (or VPN settings), without embedding a VPN or reading its tokens.
Desktop development relies on OS routing and does not verify WARP enrollment.

The Cloudflare route first attempts a TLS-verified WSS handshake, optionally with
a valid app-scoped Access token. Unprotected published SSH tunnels work without
Access login. Recognized Access authentication responses cause metadata discovery:
RS256 signature/JWKS validation, requested hostname match, bounded metadata age
and a restricted HTTPS `*.cloudflareaccess.com` auth domain. A 403 is treated as
policy denial, not an endless login/retry loop. There is no direct TCP fallback.

Access sign-in follows cloudflared's encrypted CLI transfer protocol, referenced
at upstream commit a7753e7d3d132c5d93987ed7cd021189edfce97f. A fresh native X25519
keypair is generated per attempt. Only a public transfer capability goes to the
external browser URL; the encrypted relay response is opened with NaCl-compatible
XSalsa20-Poly1305 and its returned app JWT is verified for signature, issuer,
audience, expiry and not-before. The broader organization token is discarded.
This is a protocol implementation, not an official Cloudflare mobile SDK.

Only native code handles tokens. Optional persistence uses the existing Keystore/
DPAPI authenticated record encryption under a separate record context. Secrets
are not returned by status IPC, passed to shell commands, written to shared
storage, logged in HTTP dumps, or sent across redirect hosts. TLS verification
cannot be disabled. The ring TLS backend matches the project's Android NDK
requirements and currently provides conventional TLS rather than post-quantum TLS.

Concurrent login is serialized by verified organization/application audience.
Waiting hosts with the same verified scope may share the resulting app token;
JWTs are still bound to each verified destination for storage/use. Native caches
and login coordination maps have a maximum of 16 entries. Logout epochs and vault
write guards prevent late writes restoring a forgotten login. Forgetting a host
also cancels its active WSS streams. Local forget does not revoke the browser's
SSO session or sign the user out of their identity provider.

The WSS adapter implements the native byte stream directly, with bounded frame/
write buffers and cancellation, without a local TCP listener or orphan pump task.
Foreground interactive sessions wait for user sign-in for a bounded period.
Background transfers needing authentication finalize with needsLogin, close their
source grant/socket and display a sign-in notification. The user signs in and
selects the source again; commands/uploads are never replayed automatically.
