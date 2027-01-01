#ifndef NDS_NET_JOIN
#define NDS_NET_FAKE_RADIO
#endif
#include "host.c"
#ifdef NDS_NET_JOIN
static void print_records(const u8 *p,u32 n) {
    for (u32 at=0;at+5<=n;) {
        u32 length;
        memcpy(&length,p+at+1,4);
        if (p[at]==2 && length>=2 && p[at+6]<128 && p[at+6]+2u<=length)
            printf("DISCONNECTED reason=%u\n%.*s\n",p[at+5],p[at+6],(const char *)p+at+7);
        else
            printf("record %u, %lu bytes\n",p[at],(unsigned long)length);
        at+=5+length;
    }
}

static __attribute__((noreturn)) void join_main(void) {
    static u8 records[4096];
    const char url[]=NDS_NET_JOIN;
    consoleDemoInit();
    printf("Joining %s\n",url);
    u32 status=Sync_Join((const u8 *)url,sizeof url-1);
    if (status) {
        char message[128];
        u32 n=Sync_LastError(0,(u8 *)message,sizeof message);
        printf("Sync_Join returned %lu\n%.*s\n",(unsigned long)status,(int)n,message);
    }
    bool stopped=status!=0,reported=false;
    for (;;) {
        swiWaitForVBlank();
        u32 n;
        while ((n=Sync_Poll(records,sizeof records))) {
            print_records(records,n);
            for (u32 at=0;at+5<=n && !stopped;) {
                u32 length;
                memcpy(&length,records+at+1,4);
                if (records[at]==2) {
                    Sync_Stop();
                    stopped=true;
                    printf("Stopped. Radio off in %d s\n",NET_IDLE_SECONDS);
                }
                at+=5+length;
            }
        }
        net_frame();
        if (stopped && !reported && ember_net_state!=NET_START && ember_net_state!=NET_JOIN && ember_net_state!=NET_READY) {
            reported=true;
            printf("Radio off. Joins %lu, failures %lu\nsocket errors %lu, errno %ld\ncard reads online %lu, peak %lu ticks\n",
                   (unsigned long)ember_net_joins,(unsigned long)ember_net_failures,
                   (unsigned long)ember_net_socket_errors,(long)ember_net_last_errno,
                   (unsigned long)ember_net_card_reads,(unsigned long)ember_net_card_peak);
        }
    }
}
#elif defined(NDS_NET)
static u64 fake_clock;
static unsigned fake_slots,fake_begins,fake_stops;
static int fake_status;
static bool fake_refuse;
static u64 net_now(void) { return fake_clock; }
static bool radio_init(void) { return true; }
static void radio_load(void) {}
static unsigned radio_slots(void) { return fake_slots; }
static bool radio_begin(void) { fake_begins++; fake_status=WfcStatus_Connecting; return !fake_refuse; }
static int radio_status(void) { return fake_status; }
static void radio_stop(void) { fake_stops++; fake_status=WfcStatus_Disconnected; }
static u32 radio_ip(void) { return 0x0201a8c0; }

static const char *net_disconnect(void) {
    static u8 records[512];
    static char text[160];
    u32 n=Sync_Poll(records,sizeof records);
    for (u32 at=0;at+5<=n;) {
        u32 length;
        memcpy(&length,records+at+1,4);
        u8 size=records[at+6];
        if (records[at]==2 && length>=2 && records[at+5]==7 && size<128 && size+2u<=length && size<sizeof text) {
            memcpy(text,records+at+7,size);
            text[size]=0;
            return text;
        }
        at+=5+length;
    }
    return NULL;
}

