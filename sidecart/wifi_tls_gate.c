/* Linux host BIO for the firmware TLS gate in build_firmware.py. The parent
   passes an accepted loopback descriptor and an ephemeral PSK through stdin. */
#include "wifi_tls.h"
#include "mbedtls/ssl.h"
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/random.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

static size_t arena_limit;

void __real_mbedtls_memory_buffer_alloc_init(unsigned char *, size_t);
void __wrap_mbedtls_memory_buffer_alloc_init(unsigned char *buf, size_t len) {
    /* Zero runs the production capacity. A smaller cap measures headroom. */
    printf("%zu\n", len);
    __real_mbedtls_memory_buffer_alloc_init(buf, arena_limit && arena_limit < len ? arena_limit : len);
}

int mbedtls_hardware_poll(void *arg, unsigned char *out, size_t n, size_t *written) {
    (void)arg;
    ssize_t got = getrandom(out, n, 0);
    if (got <= 0) return -1;
    *written = (size_t)got;
    return 0;
}

static int put(void *io, const unsigned char *buf, size_t n) {
    int rc = send(*(int *)io, buf, n > 47 ? 47 : n, MSG_NOSIGNAL);
    return rc < 0 && errno == EAGAIN ? MBEDTLS_ERR_SSL_WANT_WRITE : rc;
}
static int get(void *io, unsigned char *buf, size_t n) {
    int rc = recv(*(int *)io, buf, n > 31 ? 31 : n, 0);
    return rc < 0 && errno == EAGAIN ? MBEDTLS_ERR_SSL_WANT_READ : rc;
}
static uint32_t now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return (uint32_t)t.tv_sec * 1000u + (uint32_t)t.tv_nsec / 1000000u;
}
int main(int argc, char **argv) {
    unsigned char key[32];
    if (argc != 3 || read(STDIN_FILENO, key, sizeof key) != sizeof key) return 1;
    int fd = atoi(argv[1]);
    arena_limit = strtoul(argv[2], NULL, 10);
    if (fcntl(fd, F_SETFL, O_NONBLOCK) < 0) return 1;
    if (!wifi_tls_init(key) || !wifi_tls_open(&fd, put, get, now())) return 2;
    while (wifi_tls_tick(now())) usleep(100);
    wifi_tls_close();
    return 0;
}
