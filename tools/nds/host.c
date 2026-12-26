#include <nds.h>
#include <filesystem.h>
#include <sys/iosupport.h>
#include <unistd.h>
#include <stdio.h>
#include <string.h>
#include <fcntl.h>
#include <time.h>
#include <calico/system/tick.h>
#include <calico/nds/nitrorom.h>
#include <calico/gba/keypad.h>

extern uint32_t ember_script_abi_version(void);
extern int ember_script_init(const void *);
extern void ember_script_update(float);
extern void ember_script_shutdown(void);

typedef struct { float x,y; } Vec;
typedef struct { float r,g,b,a; } Color4;
typedef struct { double total; u64 frame; float delta; u32 reserved; } Clock;
static Clock game;
static u64 origin;
static u32 frame_begin;
static bool quit;
extern void nds_prefetch(unsigned ticks) __attribute__((weak));
extern void RhNdsIdleGc(unsigned idle) __attribute__((weak));
static int exit_code;
static bool video;
volatile u32 ember_errors,ember_first_error_frame;
volatile char ember_first_error[192];
static Color4 background;
static devoptab_t alias;
volatile u32 ember_missing, ember_phase, ember_frames, ember_draws, ember_ticks, ember_last, ember_init_ticks, ember_failed;
static __attribute__((noreturn,noinline)) void unsupported(unsigned id) {
    ember_missing=id;
    printf("Unsupported ABI #%u\n",id);
    for (;;) swiWaitForVBlank();
}
#include "missing.h"
#ifdef NDS_NET
#include "net.h"
#endif

static void Core_Log(int level,const char *s,size_t n) {
    if (level>=4 && ember_errors++==0) {
        ember_first_error_frame=game.frame;
        size_t length=n<sizeof ember_first_error?n:sizeof ember_first_error-1;
        for (size_t i=0;i<length;i++) ember_first_error[i]=s[i];
    }
    if (!video) printf("%d %.*s\n",level,(int)n,s);
}
static void Core_TimeGet(Clock *out) { *out=game; }
static double Core_TimeNow(void) { return (tickGetCount()-origin)/(double)TICK_FREQ; }
static double Core_TimeUnixMs(void) { return time(NULL)*1000.; }
static void Core_WindowSize(Vec *v) { *v=(Vec){256,192}; }
static void Core_ClearColorSet(Color4 *c) { background=*c; }
static void Core_RequestQuit(void) { quit=true; }
static void Core_RequestQuitWithCode(int code) { exit_code=code; quit=true; }
static u32 Core_GameArgumentsLen(void) { return 0; }
static u32 Core_GameArguments(char *s,u32 n) { return 0; }
static u32 Core_InputKeysSnapshot(u8 *s,u32 n) { memset(s,0,n); return n; }
static u32 Core_InputKeyState(u32 key) { return 0; }
static void Core_InputMouseWheel(Vec *v) { *v=(Vec){0}; }
static void Core_InputMouseDelta(Vec *v) { *v=(Vec){0}; }
static void Core_InputMousePosition(Vec *v) {
    touchPosition t;
    touchRead(&t);
    *v=(Vec){t.px,t.py};
}
static u32 Core_InputMouseButtonState(u32 button) {
    if (button) return 0;
    return (!!(keysHeld()&KEY_TOUCH)) | (!!(keysDown()&KEY_TOUCH)<<1) | (!!(keysUp()&KEY_TOUCH)<<2);
}
static u32 buttons(u32 mask) {
    const u16 ids[]={KEY_B,KEY_A,KEY_Y,KEY_X,KEY_L,KEY_R,0,0,KEY_SELECT,KEY_START,0,0,KEY_UP,KEY_DOWN,KEY_LEFT,KEY_RIGHT};
    u32 out=0;
    for (unsigned i=0;i<16;i++) if (mask&ids[i]) out|=1u<<i;
    return out;
}
volatile u32 ember_latched,ember_input_ticks,ember_preparation_ticks,ember_late_ticks;
static volatile u32 pad_last,pad_pressed,pad_released;
static u32 pad_held,frame_pressed,frame_released;
static void latch_pad(u32 held) {
    if ((held&~pad_last) && !pad_pressed) ember_latched=tickGetCount();
    pad_pressed|=held&~pad_last;
    pad_released|=pad_last&~held;
    pad_last=held;
}
static void sample_pad(void) { latch_pad(keypadGetState()); }
#ifdef NDS_DIRECT
static void sprite_vblank(void);
static void touch_vblank(void);
#endif
static void display_vblank(void) {
    sample_pad();
#ifdef NDS_DIRECT
    sprite_vblank();
    touch_vblank();
#endif
}
static void snapshot_pad(void) {
    pad_held=pad_last;
    frame_pressed=pad_pressed;
    if (frame_pressed) ember_input_ticks=tickGetCount()-ember_latched;
    frame_released=pad_released;
    pad_pressed=pad_released=0;
}
static void begin_input(void) {
    scanKeys();
    int state=enterCriticalSection();
    sample_pad();
    snapshot_pad();
    leaveCriticalSection(state);
}
static u32 Core_InputGamepadSlots(void) { return 1; }
static void Core_InputGamepadState(u32 slot,u32 *out) {
    memset(out,0,64);
    if (!slot) {
        out[0]=64 | (game.frame==1?3:1);
        out[1]=buttons(pad_held);
        out[2]=buttons(frame_pressed);
        out[3]=buttons(frame_released);
    }
}
typedef struct { u32 down; float x,y,pressure; } Finger;
static int Core_InputGamepadTouch(u32 slot,u32 finger,Finger *out) {
    static Finger last;
    if (slot || finger) return 0;
    last.down=!!(keysHeld()&KEY_TOUCH);
    last.pressure=last.down;
    if (last.down) {
        touchPosition t;
        touchRead(&t);
        last.x=(t.px+0.5f)/256;
        last.y=(t.py+0.5f)/192;
    }
    *out=last;
    return 1;
}

