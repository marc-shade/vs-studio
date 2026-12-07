#include "diagnostics.h"
#include "bridge.h"
#include <string.h>

static char current[VS_REQUEST_SIZE];
static unsigned current_size;
static uint32_t received;
static int waiting;

int vs_bridge_pending(uint32_t now) {
    /* A session overwrite can spend several seconds rotating its floppy backup. */
    int op=current[VS_OP_POS];
    unsigned limit=(op=='S' || op=='T' || op=='A' || op=='I')?5000u:30000u;
    return waiting && (uint32_t)(now-received)<limit;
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
    int args[4];
    int op=vs_request(line,n,args);
    if (!op) return 0;
    if (op=='B') {
        /* Each block is pinned to the ID of a completed screen capture. */
        if (!current_size || current[VS_OP_POS]!='G' || waiting ||
            !vs_equal(current+VS_ID_POS,line+VS_ID_POS,VS_ID_LEN))
            return error_reply(line,"stale-frame",reply);
        unsigned char block[VS_FRAME_CHUNK];
        if (!vs_read_frame(line+VS_ID_POS,args[0],block))
            return error_reply(line,"frame-read-error",reply);
        int len=error_reply(line,"ok",reply)-2;
        char *p=reply+len;
        const char field[]=",\"block\":";
        memcpy(p,field,sizeof(field)-1);p+=sizeof(field)-1;
        unsigned index=args[0];
        if(index>=100) *p++='0'+index/100;
        if(index>=10) *p++='0'+index/10%10;
        *p++='0'+index%10;
        const char data[]=",\"hex\":\"";
        memcpy(p,data,sizeof(data)-1);p+=sizeof(data)-1;
        const char hex[]="0123456789abcdef";
        for(unsigned i=0;i<sizeof block;i++) {
            *p++=hex[block[i]>>4];*p++=hex[block[i]&15];
        }
        memcpy(p,"\"}\n",3);
        return (int)(p-reply)+3;
    }
    int same=n==current_size && vs_equal(line,current,n);
    if (!same) {
        if (vs_equal(current+VS_ID_POS,line+VS_ID_POS,VS_ID_LEN))
            return error_reply(line,"id-conflict",reply);
        if (vs_bridge_pending(now))
            return error_reply(line,"in-use",reply);
        int stored=vs_write_request(line,n);
        diag_store(MAIL_STUDIO, line+VS_ID_POS, stored);
        if (stored<0) return 0;
        if (!stored) return error_reply(line,"write-error",reply);
        memcpy(current,line,n);
        current_size=n;
        received=now;
        waiting=1;
    }
    int size=vs_read_reply(reply,VS_REPLY_CAP);
    if (size<0) return error_reply(line,"read-error",reply);
    unsigned prefix=VS_ID_POS+VS_ID_LEN;
    if ((unsigned)size<=prefix+2 || size>VS_REPLY_CAP || reply[size-2]!='}' ||
        reply[size-1]!='\n' || !vs_equal(reply,line,prefix)) {
        if (waiting && !vs_bridge_pending(now)) return error_reply(line,"expired",reply);
        return 0;
    }
    waiting=0;
    return size;
}
