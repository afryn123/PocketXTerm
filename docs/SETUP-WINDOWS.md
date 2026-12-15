# Windows 11 development setup

All commands are PowerShell. Versions are the ones this project was set up with
(December 2026); newer patch releases are fine.

| Tool | Version used | Why |
|---|---|---|
| Rust (rustup, cargo) | 1.100 stable | backend |
| Microsoft C++ Build Tools | VS 2022 Build Tools, "Desktop development with C++" | linker for host build scripts (required even for Android builds) |
| Node.js / npm | 24 / 11 | frontend tooling |
| JDK | Temurin 17 | Gradle |
| Android SDK | platform 35, build-tools 34, platform-tools | Android build, `adb` |
| Android NDK | 28.2.13676358 | cross-compiling Rust |
| Tauri CLI | 2.13 (npm `@tauri-apps/cli`) | `tauri android …` |

## 1. Rust

```powershell
winget install --id Rustlang.Rustup
rustup default stable
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android
```

## 2. Microsoft C++ Build Tools

Cargo build scripts and proc-macros always compile for the Windows host, so the
MSVC linker is required even when the target is Android.

```powershell
winget install --id Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

Verify: `cargo new $env:TEMP\hello; cargo run --manifest-path $env:TEMP\hello\Cargo.toml`.

## 3. Node.js and JDK

```powershell
winget install --id OpenJS.NodeJS.LTS
winget install --id EclipseAdoptium.Temurin.17.JDK
```

`JAVA_HOME` must point to the JDK (the Temurin installer can set it):

```powershell
[Environment]::SetEnvironmentVariable('JAVA_HOME', 'C:\Program Files\Eclipse Adoptium\jdk-17.0.21.10002-hotspot', 'User')
```

## 4. Android SDK, NDK, platform tools

Android Studio is not required. With only the command-line tools installed in
`%LOCALAPPDATA%\Android\Sdk\cmdline-tools\latest`:

```powershell
$sdk = "$env:LOCALAPPDATA\Android\Sdk"
& "$sdk\cmdline-tools\latest\bin\sdkmanager.bat" --licenses
& "$sdk\cmdline-tools\latest\bin\sdkmanager.bat" "platform-tools" "platforms;android-35" "build-tools;34.0.0" "ndk;28.2.13676358"

[Environment]::SetEnvironmentVariable('ANDROID_HOME', $sdk, 'User')
[Environment]::SetEnvironmentVariable('NDK_HOME', "$sdk\ndk\28.2.13676358", 'User')
$p = [Environment]::GetEnvironmentVariable('Path', 'User')
[Environment]::SetEnvironmentVariable('Path', "$p;$sdk\platform-tools", 'User')
```

Open a new terminal afterwards so the variables apply. Check with `adb version`.

## 5. Tauri CLI

The project pins the CLI as an npm dev dependency, so `npm install` is enough
and every command below uses `npx tauri`. The Cargo-installed CLI works the
same way if you prefer it (`cargo install tauri-cli --version "^2" --locked`,
then use `cargo tauri` instead of `npx tauri`).

## 6. Install and first run

```powershell
npm install
npx tauri android init      # only once; generates src-tauri/gen/android (Gradle wrapper included)
```

## 7. Physical device (USB debugging)

1. On the phone: Settings → About phone → tap *Build number* 7 times.
2. Settings → System → Developer options → enable *USB debugging*.
3. Connect by USB and accept the RSA prompt on the phone.
4. `adb devices` must list the device as `device` (not `unauthorized`).

```powershell
npx tauri android dev       # hot-reloading dev build on the connected device
```

The dev server must be reachable from the phone. Tauri sets `TAURI_DEV_HOST`
automatically; if the phone and PC are on different networks, use
`adb reverse tcp:1420 tcp:1420` and run `npx tauri android dev --host 127.0.0.1`.

An emulator is optional; nothing in the project requires one.

## 8. Builds

```powershell
npx tauri android build --apk                       # universal APK
npx tauri android build --apk --target aarch64      # arm64 only (most phones), faster
npx tauri android build --aab                       # Play Store bundle
```

Outputs land in `src-tauri/gen/android/app/build/outputs/`. Release signing is
described in [RELEASE.md](RELEASE.md).

## Troubleshooting

- **`link.exe not found` / "VS Code is not sufficient"** — step 2 is missing.
- **`NDK_HOME` / `ANDROID_HOME` not set** — open a new terminal after step 4.
- **`unauthorized` in `adb devices`** — unlock the phone and accept the prompt.
- **Gradle cannot find Java** — `JAVA_HOME` must be a JDK 17 path, not a JRE.
