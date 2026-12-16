#ifndef GEM_BRIDGE_H
#define GEM_BRIDGE_H
#include <stdint.h>
#define GEM_LINE_CAP 512
#define GEM_OUTPUT_CAP 640
#define GEM_PART 128
enum gem_file { GEM_ACK, GEM_SCREEN, GEM_KEYS };
int gem_store(const char *data, unsigned size);
/* Number of bytes, zero for a missing/locked file, negative for storage errors.
   For a read with a required total, refuse files of a different size. */
int gem_read(enum gem_file file, unsigned total, unsigned offset, char *data, unsigned n);
int gem_pending(uint32_t now);
void gem_guest_reset(void);
int gem_line(const char *line, unsigned n, uint32_t now, char *out);
#endif
