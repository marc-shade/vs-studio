#include "diagnostics.h"
#include "gem_bridge.h"
#include "bridge.h"
#include <stdio.h>
#include <inttypes.h>
#include <string.h>

struct counters {
    uint32_t stored, locked, errors, opens, pending_opens, last_open;
    char id[VS_ID_LEN+1];
};
static struct counters counts[2];

/* Keep the most recent drive dispatches even before USB is attached. */
#define DRIVE_HISTORY 128
struct drive_call {
    uint32_t ms;
    uint16_t command;
#ifdef VS_RUNTIME_WATCHDOG
    uint8_t has_owner;
    uint32_t owner;
#endif
};
static struct drive_call drive_history[DRIVE_HISTORY];
static uint64_t drive_seq;

void diag_drive_call(uint16_t command, uint32_t now) {
    struct drive_call *call = &drive_history[drive_seq % DRIVE_HISTORY];
    call->ms = now;
    call->command = command;
#ifdef VS_RUNTIME_WATCHDOG
    call->has_owner = 0;
#endif
    drive_seq++;
}

#ifdef VS_RUNTIME_WATCHDOG
/* Called in the Pterm dispatch, after GEMDRIVE decodes the basepage and
 * before it closes any of the process's files. Both hooks run on core 0. */
void diag_pterm_owner(uint32_t basepage) {
    struct drive_call *call = &drive_history[(drive_seq - 1) % DRIVE_HISTORY];
    call->owner = basepage;
    call->has_owner = 1;
}
#endif

static int drive_trace(const char *line, unsigned len, char *out) {
    const char prefix[] = "{\"diag\":2,\"after\":";
    unsigned at = sizeof prefix - 1;
    if (len < at+3 || len > at+22 || memcmp(line, prefix, at) || memcmp(line+len-2, "}\n", 2)) return 0;
    uint64_t after = 0;
    for (; at < len-2; at++) {
        unsigned digit = (unsigned)(line[at]-'0');
        if (digit > 9 || after > (UINT64_MAX-digit)/10) return 0;
        after = after*10 + digit;
    }
    uint64_t oldest = drive_seq > DRIVE_HISTORY ? drive_seq-DRIVE_HISTORY : 0;
    uint64_t cursor = after > drive_seq ? 0 : after;
    uint64_t dropped = cursor < oldest ? oldest-cursor : 0;
    cursor += dropped;
#ifdef VS_RUNTIME_WATCHDOG
    uint64_t start = cursor;
#endif
    int n = snprintf(out, GEM_OUTPUT_CAP,
                     "{\"diag\":2,\"after\":%" PRIu64 ",\"lost\":%" PRIu64 ",\"calls\":[", after, dropped);
    for (unsigned count = 0; cursor < drive_seq && count < 12; count++, cursor++) {
        const struct drive_call *call = &drive_history[cursor % DRIVE_HISTORY];
        n += snprintf(out+n, GEM_OUTPUT_CAP-n, "%s[%lu,%u]", count ? "," : "",
                      (unsigned long)call->ms, (unsigned)call->command);
    }
#ifdef VS_RUNTIME_WATCHDOG
    n += snprintf(out+n, GEM_OUTPUT_CAP-n, "],\"pterm_owners\":[");
    unsigned written = 0;
    for (uint64_t index = start; index < cursor; index++) {
        const struct drive_call *call = &drive_history[index % DRIVE_HISTORY];
        if (call->has_owner) {
            n += snprintf(out+n, GEM_OUTPUT_CAP-n, "%s[%u,%lu]", written ? "," : "",
                          (unsigned)(index - start), (unsigned long)call->owner);
            written++;
        }
    }
#endif
    n += snprintf(out+n, GEM_OUTPUT_CAP-n, "],\"through\":%" PRIu64 "}\n", cursor);
    return n;
}

void diag_store(enum mailbox box, const char *id, int result) {
    struct counters *c = &counts[box];
    if (result == 1) {
        c->stored++;
        memcpy(c->id, id, VS_ID_LEN);
    } else if (result < 0) {
        c->locked++;
    } else {
        c->errors++;
    }
}

void diag_open(enum mailbox box, uint32_t now, int pending) {
    struct counters *c = &counts[box];
    c->opens++;
    if (pending) c->pending_opens++;
    c->last_open = now;
}

static int describe(char *out, unsigned cap, const struct counters *c, int pending, int on_pico) {
    char polls[104] = "null";
    if (on_pico) {
        snprintf(polls, sizeof polls, "{\"opens\":%lu,\"while_pending\":%lu,\"last_ms\":%lu}",
                 (unsigned long)c->opens, (unsigned long)c->pending_opens, (unsigned long)c->last_open);
    }
    return snprintf(out, cap,
        "{\"id\":\"%s\",\"stored\":%lu,\"locked\":%lu,\"errors\":%lu,\"pending\":%d,\"polls\":%s}",
        c->id, (unsigned long)c->stored, (unsigned long)c->locked, (unsigned long)c->errors, pending, polls);
}

int diag_line(const char *line, unsigned len, uint32_t now, int on_pico, char *reply) {
    const char query[] = "{\"diag\":1}\n";
    if (len != sizeof query - 1 || memcmp(line, query, len)) {
        return on_pico ? drive_trace(line, len, reply) : 0;
    }
    char gem[240], studio[240];
    int g = describe(gem, sizeof gem, &counts[MAIL_GEM], gem_pending(now), on_pico);
    int s = describe(studio, sizeof studio, &counts[MAIL_STUDIO], vs_bridge_pending(now), on_pico);
    if (g < 0 || g >= (int)sizeof gem || s < 0 || s >= (int)sizeof studio) return 0;
    char seq[24] = "null";
    if (on_pico) snprintf(seq, sizeof seq, "%" PRIu64, drive_seq);
#ifdef VS_RUNTIME_WATCHDOG
    const char *watch = ",\"runtime_watchdog\":true";
#else
    const char *watch = "";
#endif
    int n = snprintf(reply, GEM_OUTPUT_CAP,
        "{\"diag\":1,\"source\":\"%s\",\"ms\":%lu,\"drive_seq\":%s,\"gem\":%s,\"studio\":%s%s}\n",
        on_pico ? "pico" : "hatari-bridge", (unsigned long)now, seq, gem, studio, watch);
    return n > 0 && n < GEM_OUTPUT_CAP ? n : 0;
}
