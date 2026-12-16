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
#ifdef VS_TRAP_CHECK
    uint8_t frame_kind;
    uint32_t pc, sr_op, args;
#endif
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
#ifdef VS_TRAP_CHECK
    call->frame_kind = 0;
#endif
#ifdef VS_RUNTIME_WATCHDOG
    call->has_owner = 0;
#endif
    drive_seq++;
}

#ifdef VS_TRAP_CHECK
#if !defined(VS_RUNTIME_WATCHDOG) || !defined(VS_WIFI_SIGNAL)
#error The GEMDOS frame check requires the Signal firmware
#endif
/* Register payloads put the low word first. Only these four registers
   travel on this path. The addresses are measurements, never pointers
   to follow. A record belongs to the drive call currently in progress. */
static uint32_t pair(const uint16_t *words) {
    return ((uint32_t)words[1] << 16) | words[0];
}

void diag_guard_frame(const uint16_t *words, unsigned bytes_with_token, int is_exit) {
    if (!drive_seq || bytes_with_token != 20) return;
    struct drive_call *call = &drive_history[(drive_seq-1) % DRIVE_HISTORY];
    uint32_t tag = pair(words);
    if (is_exit) {
        if (call->command != 0x44c || !call->has_owner || tag != call->owner) return;
        call->frame_kind = 1;
#ifdef VS_IDLE_GUARD
    } else if (call->command == 0x482 && tag == 0x47535231) {
        if (pair(words+4) != 0x8300003d) return;
        call->frame_kind = 4;
#ifdef VS_OPEN_ARGS
    } else if (call->command == 0x482 && tag == 0x47415231) {
        uint32_t usp = pair(words+6);
        if (pair(words+4) != 0x0300003d || (usp & 1) || usp < 0x800 || usp > 0xffff8) return;
        call->frame_kind = 5;
    } else if (call->command == 0x482 && tag == 0x47414531) {
        if (words[4] != 0xffff) return;
        call->frame_kind = 6;
#endif
#endif
    } else {
        if (call->command != 0x482 || (tag != 0x47525231 && tag != 0x47455231)) return;
        call->frame_kind = tag == 0x47525231 ? 2 : 3;
    }
    call->pc = pair(words+2);
    call->sr_op = pair(words+4);
    call->args = pair(words+6);
}
#endif

#ifdef VS_RUNTIME_WATCHDOG
/* Called in the Pterm dispatch, after GEMDRIVE decodes the basepage and
 * before it closes any of the process's files. Both hooks run on core 0. */
void diag_pterm_owner(uint32_t basepage) {
    struct drive_call *call = &drive_history[(drive_seq - 1) % DRIVE_HISTORY];
    call->owner = basepage;
    call->has_owner = 1;
}

#ifdef VS_WIFI_SIGNAL
/* A TOS record can outlive the process that produced it. Retain the first
   observation of each change, with the exit on which it was observed.
   No SD access, traps, writes to Atari RAM or reads at saved addresses. */
#define TOS_HISTORY 8
#define TOS_WORDS 54
struct tos_snapshot {
    uint64_t seq, number;
    struct drive_call call;
    uint16_t words[TOS_WORDS];
};
static struct tos_snapshot snapshots[TOS_HISTORY];
static uint64_t snapshot_count;
static int last_valid;

void diag_pterm_tos(const uint16_t *payload, unsigned bytes_with_token) {
#ifdef VS_TRAP_CHECK
    if (bytes_with_token == 20) {
        last_valid = 0;
        return;
    }
#endif
    if (bytes_with_token == 8) {
        last_valid = 0;
        return;
    }
    /* Long register values arrive low word first. The memory buffer
       follows D3, D4 and D5 in original Atari word order. */
    if (!drive_seq || bytes_with_token != 16 + TOS_WORDS * 2 ||
        payload[2] != 0x5331 || payload[3] != 0x544f ||
        payload[4] != TOS_WORDS * 2 || payload[5] != 0 ||
        payload[6] != 0x1234 || payload[7] != 0x5678) return;
    const struct drive_call *call = &drive_history[(drive_seq - 1) % DRIVE_HISTORY];
    if (!call->has_owner) return;
    if (last_valid && !memcmp(snapshots[(snapshot_count - 1) % TOS_HISTORY].words,
                              payload + 6, TOS_WORDS * 2)) return;
    struct tos_snapshot *s = &snapshots[snapshot_count % TOS_HISTORY];
    s->seq = drive_seq;
    s->call = *call;
    memcpy(s->words, payload + 6, sizeof s->words);
    s->number = ++snapshot_count;
    last_valid = 1;
}

