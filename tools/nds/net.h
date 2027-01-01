#include <malloc.h>
#include <stdarg.h>
#include <wfc.h>
#include "ember_nds_net.h"

enum { NET_OFF, NET_INIT, NET_START, NET_JOIN, NET_READY, NET_FAILED };
#define NET_START_SECONDS 5
#define NET_ASSOC_SECONDS 20
#define NET_DHCP_SECONDS 15
#define NET_IDLE_SECONDS 10
#define NET_CLOSE_MS 250
#define NET_SECONDS(n) ((u64)TICK_FREQ*(n))
#define NET_VCOUNT (*(volatile u16 *)0x04000006)

volatile u32 ember_net_state, ember_net_status, ember_net_joins, ember_net_failures, ember_net_assoc_ticks;
volatile s32 ember_net_code, ember_net_last_errno;
volatile u32 ember_net_socket_errors, ember_net_panics, ember_net_pump_in_read;
volatile u32 ember_net_card_reads, ember_net_card_ticks, ember_net_card_peak, ember_net_card_frames;
volatile char ember_net_text[96];
static u64 net_started, net_phase, net_dhcp_at, net_idle_since;
static bool net_scanned, net_tried, net_dhcp, net_idle, net_radio_on, net_card_frame;
static unsigned net_card_depth;

static void Core_Log(int level,const char *s,size_t n);

static inline bool net_rom_read(NitroRom *nr,u16 file_id,u32 offset,void *buf,u32 size) {
    if (!net_radio_on) return nitroromReadFile(nr,file_id,offset,buf,size);
    net_card_depth++;
    u64 start=tickGetCount();
    bool ok=nitroromReadFile(nr,file_id,offset,buf,size);
    u32 ticks=(u32)(tickGetCount()-start);
    net_card_depth--;
    ember_net_card_reads++;
    ember_net_card_ticks+=ticks;
    if (ticks>ember_net_card_peak) ember_net_card_peak=ticks;
    net_card_frame=true;
    return ok;
}
#define nitroromReadFile net_rom_read

#ifdef NDS_NET_NO_RESOLVER
void sgIP_DNS_Init(void) {}
void sgIP_DNS_Timer1000ms(void) {}
void *sgIP_DNS_FindDNSRecord(const char *name) { (void)name; return NULL; }
void *sgIP_DNS_gethostbyname(const char *name) { (void)name; return NULL; }
#endif

#ifdef NDS_NET_FAKE_RADIO
static u64 net_now(void);
static bool radio_init(void);
static void radio_load(void);
static unsigned radio_slots(void);
static bool radio_begin(void);
static int radio_status(void);
static void radio_stop(void);
static u32 radio_ip(void);
#else
static u64 net_now(void) { return tickGetCount(); }

#define NET_PACKET_HEAP 0x8c80
static bool radio_init(void) {
    static bool wlmgr_up;
    if (!wlmgr_up) {
        void *packets=memalign(32,NET_PACKET_HEAP);
        if (!packets) return false;
        WlMgrInitConfig config={packets,NET_PACKET_HEAP,7};
        if (!wlmgrInit(&config,WLMGR_DEFAULT_THREAD_PRIO)) { free(packets); return false; }
        wlmgr_up=true;
    }
    return wfcInit();
}
static void radio_load(void) { wfcLoadFromNvram(); }
static unsigned radio_slots(void) { return wfcGetNumSlots(); }
static bool radio_begin(void) { return wfcBeginAutoConnect(); }
static int radio_status(void) { return wfcGetStatus(); }
static void radio_stop(void) { if (wlmgrGetState()!=WlMgrState_Stopped) wlmgrStop(); }
static u32 radio_ip(void) {
    struct in_addr gateway,mask,dns1,dns2;
    return wfcGetIPConfig(&gateway,&mask,&dns1,&dns2).s_addr;
}
#endif

static void net_note(const char *format,...) __attribute__((format(printf,1,2)));
static void net_note(const char *format,...) {
    char line[sizeof ember_net_text]={0};
    va_list args;
    va_start(args,format);
    vsnprintf(line,sizeof line,format,args);
    va_end(args);
    for (unsigned i=0;i<sizeof line;i++) ember_net_text[i]=line[i];
    if (!video) printf("%s\n",line);
}

static void net_fail(s32 code,const char *why) {
    if (net_radio_on) radio_stop();
    net_radio_on=false;
    ember_net_state=NET_FAILED;
    ember_net_code=code;
    ember_net_failures++;
    net_note("Wi-Fi failed %ld: %s (status %lu)",(long)code,why,(unsigned long)ember_net_status);
}

static void net_begin(void) {
    ember_net_joins++;
    ember_net_status=0;
    net_started=net_phase=net_now();
    net_scanned=net_tried=net_dhcp=false;
    ember_net_state=NET_INIT;
    net_note("Wi-Fi: starting");
    if (!radio_init()) {
        net_fail(EMBER_NDS_NET_LINK_RADIO,"wlmgrInit or wfcInit failed");
        return;
    }
    radio_load();
    if (!radio_slots()) {
        net_fail(EMBER_NDS_NET_LINK_NO_PROFILE,"no WFC connection in the firmware");
        return;
    }
    net_radio_on=true;
    ember_net_state=NET_START;
}

