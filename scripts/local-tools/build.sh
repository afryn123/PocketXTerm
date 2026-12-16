#!/usr/bin/env bash
# Cross-compiles nano, ssh, scp and ssh-keygen for the PocketXterm Local
# Shell companion (Android arm64, API 24+). Runs inside an Ubuntu container;
# see scripts/local-tools/README.md for the docker command.
#
#   /cache    Docker volume with the NDK and source tarballs (fetch.sh)
#   /scripts  this directory (read-only)
#   /out      receives <abi>/lib*.so, mounted from local-shell/prebuilt/jniLibs
set -euo pipefail

JOBS=${JOBS:-2}
API=24
ABI=arm64-v8a
TARGET=aarch64-linux-android

echo "== build dependencies"
export DEBIAN_FRONTEND=noninteractive
apt-get update -qq >/dev/null
apt-get install -y -qq --no-install-recommends build-essential perl m4 pkg-config \
	xz-utils unzip ncurses-bin ncurses-term file ca-certificates curl >/dev/null

echo "== verify sources"
cd /cache
sha256sum -c <<'SUMS'
dfb20d396df28ca02a8c708314b814a4d961dc9074f9a161932746f815aa552f  android-ndk-r28c-linux.zip
355b4cbbed880b0381a04c46617b7656e362585d52e9cf84a67e2009b749ff11  ncurses-6.6.tar.gz
a9affc52c9596ee0682bcdd4ceb3c0b235eb221d83d733dfd9b0dff45897cb0d  nano-9.3.tar.xz
809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03  openssl-3.5.10.tar.gz
9ae44872090cf2f06b3cf9ff147e7f16f309671340763ed2f99248398ae29d5b  openssh-10.6p2.tar.gz
SUMS

NDK=/cache/android-ndk-r28c
[ -d "$NDK" ] || { echo "== unpack NDK"; unzip -q android-ndk-r28c-linux.zip -d /cache; }
export ANDROID_NDK_ROOT=$NDK
TC=$NDK/toolchains/llvm/prebuilt/linux-x86_64
export PATH=$TC/bin:$PATH
export CC=$TARGET$API-clang AR=llvm-ar RANLIB=llvm-ranlib STRIP=llvm-strip NM=llvm-nm

# Build tree lives in the cache volume so finished stages are skipped on the
# next run (a stamp per stage). CLEAN=1 rebuilds everything.
BUILD=/cache/build
if [ "${CLEAN:-0}" = 1 ]; then rm -rf "$BUILD"; fi
PREFIX=$BUILD/prefix
SRC=$BUILD/src
mkdir -p "$PREFIX" "$SRC" "$BUILD/bin" "/out/$ABI"
done_stage() { touch "$BUILD/$1.done"; }
cached() { [ -f "$BUILD/$1.done" ] && echo "   (cached)"; }
COMMON_CFLAGS="-O2 -fPIE -ffunction-sections -fdata-sections"
# PIE is mandatory on Android; 16 KB pages are required on newer devices.
COMMON_LDFLAGS="-pie -Wl,--gc-sections -Wl,-z,max-page-size=16384"

echo "== ncurses (static, terminal definitions compiled in)"
if ! cached ncurses; then
cd "$SRC" && rm -rf ncurses-6.6 && tar xzf /cache/ncurses-6.6.tar.gz && cd ncurses-6.6
# Android has no terminfo database: --disable-database + fallbacks embeds the
# entries PocketXterm and common multiplexers use.
CFLAGS="$COMMON_CFLAGS" ./configure --host=$TARGET --build=x86_64-linux-gnu --prefix="$PREFIX" \
	--with-build-cc=gcc --without-shared --with-normal --without-debug --without-ada \
	--without-cxx --without-cxx-binding --without-manpages --without-progs --without-tests \
	--enable-widec --disable-database --disable-home-terminfo --disable-stripping \
	--with-fallbacks=xterm-256color,xterm,vt100,linux,screen,screen-256color,tmux-256color \
	--with-tic-path=/usr/bin/tic --with-infocmp-path=/usr/bin/infocmp >/dev/null
make -j"$JOBS" >/dev/null && make install >/dev/null
done_stage ncurses
fi

