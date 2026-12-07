#include "studio.h"

extern long appl_init(void),studio_exit(void),xb_getrez(void),xb_physbase(void);
extern long studio_mouse(long shape),wind_update(long mode),xb_setcolor(long index,long color);
extern const Byte *studio_font(void);
extern void studio_present(Word *destination,const Word *source);
static Word *surface,*physical;
static const Byte *font;
static int palette[4];

#ifdef STUDIO_PHASE_PROBE
/* Two stage letters and a hex sequence number, drawn without traps or I/O.
   The front buffer remains readable if the next call never returns. The back
   buffer carries the same mark through a screen copy or USB screen capture. */
void probe_mark(const char code[2]) {
    static Byte count;
    static const char hex[]="0123456789ABCDEF";
    count++;
    const Byte *glyph=font;
    for(int row=1;row<=8;row++,glyph+=256) {
        Word tag=((Word)glyph[(Byte)code[0]]<<8)|glyph[(Byte)code[1]];
        Word seq=((Word)glyph[(Byte)hex[count>>4]]<<8)|glyph[(Byte)hex[count&15]];
        volatile Word *front=physical+80*row;
        Word *back=surface+80*row;
        front[0]=front[1]=back[0]=back[1]=tag;
        front[2]=front[3]=back[2]=back[3]=seq;
    }
}
#endif

int screen_open(void) {
    if(appl_init()<0) return 0;
    if(xb_getrez()!=1) {studio_exit(); return 0;}
    surface=(Word*)gd_malloc(32000); physical=(Word*)xb_physbase(); font=studio_font();
    if((long)surface<=0 || !font) {studio_exit();return 0;}
    wind_update(1); wind_update(3);
    studio_mouse(0); /* GEM arrow, with the click point at the tip. */
    const int rgb[4]={0x776,0x730,0x054,0x001};
    for(int i=0;i<4;i++) palette[i]=xb_setcolor(i,rgb[i]);
    return 1;
}
void screen_close(void) {
    for(int i=0;i<4;i++) xb_setcolor(i,palette[i]);
    wind_update(2);wind_update(0);studio_exit();
}
/* Draw into the private frame. The mouse stays live while drawing. */
void cursor(int start) {
    if(!start) {
        probe_mark("MH"); studio_mouse(256);
        probe_mark("CP"); studio_present(physical,surface);
        probe_mark("MS"); studio_mouse(257);
    }
}
#ifdef VS_CONTROL_DRIVE
const Word *studio_frame(void) {return surface;}
#endif
int mouse_y(int y) {return y;}
static void paint(Word *dst,Word mask,int color) {
    dst[0]=(dst[0]&~mask)|((color&1)?mask:0);
    dst[1]=(dst[1]&~mask)|((color&2)?mask:0);
}
void box(int x,int y,int w,int h,int color) {
    color=color==1?3:color==3?1:color;
    if(x<0 || y<0 || w<=0 || h<=0 || x>=640 || y>=200) return;
    if(w>640-x) w=640-x;
    if(h>200-y) h=200-y;
    int last=(x+w-1)>>4,first=x>>4;
    Word l=65535U>>(x&15),r=(Word)(65535U<<(15-((x+w-1)&15)));
    Word *row=surface+y*80+first*2;
    for(int line=0;line<h;line++,row+=80) {
        Word *d=row;
        if(last==first) {paint(d,l&r,color);continue;}
        paint(d,l,color); d+=2;
        for(int g=first+1;g<last;g++,d+=2) {
            d[0]=(color&1)?65535:0;d[1]=(color&2)?65535:0;
        }
        paint(d,r,color);
    }
}
void label(int x,int y,const char *s,int color) {
    color=color==1?3:color==3?1:color;
    if(x<0 || y<0 || y+8>200) return;
    while(*s && x+8<=640) {
        const Byte *glyph=font+(Byte)*s++;
        Word *dest=surface+y*80+(x>>4)*2;
        int shift=8-(x&15);
        for(int i=0;i<8;i++,glyph+=256,dest+=80) {
            if(shift>=0) paint(dest,(Word)*glyph<<shift,color);
            else {
                paint(dest,*glyph>>-shift,color);
                paint(dest+2,(Word)*glyph<<(16+shift),color);
            }
        }
        x+=8;
    }
}
void number(int x,int y,int n,int color) {
    char digits[12];char *p=digits+sizeof digits;*--p=0;
    do {*--p='0'+n%10;n/=10;} while(n && p>digits);
    label(x,y,p,color);
}

