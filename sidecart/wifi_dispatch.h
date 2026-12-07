/* Both transports consume the same canonical request and guest state. */
#ifndef VS_WIFI_DISPATCH_H
#define VS_WIFI_DISPATCH_H
#include "bridge.h"
#include "diagnostics.h"
#include "gem_bridge.h"

static inline int vs_control_dispatch(const char *request, unsigned n, uint32_t now, char *out) {
    if (n < 3 || n > GEM_LINE_CAP) return 0;
    if (request[2] == 'd') return diag_line(request, n, now, 1, out);
    if (request[2] == 'g') return gem_line(request, n, now, out);
    return vs_bridge_line(request, n, now, out);
}
#endif
