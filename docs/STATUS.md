# Status

## Phase 0 — Technical proof of concept

### Verified (2026-12-15, Windows 11 host)

| Check | Result |
|---|---|
| `npm run build` (tsc strict + vite) | pass |
| `npm test` (vitest) | 13/13 pass — key sequences, TAB = 0x09, modifiers |
| `cargo fmt --check` | pass |
| `cargo clippy --all-targets` | 0 warnings |
| `cargo test` | 12/12 pass — host key verdicts, trust store, param validation, secret redaction, flow control |
| `tauri android init` | Android project generated (`src-tauri/gen/android`) |
| `tauri android build --debug --apk --target aarch64` | pass — russh (ring backend) cross-compiles for Android |
| Install + launch on a physical phone (adb) | app starts, WebView loads, no crash in logcat |

### Not yet verified — needs manual testing on the phone

Each item below is implemented but has **not** been confirmed on a device
against a real SSH server:

- [ ] Password login and private key login (plain and encrypted)
- [ ] Unknown host key prompt → trust → connect; reject → connection refused
- [ ] Changed host key is blocked (only testable within one app run in Phase 0)
- [ ] Interactive PTY: `vim`, `htop`, `less`, `tmux`
- [ ] TAB completion (`cd /va<TAB>`), repeated TAB, Shift+TAB
- [ ] Ctrl+C during heavy output (`yes`), arrows, Ctrl shortcuts
- [ ] Soft keyboard show/hide resizes the terminal; rotation
- [ ] Multiple sessions and switching between them
- [ ] Large output (`cat` of a big file) stays responsive (flow control)
- [ ] Android Keystore feasibility for credential storage (not started)

Use a dedicated test server, never production. A quick one on any Linux box or
WSL: `sudo apt install openssh-server && sudo systemctl start ssh`.

## Known limitations

- Host key trust store is in memory: trusted keys are forgotten on restart (you
  are asked again; nothing is silently trusted). Moves to SQLite in Phase 1.
- No saved hosts, snippets, settings or credential storage yet (Phase 1/2).
- Keyboard-interactive login only answers a single hidden prompt with the
  password; multi-prompt / 2FA flows fail cleanly instead of guessing.
- No manual reconnect yet; a dropped session must be reopened.
- Clickable links in terminal output are disabled until a confirmed opener is
  added.
- Debug APK is ~180 MB because it includes debug symbols; release builds are
  stripped and much smaller.
- Sessions do not survive Android killing the app in the background (no
  foreground service by design in the MVP).
