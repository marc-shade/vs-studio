/* POSIX adapter for the firmware dispatcher. Hatari mounts the same directory
   over GEMDOS. stdin/stdout are attached to a pseudo-terminal by the bench. */
#define _POSIX_C_SOURCE 200809L
#include "diagnostics.h"
#include "bridge.h"
#include "gem_bridge.h"
#include <errno.h>
#include <stdio.h>
#include <time.h>

int gem_store(const char *record,unsigned size) {
    FILE *f=fopen("../REMOTE/USB.TMP","wb");
    if (!f) return 0;
    int ok=fwrite(record,1,size,f)==size;
    return fclose(f)==0 && ok && rename("../REMOTE/USB.TMP","../REMOTE/CMD.TXT")==0;
}
int gem_read(enum gem_file file,unsigned total,unsigned offset,char *data,unsigned n) {
    const char *const paths[]={"../REMOTE/ACK.TXT","../REMOTE/SCREEN.PI","../REMOTE/KEYTBL.BIN"};
    FILE *f=fopen(paths[file],"rb");
    if (!f) return errno==ENOENT ? 0 : -1;
    int ok=!total || (fseek(f,0,SEEK_END)==0 && ftell(f)==(long)total);
    int count=-1;
    if (ok && fseek(f,(long)offset,SEEK_SET)==0) count=(int)fread(data,1,n,f);
    int failed=ferror(f);
    return fclose(f)==0 && !failed ? count : -1;
}
int vs_write_request(const char *s,unsigned n) {
    FILE *f=fopen("INBOX.TMP","wb");
    if (!f) return 0;
    int ok=fwrite(s,1,n,f)==n;
    return fclose(f)==0 && ok && rename("INBOX.TMP","REQUEST.JSN")==0;
}
int vs_read_reply(char *s,unsigned n) {
    FILE *f=fopen("REPLY.JSN","rb");
    if (!f) return errno==ENOENT ? 0 : -1;
    int len=(int)fread(s,1,n,f);
    int failed=ferror(f);
    return fclose(f)==0 && !failed ? len : -1;
}
int vs_read_frame(const char *id,unsigned block,unsigned char data[VS_FRAME_CHUNK]) {
    FILE *f=fopen(VS_FRAME_FILE,"rb");
    if (!f) return 0;
    char header[VS_ID_LEN];
    int ok=fread(header,1,sizeof header,f)==sizeof header && vs_equal(header,id,VS_ID_LEN)
        && fseek(f,VS_ID_LEN+block*VS_FRAME_CHUNK,SEEK_SET)==0
        && fread(data,1,VS_FRAME_CHUNK,f)==VS_FRAME_CHUNK;
    return fclose(f)==0 && ok;
}
int main(void) {
    unsigned n=0;
    int c;
    char line[GEM_LINE_CAP],reply[GEM_OUTPUT_CAP];
    while ((c=getchar())!=EOF) {
        if (n<sizeof line) line[n++]=(char)c;
        else n=sizeof line+1;
        if (c!='\n') continue;
        struct timespec ts;
        if (clock_gettime(CLOCK_MONOTONIC,&ts)!=0) return 1;
        uint32_t now=ts.tv_sec*1000u+ts.tv_nsec/1000000u;
        int size;
        if (n>2 && line[2]=='d') size=diag_line(line,n,now,0,reply);
        else size=n>2 && line[2]=='g' ? gem_line(line,n,now,reply) : vs_bridge_line(line,n,now,reply);
        if (size && (fwrite(reply,1,size,stdout)!=(unsigned)size || fflush(stdout)!=0)) return 1;
        n=0;
    }
    return ferror(stdin)!=0;
}
