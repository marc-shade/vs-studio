#ifndef VS_PICO_CONTROL_H
#define VS_PICO_CONTROL_H
#include <stdbool.h>
#include <stdint.h>
void vs_control_drive_call(uint16_t command);
void vs_control_guest_reset(void);
bool vs_control_prepare(const char *root);
bool vs_control_idle_path(const char *path);
bool vs_control_runtime(void);
void vs_control_start(void);
void vs_control_tick(void);
#endif
