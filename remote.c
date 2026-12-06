/* Roland VS-1680 transport and track mixer for a 40-column ST desktop. */
typedef unsigned char byte;
extern void gd_cconws(const char *);
extern long gd_cnecin(void);
extern void midi_write(long last, const byte *bytes);
extern long identify(void), check_transport(void);

static int key(void) {
    int ch = gd_cnecin() & 255;
    return ch >= 'a' && ch <= 'z' ? ch - 'a' + 'A' : ch;
}

static int number(const char *prompt, int lo, int hi) {
    _Alignas(2) char digits[4] = {0};
    int used = 0;
    gd_cconws(prompt);
    for (;;) {
        int ch = key();
        if (ch == 27) return -1;
        if (ch == 8 && used) {
            digits[--used] = 0;
            gd_cconws("\b \b");
        } else if (ch == 13) {
            int value = 0;
            for (int i = 0; i < used; i++) value = 10 * value + digits[i] - '0';
            if (used && value >= lo && value <= hi) return value;
            gd_cconws("\r\nOut of range. ");
            return -1;
        } else if (ch >= '0' && ch <= '9' && used < 3) {
            digits[used++] = ch;
            char echo[2] = {(char)ch, 0};
            gd_cconws(echo);
        }
    }
}

static void mmc(byte command) {
    _Alignas(2) byte bytes[] = {0xf0,0x7f,0x10,0x06,command,0xf7};
    midi_write(sizeof bytes - 1, bytes);
}
static void locator(int slot) {
    _Alignas(2) byte bytes[] = {0xf0,0x7f,0x10,0x06,0x44,0x02,0x00,0x08+slot-1,0xf7};
    midi_write(sizeof bytes - 1, bytes);
}
static void mix(int track, int control, int value) {
    _Alignas(2) byte bytes[] = {0xb0+track-1,control,value};
    midi_write(sizeof bytes - 1, bytes);
}

static const char *track_settings(void) {
    int track = number("Track 1-16 then Return (Esc cancels)\r\n> ",1,16);
    if (track < 0) return "Cancelled.";
    gd_cconws("\r\nL Level  P Pan  A Arm  D Play  M Mute\r\n> ");
    int ch = key();
    if (ch == 'A' || ch == 'D' || ch == 'M') {
        int status = 0;
        if (ch == 'A') status = 64;
        if (ch == 'D') status = 32;
        mix(track,3,status);
        return "Track status sent.";
    }
    if (ch == 'L' || ch == 'P') {
        int value = ch == 'L' ? number("\r\nLevel 0-127 > ",0,127)
                              : number("\r\nPan 1-127 (64=center) > ",1,127);
        if (value < 0) return "Cancelled.";
        mix(track,ch == 'L' ? 7 : 10,value);
        return "Mixer value sent.";
    }
    return "Cancelled.";
}

static const char *find_recorder(void) {
    gd_cconws("Waiting for identity reply...\r\n");
    long result = identify();
    if (result == 48) return "Roland replied on device ID 17.";
    if (result >= 32) return "Roland replied. Set device ID to 17.";
    if (result == 2) return "MIDI received, no Roland identity.";
    return "No reply. Check both MIDI cables.";
}

static const char *test_transport(void) {
    gd_cconws("Test will play, then stop the song.\r\nPress Y to run. Other keys cancel. ");
    if (key() != 'Y') return "Cancelled.";
    gd_cconws("\r\nChecking returned transport and clocks...");
    long result = check_transport();
    gd_cconws("\r\nStart/continue "); gd_cconws(result & 1 ? "missing" : "received");
    gd_cconws("\r\nTiming clocks  "); gd_cconws(result & 2 ? "missing" : "received");
    gd_cconws("\r\nStop           "); gd_cconws(result & 4 ? "missing" : "received");
    gd_cconws("\r\nPress a key for the controls.");
    key();
    return result ? "Check return cable and Sync Gen." : "Transport and clock returned.";
}

long main(void *unused) {
    (void)unused;
    const char *status = "Ready.";
    for (;;) {
        gd_cconws("\033EAtari ST  /  Roland VS-1680\r\n"
                  "MMC device 17\r\n\r\n"
                  "P Play         S Stop\r\n"
                  "W Rewind       F Fast forward\r\n"
                  "R Record/in    O Punch out\r\n"
                  "1-8 Recall stored locator\r\n"
                  "T Track mixer and record arm\r\n"
                  "I Identify     C Connection test\r\n"
                  "Q Return to GEM\r\n\r\n");
        gd_cconws(status);
        gd_cconws("\r\n> ");
        int ch = key();
        if (ch >= '1' && ch <= '8') {
            locator(ch-'0'); status = "Locator recall sent."; continue;
        }
        switch (ch) {
        case 'P': mmc(3); status = "Play sent."; break;
        case 'S': mmc(1); status = "Stop sent."; break;
        case 'W': mmc(5); status = "Rewind sent."; break;
        case 'F': mmc(4); status = "Fast forward sent."; break;
        case 'O': mmc(7); status = "Punch out sent."; break;
        case 'R':
            gd_cconws("Record on armed tracks? Y to record. ");
            if (key() == 'Y') { mmc(6); status = "Record sent."; }
            else status = "Cancelled.";
            break;
        case 'T': status = track_settings(); break;
        case 'I': status = find_recorder(); break;
        case 'C': status = test_transport(); break;
        case 'Q': return 0;
        default: status = "Choose a key from the menu."; break;
        }
    }
}
