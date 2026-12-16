/* Load three programs in a row without executing their text. The first has a
   small data segment, the second is absolute, the third needs relocation. */
extern long gd_pexec(long, const char *, const char *, const char *);
extern long free_block(void *);
extern long gd_cconws(const char *);

typedef unsigned long U32;
typedef unsigned char Byte;
static volatile struct {
    U32 tag;
    U32 text[3];
    U32 value[3];
    U32 result;
} seen;

static const char path0[] = PREFIX "YDATA.PRG";
static const char path1[] = PREFIX "ZABS.PRG";
static const char path2[] = PREFIX "ZREL.PRG";
static const char tail[2] = {0, 0};

static int load(const char *path, int i) {
    long loaded = gd_pexec(3, path, tail, 0);
    if (loaded <= 0) return 30 + i;
    const U32 *pd = (const U32 *)loaded;
    const volatile Byte *text = (const volatile Byte *)pd[2];
    void *env = (void *)pd[11];
    if (pd[0] != (U32)loaded || pd[2] != (U32)loaded + 256 || pd[3] != 8)
        return 40 + i;
    seen.text[i] = pd[2];
    seen.value[i] = ((U32)text[2] << 24) | ((U32)text[3] << 16) |
                    ((U32)text[4] << 8) | text[5];
    if (!i && (pd[5] != 8 || pd[4] != pd[2] + 8 ||
               *(const volatile U32 *)pd[4] != 2)) return 50;
    if (free_block((void *)loaded) < 0) return 60 + i;
    if (env && free_block(env) < 0) return 70 + i;
    return 0;
}

static int probe(void) {
    int rc = load(path0, 0);
    if (rc) return rc;
    rc = load(path1, 1);
    if (rc) return rc;
    rc = load(path2, 2);
    if (rc) return rc;
    if (seen.text[0] != seen.text[1]) return 81;
    if (seen.value[0] != 0x10) return 82;
    if (seen.value[2] != seen.text[2] + 0x10) return 83;
    if (seen.value[1] == seen.text[1] + 0x10) return 84;
    return seen.value[1] == 0x10 ? 23 : 85;
}

int main(void) {
    int rc = probe();
    seen.result = (U32)rc;
    seen.tag = 0x41425350;
    gd_cconws(rc == 23 ? "Pexec comparison OK\r\n" : "Pexec comparison failed\r\n");
    return rc;
}
