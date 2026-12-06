#ifndef VS_PICO_CONTROL_H
#define VS_PICO_CONTROL_H
#include <stdbool.h>
bool vs_control_prepare(const char *root);
bool vs_control_idle_path(const char *path);
bool vs_control_runtime(void);
void vs_control_start(void);
void vs_control_tick(void);
#endif
