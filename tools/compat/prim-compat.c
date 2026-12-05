/* Symbols that the Nix-built libraries (glibc 2.42, _FORTIFY_SOURCE) reference by a version
 * older hosts do not have. tools/package-prim.py clears the version on the symbol and, for
 * the ones that are not in an older glibc at all, adds this library to the user's NEEDED list.
 * Only code paths the player never takes (RIST, ssh) call these. */
#include <arpa/inet.h>
#include <stddef.h>

int __inet_pton_chk(int af, const char *src, void *dst, size_t dstlen) {
    (void)dstlen;
    return inet_pton(af, src, dst);
}