/* A retained exit has its own drive-history page. If the short drive
   ring wrapped while USB was away, only count the gap up to that exit
   as lost. A subsequent request continues from the next dispatch. */
static int snapshot_page(char *out, const struct tos_snapshot *s,
                         uint64_t after, uint64_t cursor) {
    const char digits[] = "0123456789abcdef";
    int n = snprintf(out, GEM_OUTPUT_CAP,
        "{\"diag\":2,\"after\":%" PRIu64 ",\"lost\":%" PRIu64
        ",\"calls\":[[%lu,%u]],\"pterm_owners\":[[0,%lu]],\"through\":%" PRIu64
        ",\"tos\":{\"number\":%" PRIu64 ",\"hex\":\"",
        after, s->seq - cursor - 1, (unsigned long)s->call.ms, (unsigned)s->call.command,
        (unsigned long)s->call.owner, s->seq, s->number);
    const char tail[] = "\"}}\n";
    if (n < 0 || (unsigned)n + TOS_WORDS * 4 + sizeof tail > GEM_OUTPUT_CAP) return 0;
    for (unsigned i = 0; i < TOS_WORDS; ++i) {
        uint16_t w = s->words[i];
        out[n++] = digits[w >> 12];
        out[n++] = digits[(w >> 8) & 15];
        out[n++] = digits[(w >> 4) & 15];
        out[n++] = digits[w & 15];
    }
    memcpy(out + n, tail, sizeof tail);
    return n + sizeof tail - 1;
}
#endif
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
    uint64_t limit = drive_seq;
#if defined(VS_RUNTIME_WATCHDOG) && defined(VS_WIFI_SIGNAL)
    uint64_t first = snapshot_count > TOS_HISTORY ? snapshot_count - TOS_HISTORY : 0;
    for (uint64_t i = first; i < snapshot_count; i++) {
        const struct tos_snapshot *s = &snapshots[i % TOS_HISTORY];
        if (s->seq <= cursor) continue;
        if (s->seq <= cursor + dropped + 1) return snapshot_page(out, s, after, cursor);
        limit = s->seq - 1;
        break;
    }
#endif
    cursor += dropped;
#ifdef VS_RUNTIME_WATCHDOG
    uint64_t start = cursor;
#endif
#ifdef VS_TRAP_CHECK
    /* Preserve ordinary throughput. In a frame burst, break before the
       first record or include up to four calls including their frames. */
    for (unsigned i = 0; i < 12 && cursor+i < limit; ++i) {
        if (drive_history[(cursor+i) % DRIVE_HISTORY].frame_kind) {
            uint64_t end = cursor + (i >= 4 ? i : 4);
            if (limit > end) limit = end;
            break;
        }
    }
#endif
    int n = snprintf(out, GEM_OUTPUT_CAP,
                     "{\"diag\":2,\"after\":%" PRIu64 ",\"lost\":%" PRIu64 ",\"calls\":[", after, dropped);
    for (unsigned count = 0; cursor < limit && count < 12; count++, cursor++) {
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
#ifdef VS_TRAP_CHECK
    written = 0;
    for (uint64_t index = start; index < cursor; index++) {
        const struct drive_call *call = &drive_history[index % DRIVE_HISTORY];
        if (!call->frame_kind) continue;
        int count = snprintf(out+n, GEM_OUTPUT_CAP-n, "%s[%u,%u,%lu,%u,%u,%lu]",
            written ? "," : "],\"frames\":[", (unsigned)(index-start), (unsigned)call->frame_kind,
            (unsigned long)call->pc, (unsigned)(call->sr_op >> 16),
            (unsigned)(call->sr_op & 0xffff), (unsigned long)call->args);
        if (count < 0 || count >= GEM_OUTPUT_CAP-n) return 0;
        n += count;
        written++;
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
