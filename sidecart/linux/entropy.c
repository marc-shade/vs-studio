/* Linux entropy source for the firmware's Pico mbedTLS configuration. */
#include <errno.h>
#include <sys/random.h>
#include "mbedtls/entropy.h"

int mbedtls_hardware_poll(void *context, unsigned char *output, size_t len,
                          size_t *written) {
    (void)context;
    ssize_t got;
    do {
        got = getrandom(output, len, 0);
    } while (got < 0 && errno == EINTR);
    *written = got > 0 ? (size_t)got : 0;
    return got > 0 ? 0 : MBEDTLS_ERR_ENTROPY_SOURCE_FAILED;
}
