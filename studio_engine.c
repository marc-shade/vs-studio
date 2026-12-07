#include "studio.h"
extern long studio_midi_read(void),xb_supexec(long (*fn)(void)),studio_tick(void);
int recording_requested,waiting_clock;
int playing, capture, external_clock, loop_song, position, vs_moving, dirty;
int meter[MIX_METERS], device=16;
int meter_stream;
Byte mixer[16][128]; /* 255 means that this control has no observed or sent value. */
const char *notice;
static const char stop_sent[]="Stop sent.";
static Byte sounding[16][16], held_input[16][16];
extern int protocol_revision;
int strip_revision;
extern void mtc_piece(int),protocol_service(void);
extern int sysex_byte(int);
static int next_event, running_status, needed, have, data1, songpos;
static Tick last_time, fraction;

static void send3(int status,int a,int b) {
    _Alignas(2) Byte msg[4]={status,a,b,0};
    midi_write((status&0xe0)==0xc0?1:2,msg);
}
void transport(int cmd) {
    _Alignas(2) Byte msg[]={240,127,device,6,cmd,247};
    midi_write(5,msg);
    vs_moving=cmd!=1;
    if(cmd==6) recording_requested=1;
    if(cmd==1 || cmd==7 || cmd==4 || cmd==5) recording_requested=0;
}
void recall_locator(int slot) {
    _Alignas(2) Byte msg[]={240,127,device,6,68,2,0,8+slot,247};
    midi_write(8,msg);
}
void store_locator(int slot) {
    /* MMC MOVE copies Selected Time Code (01) into GP0..GP7. */
    _Alignas(2) Byte msg[]={240,127,device,6,0x4c,2,8+slot,1,247};
    midi_write(8,msg);
}
static void flag_note(Byte map[16][16],int status,int note,int vel) {
    if((status&0xe0)!=0x80) return;
    Byte *v=&map[status&15][note>>3], bit=1<<(note&7);
    if((status&0xf0)==0x90 && vel) *v|=bit; else *v&=~bit;
}
static void release_notes(void) {
    for(int ch=0;ch<16;ch++) for(int k=0;k<16;k++) {
        if(!sounding[ch][k] && !held_input[ch][k]) continue;
        for(int b=0;b<8;b++) {
            if(sounding[ch][k]&(1<<b)) send3(128+ch,k*8+b,0);
            if(held_input[ch][k]&(1<<b)) {
                if(!insert_event(song,position,128+ch,k*8+b,0)) notice="Sequence full. Shorten the take.";
                dirty=1;
            }
        }
        sounding[ch][k]=held_input[ch][k]=0;
    }
}
void end_sequence(int send_stop) {
    if(send_stop) transport(1);
    release_notes(); playing=0; waiting_clock=0;
    if(send_stop) notice=stop_sent;
}
static void output_due(void) {
    while(next_event<song->count && song->events[next_event].tick<=position) {
        Event *e=&song->events[next_event++];
        send3(e->status,e->a,e->b);
        flag_note(sounding,e->status,e->a,e->b);
        if((e->status&0xf0)==0xb0) mixer[e->status&15][e->a]=e->b;
    }
}
static void run_from(int tick) {
    release_notes(); position=tick; next_event=lower_event(song,position);
    playing=1; waiting_clock=0; fraction=0; last_time=xb_supexec(studio_tick);
    output_due();
}
void start_sequence(int record) {
    if(playing && recording_requested && !record) {
        notice="Recording. Use Out to punch out.";
        return;
    }
    /* The VS can stop at its panel while the local sequencer keeps running. */
    transport(record?6:3);
    if(!playing) {
        if(external_clock) waiting_clock=1;
        else run_from(position);
    }
    notice=record?"Record strobe sent to armed VS tracks.":"Play sent.";
}
void seek_bar(int bar) {
    if(playing || waiting_clock) end_sequence(1);
    position=bar*BAR;
}
void return_to_zero(void) {
    /* The VS can be shuttling even when our MIDI timeline is stopped. */
    end_sequence(1);
    position=0;
    _Alignas(2) Byte locate[]={240,127,device,6,68,6,1,0,0,0,0,0,247};
    midi_write(12,locate);
    notice="Sequence at zero. VS locate sent.";
}
static void advance(void) {
    if(position+1>=song->bars*BAR) {
        if((recording_requested || capture) && !loop_song) {
            if(song->bars<MAX_BARS) {song->bars++; if(capture) dirty=1;}
            else {end_sequence(0);notice="MIDI timeline ended. Use Stop to stop the VS.";return;}
        } else if(loop_song) {run_from(0);return;}
        else if(!song->count) {position=0;return;}
        else {end_sequence(1);position=0;return;}
    }
    position++; output_due();
}
static void remember(int status,int a,int b) {
    if(!capture || !playing) return;
    /* Keep capacity for note-offs already owed by this take. */
    int held=0;
    for(int c=0;c<16;c++) for(int i=0;i<16;i++) {
        Byte bits=held_input[c][i];
        while(bits) {bits&=bits-1;held++;}
    }
    if(song->count+held+2>=MAX_EVENTS) {
        release_notes(); capture=0; notice="MIDI take full. Capture off."; return;
    }
    if(insert_event(song,position,status,a,b)) {
        flag_note(held_input,status,a,b); dirty=1;
        next_event=lower_event(song,position+1);
    }
}
void set_control(int channel,int cc,int value) {
    mixer[channel][cc]=value; send3(176+channel,cc,value);
    remember(176+channel,cc,value);
}
void engine_init(void) {
    meter_stream=-1;
    running_status=needed=have=songpos=0;
    notice="Choose a track or arm it for recording.";
    for(int i=0;i<MIX_METERS;i++) meter[i]=-1;
    for(int ch=0;ch<16;ch++) for(int cc=0;cc<128;cc++) mixer[ch][cc]=255;
}
static void received(int st,int a,int b) {
    if(st==241) {mtc_piece(a);return;}
    if(st==242) {
        songpos=(a+128*b)*6;
        if(external_clock && !playing && songpos<song->bars*BAR) position=songpos;
        return;
    }
    if(st<128 || st>=240) return;
    if((st&240)==176 && mixer[st&15][a]!=b) {
        mixer[st&15][a]=b;
        if(a==7 || a==10 || a==68 || a==70) strip_revision++;
        else protocol_revision++;
    }
    /* The VS uses channel 16 poly pressure for meter traffic. An incomplete
       running-status pair can put a level in the ID byte. While meters are
       enabled, no part of that stream belongs in a MIDI performance. */
    if(st==175 && (meter_stream==1 || (meter_stream<0 && a<40))) {
        if(a<MIX_METERS && b<=54 && meter[a]!=b) {meter[a]=b;protocol_revision++;}
        return;
    }
    remember(st,a,b);
}
static void input_byte(int v) {
    if(v>=248) {
        if(v==250 || v==251) {
            vs_moving=1;
            if(external_clock) {
                int start=v==250?0:position;
                run_from(start);
            }
        } else if(v==252) {
            vs_moving=0; recording_requested=0; if(playing || waiting_clock) end_sequence(0);
            if(notice==stop_sent) {
                notice="Stop sent. MIDI Stop received.";
                protocol_revision++;
            }
        } else if(v==248 && playing && external_clock) advance();
        return;
    }
    if(sysex_byte(v)) { needed=0; have=0; return; }
    if(v&128) {
        running_status=v; have=0;
        needed=v<240?((v&224)==192?1:2):(v==242?2:v==241?1:0);
        return;
    }
    if(!needed) return;
    if(!have) data1=v;
    if(++have==needed) {
        received(running_status,data1,needed==2?v:0);
        have=0; if(running_status>=240) needed=0;
    }
}
/* Drain the TOS MIDI input between expensive drawing operations on the ST.
   Dispatch only from service_engine so a reply cannot change a half-drawn page. */
