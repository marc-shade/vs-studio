/* A second USB namespace carries the resident GEM accessory's RC1 transactions.
   Expose just its inbox and the two products of an acknowledged capture. */
#include "diagnostics.h"
#include "gem_bridge.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define ID_LEN 16
#define MAX_BATCH 224
static const char prefix[] = "{\"gem\":\"";
static const char digits[] = "0123456789abcdef";
static char current[ID_LEN+1], batch[MAX_BATCH+1], expected[40], saved[256];
static unsigned batch_size, saved_size;
static int waiting, available;
static uint32_t began;

static int nibble(char c) {
    if (c >= '0' && c <= '9') return c-'0';
    if (c >= 'a' && c <= 'f') return c-'a'+10;
    return -1;
}

int gem_pending(uint32_t now) {
    return waiting && now-began < 20000u;
}

static int answer(char *out, const char *id, const char *result,
                  unsigned part, const char *bytes, unsigned size) {
    int n = snprintf(out, GEM_OUTPUT_CAP, "{\"gem\":\"%s\",\"result\":\"%s\",\"part\":%u,\"hex\":\"", id, result, part);
    for (unsigned i=0; i<size; ++i) {
        unsigned c=(unsigned char)bytes[i];
        out[n++]=digits[c>>4];
        out[n++]=digits[c&15];
    }
    memcpy(out+n,"\"}\n",3);
    return n+3;
}

int gem_line(const char *line, unsigned n, uint32_t now, char *out) {
    unsigned at=sizeof(prefix)-1;
    if (n>GEM_LINE_CAP || n<at+ID_LEN+10 || memcmp(line,prefix,at)) return 0;
    char id[ID_LEN+1];
    memcpy(id,line+at,ID_LEN);
    id[ID_LEN]=0;
    for (unsigned i=0; i<ID_LEN; ++i) if (nibble(id[i])<0) return 0;
    at+=ID_LEN;
    const char *field=line+at;
    unsigned left=n-at;
    const char cmd[]="\",\"cmd\":\"";
    if (left<sizeof(cmd)-1 || memcmp(field,cmd,sizeof(cmd)-1)) {
        const char screen[]="\",\"get\":\"screen\",\"part\":";
        const char keys[]="\",\"get\":\"keys\",\"part\":";
        int file;
        unsigned total, pos;
        if (left>sizeof(screen) && !memcmp(field,screen,sizeof(screen)-1)) {
            file=GEM_SCREEN; total=32034; pos=sizeof(screen)-1;
        } else if (left>sizeof(keys) && !memcmp(field,keys,sizeof(keys)-1)) {
            file=GEM_KEYS; total=384; pos=sizeof(keys)-1;
        } else return answer(out,id,"invalid",0,NULL,0);
        unsigned part=0, start=pos;
        while (pos<left && field[pos]>='0' && field[pos]<='9' && pos-start<3)
            part=10*part+(unsigned)(field[pos++]-'0');
        if (pos==start || pos+2!=left || memcmp(field+pos,"}\n",2) || part*GEM_PART>=total)
            return answer(out,id,"invalid",part,NULL,0);
        if (strcmp(id,current) || available!=file) return answer(out,id,"stale",part,NULL,0);
        unsigned size=total-part*GEM_PART;
        if (size>GEM_PART) size=GEM_PART;
        char data[GEM_PART];
        if (gem_read(file,total,part*GEM_PART,data,size)!=(int)size)
            return answer(out,id,"read-error",part,NULL,0);
        return answer(out,id,"ok",part,data,size);
    }
    at+=sizeof(cmd)-1;
    if (n<at+3 || memcmp(line+n-3,"\"}\n",3)) return answer(out,id,"invalid",0,NULL,0);
    unsigned hex_size=n-at-3, size=hex_size/2;
    if (hex_size%2 || !size || size>MAX_BATCH) return answer(out,id,"invalid",0,NULL,0);
    char record[MAX_BATCH+1], header[40];
    for (unsigned i=0; i<size; ++i) {
        int a=nibble(line[at+2*i]), b=nibble(line[at+2*i+1]);
        if (a<0 || b<0 || !(a|b)) return answer(out,id,"invalid",0,NULL,0);
        record[i]=(char)(16*a+b);
    }
    record[size]=0;
    unsigned long seq=strtoul(id+8,NULL,16);
    int head=snprintf(header,sizeof header,"RC1 %.8s %lu ",id,seq);
    if (seq>999999999 || strncmp(record,header,(size_t)head) || !strstr(record,"\r\n"))
        return answer(out,id,"invalid",0,NULL,0);

    if (strcmp(id,current)) {
        if (gem_pending(now)) return answer(out,id,"in-use",0,NULL,0);
        int stored=gem_store(record,size);
        diag_store(MAIL_GEM, id, stored);
        if (stored<0) return 0; /* handle open on Atari */
        if (!stored) return answer(out,id,"write-error",0,NULL,0);
        memcpy(current,id,sizeof id);
        memcpy(batch,record,size+1);
        memcpy(expected,header,(unsigned)head+1);
        batch_size=size;
        saved_size=0;
        available=0;
        waiting=1;
        began=now;
    } else if (size!=batch_size || memcmp(record,batch,size)) {
        return answer(out,id,"id-conflict",0,NULL,0);
    }
    if (saved_size) return answer(out,id,"ok",0,saved,saved_size);
    if (!gem_pending(now)) return answer(out,id,"expired",0,NULL,0);
    int count=gem_read(GEM_ACK,0,0,saved,sizeof saved);
    if (count<0) return answer(out,id,"read-error",0,NULL,0);
    if (count<=head+2 || memcmp(saved,expected,(unsigned)head) || memcmp(saved+count-2,"\r\n",2)) return 0;
    saved_size=(unsigned)count;
    waiting=0;
    if (!memcmp(saved+head,"ok ",3)) {
        const char *body=strstr(batch,"\r\n")+2;
        if (!strcmp(body,"shot\r\n") || !strcmp(body,"shot\r\n ")) available=GEM_SCREEN;
        if (!strcmp(body,"hello\r\n") || !strcmp(body,"hello\r\n ")) available=GEM_KEYS;
    }
    return answer(out,id,"ok",0,saved,saved_size);
}
