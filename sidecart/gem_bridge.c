/* A second USB namespace carries the resident GEM accessory's RC1 transactions.
   Expose just its inbox and the two products of an acknowledged capture. */
#include "diagnostics.h"
#include "gem_bridge.h"
#include "input_history.h"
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
static struct input_history inputs;

/* The other transport can ask for status after GEM has committed ACK.TXT
   but before the first caller has fetched it. Retain one such reply across
   the handoff. Never evict it during the client's 22-second retry window. */
static struct {
    char id[ID_LEN+1], batch[MAX_BATCH+1], reply[sizeof saved];
    unsigned batch_size, reply_size;
    uint32_t at;
} held;

void gem_guest_reset(void) {
    /* GEM restarted. Finish the old transaction locally, including any
       saved screen and key table. A late copy must not reach the new GEM. */
    if (held.reply_size && !input_retired(&inputs,held.id)) retire_input(&inputs,held.id);
    if (batch_size) retire_input(&inputs,current);
    current[0]=0;
    batch_size=saved_size=held.reply_size=0;
    waiting=available=0;
}

static int nibble(char c) {
    if (c >= '0' && c <= '9') return c-'0';
    if (c >= 'a' && c <= 'f') return c-'a'+10;
    return -1;
}

int gem_pending(uint32_t now) {
    return waiting && now-began < 20000u;
}

/* A single read with optional GEMDOS padding. A batch that also contains
   an input is never a read, regardless of its first command. */
static int single_read(const char *record, const char *command) {
    const char *body=strstr(record,"\r\n")+2;
    size_t len=strlen(command);
    return !strncmp(body,command,len) &&
        (!strcmp(body+len,"\r\n") || !strcmp(body+len,"\r\n "));
}

/* ACK.TXT is published by GEM by renaming its closed temporary file.
   A missing, locked, partial or older record is not a completion. */
static int read_completion(void) {
    int count=gem_read(GEM_ACK,0,0,saved,sizeof saved);
    if (count<=0) return count;
    unsigned head=(unsigned)strlen(expected);
    if ((unsigned)count<=head+4 || (unsigned)count>sizeof saved ||
        memcmp(saved,expected,head) || memcmp(saved+count-2,"\r\n",2)) return 0;
    const char *p=saved+head, *end=saved+count;
    if (!memcmp(p,"ok ",3)) p+=3;
    else if (!memcmp(p,"err ",4)) p+=4;
    else return 0;
    /* Require the three RC1 fields before accepting the header. GEM can
       pad its last line with a space for an even-sized GEMDOS transfer. */
    for (unsigned field=0;field<3;field++) {
        if (field<2 && p<end && *p=='-') p++;
        const char *first=p;
        while (p<end && *p>='0' && *p<='9') p++;
        if (p==first) return 0;
        if (field<2 && (p==end || *p++!=' ')) return 0;
    }
    if (p<end && *p==' ') p++;
    if (end-p<2 || memcmp(p,"\r\n",2)) return 0;
    return count;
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

    if (held.reply_size && !strcmp(id,held.id)) {
        if (size!=held.batch_size || memcmp(record,held.batch,size))
            return answer(out,id,"id-conflict",0,NULL,0);
        return answer(out,id,"ok",0,held.reply,held.reply_size);
    }
    if (strcmp(id,current)) {
        if (input_retired(&inputs,id)) return answer(out,id,"retired",0,NULL,0);
        int completed=0;
        if (gem_pending(now)) {
            /* Only a plain status request may collect an abandoned reply.
               Never let a click, key or mixed batch jump a pending caller. */
            if (!single_read(record,"hello"))
                return answer(out,id,"in-use",0,NULL,0);
            if (held.reply_size && now-held.at<22000u)
                return answer(out,id,"in-use",0,NULL,0);
            completed=read_completion();
            if (completed<0) return answer(out,id,"read-error",0,NULL,0);
            if (!completed) return answer(out,id,"in-use",0,NULL,0);
        }
        int stored=gem_store(record,size);
        diag_store(MAIL_GEM, id, stored);
        if (stored<0) return 0; /* handle open on Atari */
        if (!stored) return answer(out,id,"write-error",0,NULL,0);
        if (batch_size && !single_read(batch,"hello") && !single_read(batch,"shot") &&
            !single_read(batch,"crash")) retire_input(&inputs,current);
        if (completed) {
            memcpy(held.id,current,sizeof current);
            memcpy(held.batch,batch,batch_size);
            memcpy(held.reply,saved,(unsigned)completed);
            held.batch_size=batch_size;
            held.reply_size=(unsigned)completed;
            held.at=now;
        }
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
    int count=read_completion();
    if (count<0) return answer(out,id,"read-error",0,NULL,0);
    if (!count) return 0;
    saved_size=(unsigned)count;
    waiting=0;
    if (!memcmp(saved+head,"ok ",3)) {
        if (single_read(batch,"shot")) available=GEM_SCREEN;
        if (single_read(batch,"hello")) available=GEM_KEYS;
    }
    return answer(out,id,"ok",0,saved,saved_size);
}
