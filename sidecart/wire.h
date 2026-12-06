#ifndef VS_CONTROL_WIRE_H
#define VS_CONTROL_WIRE_H

/* A newline commits one canonical JSON request. Both processors validate it. */
#define VS_PREFIX "{\"v\":1,\"id\":\""
#define VS_ID_LEN 16
#define VS_OP_FIELD "\",\"op\":\""
#define VS_ID_POS (sizeof(VS_PREFIX)-1)
#define VS_OP_POS (VS_ID_POS + VS_ID_LEN + sizeof(VS_OP_FIELD)-1)
#define VS_REQUEST_SIZE 80
#define VS_REPLY_CAP 400
#define VS_FRAME_CHUNK 128
#define VS_FRAME_BYTES 32000
#define VS_FRAME_FILE "FRAME.BIN"

static inline int vs_equal(const char *a, const char *b, unsigned count) {
    while (count--) if (*a++ != *b++) return 0;
    return 1;
}

static inline int vs_request(const char *s, unsigned n, int args[4]) {
    if (n < VS_OP_POS+4 || n > VS_REQUEST_SIZE ||
        !vs_equal(s, VS_PREFIX, VS_ID_POS) ||
        !vs_equal(s+VS_ID_POS+VS_ID_LEN, VS_OP_FIELD, sizeof(VS_OP_FIELD)-1)) return 0;
    for (unsigned i=0; i<VS_ID_LEN; i++) {
        char c=s[VS_ID_POS+i];
        if ((c<'0' || c>'9') && (c<'a' || c>'f')) return 0;
    }
    int op=s[VS_OP_POS];
    unsigned count;
    switch(op) {
    case 'S':case 'T':case 'A':case 'I':case 'G':count=0;break;
    case 'F':case 'K':case 'J':case 'B':count=1;break;
    case 'H':case 'M':case 'U':case 'C':count=2;break;
    case 'D':count=4;break;
    default:return 0;
    }
    unsigned at=VS_OP_POS+1;
    if (!count) return n==at+3 && vs_equal(s+at,"\"}\n",3) ? op : 0;
    const char field[]="\",\"args\":[";
    if (at+sizeof(field)-1>=n || !vs_equal(s+at,field,sizeof(field)-1)) return 0;
    at+=sizeof(field)-1;
    for (unsigned i=0;i<count;i++) {
        if (at>=n || s[at]<'0' || s[at]>'9') return 0;
        unsigned first=at;
        int value=0;
        while (at<n && s[at]>='0' && s[at]<='9') {
            if (at-first>=3) return 0;
            value=value*10+s[at++]-'0';
        }
        if (at-first>1 && s[first]=='0') return 0;
        int limit=op=='F'?15:op=='K'?255:op=='J'?31:op=='B'?VS_FRAME_BYTES/VS_FRAME_CHUNK-1:
                  (i%2?199:639);
        if ((op=='J' && !value) || value>limit || at>=n || s[at++]!=(i+1==count?']':',')) return 0;
        args[i]=value;
    }
    return n==at+2 && vs_equal(s+at,"}\n",2) ? op : 0;
}
#endif
