# Local Shell tools: nano, ssh, scp, ssh-keygen

The Local Shell companion runs Android's `/system/bin/sh`, which has no editor
or SSH client. These scripts cross-compile them from upstream sources for
**arm64-v8a, Android 7.0+ (API 24)**, matching the arm64 main app.

Output: `src-tauri/gen/android/local-shell/prebuilt/jniLibs/arm64-v8a/`
(`libnano.so`, `libssh.so`, `libscp.so`, `libssh-keygen.so`).

## Why "lib*.so"?

Android apps may only execute files that the system installed from the APK's
native library directory. The tools are therefore packaged as `lib*.so`
(`useLegacyPackaging` extracts them), and the companion links them as `nano`,
`ssh`, `scp`, `ssh-keygen` into `$HOME/.pocketxterm/bin`, which is first on
`PATH` (see `ShellService.installTools` and `pty.c`).

## Build

Needs Docker (works from Windows; no sudo, nothing installed on the host).

```bash
docker volume create pxtools-cache
# 1. download NDK r28c + sources into the cache volume (once)
docker run --rm -v pxtools-cache:/cache -v "$PWD/scripts/local-tools:/scripts:ro" \
  ubuntu:24.04 bash -c 'apt-get update -qq && apt-get install -y -qq curl ca-certificates && bash /scripts/fetch.sh'
# 2. build (about 10-20 minutes)
docker run --rm -m 3g -v pxtools-cache:/cache -v "$PWD/scripts/local-tools:/scripts:ro" \
  -v "$PWD/src-tauri/gen/android/local-shell/prebuilt/jniLibs:/out" \
  ubuntu:24.04 bash /scripts/build.sh
```

In Git Bash on Windows prefix both commands with `MSYS_NO_PATHCONV=1` and use
`$(pwd -W)` instead of `$PWD`.

`build.sh` verifies every download against the SHA-256 pinned in the script
(OpenSSL's also matches the checksum OpenSSL publishes). Bump versions by
updating `fetch.sh` and the pins together.

## Versions

| Component | Version | License |
|---|---|---|
| Android NDK | r28c | — (build tool) |
| nano | 9.3 | GPL-3.0-or-later |
| ncurses | 6.6 (static, in nano) | MIT-style (X11) |
| OpenSSH portable | 10.6p2 | BSD-style |
| OpenSSL | 3.5.10 LTS (static libcrypto, in ssh/scp/ssh-keygen) | Apache-2.0 |

**GPL note:** distributing the companion APK distributes the nano binary, so
its corresponding source must be offered: the exact upstream tarball
(`nano-9.3.tar.xz`, SHA-256 in `build.sh`) plus `nanocompat.h` and the build
flags in `build.sh`. Keep this directory in the published repository.

## Android adaptations

- **ncurses**: no terminfo database on Android, so `xterm-256color`, `xterm`,
  `vt100`, `linux`, `screen(-256color)` and `tmux-256color` are compiled in.
- **nano** (`nanocompat.h`): `getpwent()` family only exists from API 26;
  stubbed (empty user list), used only for `~user` completion.
- **OpenSSH** (`pxcompat.[ch]`): `getpwuid()` reports `$HOME` as the home
  directory so `~/.ssh` lives in the companion's private HOME. `scp` runs
  `ssh` from `PATH` (`SSH_PROGRAM=ssh`). Built without zlib, PAM, FIDO keys
  and login records. Config files are read from `~/.ssh/config` only.
- Linked dynamically against the system libc only (bionic's resolver is
  needed for DNS); everything else is static. PIE, 16 KB page aligned.
