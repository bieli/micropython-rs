// Wi-Fi for the Rust side's wifi_* functions (rust/src/wifi.rs, the `wifi`
// feature), over the SDK's esp_wifi and tcpip_adapter (lwIP). The SDK runs
// the radio and the IP stack in tasks of its own, above the interpreter's:
// nothing needs polling from Python. Started at the first wifi_active(1) or
// wifi_ap_active(1): a script that doesn't use Wi-Fi leaves its RAM alone.
//
// The status codes are MicroPython's (network.STAT_*), as on the ESP32
// boards. Only referenced from wifi.rs: without the feature this file isn't
// linked.
#include <string.h>

#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "esp_event.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "nvs_flash.h"
#include "tcpip_adapter.h"
#include "lwip/netdb.h"
#include "lwip/sockets.h"

#define ERR_VALUE -1
#define ERR_IO -2

#define STAT_IDLE 1000
#define STAT_CONNECTING 1001
#define STAT_GOT_IP 1010
#define STAT_BEACON_TIMEOUT 200
#define STAT_NO_AP_FOUND 201
#define STAT_WRONG_PASSWORD 202
#define STAT_ASSOC_FAIL 203

// A connect() is tried this many times before its failure is the status
#define CONNECT_TRIES 4

static int ready;
static int init_here(void);
static int sta_on, ap_on;
static volatile int status = STAT_IDLE;
static volatile int want_connected, tries;
// The failure a connect() ends with: a wrong password seen in any try wins
// (the last try often fails with a plain "connection failed", 205)
static volatile int fail_status;

static void on_event(void *arg, esp_event_base_t base, int32_t id, void *data) {
    if (base == WIFI_EVENT && id == WIFI_EVENT_STA_DISCONNECTED) {
        int reason = ((wifi_event_sta_disconnected_t *)data)->reason;
        int s;
        switch (reason) {
        case WIFI_REASON_NO_AP_FOUND: s = STAT_NO_AP_FOUND; break;
        case WIFI_REASON_AUTH_EXPIRE:
        case WIFI_REASON_4WAY_HANDSHAKE_TIMEOUT:
        case WIFI_REASON_AUTH_FAIL:
        case WIFI_REASON_HANDSHAKE_TIMEOUT: s = STAT_WRONG_PASSWORD; break;
        case WIFI_REASON_BEACON_TIMEOUT: s = STAT_BEACON_TIMEOUT; break;
        default: s = STAT_ASSOC_FAIL; break;
        }
        if (s == STAT_WRONG_PASSWORD || !fail_status) fail_status = s;
        // Lost or not found yet: again, a few times (a dropped connection
        // comes back by itself, as on MicroPython)
        if (want_connected && (status == STAT_GOT_IP || ++tries < CONNECT_TRIES)) {
            if (status == STAT_GOT_IP) tries = 0;
            status = STAT_CONNECTING;
            esp_wifi_connect();
        } else {
            status = want_connected ? fail_status : STAT_IDLE;
        }
    } else if (base == IP_EVENT && id == IP_EVENT_STA_GOT_IP) {
        status = STAT_GOT_IP;
        tries = 0;
        fail_status = 0;
    }
}

// The SDK's Wi-Fi calls (starting it: NVS, the radio's calibration, its
// tasks; connecting, scanning, DNS and sockets) take a few KB of stack each:
// they run in a short task of their own, not on the interpreter's, which is
// nearly full under a script and waits meanwhile
struct job {
    int (*fn)(void *);
    void *arg;
    int result;
    TaskHandle_t caller;
};

static void job_task(void *p) {
    struct job *j = p;
    j->result = j->fn(j->arg);
    xTaskNotifyGive(j->caller);
    vTaskDelete(NULL);
}

static int in_task(int (*fn)(void *), void *arg) {
    struct job j = {fn, arg, ERR_IO, xTaskGetCurrentTaskHandle()};
    if (xTaskCreate(job_task, "mpy_wifi", 3072, &j, 7, NULL) != pdPASS) return ERR_IO;
    ulTaskNotifyTake(pdTRUE, portMAX_DELAY);
    return j.result;
}

static int init_job(void *arg) { return init_here(); }

