#include <arpa/inet.h>
#include <stddef.h>
#include <sys/socket.h>

/* glibc 2.42 fortifies inet_pton into __inet_pton_chk; hosts with an older glibc lack it. Keep the
   check it exists for: a destination buffer smaller than the address family needs is a program
   error, so fail the way fortify does (__chk_fail), not by writing past the buffer. */
extern void __chk_fail(void) __attribute__((noreturn));

int __inet_pton_chk(int af, const char *src, void *dst, size_t dstlen) {
    size_t need = af == AF_INET ? sizeof(struct in_addr) : af == AF_INET6 ? sizeof(struct in6_addr) : 0;
    if (dstlen < need)
        __chk_fail();
    return inet_pton(af, src, dst);
}
