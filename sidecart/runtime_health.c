/* Runtime watchdog for the separate Drives diagnostic build. No SD writes
 * from the watchdog or fault path. Scratch 0 and SDK/bootrom words 4..7
 * are reserved for their existing users. */
#include "runtime_health.h"
#include "hardware/watchdog.h"
#include "pico/stdlib.h"
#include <stdio.h>

#define LIMIT_MS 8000u
#define RUN_MAGIC 0x56535731u
#define FAULT_MAGIC 0x56534631u
#define HOLD_MAGIC 0x56534831u

static uint32_t saved_a, saved_b;
#ifdef VS_EMUMD_WATCHDOG
#define HOST_SHARED _Atomic
#else
#define HOST_SHARED
#endif
static HOST_SHARED uint32_t last_feed;
static uint16_t command;
static HOST_SHARED bool armed;
static bool fault_hook, started, boot_checked;
static uint32_t last_check;
struct heartbeat {
    uint32_t last, silences;
    bool seen, quiet;
};
static struct heartbeat host, guest;

static void observed(struct heartbeat *h, uint32_t now) {
    h->last = now;
    h->seen = true;
    h->quiet = false;
}

void runtime_health_host_seen(uint32_t now) { observed(&host, now); }
void runtime_health_guest_seen(uint32_t now) { observed(&guest, now); }

static void check_quiet(struct heartbeat *h, uint32_t now, uint32_t limit) {
    if (h->seen && !h->quiet && (uint32_t)(now - h->last) >= limit) {
        h->quiet = true;
        h->silences++;
    }
}
static const char *previous = "none";

#ifdef VS_EMUMD_WATCHDOG
/* Upstream's emulated SDK has empty enable/update hooks. Drive an independent
 * emulator timer from its Pico clock and use the real EmuMD reboot path. */
#include <stdlib.h>
#include <unistd.h>
/* The native SDK shim retains ctrl but omits the RP2040 register masks. */
#define WATCHDOG_CTRL_ENABLE_BITS (1u << 30)
static repeating_timer_t timer;
static const char *stall_file;
static bool expired(repeating_timer_t *unused) {
    (void)unused;
    if (armed && (uint32_t)(to_ms_since_boot(get_absolute_time()) - last_feed) >= LIMIT_MS) {
        fprintf(stderr, "VS watchdog expired, last feed %lu ms\n", (unsigned long)last_feed);
        watchdog_reboot(0, 0, 0);
        return false;
    }
    return true;
}
#else
#include "hardware/regs/addressmap.h"
#include "hardware/structs/scb.h"
static void (*volatile original_fault)(void);
/* No stack or library calls before the fault marker has been recorded. Read
 * only a complete exception frame in RP2040 SRAM. The hardware timer, which
 * runs independently of the CPU, performs recovery. */
static void __attribute__((naked, noreturn)) capture_fault(void) {
    __asm volatile (
        "ldr r0, =%c[marker]\n"
        "ldr r1, =%c[fault]\n"
        "str r1, [r0]\n"
        "movs r1, #0\n"
        "str r1, [r0, #4]\n"
        "str r1, [r0, #8]\n"
        "mov r1, lr\n"
        "movs r2, #4\n"
        "tst r1, r2\n"
        "beq 1f\n"
        "mrs r1, psp\n"
        "b 2f\n"
        "1: mrs r1, msp\n"
        "2: movs r2, #3\n"
        "tst r1, r2\n"
        "bne 3f\n"
        "ldr r2, =%c[bottom]\n"
        "cmp r1, r2\n"
        "blo 3f\n"
        "ldr r2, =%c[top]\n"
        "cmp r1, r2\n"
        "bhi 3f\n"
        "ldr r2, [r1, #24]\n"
        "str r2, [r0, #4]\n"
        "ldr r2, [r1, #20]\n"
        "str r2, [r0, #8]\n"
        "ldr r0, =%c[old]\n"
        "ldr r0, [r0]\n"
        "bx r0\n"
        "3: b 3b\n"
        : : [marker] "i" (&watchdog_hw->scratch[1]), [fault] "i" (FAULT_MAGIC),
            [old] "i" (&original_fault), [bottom] "i" (SRAM_BASE), [top] "i" (SRAM_END - 32));
}
#endif

