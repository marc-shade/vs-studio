#include "studio.h"
extern int device,desk;
extern void fx_header_received(int unit);
extern Byte mixer[16][128];
extern long xb_supexec(long (*fn)(void)),studio_tick(void);
static Byte packet[512], quarters[8];
static int used,receiving,last_piece=-1,piece_count,direction;
static int refresh_step, input_eq_refresh;
static int read_meter_mode;
int protocol_revision;
static Tick next_request;
/* Per-channel cache entries and their VS-1680 mixer addresses (02 06 xx). */
static const struct { Byte address, cc, count; } strip_groups[]={
    {32,7,16},{96,10,16},{48,68,10},{112,70,10}
};
enum { STRIP_GROUPS=sizeof strip_groups/sizeof strip_groups[0], READS_DONE=3 };
static int strip_pass=READS_DONE,strip_group,strip_index;
static const char reading_positions[]="Reading mixer levels and pans from the VS.";

void read_mixer_positions(void) {
    if(strip_pass==READS_DONE) strip_pass=strip_group=strip_index=0;
    notice=reading_positions;
}

/* Start with one bulk read per group. A missing or partial reply gets a
   shorter read, then one request per remaining value. Allow late replies
   between passes. MIDI CC and validated DT1 both fill the same cache. */
static void service_positions(Tick now) {
    while(strip_group<STRIP_GROUPS) {
        int count=strip_groups[strip_group].count,cc=strip_groups[strip_group].cc;
        if(strip_pass) {
            while(strip_index<count && mixer[strip_index][cc]!=255) strip_index++;
        }
        if(strip_index<count) {
            int start=strip_index++,limit=strip_pass==0?count:strip_pass==1?4:1;
            while(strip_index<count && strip_index-start<limit &&
                  (!strip_pass || mixer[strip_index][cc]==255)) strip_index++;
            request_data(2,6,strip_groups[strip_group].address+start,strip_index-start);
            next_request=now+24;
            return;
        }
        strip_group++;
        strip_index=0;
    }
    int missing=0;
    for(int g=0;g<STRIP_GROUPS;g++)
        for(int i=0;i<strip_groups[g].count;i++)
            if(mixer[i][strip_groups[g].cc]==255) missing++;
    strip_pass++;
    if(!missing || strip_pass==READS_DONE) {
        strip_pass=READS_DONE;
        if(notice==reading_positions) {
            notice=missing?"Some positions unknown. Press U on Tracks to read the mix.":"Track and input mixer positions are available.";
            protocol_revision++;
        }
    } else {
        strip_group=strip_index=0;
        next_request=now+80;
    }
}

static const Byte banks[][3]={{0,0,16},
    {1,32,16},{1,64,16},{1,96,16},{2,0,16},{2,32,16},{2,64,16},
    {2,96,16},{3,0,16},{11,64,16},{11,96,16},{12,32,16},{12,64,16},
    {13,0,16},{13,32,16},{13,96,16},{14,0,16},{14,64,16},{14,96,16},
    {16,0x3f,1},{16,0x55,1},{16,0x6b,1},{17,0x01,1}};
