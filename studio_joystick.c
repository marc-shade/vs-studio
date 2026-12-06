#include "studio.h"

extern void box(int,int,int,int,int),label(int,int,const char *,int);
extern void select_strip(int),trim_fader(int),recall_locator(int);
extern int playing,waiting_clock,recording_requested,vs_moving;

/* JOYMAP.CFG is a JSON array: version, then Up, Down, Left, Right, Fire.
   Version 1 action numbers are stable across saves. */
enum { OFF, PAGE_DIRECTION, LEVEL_UP, LEVEL_DOWN, PAN_LEFT, PAN_RIGHT,
       PREV_STRIP, NEXT_STRIP, TOGGLE_PLAY, PLAY, STOP, REWIND, FORWARD,
       ZERO, RECORD, PUNCH_OUT, LOCATOR_1, ACTION_COUNT=LOCATOR_1+8 };
enum { UP, DOWN, LEFT, RIGHT, FIRE, INPUT_COUNT };
static const char actions[ACTION_COUNT][18]={
    "Off","Page direction","Fader +1","Fader -1","Pan left","Pan right",
    "Previous strip","Next strip","Play / Stop","Play","Stop","Rewind",
    "Fast forward","Zero","Record (confirm)","Punch out",
    "Locator 1","Locator 2","Locator 3","Locator 4",
    "Locator 5","Locator 6","Locator 7","Locator 8"
};
static const char inputs[INPUT_COUNT][16]={"Up","Down","Left","Right","Fire / RMB"};
static const char preset_names[][11]={"Studio","Mixer","Transport","Locators"};
static const Byte presets[][INPUT_COUNT]={
    {PAGE_DIRECTION,PAGE_DIRECTION,PAGE_DIRECTION,PAGE_DIRECTION,TOGGLE_PLAY},
    {LEVEL_UP,LEVEL_DOWN,PAN_LEFT,PAN_RIGHT,TOGGLE_PLAY},
    {PLAY,STOP,REWIND,FORWARD,TOGGLE_PLAY},
    {LOCATOR_1,LOCATOR_1+1,LOCATOR_1+2,LOCATOR_1+3,STOP}
};
static Byte binding[INPUT_COUNT];
static int selected;

static void use_mapping(const Byte *map) {
    for(int i=0;i<INPUT_COUNT;i++) binding[i]=map[i];
}
static int same_mapping(const Byte *map) {
    for(int i=0;i<INPUT_COUNT;i++) if(binding[i]!=map[i]) return 0;
    return 1;
}

static const char *skip_space(const char *p,const char *end) {
    while(p<end && (*p==' ' || *p=='\t' || *p=='\r' || *p=='\n')) p++;
    return p;
}
static int decode(const char *p,const char *end) {
    Byte map[INPUT_COUNT];
    p=skip_space(p,end);
    if(p==end || *p++!='[') return 0;
    for(int i=-1;i<INPUT_COUNT;i++) {
        p=skip_space(p,end);
        if(p==end || *p<'0' || *p>'9') return 0;
        int value=*p++-'0';
        if(value && p<end && *p>='0' && *p<='9') value=value*10+*p++-'0';
        if(i<0) {if(value!=1) return 0;}
        else {
            if(value>=ACTION_COUNT || (i==FIRE && value==PAGE_DIRECTION)) return 0;
            map[i]=value;
        }
        p=skip_space(p,end);
        if(p==end || *p++!=(i==FIRE?']':',')) return 0;
    }
    if(skip_space(p,end)!=end) return 0;
    use_mapping(map);return 1;
}
static long read_mapping(const char *name) {
    char text[96];
    long f=gd_fopen(name,0);
    if(f<0) return f;
    long n=gd_fread(f,sizeof text,text);
    if(gd_fclose(f)<0 || n<=0 || n>=(long)sizeof text) return 0;
    return decode(text,text+n);
}
void joystick_load(void) {
    use_mapping(presets[0]);
    long result=read_mapping("JOYMAP.CFG");
    if(result==1) return;
    if(result==-33) {
        result=read_mapping("JOYMAP.BAK");
        if(result==-33) return;
        if(result==1) {notice="Previous joystick map recovered.";return;}
    }
    notice="Joystick map unreadable. Using Studio controls.";
}
static int save_mapping(void) {
    char text[32]="[1";
    int len=2;
    for(int i=0;i<INPUT_COUNT;i++) {
        int value=binding[i];
        text[len++]=',';
        if(value>=10) text[len++]='0'+value/10;
        text[len++]='0'+value%10;
    }
    text[len++]=']';text[len++]='\r';text[len++]='\n';
    long f=gd_fcreate("JOYMAP.TMP",0);
    if(f<0) return 0;
    int ok=gd_fwrite(f,len,text)==len;
    if(gd_fclose(f)<0 || !ok) return 0;
    return commit_temp_file("JOYMAP.TMP","JOYMAP.CFG","JOYMAP.BAK");
}

