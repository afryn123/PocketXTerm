# Release builds and signing

Unsigned release APKs cannot be installed. Debug builds (`npx tauri android dev`
or `npx tauri android build --debug`) are signed with the Android debug key and
are fine for testing.

## 1. Create an upload keystore (once)

```powershell
keytool -genkey -v -keystore $env:USERPROFILE\keys\pocketxterm-upload.jks `
  -keyalg RSA -keysize 4096 -validity 10000 -alias upload
```

Keep the keystore and its passwords **outside the repository** and back them
up. Losing them means you can no longer publish updates under the same key
(unless using Play App Signing with an upload key reset).

## 2. Point Gradle at it

Create `src-tauri/gen/android/keystore.properties` (already in `.gitignore`):

```properties
storeFile=C:\\Users\\<you>\\keys\\pocketxterm-upload.jks
keyAlias=upload
password=<keystore password>
```

Then in `src-tauri/gen/android/app/build.gradle.kts`, add a signing config that
reads it:

```kotlin
import java.io.FileInputStream
import java.util.Properties

android {
    signingConfigs {
        create("release") {
            val props = Properties()
            val file = rootProject.file("keystore.properties")
            if (file.exists()) {
                props.load(FileInputStream(file))
                keyAlias = props["keyAlias"] as String
                keyPassword = props["password"] as String
                storeFile = file(props["storeFile"] as String)
                storePassword = props["password"] as String
            }
        }
    }
    buildTypes {
        getByName("release") {
            signingConfig = signingConfigs.getByName("release")
        }
    }
}
```

For CI, generate `keystore.properties` from secret variables at build time;
never commit it.

## 3. Build

```powershell
npx tauri android build --apk     # app/build/outputs/apk/universal/release/
npx tauri android build --aab     # app/build/outputs/bundle/universalRelease/
```

Install an APK on a connected device:

```powershell
adb install -r src-tauri\gen\android\app\build\outputs\apk\universal\release\app-universal-release.apk
```

## Checklist

- Version bumped in `src-tauri/tauri.conf.json` (`version`) — Tauri derives
  `versionCode` from it.
- `npm run build`, `npm test`, `cargo fmt --check`, `cargo clippy`,
  `cargo test` all pass.
- Tested on a physical device: connect, TOFU prompt, vim, htop, TAB completion,
  rotation, keyboard show/hide.

## Local shell companion APK

Build the companion too (from `src-tauri/gen/android`):

```powershell
.\gradlew.bat :local-shell:assembleDebug
# output: local-shell/build/outputs/apk/debug/local-shell-debug.apk
```

For production, apply the same release signing configuration shown above to
`local-shell/build.gradle.kts`, then run `:local-shell:assembleRelease`.
The two production APKs **must use the same certificate**; the main app refuses
to bind a differently signed companion. Distribute both release APKs together.
A debug-signed installed package cannot be updated by a different release key.
Do not uninstall a user's current main app to work around that mismatch without
first arranging for their saved data; Android removes its vault and Keystore key.
