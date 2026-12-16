/* Raw lwIP callbacks and mbedTLS run synchronously on the CYW43 poll core.
   TCP callbacks only hand off ciphertext. Dispatch happens in wifi_tls_tick. */
#include "wifi_control.h"
#include "wifi_tls.h"
#include "ff.h"
#include "network.h"
#include "rtc.h"
#include <strings.h>
#include "lwip/tcp.h"
#include "mbedtls/ssl.h"
#include "mbedtls/platform_util.h"
#ifdef VS_WIFI_SIGNAL
#include "bridge.h"
#include "gem_bridge.h"
#include <stdio.h>
#include <string.h>
#endif

#define CONTROL_PORT 41680

static bool has_key, tls_ready, joining, join_accepted, clock_started;
static unsigned char key[32];
static uint32_t clock_start;
static bool join_attempted;
static uint32_t last_join, last_listen;
static struct tcp_pcb *listener, *peer;
static ip_addr_t bound;
static struct pbuf *rx;
static u16_t offset;

static int hex_digit(char ch) {
    if (ch >= '0' && ch <= '9') return ch - '0';
    if (ch >= 'a' && ch <= 'f') return ch - 'a' + 10;
    if (ch >= 'A' && ch <= 'F') return ch - 'A' + 10;
    return -1;
}

static bool read_key(unsigned char key[32]) {
    FIL file;
    if (f_open(&file, "0:/VSNET.KEY", FA_READ) != FR_OK) return false;
    char text[66];
    UINT n = 0;
    FSIZE_t size = f_size(&file);
    bool ok = size >= 64 && size <= sizeof text &&
              f_read(&file, text, (UINT)size, &n) == FR_OK && n == size;
    if (f_close(&file) != FR_OK) ok = false;
    if (ok) {
        ok = n == 64 || (n == 65 && text[64] == '\n') ||
             (n == 66 && text[64] == '\r' && text[65] == '\n');
    }
    for (unsigned i = 0; ok && i < 32; ++i) {
        int hi = hex_digit(text[2*i]), lo = hex_digit(text[2*i+1]);
        ok = hi >= 0 && lo >= 0;
        if (ok) key[i] = (unsigned char)(16*hi + lo);
    }
    mbedtls_platform_zeroize(text, sizeof text);
    return ok;
}

/* Require a subdirectory of the SD volume, in absolute FatFs syntax. */
static bool separate_root(const char *root) {
    if (strncmp(root, "0:", 2) == 0) root += 2;
    if (*root != '/') return false;
    unsigned components = 0;
    while (*root) {
        root += strspn(root, "/");
        size_t n = strcspn(root, "/");
        if (!n) break;
        for (size_t i = 0; i < n; i++) {
            if ((unsigned char)root[i] < ' ' || root[i] == ':' || root[i] == '\\') return false;
        }
        if (root[n-1] == '.' || root[n-1] == ' ') return false;
        components++;
        root += n;
    }
    return components != 0;
}

/* FatFs interprets dot-dot itself. Keep guest filenames under the configured
   drive even when they contain parent references; reserve the PSK at SD root. */
bool wifi_guest_path_allowed(const char *root, const char *relative) {
    unsigned depth = 0;
    while (*relative) {
        relative += strspn(relative, "/\\");
        size_t n = strcspn(relative, "/\\");
        if (!n) break;
        for (size_t i = 0; i < n; i++)
            if ((unsigned char)relative[i] < ' ') return false;
        if (n == 2 && !memcmp(relative, "..", 2)) {
            if (!depth) return false;
            depth--;
        } else if (!(n == 1 && *relative == '.')) {
            size_t trimmed = n;
            while (trimmed && (relative[trimmed-1] == '.' || relative[trimmed-1] == ' ')) trimmed--;
            if (!depth && trimmed == 9 && !strncasecmp(relative, "VSNET.KEY", 9) &&
                !separate_root(root)) return false;
            depth++;
        }
        relative += n;
    }
    return true;
}

static bool station_configured(void) {
    SettingsConfigEntry *mode = settings_find_entry(gconfig_getContext(), PARAM_WIFI_MODE);
    return mode && !strcmp(mode->value, "1");
}

void wifi_control_prepare(const char *root) {
    if (!station_configured() || !separate_root(root)) return;
    has_key = read_key(key);
    if (!has_key) mbedtls_platform_zeroize(key, sizeof key);
}

