# Status and verification

Last checked: 16 December 2026.

## Implemented

- Saved SSH sessions, one-tap native reconnect, password/private-key authentication,
  real remote PTYs and strict persistent host-key verification.
- Encrypted SQLite records using Android Keystore AES-256-GCM; Windows development
  uses DPAPI. There is no WebView API to retrieve saved credentials or decrypt
  vault records. Backups and device transfer are disabled.
- Two fixed rows of terminal keys above the IME, 10-pixel terminal font, bounded
  history and corrected two-way touch scrolling.
- Basic Android local shell with a real PTY, isolated in a signature-protected
  companion package with a different UID and private HOME. Full Termux package
  management is not included. Install both matching APKs.
- Native ownership of sessions across UI backgrounding/recreation; ongoing Android
  notification with Open and Stop all. Notification permission is requested on
  Android 13+ when starting work.
- Background SFTP uploads to saved profiles, using independent SSH connections,
  fixed UI status/progress, notification progress/cancellation, queue limits,
  timeouts and cleanup of UUID temporary files. Existing files are kept.
- Encrypted transfer history, interrupted-job recovery and explicit cleanup of a
  retained remote partial. Source URIs and credentials are not saved in the ledger.

## Local file/folder permission check

The app uses Android's Storage Access Framework. Choose file/folder opens the
system picker and requests READ plus PERSISTABLE access to the selected content.
It requests no WRITE, READ_EXTERNAL_STORAGE or MANAGE_EXTERNAL_STORAGE permission.
Grants are released after completion/cancellation/dismissal; startup releases
orphaned persisted grants left by a previous process crash. Original local files
are never removed by upload cancellation or app uninstall.

Both permission tests passed on the physical phone: file/tree picker intents and
cancel results; no broad storage permission; exclusive native source ownership;
UI release cannot revoke a claimed source; read descriptor ownership and closure.
The picker test intercepts/cancels the real Android intents. File streaming tests
use an in-process dummy document provider; arbitrary third-party/cloud providers
have not all been tested.

## Verified on the final debug APK

- `npm run build`, 13 Vitest key-sequence tests, `cargo fmt --check`,
  `cargo clippy --all-targets -- -D warnings`, and all 22 Windows Rust tests passed.
- Chromium touch regression passed: actual xterm history 281 -> 261 -> 281;
  taps do not scroll and alternate-screen input uses the expected arrow keys.
- Main arm64 debug APK built and updated in place on a Realme RMX2151,
  Android 12 / API 31, without uninstalling or clearing the main app's data.
- All three Keystore/storage instrumentation tests passed: encryption/decryption,
  random IVs, tamper/context rejection, WebView crypto rejection, private/no-backup
  storage, encrypted SQLite metadata/credentials, native reconnect by ID and
  deletion of the test's own dummy profile.
- Physical keyboard/scroll regression passed. Toolbar bottom stayed at 465 CSS
  pixels across swipes; history moved 272 -> 223 -> 271, font was 10 pixels and
  native/document page scroll stayed zero. Native and Chromium viewport settling
  are awaited before measuring the toolbar.
- Two local lifecycle tests passed: different UID, denial of main private storage,
  real PTY, background execution/notification and Activity recreation. Repeated
  open/close checks bounded main-process descriptor and Java/native heap growth.
- Companion isolation test passed: its Keystore namespace could not access the
  main vault key, the main database was unreadable, and descriptors returned to
  the allowed baseline after 50 PTY open/terminate cycles.
- SFTP integration passed against a loopback-only disposable server with dummy
  credentials. A three-file nested folder (1.5 MiB) completed while the UI was
  backgrounded. Cancellation used the actual Android notification PendingIntent;
  the interactive SSH session remained active and the partial was removed.
- A document pipe that never emitted data was cancelled three times, each
  finalized within five seconds. A subsequent 64 KiB upload succeeded, verifying
  that both native read-worker slots were not exhausted by abandoned reads.