typedef struct { u64 request; u32 kind,status; u64 prefab,texture,material,bytes; u32 error,reserved; } Event;
typedef struct { u32 requested,completed,failed,pending; u64 bytes; } Progress;
typedef struct { u32 width,height; u8 options[24]; } Desc;
typedef struct { Desc desc; u16 file; bool pending; u8 backdrop:1,hint:5,geometry:1; u32 pages; } Sheet;
static Sheet sheets[160];
#ifdef NDS_SCENE
static u16 *dynamic_pixels[160];
static int valid_material(u64 id);
static void draw_scene(void);
static bool rendered;
#endif
static Progress progress;
static u64 read_ticks,decode_ticks;
static u32 count;
static int file_id(const char *s,size_t n) {
    char path[256];
    if (!n || n>=sizeof path || memchr(s,0,n) || memchr(s,':',n)) return -1;
    memcpy(path,s,n);
    path[n]=0;
    if (strstr(path,"..")) return -1;
    int id=nitroromResolvePath(nitroromGetSelf(),NITROROM_ROOT_DIR,path);
    return id<NITROROM_ROOT_DIR?id:-1;
}
static int Asset_Exists(const char *s,size_t n) {
    return file_id(s,n)>=0;
}
static u64 Asset_LoadTexture(const char *s,size_t n,const Desc *desc) {
    u32 index=0;
    while (index<count && (sheets[index].desc.width || sheets[index].pending)) index++;
    if (index==sizeof sheets/sizeof *sheets) { ember_failed++; return 0; }
    if (index==count) count++;
    Sheet *p=&sheets[index];
    u32 header[3];
    int id=file_id(s,n);
    NitroRom *rom=nitroromGetSelf();
    u64 start=tickGetCount();
    if (id>=0 && nitroromGetFileSize(rom,id)>=sizeof header &&
        nitroromReadFile(rom,id,0,header,sizeof header) && (!memcmp(header,"ETP1",4) || !memcmp(header,"ETP2",4) || !memcmp(header,"ETP3",4) || !memcmp(header,"ETP4",4)) &&
        header[1]<=16384 && header[2]<=16384 && header[2] &&
        12+4*((header[1]+15)/16)*((header[2]+15)/16)<=nitroromGetFileSize(rom,id)) {
        p->hint=0;
        p->pages=0;
        p->backdrop=!memcmp(header,"ETP2",4);
        p->geometry=!memcmp(header,"ETP4",4);
        if (p->backdrop || !memcmp(header,"ETP3",4)) {
            unsigned total=((header[1]+15)/16)*((header[2]+15)/16);
            unsigned tail=4+(total>=16 && total<=4096 ? 8+((total+15)/16)*4 : 0);
            unsigned length=nitroromGetFileSize(rom,id);
            if (length<tail || !nitroromReadFile(rom,id,length-tail,&p->pages,4) ||
                (p->pages&0x7ffffff)>=length) p->pages=0;
            p->hint=p->pages>>27;
            p->pages&=0x7ffffff;
        }
        p->file=id;
        p->desc=*desc;
        p->desc.width=header[1];
        p->desc.height=header[2];
        progress.bytes+=sizeof header;
    }
    read_ticks+=tickGetCount()-start;
    if (!p->desc.width) { ember_failed++; printf("Missing %.*s\n",(int)n,s); }
    p->pending=true;
    progress.requested++;
    progress.pending++;
    return index+1;
}
static int Asset_TextureInfo(u64 id,Desc *out) {
    if (!id || id>count || !sheets[id-1].desc.width) return 0;
    *out=sheets[id-1].desc;
    return 1;
}
static u32 Asset_Poll(Event *out,u32 n) {
    u32 k=0;
    for (unsigned i=0;i<count && k<n;i++) {
        Sheet *p=sheets+i;
        if (!p->pending) continue;
        p->pending=false;
        bool ok=p->desc.width!=0;
        out[k++]=(Event){.request=i+1,.kind=2,.status=ok?1:2,.texture=ok?i+1:0};
        progress.pending--;
        progress.completed+=ok;
        progress.failed+=!ok;
    }
    return k;
}
static void Asset_Progress(Progress *out) { *out=progress; }
static int Asset_LoadPriority(u64 id,u32 priority) { return id && id<=count && sheets[id-1].pending; }
static int Asset_LoadRelease(u64 id) { return id && id<=count && !sheets[id-1].pending; }
static int Asset_ShaderDestroy(u64 id) { (void)id; return 0; }
static u32 Asset_LoadError(u64 id,char *out,u32 n) { return 0; }
static void Asset_TextureBudgetSet(u64 bytes) {}
static void Audio_CacheLimit(u32 n) {}
static int Audio_Preload(const u8 *path, size_t length) { return 0; }
static u32 Audio_State(void) { return 2; }
static u32 Audio_VoiceCount(void) { return 0; }
static int Audio_VoiceStop(u64 id,float fade) { return 0; }
static void Audio_StopAll(u32 bus,float fade) {}
static void Audio_MusicSet(u64 voice,float fade) {}
static float scale=1;
static void Render_HudScaleSet(float value) { if (value>0) scale=value; }
static float Render_HudScaleGet(void) { return scale; }
static void Render_HudSize(Vec *v) { *v=(Vec){256/scale,192/scale}; }
static void Render_HudSecondSize(Vec *v) { Render_HudSize(v); }
static int Render_GpuPrepareBudget(u32 bytes,u32 time) { return 1; }
static u32 Render_GpuPrepare(const u64 *textures,u32 nt,const u64 *materials,u32 nm,u32 flags) {
#ifdef NDS_SCENE
    for (u32 i=0;i<nm;i++) if (!materials || !valid_material(materials[i])) return 0;
#else
    if (nm) return 0;
#endif
    for (u32 i=0;i<nt;i++) if (!textures || !textures[i] || textures[i]>count || !sheets[textures[i]-1].desc.width) return 0;
    return 1;
}
typedef struct { u64 shader; u32 flags,uniforms; } Variant;
static u32 Render_GpuPreparePipelines(const Variant *variants,u32 n) {
    for (u32 i=0;i<n;i++) if (!variants || variants[i].shader || variants[i].uniforms) return 0;
    return 1;
}
static u32 steps;
static u64 first_step;
static u32 Render_GpuPrepareState(u32 ticket) { return ticket==1?3:0; }
static int Render_GpuPrepareRelease(u32 ticket) { return ticket==1; }
#include "hud.h"
#ifdef NDS_SCENE
#include "scene.h"
#endif
static int Render_ScenePrepareStep(u32 limit,u32 micros) {
    u64 now=tickGetCount();
#if defined(NDS_DIRECT) && defined(NDS_HALF_RATE)
    static u32 deferred;
    static unsigned late;
    bool scene_due=!rendered && !top_drawn && sub_drawn && camera_on && camera.far_z>camera.near_z;
    if ((rendered || scene_due) &&
        (u32)now-frame_begin>=ticksFromUsec(scene_due ? 16000 : 23000)) {
        if (steps) return 0;
        u32 frame=(u32)game.frame;
        if (late && deferred==frame) return 0;
        if (frame-deferred!=1) late=0;
        deferred=frame;
        if (++late<3) return 0;
    }
    late=0;
#endif
    if (!steps) first_step=now;
    if (limit && steps>=limit) return 0;
    if (steps && micros && (now-first_step>=ticksFromUsec(micros) ||
            (u32)now-frame_begin>=ticksFromUsec(23000))) return 0;
    steps++;
    return 1;
}
typedef struct { u64 cpu,gpu,reclaimable,released; u32 count,released_count; } Memory;
typedef struct { u64 read_us,decode_us,bytes,workers; u32 completed,init_us; } Metrics;
typedef struct { u64 bytes,upload,scene,pipeline; u32 frames,pending; } Preparation;
static u64 micros(u64 ticks) { return ticks*1000000/TICK_FREQ; }
static int Asset_TextureMemory(u64 id,Memory *out) {
    if (id>count || (id && !sheets[id-1].desc.width)) return 0;
    *out=(Memory){.count=id?1:progress.completed};
#ifdef NDS_SCENE
    for (unsigned i=0;i<count;i++) if (dynamic_pixels[i] && (!id || i+1==id)) {
        out->cpu+=2*sheets[i].desc.width*sheets[i].desc.height;
        if (!id) out->count++;
    }
#endif
    for (unsigned i=0;i<256;i++)
        if (tags[i] && (!id || tags[i]>>24==id)) out->gpu+=512;
    return 1;
}
static int Asset_LoadMetrics(Metrics *out) {
    *out=(Metrics){micros(read_ticks),micros(decode_ticks),progress.bytes,0,progress.completed,micros(ember_init_ticks)};
    return 1;
}
static int Render_GpuPrepareStats(Preparation *out) {
    *out=(Preparation){0};
    return 1;
}
#include "tables.h"

