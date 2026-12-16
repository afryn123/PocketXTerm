/*
 * Replaces openbsd-compat/getrrsetbyname.c for Android (copied by build.sh).
 *
 * The upstream fallback needs resolver internals (struct __res_state,
 * RES_INIT) that bionic does not expose. getrrsetbyname() is only used for
 * SSHFP host key lookups (VerifyHostKeyDNS, off by default). Reporting "no
 * records" makes ssh fall back to normal known_hosts verification, so host
 * key checking is never weakened.
 */
#include "includes.h"

#if !defined(HAVE_GETRRSETBYNAME) && !defined(HAVE_LDNS)

#include <stddef.h>
#include "getrrsetbyname.h"

int
getrrsetbyname(const char *hostname, unsigned int rdclass, unsigned int rdtype,
    unsigned int flags, struct rrsetinfo **res)
{
	(void)hostname;
	(void)rdclass;
	(void)rdtype;
	(void)flags;
	*res = NULL;
	return ERRSET_FAIL;
}

void
freerrset(struct rrsetinfo *rrset)
{
	(void)rrset;
}

#endif
