/* See pxcompat.h. Compiled WITHOUT the getpwuid redirect. */
#include <pwd.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

/* Real (addressable) bzero for explicit_bzero.c; see pxcompat.h. */
void px_bzero(void *b, size_t n)
{
	memset(b, 0, n);
}

struct passwd *px_getpwuid(uid_t uid)
{
	static struct passwd copy;
	static char home[4096];
	static char shell[] = "/system/bin/sh";
	struct passwd *real = getpwuid(uid);
	const char *env = getenv("HOME");

	if (real == NULL)
		return NULL;
	copy = *real;
	if (uid == getuid() && env != NULL && env[0] == '/' &&
	    strlen(env) < sizeof(home)) {
		strcpy(home, env);
		copy.pw_dir = home;
	}
	copy.pw_shell = shell;
	return &copy;
}
