#include <arpa/inet.h>
#include <stddef.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>

/* The video runtime is built with a newer glibc than the oldest host we promise (tools/package-prim.py FLOOR).
   Symbols the build's glibc added since then are bound to the host's by dropping their version tag, which
   works only if the host has the symbol. These are the ones it does not have (hosts older than glibc 2.43,
   or 2.42 for __inet_pton_chk); each is provided here and listed in SHIMMED in tools/package-prim.py.
   package-prim.py refuses to lower any other symbol the floor glibc lacks. */

extern void __chk_fail(void) __attribute__((noreturn));

/* glibc 2.42 fortifies inet_pton into __inet_pton_chk. Keep the check it exists for: a destination buffer
   smaller than the address family needs is a program error, so fail the way fortify does (__chk_fail),
   not by writing past the buffer. */
int __inet_pton_chk(int af, const char *src, void *dst, size_t dstlen) {
    size_t need = af == AF_INET ? sizeof(struct in_addr) : af == AF_INET6 ? sizeof(struct in6_addr) : 0;
    if (dstlen < need)
        __chk_fail();
    return inet_pton(af, src, dst);
}

/* glibc 2.43 (C23 stdlib.h): sized and aligned-sized deallocation. The size and alignment are only hints
   for allocators that can use them; free() accepts memory from malloc, calloc, realloc, aligned_alloc
   and posix_memalign alike. */
void free_sized(void *ptr, size_t size) {
    (void)size;
    free(ptr);
}

void free_aligned_sized(void *ptr, size_t alignment, size_t size) {
    (void)alignment;
    (void)size;
    free(ptr);
}

/* glibc 2.43: memset_explicit (C23) and its fortified form. The store must not be optimised away, which is
   its whole point (gnutls wipes key material with it): memset, then a compiler barrier that makes the
   memory observable. */
void *memset_explicit(void *s, int c, size_t n) {
    memset(s, c, n);
    __asm__ __volatile__("" : : "r"(s) : "memory");
    return s;
}

void *__memset_explicit_chk(void *s, int c, size_t n, size_t destlen) {
    if (n > destlen)
        __chk_fail();
    return memset_explicit(s, c, n);
}