static const ip_addr_t *station_address(void) {
    struct netif *sta = &cyw43_state.netif[CYW43_ITF_STA];
    const ip4_addr_t *ip = netif_ip4_addr(sta);
    if (!netif_is_up(sta) || !netif_is_link_up(sta) || ip4_addr1(ip) == 0 || ip4_addr1(ip) >= 224 ||
        ip4_addr_isloopback(ip) || ip4_addr_isbroadcast(ip, sta))
        return NULL;
    const uint32_t hosts = ~netif_ip4_netmask(sta)->addr;
    if (hosts && (hosts & ip->addr) == hosts) return NULL;
    return netif_ip_addr4(sta);
}

#ifdef VS_WIFI_SIGNAL
/* Owned by the USB loop, never called from a TLS callback or periodic poll.
   The CYW43 RSSI ioctl is synchronous. Avoid it with a command in progress. */
unsigned wifi_signal_request(const char *line, unsigned size, uint32_t now, char *reply) {
    static const char prefix[] = "{\"signal\":\"";
    const unsigned header = sizeof(prefix) - 1;
    if (size != header + 16 + 3 || memcmp(line, prefix, header) ||
        memcmp(line + header + 16, "\"}\n", 3)) return 0;
    const char *id = line + header;
    for (unsigned i = 0; i < 16; ++i) {
        if (hex_digit(id[i]) < 0 || (id[i] >= 'A' && id[i] <= 'F')) return 0;
    }
    static uint32_t last_read;
    static bool sampled;
    const char *result;
    char dbm[12] = "null";
    char quality[32] = "null";
    uint32_t elapsed = 0, retry = 0;
    bool connected = joining && join_accepted && station_address() != NULL;
    if (!connected) {
        result = "offline";
    } else if (gem_pending(now) || vs_bridge_pending(now) || rx) {
        result = "busy";
    } else if (sampled && now - last_read < 5000u) {
        result = "cooldown";
        retry = 5000u - (now - last_read);
    } else {
        int32_t rssi = 0;
        sampled = true;
        last_read = now;
        bool valid = network_getCurrentRssi(&rssi);
        elapsed = to_ms_since_boot(get_absolute_time()) - now;
        if (valid && rssi >= -127 && rssi < 0 && station_address() != NULL) {
            result = "ok";
            snprintf(dbm, sizeof dbm, "%ld", (long)rssi);
            snprintf(quality, sizeof quality, "\"%s\"", network_getSignalQualityLabel(rssi));
        } else {
            result = "unavailable";
        }
    }
#ifdef VS_EMUMD_WATCHDOG
    const char *source = "emumd";
#else
    const char *source = "pico";
#endif
    int count = snprintf(reply, GEM_OUTPUT_CAP,
        "{\"signal\":\"%.16s\",\"source\":\"%s\",\"result\":\"%s\","
        "\"rssi_dbm\":%s,\"quality\":%s,\"ms\":%lu,\"sample_ms\":%lu,\"retry_ms\":%lu}\n",
        id, source, result, dbm, quality, (unsigned long)now, (unsigned long)elapsed, (unsigned long)retry);
    return count > 0 && count < GEM_OUTPUT_CAP ? (unsigned)count : 0;
}
#endif

static void release_peer(void) {
    peer = NULL;
    if (rx) pbuf_free(rx);
    rx = NULL;
    offset = 0;
    wifi_tls_close();
}

static void on_error(void *arg, err_t error) {
    (void)arg;
    (void)error;
    release_peer(); /* lwIP already freed the PCB. */
}

static void abort_peer(void) {
    tcp_err(peer, NULL);
    tcp_abort(peer);
    release_peer();
}

static err_t on_receive(void *arg, struct tcp_pcb *pcb, struct pbuf *p, err_t err) {
    (void)arg;
    (void)pcb;
    if (!p || err != ERR_OK) {
        if (p) pbuf_free(p);
        abort_peer();
        return ERR_ABRT;
    }
    if (rx) return ERR_MEM; /* lwIP retains and retries this buffer. */
    rx = p;
    return ERR_OK;
}

