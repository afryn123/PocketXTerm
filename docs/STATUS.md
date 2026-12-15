# Status and verification

Last checked: 15 December 2026.

## Implemented

- SSH password/private-key authentication, interactive PTY, multiple terminal
  sessions, resize and bounded output flow control.
- Two fixed rows of mobile terminal keys, with extra keys under the header menu.
- A **User sessions** list with named saved connections, last-opened timestamps,
  one-tap reconnect and confirmed deletion. Saving credentials is optional.
- SQLite records protected by Android Keystore AES-256-GCM, or Windows DPAPI
  for desktop development. Metadata and credentials are encrypted separately;
  list responses never contain credentials. There is no plaintext fallback.
- Persistent encrypted host-key trust. Changed keys and conflicting concurrent
  trust decisions are rejected.
- Android private/no-backup storage, disabled cloud backup/device transfer and
  form autofill. No session database or key file is written to shared storage.
- Terminal font reduced to 10 pixels; toolbar labels limited to 10–12 pixels,
  while retaining 44-pixel touch targets.
- Android applies status/navigation/keyboard insets to the native WebView
  container. The page cannot scroll; only terminal output and connection forms
  scroll inside their own areas. Native WebView zoom controls are disabled.
- One-finger terminal scrolling is handled explicitly for xterm 6.0's virtual
  viewport, with frame-batched public buffer scrolling and bounded, decaying momentum in
  normal scrollback. Unchanged viewport dimensions no longer trigger a refit.

## Verified

- `npm run build` and all 13 Vitest key-sequence tests passed.
- All 20 Rust tests passed on Windows, including 8 storage/security cases using
  real DPAPI: encryption at rest, metadata-only summaries, optional credentials,
  corruption and ciphertext swapping, persistence, deletion, query binding and
  host-key persistence/change rejection.
- `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings` passed.
- Android arm64 debug APK built and installed on a physical Realme RMX2151,
  Android 12 / API 31.
- All 3 Android instrumentation tests passed on that device. They exercised
  actual Keystore encryption/decryption, random IVs, tamper/context rejection,
  WebView access rejection, private storage and disabled backups. The integration
  test saved a dummy profile via native IPC, checked its encrypted SQLite fields,
  listed metadata, attempted WebView decryption of that valid dummy ciphertext
  (rejected), opened a session by ID without sending credentials again, checked
  history and deleted the profile. Its target was local port 1; it did not
  authenticate to a real SSH server.
- Runtime directory/file permissions were `0700` / `0600`. The database folder
  contained only `connections.sqlite3`, with no persistent WAL or key file.
- Dummy credential markers were absent from retained device logs. The storage
  test package was removed after those checks. Later layout testing reinstalled
  it; remove `com.pocketxterm.app.test` after USB reconnects. The main app and
  saved data must be preserved.
- APK inspection confirmed disabled backups, the native storage plugin, and
  absence of the instrumentation-only JavaScript bridge in the main app.
- Saved-session UI was checked at a 360-pixel viewport with a simulated backend.
- The native keyboard layout and 10-pixel font built successfully and were
  installed without clearing app data. A physical-device regression run opened
  the docked IME and confirmed fixed toolbar bounds and zero page scroll. Its
  history-movement assertion failed, exposing the touch-scroll issue.
- The final gesture handler passed the local Chromium regression: finger down
  moved real xterm history from row 281 to 261, and finger up returned to 281.
  Taps did not scroll; alternate-screen swipes sent the expected Up/Down keys.
  This test uses synthetic touches and deterministic animation-frame scheduling;
  it does not measure physical-device scroll performance.
- The full Android keyboard/history test has not yet passed with the final
  gesture revision. USB disconnected during the fix; the user requested the
  APK first. The final APK still needs installation and a physical-device retest.

The debug APK is for testing. Production distribution still requires a signed
release build; see [RELEASE.md](RELEASE.md).

## Repeating Android tests

First build/install the main debug APK for arm64. Then, from
`src-tauri/gen/android`, with the Java/Android toolchain configured:

```powershell
.\gradlew.bat :app:assembleArm64DebugAndroidTest -x :app:rustBuildArm64Debug
adb install -r app/build/outputs/apk/androidTest/arm64/debug/app-arm64-debug-androidTest.apk
adb shell am instrument -w -e waitForActivitiesToComplete false -e class com.pocketxterm.app.SecureStorageInstrumentedTest com.pocketxterm.app.test/androidx.test.runner.AndroidJUnitRunner
adb uninstall com.pocketxterm.app.test
```

The runner argument prevents AndroidX from finishing Tauri's last Activity
before it reports the results. Tests remove their dummy saved profile and do
not delete an existing Keystore key or real user profile.

For keyboard/history regression, run class
`com.pocketxterm.app.TerminalLayoutInstrumentedTest` with the device unlocked.
It feeds 300 dummy lines through the actual xterm output channel, checks both
swipe directions, keyboard bounds, font size and fixed toolbar/document bounds.
It does not save a profile or connect to a remote SSH server.

For local browser direction checks, run `npm run test:touch-scroll`. Chrome or
Edge must be installed, or provide its executable path in `CHROME_PATH`. The
test creates and removes an isolated temporary browser profile.

## Remaining limits

- Normal Android uninstall cleanup relies on app-private storage and Android's
  app/Keystore lifecycle. The main app was not uninstalled during testing, to
  preserve user data. Reinstall starts empty; backup/transfer is disabled.
- Encryption does not protect an already compromised/rooted device or an attacker
  controlling an unlocked app. Temporary plaintext copies are necessary during
  input and authentication; managed/IPC copies cannot be guaranteed immediate
  memory erasure. This work is not an independent penetration test.
- Windows uninstall cleanup is separate from the Android cleanup guarantee.
  Saved storage is not yet implemented for iOS/Linux/macOS.
- SFTP, automatic reconnect and biometrics/app locking are not implemented.
- Android build succeeds with current Gradle/AGP deprecation warnings. Gradle 10
  requires updating the generated Tauri Gradle integration.
- Keep the Android project configuration under version control: the native
  source directory, manifest backup policy and ProGuard rule are required.
