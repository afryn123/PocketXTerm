# PocketXterm

**Your servers, in your pocket.** A local-first SSH, SFTP and DevOps client for
Android, built with Tauri 2, Rust and React.

No account, no backend, no telemetry: connections go straight from the device
to your servers.

## Status

The project follows a phased roadmap. **Phase 0 (technical proof of concept)**
is in progress; see [docs/STATUS.md](docs/STATUS.md) for what is implemented,
what has been verified, and what has not.

Working in Phase 0:

- Quick connect (password or pasted private key, encrypted keys supported)
- Host key verification with explicit Trust On First Use and a hard block on
  changed keys
- Real remote PTY with an interactive shell in xterm.js (vim, htop, tmux…)
- Mobile key toolbar: ESC, TAB (native shell completion), CTRL/ALT/SHIFT,
  arrows, HOME/END, PGUP/PGDN, INS/DEL, Ctrl shortcuts and shell symbols
- Multiple concurrent sessions with tabs, status and duration
- Saved sessions with one-tap reconnect, encrypted SQLite records and device-bound
  credential protection (Android Keystore; Windows DPAPI for development)
- Terminal resizing, bounded output buffering with backpressure

## Install the beta (Android)

Download the APKs from the **Assets** section of the latest release:
**[github.com/afryn123/PocketXTerm/releases/latest](https://github.com/afryn123/PocketXTerm/releases/latest)**

| APK | What it is | Required? |
|---|---|---|
| `PocketXterm-<version>-arm64.apk` | The app: SSH, SFTP, saved sessions, uploads | Yes |
| `PocketXterm-LocalShell-<version>.apk` | Companion that runs the local terminal | Only for the local terminal |

Requires an **arm64** Android phone (almost every phone since ~2017),
Android 7.0 or newer.

**Option A — on the phone**

1. Open the release page on the phone and download the APK(s), or download
   them on a computer and copy them to the phone.
2. Open each file from the browser's downloads or a file manager.
3. If asked, allow *Install unknown apps* for that file manager, then tap
   **Install**.
4. Open **PocketXterm** from the launcher. The Local Shell companion has no
   icon of its own; it is used from inside PocketXterm.

**Option B — from a computer with adb** (USB debugging enabled)

```powershell
# in the folder where you downloaded the release assets
adb install -r PocketXterm-<version>-arm64.apk
adb install -r PocketXterm-LocalShell-<version>.apk   # optional
```

`-r` updates an existing installation and keeps its data.

**Good to know**

- Always install the two APKs from the **same release**. The app only talks
  to a companion signed with the same certificate; otherwise the local
  terminal shows *"Local shell unavailable. Install the matching Local Shell
  companion APK."*
- Without the companion everything except the local terminal works.
- If Android reports a signature conflict while updating, do **not** uninstall
  to work around it: uninstalling deletes saved sessions and credentials.
  Install a build signed with the same key instead.
- Beta builds are signed with a development key and are not Play Store
  releases.

**Uninstall**: remove *PocketXterm* like any app; remove the companion from
Settings → Apps → *PocketXTerm Local Shell*, or with
`adb uninstall com.pocketxterm.app` / `adb uninstall com.pocketxterm.local`.
This permanently deletes each app's private data (see the end of this file).

## Stack

Tauri 2 · Rust (Tokio, russh) · React 19 · TypeScript · Vite · Tailwind CSS 4 ·
Zustand · xterm.js 6

## Quick start

See [docs/SETUP-WINDOWS.md](docs/SETUP-WINDOWS.md) for the full toolchain.

```powershell
npm install
npx tauri android dev            # run on a USB-connected phone
npx tauri android build --apk    # build an APK
```

Checks:

```powershell
npm run build
npm test
cd src-tauri; cargo fmt --check; cargo clippy --all-targets; cargo test
```

## Terminal toolbar and icons

The terminal toolbar uses two fixed rows; the header's `…` button opens extra
keys and shell symbols. The letter keyboard is provided by Android.

To regenerate launcher icons from `src-tauri/app-icon.svg`, run `npm run icons`.
This also updates the resources of an already initialized Android project.

Saved connections appear under **User sessions**. Enable **Save this session**
in Quick Connect, give it a name and choose whether to remember credentials.
Saved credentials never appear in list responses; without remembered credentials,
tapping a session asks for them again. Android uninstall removes saved data, and
backups/transfers are disabled. See the architecture security notes for the
protection boundaries.

## Documentation

- [Windows 11 setup](docs/SETUP-WINDOWS.md)
- [Architecture](docs/ARCHITECTURE.md)
- [Status, tests and known limitations](docs/STATUS.md)

## Selecting terminal text on Android

Tap **←** or **→** for one step. Hold either arrow to repeat after 360 ms.
Release or slide off the key to stop.

Press and hold a word in an SSH or local terminal, then drag either blue handle
to adjust the selection. Drag to the top or bottom of the screen to reach more
scrollback. Tap **Copy**, **Select all**, or **Paste**. Tap × or swipe the
terminal to leave selection mode. A long press on a blank cell also opens Paste.

Copy puts plain text on the system clipboard and marks it as sensitive on Android.
The selection menu reads text only when you tap Paste. It asks before pasting
line breaks or tabs, blocks other control characters, and limits each operation
to 256 KiB of UTF-8 text. Select a smaller range for longer output.

## Local terminal and background uploads

**Local terminal** opens `/system/bin/sh` with a real PTY on Android. Install the
matching `PocketXTerm Local Shell` companion APK first. The companion has its own
Android UID and private HOME, so shell commands cannot read the main app's SSH
vault or use its Keystore key. This is a basic Android shell; Termux package
management and a Linux distribution are not included.

The companion bundles **nano**, **ssh**, **scp** and **ssh-keygen** (arm64),
cross-compiled from upstream sources by
[`scripts/local-tools`](scripts/local-tools/README.md). Keys and
`known_hosts` live in the companion's private `~/.ssh`, separate from the main
app's encrypted vault. Type `pxhelp` in the local terminal for a summary.

While sessions run, an ongoing notification opens the app or **Stop all** closes
sessions, cancels transfers and exits after cleanup. Android or OEM battery
policies can still stop the process; a force-stop cannot preserve a live shell.

For uploads, use the upload button next to a saved session. Connect to that server
once to verify its host key, choose a file/folder, enter an existing remote folder,
and start. SFTP uses a separate connection, so transfer cancellation does not
close the interactive terminal. The fixed transfer strip and Android notifications
show progress and offer Cancel. Folder totals remain unknown during enumeration.

### Local file/folder permissions

Android's Storage Access Framework picker grants read access only to the chosen
file or folder tree. The app requests no broad storage or write permission.
Selected URIs stay native; file contents are streamed without copying a whole
file into memory or passing it through JavaScript. The grant is released after
completion/cancellation or composer dismissal. Startup revokes grants left by a
previous process crash. Android 13+ also asks for notification permission.

Files selected for upload remain yours and are never deleted locally. The vault,
transfer ledger, cache and local shell HOME use each package's private storage.
To remove the whole installation and its private data, uninstall **both**
PocketXterm and PocketXTerm Local Shell; uninstalling the main APK does not
uninstall the separate companion package. Copies already uploaded to a server
remain there.


## Cloudflare SSH routes

Choose **Connection route** when creating/editing a saved session:

- **Direct SSH** uses the normal server address and SSH port.
- **WARP / Private network** requires the official Cloudflare One Agent enrolled
  in your organization, with private DNS/routing/Gateway policy configured. On
  Android the app requires an active VPN network before opening the connection.
  Use **Open Cloudflare / VPN settings** to activate the client. A VPN indicator
  alone does not prove organization enrollment or correct routing.
- **Cloudflare Tunnel / Access** takes a public hostname such as
  `ssh.example.com` (without scheme/path). It opens a verified WSS transport
  directly inside the app; no user-run cloudflared command is required. Public
  tunnels without Access login work too. When Access requires authentication,
  use the sign-in panel to open your browser, then return to the app. Existing
  waiting terminal connections continue after successful sign-in. SSH host-key
  verification and server password/private key authentication still apply.

Expired/rejected Access login requests another sign-in; policy denial is reported
without endless browser retries. Optional remembered Access tokens are encrypted
natively and never returned to the WebView. **Forget Access login** is available
when editing a Cloudflare profile and closes that host's tunnels. This does not
log the user out of their browser/identity provider.

SFTP follows the same saved route with a separate connection. If a background
upload needs login, it releases its source access, reports **needsLogin** and
notifies the user. Sign in, then select the source again to retry. Completed files
are retained; terminal commands and uploads are not replayed automatically.
Changing a saved route requires re-entering or forgetting remembered SSH
credentials so that an edit cannot silently redirect them to another route.
