#include "studio.h"
#include "sidecart/wire.h"

#define READY VS_CONTROL_DRIVE ":\\VSCTRL\\READY.VS1"
#define REQUEST VS_CONTROL_DRIVE ":\\VSCTRL\\REQUEST.JSN"
#define REPLY VS_CONTROL_DRIVE ":\\VSCTRL\\REPLY.JSN"

static char last_id[VS_ID_LEN];
static _Alignas(2) char reply[VS_REPLY_CAP];
static long reply_size;
static int enabled;
static Tick next_poll;

/* No filesystem polling unless the operator selected the control build and
   its mailbox was present at launch. Never dispatch a pre-launch request. */
static long read_request(char *buf) {
    long h=gd_fopen(REQUEST,0);
    if (h<0) return h;
    long n=gd_fread(h,VS_REQUEST_SIZE+1,buf);
    if (gd_fclose(h)<0) return -1;
    return n;
}

void studio_control_open(void) {
    _Alignas(2) char buf[VS_REQUEST_SIZE+1];
    long h=gd_fopen(READY,0);
    if (h<0) return;
    long n=gd_fread(h,5,buf);
    enabled=gd_fclose(h)==0 && n==4 && vs_equal(buf,"VS1\n",4);
    if (!enabled) return;
    n=read_request(buf);
    int args[4];
    if (n>=0 && vs_request(buf,n,args))
        for (unsigned i=0; i<VS_ID_LEN; i++) last_id[i]=buf[VS_ID_POS+i];
}

static void publish(void) {
    long h=gd_fcreate(REPLY,0);
    if (h<0) return;
    long n=gd_fwrite(h,reply_size,reply);
    if (gd_fclose(h)==0 && n==reply_size) reply_size=0;
}

static char *add(char *p,const char *s) {
    while (*s) *p++=*s++;
    return p;
}

static char *number_field(char *p,const char *key,int value) {
    p=add(p,key);
    if (value>=10) *p++='0'+value/10;
    *p++='0'+value%10;
    return p;
}

static int write_frame(const char *id) {
    long f=gd_fcreate(VS_CONTROL_DRIVE ":\\VSCTRL\\" VS_FRAME_FILE,0);
    if(f<0) return 0;
    /* A GEMDOS transfer may require a word-aligned buffer. */
    _Alignas(2) char header[VS_ID_LEN];
    for(unsigned i=0;i<VS_ID_LEN;i++) header[i]=id[i];
    int ok=gd_fwrite(f,sizeof header,header)==sizeof header;
    const Byte *frame=(const Byte *)studio_frame();
    for(unsigned pos=0;ok && pos<VS_FRAME_BYTES;pos+=2000) {
        ok=gd_fwrite(f,2000,frame+pos)==2000;
        buffer_midi_input();
    }
    return gd_fclose(f)==0 && ok;
}
static char *add_notice(char *p) {
    p=add(p,",\"notice\":\"");
    for(const char *s=notice;s && *s && p<reply+VS_REPLY_CAP-5;s++) {
        if(*s=='"' || *s=='\\') *p++='\\';
        *p++=(unsigned char)*s>=32 && (unsigned char)*s<127?*s:'?';
    }
    *p++='"';
    return p;
}
void studio_control_poll(Tick now,int pressed) {
    if (!enabled || (long)(now-next_poll)<0) return;
    next_poll=now+50; /* 200 Hz TOS clock */
    if (reply_size) {publish();return;}
    _Alignas(2) char buf[VS_REQUEST_SIZE+1];
    long n=read_request(buf);
    int args[4]={0};
    int op=n>=0 ? vs_request(buf,n,args) : 0;
    if (!op || op=='B' || vs_equal(last_id,buf+VS_ID_POS,VS_ID_LEN)) return;
    StudioControlState state;
    int accepted=studio_control_action(op,args,pressed,&state,now);
    int frame_error=op=='G' && !write_frame(buf+VS_ID_POS);
    char *p=add(reply,VS_PREFIX);
    for (unsigned i=0;i<VS_ID_LEN;i++) *p++=last_id[i]=buf[VS_ID_POS+i];
    p=add(p,frame_error?"\",\"result\":\"frame-write-error\"":accepted?"\",\"result\":\"ok\"":"\",\"result\":\"busy\"");
    p=number_field(p,",\"page\":",state.page);
    p=number_field(p,",\"desk\":",state.desk);
    p=number_field(p,",\"strip\":",state.strip);
    p=number_field(p,",\"bank\":",state.bank);
    p=number_field(p,",\"track\":",state.track);
    if(op!='S' && op!='T' && op!='A') {
        p=number_field(p,",\"pending\":",state.pending);
        p=number_field(p,",\"playing\":",state.playing);
        p=number_field(p,",\"recording_requested\":",state.recording_requested);
        p=number_field(p,",\"audio_waiting\":",state.audio_waiting);
        p=add_notice(p);
    }
    p=add(p,"}\n");
    reply_size=p-reply;
    publish();
}