static void choice(int x,int y,int w,const char *name,int active) {
    box(x,y,w,10,active?2:1);label(x+4,y+1,name,0);
}
void joystick_draw(void) {
    label(5,28,"Joystick",1);
    for(int i=0;i<4;i++) choice(111+i*111,26,106,preset_names[i],same_mapping(presets[i]));
    for(int i=0;i<INPUT_COUNT;i++) {
        int y=46+i*16;
        choice(5,y,102,inputs[i],i==selected);
        label(116,y+1,actions[binding[i]],1);
    }
    label(5,130,"Fire shares the right mouse button.",1);
    choice(5,151,77,"Back",0);choice(89,151,161,"Save to disk",0);
    for(int a=0;a<ACTION_COUNT;a++) {
        if(selected==FIRE && a==PAGE_DIRECTION) continue;
        choice(300+(a/12)*170,44+(a%12)*11,165,actions[a],binding[selected]==a);
    }
}
int joystick_click(int x,int y) {
    if(y>=26 && y<36 && x>=111 && x<555 && (x-111)%111<106) {
        use_mapping(presets[(x-111)/111]);
        notice="Preset active. Save to keep it after closing VS Studio.";
    } else if(y>=46 && y<120 && (y-46)%16<10 && x>=5 && x<285) {
        selected=(y-46)/16;
    } else if(y>=44 && y<176 && (y-44)%11<10 && x>=300 && x<635 && (x-300)%170<165) {
        int a=12*((x-300)/170)+(y-44)/11;
        if(selected!=FIRE || a!=PAGE_DIRECTION) {
            binding[selected]=a;
            notice="Assignment active. Save to keep it after closing VS Studio.";
        }
    } else if(y>=151 && y<161) {
        if(x>=5 && x<82) return 1;
        if(x>=89 && x<250) {
            if(playing || waiting_clock || recording_requested || vs_moving)
                notice="Stop the recorder before saving joystick settings.";
            else notice=save_mapping()?"Joystick map saved to JOYMAP.CFG.":"Joystick map save failed. Check the disk.";
        }
    }
    return 0;
}
void joystick_press(int input,int page) {
    if(page==6) {selected=input;return;}
    int action=binding[input];
    switch(action) {
    case PAGE_DIRECTION:
        if(page==4) move_take_selection((input==RIGHT)-(input==LEFT),(input==DOWN)-(input==UP));
        else if(page==0) {
            if(input==LEFT || input==RIGHT) select_strip(input==LEFT?-1:1);
            else trim_fader(input==UP?1:-1);
        }
        break;
    case LEVEL_UP: case LEVEL_DOWN: trim_mix(action==LEVEL_UP?1:-1,0);break;
    case PAN_LEFT: case PAN_RIGHT: trim_mix(action==PAN_LEFT?-1:1,1);break;
    case PREV_STRIP: case NEXT_STRIP: select_strip(action==PREV_STRIP?-1:1);break;
    case TOGGLE_PLAY: transport_key((playing || waiting_clock || recording_requested)?'S':'P');break;
    case PLAY: case STOP: case REWIND: case FORWARD: case ZERO: case RECORD: case PUNCH_OUT:
        transport_key("PSWFZRO"[action-PLAY]);break;
    default:
        if(action>=LOCATOR_1) {
            recall_locator(action-LOCATOR_1);
            notice=actions[action];
        }
        break;
    }
}
