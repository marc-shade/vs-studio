#include "studio.h"

extern int channel, device, playing, waiting_clock, vs_moving, protocol_revision;
extern Byte mixer[16][128];
extern void box(int,int,int,int,int), label(int,int,const char *,int), number(int,int,int,int);
extern void request_data(int,int,int,int);
extern int set_data(int,int,int,const Byte *,int);
extern long xb_supexec(long (*fn)(void)), studio_tick(void);

enum { GRID_X=134, GRID_Y=60, CELL_W=31, CELL_H=14 };
static Byte active_take[16];
static int take_track, candidate=-1, target_device, verify_track=-1, verify_value, read_sent;
static Tick deadline,read_deadline;
static int missing,read_attempts;
static const char reading_takes[]="Reading track status and active V-Tracks.";

static void read_takes(void) {
    for(int i=0;i<16;i++) active_take[i]=255;
    if(target_device!=device) verify_track=-1;
    target_device=device;missing=65535;read_attempts=1;
    read_deadline=xb_supexec(studio_tick)+400;
    request_data(2,0,0,32); /* Track status followed by V-Track, 16 bytes each. */
    notice=reading_takes;
}
void open_takes(void) {
    take_track=channel;
    candidate=-1;
    read_takes();
}
void observe_take(int track,int value) {
    if(device!=target_device || value>15) return;
    active_take[track]=value;
    if(missing) {
        missing &= ~(1<<track);
        if(!missing && notice==reading_takes) notice="Active V-Tracks received for all 16 tracks.";
    }
    if(verify_track==track && read_sent) {
        notice=value==verify_value?"VS confirmed the selected V-Track.":"VS reports a different V-Track.";
        verify_track=-1;
    }
}
void close_takes(void) {missing=0;}
void service_takes(void) {
    if(missing && device==target_device && (long)(xb_supexec(studio_tick)-read_deadline)>=0) {
        if(read_attempts<3) {
            request_data(2,0,0,32);
            read_attempts++;read_deadline=xb_supexec(studio_tick)+400;
        } else {
            missing=0;notice="Incomplete V-Track reply. Use Read to try again.";protocol_revision++;
        }
    }
    if(verify_track<0) return;
    if(target_device!=device) {verify_track=-1;return;}
    Tick now=xb_supexec(studio_tick);
    if((long)(now-deadline)<0) return;
    if(!read_sent) {
        request_data(2,0,16+verify_track,1);
        read_sent=1;
        deadline=now+400;
    } else {
        verify_track=-1;
        notice="No V-Track reply. Use Read to check the recorder.";
        protocol_revision++;
    }
}
static void select_take_track(int track) {
    if(track!=take_track) candidate=-1;
    take_track=track;
}
void move_take_selection(int dx,int dy) {
    int track=take_track+dy;
    if(track>=0 && track<16) select_take_track(track);
    if(dx) {
        int current=candidate<0?active_take[take_track]:candidate;
        int next=current==255?0:current+dx;
        if(next>=0 && next<16) candidate=next;
    }
}
static void apply_take(void) {
    if(vs_moving || playing || waiting_clock) {notice="Stop the VS before switching V-Tracks.";return;}
    if(verify_track>=0) {notice="Waiting for V-Track read-back.";return;}
    if(candidate<0) {notice="Select a V-Track cell first.";return;}
    int current=active_take[take_track];
    if(current==255) {read_takes();return;}
    if(current==candidate) {notice="This V-Track is already active.";return;}
    Byte value=candidate;
    if(!set_data(2,0,16+take_track,&value,1)) {notice="MIDI write busy. Press Apply again.";return;}
    verify_track=take_track;
    verify_value=value;
    active_take[take_track]=255;
    read_sent=0;
    deadline=xb_supexec(studio_tick)+10;
    notice="V-Track sent. Waiting for recorder read-back.";
}
static void take_button(int x,int width,const char *text,int selected) {
    box(x,28,width,13,selected?2:1);
    label(x+4,30,text,0);
}
void draw_takes(int entering) {
    static int previous_bank=-1;
    static Byte cell_state[8][16], row_status[8], row_selection[8];
    int first=take_track&8;
    int fresh=entering || previous_bank!=first;
    previous_bank=first;
    if(fresh) {
        box(0,24,640,152,0);
        label(5,47,"Track",1);label(63,47,"Status",1);
        for(int col=0;col<16;col++) number(GRID_X+col*CELL_W+5,47,col+1,1);
    }
    box(343,28,290,13,0);
    take_button(4,80,"Tr 1-8",first==0);
    take_button(88,86,"Tr 9-16",first==8);
    take_button(181,64,"Read",0);
    take_button(252,76,"Apply",0);
    label(343,30,"Track",1);number(392,30,take_track+1,1);
    label(432,30,"Active",1);
    if(active_take[take_track]<16) number(492,30,active_take[take_track]+1,1);
    else label(492,30,"--",1);
    label(530,30,"Pick",1);
    if(candidate>=0) number(570,30,candidate+1,1);else label(570,30,"--",1);
    for(int row=0;row<8;row++) {
        int track=first+row, y=GRID_Y+row*CELL_H;
        int status=mixer[track][3];
        int selected=track==take_track;
        if(fresh || row_selection[row]!=selected) {
            box(4,y,48,12,selected?2:1);number(14,y+2,track+1,0);
            row_selection[row]=selected;
        }
        if(fresh || row_status[row]!=status) {
            const char *state=status==255?"--":status<32?"Mute":status<64?"Play":status<96?"Arm":"Source";
            box(62,y,64,12,0);label(62,y+2,state,1);
            row_status[row]=status;
        }
        for(int col=0;col<16;col++) {
            int x=GRID_X+col*CELL_W;
            int chosen=selected && col==candidate;
            int state=2*chosen+(active_take[track]==col);
            if(!fresh && cell_state[row][col]==state) continue;
            cell_state[row][col]=state;
            box(x,y,CELL_W-2,12,chosen?3:1);
            box(x+2,y+2,CELL_W-6,8,active_take[track]==col?2:0);
        }
    }
}
void click_takes(int x,int y) {
    if(y>=28 && y<41) {
        if(x>=4 && x<84) select_take_track(take_track&7);
        if(x>=88 && x<174) select_take_track(8+(take_track&7));
        if(x>=181 && x<245) read_takes();
        if(x>=252 && x<328) apply_take();
    }
    if(y<GRID_Y || y>=GRID_Y+8*CELL_H || (y-GRID_Y)%CELL_H>=12) return;
    int row=(take_track&8)+(y-GRID_Y)/CELL_H;
    if(x>=4 && x<52) select_take_track(row);
    if(x>=GRID_X && x<GRID_X+16*CELL_W && (x-GRID_X)%CELL_W<CELL_W-2) {
        select_take_track(row);
        candidate=(x-GRID_X)/CELL_W;
    }
}
