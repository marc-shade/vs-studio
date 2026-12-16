/* TOS loader test for a disposable 1 MB Hatari machine only.
 * Run real programs in order. Only the resident child keeps a 4096-byte TPA.
 * The leaf programs use Pterm and Pterm0. The intermediate child calls one
 * of them and returns a distinct value to the parent.
 */
extern long gd_pexec(long, const char *, const char *, const char *);
extern long gd_malloc(long);
extern long gd_fcreate(const char *, long);
extern long gd_fwrite(long, long, const void *);
extern long gd_fclose(long);

static const char tail[2] = {0, 0};

#ifdef NEST
int main(void) {
    long rc = gd_pexec(0, PREFIX "LEAF.BIN", tail, 0);
    return rc == 23 ? 61 : 62;
}
#else
static char result[512];
static unsigned int size;

static void add(unsigned long v) {
    if (size > 1) result[size++] = ',';
    result[size++] = '"';
    for (int i = 28; i >= 0; i -= 4)
        result[size++] = "0123456789abcdef"[(v >> i) & 15];
    result[size++] = '"';
}

static void measure(const char *child) {
    add((unsigned long)gd_pexec(0, child, tail, 0));
    add((unsigned long)gd_malloc(-1));
}

int main(void) {
    result[size++] = '[';
    add((unsigned long)gd_malloc(-1));
    measure(PREFIX "LEAF.BIN");
    measure(PREFIX "ZERO.BIN");
    measure(PREFIX "HOLD.BIN");
    for (int i = 0; i < 3; i++) measure(PREFIX "LEAF.BIN");
#ifdef CHAIN
    measure(PREFIX "NEST.BIN");
    measure(PREFIX "ZERO.BIN");
#endif
    result[size++] = ']';
    result[size++] = '\n';
    long fd = gd_fcreate(PREFIX "LIFETIME.JSN", 0);
    if (fd < 0) return 93;
    long wrote = gd_fwrite(fd, (long)size, result);
    long closed = gd_fclose(fd);
    return wrote == (long)size && !closed ? 77 : 94;
}
#endif
