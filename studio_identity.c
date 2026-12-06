#include "studio.h"

extern long xb_supexec(long (*fn)(void)),studio_tick(void);
extern int protocol_revision,device;

const char *identity_model="Unchecked";
int identity_device=-1,identity_ms=-1;
static Tick started,first_reply;
static int queued,listening,broadcast,found,ambiguous;
static unsigned generation;
static Byte chosen[15];
static int chosen_size,chosen_ms;
static char unknown[38];

static const char *model_name(const Byte *p) {
    if (p[4]!=0x41 || p[6]!=1 || p[7] || p[8]) return 0;
    switch (p[5]) {
    case 0x0e: return "VS-1680";
    case 0x14: return "VS-880EX";
    case 0x29: return "VSR-880";
    case 0x2a: return "VS-1880 / VS-1824";
    case 0x2f: return "VS-890";
    case 0x40: return "VS-2480 family";
    case 0x61: return "VS-2400CD";
    case 0x70: return "VS-2000 family";
    }
    return 0;
}
static char *hexbyte(char *p,Byte b) {
    const char hex[]="0123456789ABCDEF";
    *p++=hex[b>>4];*p++=hex[b&15];return p;
}
static const char *raw_model(const Byte *p) {
    char *out=unknown;
    const char *prefix=p[4]==0x41?"Roland ":"Mfr ";
    while (*prefix) *out++=*prefix++;
    int family=p[4]?5:7;
    if (p[4]!=0x41) {
        for (int i=4;i<family;i++) out=hexbyte(out,p[i]);
        *out++=' ';
    }
    out=hexbyte(out,p[family]);out=hexbyte(out,p[family+1]);*out++='/';
    out=hexbyte(out,p[family+2]);out=hexbyte(out,p[family+3]);*out=0;
    return unknown;
}
void identity_begin(int all) {
    listening=0;queued=1;broadcast=all;found=ambiguous=0;
    identity_device=identity_ms=-1;
    identity_model="Listening...";
    protocol_revision++;
}
void identity_input_drained(void) {
    if (!queued) return;
    _Alignas(2) Byte request[]={240,126,broadcast?127:device,6,1,247};
    queued=0;listening=1;generation++;
    started=xb_supexec(studio_tick);
    midi_write(5,request);
}
unsigned identity_generation(void) {return generation;}
/* SysEx parser supplies a completed frame without F0/F7 or realtime bytes. */
void identity_receive(const Byte *p,int size) {
    if (!listening || size<5 || p[0]!=126 || p[1]>=127 || p[2]!=6 || p[3]!=2 ||
        size!=(p[4]?13:15) || (!broadcast && p[1]!=device)) return;
    Tick now=xb_supexec(studio_tick);
    if (now-started>=400) return;
    if (found) {
        int same=size==chosen_size;
        for (int i=1;same && i<size;i++) if (p[i]!=chosen[i]) same=0;
        if (same) return;
        ambiguous=1;
        return;
    } else first_reply=now;
    found=1;chosen_size=size;chosen_ms=(int)(now-started)*5;
    for (int i=0;i<size;i++) chosen[i]=p[i];
}
/* Return a new target only for a solicited, unambiguous 1680-profile reply. */
int identity_tick(Tick now) {
    if (!listening) return -1;
    if (!found && now-started<400) return -1;
    if (found && broadcast && now-first_reply<40) return -1;
    listening=0;protocol_revision++;
    if (!found) {identity_model="No reply";return -1;}
    if (ambiguous) {identity_model="Multiple devices";return -1;}
    identity_model=model_name(chosen);
    if (!identity_model) identity_model=raw_model(chosen);
    identity_device=chosen[1];identity_ms=chosen_ms;
    if (broadcast && chosen[4]==0x41 && chosen[5]==0x0e && chosen[6]==1 &&
        !chosen[7] && !chosen[8]) return identity_device;
    return -1;
}