static int tls_recv(void *arg, unsigned char *buf, size_t len) {
    (void)arg;
    if (!rx) return MBEDTLS_ERR_SSL_WANT_READ;
    u16_t available = rx->tot_len - offset;
    u16_t n = pbuf_copy_partial(rx, buf, len < available ? (u16_t)len : available, offset);
    if (!n) return MBEDTLS_ERR_SSL_INTERNAL_ERROR;
    tcp_recved(peer, n);
    offset += n;
    if (offset == rx->tot_len) {
        pbuf_free(rx);
        rx = NULL;
        offset = 0;
    }
    return n;
}

static int tls_send(void *arg, const unsigned char *buf, size_t len) {
    struct tcp_pcb *pcb = arg;
    u16_t room = tcp_sndbuf(pcb);
    if (!room) return MBEDTLS_ERR_SSL_WANT_WRITE;
    u16_t n = len < room ? (u16_t)len : room;
    err_t err = tcp_write(pcb, buf, n, TCP_WRITE_FLAG_COPY);
    if (err == ERR_MEM) return MBEDTLS_ERR_SSL_WANT_WRITE;
    if (err != ERR_OK) return MBEDTLS_ERR_SSL_INTERNAL_ERROR;
    tcp_output(pcb); /* Bytes accepted by tcp_write remain queued on backpressure. */
    return n;
}

static err_t on_accept(void *arg, struct tcp_pcb *pcb, err_t error) {
    (void)arg;
    if (!pcb) return ERR_MEM;
    const ip_addr_t *ip = station_address();
    if (error != ERR_OK || peer || !ip || !ip_addr_eq(ip, &pcb->local_ip) ||
        !wifi_tls_open(pcb, tls_send, tls_recv, to_ms_since_boot(get_absolute_time()))) {
        tcp_abort(pcb);
        return ERR_ABRT;
    }
    peer = pcb;
    tcp_nagle_disable(peer);
    tcp_err(peer, on_error);
    tcp_recv(peer, on_receive);
    return ERR_OK;
}

static void listen_on(const ip_addr_t *ip) {
    struct tcp_pcb *pcb = tcp_new_ip_type(IPADDR_TYPE_V4);
    if (!pcb) return;
    tcp_bind_netif(pcb, &cyw43_state.netif[CYW43_ITF_STA]);
    if (tcp_bind(pcb, ip, CONTROL_PORT) == ERR_OK)
        listener = tcp_listen_with_backlog(pcb, 1);
    if (!listener) {
        tcp_abort(pcb);
        return;
    }
    bound = *ip;
    tcp_accept(listener, on_accept);
}

static bool join_station(uint32_t now) {
    /* The setup LED can already own the radio. The upstream join helper
       enables its station interface and applies DHCP or static settings. */
    join_attempted = true;
    last_join = now;
    if (!joining && network_wifiInit(WIFI_MODE_STA) != 0) return false;
    joining = true;
    join_accepted = network_wifiStaConnectStart() == NETWORK_WIFI_STA_CONN_OK;
    return join_accepted;
}

bool wifi_control_boot_clock(uint32_t now) {
    /* Complete the optional RTC sync before the Atari samples CLOCK_SET.
       Neither the SD key nor TLS is involved in this boot state. */
    if (!station_configured()) return true;
    if (!joining && !join_station(now)) return true;
    network_safePoll();
    if (!clock_started) {
        if (!station_address()) return now - last_join >= 30000;
        if (!rtc_ntpBegin()) return true;
        clock_started = true;
        clock_start = now;
    }
    return !rtc_ntpPoll(now - clock_start >= 5000);
}

void wifi_control_tick(uint32_t now) {
    if (!has_key && !tls_ready) {
        if (joining) {
            cyw43_arch_disable_sta_mode();
            joining = false;
        }
        return;
    }
    if (joining) network_safePoll();
    const ip_addr_t *ip = join_accepted ? station_address() : NULL;
    if (listener && (!ip || !ip_addr_eq(ip, &bound))) {
        if (peer) abort_peer();
        tcp_close(listener);
        listener = NULL;
    }
    if (!ip) {
        if (!join_attempted || now - last_join >= 30000) join_station(now);
        return;
    }
    if (has_key) {
        tls_ready = wifi_tls_init(key);
        mbedtls_platform_zeroize(key, sizeof key);
        has_key = false;
    }
    if (tls_ready && !listener && now - last_listen >= 1000) {
        last_listen = now;
        listen_on(ip);
    }
    /* Accept runs inside network_safePoll, potentially after this tick began. */
    if (peer && !wifi_tls_tick(to_ms_since_boot(get_absolute_time()))) abort_peer();
}
