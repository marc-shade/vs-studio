#include "bridge.h"
#include <string.h>

static char current[VS_REQUEST_SIZE];
static uint32_t received;
static int waiting;

int vs_bridge_pending(uint32_t now) {
    return waiting && (uint32_t)(now-received)<5000;
}

static int error_reply(const char *request,const char *message,char *reply) {
    unsigned prefix=VS_ID_POS+VS_ID_LEN;
    memcpy(reply,request,prefix);
    strcpy(reply+prefix,"\",\"result\":\"");
    strcat(reply,message);
    strcat(reply,"\"}\n");
    return (int)strlen(reply);
}

int vs_bridge_line(const char *line,unsigned n,uint32_t now,char reply[VS_REPLY_CAP]) {
    if (!vs_request(line,n)) return 0;
    int same=vs_equal(line,current,n);
    if (!same) {
        if (vs_equal(current+VS_ID_POS,line+VS_ID_POS,VS_ID_LEN))
            return error_reply(line,"id-conflict",reply);
        if (vs_bridge_pending(now))
            return error_reply(line,"in-use",reply);
        int stored=vs_write_request(line,n);
        if (stored<0) return 0;
        if (!stored) return error_reply(line,"write-error",reply);
        memcpy(current,line,n);
        received=now;
        waiting=1;
    } else if (waiting && !vs_bridge_pending(now)) {
        return error_reply(line,"expired",reply);
    }
    int size=vs_read_reply(reply,VS_REPLY_CAP);
    if (size<0) return error_reply(line,"read-error",reply);
    unsigned prefix=VS_ID_POS+VS_ID_LEN;
    if ((unsigned)size<=prefix+2 || size>VS_REPLY_CAP || reply[size-2]!='}' ||
        reply[size-1]!='\n' || !vs_equal(reply,line,prefix)) return 0;
    waiting=0;
    return size;
}
