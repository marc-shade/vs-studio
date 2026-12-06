#include "studio.h"

extern int device,protocol_revision,playing,waiting_clock,vs_moving;
extern void request_data(int,int,int,int);
extern int set_data(int,int,int,const Byte *,int);
extern long xb_supexec(long (*fn)(void)),studio_tick(void);

enum { IDLE, CAPTURE, RECALL };
static int mode,row,owner,waiting,wrote,confirmed,read_attempts;
static long expires,next;
static Byte switches[32][16];
static char path[]="ROUTE1.SYX",backup[]="ROUTE1.BAK",temp[]="ROUTE1.TMP";
int routing_slot=1;
static int width(int r) {return r<16?16:10;}
static int bank(int r) {return 7+(32+16*r)/128;}
static int start(int r) {return (32+16*r)%128;}
static void finish(const char *text) {
    mode=IDLE;notice=text;protocol_revision++;
}
static int file_rows(long handle,int save) {
    for(int r=0;r<32;r++) {
        int n=width(r);
        _Alignas(2) Byte frame[27]={240,65,device,0,14,18,2};
        frame[7]=bank(r);frame[8]=start(r);
        if(save) {
            int sum=2+frame[7]+frame[8];
            for(int i=0;i<n;i++) {frame[9+i]=switches[r][i];sum+=frame[9+i];}
            frame[9+n]=(-sum)&127;frame[10+n]=247;
            if(gd_fwrite(handle,11+n,frame)!=11+n) return 0;
        } else {
            _Alignas(2) Byte input[27];
            if(gd_fread(handle,11+n,input)!=11+n) return 0;
            for(int i=0;i<9;i++) if(input[i]!=frame[i]) return 0;
            int sum=2+frame[7]+frame[8];
            for(int i=0;i<n;i++) {
                if(input[9+i]>1) return 0;
                sum+=input[9+i];switches[r][i]=input[9+i];
            }
            if(input[9+n]!=((-sum)&127) || input[10+n]!=247) return 0;
        }
    }
    Byte extra;
    return save || gd_fread(handle,1,&extra)==0;
}
static int save_template(void) {
    long f=gd_fcreate(temp,0);
    if(f<0) return 0;
    int ok=file_rows(f,1);
    if(gd_fclose(f)<0 || !ok) return 0;
    f=gd_fopen(path,0);
    if(f>=0) {
        gd_fclose(f);
        long d=gd_fdelete(backup);
        if(d<0 && d!=-33) return 0;
        if(gd_frename(path,backup)<0) return 0;
    } else if(f!=-33) return 0;
    if(gd_frename(temp,path)<0) {if(f>=0) gd_frename(backup,path);return 0;}
    return 1;
}
int routing_busy(void) {return mode!=IDLE;}
void routing_begin(int recall) {
    if(mode!=IDLE) {notice="Routing transfer in progress.";return;}
    if(playing || waiting_clock || vs_moving) {notice="Stop before transferring routing.";return;}
    path[5]=backup[5]=temp[5]='0'+routing_slot;
    if(recall) {
        long f=gd_fopen(path,0);
        if(f<0) {notice="Routing template unavailable.";return;}
        int ok=file_rows(f,0);
        if(gd_fclose(f)<0 || !ok) {notice="Invalid routing template or device ID.";return;}
    }
    mode=recall?RECALL:CAPTURE;owner=device;row=wrote=waiting=confirmed=read_attempts=0;next=0;
    notice=recall?"Applying routing and checking each bus.":"Reading routes from the recorder.";
}
void routing_receive(int b,int c,const Byte *p,int n) {
    if(mode==IDLE || !waiting || owner!=device || b!=bank(row) || c!=start(row) || n!=width(row)) return;
    for(int i=0;i<n;i++) {
        if(p[i]>1) return;
        if(mode==RECALL && p[i]!=switches[row][i]) {finish("Recall stopped. Read-back differed. Check routing.");return;}
    }
    if(mode==CAPTURE) for(int i=0;i<n;i++) switches[row][i]=p[i];
    confirmed=1;
}
void routing_service(void) {
    if(mode==IDLE) return;
    if(owner!=device || playing || waiting_clock || vs_moving) {finish("Routing transfer interrupted. Read bus state.");return;}
    long now=xb_supexec(studio_tick);
    if(confirmed) {
        confirmed=waiting=wrote=read_attempts=0;
        if(++row==32) {
            if(mode==RECALL) finish("All 416 routing switches confirmed.");
            else finish(save_template()?"Routing template saved.":"Routing template write failed.");
            return;
        }
        next=now+6;
    }
    if(waiting) {
        if(now-expires>=0) {
            if(read_attempts>=3) finish("Routing transfer timed out. Read bus state.");
            else {waiting=0;next=now;}
        }
        return;
    }
    if(now-next<0) return;
    if(mode==RECALL && !wrote) {
        if(set_data(2,bank(row),start(row),switches[row],width(row))) {wrote=1;next=now+8;}
        return;
    }
    request_data(2,bank(row),start(row),width(row));waiting=1;read_attempts++;expires=now+300;
}
