/* Run the unchanged Atari program logic on Linux and print what it does.
   Screen, mouse and disk calls are stand-ins. The MIDI bytes and recorder
   state come from the Atari sources. One operation per input line. */
#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
/* Included, not linked, to reach its editing functions. */
#define main atari_main
#include "../studio_ui.c"
#undef main

extern Byte mixer[16][128];
extern int device, vs_moving, recording_requested, desk, channel;
extern int mtc_valid, mtc_rate, mtc_h, mtc_m, mtc_s, mtc_f;
void engine_init(void), protocol_init(void), service_engine(void), transport(int);
void recall_locator(int), store_locator(int), return_to_zero(void);
void set_control(int, int, int), choose_desk(int), console_click(int, int);
int fx_catalog_load(void);
void apply_fx_algorithm(void);
void open_takes(void), click_takes(int, int), routing_begin(int);
void open_audio(void), audio_apply(void);
void snapshot_begin(int);
int click_audio(int, int), audio_key(int);
int set_data(int, int, int, const Byte *, int), send_remote(const Byte *, int);

/* Atari services */
static Tick clock_200hz = 1000;
static Byte input[65536];
static int input_head, input_tail, quiet;
volatile Byte joy_state;
long studio_tick(void) { return clock_200hz; }
long xb_supexec(long (*fn)(void)) { return fn(); }
long studio_midi_read(void) { return input_head == input_tail ? -1 : input[input_head++]; }
void midi_write(long last, const Byte *bytes) {
    if (quiet) return;
    printf("sent");
    for (long i = 0; i <= last; i++) printf(" %02X", bytes[i]);
    putchar('\n');
}
long gd_malloc(long n) { return (long)malloc(n); }
void gd_cconws(const char *s) { (void)s; }
long gd_cnecin(void) { return 0; }
long joy_install(void) { return 0; }
long joy_remove(void) { return 0; }
long joy_take(void) { return 0; }
long graf_mkstate(short *m) { memset(m, 0, 8); return 0; }
long evnt_button_key(long a, long b, long c, long d, long e, short *out) {
    (void)a; (void)b; (void)c; (void)d; (void)e; (void)out;
    return 0;
}
int screen_open(void) { return 0; }
void screen_close(void) {}
void cursor(int s) { (void)s; }
int mouse_y(int y) { return y; }
void box(int x, int y, int w, int h, int c) { (void)x; (void)y; (void)w; (void)h; (void)c; }
void label(int x, int y, const char *s, int c) { (void)x; (void)y; (void)s; (void)c; }
void number(int x, int y, int n, int c) { (void)x; (void)y; (void)n; (void)c; }

/* GEMDOS files in the current folder. -33 is its "file not found". */
static FILE *files[8];
static long file_handle(FILE *f) {
    if (!f) return -33;
    for (int i = 0; i < 8; i++) if (!files[i]) { files[i] = f; return i + 6; }
    fclose(f);
    return -35;
}
long gd_fopen(const char *n, long m) { return file_handle(fopen(n, m ? "r+b" : "rb")); }
long gd_fcreate(const char *n, long a) { (void)a; return file_handle(fopen(n, "wb")); }
long gd_fread(long h, long n, void *p) { return fread(p, 1, n, files[h - 6]); }
long gd_fwrite(long h, long n, const void *p) { return fwrite(p, 1, n, files[h - 6]); }
long gd_fclose(long h) { int r = fclose(files[h - 6]); files[h - 6] = 0; return r ? -1 : 0; }
long gd_fdelete(const char *n) { return remove(n) ? -33 : 0; }
long gd_frename(const char *a, const char *b) { return rename(a, b) ? -33 : 0; }
long gd_fseek(long o, long h, long m) { fseek(files[h - 6], o, m); return ftell(files[h - 6]); }

