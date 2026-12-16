#!/usr/bin/env bash
# Downloads the pinned NDK and sources into /cache (a Docker volume).
# Run inside the build container; see scripts/local-tools/README.md.
set -euo pipefail
cd /cache
fetch() { # url file
  [ -s "$2" ] || { echo "downloading $2"; curl -fL --retry 3 -o "$2.part" "$1"; mv "$2.part" "$2"; }
}
fetch https://dl.google.com/android/repository/android-ndk-r28c-linux.zip android-ndk-r28c-linux.zip
fetch https://ftp.gnu.org/gnu/ncurses/ncurses-6.6.tar.gz ncurses-6.6.tar.gz
fetch https://www.nano-editor.org/dist/latest/nano-9.3.tar.xz nano-9.3.tar.xz
fetch https://github.com/openssl/openssl/releases/download/openssl-3.5.10/openssl-3.5.10.tar.gz openssl-3.5.10.tar.gz
fetch https://github.com/openssl/openssl/releases/download/openssl-3.5.10/openssl-3.5.10.tar.gz.sha256 openssl-3.5.10.tar.gz.sha256
fetch https://cdn.openbsd.org/pub/OpenBSD/OpenSSH/portable/openssh-10.6p2.tar.gz openssh-10.6p2.tar.gz
sha256sum *.zip *.tar.*z | grep -v '\.sha256'
echo "openssl published: $(cat openssl-3.5.10.tar.gz.sha256)"
