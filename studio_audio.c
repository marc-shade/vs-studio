#include "studio.h"

extern int device,channel,playing,waiting_clock,vs_moving,protocol_revision;
extern void box(int,int,int,int,int),label(int,int,const char *,int),number(int,int,int,int);
extern long xb_supexec(long (*fn)(void)),studio_tick(void);
extern int send_remote(const Byte *,int);
static int track,take,dest_track,dest_take,tool,expected=-1,target,owner,mark,last_command;
static int typing_mark=-1,digits_count;
static long typed;
static int known_name,count=-1,profile_count,profile_expected,packet_no,renaming,name_length;
static char name[17],draft[17];
static Byte profile[64];
static long marks[3]={0,1024,1024};
static Tick deadline;
static int retries;
static void query(int cmd);
static const char tools[][9]={"Copy","Move","Insert","Cut","Erase","Swap","Undo","Redo"};
static const Byte commands[]={0x14,0x15,0x17,0x18,0x19,0x16,2,3};
static void put(Byte *p,int n,long v) {
    while(n) {p[--n]=v&127;v>>=7;}
}
static long get(const Byte *p,int n) {
    long value=0;while(n--) value=value*128+*p++;return value;
}
static void send_request(Byte *p,int n,int response) {
    if(expected>=0) {notice="Waiting for the recorder.";return;}
    if(!send_remote(p,n)) {notice="MIDI busy. Try again.";return;}
    owner=device;target=track*16+take;expected=response;last_command=p[0];retries=0;
    deadline=xb_supexec(studio_tick)+800;
    notice="Waiting for the recorder.";
}
static void query(int cmd) {
    _Alignas(2) Byte p[15]={0};
    p[0]=cmd;put(p+1,2,track*16+take);
    if(cmd==0x0a) {
        long span=marks[1]-marks[0];
        if(span<1 || span>64L*16383) {notice="Select 1 to 1048512 blocks for the waveform.";return;}
        int resolution=(span+63)/64;
        put(p+3,4,marks[0]);put(p+7,4,span);put(p+11,2,resolution);put(p+13,2,37);
        profile_expected=(span+resolution-1)/resolution;profile_count=packet_no=0;send_request(p,15,0x43);
    } else if(cmd==4) send_request(p,1,0x42);
    else if(cmd==0x0c) send_request(p,3,0x45);
    else if(cmd==0x10) send_request(p,3,0x48);
}
void audio_service(void) {
    if(expected>=0 && (owner!=device || (long)(xb_supexec(studio_tick)-deadline)>=0)) {
        int retry=owner==device && retries<2 && (last_command==10 || last_command==12 || last_command==16);
        int attempt=retries+1;
        expected=-1;
        if(retry) {query(last_command);retries=attempt;}
        else {profile_count=0;notice="Audio request timed out. Read again.";}
        protocol_revision++;
    }
}
void audio_reply(const Byte *p,int n) {
    if(expected<0 || owner!=device || n<1) return;
    int type=p[0];
    if(expected==0x40 && type==0x41 && n==2 && !p[1]) {type=0x40;n=1;}
    if(expected==0x43 && ((type==0x40 && n==1)||(type==0x41 && n==2 && !p[1]))) {
        if(profile_count==profile_expected) notice="Waveform received.";
        else {profile_count=0;notice="Incomplete waveform. Read again.";}
    } else if(type==0x41 && n==2) {
        notice=p[1]==1?"Recorder busy.":p[1]==5?"Song is protected.":"Recorder declined the request.";
    } else if(type!=expected) return;
    else if(type==0x40 && n==1) {
        notice="Recorder confirmed the edit.";count=-1;known_name=profile_count=0;
    } else if(type==0x42 && n==9) {
        marks[mark]=get(p+1,4);notice="Marker set to recorder position.";profile_count=0;
    } else {
        if(n<3 || get(p+1,2)!=target) return;
        if(type==0x45 && n==19) {
            for(int i=0;i<16;i++) if(p[3+i]<32 || p[3+i]>126) return;
            for(int i=0;i<16;i++) name[i]=p[i+3];
            name[16]=0;known_name=1;notice="V-Track name received.";
        } else if(type==0x48 && n==12) {
            count=get(p+9,3);notice="Event count received.";
        } else if(type==0x43 && n>=6 && get(p+3,2)==packet_no && profile_count+n-5<=profile_expected) {
            for(int i=5;i<n;i++) profile[profile_count++]=p[i];
            packet_no++;deadline=xb_supexec(studio_tick)+800;protocol_revision++;
            return;
        } else return;
    }
    expected=-1;protocol_revision++;
    if(type==0x40 && last_command==0x0d) query(0x0c);
}
static int stopped(void) {return !playing && !waiting_clock && !vs_moving;}
#ifdef VS_CONTROL_DRIVE
int studio_audio_waiting(void) {return expected>=0;}
#endif
void open_audio(void) {
    if(expected>=0) return;
    track=channel;take=0;renaming=0;typing_mark=-1;known_name=profile_count=0;count=-1;
    if(expected<0) query(0x0c);
}
static void chip(int x,int y,int w,const char *s,int selected) {
    box(x,y,w,12,selected?2:1);label(x+3,y+2,s,0);
}
void draw_audio(void) {
    label(4,26,"Source",1);label(88,26,"Tr",1);number(111,26,track+1,1);
    chip(139,24,22,"-",0);chip(163,24,22,"+",0);label(194,26,"V",1);number(210,26,take+1,1);
    chip(238,24,22,"-",0);chip(262,24,22,"+",0);
    label(316,26,"Dest",1);label(377,26,"Tr",1);number(401,26,dest_track+1,1);
    chip(426,24,22,"-",0);chip(450,24,22,"+",0);label(486,26,"V",1);number(501,26,dest_take+1,1);
    chip(527,24,22,"-",0);chip(551,24,22,"+",0);
    chip(4,40,54,"Name",0);label(65,42,renaming?draft:(known_name?name:"--"),1);
    chip(203,40,68,"Rename",renaming);chip(282,40,67,"Events",0);
    if(count<0)label(359,42,"--",1);else number(359,42,count,1);
    chip(419,40,106,"Read wave",0);
    chip(538,40,83,expected<0?"Ready":"Waiting",expected<0);
    static const char captions[][6]={"Start","End","To"};
    for(int i=0;i<3;i++) {
        int x=4+i*211;label(x,63,captions[i],1);number(x+48,63,marks[i],1);
        chip(x+129,60,47,"Now",0);chip(x+178,60,26,"#",0);
    }
    box(4,79,632,53,1);box(5,80,630,51,0);
    if(expected==0x43) label(12,100,"Receiving waveform from recorder.",1);
    else if(!profile_count) label(12,100,"Select Start and End, then Read wave.",1);
    else for(int i=0;i<profile_count;i++) {
        int height=(profile[i]*25)/127;
        box(9+i*9,105-height,8,1+2*height,2);
    }
    for(int i=0;i<8;i++) chip(4+i*78,140,72,tools[i],tool==i);
    chip(4,159,77,"Apply",0);
    label(94,161,"Times in 16-sample blocks. # enters a block number.",1);
}
static void begin_number(int i) {
    typing_mark=i;typed=0;digits_count=0;notice="Enter block number. Return accepts. Esc cancels.";
}
int audio_key(int c) {
    if(typing_mark>=0) {
        if(c==27) {typing_mark=-1;notice="Cancelled.";}
        else if(c==13||c==10) {
            marks[typing_mark]=typed;typing_mark=-1;profile_count=0;notice="Marker set.";
        } else if(c==8) {typed/=10;if(digits_count)digits_count--;}
        else if(c>='0' && c<='9' && digits_count<9 && typed<=(268435455L-(c-'0'))/10) {
            typed=typed*10+c-'0';digits_count++;
        }
        return 1;
    }
    if(!renaming) return 0;
    if(c==27) {renaming=0;notice="Cancelled.";}
    else if(c==13 || c==10) {
        _Alignas(2) Byte p[19]={0x0d};put(p+1,2,16*track+take);
        for(int i=0;i<16;i++) p[3+i]=i<name_length?draft[i]:' ';
        renaming=0;if(stopped()) send_request(p,19,0x40);else notice="Stop the recorder before renaming.";
    } else if(c==8 && name_length) draft[--name_length]=0;
    else if(c>=32 && c<=126 && name_length<16) {draft[name_length++]=c;draft[name_length]=0;}
    return 1;
}
void audio_number_feedback(void) {
    if(typing_mark>=0 || renaming) {
        box(0,157,640,17,0);
        if(renaming) label(4,161,"V-Track name",1);
        else {label(4,161,"Block number",1);number(112,161,typed,1);}
        chip(440,159,60,"OK",1);chip(510,159,78,"Cancel",0);
    }
}
void audio_apply(void) {
    if(!stopped()) {notice="Stop the recorder before editing audio.";return;}
    _Alignas(2) Byte p[25]={0};
    int src=track*16+take,dst=dest_track*16+dest_take,n=1;
    int cmd=p[0]=commands[tool];
    if(cmd>=0x14 && cmd!=0x16 && marks[1]<=marks[0]) {notice="End must be after Start.";return;}
    if(cmd==0x14 || cmd==0x15) {
        put(p+1,4,marks[0]);put(p+5,4,marks[1]);put(p+9,4,marks[0]);put(p+13,4,marks[2]);
        n=17;if(cmd==0x14) p[n++]=1;
        p[n++]=0;put(p+n,2,1);n+=2;put(p+n,2,src);n+=2;put(p+n,2,dst);n+=2;
    } else if(cmd==0x16) {put(p+1,2,1);put(p+3,2,src);put(p+5,2,dst);n=7;}
    else if(cmd>=0x17) {put(p+1,4,marks[0]);put(p+5,4,marks[1]);put(p+9,2,1);put(p+11,2,src);n=13;}
    else if(cmd==2) {put(p+1,3,1);n=4;}
    send_request(p,n,0x40);
}
int click_audio(int x,int y) {
    if(renaming || typing_mark>=0) {
        if(y>=159 && y<171 && x>=440 && x<500) audio_key(13);
        if(y>=159 && y<171 && x>=510 && x<588) audio_key(27);
        return 0;
    }
    if(expected>=0) return 0;
    if(y>=24 && y<36) {
        int *value=0,base=0;
        if(x>=139 && x<185) {value=&track;base=139;}
        if(x>=238 && x<284) {value=&take;base=238;}
        if(x>=426 && x<472) {value=&dest_track;base=426;}
        if(x>=527 && x<573) {value=&dest_take;base=527;}
        if(value && (x-base)%24<22) {
            int v=*value+((x-base)<24?-1:1);
            if(v>=0 && v<16) {
                *value=v;
                if(value==&track || value==&take) {count=-1;known_name=profile_count=0;query(0x0c);}
            }
        }
    } else if(y>=40 && y<52) {
        if(x>=4 && x<58) query(0x0c);
        if(x>=203 && x<271 && stopped()) {renaming=1;draft[0]=0;name_length=0;notice="Type name. Return saves. Esc cancels.";}
        if(x>=282 && x<349) query(0x10);
        if(x>=419 && x<525) query(0x0a);
    } else if(y>=60 && y<72 && x>=4 && x<637) {
        int col=(x-4)/211,off=(x-4)%211;
        if(off>=129 && off<176) {mark=col;query(4);}
        if(off>=178 && off<204) begin_number(col);
    } else if(y>=140 && y<152 && x>=4 && x<628 && (x-4)%78<72) tool=(x-4)/78;
    else if(y>=159 && y<171 && x>=4 && x<81 && stopped()) {notice="Apply selected audio edit to this song?";return 1;}
    return 0;
}