uintptr_t e3ds_asset_open(const char *name,int64_t *length) {
    if (!name || !length || !*name || *name=='/' || strchr(name,':') || strchr(name,'\\')) return 0;
    for (const char *p=name;*p;) {
        const char *end=strchr(p,'/');
        unsigned n=end?(unsigned)(end-p):strlen(p);
        if (!n || (p[0]=='.' && (n==1 || (n==2 && p[1]=='.')))) return 0;
        if (!end) break;
        p=end+1;
    }
    NitroRom *rom=nitroromGetSelf();
    int id=nitroromResolvePath(rom,NITROROM_ROOT_DIR,name);
    if (id<0 || id>=NITROROM_ROOT_DIR) return 0;
    *length=nitroromGetFileSize(rom,id);
    return (uintptr_t)id+1;
}

intptr_t e3ds_asset_read_at(uintptr_t handle,int64_t position,void *buffer,size_t count) {
    NitroRom *rom=nitroromGetSelf();
    if (!handle || handle>rom->num_files || position<0 || (!buffer && count)) return -1;
    u16 id=handle-1;
    u32 size=nitroromGetFileSize(rom,id);
    if (position>=size || !count) return 0;
    u32 available=size-(u32)position;
    if (count>available) count=available;
    return nitroromReadFile(rom,id,(u32)position,buffer,count)?(intptr_t)count:-1;
}

