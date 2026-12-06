/* Diagnostic build only. Buffer MIDI and input observations in RAM so the
   floppy drive stays idle during the capture. Write a new JSON file per run. */
#include "studio.h"

extern Byte mixer[16][128];
extern int protocol_revision,playing,waiting_clock,vs_moving;
extern long xb_supexec(long (*fn)(void)),studio_tick(void);
extern char _start[];

enum { RX=1, RQ1, INPUT, KEY, TX };
enum { CAPTURE_TICKS=3600, BUFFER_SIZE=98304 };
static Byte data[BUFFER_SIZE],crash_area[108];
static long used,last,dropped;
static int active,have_input,loops;
static Byte previous[8];
static Tick start,tick,last_sample;
static char final[]="MIX00.JSN",temp[]="MIX00.TMP";
static char status[]="MIX00.JSN saved. Press L for another 18-second trace.";

static long read_crash(void) {
    const volatile Byte *area;
    __asm__ volatile ("lea 0x380.w,%0" : "=a"(area));
    for(int i=0;i<108;i++) crash_area[i]=area[i];
    return 0;
}
void mixtrace_start(void) {
    if(active) return;
    used=dropped=0;last=-1;have_input=loops=0;
    xb_supexec(read_crash);
    start=tick=last_sample=xb_supexec(studio_tick);
    active=1;notice="Capturing MIDI and Atari inputs for 18 seconds.";protocol_revision++;
}
static void append(int kind,int value) {
    unsigned age=(unsigned)(tick-start);
    if(!active || active==2) return;
    if(last<0 || data[last]!=kind || data[last+1]!=(Byte)(age>>8) ||
       data[last+2]!=(Byte)age || data[last+3]==255) {
        if(used+5>BUFFER_SIZE) {dropped++;return;}
        last=used;
        data[used++]=kind;data[used++]=age>>8;data[used++]=age;data[used++]=0;
    }
    if(used==BUFFER_SIZE) {dropped++;return;}
    data[used++]=value;data[last+3]++;
}
void mixtrace_rx(int value) {append(RX,value);}
void mixtrace_tx(long end,const Byte *p) {
    int kind=end==13 && p[0]==240 && p[1]==65 && p[5]==17?RQ1:TX;
    for(long i=0;i<=end;i++) append(kind,p[i]);
}
void mixtrace_key(int raw) {append(KEY,raw>>8);append(KEY,raw);}
void mixtrace_input(Tick now,const short *m,int joy,int edges,int page) {
    if(active!=1) return;
    tick=now;
    Byte sample[8]={m[0]>>8,m[0],m[1]>>8,m[1],m[2],joy,edges,page};
    if(loops<65535) loops++;
    int changed=!have_input || now-last_sample>=200;
    for(int i=0;i<8;i++) if(previous[i]!=sample[i]) changed=1;
    if(!changed) return;
    last=-1;
    for(int i=0;i<8;i++) {append(INPUT,sample[i]);previous[i]=sample[i];}
    append(INPUT,loops>>8);append(INPUT,loops);
    have_input=1;last_sample=now;loops=0;
}

static char out[1024];
static int length,failed;
static long handle;
static void flush(void) {
    if(!failed && length && gd_fwrite(handle,length,out)!=length) failed=1;
    length=0;
}
static void put(int c) {if(length==(int)sizeof out) flush();out[length++]=c;}
static void word(const char *s) {while(*s) put(*s++);}
static void decimal(unsigned long n) {
    char digits[10];int i=0;
    do {digits[i++]='0'+n%10;n/=10;} while(n);
    while(i) put(digits[--i]);
}
static void hex(int b) {const char h[]="0123456789abcdef";put(h[(b>>4)&15]);put(h[b&15]);}
static int available(const char *name) {
    long f=gd_fopen(name,0);
    if(f>=0) {gd_fclose(f);return 0;}
    return f==-33?1:-1;
}
static int open_output(void) {
    for(int i=1;i<=99;i++) {
        final[3]=temp[3]='0'+i/10;final[4]=temp[4]='0'+i%10;
        int a=available(final),b=available(temp);
        if(a<0 || b<0) return 0;
        if(a && b) {
            handle=gd_fcreate(temp,0);
            return handle>=0;
        }
    }
    return 0;
}
static int save(void) {
    if(!open_output()) return 0;
    length=failed=0;
    word("{\"version\":1,\"hz\":200,\"text_base\":");decimal((unsigned long)_start);
    word(",\"elapsed\":");decimal(tick-start);
    word(",\"dropped_bytes\":");decimal(dropped);
    word(",\"tos_crash_area\":\"");
    for(int i=0;i<108;i++) hex(crash_area[i]);
    word("\",\"mixer\":[");
    const Byte cc[]={7,10,68,70};
    for(int g=0;g<4;g++) {
        if(g) put(',');
        put('[');
        for(int i=0;i<(g<2?16:10);i++) {
            if(i) put(',');
            if(mixer[i][cc[g]]==255) word("null");else decimal(mixer[i][cc[g]]);
        }
        put(']');
    }
    word("],\"events\":[");
    for(long off=0;off<used;) {
        if(off) put(',');
        int kind=data[off],n=data[off+3];
        word("\n[");decimal(((unsigned)data[off+1]<<8)|data[off+2]);
        word(",\"");word(kind==RX?"rx":kind==RQ1?"rq1":kind==INPUT?"input":kind==KEY?"key":"tx");
        word("\",\"");off+=4;
        for(int i=0;i<n;i++) hex(data[off++]);
        word("\"]");
    }
    word("]}\n");flush();
    if(gd_fclose(handle)<0 || failed || gd_frename(temp,final)<0) return 0;
    status[3]=final[3];status[4]=final[4];return 1;
}
void mixtrace_finish(void) {
    if(!active) return;
    active=0;
    notice=save()?status:"Trace save failed. Check disk space and write protection.";
    protocol_revision++;
}
void mixtrace_poll(Tick now) {
    if(active==1 && now-start>=CAPTURE_TICKS) {
        tick=now;active=2;
        if(playing || waiting_clock || vs_moving) {
            notice="Trace captured. Stop transport to save it.";protocol_revision++;
        }
    }
    if(active==2 && !playing && !waiting_clock && !vs_moving) mixtrace_finish();
}