static int init(void) {
    if (ready) return 0;
    int r = in_task(init_job, NULL);
    if (r == 0) ready = 1;
    return r;
}

static int init_here(void) {
    // The radio's calibration data and the SDK's Wi-Fi state live in NVS
    esp_err_t e = nvs_flash_init();
    if (e == ESP_ERR_NVS_NO_FREE_PAGES) {
        nvs_flash_erase();  // the partition held something else (the old firmware's data)
        e = nvs_flash_init();
    }
    if (e != ESP_OK) return ERR_IO;
    tcpip_adapter_init();
    if (esp_event_loop_create_default() != ESP_OK) return ERR_IO;
    wifi_init_config_t cfg = WIFI_INIT_CONFIG_DEFAULT();
    if (esp_wifi_init(&cfg) != ESP_OK) return ERR_IO;
    // Settings in RAM only: a script's network isn't written to the flash
    esp_wifi_set_storage(WIFI_STORAGE_RAM);
    esp_event_handler_register(WIFI_EVENT, ESP_EVENT_ANY_ID, on_event, NULL);
    esp_event_handler_register(IP_EVENT, IP_EVENT_STA_GOT_IP, on_event, NULL);
    return 0;
}

static int apply_mode_here(void);
static int apply_mode_job(void *arg) { return apply_mode_here(); }
static int apply_mode(void) { return in_task(apply_mode_job, NULL); }

// The radio's mode from what's on: the station, the access point, both
static int apply_mode_here(void) {
    wifi_mode_t mode = sta_on && ap_on ? WIFI_MODE_APSTA : sta_on ? WIFI_MODE_STA : ap_on ? WIFI_MODE_AP : WIFI_MODE_NULL;
    if (mode == WIFI_MODE_NULL) {
        esp_wifi_stop();
        return 0;
    }
    if (esp_wifi_set_mode(mode) != ESP_OK) return ERR_IO;
    return esp_wifi_start() == ESP_OK ? 0 : ERR_IO;
}

// on: 1 on, 0 off, -1 only asks; returns whether it's on (or an error)
int mp_wifi_active(int on) {
    if (on < 0) return sta_on;
    if (on && init() < 0) return ERR_IO;
    if (!ready) return 0;
    if (!on) {
        want_connected = 0;
        esp_wifi_disconnect();
        status = STAT_IDLE;
    }
    sta_on = on;
    int r = apply_mode();
    return r < 0 ? r : sta_on;
}

int mp_wifi_ap_active(int on) {
    if (on < 0) return ap_on;
    if (on && init() < 0) return ERR_IO;
    if (!ready) return 0;
    ap_on = on;
    int r = apply_mode();
    return r < 0 ? r : ap_on;
}

static int connect_job(void *arg) {
    wifi_config_t *c = arg;
    want_connected = 0;
    esp_wifi_disconnect();
    // The last attempt's disconnect event first (it must not count as a try)
    vTaskDelay(100 / portTICK_PERIOD_MS);
    if (esp_wifi_set_config(ESP_IF_WIFI_STA, c) != ESP_OK) return ERR_IO;
    tries = 0;
    fail_status = 0;
    status = STAT_CONNECTING;
    want_connected = 1;
    // After failed attempts the driver can still be busy: once more, later
    esp_err_t e = esp_wifi_connect();
    if (e != ESP_OK) {
        vTaskDelay(500 / portTICK_PERIOD_MS);
        e = esp_wifi_connect();
    }
    if (e != ESP_OK) {
        want_connected = 0;
        status = STAT_IDLE;
        return ERR_IO;
    }
    return 0;
}

int mp_wifi_connect(const char *ssid, int ssid_len, const char *key, int key_len) {
    if (!sta_on) return ERR_IO;  // wlan.active(True) first, as on MicroPython
    if (ssid_len < 1 || ssid_len > 32 || key_len > 64) return ERR_VALUE;
    static wifi_config_t c;
    memset(&c, 0, sizeof c);
    memcpy(c.sta.ssid, ssid, ssid_len);
    memcpy(c.sta.password, key, key_len);
    return in_task(connect_job, &c);
}