static int hex(const char *s, Byte *out) {
    int n = 0, used;
    unsigned v;
    while (sscanf(s, " %2x%n", &v, &used) == 1) { out[n++] = v; s += used; }
    return n;
}
static void dump(void) {
    for (int ch = 0; ch < 16; ch++)
        for (int cc = 0; cc < 128; cc++)
            if (mixer[ch][cc] != 255) printf("mixer %d %d %d\n", ch, cc, mixer[ch][cc]);
    for (int i = 0; i < MIX_METERS; i++) if (meter[i] >= 0) printf("meter %d %d\n", i, meter[i]);
    if (meter_stream >= 0) printf("meters_on %d\n", meter_stream);
    if (mtc_valid) printf("timecode %d %d %d %d %d\n", mtc_rate, mtc_h, mtc_m, mtc_s, mtc_f);
    printf("moving %d\nrecording %d\n", vs_moving, recording_requested);
}
static void print_file(const char *name) {
    FILE *f = fopen(name, "rb");
    if (!f) return;
    printf("file");
    for (int c; (c = fgetc(f)) != EOF;) printf(" %02X", c);
    putchar('\n');
    fclose(f);
}
/* Let the launch reads run out unanswered, so each script starts quiet. */
static void settle(void) {
    quiet = 1;
    for (int i = 0; i < 4000; i++) { clock_200hz += 4; service_engine(); }
    quiet = 0;
}
int main(void) {
    static char line[65536];
    static Byte data[32768];
    if (!studio_files_init()) return 2;
    clipboard = malloc(MAX_EVENTS * sizeof *clipboard);
    if (!fx_catalog_load()) return 5;
    engine_init();
    protocol_init();
    settle();
    while (fgets(line, sizeof line, stdin)) {
        char op[16] = "", name[32];
        int used = 0, a = 0, b = 0, c = 0, n = 0;
        sscanf(line, "%15s%n", op, &used);
        const char *rest = line + used;
        if (!strcmp(op, "cc") && sscanf(rest, "%d %d %d", &a, &b, &c) == 3) set_control(a, b, c);
        else if (!strcmp(op, "transport") && sscanf(rest, "%d", &a) == 1) transport(a);
        else if (!strcmp(op, "zero")) return_to_zero();
        else if (!strcmp(op, "recall") && sscanf(rest, "%d", &a) == 1) recall_locator(a);
        else if (!strcmp(op, "store") && sscanf(rest, "%d", &a) == 1) store_locator(a);
        else if (!strcmp(op, "read") && sscanf(rest, "%d %d %d %d", &a, &b, &c, &n) == 4) request_data(a, b, c, n);
        else if (!strcmp(op, "write") && sscanf(rest, "%d %d %d%n", &a, &b, &c, &used) == 3) {
            n = hex(rest + used, data);
            clock_200hz += 6;
            if (!set_data(a, b, c, data, n)) return 3;
        } else if (!strcmp(op, "remote")) {
            n = hex(rest, data);
            if (!send_remote(data, n)) return 3;
        } else if (!strcmp(op, "device") && sscanf(rest, "%d", &a) == 1) device = a;
        else if (!strcmp(op, "identify") && sscanf(rest, "%d", &a) == 1) { identity_begin(a); identity_input_drained(); }
        else if (!strcmp(op, "click") && sscanf(rest, "%d %d %d", &a, &b, &c) == 3) { choose_desk(a); console_click(b, c); }
        else if (!strcmp(op, "press") && sscanf(rest, "%d %d %d", &a, &b, (n = 1, &n)) >= 2) while (n--) console_click(a, b);
        else if (!strcmp(op, "algorithm")) apply_fx_algorithm();
        else if (!strcmp(op, "takes")) open_takes();
        else if (!strcmp(op, "take") && sscanf(rest, "%d %d", &a, &b) == 2) click_takes(a, b);
        else if (!strcmp(op, "audio")) open_audio();
        else if (!strcmp(op, "audio_click") && sscanf(rest, "%d %d", &a, &b) == 2) click_audio(a, b);
        else if (!strcmp(op, "audio_type")) { for (const char *p = rest + 1; *p && *p != '\n'; p++) audio_key(*p); audio_key(13); }
        else if (!strcmp(op, "audio_apply")) audio_apply();
        else if (!strcmp(op, "routing") && sscanf(rest, "%d", &a) == 1) routing_begin(a);
        else if (!strcmp(op, "key")) transport_key(rest[1]);
        else if (!strcmp(op, "song_load")) {
            FILE *f = fopen("SONG1.MID", "wb");
            n = hex(rest, data);
            fwrite(data, 1, n, f);
            fclose(f);
            if (!load_song(1)) return 4;
            bar = 0; seek_bar(0);
        } else if (!strcmp(op, "song_at") && sscanf(rest, "%d %d %d %d %d", &track, &bar, &pitch, &velocity, &gate) == 5) {}
        else if (!strcmp(op, "song_note") && sscanf(rest, "%d %d", &a, &b) == 2) toggle_note(a, b);
        else if (!strcmp(op, "song_bar") && sscanf(rest, "%d", &a) == 1) bar = a;
        else if (!strcmp(op, "song_copy")) bar_copy(0);
        else if (!strcmp(op, "song_paste")) bar_copy(1);
        else if (!strcmp(op, "song_seek") && sscanf(rest, "%d", &a) == 1) seek_bar(a);
        else if (!strcmp(op, "song_set") && sscanf(rest, "%d %d %d", &external_clock, &loop_song, &capture) == 3) {}
        else if (!strcmp(op, "song_tick") && sscanf(rest, "%d", &a) == 1) while (a--) { clock_200hz++; service_engine(); }
        else if (!strcmp(op, "song_save")) { if (!save_song(1)) return 4; print_file("SONG1.MID"); }
        else if (!strcmp(op, "tick") && sscanf(rest, "%d", &a) == 1) { clock_200hz += a; service_engine(); }
        else if (!strcmp(op, "file") && sscanf(rest, "%31s", name) == 1) print_file(name);
        /* The Session page: MIDI setup, the recorder's song, the mix file. */
        else if (!strcmp(op, "setup")) { setup_open = 1; setup_read(); }
        else if (!strcmp(op, "song_menu")) song_menu_open();
        else if (!strcmp(op, "session_click") && sscanf(rest, "%d %d", &a, &b) == 2) session_click(a, b);
        else if (!strcmp(op, "session_type")) { for (const char *p = rest + 1; *p && *p != '\n'; p++) key_event(*p); key_event(13); }
        else if (!strcmp(op, "session_tick") && sscanf(rest, "%d", &a) == 1) {
            while (a--) { clock_200hz++; service_engine(); if (song_menu && song_deadline) song_service(clock_200hz); }
        }
        else if (!strcmp(op, "snapshot") && sscanf(rest, "%d", &a) == 1) { remove("VSMIX.BAK"); if (!a) remove("VSMIX.SYX"); snapshot_begin(a); }
        else if (!strcmp(op, "notice")) printf("notice %s\n", notice);
        else if (!strcmp(op, "joy") || !strcmp(op, "joy_bak")) {
            /* The map file, or only the one kept at the last save: what is loaded and what a save writes. */
            n = hex(rest, data);
            remove("JOYMAP.CFG");
            remove("JOYMAP.BAK");
            if (n) {
                FILE *f = fopen(op[3] ? "JOYMAP.BAK" : "JOYMAP.CFG", "wb");
                fwrite(data, 1, n, f);
                fclose(f);
            }
            notice = "";
            joystick_load();
            printf("notice %s\n", notice);
            joystick_click(100, 152);
            print_file("JOYMAP.CFG");
        }
        else if (!strcmp(op, "joy_both")) {
            /* Both files, the map file before the bar and the kept one after it. Either may be empty. */
            const char *bar = strchr(rest, '|');
            FILE *f = fopen("JOYMAP.CFG", "wb");
            n = hex(rest, data);
            fwrite(data, 1, n, f);
            fclose(f);
            f = fopen("JOYMAP.BAK", "wb");
            n = hex(bar + 1, data);
            fwrite(data, 1, n, f);
            fclose(f);
            notice = "";
            joystick_load();
            printf("notice %s\n", notice);
            joystick_click(100, 152);
            print_file("JOYMAP.CFG");
        }
        else if (!strcmp(op, "rx")) {
            n = hex(rest, data);
            memcpy(input, data, n);
            input_head = 0;
            input_tail = n;
            while (input_head != input_tail) service_engine();
            service_engine();
        } else if (!strcmp(op, "dump")) dump();
        else { fprintf(stderr, "unknown operation: %s", line); return 4; }
    }
    return 0;
}
