#include "studio.h"
#include "studio_fx.h"
extern void box(int,int,int,int,int),label(int,int,const char *,int),number(int,int,int,int);
extern int device,protocol_revision,vs_moving;
extern Byte mixer[16][128],effects[4][128],route[16][16],input_route[16][10],eq_on[2][16];
extern void set_control(int,int,int),request_data(int,int,int,int);
extern int set_data(int,int,int,const Byte *,int);
int desk,channel,input_page;
extern void refresh_console(void), refresh_input_eq(void);
static int eq_inputs;
static int fx_pick=-1;
static int field,fx,fx_param,bus,route_inputs,drag_kind,drag_ch,last_drag;
static const Byte controls[]={12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28};
static const char names[][12]={"Low freq","Low gain","Mid freq","Mid gain","Mid Q","High freq","High gain","FX1 send","FX1 pan","FX2 send","FX2 pan","FX3 send","FX3 pan","FX4 send","FX4 pan","Aux send","Aux pan"};
static const char tabs[][10]={"TRK 1-8","TRK 9-16","IN 1-10","EQ / AUX","EFFECTS","ROUTING"};
static int clamp(int n,int a,int b) {return n<a?a:(n>b?b:n);}
static int first(void) {return desk==1 || (desk==2 && input_page)?8:0;}
static int count(void) {return desk==2 && input_page?2:8;}
static void chip(int x,int y,int w,const char *s,int color) {
    box(x,y,w,11,color);label(x+3,y+1,s,color==0?1:0);
}
static void val(int x,int y,int v) {
    if(v==255) label(x,y,"--",1);else number(x,y,v,1);
}
void console_tabs(int enabled) {
    for(int i=0;i<6;i++) {
        int x=i*106;
        box(x,176,105,11,enabled&&i==desk?2:1);
        label(x+5,177,tabs[i],0);
    }
}
/* VS-1680 Appendices p. 25. Each row starts at a multiple of eleven. */
static const char db_levels[][6]={
    "-inf","-51","-48","-46","-44","-42","-40","-38","-36","-34","-32",
    "-30","-28","-26","-25","-24","-23","-22","-21","-20","-19","-18",
    "-17","-16","-15","-14","-13","-12.5","-12","-11","-10","-9","-8.5",
    "-8","-7.5","-7","-6.5","-6","-5.5","-5","-4.5","-4","-3.5","-3",
    "-2.5","-2.25","-2","-1.75","-1.5","-1.25","-1","-0.75","-0.5","-0.25","0"
};
static int is_armed(int status) {return status>=64 && status<96;}
static int is_muted(int status) {return status<32;}
static int cached[8][5],cache_desk=-1,cache_first=-1;
void invalidate_console(void) {cache_desk=-1;}
static void strips(void) {
    int input=desk==2,base=first(),num=count();
    int fresh=cache_desk!=desk || cache_first!=base;
    if(fresh) box(0,24,640,152,0);
    for(int i=0;i<num;i++) {
        buffer_midi_input();
        int ch=i+base,x=i*80,v=mixer[ch][input?68:7],pan=mixer[ch][input?70:10];
        int reading=meter[(input?16:0)+ch];
        int selected=channel==ch,state=mixer[ch][3];
        int *old=cached[i];
        if(fresh) {
            box(x,24,1,151,1);
            label(x+5,137,"Lv",1);label(x+4,150,"Pan",1);
            if(input) label(x+5,46,"Input",1);
        }
        if(fresh || old[4]!=selected) {
            box(x+1,25,78,12,selected?2:1);
            label(x+5,27,input?"IN":"TRK",0);number(x+45,27,ch+1,0);
        }
        if(!input && (fresh || old[2]!=state)) {
            chip(x+4,40,34,"Arm",is_armed(state)?3:1);
            chip(x+41,40,36,"Mute",is_muted(state)?3:1);
            const char *status=state==255?"Status ?":is_muted(state)?"Muted":state<64?"Play":is_armed(state)?"Armed":"Source";
            box(x+4,55,72,8,0);label(x+5,55,status,1);
        }
        if(fresh || old[0]!=v) {
            if(!fresh && old[0]!=255) box(x+14,70+(127-old[0])*61/127,20,4,0);
            box(x+23,70,3,64,1);
            if(v!=255) box(x+14,70+(127-v)*61/127,20,4,2);
            box(x+34,71,40,8,0);
            if(v==100 || v==127 || v==0)
                label(x+34,71,v==100?"0dB":v==127?"+6dB":"-inf",1);
            box(x+30,137,32,8,0);val(x+30,137,v);
        }
        if(fresh || old[3]!=reading) {
            box(x+34,124,40,8,0);
            if(reading>=0) {
                label(x+34,124,db_levels[reading],1);
                box(x+74,78,6,56,1);
                box(x+75,133-reading,4,reading,reading>=53?3:2);
            }
        }
        if(fresh || old[1]!=pan) {
            box(x+42,150,32,8,0);val(x+42,150,pan);
            if(!fresh && old[1]!=255) box(x+4+(old[1]-1)*66/126,163,4,7,0);
            box(x+4,166,70,1,1);
            if(pan!=255) box(x+4+(pan-1)*66/126,163,4,7,2);
        }
        old[0]=v;old[1]=pan;old[2]=state;old[3]=reading;old[4]=selected;
    }
    cache_desk=desk;cache_first=base;
    if(input && num==2) label(185,66,"Inputs 9 and 10",1);
}
/* Mixer switches, VS-1680 V2 MIDI Implementation, pages 24 and 27-30.
   Input parameters start sixteen bytes after their track counterparts. */
