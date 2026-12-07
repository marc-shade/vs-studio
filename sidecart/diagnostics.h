#ifndef SIDECART_DIAGNOSTICS_H
#define SIDECART_DIAGNOSTICS_H
#include <stdint.h>

enum mailbox { MAIL_GEM, MAIL_STUDIO };
void diag_store(enum mailbox box, const char *id, int result);
void diag_drive_call(uint16_t command, uint32_t now);
void diag_open(enum mailbox box, uint32_t now, int pending);
/* Bounded response to a read-only USB request. Never accesses the SD card. */
int diag_line(const char *line, unsigned len, uint32_t now, int on_pico, char *reply);
#endif