static int check_net(void) {
    const void *const *sync=api[2+18],*const *instances=api[2+31];
    if (!sync || sync[0]!=(void*)9 || sync[1]!=(void*)(8+4*35) || sync[2+3]!=(const void*)Sync_Join ||
        sync[2+8]!=(const void*)Sync_Poll || sync[2+11]!=(const void*)Sync_Capabilities ||
        sync[2+26]!=(const void*)Sync_TransportIdentity || sync[2+34]!=(const void*)Sync_InputBurst) return 300;
    if (!instances || instances[0]!=(void*)3 || instances[1]!=(void*)(8+4*17) ||
        instances[2+4]!=(const void*)Instances_Ready || instances[2+16]!=(const void*)Instances_FailScene) return 301;
    typedef u32 (*Capabilities)(void);
    if (((Capabilities)sync[2+11])()!=0 || ember_missing) return 302;
    const u8 url[]="ws://127.0.0.1:1/";
    fake_slots=0;
    if (Sync_Join(url,sizeof url-1)!=0 || Sync_Role()!=2) return 303;
    const char *text=net_disconnect();
    if (!text || !strstr(text,"no saved Wi-Fi connection") || fake_begins || ember_net_state!=NET_FAILED) return 304;
    Sync_Stop();
    Sync_Stop();
    if (Sync_Role()) return 305;
    fake_slots=1;
    if (Sync_Join(url,sizeof url-1)!=0 || net_disconnect() || fake_begins!=1 || ember_net_state!=NET_JOIN) return 306;
    fake_status=WfcStatus_Scanning;
    if (net_disconnect()) return 307;
    fake_status=WfcStatus_Disconnected;
    text=net_disconnect();
    if (!text || !strstr(text,"access point not found") || fake_stops!=1 || net_disconnect()) return 308;
    Sync_Stop();
    if (Sync_Join(url,sizeof url-1)!=0 || net_disconnect()) return 309;
    fake_status=WfcStatus_Scanning;
    net_disconnect();
    fake_clock+=NET_SECONDS(NET_ASSOC_SECONDS+1);
    text=net_disconnect();
    if (!text || !strstr(text,"access point not found")) return 310;
    Sync_Stop();
    if (Sync_Join(url,sizeof url-1)!=0) return 311;
    fake_status=WfcStatus_Scanning;
    net_disconnect();
    fake_status=WfcStatus_Connecting;
    net_disconnect();
    fake_status=WfcStatus_Disconnected;
    text=net_disconnect();
    if (!text || !strstr(text,"refused")) return 312;
    Sync_Stop();
    if (Sync_Join(url,sizeof url-1)!=0) return 313;
    fake_status=WfcStatus_AcquiringIP;
    if (net_disconnect()) return 314;
    fake_clock+=NET_SECONDS(NET_DHCP_SECONDS+1);
    text=net_disconnect();
    if (!text || !strstr(text,"no address")) return 315;
    Sync_Stop();
    if (Sync_Join(url,sizeof url-1)!=0) return 316;
    fake_status=WfcStatus_Disconnected;
    net_frame();
    text=net_disconnect();
    if (!text || !strstr(text,"access point not found")) return 317;
    Sync_Stop();
    if (Sync_Join(url,sizeof url-1)!=0) return 326;
    fake_status=WfcStatus_Disconnected;
    net_frame();
    if (ember_net_state!=NET_FAILED) return 327;
    Sync_Stop();
    unsigned begins=fake_begins;
    if (Sync_Join(url,sizeof url-1)!=0 || net_disconnect() || fake_begins!=begins+1 || ember_net_state!=NET_JOIN) return 328;
    fake_status=WfcStatus_AcquiringIP;
    if (net_disconnect()) return 329;
    fake_clock+=NET_SECONDS(NET_DHCP_SECONDS+1);
    fake_status=WfcStatus_Connecting;
    if (net_disconnect()) return 330;
    fake_status=WfcStatus_AcquiringIP;
    if (net_disconnect() || ember_net_state!=NET_JOIN) return 331;
    fake_status=WfcStatus_Connected;
    net_frame();
    if (ember_net_state!=NET_READY) return 333;
    unsigned stops=fake_stops;
    u64 before=tickGetCount();
    net_shutdown();
    if (tickGetCount()-before<ticksFromUsec(NET_CLOSE_MS*1000) || fake_stops!=stops+1 ||
        Sync_Role() || net_radio_on || ember_net_state!=NET_OFF) return 332;
    fake_refuse=true;
    if (Sync_Join(url,sizeof url-1)!=0 || net_disconnect() || ember_net_state!=NET_START) return 334;
    fake_clock+=NET_SECONDS(NET_START_SECONDS+1);
    text=net_disconnect();
    if (!text || !strstr(text,"radio did not start")) return 335;
    Sync_Stop();
    fake_refuse=false;
    begins=fake_begins;
    const u8 tls[]="wss://127.0.0.1/",http[]="http://127.0.0.1/";
    if (Sync_Join(tls,sizeof tls-1)!=3 || Sync_Join(http,sizeof http-1)!=2 || fake_begins!=begins || Sync_Role()) return 318;
    if (ember_nds_net_link(1)!=EMBER_NDS_NET_LINK_PENDING) return 319;
    fake_status=WfcStatus_Connected;
    if (ember_nds_net_link(0)!=EMBER_NDS_NET_LINK_READY || ember_net_state!=NET_READY) return 320;
    fake_status=WfcStatus_Disconnected;
    if (ember_nds_net_link(0)!=EMBER_NDS_NET_LINK_LOST || ember_nds_net_link(0)!=EMBER_NDS_NET_LINK_LOST) return 321;
    stops=fake_stops;
    begins=fake_begins;
    if (ember_nds_net_link(1)!=EMBER_NDS_NET_LINK_PENDING || fake_begins!=begins+1) return 322;
    net_frame();
    if (ember_net_state!=NET_JOIN || fake_stops!=stops) return 323;
    fake_clock+=NET_SECONDS(NET_IDLE_SECONDS+1);
    net_frame();
    if (ember_net_state!=NET_OFF || fake_stops!=stops+1 || net_radio_on) return 324;
    if (ember_net_failures!=9 || ember_net_pump_in_read || ember_net_panics) return 325;
    return 0;
}
#endif
#ifdef NDS_SCENE
static unsigned scene_time;
static void check_scene(void) {
    draw_scene();
#ifdef NDS_DIRECT
    swiWaitForVBlank();
    vramSetBankD(VRAM_D_LCD);
    REG_DISPCAPCNT=DCAP_ENABLE|DCAP_SIZE(DCAP_SIZE_256x192)|
        DCAP_SRC_A(DCAP_SRC_A_3DONLY)|DCAP_BANK(DCAP_BANK_VRAM_D);
    swiWaitForVBlank();
    vramSetBankD(VRAM_D_MAIN_BG_0x06020000);
    top_count[1]=0;
#endif
}
#ifdef NDS_DIRECT
static int check_touch_rows(void) {
    static _Alignas(4) u16 screen[3*128];
    static u8 expected[sizeof screen];
    u16 *saved=touch_target;
    u16 stop[256]={0},palette[]={0,255,1,0,193};
    const u16 runs[]={0x101,0x203,0x004,0x406,0x307,0x109,0x00a,0x20d};
    int error=0;
    touch_target=screen;
    for (unsigned twice=0;twice<2;twice++)
        for (unsigned left=0;left<4;left++)
            for (unsigned width=1;width<=256-left;width+=3) {
                for (unsigned i=0;i<sizeof expected;i++) expected[i]=(u8)(i+(i>>8)*23);
                memcpy(screen,expected,sizeof expected);
                for (unsigned i=0;i<=13;i++) stop[i]=left+(width*i)/13;
                stop[255]=left+width;
                unsigned x=left;
                for (unsigned i=0;i<CAP(runs);i++) {
                    unsigned c=runs[i]>>8;
                    while (x<stop[runs[i]&255]) {
                        if (c) for (unsigned y=0;y<=twice;y++) expected[y*256+x]=palette[c];
                        x++;
                    }
                }
                touch_opaque(runs,stop,palette,0,twice);
                if (memcmp(screen,expected,sizeof expected)) error=225;
            }
    for (unsigned left=0;left<4;left++) {
        for (unsigned r=left+1;r<256;r+=3) {
            unsigned c=(r*47)&255;
            memset(expected+256+left,c,r-left);
            touch_rect(left,r,1,2,c);
            if (memcmp(screen,expected,sizeof expected)) error=226;
        }
    }
    touch_target=saved;
    return error;
}

static int check_quad_sampling(void) {
    for (int size=0;size<=2049;size++) {
        unsigned expected=0;
        while (expected<7 && (8<<expected)<size) expected++;
        if (exponent(size)!=expected) return 206;
    }
    Vertex v[4]={0};
    u16 order[]={0,1,2,0,2,3};
    Mesh mesh={.v=v,.n=4,.indices=order,.ni=6,.rectangles=true};
    TexPage page={.w=128,.h=64};
    if (!can_submit_quad(&mesh,&page,false) || !whole_page(&page,128,64) ||
        whole_page(&page,256,64) || whole_page(&page,128,128)) return 207;
    v[2].y=1;
    if (can_submit_quad(&mesh,&page,false) || !can_submit_quad(&mesh,&page,true)) return 208;
    page.x=32;
    mesh.indices=NULL;
    if (whole_page(&page,128,64) || can_submit_quad(&mesh,&page,false)) return 209;
    page.x=0; page.shift=1;
    if (whole_page(&page,128,64) || can_submit_quad(&mesh,&page,true)) return 210;
    if (inset_first_row(16u<<16,32u<<16)!=(24u<<16) ||
        inset_first_row(32u<<16,16u<<16)!=(24u<<16) ||
        inset_first_row(16u<<16,20u<<16)!=(16u<<16) ||
        inset_first_row(0xfff0u<<16,0)!=(0xfff8u<<16)) return 211;
    return 0;
}

