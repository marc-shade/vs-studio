/* POSIX adapter for the firmware dispatcher. Hatari mounts the same directory
   over GEMDOS. stdin/stdout are attached to a pseudo-terminal by the bench. */
#define _POSIX_C_SOURCE 200809L
#include "bridge.h"
#include <errno.h>
#include <stdio.h>
#include <time.h>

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
    char line[VS_REQUEST_SIZE],reply[VS_REPLY_CAP];
    while ((c=getchar())!=EOF) {
        if (n<sizeof line) line[n++]=(char)c;
        else n=sizeof line+1;
        if (c!='\n') continue;
        struct timespec ts;
        if (clock_gettime(CLOCK_MONOTONIC,&ts)!=0) return 1;
        int size=vs_bridge_line(line,n,ts.tv_sec*1000u+ts.tv_nsec/1000000u,reply);
        if (size && (fwrite(reply,1,size,stdout)!=(unsigned)size || fflush(stdout)!=0)) return 1;
        n=0;
    }
    return ferror(stdin)!=0;
}