enum { MIDI_BUFFER_SIZE=2048 };
static Byte pending_midi[MIDI_BUFFER_SIZE];
static unsigned midi_head,midi_tail;
void buffer_midi_input(void) {
    for(int i=0;i<64;i++) {
        unsigned next=(midi_head+1)&(MIDI_BUFFER_SIZE-1);
        if(next==midi_tail) return;
        long b=studio_midi_read();
        if(b<0) return;
        pending_midi[midi_head]=b;midi_head=next;
    }
}
void service_engine(void) {
    probe_mark("RX");
    for(int i=0;i<160;i++) {
        long b;
        if(midi_tail!=midi_head) {
            b=pending_midi[midi_tail];midi_tail=(midi_tail+1)&(MIDI_BUFFER_SIZE-1);
        } else {
            b=studio_midi_read();
            if(b<0) {identity_input_drained();break;}
        }
#ifdef MIX_TRACE
        mixtrace_rx(b);
#endif
        input_byte(b);
    }
    probe_mark("VS"); protocol_service();
    probe_mark("SQ");
    service_takes();
    audio_service();
    routing_service();
    if(playing && !external_clock) {
        Tick now=xb_supexec(studio_tick);
        fraction+=(now-last_time)*song->bpm*24UL; last_time=now;
        while(playing && fraction>=12000) { fraction-=12000; advance(); }
    }
}