static const struct {const char *name; Byte bank,offset,maximum;} strip_fields[]={
    {"FX1 send",11,32,2},{"FX2 send",12,0,2},{"FX3 send",12,96,2},
    {"FX4 send",13,64,2},{"AUX send",14,32,2},{"Solo",15,32,1},
    {"Mute",15,64,1},{"Phase",0,96,1},{"Fader group",17,64,8}
};
enum { EQ_LEVELS, STRIP_SWITCHES, FX_INSERTS };
static int modes_open,mode_field,mode_value=-1,requested_mode=-1;
static int insert_unit,insert_master,insert_value[3],insert_wanted[3];

/* Roland MIDI Implementation pp. 25-26, 29. Use absolute offsets within
   the mixer block so a unit or strip can cross a seven-bit boundary. */
static int insert_address(int field_index) {
    if(insert_master) return 17*128+0x16+3*insert_unit+field_index;
    return 3*128+0x20+96*insert_unit+32*field_index+16*eq_inputs+channel;
}
static int insert_max(int field_index) {
    return field_index?8:(insert_master?1:4);
}
static void read_insert(void) {
    for(int i=0;i<3;i++) {
        int addr=insert_address(i);
        insert_value[i]=insert_wanted[i]=-1;
        request_data(2,addr/128,addr%128,1);
    }
    notice="Reading insert assignment, send and return from the VS.";
}
static void draw_insert(void) {
    static const char *const units[]={"FX1","FX2","FX3","FX4"};
    static const char *const modes[]={"Off","Ins","InsL","InsR","InsS"};
    static const char *const gains[]={"-42","-36","-30","-24","-18","-12","-6","0","+6"};
    label(5,47,"Unit",1);
    for(int i=0;i<4;i++) chip(85+65*i,44,59,units[i],i==insert_unit?2:1);
    chip(370,44,118,"Strip insert",insert_master?1:2);
    chip(497,44,130,"Master insert",insert_master?2:1);
    static const char *const titles[]={"Mode","Send dB","Return dB"};
    for(int f=0;f<3;f++) {
        int y=72+29*f;
        label(5,y+1,titles[f],1);
        label(87,y+1,insert_value[f]<0?"--":(f?gains:modes)[insert_value[f]],1);
        for(int v=0;v<=insert_max(f);v++)
            chip(136+54*v,y,50,(f?gains:modes)[v],insert_value[f]==v?2:1);
    }
}
static void insert_click(int x,int y) {
    if(y>=44 && y<55) {
        if(x>=85 && x<345 && (x-85)%65<59) insert_unit=(x-85)/65;
        else if(x>=370 && x<488) insert_master=0;
        else if(x>=497 && x<627) insert_master=1;
        else return;
        read_insert();return;
    }
    if(x<136 || x>=622 || (x-136)%54>=50 || y<72 || y>=141 || (y-72)%29>=11) return;
    int f=(y-72)/29,value=(x-136)/54;
    if(value>insert_max(f)) return;
    if(insert_value[f]<0) {read_insert();return;}
    int addr=insert_address(f);
    Byte data=value;
    if(!set_data(2,addr/128,addr%128,&data,1)) {notice="MIDI busy. Try again.";return;}
    insert_value[f]=-1;insert_wanted[f]=value;
    request_data(2,addr/128,addr%128,1);notice="Checking insert setting on the VS.";
}
static int mode_offset(void) {
    return strip_fields[mode_field].offset+16*eq_inputs+channel;
}
static void read_mode(void) {
    mode_value=-1;
    request_data(2,strip_fields[mode_field].bank,mode_offset(),1);
    notice="Reading strip setting from the VS.";
}
void receive_strip_mode(int bank,int offset,int value) {
    if(modes_open==FX_INSERTS) {
        int addr=bank*128+offset;
        for(int f=0;f<3;f++) {
            if(addr!=insert_address(f) || value>insert_max(f)) continue;
            insert_value[f]=value;
            if(insert_wanted[f]>=0) {
                notice=value==insert_wanted[f]?"VS confirmed insert setting.":"VS returned a different insert setting.";
                insert_wanted[f]=-1;
            }
            return;
        }
        return;
    }
    if(modes_open!=STRIP_SWITCHES || bank!=strip_fields[mode_field].bank ||
       offset!=mode_offset() || value>strip_fields[mode_field].maximum) return;
    mode_value=value;
    if(requested_mode>=0) {
        notice=value==requested_mode?"VS confirmed strip setting.":"The VS returned another strip setting.";
        requested_mode=-1;
    }
}
static const char *mode_label(int value) {
    static const char *const group[]={"Off","1","2","3","4","5","6","7","8"};
    if(mode_field==8) return group[value];
    if(mode_field==7) return value?"Invert":"Normal";
    if(mode_field<5) return value==2?"Post":value==1?"Pre":"Off";
    return value?"On":"Off";
}
static void show_modes(void) {
    for(int i=0;i<9;i++)
        chip(5,43+i*14,154,strip_fields[i].name,i==mode_field?2:1);
    label(180,53,"Received",1);
    label(263,53,mode_value<0?"--":mode_label(mode_value),1);
    for(int i=0;i<=strip_fields[mode_field].maximum;i++)
        chip(180+(i%5)*87,78+(i/5)*18,80,mode_label(i),i==mode_value?2:1);
}
static void modes_click(int x,int y) {
    if(x>=5 && x<159 && y>=43 && y<169 && (y-43)%14<11) {
        mode_field=(y-43)/14;requested_mode=-1;read_mode();return;
    }
    if(x<180 || x>=615 || y<78 || y>=114 || (y-78)%18>=11 || (x-180)%87>=80) return;
    int value=(x-180)/87+5*((y-78)/18);
    if(value>strip_fields[mode_field].maximum) return;
    if(mode_value<0) {read_mode();return;}
    Byte data=value;
    if(set_data(2,strip_fields[mode_field].bank,mode_offset(),&data,1)) {
        requested_mode=value;read_mode();
    }
}
static void eq_page(void) {
    label(6,28,eq_inputs?"Input":"Track",1);number(63,28,channel+1,1);
    chip(100,25,42,"Prev",1);chip(148,25,50,"Next",1);
    chip(222,25,80,modes_open?"Read":"Read EQ",2);
    chip(605,25,34,modes_open?"EQ":"SW",2);
    if(modes_open) {
        chip(470,25,132,eq_inputs?"Show tracks":"Show inputs",1);
        chip(312,25,140,modes_open==FX_INSERTS?"Switches":"FX inserts",1);
        if(modes_open==FX_INSERTS) draw_insert();else show_modes();
        return;
    }
    chip(312,25,65,"EQ on",eq_on[eq_inputs][channel]==1?2:1);
    chip(382,25,70,"EQ off",eq_on[eq_inputs][channel]==0?3:1);
    chip(470,25,132,eq_inputs?"Show tracks":"Show inputs",1);
    for(int i=0;i<(int)sizeof controls;i++) {
        int col=i/9,row=i%9,x=col*318,y=45+14*row;
        label(x+6,y,names[i],1);
        int v=mixer[channel][controls[i]+(eq_inputs?59:0)];
        box(x+115,y+3,143,2,1);
        if(v!=255) box(x+115+v*139/127,y,4,8,2);
        val(x+268,y,v);
    }
}
static int algorithm(void) {return effects[fx][0]*128+effects[fx][1];}
static int fx_value(const FxParam *p) {
    int v=effects[fx][p->address], sign=64;
    if(p->width==2) {v=v*128+effects[fx][p->address+1];sign=8192;}
    return p->low<0 && (v&sign)?v-2*sign:v;
}
static void read_fx_field(void) {
    FxParam p;
    if(fx_field(algorithm(),fx_param,&p)) request_data(4,fx,p.address&~1,2);
}
void fx_header_received(int unit) {
    if(unit==fx && desk==4) {fx_param=0;fx_pick=algorithm();read_fx_field();}
}
static void read_fx(void) {
    fx_pick=-1;
    for(int i=0;i<128;i++) effects[fx][i]=255;
    request_data(4,fx,0,14);
}
void open_fx_unit(int unit) {fx=unit;read_fx();}
void apply_fx_algorithm(void) {
    if(fx_pick<0 || fx_pick>35 || (fx%2 && (fx_pick==0 || fx_pick==17 || fx_pick==27 || fx_pick==28 || fx_pick==35))) {
        notice="That algorithm requires effect unit 1 or 3.";return;
    }
    if(fx_pick==algorithm()) {notice="Selected algorithm is already loaded.";return;}
    Byte pair[]={0,fx_pick};
    if(set_data(4,fx,0,pair,2)) {read_fx();notice="Reading algorithm after change.";}
}
static void deep_view(void) {
    if(desk==3) {eq_page();return;}
    if(desk==4) {
        label(5,28,"Effect unit",1);number(109,28,fx+1,1);
        chip(140,25,43,"Prev",1);chip(190,25,45,"Next",1);
        chip(251,25,89,"Read FX",2);
        chip(348,25,24,"-",1);chip(377,25,24,"+",1);
        if(fx_pick>=0 && fx_pick<=35) number(410,28,fx_pick,1);
        chip(452,25,153,"Set algorithm",1);
        label(5,51,"Algorithm",1);
        if(effects[fx][0]<=127 && effects[fx][1]<=127) number(109,51,effects[fx][0]*128+effects[fx][1],1);
        else label(109,51,"--",1);
        char name[13];
        for(int i=0;i<12;i++) {int c=effects[fx][2+i];name[i]=c>=32&&c<=126?c:' ';}
        name[12]=0;label(176,51,name,1);
        label(5,73,"Patch bank",1);number(110,73,field/100,1);
        label(182,73,"Program",1);number(262,73,field%100,1);
        chip(5,91,49,"-100",1);chip(60,91,49,"+100",1);
        chip(120,91,40,"-1",1);chip(166,91,40,"+1",1);chip(217,91,116,"Select patch",2);
        label(5,114,"Banks 0-2 preset, 3-4 user. Preset 200-209 in bank 2.",1);
        label(5,136,"Return level",1);
        int v=mixer[11+fx][68]; val(138,136,v);box(190,139,256,2,1);
        if(v!=255) box(190+v*2,135,4,10,2);
        FxParam param;
        if(fx_field(algorithm(),fx_param,&param)) {
            const char *alg=fx_algorithm_name(algorithm());
            if(alg) label(345,51,alg,1);
            box(0,111,640,17,0);label(5,114,param.name,1);
            chip(5,157,36,"<",1);chip(45,157,36,">",1);
            label(88,159,"Field",1);number(140,159,fx_param+1,1);
            int address=param.address&~1;
            if(effects[fx][address]<128 && effects[fx][address+1]<128) {
                int n=fx_value(&param);if(n<0)label(218,159,"-",1);number(230,159,n<0?-n:n,1);
            } else label(230,159,"--",1);
            chip(298,157,42,"-1",1);chip(349,157,42,"+1",1);
            chip(400,157,52,"-10",1);chip(460,157,52,"+10",1);
        } else label(5,159,"Read FX to see available parameters.",1);
        return;
    }
    label(5,28,"Recording bus",1);number(121,28,bus+1,1);
    chip(160,25,45,"Prev",1);chip(216,25,45,"Next",1);
    chip(277,25,84,route_inputs?"Inputs":"Tracks",2);chip(374,25,78,"Read",1);
    label(5,145,"Template",1);number(82,145,routing_slot,1);
    chip(108,142,27,"-",1);chip(140,142,27,"+",1);
    chip(184,142,100,"Capture",1);chip(300,142,100,"Restore",1);
    label(5,48,"Select a source to toggle its send to this recording bus.",1);
    for(int i=0;i<(route_inputs?10:16);i++) {
        int x=5+78*(i%8),y=65+36*(i/8);
        int v=route_inputs?input_route[bus][i]:route[bus][i];
        box(x,y,72,29,v==1?2:1);
        label(x+4,y+2,route_inputs?"IN":"TRK",0);number(x+39,y+2,i+1,0);
        label(x+4,y+16,v==255?"Read?":v?"On":"Off",0);
    }
}
void draw_console(void) {
    if(desk<=2) strips();else deep_view();
}
void choose_desk(int n) {
    modes_open=0;requested_mode=mode_value=-1;
    if(n==2 && desk==2) input_page=!input_page;
    if(n==3 && desk<=2) eq_inputs=desk==2;
    if(n==3 && eq_inputs) {channel=clamp(channel,0,9);refresh_input_eq();}
    desk=clamp(n,0,5);
    if(desk<=2) channel=first();
}
static void drag_value(int x,int y) {
    int start=first(),col=drag_ch-start;
    int v=drag_kind==1?clamp((133-y)*127/63,0,127):clamp(1+(x-col*80-4)*126/69,1,127);
    if(v==last_drag) return;
    int cc=drag_kind==1?(desk==2?68:7):(desk==2?70:10);
    set_control(drag_ch,cc,v);last_drag=v;
}
int console_drag(int x,int y,int down) {
    if(!down){drag_kind=0;return 0;}
    if(!drag_kind) return 0;
    int old=last_drag;drag_value(x,y);return old!=last_drag;
}
void trim_fader(int step) {
    if(desk>2) return;
    trim_mix(step,0);
}
void trim_mix(int step,int pan) {
    int input=desk==2 || (desk==3 && eq_inputs);
    int cc=input?(pan?70:68):(pan?10:7);
    int v=mixer[channel][cc];
    if(v==255) {
        request_data(2,6,(input?48:32)+(pan?64:0),input?10:16);
        notice=pan?"Reading pan. Trim again after reply.":"Reading fader position. Trim again after reply.";return;
    }
    set_control(channel,cc,clamp(v+step,pan?1:0,127));
    notice=pan?"Fine pan trim sent.":"Fine fader trim sent.";
}
void select_strip(int delta) {
    channel=clamp(channel+delta,0,(desk==2 || (desk==3 && eq_inputs))?9:15);
    if(desk==2) input_page=channel>=8;else if(desk<=1) desk=channel>=8;
}
static void route_address(int *b,int *c) {
    int off=32+16*bus+(route_inputs?256:0);
    *b=7+off/128;*c=off%128;
}
void console_click(int x,int y) {
    if(desk<=2) {
        int strip=x/80;
        if(strip>=count()) return;
        int ch=first()+strip;channel=ch;
        int local_x=x%80;
        int arm=local_x>=4 && local_x<38;
        int mute=local_x>=41 && local_x<77;
        if(desk!=2 && y>=40 && y<51 && (arm || mute)) {
            int current=mixer[ch][3];
            if(current==255) {
                request_data(2,0,ch,1);
                notice="Reading track status. Click again after the VS replies.";
                return;
            }
            int state=arm?(is_armed(current)?32:64):(is_muted(current)?32:0);
            set_control(ch,3,state);
            if(vs_moving) {
                /* Some CC3 transitions are ignored while the transport runs. */
                mixer[ch][3]=255;
                request_data(2,0,ch,1);
                notice="Track status sent. Highlight follows the VS reply.";
            } else {
                notice=state==32?"Track playback mode sent.":state==64?"Track arm sent.":"Track mute sent.";
            }
        } else if((y>=69&&y<=134&&x%80<34)||(y>=149&&y<173&&x%80>=4&&x%80<75)) {
            drag_kind=y<135?1:2;drag_ch=ch;last_drag=-1;drag_value(x,y);
            notice=drag_kind==1?"Fader sent.":"Pan sent.";

        } else if((y>=136 && y<148) || (y>=69 && y<=134)) {
            int reading=meter[(desk==2?16:0)+ch];
            if(reading>=0) notice=db_levels[reading];
        }
        return;
    }
    if(desk==3) {
        if(x>=605 && y>=25 && y<36) {
            modes_open=modes_open?EQ_LEVELS:STRIP_SWITCHES;requested_mode=-1;
            if(modes_open) read_mode();
            return;
        }
        if(modes_open) {
            if(y>=25 && y<36) {
                if(x>=100 && x<198) channel=clamp(channel+(x<146?-1:1),0,eq_inputs?9:15);
                else if(x>=470 && x<602) {eq_inputs=!eq_inputs;channel=clamp(channel,0,eq_inputs?9:15);}
                else if(x>=312 && x<452) {
                    modes_open=modes_open==FX_INSERTS?STRIP_SWITCHES:FX_INSERTS;
                    insert_master=0;
                } else if(x<222 || x>=302) return;
                requested_mode=-1;
                if(modes_open==FX_INSERTS) read_insert();else read_mode();
            } else if(modes_open==FX_INSERTS) insert_click(x,y);
            else modes_click(x,y);
            return;
        }
        if(y<39) {
            if(x>=100&&x<198) channel=clamp(channel+(x<146?-1:1),0,eq_inputs?9:15);
            if(x>=470&&x<602) {
                eq_inputs=!eq_inputs;
                if(eq_inputs) channel=clamp(channel,0,9);
            }
            if((x>=222&&x<302)||(x>=470&&x<602)) {
                if(eq_inputs) refresh_input_eq();else refresh_console();
            }
            if((x>=312&&x<377)||(x>=382&&x<452)) {
                Byte on=x<377;
                int offset=(eq_inputs?48:32)+channel;
                if(set_data(2,1,offset,&on,1)) {
                    request_data(2,1,offset,1);notice="Reading EQ switch from recorder.";
                }
            }
        } else if(y>=45 && y<171) {
            int col=x/318,i=col*9+(y-45)/14,px=x-col*318;
            if(i<(int)sizeof controls && px>=115 && px<=258) {
                int v=clamp((px-115)*127/142,0,127);if(i>=8 && !(i&1) && v==0) v=1;
                set_control(channel,controls[i]+(eq_inputs?59:0),v);
                notice="EQ or send value sent.";
            }
        }
    } else if(desk==4) {
        if(y<39 && x>=140 && x<235) {fx=clamp(fx+(x<185?-1:1),0,3);read_fx();}
        else if(y<39 && x>=251 && x<340) read_fx();
        else if(y>=25 && y<36 && ((x>=348 && x<372)||(x>=377 && x<401))) {
            fx_pick=clamp(fx_pick+(x<372?-1:1),0,35);
            const char *name=fx_algorithm_name(fx_pick);
            if(name) notice=name;
        }
        else if(y>=91 && y<103) {
            if(x<206) {
                int proposed=clamp(field+(x<54?-100:x<110?100:x<161?-1:1),0,499);
                if(proposed>=210 && proposed<300) proposed=proposed>field?300:209;
                field=proposed;
            } else if(x>=217 && x<333) {
                _Alignas(2) Byte patch[]={176+fx,0,0,176+fx,32,field/100,192+fx,field%100};
                midi_write(7,patch);
                for(int i=0;i<128;i++) effects[fx][i]=255;
                notice="Patch sent. Read FX for the new algorithm.";
            }
        } else if(y>=133 && y<151 && x>=190 && x<446) set_control(11+fx,68,(x-190)/2);
        else if(y>=157 && y<170) {
            FxParam p;
            int count=fx_field(algorithm(),fx_param,&p);
            if(!count) return;
            if((x>=5 && x<41)||(x>=45 && x<81)) {
                fx_param=(fx_param+(x<41?count-1:1))%count;
                read_fx_field();
            } else {
                int delta=x>=298&&x<340?-1:x>=349&&x<391?1:
                          x>=400&&x<452?-10:x>=460&&x<512?10:0;
                if(!delta) return;
                int a=p.address&~1;
                if(effects[fx][a]>127 || effects[fx][a+1]>127) {read_fx_field();return;}
                int n=clamp(fx_value(&p)+delta,p.low,p.high);
                Byte pair[]={effects[fx][a],effects[fx][a+1]};
                if(p.width==1) pair[p.address&1]=n&127;
                else {pair[0]=(n>>7)&127;pair[1]=n&127;}
                if(set_data(4,fx,a,pair,2)) {
                    effects[fx][a]=effects[fx][a+1]=255;
                    read_fx_field();notice="Effect edit sent. Reading parameter.";
                }
            }
        }
    } else {
        if(routing_busy()) {notice="Routing transfer in progress.";return;}
        if(y>=142 && y<153) {
            if(x>=108 && x<135) routing_slot=clamp(routing_slot-1,1,9);
            if(x>=140 && x<167) routing_slot=clamp(routing_slot+1,1,9);
            if(x>=184 && x<284) routing_begin(0);
            return;
        }
        int b,c;route_address(&b,&c);
        if(y<39) {
            if(x>=160 && x<261) bus=clamp(bus+(x<211?-1:1),0,15);
            if(x>=277 && x<361) route_inputs=!route_inputs;
            if(x>=374 && x<452) request_data(2,b,c,route_inputs?10:16);
        } else if(y>=65 && y<131) {
            int i=(x-5)/78+8*((y-65)/36);
            if(x<5 || (x-5)%78>=72 || (y-65)%36>=29 || i<0 || i>=(route_inputs?10:16)) return;
            int old=route_inputs?input_route[bus][i]:route[bus][i];
            if(old>1) {request_data(2,b,c,route_inputs?10:16);notice="Reading bus switches. Select again after reply.";}
            else {
                Byte data=!old;
                if(set_data(2,b,c+i,&data,1)) {
                    request_data(2,b,c,route_inputs?10:16);notice="Routing change sent. Reading bus state.";
                }
            }
        }
    }
}