static int check_scene_upload(void) {
    sprite_overlay=true;
    sprite_scene_begin();
    scene_bank=2;
    displayed_banks=1u<<scene_bank;
    vramSetBankD(VRAM_D_LCD);
    VRAM_D[64]=0x801f;
    vramSetBankD(VRAM_D_TEXTURE_SLOT2);
    TexPage *page=pages;
    *page=(TexPage){.id=1,.w=8,.h=8,.offset=64};
    u16 *dst=page_buffer(page);
    if (!dst || dst==VRAM_D+64) return 149;
    dst[0]=0xfc00;
    u32 ramp=opacity_texture();
    unsigned queued=deferred_bytes;
    if (!ramp || !opacity_slot || opacity_slot>256 || opacity_texture()!=ramp ||
        deferred_bytes!=queued) return 150;
    unsigned base=(opacity_slot-1)*256;
    sprite_commit(false);
    vramSetBankD(VRAM_D_LCD);
    if (VRAM_D[64]!=0x801f || !deferred_bytes) return 151;
    sprite_commit(true);
    vramSetBankD(VRAM_D_LCD);
    vramSetBankA(VRAM_A_LCD);
    if (VRAM_D[64]!=0xfc00 || deferred_bytes ||
        VRAM_A[base]!=0x0800 || VRAM_A[base+15]!=0xf8f0) return 152;

    dst=page_buffer(page);
    if (!dst) return 153;
    cancel_page(page,dst);
    if (page->id || deferred_bytes) return 154;
    *page=(TexPage){.id=1,.w=128,.h=128};
    dst=page_buffer(page);
    if (!pending_geometry || dst!=pending_geometry->pixels) return 155;
    cancel_page(page,dst);
    if (page->id || pending_geometry || deferred_bytes) return 156;
    sprite_end();
    sprite_overlay=false;
    scene_bank=1;
    return 0;
}
static int check_scene_cache(void) {
    memset(pages,0,sizeof pages);
    memset(used,0,sizeof used);
    memset(prepared,0,sizeof prepared);
    sprite_overlay=true;
    pass=10;
    for (scene_bank=1;scene_bank<=2;scene_bank++) {
        for (unsigned i=0;i<25;i++) {
            bool atlas=i==24;
            TexPage *p=reserve_page_impl(atlas?16384:2048,scene_bank==2);
            if (!p || p-pages<page_first() || p-pages>=page_first()+BANK_PAGES) return 167;
            p->id=scene_bank;
            p->kind=atlas?10:1;
            p->w=atlas?256:128;
            p->h=atlas?128:64;
            if (!reserve_palette(p,scene_bank==2)) return 168;
            unsigned n=atlas?16:1;
            if (p->palette%n || p->palette+n>512) return 169;
            for (TexPage *q=pages;q<pages+CAP(pages);q++) {
                if (!q->id || p==q) continue;
                unsigned count=q->kind==1?1:16;
                if (q->palette<p->palette+n && p->palette<q->palette+count) return 170;
            }
        }
    }
    discard_geometry(2);
    unsigned live=0;
    for (unsigned i=0;i<CAP(pages);i++) {
        if (pages[i].id==2) return 171;
        if (pages[i].id==1) live++;
    }
    if (live!=25) return 172;
    sprite_overlay=false;
    scene_bank=1;
    return 0;
}
#define READBACK (BG_GFX+65536)
#else
#define READBACK surface
#endif
#endif