void mp_wifi_disconnect(void) {
    want_connected = 0;
    if (ready) esp_wifi_disconnect();
    status = STAT_IDLE;
}

int mp_wifi_status(void) { return status; }

// The connection's signal strength in dBm into *rssi (a negative number,
// so not the return value, which is 0 or an error)
int mp_wifi_rssi(int *rssi) {
    wifi_ap_record_t ap;
    if (!ready || status != STAT_GOT_IP || esp_wifi_sta_get_ap_info(&ap) != ESP_OK) return ERR_IO;
    *rssi = ap.rssi;
    return 0;
}

// (IP, netmask, gateway, DNS) as lwIP keeps them: the first byte lowest
int mp_wifi_ifconfig(int ap, uint32_t out[4]) {
    memset(out, 0, 4 * sizeof out[0]);
    if (!ready) return 0;
    tcpip_adapter_if_t ifx = ap ? TCPIP_ADAPTER_IF_AP : TCPIP_ADAPTER_IF_STA;
    tcpip_adapter_ip_info_t ip;
    if (tcpip_adapter_get_ip_info(ifx, &ip) == ESP_OK) {
        out[0] = ip.ip.addr;
        out[1] = ip.netmask.addr;
        out[2] = ip.gw.addr;
    }
    tcpip_adapter_dns_info_t dns;
    if (!ap && tcpip_adapter_get_dns_info(ifx, TCPIP_ADAPTER_DNS_MAIN, &dns) == ESP_OK) {
        out[3] = dns.ip.addr;
    } else if (ap) {
        out[3] = out[0];
    }
    return 0;
}

void mp_wifi_mac(int ap, uint8_t *out) { esp_read_mac(out, ap ? ESP_MAC_WIFI_SOFTAP : ESP_MAC_WIFI_STA); }

// An access point found by mp_wifi_scan (the same layout as wifi.rs's ApInfo)
typedef struct {
    uint8_t ssid[33];
    uint8_t bssid[6];
    uint8_t channel;
    int8_t rssi;
    uint8_t authmode;
} mp_ap_t;

struct scan_args {
    mp_ap_t *out;
    int max;
};

static int scan_here(mp_ap_t *out, int max);
static int scan_job(void *arg) {
    struct scan_args *a = arg;
    return scan_here(a->out, a->max);
}

// Scans (about 2 s; the station must be on), keeps up to max of the strongest
int mp_wifi_scan(mp_ap_t *out, int max) {
    if (!sta_on) return ERR_IO;
    struct scan_args a = {out, max};
    return in_task(scan_job, &a);
}

static int scan_here(mp_ap_t *out, int max) {
    if (esp_wifi_scan_start(NULL, true) != ESP_OK) return ERR_IO;
    uint16_t n = 0;
    esp_wifi_scan_get_ap_num(&n);
    if (n > max) n = max;
    wifi_ap_record_t *recs = malloc(n ? n * sizeof *recs : 1);
    if (!recs) return ERR_IO;
    if (esp_wifi_scan_get_ap_records(&n, recs) != ESP_OK) {
        free(recs);
        return ERR_IO;
    }
    for (int i = 0; i < n; i++) {
        memcpy(out[i].ssid, recs[i].ssid, 33);
        out[i].ssid[32] = 0;
        memcpy(out[i].bssid, recs[i].bssid, 6);
        out[i].channel = recs[i].primary;
        out[i].rssi = recs[i].rssi;
        out[i].authmode = recs[i].authmode;
    }
    free(recs);
    return n;
}

static int ap_config_job(void *arg) {
    // The mode first: the AP's settings are only taken with the AP in it
    int was = ap_on;
    ap_on = 1;
    apply_mode_here();
    esp_err_t e = esp_wifi_set_config(ESP_IF_WIFI_AP, (wifi_config_t *)arg);
    ap_on = was;
    apply_mode_here();
    return e == ESP_OK ? 0 : ERR_VALUE;
}

