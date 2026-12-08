/* TinyUSB CDC boundary for a Linux EmuMD guest. The test owns both PTY ends. */
#include "tusb.h"
#include <errno.h>
#include <fcntl.h>
#include <linux/magic.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/ioctl.h>
#include <sys/vfs.h>
#include <unistd.h>

static int device = -1;

bool tud_init(unsigned port) {
    const char *name = getenv("VS_EMUMD_PTY");
    if (!name || port != BOARD_TUD_RHPORT) return false;
    if (device >= 0) return true;
    device = open(name, O_RDWR | O_NOCTTY | O_NONBLOCK | O_CLOEXEC);
    if (device < 0) { perror("open VS_EMUMD_PTY"); return false; }
    struct statfs fs;
    if (fstatfs(device, &fs) < 0 || fs.f_type != DEVPTS_SUPER_MAGIC || !isatty(device)) {
        fprintf(stderr, "VS_EMUMD_PTY requires a Linux pseudo-terminal\n");
        close(device);
        device = -1;
    }
    return device >= 0;
}

bool tud_deinit(unsigned port) {
    if (port != BOARD_TUD_RHPORT) return false;
    if (device < 0) return true;
    int fd = device;
    device = -1;
    return close(fd) == 0;
}

bool tud_inited(void) { return device >= 0; }
bool tud_connect(void) { return device >= 0; }
bool tud_cdc_connected(void) { return device >= 0; }

unsigned tud_cdc_available(void) {
    int n = 0;
    if (ioctl(device, FIONREAD, &n) < 0) {
        perror("CDC FIONREAD");
        tud_deinit(BOARD_TUD_RHPORT);
        return 0;
    }
    return (unsigned)n;
}

int tud_cdc_read_char(void) {
    unsigned char c;
    ssize_t n = read(device, &c, 1);
    if (n == 1) return c;
    if (n == 0 || (errno != EAGAIN && errno != EINTR)) {
        if (n < 0) perror("CDC read");
        tud_deinit(BOARD_TUD_RHPORT);
    }
    return -1;
}

unsigned tud_cdc_write(const void *data, unsigned size) {
    ssize_t n = write(device, data, size);
    if (n < 0 && errno != EAGAIN && errno != EINTR) {
        perror("CDC write");
        tud_deinit(BOARD_TUD_RHPORT);
    }
    return n > 0 ? (unsigned)n : 0;
}

/* The kernel delivers writes immediately and services the PTY asynchronously. */
void tud_cdc_write_flush(void) {}
void tud_task_ext(uint32_t timeout_ms, bool in_isr) { (void)timeout_ms; (void)in_isr; }