static int run_test(void) {
    if (!nitroFSInit(NULL)) return 1;
    int64_t length;
    uintptr_t file=e3ds_asset_open("test.png",&length);
    u32 header[2];
    if (!file || length<8 || e3ds_asset_read_at(file,0,header,8)!=8 ||
        memcmp(header,"ETP1",4) || header[1]!=49) return 241;
    if (e3ds_asset_read_at(file,length-1,header,8)!=1 ||
        e3ds_asset_read_at(file,length,header,1)!=0 ||
        e3ds_asset_read_at(file,-1,header,4)!=-1 ||
        e3ds_asset_read_at(file,4,header,4)!=4 || header[0]!=49) return 242;
    e3ds_asset_close(file);
    if (e3ds_asset_open("../test.png",&length) || e3ds_asset_open("absent",&length)) return 243;
    if (srgb5(-1)!=0 || srgb5(0)!=0 || srgb5(.18f)!=14 || srgb5(.5f)!=23 ||
        srgb5(1)!=31 || srgb5(2)!=31 || channel(.5f)!=16 ||
        solid((Color4){0,.18f,.5f,1})!=(0x8000|(14<<5)|(23<<10))) return 159;
    if (solid((Color4){0,.18f,.5f,.2f})!=(0x8000|(14<<5)|(23<<10)) ||
        solid((Color4){0,.18f,0,.2f})!=(0x8000|(14<<5)) ||
        solid((Color4){0,0,0,1})!=0x8000 || solid((Color4){1,0,0,0})!=0x801f) return 189;
    Desc d={0};
    u64 id=Asset_LoadTexture("test.png",8,&d);
    Event event;
    if (!id || Asset_Poll(&event,1)!=1 || event.texture!=id ||
        !Asset_TextureInfo(id,&d) || d.width!=49 || d.height!=16) return 2;
    latch_pad(KEY_A);
    latch_pad(0);
    snapshot_pad();
    if (pad_held || frame_pressed!=KEY_A || frame_released!=KEY_A) return 102;
    snapshot_pad();
    if (frame_pressed || frame_released) return 103;
    u32 layout[]={23,17,10,8,3,2},r[6];
    if (!Asset_AtlasRegion(layout,9,7,4,3,r) || r[1]!=9 ||
        Asset_AtlasRegion(layout,9,7,5,3,r)) return 3;
    const void *const *render=api[2+4];
    typedef u32 (*Prepare)(const u64 *,u32,const u64 *,u32,u32);
    Prepare prepare=(Prepare)render[2+144];
    u64 invalid=id+1;
    if (!prepare(&id,1,NULL,0,1) || prepare(&invalid,1,NULL,0,1) || prepare(NULL,0,&id,1,1)) return 6;
    if (!Render_ScenePrepareStep(1,0) || Render_ScenePrepareStep(1,0)) return 7;
    frame_begin=(u32)tickGetCount()-ticksFromUsec(24000);
    steps=0;
    if (!Render_ScenePrepareStep(4,10000) || Render_ScenePrepareStep(4,10000)) return 193;
    frame_begin=(u32)tickGetCount();
    steps=0;
    if (!Render_ScenePrepareStep(4,10000) || !Render_ScenePrepareStep(4,10000)) return 194;
#if defined(NDS_DIRECT) && defined(NDS_HALF_RATE)
    {
        u16 cell[256]={0};
        for (unsigned mask=0;mask<16;mask++) {
            u16 expected=0;
            unsigned hits=0;
            for (unsigned i=0;i<4;i++) {
                u16 sample=0x40+i;
                if (mask&(1u<<i)) { sample|=0x8000; expected=sample; hits++; }
                cell[14*16+14+(i/2)*16+i%2]=sample;
            }
            for (unsigned a=0;a<=31;a++) {
                unsigned alpha=a;
                if (tile_coverage(cell,14<<12,14<<12,2<<12,2<<12,&alpha)!=expected ||
                    alpha!=(a*hits+2)/4) return 215;
            }
        }
    }
    {
        u64 saved=game.frame;
        bool was_rendered=rendered;
        steps=0;
        rendered=true;
        game.frame=100;
        frame_begin=(u32)tickGetCount()-ticksFromUsec(27000);
        if (Render_ScenePrepareStep(1,3000) || Render_ScenePrepareStep(1,3000)) return 195;
        game.frame++;
        if (Render_ScenePrepareStep(1,3000)) return 212;
        game.frame++;
        if (!Render_ScenePrepareStep(1,3000) || Render_ScenePrepareStep(4,3000)) return 196;
        Camera old=camera;
        bool on=camera_on,top=top_drawn,sub=sub_drawn;
        rendered=false;
        top_drawn=false;
        sub_drawn=true;
        camera_on=true;
        camera.near_z=1;
        camera.far_z=20;
        steps=0;
        game.frame++;
        frame_begin=(u32)tickGetCount()-ticksFromUsec(17000);
        if (Render_ScenePrepareStep(1,3000)) return 213;
        game.frame++;
        frame_begin=(u32)tickGetCount();
        if (!Render_ScenePrepareStep(1,3000)) return 214;
        camera=old;
        camera_on=on;
        top_drawn=top;
        sub_drawn=sub;
        game.frame=saved;
        rendered=was_rendered;
        frame_begin=(u32)tickGetCount();
        steps=0;
    }
#endif
    Finger finger;
    if (Core_InputGamepadTouch(0,1,&finger) || Core_InputGamepadTouch(1,0,&finger)) return 8;
    Quad q={.texture=id,.size={49,16},.color={1,1,1,1}};
    Render_HudDraw(&q,1);
    static u16 sample[256*2];
    for (unsigned i=0;i<512;i++) sample[i]=0x1234;
    stream_quad(id,sample,3,1,199,2,512,2048,1024,4096,false);
    if (sample[258]!=0x1234 || sample[455]!=0x1234) return 104;
    for (unsigned i=0;i<196;i++) {
        u16 c=pixel(id,i/4,0);
        if (sample[259+i]!=((c&0x8000)?c:0x1234)) return 105;
    }
#ifdef NDS_DIRECT
    u32 old_band=bands[0];
    bands[0]=(1u<<1)|(1u<<4);
    memset(sample,0,sizeof sample);
    stream_quad(id,sample,3,1,199,2,512,2048,1024,4096,true);
    for (unsigned i=0;i<196;i++) {
        u16 c=pixel(id,i/4,0);
        if (sample[259+i]!=((bands[0]&(1u<<((i+3)/8))) && (c&0x8000)?c:0)) return 106;
    }
    bands[0]=old_band;
    clear_display();
    Render_HudDraw(&q,1);
    if (ember_top_reused!=1 || surface[16]!=0) return 30;
    present_scene();
    clear_display();
    Render_HudDraw(&q,1);
    if (ember_top_reused!=2 || surface[0]!=0x83e0 || surface[16] || surface[48]!=0x801f) return 37;
    present_scene();
    clear_display();
    q.pos.x=3;
    Render_HudDraw(&q,1);
    if (surface[0] || surface[3]!=0x83e0 || surface[51]!=0x801f) return 31;
    u32 spans=band_mask(1,13)|band_mask(240,256);
    int l,rightEdge;
    next_span(&spans,&l,&rightEdge);
    if (l!=0 || rightEdge!=16 || !spans) return 43;
    next_span(&spans,&l,&rightEdge);
    if (l!=240 || rightEdge!=256 || spans) return 44;
    spans=band_mask(0,256);
    next_span(&spans,&l,&rightEdge);
    if (l || rightEdge!=256 || spans) return 45;
    clear_display();
    q.pos.x=0;
    Render_HudDraw(&q,1);
    if (surface[51]) return 32;
#else
    if (surface[16]!=0x8000) return 4;
#endif
    if (surface[0]!=0x83e0 || surface[15]!=0x801f ||
        surface[32]!=0x83e0 || surface[48]!=0x801f) return 4;
    q.flags=4;
    Render_HudDraw(&q,1);
    if (BG_GFX_SUB[0]!=0x83e0 || ember_failed) return 5;
    Memory mem;
    Metrics loads;
    if (!Asset_TextureMemory(id,&mem) || mem.count!=1 || mem.gpu!=4*512 ||
        !Asset_LoadMetrics(&loads) || loads.completed!=1 || loads.bytes<=12) return 9;
    Core_Log(4,"first",5);
    Core_Log(4,"second",6);
    Core_RequestQuitWithCode(7);
    if (Asset_ShaderDestroy(0) || Asset_ShaderDestroy(1)) return 11;
    Audio_StopAll(0,0);
    Audio_MusicSet(0,0);
    if (Audio_Preload((const u8 *)"audio/test.ogg",14) || ember_missing) return 12;
    if (Audio_State()!=2 || Audio_VoiceCount() || Audio_VoiceStop(1,0)) return 12;
    if (!quit || exit_code!=7 || ember_errors!=2 || strcmp((const char *)ember_first_error,"first")) return 10;
#ifdef NDS_SCENE
    for (unsigned a=0;a<32;a++) for (unsigned b=0;b<32;b++)
        if (product5(a,b)!=a*b/31) return 190;
#ifdef NDS_HARDWARE
    clear_display();
    Render_HudDraw(&q,1);
    if (ember_reused!=1 || BG_GFX_SUB[0]!=0x83e0) return 13;
    clear_display();
    q.pos.x=1;
    Render_HudDraw(&q,1);
    if (ember_reused!=1 || BG_GFX_SUB[0]!=0x8000 || BG_GFX_SUB[1]!=0x83e0) return 14;
#ifdef NDS_DIRECT
    Quad sprite=q;
    sprite.pos.x=-3;
    sprite.pos.y=24;
    sprite.size.x=37;
    sprite.size.y=11;
    Render_HudDraw(&sprite,1);
    int du=49*4096/37, dv=16*4096/11;
    for (int y=0;y<11;y++) for (int x=0;x<34;x++) {
        u16 c=pixel(id,((x+3)*du+du/2)>>12,(y*dv+dv/2)>>12);
        if (BG_GFX_SUB[(24+y)*256+x]!=((c&0x8000)?c:solid(background))) return 40;
    }
#endif
#endif
#ifdef NDS_HARDWARE
    _Alignas(4) u8 streams[8]={0};
    for (unsigned i=0;i<4;i++) {
        float value=-3.125f;
        memcpy(streams+i,&value,sizeof value);
        if (vertex_fixed(streams+i,12)!=-12800) return 134;
    }
#endif
    u8 mask[8*6*4]={0};
    for (int y=0;y<8;y++) memset(mask+(y*6+2)*4,255,4);
    u64 glyph=Asset_TextureCreate(NULL,0,&(Desc){.width=6,.height=8},mask,sizeof mask);
    Quad mark={.texture=glyph,.pos={50,50},.size={6,8},.color={1,1,1,1}};
    Render_HudScaleSet(.8f);
    Render_HudDraw(&mark,1);
    Render_HudScaleSet(1);
    if (!glyph || !ember_filtered || !Asset_TextureDestroy(glyph)) return 15;
    for (int row=40;row<46;row++)
        if (!(surface[row*256+42]&0x7fff)) return 16;
    Camera view={.q.w=1,.ortho=1,.height=192,.near_z=1,.far_z=100};
    Render_CameraSet(&view);
    float matrix[16];
    Render_CameraViewProj(matrix);
    V3 projected;
    if (!Render_WorldToScreen(&(V3){32,24,-1},&projected) ||
        projected.x!=160 || projected.y!=72 || projected.z!=0) return 38;
    view.ortho=0;
    view.fov=1;
    Render_CameraSet(&view);
    if (Render_WorldToScreen(&(V3){0,0,1},&projected)) return 39;
    view.ortho=1;
    Render_CameraSet(&view);
    if (matrix[0]!=1.f/128 || matrix[5]!=1.f/96 || matrix[15]!=1) return 26;
    Desc desc={.width=2,.height=1};
    const u8 rgba[]={255,0,0,255,0,255,0,255};
    u64 tex=Asset_TextureCreate(NULL,0,&desc,rgba,sizeof rgba);
    Params params={.size=sizeof params,.color={1,1,1,1},.texture=tex,.write_depth=1,.test_depth=1};
    u64 mat=Asset_MaterialCreateParams(NULL,0,&params);
    struct { V3 pos[4]; Vec uv[4]; u32 index[6]; }
        data={{{-64,-40,0},{64,-40,0},{64,40,0},{-64,40,0}},
              {{0,1},{1,1},{1,0},{0,0}},{0,1,2,2,3,0}};
    Stream s[]={{1,4,0,0},{4,4,48,0},{64,6,80,0}};
    u64 mesh=Asset_MeshCreateStreams(NULL,0,0,s,3,(const u8 *)&data,sizeof data);
    u64 root=Scene_NodeSpawn(0), child=Scene_NodeSpawn(root);
    if (!tex || !mat || !mesh || !Scene_NodeMeshAdd(child,mesh,mat)) return 20;
    u64 branch=Scene_NodeSpawn(root), leaf=Scene_NodeSpawn(branch);
    if (!leaf || NODE(root)->children!=2 || NODE(branch)->children!=1 ||
        Scene_NodeDrawSet(root,&(Draw){.opacity=1},2,1)!=4 ||
        Scene_NodeDespawn(branch)!=2 || Scene_NodeIsAlive(leaf) ||
        NODE(root)->children!=1 || Scene_NodeSpawn(branch) ||
        Scene_NodeDespawn(branch)) return 205;
    Scene_NodeTranslationSet(root,&(V3){16,0,-5});
    params.texture=0; params.color=(Color4){0,0,1,1};
    u64 blue=Asset_MaterialCreateParams(NULL,0,&params), back=Scene_NodeSpawn(0);
    Scene_NodeTranslationSet(back,&(V3){0,0,-10});
    if (!Scene_NodeMeshAdd(back,mesh,blue)) return 21;
    check_scene();
    if (READBACK[96*256+75]!=0xfc00 || READBACK[96*256+110]!=0x801f ||
        READBACK[96*256+160]!=0x83e0 || ember_triangles!=4) return 22;
    Scene_NodeVisibleSet(root,0);
    clear_display(); check_scene();
    if (READBACK[96*256+110]!=0xfc00 || Scene_NodeVisibleInTree(child)) return 23;
    Scene_NodeVisibleSet(root,1); draw_scene();
    present_scene();
    clear_display(); check_scene();
#ifdef NDS_DIRECT
    {
        unsigned before=pending_in;
        u64 preview=Scene_NodeSpawn(root);
        if (!preview || !Scene_NodeVisibleSet(preview,0)) return 197;
        for (int i=0;i<32;i++)
            if (!Scene_NodeMeshAdd(preview,mesh,(i&1)?mat:blue)) return 198;
        Node *n=NODE(preview);
        if (pending_in-before!=1 || n->pending!=n->parts || n->last->p.material!=mat ||
            n->last->next || Scene_NodeMeshCount(preview)!=32) return 199;
        if (!Scene_NodeMeshClear(preview) || n->parts || n->last || n->pending) return 200;
        if (!Scene_NodeMeshAdd(preview,mesh,blue) || n->parts!=n->last || n->pending!=n->parts ||
            !Scene_NodeDespawn(preview) || NODE(preview)) return 201;
        u64 next=Scene_NodeSpawn(root);
        if (!next || next==preview || NODE(next)->pending || NODE(next)->last) return 202;
        Scene_NodeDespawn(next);
    }
    Color4 fade[4]={{1,1,1,0},{1,1,1,.5f},{1,1,1,1},{1,1,1,.25f}};
    Stream colours={8,4,0,0};
    Mesh *m=MESH(mesh);
    if (!m->rectangles) return 173;
    if (m->extent!=4096 || m->v[0].x!=-64 || m->v[0].y!=-40) return 180;
    data.index[3]=0; data.index[4]=2; data.index[5]=3;
    if (!Asset_MeshUpdateStreams(mesh,s+2,1,(const u8*)&data,sizeof data) || !m->rectangles) return 174;
    data.index[4]=1;
    if (!Asset_MeshUpdateStreams(mesh,s+2,1,(const u8*)&data,sizeof data) || m->rectangles) return 175;
    data.index[3]=2; data.index[4]=3; data.index[5]=0;
    data.uv[3].x=.25f;
    if (!Asset_MeshUpdateStreams(mesh,s+1,2,(const u8*)&data,sizeof data) || m->rectangles) return 176;
    data.uv[3].x=0;
    if (!Asset_MeshUpdateStreams(mesh,s+1,1,(const u8*)&data,sizeof data) || !m->rectangles) return 177;
    if (m->has_alpha || !Asset_MeshUpdateStreams(mesh,&colours,1,(const u8*)fade,sizeof fade) ||
        !m->has_alpha || m->rectangles || m->v[0].x>=0 || m->max_u!=65536 || m->v[0].v!=65536 ||
        m->indices[3]!=2) return 145;
    const u8 *alpha=(const u8*)(m->v+m->n);
    if (alpha[0] || alpha[1]!=16 || alpha[2]!=31 || alpha[3]!=8) return 146;
    if (!Asset_MeshUpdateStreams(mesh,s,1,(const u8*)&data,sizeof data) ||
        !m->has_alpha || ((const u8*)(m->v+m->n))[1]!=16) return 147;
    for (unsigned i=0;i<4;i++) fade[i].a=1;
    if (!Asset_MeshUpdateStreams(mesh,&colours,1,(const u8*)fade,sizeof fade) ||
        m->has_alpha || !m->rectangles || m->max_v!=65536) return 148;
    fade[0].r=0;
    if (!Asset_MeshUpdateStreams(mesh,&colours,1,(const u8*)fade,sizeof fade) || m->rectangles) return 178;
    fade[0].r=1;
    if (!Asset_MeshUpdateStreams(mesh,&colours,1,(const u8*)fade,sizeof fade) || !m->rectangles) return 179;
    if (surface!=BG_GFX+65536) return 27;
#else
    if (surface!=VRAM_D) return 27;
#endif
    if (READBACK[96*256+110]!=0x801f) return 27;
    present_scene();
    ember_scene_ticks=0;
    for (unsigned i=0;i<10;i++) {
        draw_scene();
#ifdef NDS_DIRECT
        swiWaitForVBlank();
#endif
    }
    scene_time=ember_scene_ticks;
    if (ember_scene_failed || ember_triangles!=54) return 28;
#ifdef NDS_HARDWARE
    {
        V3 points[15];
        Mesh sample={0};
        Stream positions={1,15,0,0};
        for (int step=0;step<2;step++) {
            for (int i=0;i<15;i++) points[i]=(V3){i%2 ? 12 : -12,i%3 ? 9 : -9,0};
            points[14].x=step ? -128 : -12;
            if (!upload(&sample,&positions,1,(const u8*)points,sizeof points)) return 191;
            Scene_NodeTranslationSet(root,&(V3){220,0,-5});
            transform_node=NULL;
            load_transform(NODE(child),sample.extent);
            if (outside_bounds(&sample)!=!step || outside_view(&sample)!=!step) return 192;
        }
        free(sample.v);
    }
    for (unsigned i=0;i<5;i++) {
        float extent=1u<<i;
        transform_node=NULL;
        load_transform(NODE(child),extent);
        Scene_NodeTranslationSet(root,&(V3){(float)i-31,7,-5});
        transform_node=NULL;
        load_transform(NODE(child),extent);
        m4x4 cached=clip_matrix;
        memset(camera_basis,0,sizeof camera_basis);
        transform_node=NULL;
        load_transform(NODE(child),extent);
        if (memcmp(&cached,&clip_matrix,sizeof cached)) return 216;
        Scene_NodeScaleSet(root,&(V3){2,1,1});
        transform_node=NULL;
        load_transform(NODE(child),extent);
        if (!memcmp(&cached,&clip_matrix,sizeof cached)) return 217;
        Scene_NodeScaleSet(root,&(V3){1,1,1});
    }
    {
        Quad a[3] = {0}, b[3] = {0};
        for (u32 n=0;n<=3;n++) {
            if (!same_quads(a,b,n)) return 218;
            for (u32 byte=0;byte<n*sizeof *a;byte++) {
                ((u8*)b)[byte]=1;
                if (same_quads(a,b,n)) return 219;
                ((u8*)b)[byte]=0;
            }
        }
    }
    Scene_NodeTranslationSet(root,&(V3){220,0,-5});
    clear_display(); check_scene();
    if (ember_triangles!=56 || ember_scene_failed) return 41;
    for (unsigned i=0;i<CAP(pages);i++) if (used[i]==pass) return 42;
    Scene_NodeTranslationSet(root,&(V3){150,0,-5});
    clear_display(); check_scene();
    if (ember_triangles!=60 || ember_scene_failed || READBACK[96*256+110]!=0xfc00 ||
        READBACK[96*256+230]!=0x801f) return 43;
    Scene_NodeTranslationSet(root,&(V3){16,0,-5});
#endif
    Scene_NodeDrawSet(child,&(Draw){.opacity=0},2,0);
    check_scene();
    if (READBACK[96*256+110]!=0xfc00) return 29;
    if (Scene_NodeDespawn(root)!=2 || Scene_NodeIsAlive(child)) return 24;
    Scene_NodeDespawn(back);
    if (!Asset_MeshDestroy(mesh) || Asset_MeshDestroy(mesh) || !Asset_TextureDestroy(tex) ||
        !Asset_MaterialDestroy(mat) || !Asset_MaterialDestroy(blue)) return 25;
    for (unsigned i=0;i<200;i++) {
        if (!Asset_TextureDestroy(id) || Asset_TextureDestroy(id)) return 33;
        id=Asset_LoadTexture("test.png",8,&d);
        if (id!=1 || Asset_Poll(&event,1)!=1 || event.texture!=id || pixel(id,0,0)!=0x83e0) return 34;
    }
#ifdef NDS_HARDWARE
    memset(pages,0,sizeof pages);
    memset(used,0,sizeof used);
    pass=1;
    for (unsigned i=0;i<4;i++) {
        TexPage *p=reserve_page(16384);
        if (!p || p->offset!=16384*i) return 35;
        p->id=1; p->w=p->h=128;
    }
    if (reserve_page(64)) return 36;
    pass++;
    used[0]=pass;
    TexPage *reuse=reserve_page(16384);
    if (!reuse || !reuse->offset || !pages[0].id) return 37;
    memset(pages,0,sizeof pages);
    memset(used,0,sizeof used);
    for (unsigned i=0;i<9;i++) {
        TexPage *tile=reserve_page(4096);
        if (!tile || tile->offset<16384) return 127;
        tile->id=1;
        tile->w=tile->h=64;
        tile->kind=2;
        if (page_words(tile)!=2048) return 128;
    }
    TexPage *scenery=reserve_page(16384);
    if (!scenery || scenery->offset!=0) return 129;
    scenery->id=2;
    scenery->w=scenery->h=128;
    scenery->kind=9;
    if (page_words(scenery)!=4096) return 130;

    memset(pages,0,sizeof pages);
    memset(used,0,sizeof used);
    memset(prepared,0,sizeof prepared);
    for (unsigned i=0;i<24;i++) {
        TexPage *tile=reserve_page(2048);
        if (!tile || tile->offset<16384) return 160;
        tile->id=1;
        tile->w=128;
        tile->h=64;
        tile->kind=1;
    }
    pass++;
    for (unsigned i=0;i<23;i++) {
        TexPage *tile=reserve_page(2048);
        if (!tile || tile->offset<16384) return 161;
        tile->id=2;
        tile->w=128;
        tile->h=64;
        tile->kind=1;
    }
    scenery=reserve_page(16384);
    if (!scenery || scenery->offset!=0) return 162;
    scenery->id=3;
    scenery->w=256;
    scenery->h=128;
    scenery->kind=10;
    if (reserve_page(4096)) return 163;
    if (!reserve_page(2048)) return 164;

    u64 grid=Asset_LoadTexture("floor.png",9,&d);
    if (!grid || !Asset_Poll(&event,1) || !sheets[grid-1].geometry) return 181;
    for (unsigned i=0;i<85;i++) {
        if (!decode(sheets[grid-1].file,i,85,sample,NULL)) return 182;
        for (unsigned j=0;j<256;j++)
            if (sample[j]!=(0x8000 | ((j%16+3*(j/16))%16))) return 183;
    }
    if (!Asset_TextureDestroy(grid)) return 184;
#endif
#endif
    return 0;
}

