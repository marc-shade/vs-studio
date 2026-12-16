#ifndef VS_WIFI_CONTROL_H
#define VS_WIFI_CONTROL_H
#include <stdint.h>
#include <stdbool.h>
bool wifi_guest_path_allowed(const char *root, const char *relative);
bool wifi_control_boot_clock(uint32_t now);
void wifi_control_prepare(const char *root);
void wifi_control_tick(uint32_t now);
#ifdef VS_WIFI_SIGNAL
unsigned wifi_signal_request(const char *line, unsigned size, uint32_t now, char *reply);
#endif
#endif