- Uploaded dummy data was checked byte-for-byte on the fixture server. No partial,
  cancelled final file or stalled-pipe final file remained.
- Retained device logs contained none of the three dummy credential markers.
  Main APK inspection found no instrumentation JavaScript bridge, dummy provider
  or dummy password. These checks are not an independent penetration test.

## Repeating Android tests

Configure Java/Android/NDK as described in SETUP-WINDOWS.md. Build/install the main
and companion debug APKs, then from `src-tauri/gen/android`:

```powershell
.\gradlew.bat :app:assembleArm64DebugAndroidTest -x :app:rustBuildArm64Debug
.\gradlew.bat :local-shell:assembleDebugAndroidTest
adb install -r app/build/outputs/apk/androidTest/arm64/debug/app-arm64-debug-androidTest.apk
adb install -r local-shell/build/outputs/apk/androidTest/debug/local-shell-debug-androidTest.apk
adb shell am instrument -w -e waitForActivitiesToComplete false -e class com.pocketxterm.app.SecureStorageInstrumentedTest com.pocketxterm.app.test/androidx.test.runner.AndroidJUnitRunner
```

Run other classes individually with a cold main process between classes:
`FilePermissionInstrumentedTest`, `BackgroundInstrumentedTest`, and
`TerminalLayoutInstrumentedTest` (device unlocked). Use the same runner argument
so AndroidX does not finish Tauri's last Activity before reporting the results.
Companion class `com.pocketxterm.local.IsolationInstrumentedTest` uses runner
`com.pocketxterm.local.test/androidx.test.runner.AndroidJUnitRunner`.

`TransferInstrumentedTest` requires `tests/sftp_server.py` on localhost:22222,
Paramiko installed in a disposable host tools directory, `adb reverse tcp:22222
tcp:22222`, and `-e fingerprint <fingerprint from host-key.json>`. It authenticates
only to that dummy endpoint. It removes its own profiles/jobs/files. Remove the
test's localhost host-key entry only after verifying its fixture fingerprint;
never replace a real host's trusted key to make a test pass. Remove the reverse
mapping, fixture data, server and test packages when finished. Browser-only
regression is `npm run test:touch-scroll`.

## Limits and distribution

- The installed APKs are debug builds. Production requires signed release builds
  for both packages using the same certificate; see RELEASE.md. Release/R8 and
  Android 14+ UIDT execution were not tested on the Android 12 phone.
- The OS/OEM can stop background work. A force-stop or process death interrupts
  live sessions/transfers; there is no automatic credential retry or upload resume.
  Remote partial cleanup may require network recovery and a manual cleanup action.
- Provider operations have cancellation/timeouts and bounded workers, but a
  malicious provider blocked inside uninterruptible kernel IO cannot be guaranteed
  to return. Folder totals are unknown until enumeration/transfer completes.
- Encryption does not protect a rooted/compromised device or someone controlling
  the unlocked app. Temporary managed/IPC credential copies cannot be guaranteed
  immediate erasure. Debug builds are not suitable for production secrets.
- Uninstall **both** main and local-shell packages to remove both private data
  sandboxes. Removing the main APK cannot uninstall a separate companion APK.
  Normal Android cleanup is relied upon; the real main app was not uninstalled
  during testing, to preserve user data. Uploaded remote files remain remote.
- Saved storage for iOS/Linux/macOS, automatic reconnect and app biometrics are
  not implemented. Gradle/AGP integration still emits deprecation warnings.

After verification, both instrumentation packages, the disposable host SFTP
server/dependencies, dummy uploaded files, USB reverse mapping for port 22222 and
the verified dummy localhost trust record were removed. Only the main and local
shell application packages remain installed; the main app was reopened. Existing
user profiles and the existing Keystore key were preserved.

Local PTY input is bounded and reports backpressure. A very large paste can be
partially delivered when the local PTY cannot accept all bytes immediately; use
smaller pastes rather than assuming a failed paste was delivered atomically.
