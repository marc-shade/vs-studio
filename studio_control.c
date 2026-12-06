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
    if (n>=0 && vs_request(buf,n))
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

void studio_control_poll(Tick now) {
    if (!enabled || (long)(now-next_poll)<0) return;
    next_poll=now+50; /* 200 Hz TOS clock */
    if (reply_size) {publish();return;}
    _Alignas(2) char buf[VS_REQUEST_SIZE+1];
    long n=read_request(buf);
    int op=n>=0 ? vs_request(buf,n) : 0;
    if (!op || vs_equal(last_id,buf+VS_ID_POS,VS_ID_LEN)) return;
    int state[5];
    int accepted=studio_control_action(op,state);
    char *p=add(reply,VS_PREFIX);
    for (unsigned i=0;i<VS_ID_LEN;i++) *p++=last_id[i]=buf[VS_ID_POS+i];
    p=add(p,accepted?"\",\"result\":\"ok\"":"\",\"result\":\"busy\"");
    p=number_field(p,",\"page\":",state[0]);
    p=number_field(p,",\"desk\":",state[1]);
    p=number_field(p,",\"strip\":",state[2]);
    p=number_field(p,",\"bank\":",state[3]);
    p=number_field(p,",\"track\":",state[4]);
    p=add(p,"}\n");
    reply_size=p-reply;
    publish();
}
