#ifndef VS_INPUT_HISTORY_H
#define VS_INPUT_HISTORY_H

#include <stdint.h>
#include <string.h>

/* USB and Wi-Fi each retry a request until its reply arrives. Even if the
   cartridge already returned that reply, another copy can arrive after the
   other link accepted a new command. Remember the full 64-bit identifiers
   of the last 128 superseded inputs per mailbox. Status polls and frame
   reads do not consume slots. Only the validated lowercase wire IDs enter
   this ring. It is local to a boot, and never blocks a new Stop command. */
#define INPUT_HISTORY_COUNT 128
struct input_history {
    uint8_t ids[INPUT_HISTORY_COUNT][8];
    unsigned next, used;
};

static inline unsigned id_digit(char c) {
    return c<='9' ? (unsigned)(c-'0') : (unsigned)(c-'a'+10);
}

static inline void pack_id(uint8_t *bytes, const char *hex) {
    for (unsigned j=0; j<8; j++)
        bytes[j]=(uint8_t)((id_digit(hex[2*j])<<4) | id_digit(hex[2*j+1]));
}

static inline int input_retired(const struct input_history *history, const char *id) {
    uint8_t bytes[8];
    pack_id(bytes,id);
    for (unsigned j=0; j<history->used; j++)
        if (!memcmp(history->ids[j],bytes,sizeof bytes)) return 1;
    return 0;
}

static inline void retire_input(struct input_history *history, const char *id) {
    pack_id(history->ids[history->next],id);
    history->next=(history->next+1)%INPUT_HISTORY_COUNT;
    if (history->used<INPUT_HISTORY_COUNT) history->used++;
}
#endif
