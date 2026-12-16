#ifndef VS_CONTROL_BRIDGE_H
#define VS_CONTROL_BRIDGE_H
#include "wire.h"
#include <stdint.h>

/* Platform supplies closed, bounded records in the GEMDRIVE directory.
   write returns one on success, zero on failure or minus one if locked, read returns the number of bytes or a negative error. */
int vs_write_request(const char *record, unsigned size);
int vs_read_reply(char *record, unsigned capacity);

int vs_read_frame(const char *id,unsigned block,unsigned char data[VS_FRAME_CHUNK]);

/* Call once per complete USB line. Zero means the guest reply is still pending. */
int vs_bridge_pending(uint32_t now);
void vs_bridge_guest_reset(void);
int vs_bridge_line(const char *line,unsigned n,uint32_t now,char reply[VS_REPLY_CAP]);
#endif
