/* TOS 1.x AUTO utility for a dedicated writable recovery floppy. Take the
 * snapshot before any file operations. Never clear the OS crash record. */
typedef unsigned long u32;
extern long xb_supexec(long (*fn)(void));
extern long gd_fopen(const char *, long);
extern long gd_fcreate(const char *, long);
extern long gd_fwrite(long, long, const void *);
extern long gd_fread(long, long, void *);
extern long gd_fclose(long);
extern long gd_frename(const char *, const char *);
extern long gd_cconws(const char *);

static u32 record[27];
static unsigned char buffer[sizeof record + 1];
/* The cartridge driver can read a whole path buffer from guest memory. */
static char target[256] = "A:\\CRASH000.BIN";
static char temp[256] = "A:\\CRASH000.TMP";

static long snapshot(void) {
    volatile const u32 *src;
    __asm__ volatile ("lea 0x380.w,%0" : "=a"(src));
    for (unsigned i = 0; i < 27; i++) record[i] = src[i];
    return 0;
}

/* 0 missing, 1 identical, 2 different. Propagate other GEMDOS errors. */
static long compare(const char *path) {
    long file = gd_fopen(path, 0);
    if (file == -33) return 0;
    if (file < 0) return file;
    long count = gd_fread(file, sizeof buffer, buffer);
    if (gd_fclose(file) < 0 || count < 0) return -1;
    if (count != sizeof record) return 2;
    for (unsigned i = 0; i < sizeof record; i++) {
        if (buffer[i] != ((const unsigned char *)record)[i]) return 2;
    }
    return 1;
}

static long save(void) {
    for (unsigned slot = 0; slot < 1000; slot++) {
        if (slot) {
            for (int digit = 10; digit >= 8; digit--) {
                if (++target[digit] <= '9') { temp[digit] = target[digit]; break; }
                temp[digit] = target[digit] = '0';
            }
        }
        long match = compare(target);
        if (match < 0) return -1;
        if (match == 1) return 0;
        if (match == 2) continue;
        long pending = compare(temp);
        if (pending < 0) return -1;
        if (pending == 2) continue; /* retain an interrupted or different write */
        if (!pending) {
            long file = gd_fcreate(temp, 0);
            if (file < 0) return -1;
            long count = gd_fwrite(file, sizeof record, record);
            if (gd_fclose(file) < 0 || count != sizeof record || compare(temp) != 1) return -1;
        }
        if (gd_frename(temp, target) < 0 || compare(target) != 1) return -1;
        gd_cconws(target);
        gd_cconws("\r\n");
        return 0;
    }
    return -1;
}

long main(void) {
    xb_supexec(snapshot);
    if (record[0] != 0x12345678UL) return 0;
    if (save() < 0) {
        gd_cconws("CRSAVE could not archive the TOS crash record on A:\r\n");
        return 1;
    }
    return 0;
}