void runtime_health_boot(void) {
    if (boot_checked) return;
    boot_checked = true;
    uint32_t old = watchdog_hw->scratch[1];
#ifdef VS_EMUMD_WATCHDOG
    bool reset_by_timer = watchdog_caused_reboot();
#else
    bool reset_by_timer = watchdog_enable_caused_reboot();
#endif
    if (old == FAULT_MAGIC || old == HOLD_MAGIC ||
        (old == RUN_MAGIC && reset_by_timer)) {
        /* The RP2040 retained the enable bit across a timer reset on the bench.
         * Disarm our timer before Drives waits for its SD card or the Atari. */
#ifdef VS_EMUMD_WATCHDOG
        watchdog_hw->ctrl &= ~WATCHDOG_CTRL_ENABLE_BITS;
#else
        watchdog_disable();
#endif
        started = true;
        saved_a = watchdog_hw->scratch[2];
        saved_b = watchdog_hw->scratch[3];
        previous = old == FAULT_MAGIC ? "hardfault" : old == HOLD_MAGIC ? "held" : "watchdog";
        watchdog_hw->scratch[1] = HOLD_MAGIC;
#ifdef VS_EMUMD_WATCHDOG
        fprintf(stderr, "VS watchdog hold %s command=%lu feed=%lu\n", previous,
                (unsigned long)saved_a, (unsigned long)saved_b);
#endif
    }
}

void runtime_health_start(uint32_t now) {
    runtime_health_boot();
    if (started) return;
    started = true;
    last_check = now;
    last_feed = now;
    watchdog_hw->scratch[2] = 0;
    watchdog_hw->scratch[3] = now;
    watchdog_hw->scratch[1] = RUN_MAGIC;
#ifdef VS_EMUMD_WATCHDOG
    stall_file = getenv("VS_EMUMD_STALL_FILE");
    armed = add_repeating_timer_ms(-100, expired, NULL, &timer);
    if (armed) watchdog_hw->ctrl |= WATCHDOG_CTRL_ENABLE_BITS;
#else
    uint32_t table = scb_hw->vtor;
    if (table >= SRAM_BASE && table <= SRAM_END - 16u) {
        void (*volatile *vectors)(void) = (void (*volatile *)(void))table;
        original_fault = vectors[3];
        vectors[3] = capture_fault;
        fault_hook = true;
    }
    watchdog_enable(LIMIT_MS, true);
    armed = true;
#endif
}

void runtime_health_command(uint16_t value) {
    command = value;
    if (armed) watchdog_hw->scratch[2] = value;
}

void runtime_health_tick(uint32_t now) {
    if ((uint32_t)(now - last_check) < 100u) return;
    last_check = now;
    check_quiet(&host, now, 30000u);
    check_quiet(&guest, now, 45000u);
    if (!armed) return;
#ifdef VS_EMUMD_WATCHDOG
    /* A private host-side test pauses the application thread. The emulated
     * timer keeps ticking while the application cannot feed it. */
    if (stall_file && access(stall_file, F_OK) == 0) {
        fprintf(stderr, "VS watchdog stall command=%u feed=%lu\n", command, (unsigned long)last_feed);
        sleep_ms(LIMIT_MS + 2000u);
    }
#endif
    last_feed = now;
    watchdog_hw->scratch[3] = now;
#ifndef VS_EMUMD_WATCHDOG
    watchdog_update();
#endif
}

int runtime_health_report(char *out, unsigned cap) {
    int n = snprintf(out, cap,
        "{\"source\":\"pico\",\"diag\":3,\"armed\":%s,\"limit_ms\":%u,\"last_feed_ms\":%lu,"
        "\"timer_enabled\":%s,\"fault_hook\":%s,\"host_silences\":%lu,\"guest_silences\":%lu,"
        "\"last_command\":%u,\"previous\":\"%s\",\"saved_a\":%lu,\"saved_b\":%lu}\n",
        armed ? "true" : "false", LIMIT_MS, (unsigned long)last_feed,
        watchdog_hw->ctrl & WATCHDOG_CTRL_ENABLE_BITS ? "true" : "false",
        fault_hook ? "true" : "false", (unsigned long)host.silences, (unsigned long)guest.silences, command,
        previous, (unsigned long)saved_a, (unsigned long)saved_b);
    return n > 0 && (unsigned)n < cap ? n : 0;
}
