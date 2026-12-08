#ifndef VS_LINUX_TUSB_H
#define VS_LINUX_TUSB_H

#include <stdbool.h>
#include <stdint.h>

#define BOARD_TUD_RHPORT 0

bool tud_init(unsigned port);
bool tud_deinit(unsigned port);
bool tud_inited(void);
bool tud_connect(void);
bool tud_disconnect(void);
bool tud_cdc_connected(void);
unsigned tud_cdc_available(void);
int tud_cdc_read_char(void);
unsigned tud_cdc_write(const void *data, unsigned size);
void tud_cdc_write_flush(void);
void tud_task_ext(uint32_t timeout_ms, bool in_isr);

#endif
