#ifndef VS_WIFI_TLS_H
#define VS_WIFI_TLS_H
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

/* One station, one client. All calls run on the emulation loop's core. */
bool wifi_tls_init(const unsigned char key[32]);
bool wifi_tls_open(void *io, int (*send)(void *, const unsigned char *, size_t),
                   int (*recv)(void *, unsigned char *, size_t), uint32_t now);
bool wifi_tls_tick(uint32_t now);
void wifi_tls_close(void);

#endif
