/* Check the on-disk file, then inspect the TEXT and DATA that GEMDOS loaded.
   Mode 3 keeps the loaded program and environment owned by this process.
   Terminating the checker releases both. The child never runs. */
#include "reference.h"

typedef unsigned char Byte;
typedef unsigned long U32;
extern long gd_fopen(const char *, long), gd_fclose(long);
extern long gd_fread(long, long, void *), gd_cconws(const char *), gd_cnecin(void);
extern long gd_pexec(long, const char *, const char *, const char *);
extern long gd_malloc(long);

static const char path[] = CHECK_PATH;
static _Alignas(2) Byte buffer[1024];
static U32 crc_table[16];

static void hex(U32 value) {
    char str[9];
    str[8] = 0;
    for (int i = 7; i >= 0; i--) {
        str[i] = "0123456789ABCDEF"[value & 15];
        value >>= 4;
    }
    gd_cconws(str);
}

static U32 crc_byte(U32 crc, Byte value) {
    crc ^= value;
    crc = (crc >> 4) ^ crc_table[crc & 15];
    return (crc >> 4) ^ crc_table[crc & 15];
}

static int check_disk(void) {
    long file = gd_fopen(path, 0);
    if (file < 0) {
        gd_cconws("Open failed: $"); hex(file);
        return 0;
    }
    U32 length = 0, crc = ~0UL;
    long n;
    while ((n = gd_fread(file, sizeof buffer, buffer)) > 0) {
        length += n;
        for (long i = 0; i < n; i++) crc = crc_byte(crc, buffer[i]);
    }
    long closed = gd_fclose(file);
    if (n < 0 || closed < 0) {
        gd_cconws("Disk I/O error: $"); hex(n < 0 ? n : closed);
        return 0;
    }
    gd_cconws("Disk CRC $"); hex(~crc);
    if (length != FILE_BYTES || ~crc != FILE_CRC) {
        gd_cconws("  expected $"); hex(FILE_CRC);
        gd_cconws("\r\nSize $"); hex(length); gd_cconws("  expected $"); hex(FILE_BYTES);
        return 0;
    }
    gd_cconws("  matches reference.\r\n");
    return 1;
}

static int check_loaded(void) {
    static const char tail[2] = {0, 0};
    long largest = gd_malloc(-1);
    gd_cconws("Largest free block $"); hex(largest); gd_cconws("\r\n");
    if (largest < 0 || (U32)largest < 256UL + TEXT_BYTES + DATA_BYTES + BSS_BYTES) {
        gd_cconws("Insufficient memory for this program.");
        return 0;
    }
    long loaded = gd_pexec(3, path, tail, 0);
    if (loaded <= 0) {
        gd_cconws("GEMDOS load failed: $"); hex(loaded);
        return 0;
    }
    const U32 *basepage = (const U32 *)loaded;
    U32 base = basepage[2], length = TEXT_BYTES + DATA_BYTES;
    gd_cconws("Loaded TEXT base $"); hex(base); gd_cconws("\r\n");
    if (basepage[0] != (U32)loaded || base != (U32)loaded + 256 ||
        basepage[3] != TEXT_BYTES || basepage[4] != base + TEXT_BYTES ||
        basepage[5] != DATA_BYTES || basepage[6] != base + length ||
        basepage[7] != BSS_BYTES || basepage[1] < base ||
        basepage[1] - base < length + BSS_BYTES) {
        gd_cconws("Unexpected GEMDOS basepage layout.");
        return 0;
    }
    const volatile Byte *bytes = (const volatile Byte *)base;
    const U32 *fix = fixups;
    U32 crc = ~0UL, word = 0, pending = 0, failures = 0;
    for (U32 i = 0; i < length; i++) {
        Byte value;
        if (i == *fix) {
            word = ((U32)bytes[i] << 24 | (U32)bytes[i+1] << 16 |
                    (U32)bytes[i+2] << 8 | bytes[i+3]) - base;
            pending = 4;
            fix++;
        }
        if (pending) {
            value = word >> 24;
            word <<= 8;
            pending--;
        } else {
            value = bytes[i];
        }
        crc = crc_byte(crc, value);
        if ((i+1) % BLOCK_BYTES == 0 || i+1 == length) {
            if (~crc != blocks[i / BLOCK_BYTES]) {
                if (!failures) {
                    gd_cconws("First differing block at $"); hex(base + i / BLOCK_BYTES * BLOCK_BYTES);
                    gd_cconws("\r\nProgram offset $"); hex(i / BLOCK_BYTES * BLOCK_BYTES);
                    gd_cconws("  CRC $"); hex(~crc);
                    gd_cconws("\r\nExpected CRC $"); hex(blocks[i / BLOCK_BYTES]);
                }
                failures++;
            }
            crc = ~0UL;
        }
    }
    if (failures) {
        gd_cconws("\r\nMismatching blocks $"); hex(failures);
        return 0;
    }
    gd_cconws("PASS: loaded TEXT and DATA match.");
    return 1;
}

long main(void *unused) {
    (void)unused;
    for (U32 i = 0; i < 16; i++) {
        U32 c = i;
        for (int bit = 0; bit < 4; bit++) c = (c >> 1) ^ ((c & 1) ? 0xedb88320UL : 0);
        crc_table[i] = c;
    }
    gd_cconws("\033EStudio load check: " CHECK_PATH "\r\n");
    int ok = check_disk() && check_loaded();
    gd_cconws("\r\nPress a key to return to GEM.\r\n");
    gd_cnecin();
    return ok ? 0 : 1;
}
