#ifndef VS_RUNTIME_HEALTH_H
#define VS_RUNTIME_HEALTH_H
#include <stdint.h>
void runtime_health_boot(void);
void runtime_health_start(uint32_t now);
void runtime_health_host_seen(uint32_t now);
void runtime_health_guest_seen(uint32_t now);
void runtime_health_tick(uint32_t now);
void runtime_health_command(uint16_t command);
int runtime_health_report(char *out, unsigned cap);
#endif