static void net_step(void) {
    u64 now=net_now();
    if (ember_net_state==NET_START) {
        if (radio_begin()) {
            ember_net_state=NET_JOIN;
            net_phase=now;
            net_note("Wi-Fi: connecting, %u saved connections",radio_slots());
        } else if (now-net_phase>=NET_SECONDS(NET_START_SECONDS)) {
            net_fail(EMBER_NDS_NET_LINK_RADIO,"wfcBeginAutoConnect refused");
        }
        return;
    }
    if (ember_net_state!=NET_JOIN && ember_net_state!=NET_READY) return;
    int status=radio_status();
    ember_net_status=status;
    if (ember_net_state==NET_READY) {
        if (status!=WfcStatus_Connected) net_fail(EMBER_NDS_NET_LINK_LOST,"no longer associated");
        return;
    }
    if (status==WfcStatus_Scanning) net_scanned=true;
    else if (status==WfcStatus_Connecting && net_scanned) net_tried=true;
    if (status!=WfcStatus_AcquiringIP) net_dhcp=false;
    s32 missing=net_tried ? EMBER_NDS_NET_LINK_REFUSED : EMBER_NDS_NET_LINK_NOT_FOUND;
    if (status==WfcStatus_Connected) {
        u32 ip=radio_ip();
        if (!ip) {
            net_fail(EMBER_NDS_NET_LINK_NO_ADDRESS,"associated without an address");
            return;
        }
        ember_net_state=NET_READY;
        ember_net_assoc_ticks=(u32)(now-net_started);
        net_note("Wi-Fi: connected as %lu.%lu.%lu.%lu",(unsigned long)(ip&255),(unsigned long)(ip>>8&255),
                 (unsigned long)(ip>>16&255),(unsigned long)(ip>>24));
    } else if (status==WfcStatus_AcquiringIP) {
        if (!net_dhcp) { net_dhcp=true; net_dhcp_at=now; }
        else if (now-net_dhcp_at>=NET_SECONDS(NET_DHCP_SECONDS)) net_fail(EMBER_NDS_NET_LINK_NO_ADDRESS,"DHCP timed out");
    } else if (status==WfcStatus_Disconnected) {
        net_fail(missing,net_tried ? "every matching access point refused" : "no saved access point answered");
    } else if (now-net_phase>=NET_SECONDS(NET_ASSOC_SECONDS)) {
        net_fail(missing,"association timed out");
    }
}

uint32_t ember_nds_net_millis(void) { return (uint32_t)(net_now()*1000/TICK_FREQ); }

int32_t ember_nds_net_link(uint32_t join) {
    if (net_card_depth) ember_net_pump_in_read++;
    if (join && ember_net_state==NET_FAILED) ember_net_state=NET_OFF;
    if (ember_net_state==NET_OFF) net_begin();
    if (ember_net_state!=NET_FAILED) net_step();
    if (ember_net_state==NET_FAILED) return ember_net_code;
    return ember_net_state==NET_READY ? EMBER_NDS_NET_LINK_READY : EMBER_NDS_NET_LINK_PENDING;
}

static void net_frame(void) {
    bool session=Sync_Role()!=0;
    bool active=ember_net_state==NET_START || ember_net_state==NET_JOIN || ember_net_state==NET_READY;
    u64 now=net_now();
    if (active && !session) {
        if (!net_idle) { net_idle=true; net_idle_since=now; }
        else if (now-net_idle_since>=NET_SECONDS(NET_IDLE_SECONDS)) {
            radio_stop();
            net_radio_on=false;
            ember_net_state=NET_OFF;
            active=false;
            net_note("Wi-Fi: off after %d s without a session",NET_IDLE_SECONDS);
        }
    } else {
        net_idle=false;
    }
    if (active) net_step();
    if (net_card_frame) { ember_net_card_frames++; net_card_frame=false; }
    s32 errno_value=0;
    ember_net_socket_errors=ember_nds_net_socket_errors(&errno_value);
    ember_net_last_errno=errno_value;
    if (!session) {
        u64 t=tickGetCount();
        ember_nds_net_seed((u32)t^((u32)NET_VCOUNT<<16),(u32)(t>>32)^(u32)time(NULL));
    }
}

static void net_shutdown(void) {
    Sync_Stop();
    if (ember_net_state==NET_READY) threadSleep(NET_CLOSE_MS*1000);
    if (net_radio_on) radio_stop();
    net_radio_on=false;
    ember_net_state=NET_OFF;
}

__attribute__((noreturn)) void ember_nds_net_panic(const uint8_t *msg,size_t len) {
    bool shown=!video;
    ember_net_panics++;
    Core_Log(5,(const char *)msg,len);
    if (!shown) {
        consoleDemoInit();
        video=false;
        printf("Sync stopped:\n%.*s\n",(int)len,(const char *)msg);
    }
    for (;;) swiWaitForVBlank();
}
