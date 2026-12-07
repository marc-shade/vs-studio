#include "studio.h"
#include "studio_fx.h"

extern int waiting_clock,recording_requested,vs_moving;
extern int playing,capture,external_clock,loop_song,position,device;
extern Byte mixer[16][128];
extern void transport(int),recall_locator(int),store_locator(int),start_sequence(int),end_sequence(int);
extern void seek_bar(int),return_to_zero(void),set_control(int,int,int),service_engine(void),engine_init(void);
extern int screen_open(void),mouse_y(int);
extern void screen_close(void),cursor(int),box(int,int,int,int,int),label(int,int,const char*,int),number(int,int,int,int);
extern long evnt_button_key(long,long,long,long,long,short*);
extern long xb_supexec(long (*fn)(void)),studio_tick(void);
extern void gd_cconws(const char*);
extern long gd_cnecin(void);
extern void invalidate_console(void),draw_console(void),console_click(int,int),console_tabs(int),choose_desk(int),trim_fader(int),select_strip(int);
extern int console_drag(int,int,int),desk,channel,protocol_revision,mtc_valid,mtc_h,mtc_m,mtc_s,mtc_f;
extern void snapshot_begin(int),protocol_init(void),request_data(int,int,int,int);
extern int set_data(int,int,int,const Byte *,int);
extern long joy_take(void);
extern volatile Byte joy_state;
extern long joy_install(void),joy_remove(void),graf_mkstate(short*);
extern int strip_revision;
static int page,bank,track,bar,pitch=60,velocity=96,gate=5,slot=1,pending,quit,redraw=1;
static int clipboard_count;
static int locator_to_store;
static char locator_question[]="Replace the position in VS locator 1?";
static Event *clipboard;
static int clamp(int v,int lo,int hi) { return v<lo?lo:(v>hi?hi:v); }
static void button(int x,int y,int w,const char *s,int active) {
    int fill=active?2:0;
    box(x,y,w,12,1); box(x+1,y+1,w-2,10,fill);
    label(x+4,y+2,s,active?0:1);
}
static void time_label(void) {
    char tc[]="--:--:--:--";
    if(mtc_valid) {
        int t[]={mtc_h,mtc_m,mtc_s,mtc_f};
        for(int i=0;i<4;i++){tc[3*i]='0'+t[i]/10;tc[3*i+1]='0'+t[i]%10;}
    }
    label(542,13,tc,0);
}
static void common(int entering) {
    static int prev_play=-1,prev_rec=-1,prev_bar=-1;
    static int tc_valid=-1,h=-1,m=-1,s=-1,f=-1;
    if(entering) {
        box(0,0,640,24,1);label(4,1,"VS STUDIO",0);
        const char titles[][9]={"Tracks","Arrange","Editor","Session","Takes"};
        for(int i=0;i<5;i++) {
            box(95+85*i,0,80,10,(page==i || (page==6 && i==3))?2:1);label(98+85*i,1,titles[i],0);
        }
        box(520,0,68,10,page==5?2:1);label(523,1,"Audio",0);label(595,1,"Exit",0);
        label(405,13,"Bar",0);label(503,13,"MTC",0);
    }
    int rec=pending==1 || recording_requested;
    if(entering || prev_play!=playing || prev_rec!=rec) {
        const char trans[][7]={"Zero","Rew","Fwd","Play","Stop","Record","Out"};
        for(int i=0;i<7;i++) {
            int col=(i==3 && playing)?2:(i==5 && (pending==1 || recording_requested))?3:0;
            box(1+56*i,12,54,10,col);label(4+56*i,13,trans[i],col?0:1);
        }
        prev_play=playing;prev_rec=rec;
    }
    if(entering || prev_bar!=position/BAR) {
        prev_bar=position/BAR;box(438,13,57,8,1);number(438,13,prev_bar+1,0);
    }
    if(entering || tc_valid!=mtc_valid || h!=mtc_h || m!=mtc_m || s!=mtc_s || f!=mtc_f) {
        tc_valid=mtc_valid;h=mtc_h;m=mtc_m;s=mtc_s;f=mtc_f;
        box(542,13,96,8,1);time_label();
    }
}
static int cell_count(int ch,int start,int end) {
    int count=0;
    for(int i=lower_event(song,start);i<song->count && song->events[i].tick<end;i++)
        if((song->events[i].status&15)==ch) count++;
    return count;
}
static void arrange_view(void) {
    button(3,34,79,"Tr 1-8",bank==0);button(84,34,90,"Tr 9-16",bank==1);
    button(182,34,48,"< 8",0);button(234,34,48,"8 >",0);
    button(300,34,80,"Copy bar",0);button(385,34,90,"Paste bar",0);
    int first=(bar/8)*8;
    label(4,50,"MIDI",1);
    for(int b=0;b<8;b++) number(84+69*b,50,first+b+1,1);
    for(int i=0;i<8;i++) {
        int ch=i+bank*8, y=62+i*14;
        number(8,y+2,ch+1,1);
        for(int b=0;b<8;b++) {
            int start=(first+b)*BAR,x=65+b*69;
            int selected=ch==track && first+b==bar;
            int n=cell_count(ch,start,start+BAR);
            box(x,y,66,12,1);box(x+1,y+1,64,10,selected?2:0);
            if(n) number(x+4,y+2,n,selected?0:1);
            else if(selected) label(x+4,y+2,"+",0);
        }
    }
}
static int note_index(int tick,int note) {
    for(int i=lower_event(song,tick);i<song->count && song->events[i].tick==tick;i++) {
        Event *e=&song->events[i];
        if(e->status==144+track && e->a==note && e->b) return i;
    }
    return -1;
}
static void editor_view(void) {
    label(3,36,"Ch",1); number(24,36,track+1,1);
    button(56,34,26,"-",0);button(85,34,26,"+",0);
    label(120,36,"Bar",1);number(155,36,bar+1,1);
    button(189,34,26,"-",0);button(218,34,26,"+",0);
    label(255,36,"Vel",1); number(287,36,velocity,1);
    button(322,34,26,"-",0);button(351,34,26,"+",0);
    label(390,36,"Gate",1);number(431,36,gate,1);
    button(465,34,26,"-",0);button(494,34,26,"+",0);
    button(531,34,48,"Oct-",0);button(583,34,50,"Oct+",0);
    for(int col=0;col<16;col++) number(55+36*col,49,col+1,1);
    for(int row=0;row<12;row++) {
        int note=pitch+11-row,y=61+9*row;
        number(6,y,note,1);
        for(int col=0;col<16;col++) {
            int x=48+36*col;
            int set=note_index(bar*BAR+6*col,note)>=0;
            box(x,y,34,8,col%4==0?1:2);box(x+1,y+1,32,6,set?1:0);
        }
    }
}
static int setup_open, setup_mask, setup_wanted=-1;
static Tick setup_deadline;
static const struct {Byte bank,offset,maximum;const char *name;} midi_setup[]={
    {0,0x13,31,"Device ID"},{0,0x14,1,"MIDI OUT/THRU"},
    {0,0x15,1,"SysEx receive"},{0,0x16,1,"SysEx transmit"},
    {0,0x1d,2,"Mixer control"},{6,0x4a,2,"MMC mode"},{0,0x20,3,"Sync generator"}
};
enum { SETUP_FIELDS=sizeof midi_setup/sizeof midi_setup[0], SYNC_FIELD=6 };
static Byte setup_value[SETUP_FIELDS];
static void setup_read(void) {
    setup_mask=0;setup_wanted=-1;setup_deadline=xb_supexec(studio_tick)+800;
    request_data(0,0,0x13,4);request_data(0,0,0x1d,1);
    request_data(0,6,0x4a,1);request_data(0,0,0x20,1);
    notice="Reading MIDI setup from the recorder.";
}
void recorder_setup_byte(int bank,int offset,int value) {
    if(!setup_open) return;
    for(int i=0;i<SETUP_FIELDS;i++) {
        if(bank!=midi_setup[i].bank || offset!=midi_setup[i].offset) continue;
        if(value>midi_setup[i].maximum) {setup_mask&=~(1<<i);return;}
        setup_value[i]=value;setup_mask|=1<<i;
        if(i==SYNC_FIELD && setup_wanted>=0) {
            notice=value==setup_wanted?"VS confirmed clock generator.":"VS returned a different generator.";
            setup_wanted=-1;setup_deadline=0;
        } else if(setup_mask==(1<<SETUP_FIELDS)-1 && setup_deadline && setup_wanted<0) {
            notice="MIDI setup received.";setup_deadline=0;
        }
        return;
    }
}
static void draw_setup(void) {
    static const char *const options[][4]={{0},{"Out","Thru"},{"Off","On"},{"Off","On"},
        {"Off","C.C.","Excl"},{"Off","Master","Slave"},{"Off","MTC","MIDIclk","SyncTr"}};
    label(5,29,"Roland MIDI setup",1);
    button(430,25,90,"Read",0);button(532,25,95,"Session",0);
    for(int i=0;i<SETUP_FIELDS;i++) {
        int y=48+i*16;
        label(5,y,midi_setup[i].name,1);
        if(!(setup_mask&(1<<i))) label(160,y,"--",1);
        else if(i==0) number(160,y,setup_value[i]+1,1);
        else label(160,y,options[i][setup_value[i]],1);
    }
    label(281,48,"Device ID, Out/Thru and SysEx Rx/Tx",1);
    label(281,61,"are set on the Roland MIDI menu.",1);
    label(281,128,"Change sync generator while stopped",1);
    button(281,142,95,"MTC",0);button(386,142,112,"MIDIclk",0);
}
static void setup_click(int x,int y) {
    if(y>=25 && y<37 && x>=532 && x<627) {setup_open=0;return;}
    if(y>=25 && y<37 && x>=430 && x<520) {setup_read();return;}
    if(y<142 || y>=154 || !((x>=281 && x<376)||(x>=386 && x<498))) return;
    if(playing || vs_moving || waiting_clock) {notice="Stop before changing sync.";return;}
    if(setup_wanted>=0 || !(setup_mask&(1<<SYNC_FIELD))) {notice="Read the current generator first.";return;}
    Byte value=x<376?1:2;
    if(!set_data(0,0,0x20,&value,1)) {notice="MIDI busy. Try again.";return;}
    setup_mask&=~(1<<SYNC_FIELD);setup_wanted=value;
    setup_deadline=xb_supexec(studio_tick)+800;
    request_data(0,0,0x20,1);notice="Checking the recorder sync generator.";
}
static int song_menu, guide, baseline_count=-1, name_mask, count_mask;
static char recorder_name[13];
static Byte count_bytes[2];
static enum {TITLE_IDLE, TITLE_EDIT, TITLE_CHECK, TITLE_WRITE, TITLE_VERIFY} title_state;
static Byte original_title[12], requested_title[12];
static char edit_title[13];
static int edit_length;
static Tick song_deadline, title_read_at;
static void song_timeout(void) {
    name_mask=count_mask=0;title_state=TITLE_IDLE;song_deadline=0;
    notice="No complete song reply. Check SysEx and press F3 to read again.";
    redraw=1;
}
static void song_service(Tick now) {
    if(song_deadline && (long)(now-song_deadline)>=0) {song_timeout();return;}
    if(title_state==TITLE_CHECK && name_mask==4095) {
        for(int i=0;i<12;i++) if(original_title[i]!=(Byte)recorder_name[i]) {
            title_state=TITLE_IDLE;song_deadline=0;
            notice="The song title changed. Read it before renaming.";redraw=1;return;
        }
        if(playing || waiting_clock || vs_moving || !set_data(1,0,0,requested_title,12)) {
            title_state=TITLE_IDLE;song_deadline=0;
            notice="Rename declined. Stop and try again.";redraw=1;return;
        }
        title_state=TITLE_WRITE;title_read_at=now+40;
        notice="Reading the title back from the recorder.";redraw=1;
    }
    if(title_state==TITLE_WRITE && (long)(now-title_read_at)>=0) {
        name_mask=0;title_state=TITLE_VERIFY;request_data(1,0,0,12);
    }
    if(title_state==TITLE_VERIFY && name_mask==4095) {
        int match=1;
        for(int i=0;i<12;i++) if((Byte)recorder_name[i]!=requested_title[i]) match=0;
        notice=match?"VS song rename confirmed.":"Recorder returned a different title.";
        title_state=TITLE_IDLE;song_deadline=0;redraw=1;
    }
}
static int song_count(void) {
    int n=count_bytes[0]*128+count_bytes[1];
    return count_mask==3 && n>=1 && n<=200 ? n : -1;
}
static void read_recorder_song(void) {
    name_mask=count_mask=0;song_deadline=xb_supexec(studio_tick)+800;
    request_data(1,0,0,12);
    request_data(1,0,0x22,2);
    notice="Requested current song name and song count.";
}
void recorder_song_byte(int offset,int value) {
    if(!song_menu) return;
    if(offset<12 && value>=32 && value<=126) {
        recorder_name[offset]=value;
        name_mask|=1<<offset;
    } else if(offset==0x22 || offset==0x23) {
        count_bytes[offset-0x22]=value;
        count_mask|=1<<(offset-0x22);
    }
    if(name_mask==4095 && song_count()>0 && title_state==TITLE_IDLE) {
        song_deadline=0;
        if(guide && baseline_count<0) baseline_count=song_count();
        notice=guide && song_count()>baseline_count ?
            "Song count increased. Verify the current title before recording." :
            "Song data received from the VS.";
    }
}
static void song_menu_open(void) {
    song_menu=1;guide=0;baseline_count=-1;title_state=TITLE_IDLE;
    read_recorder_song();
}
static void song_command(int fn) {
    if(title_state!=TITLE_IDLE) return;
    if(fn==3) {read_recorder_song();return;}
    if(playing || waiting_clock || vs_moving) {notice="Stop the transport first.";return;}
    if(fn==2) {
        guide=1;baseline_count=song_count();
        read_recorder_song();
    } else if(fn==4) {
        if(dirty) {notice="Save your MIDI edits before creating another session.";return;}
        int next=create_midi_session();
        if(next>0) {
            slot=next;bar=track=bank=clipboard_count=0;seek_bar(0);
            notice="Created an empty MIDI session on disk.";
        } else notice=next==0?"All nine MIDI slots contain files.":"Could not create a MIDI session.";
    }
}
static void song_view(void) {
    label(5,30,"Recorder song",1);label(133,30,name_mask==4095?recorder_name:"Awaiting reply",1);
    label(332,30,"Songs on drive",1);
    if(song_count()>0) number(453,30,song_count(),1);else label(453,30,"--",1);
    button(5,50,128,"F2 New VS song",guide);button(145,50,103,"F3 Read",0);
    button(260,50,144,"F4 New MIDI",0);button(420,50,96,"Session",0);
    button(527,50,104,"Rename",title_state==TITLE_EDIT);
    if(title_state==TITLE_EDIT) {
        label(5,75,"New title:",1);label(100,75,edit_title,2);
        label(5,94,"Enter writes this title to the current song. Esc cancels.",1);
    } else if(guide) {
        label(5,75,"On the Roland: SHIFT + F1 (SONG), then F2 (NEW).",1);
        label(5,90,"Name and create the song there. Press F3 here to read it.",1);
        label(5,106,"Songs before:",1);
        if(baseline_count>0) number(120,106,baseline_count,1);else label(120,106,"--",1);
    }
    label(5,129,"Atari MIDI slot",1);number(137,129,slot,1);
    label(5,146,"F4 creates a MIDI file in the first unused slot.",1);
    label(5,161,"F5 Tracks   F6 Takes   F7 Effects   F8 Arrange   F9 Play   F10 Stop",1);
}
static void session_view(void) {
    label(5,36,"Session",1);number(93,36,slot,1);
    button(127,34,26,"-",0);button(157,34,26,"+",0);
    button(195,34,70,"Save",0);button(269,34,70,"Load",0);
    label(360,36,dirty?"Edited":"Saved / new",1);
    label(5,57,"Tempo",1);number(94,57,song->bpm,1);
    button(127,55,26,"-",0);button(157,55,26,"+",0);
    label(212,57,"Bars",1);number(260,57,song->bars,1);
    button(298,55,26,"-",0);button(328,55,26,"+",0);
    button(365,55,120,"MIDI loop",loop_song);
    button(5,77,170,external_clock?"Clock: VS MIDI":"Clock: internal",external_clock);
    button(186,77,175,capture?"MIDI capture ON":"MIDI capture OFF",capture);
    button(375,77,140,"Joystick",0);button(521,77,114,"F1 Songs",0);
    label(5,99,"MMC device",1);number(97,99,device+1,1);
    button(128,97,26,"-",0);button(158,97,26,"+",0);
    button(192,97,97,"Identify",0);
    label(300,98,"MIDI model",1);label(390,98,identity_model,1);
    if(identity_device>=0) {
        label(300,109,"Reply ID",1);number(374,109,identity_device+1,1);
        label(414,109,"Round trip",1);number(505,109,identity_ms,1);label(549,109,"ms",1);
    }
    label(5,120,"VS recall",1);label(5,132,"VS store",1);
    for(int i=0;i<8;i++) {
        char s[2]={'1'+i,0};
        button(105+45*i,118,41,s,0);
        button(105+45*i,130,41,s,pending==5 && i==locator_to_store);
    }
    label(5,145,"MIDI events",1);number(115,145,song->count,1);
    button(170,142,119,"Capture mix",0);button(295,142,121,"Recall mix",0);button(424,142,112,"Meter TX",meter_stream==1);button(543,142,91,"Read mix",0);
    label(5,159,"Audio on the VS. MIDI sessions on the Atari disk.",1);
    button(485,157,150,"VS MIDI setup",0);
}
static void draw(void) {
    probe_mark("DR");
    static int last_page=-1;
    cursor(1);
    if(page!=last_page || (page!=4 && (page!=0 || desk>2))) {
        box(0,24,640,152,0);invalidate_console();
    }
    int entering=page!=last_page;
    last_page=page;common(entering);
    buffer_midi_input();
    if(page==0) draw_console();
    if(page==1) {probe_mark("AR"); arrange_view();}
    if(page==2) editor_view();
    if(page==3) {if(setup_open) draw_setup();else if(song_menu) song_view();else session_view();}
    if(page==4) draw_takes(entering);
    if(page==5) {draw_audio();audio_number_feedback();}
    if(page==6) joystick_draw();
    static int last_desk=-1;
    if(entering || last_desk!=desk) {
        box(0,176,640,12,0);console_tabs(page==0);last_desk=desk;
    }
    box(0,187,640,13,0);
    label(3,190,notice,1);
    if(pending) {button(525,187,53,"Yes",1);button(581,187,54,"No",0);}
    buffer_midi_input();
    cursor(0); redraw=0;
}
static void remove_event(int i) {
    for(;i+1<song->count;i++) song->events[i]=song->events[i+1];
    song->count--;
}
static void toggle_note(int col,int row) {
    if(playing) {notice="Stop to edit notes.";return;}
    int tick=bar*BAR+col*6,note=pitch+11-row;
    int i=note_index(tick,note);
    if(i>=0) {
        remove_event(i);
        for(;i<song->count;i++) {
            Event *e=&song->events[i];
            if((e->status&15)!=track || e->a!=note) continue;
            if(e->status==144+track && e->b) break;
            if(e->status==128+track || (e->status==144+track && !e->b)) {remove_event(i);break;}
        }
        notice="Note removed.";
    } else {
        if(song->count+2>MAX_EVENTS) {notice="Sequence full.";return;}
        insert_event(song,tick,144+track,note,velocity);
        insert_event(song,clamp(tick+gate,tick,song->bars*BAR-1),128+track,note,0);
        notice="Note added.";
    }
    dirty=1;
}
/* Track note ownership across bar boundaries, including velocity-zero releases. */
static Byte bar_notes[16][128];
static void track_note(const Event *e) {
    if((e->status&0xe0)==0x80)
        bar_notes[e->status&15][e->a]=(e->status&0xf0)==0x90?e->b:0;
}
static int notes_at(int first) {
    for(int ch=0;ch<16;ch++) for(int n=0;n<128;n++) bar_notes[ch][n]=0;
    for(int i=0;i<first;i++) track_note(&song->events[i]);
    int count=0;
    for(int ch=0;ch<16;ch++) for(int n=0;n<128;n++) if(bar_notes[ch][n]) count++;
    return count;
}
static int boundary_notes(int closing) {
    for(int ch=0;ch<16;ch++) for(int n=0;n<128;n++) {
        if(!bar_notes[ch][n]) continue;
        if(clipboard_count==MAX_EVENTS) return 0;
        Event *e=&clipboard[clipboard_count++];
        e->tick=closing?BAR-1:0;e->status=(closing?128:144)+ch;
        e->a=n;e->b=closing?0:bar_notes[ch][n];e->reserved=0;
    }
    return 1;
}
static void bar_copy(int paste) {
    if(playing) {notice="Stop to edit the arrangement.";return;}
    int begin=bar*BAR,first=lower_event(song,begin),last=lower_event(song,begin+BAR);
    if(!paste) {
        int held=notes_at(first);
        clipboard_count=0;
        if(held+last-first>MAX_EVENTS || !boundary_notes(0)) {
            notice="Bar exceeds clipboard capacity.";return;
        }
        for(int i=first;i<last;i++) {
            const Event *e=&song->events[i];
            clipboard[clipboard_count]=*e;
            clipboard[clipboard_count++].tick-=begin;track_note(e);
        }
        if(!boundary_notes(1)) {clipboard_count=0;notice="Bar exceeds clipboard capacity.";return;}
        notice="Bar copied, all MIDI channels.";return;
    }
    if(!clipboard_count) {notice="Copy a populated bar first.";return;}
    if(song->count+clipboard_count>MAX_EVENTS) {notice="Sequence full.";return;}
    if(first!=last || notes_at(first)) {notice="Choose an empty destination bar.";return;}
    for(int i=0;i<clipboard_count;i++) {
        Event *e=&clipboard[i];
        insert_event(song,begin+e->tick,e->status,e->a,e->b);
    }
    dirty=1; notice="Bar pasted.";
}
static void select_device(int next) {
    if(next==device) return;
    device=next;song_menu=0;
    close_takes();engine_init();protocol_init();invalidate_console();
    notice="Device changed. Reading the new recorder.";
}
static void session_click(int x,int y) {
    if(setup_open) {setup_click(x,y);return;}
    if(song_menu) {
        if(y>=50 && y<62) {
            if(x>=5 && x<133) song_command(2);
            else if(x>=145 && x<248) song_command(3);
            else if(x>=260 && x<404) song_command(4);
            else if(x>=420 && x<516) song_menu=0;
            else if(x>=527 && x<631 && title_state==TITLE_IDLE) {
                if(name_mask!=4095 || playing || waiting_clock || vs_moving)
                    notice="Stop the recorder and read the current title first.";
                else {
                    for(int i=0;i<12;i++) original_title[i]=recorder_name[i];
                    edit_length=0;edit_title[0]=0;title_state=TITLE_EDIT;song_deadline=0;
                    notice="Type the new title, then press Enter.";
                }
            }
        }
        return;
    }
    if(y>=157 && y<169 && x>=485 && x<635) {setup_open=1;setup_read();return;}
    if(y>=77 && y<89 && x>=521 && x<635) {song_menu_open();return;}
    if(y>=77 && y<89 && x>=375 && x<515) {
        page=6;notice="Select an input or tap the stick, then click an action.";return;
    }
    if(y<47) {
        if(x>=127 && x<183) slot=clamp(slot+(x<155?-1:1),1,9);
        else if(x>=195 && x<339) {
            if(playing) {notice="Stop before disk access.";return;}
            if(x<265) {
                if(save_song(slot)) {notice="MIDI session saved.";dirty=0;}
                else notice="Save failed. Check disk and available space.";
            } else if(x>=269) {
                if(dirty) {pending=3;notice="Replace unsaved edits with disk session?";}
                else if(load_song(slot)) {seek_bar(0);bar=0;notice="Session loaded.";}
                else notice="Load failed. Check slot or file format.";
            }
        }
    } else if(y>=55 && y<68) {
        if(x>=127 && x<183) {song->bpm=clamp(song->bpm+(x<155?-1:1),30,250);dirty=1;}
        else if(x>=298 && x<354 && !playing) {
            int n=clamp(song->bars+(x<325?-1:1),1,MAX_BARS);
            if(song->count && song->events[song->count-1].tick>=n*BAR) notice="Last bar contains MIDI events.";
            else {song->bars=n;bar=clamp(bar,0,n-1);if(position>=n*BAR) seek_bar(n-1);dirty=1;}
        } else if(x>=365 && x<485) loop_song=!loop_song;
    } else if(y>=77 && y<90) {
        if(playing) {notice="Stop before changing clock or capture.";return;}
        if(x>=5 && x<175) external_clock=!external_clock;
        if(x>=186 && x<361) capture=!capture;
    } else if(y>=97 && y<110) {
        if(playing) {notice="Stop before changing the MIDI connection.";return;}
        if(x>=128 && x<184) {
            select_device(clamp(device+(x<155?-1:1),0,126));
            identity_begin(0);
        }
        if(x>=192 && x<289) identity_begin(1);
    } else if(y>=142 && y<155 && !playing) {
        if(x>=170 && x<289) snapshot_begin(0);
        if(x>=295 && x<416) {pending=4;notice="Restore the saved VS faders and pans?";}
        if(x>=543 && x<634) read_mixer_positions();
        if(x>=424 && x<536) {
            Byte on=meter_stream!=1;
            if(set_data(0,6,0x55,&on,1)) {
                meter_stream=on;
                request_data(0,6,0x55,1);
                notice=on?"Meter transmission requested.":"Meter transmission off requested.";
            }
        }
    } else if(y>=118 && y<142 && x>=105 && x<465 && (x-105)%45<41) {
        int index=(x-105)/45;
        if(y<130) {
            recall_locator(index);notice="Locator recall sent.";
        } else {
            locator_to_store=index;
            locator_question[sizeof locator_question-3]='1'+index;
            pending=5;notice=locator_question;
        }
    }
}
static void confirm(int yes) {
    int action=pending;pending=0;
    if(!yes) {notice="Cancelled.";return;}
    if(action==1) start_sequence(1);
    if(action==2) quit=1;
    if(action==4) snapshot_begin(1);
    if(action==6) audio_apply();
    if(action==7) routing_begin(1);
    if(action==8) apply_fx_algorithm();
    if(action==5) {store_locator(locator_to_store);notice="Locator store sent.";}
    if(action==3) {
        if(load_song(slot)) {dirty=0;bar=0;seek_bar(0);notice="Session loaded.";}
        else notice="Load failed. Current session retained.";
    }
}
static void select_page(int next) {
    setup_open=song_menu=0;
    if(page==4 && next!=4) close_takes();
    if(next==5 && page!=5) open_audio();
    if(next==4 && page!=4) open_takes();
    page=next;
}
/* The transport row and its keyboard shortcuts operate the same recorder. */
void transport_key(int c) {
    switch(c) {
    case 'Z':return_to_zero();break;
    case 'W':case 'F':
        end_sequence(0);transport(c=='W'?5:4);
        notice=c=='W'?"VS rewind sent.":"VS fast forward sent.";break;
    case 'P':start_sequence(0);break;
    case 'S':pending=0;end_sequence(1);break;
    case 'R':pending=1;notice="Record on armed VS tracks?";break;
    case 'O':transport(7);notice="Punch out sent.";break;
    }
}
static void click(int x,int y) {
    redraw=1;
    if(pending && !(y>=12 && y<23 && x/56==4)) {
        if(y>=187 && x>=525) confirm(x<579);
        return;
    }
    if(y<11) {
        if(x>=95 && x<520) select_page((x-95)/85);
        else if(x>=520 && x<588) select_page(5);
        else if(x>=590) {if(dirty||playing){pending=2;notice="Exit this session?";}else quit=1;}
        return;
    }
    if(y>=12 && y<23 && x>=0 && x<392) {
        transport_key("ZWFPSRO"[x/56]);
        return;
    }
    if(y>=176 && y<187) {select_page(0);choose_desk(clamp(x/106,0,5));return;}
    if(y<24 || y>=176) return;
    if(page==6) {if(joystick_click(x,y)) select_page(3);return;}
    if(page==5) {if(click_audio(x,y)) pending=6;return;}
    if(page==4) {click_takes(x,y);return;}
    if(page==3) {session_click(x,y);return;}
    if(page==0) {
        if(desk==5 && y>=142 && y<153 && x>=300 && x<400 && !routing_busy()) {
            pending=7;notice="Replace all recording bus routes from this template?";
        } else if(desk==4 && y>=25 && y<36 && x>=452 && x<605) {
            pending=8;notice="Change algorithm and reset the effect parameters?";
        } else console_click(x,y);
    } else if(page==1 && y>=34 && y<47 && x<175) {
        bank=x>=84;
    } else if(page==1) {
        if(y>=34 && y<47) {
            if(x>=182 && x<282) bar=clamp(bar+(x<231?-8:8),0,song->bars-1);
            if(x>=300 && x<475) bar_copy(x>=385);
        } else if(y>=62 && y<174 && x>=65 && x<617) {
            int b=(bar/8)*8+(x-65)/69;
            if(b<song->bars) {track=bank*8+(y-62)/14;bar=b;page=2;}
            else notice="Extend the song length in Session.";
        }
    } else if(page==2) {
        if(y>=34 && y<47) {
            if(x>=56 && x<111) track=clamp(track+(x<83?-1:1),0,15);
            if(x>=189 && x<244) bar=clamp(bar+(x<215?-1:1),0,song->bars-1);
            if(x>=322 && x<377) velocity=clamp(velocity+(x<349?-1:1),1,127);
            if(x>=465 && x<520) gate=clamp(gate+(x<492?-1:1),1,24);
            if(x>=531 && x<633) pitch=clamp(pitch+(x<580?-12:12),0,116);
        } else if(x>=48 && x<624 && y>=61 && y<169) toggle_note((x-48)/36,(y-61)/9);
    }
}
static void function_key(int fn) {
    if(fn==10) {transport_key('S');return;}
    if(pending) return;
    if(fn==1) {select_page(3);song_menu_open();}
    else if(fn<=4 && song_menu) song_command(fn);
    else if(fn==5) {select_page(0);choose_desk(0);}
    else if(fn==6) select_page(4);
    else if(fn==7) {select_page(0);choose_desk(4);}
    else if(fn==8) select_page(1);
    else if(fn==9) transport_key('P');
}
static void key_event(int raw) {
    int scan=(raw>>8)&255;
    if(scan>=0x55 && scan<=0x59 && !pending) {
        if(scan==0x55) select_page(5);
        if(scan==0x56 || scan==0x57) {select_page(0);choose_desk(4);open_fx_unit(scan==0x56?0:2);}
        if(scan==0x58) select_page(3);
        if(scan==0x59) {select_page(0);choose_desk(5);}
        redraw=1;return;
    }
    if((scan>=0x3b && scan<=0x44) || scan==0x54) {
        function_key(scan==0x54?1:scan-0x3a);redraw=1;return;
    }
    int c=raw&255;
    if(!pending && song_menu && title_state==TITLE_EDIT) {
        if(c==27) {title_state=TITLE_IDLE;notice="Rename cancelled.";}
        else if(c==8 && edit_length) edit_title[--edit_length]=0;
        else if(c==13 && edit_length) {
            for(int i=0;i<12;i++) requested_title[i]=i<edit_length?edit_title[i]:' ';
            title_state=TITLE_CHECK;name_mask=0;
            song_deadline=xb_supexec(studio_tick)+800;
            request_data(1,0,0,12);notice="Checking the current title.";
        } else if(c>=32 && c<=126 && edit_length<12) {
            edit_title[edit_length++]=c;edit_title[edit_length]=0;
        }
        redraw=1;return;
    }
#ifdef MIX_TRACE
    mixtrace_key(raw);
    if(!pending && page==0 && (c=='l' || c=='L')) {mixtrace_start();return;}
#endif
    if(!pending && page==5 && audio_key(c)) {redraw=1;return;}
    if(c>='a' && c<='z') c-=32;
    if(!pending && page==0 && (c=='+' || c=='-')) trim_fader(c=='+'?1:-1);
    else if(!pending && page==0 && c=='U') read_mixer_positions();
    else if(c=='S') transport_key(c);
    else if(pending) {if(c=='Y'||c=='N'||c==27) confirm(c=='Y');}
    else if(c=='P' || c=='R' || c=='O' || c=='W' || c=='F' || c=='Z') transport_key(c);
    else if(c==' ') {if(playing) end_sequence(1);else start_sequence(0);}
    else if(c>='1' && c<='6') select_page(c-'1');
    else if(c=='Q') {if(dirty||playing){pending=2;notice="Exit this session?";}else quit=1;}
    redraw=1;
}
/* Fire shares the right mouse button. Chords select the strip before trimming. */
static void stick_edges(int edges) {
    if(pending) return;
    if(edges&16) joystick_press(4,page);
    const int order[]={2,3,0,1};
    for(int i=0;i<4 && !pending;i++)
        if(edges&(1<<order[i])) joystick_press(order[i],page);
    redraw=1;
}
#ifdef VS_CONTROL_DRIVE
static int remote_hold;
static Tick release_at;
void studio_control_release(void) {
    if(remote_hold) {console_drag(0,0,0);remote_hold=0;}
}
int studio_control_action(int op,const int args[4],int pressed,StudioControlState *state,Tick now) {
    int ok=1;
    switch(op) {
    case 'S':case 'I':case 'G':break;
    case 'A':case 'T':
        ok=!pressed && !pending && (page==0 || page==1);
        if(ok) {
            studio_control_release();
            int next=op=='A'?1:0;
            if(next!=page) {select_page(next);redraw=1;}
        }
        break;
    case 'M':case 'U':
        ok=remote_hold && !pressed && !pending && page==0;
        if(ok) {
            if(console_drag(args[0],args[1],1)) redraw=1;
            release_at=now+1000;
        }
        if(op=='U' || !ok) studio_control_release();
        break;
    case 'H':case 'D':case 'C':
        ok=!pressed && (!pending || (op=='C' &&
            ((args[1]>=187 && args[0]>=525) ||
             (args[1]>=12 && args[1]<23 && args[0]/56==4))));
        if(!pending && page==5 && args[1]>=24 && args[1]<176 && studio_audio_waiting()) ok=0;
        if(ok) {
            studio_control_release();
            click(args[0],args[1]);
            if(op=='D' && !pending && page==0) console_drag(args[2],args[3],1);
            if(op=='H' && !pending && page==0) {remote_hold=1;release_at=now+1000;}
            else console_drag(0,0,0);
        }
        break;
    case 'F':
        ok=!pressed && pending==1+args[0]/2;
        if(ok) {studio_control_release();confirm(args[0]&1);redraw=1;}
        break;
    case 'K':
        ok=!pressed && (!pending || args[0]==27 || args[0]=='s' || args[0]=='S' ||
            args[0]==25 || args[0]=='y' || args[0]=='Y' || args[0]=='n' || args[0]=='N');
        if(ok) {
            studio_control_release();
            int k=args[0];
            if(k>=1 && k<=6) key_event((0x53+k)<<8);
            else key_event(k>=16 && k<=25 ? (0x3b+k-16)<<8 : k);
        }
        break;
    case 'J':
        ok=!pressed && !pending;
        if(ok) {studio_control_release();stick_edges(args[0]);}
        break;
    }
    state->page=page;state->desk=desk;state->strip=channel+1;
    state->bank=bank+1;state->track=track+1;state->pending=pending;
    state->playing=!!playing;state->recording_requested=!!recording_requested;
    state->audio_waiting=studio_audio_waiting();
    return ok;
}
#endif
long main(void *unused) {
    (void)unused;
    if(!screen_open()) {
        gd_cconws("VS Studio needs ST Medium on a color monitor.\r\nChoose Medium in GEM Set Preferences. Press a key.");
        gd_cnecin();return 1;
    }
    probe_mark("AL");
    if(!studio_files_init() || (long)(clipboard=(Event*)gd_malloc(MAX_EVENTS*sizeof(Event)))<=0) {
        screen_close();return 2;
    }
#ifdef VS_CONTROL_DRIVE
    probe_mark("OP");
    studio_control_open();
#endif
    probe_mark("IN");
    engine_init();joystick_load();protocol_init();
    if(!fx_catalog_load()) notice="VSTUDIO.RSC missing or damaged. Check the studio disk.";
    xb_supexec(joy_install);
#ifdef MIX_TRACE
    mixtrace_start();
#endif
    int pressed=0,fire_held=0,seen=-1,last_bar=-1,was_playing=-1;
    Tick refresh=0;
    draw(); /* Finish the first full paint before requesting recorder data. */
    identity_begin(0);
    seen=protocol_revision;last_bar=position/BAR;was_playing=playing;
    while(!quit) {
        service_engine();
        probe_mark("JS");
        int edge=xb_supexec(joy_take);
        short mouse[4];graf_mkstate(mouse);
        int fire=(mouse[2]&2)||(joy_state&128);
        int fire_press=!fire_held && (fire || (edge&128));
        fire_held=fire;
        if(!pending && (fire_press || (edge&15))) {
#ifdef VS_CONTROL_DRIVE
            studio_control_release();
#endif
            stick_edges((fire_press?16:0)|(edge&15));
        }
        short ev[6];
        /* Poll GEM for keys and button edges. A timed AES wait on TOS 1.00
           can keep its clock handler busy past the next MIDI receive byte. */
        probe_mark("EV");
        long flags=evnt_button_key(0x23,1,1,pressed?0:1,0,ev);
        probe_mark("UI");
        graf_mkstate(mouse);
        int down=mouse[2]&1;
        if(!pressed && ((flags&2) || down)) {
#ifdef VS_CONTROL_DRIVE
            studio_control_release();
#endif
            pressed=1;
            click((flags&2)?ev[0]:mouse[0],mouse_y((flags&2)?ev[1]:mouse[1]));
        } else if(pressed && ((flags&2) || !down)) {
            pressed=0;
            if(page==0 && console_drag(mouse[0],mouse_y(mouse[1]),1)) redraw=1;
            console_drag(0,0,0);
        } else if(pressed && page==0 && !pending && console_drag(mouse[0],mouse_y(mouse[1]),1)) redraw=1;
        if(flags&1) {
#ifdef VS_CONTROL_DRIVE
            studio_control_release();
#endif
            key_event(ev[4]);
        }
        if(quit) break;
        probe_mark("TM");
        Tick now=xb_supexec(studio_tick);
#ifdef MIX_TRACE
        mixtrace_input(now,mouse,joy_state,edge,page);
        mixtrace_poll(now);
#endif
#ifdef VS_CONTROL_DRIVE
        if(remote_hold && (long)(now-release_at)>=0) studio_control_release();
        probe_mark("IO"); studio_control_poll(now,pressed);
#endif
        probe_mark("ID");
        if(setup_open && setup_deadline && (long)(now-setup_deadline)>=0) {
            setup_wanted=-1;setup_deadline=0;notice="Setup reply incomplete. Check the Roland and press Read.";redraw=1;
        }
        if(song_menu && song_deadline) song_service(now);
        int identified=identity_tick(now);
        if(identified>=0 && !playing && !pending) select_device(identified);
        int revision=protocol_revision;
        if((page==0 && desk<=2) || (page==3 && playing && capture)) revision+=strip_revision;
        if(redraw || was_playing!=playing || last_bar!=position/BAR ||
           (revision!=seen && (long)(now-refresh)>=0)) {
            draw();refresh=xb_supexec(studio_tick)+12;seen=revision;last_bar=position/BAR;was_playing=playing;
        }
    }
    if(playing) end_sequence(1);
#ifdef MIX_TRACE
    mixtrace_finish();
#endif
    xb_supexec(joy_remove);
    screen_close();return 0;
}

