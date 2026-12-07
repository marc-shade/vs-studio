#include "wifi_tls.h"
#include "wifi_dispatch.h"
#include "mbedtls/ctr_drbg.h"
#include "mbedtls/entropy.h"
#include "mbedtls/memory_buffer_alloc.h"
#include "mbedtls/platform_util.h"
#include "mbedtls/ssl.h"
#include <stdlib.h>
#include <string.h>

static mbedtls_ssl_config config;
static mbedtls_entropy_context entropy;
static mbedtls_ctr_drbg_context drbg;
static mbedtls_ssl_context ssl;
static const unsigned char identity[] = "vs-studio";
static uint32_t last_io;
static char line[GEM_LINE_CAP], reply[GEM_OUTPUT_CAP];
static unsigned used, sent, output;
static unsigned char input[64];
static unsigned pos, count;

bool wifi_tls_init(const unsigned char key[32]) {
    /* The setup file browser releases its heap before this one-time allocation. */
    const size_t capacity = 10 * 1024;
    unsigned char *arena = malloc(capacity);
    if (!arena) return false;
    mbedtls_memory_buffer_alloc_init(arena, capacity);
    mbedtls_entropy_init(&entropy);
    mbedtls_ctr_drbg_init(&drbg);
    mbedtls_ssl_config_init(&config);
    if (mbedtls_ctr_drbg_seed(&drbg, mbedtls_entropy_func, &entropy, identity, sizeof identity - 1) ||
        mbedtls_ssl_config_defaults(&config, MBEDTLS_SSL_IS_SERVER, MBEDTLS_SSL_TRANSPORT_STREAM,
                                    MBEDTLS_SSL_PRESET_DEFAULT) ||
        mbedtls_ssl_conf_psk(&config, key, 32, identity, sizeof identity - 1)) {
        mbedtls_ssl_config_free(&config);
        mbedtls_ctr_drbg_free(&drbg);
        mbedtls_entropy_free(&entropy);
        mbedtls_memory_buffer_alloc_free();
        mbedtls_platform_zeroize(arena, capacity);
        free(arena);
        return false;
    }
    mbedtls_ssl_conf_rng(&config, mbedtls_ctr_drbg_random, &drbg);
    return true;
}

bool wifi_tls_open(void *io, int (*send)(void *, const unsigned char *, size_t),
                   int (*recv)(void *, unsigned char *, size_t), uint32_t now) {
    mbedtls_ssl_init(&ssl);
    if (mbedtls_ssl_setup(&ssl, &config)) {
        mbedtls_ssl_free(&ssl);
        return false;
    }
    mbedtls_ssl_set_bio(&ssl, io, send, recv, NULL);
    last_io = now;
    return true;
}

void wifi_tls_close(void) {
    mbedtls_ssl_free(&ssl);
    used = sent = output = pos = count = 0;
    mbedtls_platform_zeroize(line, sizeof line);
    mbedtls_platform_zeroize(reply, sizeof reply);
    mbedtls_platform_zeroize(input, sizeof input);
}

static bool retry(int result) {
    return result == MBEDTLS_ERR_SSL_WANT_READ || result == MBEDTLS_ERR_SSL_WANT_WRITE;
}

bool wifi_tls_tick(uint32_t now) {
    if (!mbedtls_ssl_is_handshake_over(&ssl)) {
        if (now - last_io >= 5000) return false;
        int rc = mbedtls_ssl_handshake_step(&ssl);
        if (rc == 0 && mbedtls_ssl_is_handshake_over(&ssl)) last_io = now;
        return rc == 0 || retry(rc);
    }
    if (now - last_io >= 120000) return false;
    if (sent < output) {
        int n = mbedtls_ssl_write(&ssl, (const unsigned char *)reply + sent, output - sent);
        if (n <= 0) return retry(n);
        sent += (unsigned)n;
        last_io = now;
        return true;
    }
    if (pos == count) {
        int n = mbedtls_ssl_read(&ssl, input, sizeof input);
        if (n <= 0) return retry(n);
        pos = 0;
        count = (unsigned)n;
        last_io = now;
    }
    /* Consume at most one line and 64 plaintext bytes per cartridge tick. */
    while (pos < count) {
        if (used == sizeof line) return false;
        line[used++] = (char)input[pos++];
        if (line[used - 1] == '\n') {
            output = vs_control_dispatch(line, used, now, reply);
            sent = used = 0;
            break;
        }
    }
    return true;
}