echo "== nano"
if ! cached nano; then
cd "$SRC" && rm -rf nano-9.3 && tar xJf /cache/nano-9.3.tar.xz && cd nano-9.3
NCURSESW_CFLAGS="-I$PREFIX/include/ncursesw -I$PREFIX/include" NCURSESW_LIBS="-L$PREFIX/lib -lncursesw" \
CPPFLAGS="-I$PREFIX/include/ncursesw -I$PREFIX/include" CFLAGS="$COMMON_CFLAGS" \
LDFLAGS="$COMMON_LDFLAGS -L$PREFIX/lib" \
	./configure --host=$TARGET --build=x86_64-linux-gnu --prefix=/nonexistent \
	--sysconfdir=/nonexistent/etc --disable-nls --disable-libmagic --enable-utf8 >/dev/null
# The compat header is added at compile time only: gnulib's configure pastes
# preprocessor output into the Makefile, which breaks with -include.
make -j"$JOBS" CC="$CC -include /scripts/nanocompat.h" >/dev/null
cp src/nano "$BUILD/bin/libnano.so"
done_stage nano
fi

echo "== OpenSSL (static libcrypto)"
if ! cached openssl; then
cd "$SRC" && rm -rf openssl-3.5.10 && tar xzf /cache/openssl-3.5.10.tar.gz && cd openssl-3.5.10
# OpenSSL's android targets pick clang from PATH and the API from -D.
CC=clang ./Configure android-arm64 -D__ANDROID_API__=$API --prefix="$PREFIX" --libdir=lib \
	no-shared no-tests no-docs no-apps no-module no-engine no-dso no-ui-console \
	-ffunction-sections -fdata-sections >/dev/null
make -j"$JOBS" build_libs >/dev/null && make install_dev >/dev/null
done_stage openssl
fi

echo "== OpenSSH (ssh, scp, ssh-keygen)"
cd "$SRC" && rm -rf openssh-10.6p2 && tar xzf /cache/openssh-10.6p2.tar.gz && cd openssh-10.6p2
$CC $COMMON_CFLAGS -c /scripts/pxcompat.c -o "$BUILD/pxcompat.o"
# explicit_bzero.c wipes memory through a pointer to bzero, which bionic
# lacks as a real function (see pxcompat.h). Fail loudly if upstream changes.
grep -q '= bzero;' openbsd-compat/explicit_bzero.c
sed -i 's/= bzero;/= px_bzero;/' openbsd-compat/explicit_bzero.c
# SSHFP DNS lookups need resolver internals bionic lacks; see the stub.
cp /scripts/getrrsetbyname-stub.c openbsd-compat/getrrsetbyname.c
# ac_cv_func_bzero=yes: bionic's bzero is an inline/macro, so the link test
# misses it and OpenSSH would define a conflicting one.
# HAVE_ATTRIBUTE__SENTINEL__: clang supports it; without it defines.h blanks
# out __sentinel__, which breaks bionic's unistd.h (__sentinel__(1)).
CPPFLAGS="-include /scripts/pxcompat.h -DHAVE_ATTRIBUTE__SENTINEL__=1" CFLAGS="$COMMON_CFLAGS" \
LDFLAGS="$COMMON_LDFLAGS -L$PREFIX/lib" LIBS="$BUILD/pxcompat.o" \
	./configure --host=$TARGET --build=x86_64-linux-gnu --prefix=/nonexistent \
	--sysconfdir=/nonexistent/etc/ssh --with-ssl-dir="$PREFIX" --without-zlib \
	--disable-security-key --without-pam --without-selinux --disable-strip \
	--disable-lastlog --disable-utmp --disable-utmpx --disable-wtmp --disable-wtmpx \
	--disable-pututline --disable-pututxline \
	ac_cv_func_bzero=yes >/dev/null
# SSH_PROGRAM=ssh: scp finds ssh through PATH (the companion's bin directory).
make -j"$JOBS" ssh scp ssh-keygen SSH_PROGRAM=ssh >/dev/null
cp ssh "$BUILD/bin/libssh.so"
cp scp "$BUILD/bin/libscp.so"
cp ssh-keygen "$BUILD/bin/libssh-keygen.so"
cp "$BUILD"/bin/lib*.so "/out/$ABI/"

echo "== strip and check"
cd "/out/$ABI"
for f in libnano.so libssh.so libscp.so libssh-keygen.so; do
	$STRIP --strip-unneeded "$f"
	file "$f"
	ls -l "$f"
done
# Only system libraries may be needed at runtime (no libcrypto/libncurses).
for f in libnano.so libssh.so libscp.so libssh-keygen.so; do
	echo "$f needs: $(llvm-readelf -d "$f" | grep NEEDED | sed 's/.*\[\(.*\)\]/\1/' | tr '\n' ' ')"
done
echo "== done"