int main(void) {
    tickInit();
#ifdef NDS_NET_JOIN
    join_main();
#endif
    int result=run_test();
#if defined(NDS_NET) && !defined(NDS_NET_JOIN)
    if (!result) result=check_net();
#endif
#ifdef NDS_DIRECT
    if (!result) {
        Desc d={0};
        u64 id=Asset_LoadTexture("opaque.png",10,&d);
        Event event;
        Quad layer={.texture=id,.size={256,192},.color={1,1,1,1},.uv={0,0,1,1}};
        if (!id || !Asset_Poll(&event,1) || !covers_screen(&layer)) result=107;
        layer.color.a=.5f;
        if (covers_screen(&layer)) result=108;
        layer.color.a=1;
        geometry_active=false;
        partial=false;
        dirty=(Bounds){0,0,256,192};
        if (!backdrop(&layer,1) || !backdrop(&layer,1) || !ember_bg_hits ||
            surface[0]!=0x83e0 || surface[256*192-1]!=0x83e0) result=109;
        layer.pos.x=-7;
        dmaFillHalfWords(0,surface,256*192*2);
        if (!backdrop(&layer,1) || surface[248]!=0x83e0 || surface[249]) result=110;
        layer.pos.x=3;
        dmaFillHalfWords(0,surface,256*192*2);
        if (!backdrop(&layer,1) || surface[2] || surface[3]!=0x83e0) result=111;
        u16 *page=surface;
        u32 presented=ember_presented;
        hold_top=true;
        present_scene();
        if (surface!=page || hold_top || ember_presented!=presented) result=112;
        layer.pos.x=0;
        clear_display();
        Render_HudDraw(&layer,1);
        if (!plane_pending || surface[0]!=0 || back_pixels[0]!=0x83e0) result=113;
        present_scene();
        if (!plane_visible || ember_presented!=presented+1) result=114;
        Quad boxes[3]={
            {.size={256,192},.flags=4,.color={1,0,0,1}},
            {.pos={4,8},.size={192,140},.flags=4,.color={0,1,0,1}},
            {.pos={55,30},.size={33,90},.flags=4,.color={0,0,1,1}}
        };
        float scales[]={1,.5f,2.f/3,.8f,.999999f,1.2f};
        for (unsigned j=0;j<CAP(scales);j++) {
            scale=scales[j];
            sprite_scale=scale<=1?snap(scale*65536):0;
            for (int i=-1640;i<=1640;i+=3) {
                Quad p={.pos={i/8.f,-i/8.f},.size={16.125f,31.25f}};
                int l,t,r,b;
                quad_bounds(&p,&l,&t,&r,&b);
                if (l!=snap(p.pos.x*scale) || t!=snap(p.pos.y*scale) ||
                    r!=snap((p.pos.x+p.size.x)*scale) ||
                    b!=snap((p.pos.y+p.size.y)*scale)) result=138;
            }
        }
        scale=1;
        unsigned reused=panel_reuse,replayed=panel_replays;
        boxes[2].size=(Vec){12,8};
        for (unsigned frame=0;frame<4;frame++) {
            clear_display();
            boxes[0].color.g=frame&1;
            if (frame==2) boxes[2].pos.x=60;
            if (frame==3) boxes[2].pos.x=55;
            Render_HudDraw(boxes,3);
            touch_submit();
            touch_vblank();
            if (!touch_target || touch_read(BG_GFX_SUB)!=solid(boxes[0].color) ||
                touch_read(BG_GFX_SUB+30*256+55)!=(frame==2?0x83e0:0xfc00) ||
                touch_read(BG_GFX_SUB+30*256+70)!=(frame==2?0xfc00:0x83e0)) result=139;
        }
        if (panel_reuse!=reused+2 || panel_replays!=replayed+1) result=140;
        Quad longer[4]={boxes[0],boxes[1],boxes[2],boxes[2]};
        longer[2].pos.x=52;
        longer[2].color=(Color4){1,1,1,1};
        replayed=panel_replays;
        for (int j=0;j<3;j++) {
            clear_display();
            boxes[0].color.g=j!=1;
            Render_HudDraw(j?boxes:longer,j?3:4);
            touch_submit();
            touch_vblank();
            if (!touch_target || touch_read(BG_GFX_SUB+30*256+53)!=(j?0x83e0:0xffff) ||
                touch_read(BG_GFX_SUB+30*256+55)!=0xfc00 ||
                touch_read(BG_GFX_SUB+30*256+70)!=0x83e0) result=165;
        }
        if (panel_replays!=replayed+2) result=166;
        if (reuse_sub(boxes,3,true) || touch_target || previous_panel.count ||
            BG_GFX_SUB[30*256+55]!=0xfc00) result=141;
        boxes[2].size=(Vec){33,90};
        touch_direct();
        touch_submit();
        touch_vblank();
        for (int page=0;page<2;page++) {
            clear_display();
            boxes[0].color.g=page;
            unsigned old=touch_front;
            Render_HudDraw(boxes,3);
            if (!touch_target || touch_pending || touch_front!=old ||
                touch_read(BG_GFX_SUB+29*256+55)!=0x83e0 ||
                touch_read(BG_GFX_SUB+119*256+87)!=0xfc00) result=135;
            touch_submit();
            touch_vblank();
            if (touch_pending || touch_front==old) result=131;
            touch_expand();
            if (touch_target || BG_GFX_SUB[29*256+55]!=0x83e0 ||
                BG_GFX_SUB[119*256+87]!=0xfc00 ||
                BG_GFX_SUB[256*192-1]!=solid(boxes[0].color)) result=132;
            touch_submit();
            touch_vblank();
        }
        boxes[0].color.g=0;
        touch_begin();
        for (unsigned j=0;j<256;j++) touch_index(0x8000+j);
        if (!touch_overflow) result=133;
        touch_direct();
        if (!sub_panels(boxes,3) || BG_GFX_SUB[4]!=0x801f ||
            BG_GFX_SUB[29*256+55]!=0x83e0 || BG_GFX_SUB[119*256+87]!=0xfc00 ||
            BG_GFX_SUB[120*256+87]!=0x83e0) result=115;
        Quad overlap[]={
            {.size={256,192},.flags=4,.color={1,0,0,1}},
            {.pos={48,12},.size={88,8},.flags=4,.color={0,1,0,1}},
            {.pos={-4,14},.size={160,4},.flags=4,.color={0,0,1,1}},
            {.pos={32,12},.size={0,8},.flags=4,.color={1,1,1,1}},
            {.pos={260,14},.size={8,4},.flags=4,.color={1,1,1,1}}
        };
        if (!sub_panels(overlap,CAP(overlap)) || BG_GFX_SUB[14*256]!=0xfc00 ||
            BG_GFX_SUB[15*256+155]!=0xfc00 || BG_GFX_SUB[15*256+156]!=0x801f ||
            BG_GFX_SUB[18*256+135]!=0x83e0 || BG_GFX_SUB[18*256+136]!=0x801f) result=190;
        id=Asset_LoadTexture("atlas.png",9,&d);
        if (!id || !Asset_Poll(&event,1) || !sheets[id-1].pages) result=116;
        else {
            touch_begin();
            touch_run(BG_GFX_SUB,256*32,0x83e0);
            if (!touch_blit(id,1,0,193,32,1024,2048,2048,4096,0xffff,31) ||
                touch_read(BG_GFX_SUB)!=0x83e0 || touch_read(BG_GFX_SUB+64)!=0x801f ||
                touch_read(BG_GFX_SUB+65)!=0x83e0 || touch_read(BG_GFX_SUB+128)!=0x83e0 ||
                touch_read(BG_GFX_SUB+129)!=0x801f || touch_read(BG_GFX_SUB+193)!=0x83e0) result=136;
            u64 icon=Asset_LoadTexture("mask.png",8,&d);
            if (!icon || !Asset_Poll(&event,1) ||
                !mask_blit(icon,65,0,81,8,2048,2048,4096,4096,0xfc00) ||
                touch_read(BG_GFX_SUB+65)!=0x83e0 || touch_read(BG_GFX_SUB+66)!=0xfc00 ||
                touch_read(BG_GFX_SUB+7*256+67)!=0xfc00 || touch_read(BG_GFX_SUB+68)!=0x83e0)
                result=137;
            for (int l=4;icon && l<=5;l++) for (int start=0;start<4;start++) {
                touch_rect(0,32,8,24,touch_index(0x83e0));
                if (!mask_blit(icon,l,8,l+14,24,1024+start*2048,1024,2048,2048,0xfc00))
                    result=227;
                for (int y=8;y<24;y++) for (int x=0;x<32;x++) {
                    int sample=x-l+start;
                    bool ink=x>=l && x<l+14 && sample>=2 && sample<6;
                    if (touch_read(BG_GFX_SUB+y*256+x)!=(ink?0xfc00:0x83e0)) result=228;
                }
            }
            touch_direct();
            clear_display();
            layer.texture=id;
            if (Render_HudDraw(&layer,1)!=1 || !sprites || !sprite_bytes ||
                sprite_overflow || sprite_page(id,1,0,false)!=1) result=117;
            presented=ember_presented;
            sprite_submit();
            present_scene();
            if (ember_presented!=presented) result=120;
            swiWaitForVBlank();
            sprite_vblank();
            if (sprite_shown!=1 || sprite_bytes || sprite_ready || ember_presented!=presented+1) result=118;
            sprite_vblank();
            if (ember_presented!=presented+1) result=121;

            Mesh piece={.n=25,.min_u=8*65536/96,.max_u=24*65536/96,
                        .min_v=16*65536/32,.max_v=65536};
            TexPage cell={0};
            sprite_overlay=true;
            if (mesh_cell(&piece,id,96,32,&cell)<=1 || cell.x || cell.y || cell.w!=32) result=187;
            piece.max_u=40*65536/96;
            if (mesh_cell(&piece,id,96,32,&cell)) result=188;
            sprite_overlay=false;
            static Quad lines[192];
            for (int y=0;y<192;y++)
                lines[y]=(Quad){.pos={30,y},.size={10,1},.color={!(y&1),y&1,0,1}};
            if (!sprite_batch(lines,192,true)) result=185;
            sprite_submit();
            swiWaitForVBlank();
            sprite_vblank();
            vramSetBankD(VRAM_D_LCD);
            REG_DISPCAPCNT=DCAP_ENABLE|DCAP_SIZE(DCAP_SIZE_256x192)|
                DCAP_SRC_A(DCAP_SRC_A_3DONLY)|DCAP_BANK(DCAP_BANK_VRAM_D);
            swiWaitForVBlank();
            for (int y=0;y<192;y++)
                if (VRAM_D[y*256+34]!=(y&1?0x83e0:0x801f)) result=186;
            vramSetBankD(VRAM_D_TEXTURE_SLOT2);

            unsigned frame=ember_frames;
            unsigned label=sheets[id-1].hint;
            Quad marker={.texture=id};
            sprite_overlay=true;
            cue_mask[1][label]=1;
            cues[0].flags=CUE_OVERLAY;
            warm_cue=0;
            warm_trigger(&marker,1);
            if (warm_cue!=1 || warm_cursor>=warm_end) result=220;
            warm_cursor=warm_end;
            ember_frames++;
            warm_trigger(&marker,1);
            if (warm_cursor!=warm_end) result=221;
            ember_frames+=2;
            warm_trigger(&marker,1);
            if (warm_cursor!=cues[0].begin) result=222;
            warm_cursor=warm_end;
            cues[0].flags=CUE_OVERLAY|CUE_ONCE;
            ember_frames+=2;
            warm_trigger(&marker,1);
            if (warm_cursor!=cues[0].begin || cue_mask[1][label]) result=223;
            warm_cursor=warm_end;
            ember_frames+=2;
            warm_trigger(&marker,1);
            if (warm_cursor!=warm_end) result=224;
            cues[0].flags=0;
            ember_frames=frame;
            sprite_overlay=false;
            sprite_overlay=true;
            sprite_begin();
            unsigned old_hand=sprite_hand;
            bool delayed=false;
            u16 old_tag=warm_tag;
            sprite_hand=0;
            warm_tag=0x8002;
            if (sprite_pass<8) sprite_pass=8;
            for (unsigned j=0;j<2;j++) {
                SPRITES->pages[j].stamp=displayed_pass==1?2:1;
                SPRITES->cue[j]=j?0:warm_tag;
            }
            if (sprite_room(1,false,&delayed)!=1 || delayed) result=229;
            sprite_hand=0;
            warm_tag=0x8003;
            if (sprite_room(1,false,&delayed)!=0 || delayed) result=230;
            warm_tag=old_tag;
            sprite_hand=old_hand;
            sprite_overlay=false;
            sprite_begin();
            bool defer=false;
            sprite_hand=0;
            for (int j=0;j<768;j++) SPRITES->pages[j].stamp=displayed_pass;
            if (sprite_room(1,true,&defer)>=0) result=122;
            if (sprite_room(1,false,&defer)!=0 || !defer) result=123;
            for (int j=0;j<768;j++) SPRITES->pages[j].stamp=sprite_pass;
            if (sprite_room(1,false,&defer)>=0) result=124;
            warm_tag=0x8002;
            sprite_hand=0;
            cold_limit=5;
            SPRITES->pages[0].stamp=warm_tag;
            SPRITES->pages[1].stamp=0x8001;
            SPRITES->pages[2].stamp=0;
            if (sprite_room(1,true,&defer)!=1 || defer) result=148;
            sprite_pass=31999;
            SPRITES->pages[3].stamp=displayed_pass;
            sprite_begin();
            if (sprite_pass!=2 || displayed_pass!=1 || SPRITES->pages[0].stamp ||
                SPRITES->pages[3].stamp!=1 || cold_limit!=5) result=149;
            vramSetBankA(VRAM_A_LCD);
            VRAM_A[0]=0x801f;
            deferred_bytes=4+512+32;
            u16 *packet=VRAM_H+(SPRITE_UPLOAD_BYTES-deferred_bytes)/2;
            packet[0]=0;
            packet[1]=1;
            packet[2]=0x83e0;
            sprite_bytes=4+512+32;
            VRAM_H[0]=1;
            VRAM_H[1]=1;
            VRAM_H[2]=0xfc00;
            sprite_commit(false);
            vramSetBankA(VRAM_A_LCD);
            if (VRAM_A[0]!=0x801f || VRAM_A[256]!=0xfc00 || !deferred_bytes) result=125;
            sprite_commit(true);
            vramSetBankA(VRAM_A_LCD);
            if (VRAM_A[0]!=0x83e0 || deferred_bytes) result=126;
            sprite_end();
            if (!result) result=check_touch_rows();
            if (!result) result=check_quad_sampling();
            if (!result) result=check_scene_upload();
            if (!result) result=check_scene_cache();
            pass_atlas=pages;
            begin_geometry();
            if (pass_atlas || geometry_pages_dirty || pages[0].id) result=119;
        }
    }
#endif
    for (unsigned i=0;i<=2*31*31+15;i++)
        if (div31(i)!=i/31) result=101;
    unsigned start=tickGetCount();
    Quad q={.texture=1,.size={49,16},.color={1,1,1,1}};
    if (!result) for (int i=0;i<100;i++) Render_HudDraw(&q,1);
    unsigned ticks=tickGetCount()-start;
    consoleDemoInit();
    printf("DS host test %d\n100 cached quads\n%u ticks at %u Hz\n",result,ticks,TICK_FREQ);
#ifdef NDS_SCENE
    printf("10 scenes %u ticks\n",scene_time);
#endif
#ifdef NDS_NET
    printf("Sync linked, %lu Wi-Fi failures\n",(unsigned long)ember_net_failures);
#endif
    for (;;) swiWaitForVBlank();
}
