/* Isolated USB bench application. The production Drives loop arms this same
 * watchdog after drive initialization. This fixture needs only the Pico. */
#include "hardware/watchdog.h"
#include "pico/bootrom.h"
#include "pico/stdlib.h"
#include "runtime_health.h"

#include <stdio.h>
#include <string.h>

static void report(void) {
    char line[384];
    if (runtime_health_report(line, sizeof line) > 0) printf("%s", line);
}

static void command(const char *line) {
    if (!strcmp(line, "STATUS")) {
        report();
    } else if (!strcmp(line, "HARDWARE")) {
        printf("{\"uptime_ms\":%lu,\"reason\":%lu,\"enabled\":%s,\"sdk_watchdog_reset\":%s}\n",
               (unsigned long)to_ms_since_boot(get_absolute_time()),
               (unsigned long)watchdog_hw->reason,
               watchdog_hw->ctrl & WATCHDOG_CTRL_ENABLE_BITS ? "true" : "false",
               watchdog_enable_caused_reboot() ? "true" : "false");
    } else if (!strcmp(line, "BOOTSEL")) {
        reset_usb_boot(0, 0);
    } else if (!strncmp(line, "STALL ", 6) || !strncmp(line, "CLEAR ", 6)) {
        /* The token distinguishes this reset from a stale scratch record. */
        unsigned token = 0;
        const char *c = line + 6;
        while (*c >= '0' && *c <= '9') {
            token = token * 10 + (unsigned)(*c++ - '0');
            if (token > 65535) return;
        }
        if (*c || !token) return;
        if (line[0] == 'C') {
            /* A previously archived bench trial can survive BOOTSEL. A
             * token-matched CLEAR starts a fresh trial via a planned reboot. */
            if ((watchdog_hw->ctrl & WATCHDOG_CTRL_ENABLE_BITS) ||
                watchdog_hw->scratch[2] != token) return;
            watchdog_hw->scratch[1] = 0;
            watchdog_reboot(0, 0, 0);
            for (;;) tight_loop_contents();
        }
        if (!(watchdog_hw->ctrl & WATCHDOG_CTRL_ENABLE_BITS)) return;
        runtime_health_command((uint16_t)token);
        report();
        stdio_flush();
        for (;;) tight_loop_contents();
    }
}

int main(void) {
    runtime_health_boot();
    /* Exercise a setup wait longer than the watchdog on the recovery boot. */
    if (watchdog_enable_caused_reboot()) sleep_ms(8500);
    stdio_init_all();
    runtime_health_start(to_ms_since_boot(get_absolute_time()));
    char line[32];
    unsigned used = 0;
    for (;;) {
        runtime_health_tick(to_ms_since_boot(get_absolute_time()));
        int c = getchar_timeout_us(2000);
        if (c < 0 || c == '\r') continue;
        if (c == '\n') {
            if (used < sizeof line) {
                line[used] = 0;
                command(line);
            }
            used = 0;
        } else if (used < sizeof line) {
            line[used++] = (char)c;
        }
    }
}
