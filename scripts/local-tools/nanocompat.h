/*
 * Force-included into nano. bionic only provides getpwent()/setpwent()/
 * endpwent() from API 26, but the companion supports API 24. nano uses them
 * only to complete "~username"; Android apps have no other login users, so
 * an empty user list is the honest answer.
 *
 * Includes no headers on purpose: gnulib requires config.h to come first.
 * __ANDROID_MIN_SDK_VERSION__ is predefined by clang for Android targets.
 */
#ifndef PX_NANO_COMPAT_H
#define PX_NANO_COMPAT_H
#if defined(__ANDROID_MIN_SDK_VERSION__) && __ANDROID_MIN_SDK_VERSION__ < 26
struct passwd;
static inline struct passwd *px_getpwent(void) { return 0; }
static inline void px_setpwent(void) {}
static inline void px_endpwent(void) {}
#define getpwent px_getpwent
#define setpwent px_setpwent
#define endpwent px_endpwent
#endif
#endif
