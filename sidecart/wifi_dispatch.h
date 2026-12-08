/* Both transports consume the same canonical request and guest state. */
#ifndef VS_WIFI_DISPATCH_H
#define VS_WIFI_DISPATCH_H
#include "bridge.h"
#include "diagnostics.h"
#include "gem_bridge.h"
#ifdef VS_RUNTIME_WATCHDOG
#include "runtime_health.h"
#include <string.h>
#endif

static inline int vs_control_dispatch(const char *request, unsigned n, uint32_t now, char *out) {
    if (n < 3 || n > GEM_LINE_CAP) return 0;
#ifdef VS_RUNTIME_WATCHDOG
    if (n == 11 && !memcmp(request, "{\"diag\":1}\n", 11)) runtime_health_host_seen(now);
    if (n == 11 && !memcmp(request, "{\"diag\":3}\n", 11))
        return runtime_health_report(out, GEM_OUTPUT_CAP);
#endif
    if (request[2] == 'd') return diag_line(request, n, now, 1, out);
    if (request[2] == 'g') return gem_line(request, n, now, out);
    return vs_bridge_line(request, n, now, out);
}
#endif
