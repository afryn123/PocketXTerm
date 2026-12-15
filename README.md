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
