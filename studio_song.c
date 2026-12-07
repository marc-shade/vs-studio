#include "studio.h"

Song *song;
static Song *incoming;
static Byte *file_data;
#define FILE_CAP (MAX_EVENTS * 7 + 128)

int studio_files_init(void) {
    song = (Song *)gd_malloc(sizeof(Song));
    incoming = (Song *)gd_malloc(sizeof(Song));
    file_data = (Byte *)gd_malloc(FILE_CAP);
    if ((long)song <= 0 || (long)incoming <= 0 || (long)file_data <= 0) return 0;
    song->count=0; song->bars=4; song->bpm=120;
    return 1;
}

int lower_event(const Song *s,int tick) {
    int lo=0, hi=s->count;
    while(lo<hi) {
        int mid=lo+(hi-lo)/2;
        if(s->events[mid].tick<tick) lo=mid+1; else hi=mid;
    }
    return lo;
}

int insert_event(Song *s,int tick,int st,int a,int b) {
    if(tick<0 || tick>=SONG_LIMIT || s->count>=MAX_EVENTS) return 0;
    int pos=lower_event(s,tick+1);
    for(int i=s->count;i>pos;i--) s->events[i]=s->events[i-1];
    Event *e=&s->events[pos];
    e->tick=tick; e->status=st; e->a=a; e->b=b; e->reserved=0;
    s->count++;
    return 1;
}

static Byte *put_vlq(Byte *p,unsigned value) {
    Byte digits[4];
    int n=0;
    digits[n++]=value&127;
    while((value>>=7)) digits[n++]=128|(value&127);
    while(n) *p++=digits[--n];
    return p;
}

static int channel_bytes(int st) {
    return (st&0xe0)==0xc0 ? 1 : 2;
}

static int encode(void) {
    const Byte header[]={'M','T','h','d',0,0,0,6,0,0,0,1,0,24,'M','T','r','k',0,0,0,0};
    Byte *p=file_data;
    for(unsigned i=0;i<sizeof header;i++) *p++=header[i];
    unsigned us=60000000UL/song->bpm;
    *p++=0; *p++=255; *p++=81; *p++=3;
    *p++=us>>16; *p++=us>>8; *p++=us;
    int prev=0;
    for(int i=0;i<song->count;i++) {
        Event *e=&song->events[i];
        p=put_vlq(p,e->tick-prev); prev=e->tick;
        *p++=e->status; *p++=e->a;
        if(channel_bytes(e->status)==2) *p++=e->b;
    }
    p=put_vlq(p,song->bars*BAR-prev); *p++=255; *p++=47; *p++=0;
    unsigned size=p-file_data-22;
    file_data[20]=size>>8; file_data[21]=size;
    return p-file_data;
}

static int variable(const Byte **cursor,const Byte *end) {
    int result=0;
    for(int i=0;i<4 && *cursor<end;i++) {
        unsigned x=*(*cursor)++;
        result=result*128+(x&127);
        if(!(x&128)) return result;
    }
    return -1;
}

/* Session files use SMF format 0, one fixed tempo, 4/4 and 24 PPQN.
   Unsupported files are left on disk and the open song survives a failed load. */
static int decode(int size) {
    const Byte *p=file_data,*end=p+size;
    const Byte header[]={'M','T','h','d',0,0,0,6,0,0,0,1,0,24,'M','T','r','k'};
    if(size<26) return 0;
    for(unsigned i=0;i<sizeof header;i++) if(p[i]!=header[i]) return 0;
    if(p[18] || p[19] || 22+(p[20]<<8)+p[21]!=size) return 0;
    p+=22;
    int tick=0,running=0;
    incoming->count=0; incoming->bpm=120;
    while(p<end) {
        int delta=variable(&p,end);
        if(delta<0 || delta>SONG_LIMIT-tick || p==end) return 0;
        tick+=delta;
        if(*p==255) {
            if(end-p<3) return 0;
            int type=p[1]; p+=2;
            int n=variable(&p,end);
            if(n<0 || n>end-p) return 0;
            if(type==47) {
                if(n || p!=end || !tick || tick%BAR) return 0;
                if(incoming->count && incoming->events[incoming->count-1].tick>=tick) return 0;
                incoming->bars=tick/BAR;
                return 1;
            }
            if(type!=81 || tick!=0 || n!=3) return 0;
            unsigned us=((unsigned)p[0]<<16)|(p[1]<<8)|p[2];
            if(!us) return 0;
            int bpm=(60000000UL+us/2)/us;
            if(bpm<30 || bpm>250) return 0;
            incoming->bpm=bpm; p+=n; running=0; continue;
        }
        if(*p&128) running=*p++;
        if(running<128 || running>=240) return 0;
        int n=channel_bytes(running);
        if(end-p<n || p[0]>=128 || (n==2 && p[1]>=128)) return 0;
        if(!insert_event(incoming,tick,running,p[0],n==1?0:p[1])) return 0;
        p+=n;
    }
    return 0;
}

static void filenames(int slot,char *mid,char *tmp,char *bak) {
    mid[4]=tmp[4]=bak[4]='0'+slot;
}

int save_song(int slot) {
    char mid[]="SONG0.MID", tmp[]="SONG0.TMP", bak[]="SONG0.BAK";
    filenames(slot,mid,tmp,bak);
    int len=encode();
    long f=gd_fcreate(tmp,0);
    if(f<0) return 0;
    int written=gd_fwrite(f,len,file_data)==len;
    if(gd_fclose(f)<0 || !written) return 0;
    return commit_temp_file(tmp,mid,bak);
}

int commit_temp_file(const char *tmp,const char *mid,const char *bak) {
    long f=gd_fopen(mid,0);
    int old=f>=0;
    if(old) {
        if(gd_fclose(f)<0) return 0;
        long removed=gd_fdelete(bak);
        if(removed<0 && removed!=-33) return 0;
        if(gd_frename(mid,bak)<0) return 0;
    } else if(f!=-33) return 0;
    if(gd_frename(tmp,mid)<0) {
        if(old) gd_frename(bak,mid);
        return 0;
    }
    return 1;
}

int load_song(int slot) {
    char mid[]="SONG0.MID";
    mid[4]='0'+slot;
    long f=gd_fopen(mid,0);
    if(f<0) return 0;
    long n=gd_fseek(0,f,2);
    int ok=n>0 && n<=FILE_CAP && gd_fseek(0,f,0)==0 && gd_fread(f,n,file_data)==n;
    if(gd_fclose(f)<0 || !ok || !decode(n)) return 0;
    Song *old=song; song=incoming; incoming=old;
    return 1;
}


/* On an ST the application owns this GEMDOS session. Skip recovery files too. */
int create_midi_session(void) {
    for(int slot=1;slot<=9;slot++) {
        char files[][10]={"SONG0.MID","SONG0.BAK","SONG0.TMP"};
        int occupied=0;
        for(int i=0;i<3;i++) {
            files[i][4]='0'+slot;
            long f=gd_fopen(files[i],0);
            if(f>=0) {if(gd_fclose(f)<0) return -1;occupied=1;break;}
            if(f!=-33) return -1;
        }
        if(occupied) continue;
        Song *old=song;song=incoming;
        song->count=0;song->bars=4;song->bpm=120;
        if(!save_song(slot)) {song=old;return -1;}
        incoming=old;return slot;
    }
    return 0;
}