void refresh_console(void) {input_eq_refresh=0;refresh_step=0;read_mixer_positions();}
void refresh_input_eq(void) {input_eq_refresh=1;refresh_step=1;}
static Tick last_write;
int mtc_valid, mtc_rate,mtc_h,mtc_m,mtc_s,mtc_f,board=-1;
Byte effects[4][128], route[16][16], input_route[16][10];
Byte eq_on[2][16];
static int snapshot_action, snapshot_part, received_bits, snapshot_reads;
static Tick snapshot_deadline;
static Byte scene[32];
static const char scene_file[]="VSMIX.SYX";
static void timecode(int rate,int h,int m,int s,int f) {
    if(rate>3 || h>23 || m>59 || s>59 || f>=(rate==0?24:rate==1?25:30)) return;
    mtc_valid=1;mtc_rate=rate;mtc_h=h;mtc_m=m;mtc_s=s;mtc_f=f;
    protocol_revision++;
}
void mtc_piece(int v) {
    int n=v>>4;
    if(last_piece>=0) {
        int dir=n==((last_piece+1)&7)?1:n==((last_piece+7)&7)?-1:0;
        if(dir==0 || (direction && dir!=direction)) piece_count=0;
        direction=dir;
    }
    last_piece=n;quarters[n]=v&15;
    if(piece_count<8) piece_count++;
    if(piece_count==8 && ((n==7 && direction==1)||(n==0 && direction==-1))) {
        timecode((quarters[7]>>1)&3,quarters[6]+16*(quarters[7]&1),
                 quarters[4]+16*(quarters[5]&3),quarters[2]+16*(quarters[3]&3),
                 quarters[0]+16*(quarters[1]&1));
        piece_count=0;
    }
}
static int checksum(const Byte *bytes,int count) {
    int sum=0;while(count--) sum+=*bytes++;return (-sum)&127;
}
static int make_dt(Byte *out,int a,int b,int c,const Byte *data,int n) {
    out[0]=240;out[1]=65;out[2]=device;out[3]=0;out[4]=14;out[5]=18;
    out[6]=a;out[7]=b;out[8]=c;
    for(int i=0;i<n;i++) out[9+i]=data[i];
    out[9+n]=checksum(out+6,3+n);out[10+n]=247;
    return n+11;
}
void request_data(int a,int b,int c,int n) {
    _Alignas(2) Byte out[]={240,65,device,0,14,17,a,b,c,0,(n>>7)&127,n&127,0,247};
    out[12]=checksum(out+6,6);midi_write(13,out);
}
int set_data(int a,int b,int c,const Byte *data,int n) {
    _Alignas(2) Byte out[28];
    Tick now=xb_supexec(studio_tick);
    if(n<1 || n>16 || (last_write && now-last_write<6)) return 0;
    last_write=now;
    int len=make_dt(out,a,b,c,data,n);midi_write(len-1,out);
    return 1;
}
int send_remote(const Byte *data,int n) {
    _Alignas(2) Byte out[40];
    if(n<=0 || n>29) return 0;
    int len=make_dt(out,5,0,0,data,n);midi_write(len-1,out);return 1;
}
static void mirror(int a,int b,int c,int v) {
    if(a==0) recorder_setup_byte(b,c,v);
    if(a==1 && b==0) recorder_song_byte(c,v);
    if(a==0 && b==6 && c==0x55 && v<=1) meter_stream=v;
    if(a==0 && b==6 && c==0x56) board=v;
    if(a==4 && b<4) effects[b][c]=v;
    if(a!=2) return;
    if(desk==3) receive_strip_mode(b,c,v);
    const Byte cc_map[]={12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28};
    for(int i=2;i<2+(int)sizeof cc_map;i++) {
        int strip=c-banks[i][1];
        if(b!=banks[i][0] || strip<0) continue;
        if(strip<16) mixer[strip][cc_map[i-2]]=v;
        else if(strip<26) mixer[strip-16][cc_map[i-2]+59]=v;
    }
    int offset_return=(b-16)*128+c-0x3f;
    if(offset_return>=0 && offset_return<=3*0x16 && offset_return%0x16==0) {
        mixer[11+offset_return/0x16][68]=v;
        return;
    }
    int ch=c&15;
    if(b==0 && c>=16 && c<32) {observe_take(ch,v);return;}
    if(b==6 && c>=0x20 && c<0x40 && ch<((c&16)?10:16)) {
        mixer[ch][(c&16)?68:7]=v;
    } else if(b==6 && c>=0x60 && ch<((c&16)?10:16)) {
        mixer[ch][(c&16)?70:10]=v;
    } else if(b==0 && c<16) {
        if(v==0 || v==1 || v==2 || v==0x22 || v==0x40 || v==0x41)
            mixer[ch][3]=v==0||v==0x40?96:v==1?32:v==0x41?0:64;
    } else if(b==1 && c>=0x20 && c<0x40) {
        eq_on[!!(c&16)][ch]=v;
    } else {
        int offset=(b-7)*128+c-32;
        if(offset>=0 && offset<256) route[offset/16][ch]=v;
        if(offset>=256 && offset<512 && ch<10) input_route[(offset-256)/16][ch]=v;
    }
}
static int scene_store(void) {
    _Alignas(2) Byte out[54];
    make_dt(out,2,6,32,scene,16);make_dt(out+27,2,6,96,scene+16,16);
    long f=gd_fcreate("VSMIX.TMP",0);
    if(f<0) return 0;
    int ok=gd_fwrite(f,54,out)==54;
    if(gd_fclose(f)<0 || !ok) return 0;
    f=gd_fopen(scene_file,0);
    if(f>=0) {
        gd_fclose(f);
        long d=gd_fdelete("VSMIX.BAK");
        if(d<0 && d!=-33) return 0;
        if(gd_frename(scene_file,"VSMIX.BAK")<0) return 0;
    } else if(f!=-33) return 0;
    if(gd_frename("VSMIX.TMP",scene_file)<0) {
        gd_frename("VSMIX.BAK",scene_file);return 0;
    }
    return 1;
}
void snapshot_begin(int recall) {
    if(snapshot_action) return;
    snapshot_part=received_bits=snapshot_reads=0;
    if(!recall) {
        snapshot_action=1;request_data(2,6,32,16);
        snapshot_deadline=xb_supexec(studio_tick)+600;
        notice="Reading 16 faders and pans from the VS.";return;
    }
    Byte in[54];long f=gd_fopen(scene_file,0);
    if(f<0) {notice="No VSMIX.SYX on this disk.";return;}
    int ok=gd_fseek(0,f,2)==54 && gd_fseek(0,f,0)==0 && gd_fread(f,54,in)==54;
    if(gd_fclose(f)<0) ok=0;
    for(int i=0;i<2 && ok;i++) {
        Byte *p=in+27*i;
        ok=p[0]==240 && p[1]==65 && p[2]==device && p[3]==0 && p[4]==14 && p[5]==18 &&
           p[6]==2 && p[7]==6 && p[8]==32+64*i && p[25]==checksum(p+6,19) && p[26]==247;
        for(int k=0;k<16;k++) {
            if(p[9+k]>127 || (i && !p[9+k])) ok=0;
            scene[16*i+k]=p[9+k];
        }
    }
    if(!ok) {notice="Snapshot rejected. Check file and device ID.";return;}
    snapshot_action=2;notice="Restoring 16 track levels and pans.";
}
void protocol_service(void) {
    if(read_meter_mode) {
        read_meter_mode=0;request_data(0,6,0x55,1);
        next_request=xb_supexec(studio_tick)+8;
        return;
    }
    if(!snapshot_action) {
        int end=input_eq_refresh?19:(int)(sizeof banks/sizeof banks[0]);
        if(strip_pass==READS_DONE && refresh_step>=end) return;
        Tick now=xb_supexec(studio_tick);
        if((long)(now-next_request)<0) return;
        if(refresh_step!=0 && strip_pass!=READS_DONE) {
            service_positions(now);
        } else if(refresh_step<end) {
            const Byte *k=banks[refresh_step++];
            request_data(2,k[0],k[1]+(input_eq_refresh?16:0),input_eq_refresh?10:k[2]);
            next_request=now+24;
        }
        return;
    }
    if(snapshot_action==2) {
        if(set_data(2,6,32+64*snapshot_part,scene+16*snapshot_part,16)) {
            if(++snapshot_part==2) {snapshot_action=0;notice="Mix snapshot sent.";protocol_revision++;}
        }
        return;
    }
    if(received_bits==65535) {
        if(!snapshot_part) {
            snapshot_part=1;snapshot_reads=received_bits=0;request_data(2,6,96,16);
            snapshot_deadline=xb_supexec(studio_tick)+600;
        } else {
            snapshot_action=0;notice=scene_store()?"Mix snapshot saved.":"Snapshot disk write failed.";protocol_revision++;
        }
    } else if((long)(xb_supexec(studio_tick)-snapshot_deadline)>=0) {
        if(snapshot_reads<2) {
            snapshot_reads++;received_bits=0;request_data(2,6,32+64*snapshot_part,16);
            snapshot_deadline=xb_supexec(studio_tick)+600;
        } else {
            snapshot_action=0;notice="Snapshot timed out waiting for VS data.";protocol_revision++;
        }
    }
}
void protocol_init(void) {
    read_meter_mode=1;strip_pass=READS_DONE;
    snapshot_action=used=receiving=mtc_valid=piece_count=direction=0;last_piece=-1;board=-1;
    refresh_console();
    for(int u=0;u<4;u++) for(int i=0;i<128;i++) effects[u][i]=255;
    for(int b=0;b<16;b++) for(int i=0;i<16;i++) {
        route[b][i]=255;if(i<10) input_route[b][i]=255;
    }
    for(int i=0;i<16;i++) eq_on[0][i]=eq_on[1][i]=255;
}
/* Accept only complete, correctly addressed DT1 frames with a valid checksum. */
static unsigned frame_generation;
static void parse_packet(void) {
    Byte *p=packet;
    if(used && p[0]==126) {
        if(frame_generation==identity_generation()) identity_receive(p,used);
        return;
    }
    if(used==8 && p[0]==127 && (p[1]==127||p[1]==device) && p[2]==1 && p[3]==1) {
        timecode((p[4]>>5)&3,p[4]&31,p[5],p[6],p[7]);return;
    }
    if(used<10 || p[0]!=65 || p[1]!=device || p[2]!=0 || p[3]!=14 || p[4]!=18 ||
       p[used-1]!=checksum(p+5,used-6)) return;
    if(p[5]==5 && p[6]==0 && p[7]==0) {audio_reply(p+8,used-9);return;}
    if(p[5]==2) routing_receive(p[6],p[7],p+8,used-9);
    int addr=(p[5]<<14)|(p[6]<<7)|p[7];
    for(int i=8;i<used-1;i++,addr++) {
        int a=addr>>14,b=(addr>>7)&127,c=addr&127;
        mirror(a,b,c,p[i]);
        int idx=c-(32+64*snapshot_part);
        if(snapshot_action==1 && a==2 && b==6 && idx>=0 && idx<16) {
            scene[snapshot_part*16+idx]=p[i];received_bits|=1<<idx;
        }
    }
    if(p[5]==4 && p[6]<4 && p[7]==0 && used>=23) fx_header_received(p[6]);
    protocol_revision++;
}
int sysex_byte(int byte) {
    if(byte==240) {used=0;receiving=1;frame_generation=identity_generation();return 1;}
    if(!receiving) return 0;
    if(byte==247) {if(receiving==1) parse_packet();receiving=0;return 1;}
    if(byte&128) {receiving=0;return 0;}
    if(used>=(int)sizeof packet) receiving=2;
    else packet[used++]=byte;
    return 1;
}

