/*
 * Force-included into every OpenSSH source file (CPPFLAGS -include).
 *
 * Android apps have no real home directory in the passwd database, so
 * OpenSSH (which takes ~ from getpwuid(), not $HOME) would look for ~/.ssh in
 * an unwritable place. Every getpwuid() call is routed to px_getpwuid(),
 * which reports $HOME as the home directory of the current user.
 */
#ifndef PX_COMPAT_H
#define PX_COMPAT_H
#include <sys/types.h>
struct passwd;
struct passwd *px_getpwuid(uid_t uid);
#define getpwuid px_getpwuid

/*
 * bionic's bzero is a macro over a static inline function, so it has no
 * address. openbsd-compat/explicit_bzero.c calls memory wiping through a
 * volatile function pointer to bzero; build.sh points it at this instead.
 */
void px_bzero(void *b, size_t n);

/*
 * getpwent() and friends only exist in bionic from API 26; the companion
 * supports API 24. They are referenced only by sshd code compiled into the
 * shared compat library (xcrypt.c), never by ssh/scp/ssh-keygen.
 */
#if defined(__ANDROID_MIN_SDK_VERSION__) && __ANDROID_MIN_SDK_VERSION__ < 26
static inline struct passwd *px_getpwent(void) { return 0; }
static inline void px_setpwent(void) {}
static inline void px_endpwent(void) {}
#define getpwent px_getpwent
#define setpwent px_setpwent
#define endpwent px_endpwent
#endif
#endif
