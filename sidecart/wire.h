#ifndef VS_CONTROL_WIRE_H
#define VS_CONTROL_WIRE_H

/* The host emits this canonical JSON subset so both small processors can
   validate the entire request before dispatch. A newline commits the record. */
#define VS_PREFIX "{\"v\":1,\"id\":\""
#define VS_ID_LEN 16
#define VS_OP_FIELD "\",\"op\":\""
#define VS_ID_POS (sizeof(VS_PREFIX)-1)
#define VS_OP_POS (VS_ID_POS + VS_ID_LEN + sizeof(VS_OP_FIELD)-1)
#define VS_REQUEST_SIZE (VS_OP_POS + 4)
#define VS_REPLY_CAP 160

static inline int vs_equal(const char *a, const char *b, unsigned count) {
    while (count--) if (*a++ != *b++) return 0;
    return 1;
}

static inline int vs_request(const char *s, unsigned n) {
    if (n != VS_REQUEST_SIZE || !vs_equal(s, VS_PREFIX, VS_ID_POS)
        || !vs_equal(s+VS_ID_POS+VS_ID_LEN, VS_OP_FIELD, sizeof(VS_OP_FIELD)-1)
        || !vs_equal(s+VS_OP_POS+1, "\"}\n", 3)) return 0;
    for (unsigned i=0; i<VS_ID_LEN; i++) {
        char c=s[VS_ID_POS+i];
        if ((c<'0' || c>'9') && (c<'a' || c>'f')) return 0;
    }
    char op=s[VS_OP_POS];
    return op=='S' || op=='T' || op=='A' ? op : 0;
}
#endif
