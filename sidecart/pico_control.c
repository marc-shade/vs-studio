/* Drives Emulator runtime adapter. Called from its single emulation loop. */
#include "pico_control.h"
#include "bridge.h"
#include "ff.h"
#include "pico/stdlib.h"
#include "tusb.h"
#include <stdio.h>
#include <string.h>
#include <strings.h>

static char request_path[144], reply_path[144], frame_path[144];
static bool ready, runtime, usb_ok;
static char line[VS_REQUEST_SIZE], reply[VS_REPLY_CAP];
static unsigned used, sent, output;

static uint32_t now_ms(void) {return to_ms_since_boot(get_absolute_time());}

static int store(const char *path,const char *record,unsigned n) {
    FIL f;
    FRESULT r=f_open(&f,path,FA_WRITE|FA_CREATE_ALWAYS);
    if (r==FR_LOCKED) return -1;
    if (r!=FR_OK) return 0;
    UINT written=0;
    r=f_write(&f,record,n,&written);
    return f_close(&f)==FR_OK && r==FR_OK && written==n;
}

bool vs_control_prepare(const char *root) {
    char dir[120], marker[144];
    int len=snprintf(dir,sizeof dir,"%s%sVSCTRL",root,
                     *root && root[strlen(root)-1]=='/' ? "" : "/");
    if (len<0 || len>=(int)sizeof dir) return false;
    FRESULT r=f_mkdir(dir);
    if (r!=FR_OK && r!=FR_EXIST) return false;
    snprintf(marker,sizeof marker,"%s/READY.VS1",dir);
    snprintf(request_path,sizeof request_path,"%s/REQUEST.JSN",dir);
    snprintf(reply_path,sizeof reply_path,"%s/REPLY.JSN",dir);
    snprintf(frame_path,sizeof frame_path,"%s/" VS_FRAME_FILE,dir);
    ready=store(marker,"VS1\n",4)==1;
    return ready;
}
int vs_write_request(const char *record,unsigned n) {
    return ready ? store(request_path,record,n) : 0;
}
int vs_read_reply(char *record,unsigned capacity) {
    FIL f;
    FRESULT r=f_open(&f,reply_path,FA_READ);
    if (r==FR_NO_FILE || r==FR_LOCKED) return 0;
    if (r!=FR_OK) return -1;
    UINT size=0;
    r=f_read(&f,record,capacity,&size);
    return f_close(&f)==FR_OK && r==FR_OK ? (int)size : -1;
}
int vs_read_frame(const char *id,unsigned block,unsigned char data[VS_FRAME_CHUNK]) {
    FIL f;
    if (!ready || f_open(&f,frame_path,FA_READ)!=FR_OK) return 0;
    char header[VS_ID_LEN];
    UINT size;
    int ok=f_size(&f)==VS_ID_LEN+VS_FRAME_BYTES &&
        f_read(&f,header,sizeof header,&size)==FR_OK && size==sizeof header &&
        vs_equal(header,id,VS_ID_LEN) && f_lseek(&f,VS_ID_LEN+block*VS_FRAME_CHUNK)==FR_OK &&
        f_read(&f,data,VS_FRAME_CHUNK,&size)==FR_OK && size==VS_FRAME_CHUNK;
    return f_close(&f)==FR_OK && ok;
}
bool vs_control_idle_path(const char *path) {
    return ready && !strcasecmp(path,request_path) && !vs_bridge_pending(now_ms());
}
bool vs_control_runtime(void) {return runtime;}

void vs_control_start(void) {
    if (!ready) return;
    if (tud_inited()) {
        tud_disconnect();
        tud_deinit(BOARD_TUD_RHPORT);
        sleep_ms(30); /* Let the host retire the setup-mode MSC device. */
    }
    runtime=true;
    usb_ok=tud_init(BOARD_TUD_RHPORT);
    if (usb_ok) tud_connect();
}
void vs_control_tick(void) {
    if (!usb_ok) return;
    tud_task_ext(0,false);
    if (!tud_cdc_connected()) {used=sent=output=0;return;}
    if (sent<output) {
        sent+=tud_cdc_write(reply+sent,output-sent);
        tud_cdc_write_flush();
        return;
    }
    /* Bound the work per cartridge loop even when the host floods the port. */
    for (unsigned i=0;i<64 && tud_cdc_available();i++) {
        int c=tud_cdc_read_char();
        if (c<0) break;
        if (used<sizeof line) line[used++]=(char)c;
        else used=sizeof line+1;
        if (c=='\n') {
            output=vs_bridge_line(line,used,now_ms(),reply);
            used=sent=0;
            break;
        }
    }
}