void e3ds_asset_close(uintptr_t handle) { (void)handle; }

static void prepare_overlay(u64 start) {
    if (!nds_prefetch || quit) return;
#ifdef NDS_HALF_RATE
    const unsigned budget=TICK_FREQ*30/1000;
#else
    const unsigned budget=TICK_FREQ*14/1000;
#endif
    u64 used=tickGetCount()-start;
    nds_prefetch(used<budget ? budget-(unsigned)used : 0);
}

int package_smoke_run(void) {
    NitroRom *rom=nitroromGetSelf();
    if (!(rom ? nitroFSMount(rom) : nitroFSInit(NULL))) return 21;
    const devoptab_t *fs=GetDeviceOpTab("nitro:/");
    if (!fs) return 22;
    alias=*fs;
    alias.name="romfs";
    if (AddDevice(&alias)<0) return 23;
    origin=tickGetCount();
    ember_phase=1;
    if (ember_script_abi_version()!=18) return 10;
    ember_phase=2;
    int rc=ember_script_init(api);
    ember_init_ticks=tickGetCount()-origin;
    printf("init %d\n",rc);
    if (rc) return 11;
    irqSet(IRQ_VBLANK,display_vblank);
    irqEnable(IRQ_VBLANK);
    u64 last=tickGetCount();
    while (!quit) {
        swiWaitForVBlank();
#ifdef NDS_HALF_RATE
        if (game.frame>1 && tickGetCount()-last < TICK_FREQ/40) swiWaitForVBlank();
#endif
#ifdef NDS_SCENE
        if (video) present_scene();
#endif
        u64 start=tickGetCount();
        game.delta=(start-last)/(float)TICK_FREQ;
        game.total=Core_TimeNow();
        game.frame++;
        last=start;
        frame_begin=start;
        begin_input();
        steps=0;
        ember_phase=3;
        if (video) clear_display();
#ifdef NDS_SCENE
        rendered=false;
#endif
        ember_script_update(game.delta);
#ifdef NDS_NET
        net_frame();
#endif
        bool prefetched=false;
#ifdef NDS_DIRECT
        hold_top=video && steps && !top_drawn && sub_drawn &&
                 (!camera_on || !(camera.far_z>camera.near_z));
        if (video && sprites && !top_drawn && !hold_top && !rendered &&
            camera_on && camera.far_z>camera.near_z) {
            sprite_overlay=true;
            draw_scene();
            top_drawn=true;
        }
        if (video && !top_drawn && !hold_top) { sprite_end(); reuse_top(NULL,0,false); }
        if (video && !sprites && (!camera_on || !camera.far_z)) bgHide(0);
        if (sprites && top_drawn) {
#ifdef NDS_HALF_RATE
            if (rendered) prepare_geometry();
            if (RhNdsIdleGc && game.frame && !quit)
                RhNdsIdleGc(tickGetCount()-start<ticksFromUsec(15200));
            prepare_overlay(start);
            prefetched=true;
#endif
            sprite_submit();
        }
#endif
#ifdef NDS_HARDWARE
        if (video && !sub_drawn && sub_visible) {
            sub_visible=false;
#ifdef NDS_DIRECT
            panel_discard();
            touch_direct();
#endif
            saved_count=0;
            dmaFillHalfWords(solid(background),BG_GFX_SUB,256*192*2);
        }
#endif
#ifdef NDS_SCENE
        if (!rendered && !quit) draw_scene();
#endif
#ifdef NDS_DIRECT
        touch_submit();
#endif
        if (!prefetched) prepare_overlay(start);
#if defined(NDS_DIRECT) && defined(NDS_HALF_RATE)
        if (video && tickGetCount()-start<TICK_FREQ*22/1000) touch_warm();
#endif
        ember_last=tickGetCount()-start;
        if (game.frame==1) last=tickGetCount();
        if (steps) ember_preparation_ticks+=tickGetCount()-first_step;
        if (ember_last>TICK_FREQ/30) ember_late_ticks+=ember_last-TICK_FREQ/30;
        ember_ticks+=ember_last;
        ember_frames++;
        ember_phase=4;
    }
    irqClear(IRQ_VBLANK);
#ifdef NDS_NET
    net_shutdown();
#endif
    ember_phase=5;
    if (exit_code && video) {
        consoleDemoInit();
        video=false;
        printf("Script exit %d\n%s\n",exit_code,(const char *)ember_first_error);
    }
    ember_script_shutdown();
    return exit_code ? exit_code : 100;
}