int mp_wifi_ap_config(const char *ssid, int ssid_len, const char *key, int key_len, int authmode, int channel,
                      int hidden, int max_clients) {
    if (ssid_len < 1 || ssid_len > 32 || key_len > 64 || channel < 1 || channel > 13 || max_clients < 1 ||
        max_clients > 8 || authmode < 0 || authmode > WIFI_AUTH_WPA_WPA2_PSK) {
        return ERR_VALUE;
    }
    if (authmode != WIFI_AUTH_OPEN && key_len < 8) return ERR_VALUE;  // WPA needs 8 characters at least
    if (init() < 0) return ERR_IO;
    static wifi_config_t c;
    memset(&c, 0, sizeof c);
    memcpy(c.ap.ssid, ssid, ssid_len);
    c.ap.ssid_len = ssid_len;
    memcpy(c.ap.password, key, key_len);
    c.ap.authmode = authmode;
    c.ap.channel = channel;
    c.ap.ssid_hidden = hidden;
    c.ap.max_connection = max_clients;
    c.ap.beacon_interval = 100;
    return in_task(ap_config_job, &c);
}

// The MAC addresses of the devices joined to the access point (6 bytes each)
int mp_wifi_ap_stations(uint8_t *out, int max) {
    if (!ready || !ap_on) return 0;
    wifi_sta_list_t list;
    if (esp_wifi_ap_get_sta_list(&list) != ESP_OK) return 0;
    int n = list.num < max ? list.num : max;
    for (int i = 0; i < n; i++) memcpy(out + 6 * i, list.sta[i].mac, 6);
    return n;
}

// Seconds from 1900 (NTP's epoch) to 2000-01-01
#define NTP_TO_2000 3155673600LL

// Asks an NTP server: microseconds since 2000-01-01 (UTC), with half the
// round trip added; negative: no answer (or no such host)
struct ntp_args {
    char name[64];
    int timeout_ms;
    long long result;
};

static long long ntp_here(const char *name, int timeout_ms);
static int ntp_job(void *arg) {
    struct ntp_args *a = arg;
    a->result = ntp_here(a->name, a->timeout_ms);
    return 0;
}

long long mp_wifi_ntp(const char *host, int host_len, int timeout_ms) {
    static struct ntp_args a;
    if (host_len < 1 || host_len >= (int)sizeof a.name) return ERR_VALUE;
    if (status != STAT_GOT_IP) return ERR_IO;
    memcpy(a.name, host, host_len);
    a.name[host_len] = 0;
    a.timeout_ms = timeout_ms;
    a.result = ERR_IO;
    in_task(ntp_job, &a);
    return a.result;
}

static long long ntp_here(const char *name, int timeout_ms) {
    struct addrinfo hints = {.ai_family = AF_INET, .ai_socktype = SOCK_DGRAM}, *res = NULL;
    if (getaddrinfo(name, "123", &hints, &res) != 0 || !res) return ERR_IO;
    int s = socket(AF_INET, SOCK_DGRAM, 0);
    if (s < 0) {
        freeaddrinfo(res);
        return ERR_IO;
    }
    struct timeval tv = {.tv_sec = timeout_ms / 1000, .tv_usec = timeout_ms % 1000 * 1000};
    setsockopt(s, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof tv);
    uint8_t pkt[48] = {0x1b};  // version 3, client
    int64_t sent = esp_timer_get_time();
    int ok = sendto(s, pkt, sizeof pkt, 0, res->ai_addr, res->ai_addrlen) == sizeof pkt &&
             recv(s, pkt, sizeof pkt, 0) == sizeof pkt;
    int64_t round_trip = esp_timer_get_time() - sent;
    close(s);
    freeaddrinfo(res);
    if (!ok) return ERR_IO;
    // The transmit timestamp: seconds and a 32-bit fraction, big-endian
    uint32_t secs = (uint32_t)pkt[40] << 24 | pkt[41] << 16 | pkt[42] << 8 | pkt[43];
    uint32_t frac = (uint32_t)pkt[44] << 24 | pkt[45] << 16 | pkt[46] << 8 | pkt[47];
    // The era wraps in 2036 (then secs is small)
    long long s2000 = secs >= NTP_TO_2000 ? (long long)secs - NTP_TO_2000 : (long long)secs + (1LL << 32) - NTP_TO_2000;
    return s2000 * 1000000 + ((long long)frac * 1000000 >> 32) + round_trip / 2;
}
