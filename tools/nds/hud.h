typedef struct {
    u64 texture;
    Vec pos,size;
    float uv[4];
    Color4 color;
    float clip[4],rotation;
    int layer;
    u32 flags,reserved;
} Quad;
_Static_assert(sizeof(Quad)==88 && sizeof(Event)==56 && sizeof(Clock)==24,"script ABI layout");

static u32 tags[256] __attribute__((section(".sbss.ember_tiles")));
#ifdef NDS_DIRECT
#define SPRITE_UPLOAD_BYTES (32*1024)
static bool sprites,geometry_pages_dirty,sprite_overlay,shared_sprite_pages,coverage_dirty;
#endif
static u8 next_tile[64];
volatile u32 ember_hud_ticks,ember_sub_ticks,ember_reused,ember_filtered;
#ifdef NDS_HARDWARE
static bool sub_drawn,sub_visible;
static u32 saved_count;
static float saved_scale;
static u16 saved_background;
#endif

static int Asset_AtlasRegion(const u32 *l,u32 x,u32 y,u32 w,u32 h,u32 *r) {
    if (!w || !h || !l[2] || !l[3] || x>=l[0] || y>=l[1]) return 0;
    u32 nx=(l[0]-1)/l[2]+1,ny=(l[1]-1)/l[3]+1;
    if (ny>UINT32_MAX/nx) return 0;
    u32 col=x/l[2],row=y/l[3];
    r[0]=row*nx+col;
    r[1]=nx*ny;
    for (int i=0;i<2;i++) {
        u32 edge=l[i]-(i?row:col)*l[i+2];
        u64 extent=(u64)l[2+i]+l[4+i];
        r[2+i]=extent<edge?(u32)extent:edge;
    }
    r[4]=x%l[2];
    r[5]=y%l[3];
    return w<=r[2]-r[4] && h<=r[3]-r[5];
}

static const u32 *coverage_map(const Sheet *p) {
    static struct { u16 file, state; } keys[32];
#ifdef NDS_DIRECT
    if (sprites) return NULL;
    if (coverage_dirty) {
        memset(keys,0,sizeof keys);
        coverage_dirty=false;
    }
#endif
    static unsigned cursor;
    unsigned count=((p->desc.width+15)/16)*((p->desc.height+15)/16);
    if (!video || count<16 || count>4096) return NULL;
    u32 *base=(u32 *)(BG_GFX_SUB+256*192);
    for (unsigned i=0;i<32;i++)
        if (keys[i].state && keys[i].file==p->file)
            return keys[i].state==2?base+256*i:NULL;
    unsigned slot=cursor++%32;
    keys[slot].file=p->file;
    keys[slot].state=1;
    NitroRom *rom=nitroromGetSelf();
    unsigned length=nitroromGetFileSize(rom,p->file);
    u32 header[2],data[64];
    unsigned bytes=((count+15)/16)*4;
    if (length<12+count*4+8+bytes || !nitroromReadFile(rom,p->file,length-8,header,8) ||
        memcmp(header,"ETC1",4) || header[1]!=count) return NULL;
    u32 *map=base+256*slot;
    for (unsigned i=0;i<bytes;i+=sizeof data) {
        unsigned n=bytes-i<sizeof data?bytes-i:sizeof data;
        if (!nitroromReadFile(rom,p->file,length-8-bytes+i,data,n)) return NULL;
        swiCopy(data,map+i/4,COPY_MODE_WORD|(n/4));
    }
    progress.bytes+=bytes+8;
    keys[slot].state=2;
    return map;
}
static inline unsigned tile_state(const u32 *map,unsigned tile) {
    return (map[tile/16]>>((tile%16)*2))&3;
}

static ITCM_CODE bool decode(u16 file,u32 index,u32 total,u16 *dest,bool *blank) {
    NitroRom *rom=nitroromGetSelf();
    static u32 offsets[32],first,valid;
    static u16 cached_file;
    u64 start=tickGetCount();
    u32 length=nitroromGetFileSize(rom,file);
    if (cached_file!=file || index-first>=valid) {
        u32 pos=12+4*index;
        if (index>=total || pos>=length) return false;
        valid=0;
        u32 entries=total-index;
        if (entries>32) entries=32;
        if (!entries || !nitroromReadFile(rom,file,pos,offsets,4*entries)) return false;
        progress.bytes+=4*entries;
        first=index;
        valid=entries;
        cached_file=file;
    }
    u32 offset=offsets[index-first];
    if (!offset) {
        read_ticks+=tickGetCount()-start;
        if (blank) { *blank=true; return true; }
        for (int i=0;i<256;i++) dest[i]=0;
        return true;
    }
    _Alignas(4) u8 data[513];
    if (offset&0x80000000u) {
        u32 page=offset&0x7ffffe00u, tile=offset&31;
        if ((offset&0x1e0) || page<12+4*total || page>length || length-page<4128) return false;
        _Alignas(4) u16 palette[16];
        if (!nitroromReadFile(rom,file,page+4096,palette,sizeof palette)) return false;
        u32 pos=page+(tile>>3)*1024;
        for (unsigned band=0;band<2;band++) {
            if (!nitroromReadFile(rom,file,pos+band*512,data,512)) return false;
            for (unsigned y=0;y<8;y++) {
                const u8 *row=data+64*y+8*(tile&7);
                for (unsigned x=0;x<8;x++) {
                    *dest++=palette[row[x]&15];
                    *dest++=palette[row[x]>>4];
                }
            }
        }
        progress.bytes+=1056;
        read_ticks+=tickGetCount()-start;
        return true;
    }
    if (offset>=length) return false;
    u32 bytes=length-offset;
    if (bytes>sizeof data) bytes=sizeof data;
    for (unsigned j=index-first+1;j<valid;j++) {
        u32 next=offsets[j];
        if (next>offset && next-offset<bytes) bytes=next-offset;
    }
    if (!nitroromReadFile(rom,file,offset,data,bytes)) return false;
    progress.bytes+=bytes;
    u64 loaded=tickGetCount();
    read_ticks+=loaded-start;
    unsigned n=data[0],size=n==0?512:2*n+(n==1?0:n<=16?128:256);
    if (n>127 || bytes<1+size) return false;
    const u8 *indices=data+1+2*n;
    if (!n) {
        for (int i=0;i<256;i++) dest[i]=data[1+2*i]|(data[2+2*i]<<8);
    } else if (n==1) {
        u16 color=data[1]|(data[2]<<8);
        for (int i=0;i<256;i++) dest[i]=color;
    } else if (n<=16) {
        u16 palette[16];
        for (unsigned i=0;i<n;i++) palette[i]=data[1+2*i]|(data[2+2*i]<<8);
        for (int i=0;i<128;i++) {
            unsigned pair=indices[i],lo=pair&15,hi=pair>>4;
            if (lo>=n || hi>=n) return false;
            dest[2*i]=palette[lo];
            dest[2*i+1]=palette[hi];
        }
    } else {
        for (int i=0;i<256;i++) {
            unsigned k=indices[i];
            if (k>=n) return false;
            dest[i]=data[1+2*k]|(data[2+2*k]<<8);
        }
    }
    decode_ticks+=tickGetCount()-loaded;
    return true;
}

static ITCM_CODE const u16 *sheet_tile(unsigned id,unsigned x,unsigned y) {
    Sheet *p=&sheets[id-1];
    unsigned index=(y/16)*((p->desc.width+15)/16)+x/16;
    u32 tag=(id<<24)|index;
    unsigned set=(tag*2654435761u)>>26;
#ifdef NDS_DIRECT
    if (sprites) set&=15;
#endif
    unsigned base=set*4,slot=base;
    while (slot<base+4 && tags[slot]!=tag) slot++;
    if (slot==base+4) {
        slot=base;
        while (slot<base+4 && tags[slot]) slot++;
        if (slot==base+4) slot=base+(next_tile[set]++ & 3);
    }
#ifdef NDS_HARDWARE
    u16 *dest=VRAM_E+slot*256;
#ifdef NDS_DIRECT
    if (sprites) dest=BG_GFX_SUB+256*192+slot*256;
#endif
#else
    u16 *dest=VRAM_B+slot*256;
#endif
    if (tags[slot]!=tag) {
        tags[slot]=0;
        unsigned total=((p->desc.width+15)/16)*((p->desc.height+15)/16);
        if (!decode(p->file,index,total,dest,NULL)) { ember_failed++; return 0; }
        tags[slot]=tag;
    }
    return dest;
}

static u16 pixel(unsigned id,unsigned x,unsigned y) {
    Sheet *p=&sheets[id-1];
    if (x>=p->desc.width || y>=p->desc.height) return 0;
#ifdef NDS_SCENE
    if (dynamic_pixels[id-1]) return dynamic_pixels[id-1][y*p->desc.width+x];
#endif
    const u16 *tile=sheet_tile(id,x,y);
    return tile?tile[(y&15)*16+(x&15)]:0;
}

static unsigned channel(float v) {
    u32 bits;
    memcpy(&bits,&v,4);
    if ((s32)bits<=0) return 0;
    if (bits>=0x3f800000u) return 31;
    return (unsigned)(31*v+0.5f);
}
static unsigned srgb5(float v) {
    static const u32 cut[31]={
        0x3aa3a096,0x3b7889cc,0x3bee7599,0x3c46f496,0x3c97ab37,0x3cd916c0,
        0x3d1446fc,0x3d436889,0x3d7a4950,0x3d9c9e77,0x3dc0491b,0x3de849eb,
        0x3e0a623b,0x3e22ed59,0x3e3dd697,0x3e5b2d9a,0x3e7b0178,0x3e8eb05f,
        0x3ea12cc3,0x3eb4fcba,0x3eca26e4,0x3ee0b1b4,0x3ef8a36f,0x3f090118,
        0x3f1669f6,0x3f248f3c,0x3f3373c0,0x3f431a4c,0x3f538598,0x3f64b84f,
        0x3f76b50f,
    };
    u32 bits;
    memcpy(&bits,&v,4);
    if ((s32)bits<=0) return 0;
    if (bits>=0x3f800000u) return 31;
    unsigned n=bits>=cut[15]?16:0;
    if (bits>=cut[n+7]) n+=8;
    if (bits>=cut[n+3]) n+=4;
    if (bits>=cut[n+1]) n+=2;
    return n+(bits>=cut[n]);
}
static u16 solid(Color4 c) {
    static u32 last[3];
    static u16 result=0x8000;
    u32 rgb[3];
    memcpy(rgb,&c,sizeof rgb);
    if (rgb[0]!=last[0] || rgb[1]!=last[1] || rgb[2]!=last[2]) {
        memcpy(last,rgb,sizeof rgb);
        result=0x8000|srgb5(c.r)|(srgb5(c.g)<<5)|(srgb5(c.b)<<10);
    }
    return result;
}
#ifdef NDS_SCENE
#ifdef NDS_DIRECT
static u16 *surface=BG_GFX;
static bool top_drawn,geometry_active,hold_top;
volatile u32 ember_presented;
static bool backdrop_valid,plane_visible,plane_pending;
static bool plane_page[2];
static u16 *const back_pixels=BG_GFX+2*65536;
volatile u32 ember_plane_frames;
static Quad backdrop_quad;
static float backdrop_scale;
static u16 backdrop_file;
volatile u32 ember_bg_hits,ember_bg_ticks;
static u32 top_count[2];
static float top_scale[2];
typedef struct { int l,t,r,b; } Bounds;
static Bounds dirty,sub_clip={0,0,256,192};
static u32 bands[192/8];
static u32 band_mask(int left,int right) {
    return (UINT32_MAX<<(left/8)) & (UINT32_MAX>>((256-right)/8));
}
static void next_span(u32 *mask,int *left,int *right) {
    unsigned first=__builtin_ctz(*mask);
    u32 rest=*mask+ (1u<<first);
    *left=first*8;
    *right=rest?__builtin_ctz(rest)*8:256;
    *mask&=rest;
}
static bool partial;
volatile u32 ember_top_reused;
static void present_scene(void) {
    if (hold_top) {
        hold_top=false;
        return;
    }
    if (sprites) return;
    ember_presented++;
    if (plane_pending!=plane_visible) {
        if (plane_pending) bgShow(2);
        else bgHide(2);
        plane_visible=plane_pending;
    }
    if (plane_visible) ember_plane_frames++;
    bgSetMapBase(3,surface==BG_GFX?0:8);
    surface=surface==BG_GFX?BG_GFX+65536:BG_GFX;
}
#else
static u16 *surface=VRAM_A;
static void present_scene(void) {
    videoSetMode(surface==VRAM_A?MODE_FB0:MODE_FB3);
    surface=surface==VRAM_A?VRAM_D:VRAM_A;
}
#endif
#else
#define surface VRAM_A
#endif
static void begin_display(void) {
    videoSetMode(MODE_FB0);
    vramSetBankA(VRAM_A_LCD);
    vramSetBankB(VRAM_B_LCD);
#ifdef NDS_SCENE
    vramSetBankD(VRAM_D_LCD);
    vramSetBankE(VRAM_E_LCD);
    vramSetBankF(VRAM_F_LCD);
    vramSetBankG(VRAM_G_LCD);
#ifdef NDS_HARDWARE
    vramSetBankH(VRAM_H_LCD);
    vramSetBankI(VRAM_I_LCD);
    glInit();
    glEnable(GL_TEXTURE_2D);
    glViewport(0,0,255,191);
    glClearDepth(0x7fff);
    glMatrixMode(GL_MODELVIEW);
    glLoadIdentity();
    glMatrixMode(GL_PROJECTION);
#ifdef NDS_DIRECT
    videoSetMode(MODE_5_3D);
    vramSetBankA(VRAM_A_MAIN_BG);
    vramSetBankD(VRAM_D_MAIN_BG_0x06020000);
    bgInit(2,BgType_Bmp16,BgSize_B16_256x256,16,0);
    bgSetPriority(2,2);
    bgHide(2);
    bgInit(3,BgType_Bmp16,BgSize_B16_256x256,0,0);
    bgSetPriority(3,0);
    bgSetPriority(0,1);
    dmaFillHalfWords(0,BG_GFX,256*192*2);
#endif
#endif
#endif
    videoSetModeSub(MODE_5_2D);
    vramSetBankC(VRAM_C_SUB_BG);
    bgInitSub(3,BgType_Bmp16,BgSize_B16_256x256,0,0);
    lcdMainOnTop();
    video=true;
}
static void clear_display(void) {
#ifdef NDS_DIRECT
    plane_pending=false;
    top_drawn=false;
    geometry_active=false;
    sprite_overlay=false;
    BG_PALETTE[0]=solid(background);
#else
    u16 color=solid(background);
    dmaFillHalfWords(color,surface,256*192*2);
#endif
#ifdef NDS_HARDWARE
    sub_drawn=false;
#else
    dmaFillHalfWords(color,BG_GFX_SUB,256*192*2);
#endif
}
static int bound(int a,int b,int c) { return a<b?b:a>c?c:a; }
static u16 coverage(u32 id,int u,int v,int du,int dv,unsigned *alpha) {
    u16 color=0;
    unsigned hits=0;
    for (int j=1;j<=3;j+=2) for (int i=1;i<=3;i+=2) {
        u16 c=pixel(id,(u+du*i/4)>>12,(v+dv*j/4)>>12);
        if (c&0x8000) { hits++; color=c; }
    }
    *alpha=(*alpha*hits+2)/4;
    return color;
}
static int snap(float x) { return (int)(x+(x<0?-.5f:.5f)); }
static inline unsigned div31(unsigned value) { return value*2115u>>16; }

static ITCM_CODE void stream_quad(unsigned id,u16 *dst,int left,int top,int right,int bottom,
                        int u,int v,int du,int dv,bool clipped) {
    Sheet *p=&sheets[id-1];
    unsigned stride=(p->desc.width+15)/16,total=stride*((p->desc.height+15)/16);
    const u32 *map=coverage_map(p);
    u16 tile[256];
    for (int y=top;y<bottom;) {
        int next=y,sy=v;
        do { next++; sy+=dv; } while (next<bottom && (sy>>16)==(v>>16));
#ifdef NDS_DIRECT
        u32 active=UINT32_MAX;
        if (clipped) {
            active=0;
            for (int j=y/8;j<=(next-1)/8;j++) active|=bands[j];
            if (!active) { y=next; v=sy; continue; }
        }
#endif
        int sx=u;
        for (int x=left;x<right;) {
            int end=x,tx=sx;
            do { end++; tx+=du; } while (end<right && (tx>>16)==(sx>>16));
#ifdef NDS_DIRECT
            if (clipped && !(active&band_mask(x,end))) { x=end; sx=tx; continue; }
#endif
            bool blank=false;
            unsigned index=(v>>16)*stride+(sx>>16);
            if (map && !tile_state(map,index)) { x=end; sx=tx; continue; }
            if (!decode(p->file,index,total,tile,&blank)) {
                ember_failed++;
                return;
            }
            if (!blank) {
                int fy=v;
                for (int row=y;row<next;row++,fy+=dv) {
                    const u16 *src=tile+((fy>>12)&15)*16;
                    u16 *out=dst+row*256;
#ifdef NDS_DIRECT
                    if (clipped) {
                        u32 run=bands[row/8]&band_mask(x,end);
                        while (run) {
                            int l,r;
                            next_span(&run,&l,&r);
                            if (l<x) l=x;
                            if (r>end) r=end;
                            int fx=sx+du*(l-x);
                            for (int i=l;i<r;i++,fx+=du) {
                                u16 c=src[(fx>>12)&15];
                                if (c&0x8000) out[i]=c;
                            }
                        }
                        continue;
                    }
#endif
                    int fx=sx;
                    for (int i=x;i<end;i++,fx+=du) {
                        u16 c=src[(fx>>12)&15];
                        if (c&0x8000) out[i]=c;
                    }
                }
            }
            x=end;
            sx=tx;
        }
        y=next;
        v=sy;
    }
}

#ifdef NDS_HARDWARE
static inline __attribute__((always_inline)) void sub_span(u16 *out,int n,u16 c) {
    if ((uintptr_t)out&2) { *out++=c;n--; }
    u32 pair=c|((u32)c<<16);
    u32 *words=(u32*)out;
    while (n>=8) {
        words[0]=pair;words[1]=pair;words[2]=pair;words[3]=pair;
        words+=4;n-=8;
    }
    while (n>=2) { *words++=pair;n-=2; }
    if (n) *(u16*)words=c;
}
#ifdef NDS_DIRECT
#include "touch.h"
#else
#define touch_read(p) (*(p))
#define touch_pixel(p,c) (*(p)=(c))
#define touch_run sub_span
#endif
static ITCM_CODE __attribute__((noinline,optimize("O3"))) void sub_texture(unsigned id,int l,int t,int r,int b,
                                 int u,int v,int du,int dv,u16 tint,unsigned a) {
#ifdef NDS_DIRECT
    if (touch_target) {
        if (a==31 && r-l<=24 && b-t<=32 && mask_blit(id,l,t,r,b,u,v,du,dv,tint)) return;
        if (touch_blit(id,l,t,r,b,u,v,du,dv,tint,a)) return;
    }
#endif
    u16 pos[257];
    unsigned last=0,blend=0;
    for (int y=t;y<b;) {
        int next=y,sy=v;
        do { next++; sy+=dv; } while (next<b && (sy>>16)==(v>>16));
        int sx=u;
        for (int x=l;x<r;) {
            int end=x,tx=sx;
            do {
                pos[end++]=(tx>>12)&15;
                tx+=du;
            } while (end<r && (tx>>16)==(sx>>16));
            const u16 *tile=sheet_tile(id,sx>>12,v>>12);
            if (!tile) return;
            int fy=v;
            for (int j=y;j<next;j++,fy+=dv) {
                const u16 *row=tile+((fy>>12)&15)*16;
                u16 *dest=BG_GFX_SUB+j*256;
                if (a==31 && tint==0xffff) {
                    if (end-x>=8) {
                        unsigned i=pos[x],limit=pos[end-1];
                        u16 c=row[i];
                        while (i<limit && row[i+1]==c) i++;
                        if (i==limit) {
                            if (c&0x8000) touch_run(dest+x,end-x,c);
                            continue;
                        }
                    }
                    for (int k=x;k<end;) {
                        u16 c=row[pos[k]];
                        int lo=k++;
                        while (k<end && row[pos[k]]==c) k++;
                        if (!(c&0x8000)) continue;
                        if (k-lo>1) touch_run(dest+lo,k-lo,c);
                        else touch_pixel(dest+lo,c);
                    }
                    continue;
                }
                for (int k=x;k<end;k++) {
                    unsigned c=row[pos[k]];
                    if (!(c&0x8000)) continue;
                    unsigned old=a==31 ? 0 : touch_read(dest+k);
                    unsigned key=(old<<16)|c;
                    if (key!=last) {
                        last=key;
                        blend=0x8000;
                        for (unsigned shift=0;shift<15;shift+=5) {
                            unsigned val=div31(((c>>shift)&31)*((tint>>shift)&31));
                            blend|=div31(val*a+((old>>shift)&31)*(31-a)+15)<<shift;
                        }
                    }
                    touch_pixel(dest+k,blend);
                }
            }
            x=end; sx=tx;
        }
        y=next; v=sy;
    }
}
#endif

#ifdef NDS_DIRECT
static inline int sprite_eighths(float x) {
    u32 bits;
    memcpy(&bits,&x,4);
    if (!(bits<<1)) return 0;
    unsigned shift=147-((bits>>23)&255);
    if (shift<10 || shift>23 || ((bits<<1)&((2u<<shift)-1))) return INT32_MIN;
    int m=((bits&0x7fffff)|0x800000)>>shift;
    return bits>>31?-m:m;
}
static inline int sprite_uv(float f,unsigned width) {
    u32 bits;
    memcpy(&bits,&f,4);
    unsigned shift=138-((bits>>23)&255);
    if (shift>37) return f==0?0:(int)(f*width*4096);
    int m=((u64)((bits&0x7fffff)|0x800000)*width)>>shift;
    return bits>>31?-m:m;
}
static inline int sprite_snap(int x,int scale16) {
    int v=x*scale16;
    return (v>>19)+((v&524287)>=262144+(v<0));
}
static inline bool near_half(int x,int scale16) {
    return abs(((x*scale16)&524287)-262144)<=abs(x)/2+128;
}
static int sprite_scale;
static inline u32 sprite_bits(float x) {
    u32 bits;
    memcpy(&bits,&x,4);
    return bits;
}
static inline unsigned sprite_channel(float f) {
    u32 bits=sprite_bits(f);
    if ((s32)bits<0 || bits<0x3c800000) return 0;
    if (bits>=0x3f800000) return 31;
    unsigned shift=150-(bits>>23);
    return (((bits&0x7fffff)|0x800000)*31+(1u<<(shift-1)))>>shift;
}
static inline int snap_tenth(int x) {
    return (x + (x < 0 ? -5 : 5)) / 10;
}
static inline __attribute__((always_inline)) void quad_bounds(const Quad *q,int *x0,int *y0,int *x1,int *y1) {
    int x=sprite_eighths(q->pos.x),y=sprite_eighths(q->pos.y);
    int w=sprite_eighths(q->size.x),h=sprite_eighths(q->size.y);
    if (sprite_bits(scale)==0x3f4ccccdu && x!=INT32_MIN && y!=INT32_MIN && w!=INT32_MIN && h!=INT32_MIN) {
        *x0=snap_tenth(x); *y0=snap_tenth(y);
        *x1=snap_tenth(x+w); *y1=snap_tenth(y+h);
    } else if (x==INT32_MIN || y==INT32_MIN || w==INT32_MIN || h==INT32_MIN || !sprite_scale ||
        (sprite_bits(scale)!=0x3f800000 && (near_half(x,sprite_scale) || near_half(y,sprite_scale) ||
          near_half(x+w,sprite_scale) || near_half(y+h,sprite_scale)))) {
        *x0=snap(q->pos.x*scale);
        *y0=snap(q->pos.y*scale);
        *x1=snap((q->pos.x+q->size.x)*scale);
        *y1=snap((q->pos.y+q->size.y)*scale);
    } else {
        *x1=sprite_snap(x+w,sprite_scale);
        *y1=sprite_snap(y+h,sprite_scale);
        *x0=sprite_snap(x,sprite_scale);
        *y0=sprite_snap(y,sprite_scale);
    }
}
static u32 page_bounds[2][16384/sizeof(Quad)],draw_bounds;
static inline u32 pack_bounds(unsigned l,unsigned t,unsigned r,unsigned b) {
    return l<r && t<b ? l|(t<<8)|((r-1)<<16)|((b-1)<<24) : 0;
}
static inline bool intersects(u32 packed,Bounds box) {
    return (int)(packed&255)<box.r && (int)((packed>>8)&255)<box.b &&
           (int)((packed>>16)&255)>=box.l && (int)(packed>>24)>=box.t;
}

static inline u16 tile_coverage(const u16 *tile,int u,int v,int du,int dv,unsigned *alpha) {
    unsigned l=((u+du/4)>>12)&15,r=((u+du*3/4)>>12)&15;
    unsigned t=((v+dv/4)>>8)&240,b=((v+dv*3/4)>>8)&240;
    unsigned a=tile[t+l],c=tile[t+r],d=tile[b+l],e=tile[b+r];
    unsigned hits=(a>>15)+(c>>15)+(d>>15)+(e>>15);
    *alpha=(*alpha*hits+2)/4;
    return e>>15?e:d>>15?d:c>>15?c:a>>15?a:0;
}
#endif
static ITCM_CODE void draw_quad(const Quad *q) {
    if (q->texture>count || q->size.x<=0 || q->size.y<=0) return;
#ifdef NDS_DIRECT
    int x0,y0,w,h;
    if (q->flags&4) {
        quad_bounds(q,&x0,&y0,&w,&h);
        w-=x0; h-=y0;
    } else {
        y0=snap(q->pos.y*scale);
        if (partial && y0>=dirty.b) return;
        h=snap((q->pos.y+q->size.y)*scale)-y0;
        if (partial && y0+h<=dirty.t) return;
        x0=snap(q->pos.x*scale);
        w=snap((q->pos.x+q->size.x)*scale)-x0;
    }
#else
    int x0=snap(q->pos.x*scale),y0=snap(q->pos.y*scale);
    int h=snap((q->pos.y+q->size.y)*scale)-y0;
    int w=snap((q->pos.x+q->size.x)*scale)-x0;
#endif
    if (w<=0 || h<=0) return;
    int l=0,r=256,t=0,b=192;
    if (q->clip[2] || q->clip[3]) {
        l=bound(q->clip[0]*scale,0,r);
        t=bound(q->clip[1]*scale,0,b);
        r=bound((q->clip[0]+q->clip[2])*scale,l,r);
        b=bound((q->clip[1]+q->clip[3])*scale,t,b);
    }
#ifdef NDS_DIRECT
    if (!(q->flags&4)) {
        l=bound(dirty.l,l,r); t=bound(dirty.t,t,b);
        r=bound(dirty.r,l,r); b=bound(dirty.b,t,b);
    } else {
        l=bound(sub_clip.l,l,r); t=bound(sub_clip.t,t,b);
        r=bound(sub_clip.r,l,r); b=bound(sub_clip.b,t,b);
    }
#endif
    int x1=bound(x0+w,l,r),y1=bound(y0+h,t,b);
    int left=bound(x0,l,r),top=bound(y0,t,b);
    if (left>=x1 || top>=y1) return;
#ifdef NDS_DIRECT
    if (q->flags&4) draw_bounds=pack_bounds(left,top,x1,y1);
    if (partial && !(q->flags&4)) {
        u32 mask=band_mask(left,x1);
        int band=top/8;
        while (band<=(y1-1)/8 && !(bands[band]&mask)) band++;
        if (band>(y1-1)/8) return;
    }
#endif
    u16 *dst=q->flags&4?BG_GFX_SUB:surface;
    u16 tint=solid(q->color);
    unsigned opacity=q->flags&1?31:channel(q->color.a);
    int u=0,v=0,du=0,dv=0;
    if (q->texture) {
        Desc *d=&sheets[q->texture-1].desc;
#ifdef NDS_DIRECT
        if ((q->flags&4) && !(d->width&(d->width-1)) && !(d->height&(d->height-1))) {
            bool full=!((sprite_bits(q->uv[0])|sprite_bits(q->uv[1])|sprite_bits(q->uv[2])|sprite_bits(q->uv[3]))<<1);
            u=sprite_uv(q->uv[0],d->width); v=sprite_uv(q->uv[1],d->height);
            du=div32(sprite_uv(full?1:q->uv[2],d->width)-u,w);
            dv=div32(sprite_uv(full?1:q->uv[3],d->height)-v,h);
        } else
#endif
        {
            bool full=!q->uv[0]&&!q->uv[1]&&!q->uv[2]&&!q->uv[3];
            u=q->uv[0]*d->width*4096; v=q->uv[1]*d->height*4096;
            du=((full?1:q->uv[2])*d->width*4096-u)/w;
            dv=((full?1:q->uv[3])*d->height*4096-v)/h;
        }
    }
    bool filter=!(q->flags&1) && w<=12 && h<=14 && (du>4096 || dv>4096);
    if (filter) ember_filtered++;
#ifdef NDS_HARDWARE
    if (q->texture && (q->flags&7)==4 && !filter && u>=0 && v>=0 && du>0 && dv>0
#ifdef NDS_SCENE
        && !dynamic_pixels[q->texture-1]
#endif
    ) {
        Desc *d=&sheets[q->texture-1].desc;
        int right=(u+du*(x1-1-x0)+du/2)>>12,bottom=(v+dv*(y1-1-y0)+dv/2)>>12;
        if (right<d->width && bottom<d->height) {
            sub_texture(q->texture,left,top,x1,y1,u+du*(left-x0)+du/2,v+dv*(top-y0)+dv/2,du,dv,tint,opacity);
            return;
        }
    }
#endif
#ifdef NDS_DIRECT
    if ((q->flags&4) && touch_target) {
        if (!q->texture && !(q->flags&2)) {
            for (int j=top;j<y1;j++) {
                if (opacity==31) touch_run(BG_GFX_SUB+j*256+left,x1-left,tint);
                else touch_mix(BG_GFX_SUB+j*256+left,x1-left,tint,opacity);
            }
            return;
        }
        if (filter && !(q->flags&2)) {
            const u16 *cell=NULL;
            if (du>0 && dv>0 && u>=0 && v>=0 && !dynamic_pixels[q->texture-1]) {
                int sx=(u+du*(left-x0)+du/4)>>12,sy=(v+dv*(top-y0)+dv/4)>>12;
                int ex=(u+du*(x1-1-x0)+du*3/4)>>12,ey=(v+dv*(y1-1-y0)+dv*3/4)>>12;
                Desc *d=&sheets[q->texture-1].desc;
                if (ex<d->width && ey<d->height && (sx>>4)==(ex>>4) && (sy>>4)==(ey>>4))
                    cell=sheet_tile(q->texture,sx,sy);
            }
            for (int j=top;j<y1;j++) for (int i=left;i<x1;i++) {
                unsigned a=opacity;
                int x=u+du*(i-x0),y=v+dv*(j-y0);
                u16 c=cell?tile_coverage(cell,x,y,du,dv,&a):coverage(q->texture,x,y,du,dv,&a);
                if (!(c&0x8000)) continue;
                u16 *p=BG_GFX_SUB+j*256+i;
                if (a==31 && (c==0xffff || tint==0xffff)) {
                    touch_pixel(p,c==0xffff?tint:c);
                    continue;
                }
                unsigned old=a==31?0:touch_read(p),value=0x8000;
                for (int k=0;k<15;k+=5) {
                    unsigned t=div31(((c>>k)&31)*((tint>>k)&31));
                    value|=div31(t*a+((old>>k)&31)*(31-a)+15)<<k;
                }
                touch_pixel(p,value);
            }
            return;
        }
        touch_overflow=true;
        return;
    }
#endif
    const u16 *patch=NULL;
    bool tiled=false;
    if (q->texture && !filter && opacity==31 && !(q->flags&3) &&
        u>=0 && v>=0 && du>0 && dv>0
#ifdef NDS_SCENE
        && !dynamic_pixels[q->texture-1]
#endif
    ) {
        int right=(u+du*(w-1)+du/2)>>12,bottom=(v+dv*(h-1)+dv/2)>>12;
        Desc *d=&sheets[q->texture-1].desc;
        if (right<d->width && bottom<d->height) {
            if ((right>>4)==(u>>16) && (bottom>>4)==(v>>16))
                patch=sheet_tile(q->texture,u>>12,v>>12);
            else tiled=tint==0xffff;
        }
    }
    if (tiled && x1-left>=128 && y1-top>=48) {
        bool clipped=false;
#ifdef NDS_DIRECT
        if (partial && !(q->flags&4)) {
            u32 mask=band_mask(left,x1);
            for (int j=top/8;j<=(y1-1)/8;j++)
                if ((bands[j]&mask)!=mask) { clipped=true; break; }
        }
#endif
        stream_quad(q->texture,dst,left,top,x1,y1,
                    u+du*(left-x0)+du/2,v+dv*(top-y0)+dv/2,du,dv,clipped);
        return;
    }
    unsigned last=65536,blend=0;
    for (int y=top;y<y1;y++) {
#ifdef NDS_DIRECT
        bool clipped=partial && !(q->flags&4);
        u32 runs=clipped?bands[y/8]&band_mask(left,x1):0;
        if (clipped && !runs) continue;
        do {
#endif
        int start=left,end=x1;
#ifdef NDS_DIRECT
        if (runs) {
            next_span(&runs,&start,&end);
            if (start<left) start=left;
            if (end>x1) end=x1;
        }
#endif
        if (tiled) {
            int sy=(v+dv*(y-y0)+dv/2)>>12;
            int sx=u+du*(start-x0)+du/2;
            for (int x=start;x<end;) {
                int column=sx>>16;
                const u16 *tile=sheet_tile(q->texture,sx>>12,sy);
                if (!tile) return;
                const u16 *row=tile+(sy&15)*16;
                do {
                    u16 c=row[(sx>>12)&15];
                    if (c&0x8000) dst[y*256+x]=c;
                    x++;
                    sx+=du;
                } while (x<end && (sx>>16)==column);
            }
            continue;
        }
        if (patch) {
            const u16 *row=patch+(((v+dv*(y-y0)+dv/2)>>12)&15)*16;
            int sx=u+du*(start-x0)+du/2;
            for (int x=start;x<end;x++,sx+=du) {
                u16 c=row[(sx>>12)&15];
                if (!(c&0x8000)) continue;
                if (c==0xffff || tint==0xffff) dst[y*256+x]=c&tint;
                else {
                    unsigned value=0x8000;
                    for (int k=0;k<15;k+=5)
                        value|=div31(((c>>k)&31)*((tint>>k)&31))<<k;
                    dst[y*256+x]=value;
                }
            }
            continue;
        }
        if (!q->texture && opacity==31 && !(q->flags&2)) {
            u16 *row=dst+y*256;
            if (end-start>=64) dmaFillHalfWords(tint,row+start,(end-start)*2);
            else for (int x=start;x<end;x++) row[x]=tint;
            continue;
        }
        const u16 *row=NULL;
        int column=-1, sy=v+dv*(y-y0), sampleY=(sy+dv/2)>>12;
        int sx=u+du*(start-x0);
        for (int x=start;x<end;x++,sx+=du) {
            unsigned alpha=opacity;
            u16 src=0xffff;
            if (filter) src=coverage(q->texture,sx,sy,du,dv,&alpha);
            else if (q->texture) {
                int sampleX=(sx+du/2)>>12;
                unsigned id=q->texture-1;
                if ((unsigned)sampleX>=sheets[id].desc.width ||
                    (unsigned)sampleY>=sheets[id].desc.height) src=0;
#ifdef NDS_SCENE
                else if (dynamic_pixels[id])
                    src=dynamic_pixels[id][sampleY*sheets[id].desc.width+sampleX];
#endif
                else {
                    if (column!=sampleX/16) {
                        const u16 *tile=sheet_tile(id+1,sampleX,sampleY);
                        if (!tile) return;
                        column=sampleX/16;
                        row=tile+(sampleY&15)*16;
                    }
                    src=row[sampleX&15];
                }
            }
            if (!(src&0x8000) && !(q->flags&1)) continue;
            u16 *p=dst+y*256+x;
            if (alpha==31 && !(q->flags&2) && (src==0xffff || tint==0xffff)) {
                *p=src&tint;
                continue;
            }
            unsigned val=0x8000,old=*p;
#ifdef NDS_DIRECT
            if (plane_pending && !old && dst==surface) old=back_pixels[y*256+x];
#endif
            if (tint==0xffff && !(q->flags&2)) {
                unsigned rb=(src&0x7c1f)*alpha+(old&0x7c1f)*(31-alpha)+0x3c0f;
                unsigned g=((src>>5)&31)*alpha+((old>>5)&31)*(31-alpha)+15;
                *p=0x8000|div31(rb&1023)|(div31(g)<<5)|(div31(rb>>10)<<10);
                continue;
            }
            if (!q->texture && old==last) { *p=blend; continue; }
            for (int k=0;k<15;k+=5) {
                unsigned c=div31(((src>>k)&31)*((tint>>k)&31));
                c=div31(c*alpha+((old>>k)&31)*(q->flags&2?31:31-alpha)+15);
                val|=(c>31?31:c)<<k;
            }
            if (!q->texture) { last=old; blend=val; }
            *p=val;
        }
#ifdef NDS_DIRECT
        } while (runs);
#endif
    }
}
#ifdef NDS_HARDWARE
static ITCM_CODE __attribute__((noinline,target("arm"))) bool same_quads(const void *p,const void *q,u32 n) {
    u32 blocks=n*sizeof(Quad)/16;
    if (blocks) {
        __asm__ volatile(
            "1: ldmia %0!, {r3-r6}\n"
            "   ldmia %1!, {r7-r10}\n"
            "   cmp r3, r7\n"
            "   cmpeq r4, r8\n"
            "   cmpeq r5, r9\n"
            "   cmpeq r6, r10\n"
            "   bne 2f\n"
            "   subs %2, %2, #1\n"
            "   bne 1b\n"
            "2:"
            : "+&r"(p), "+&r"(q), "+&r"(blocks)
            :
            : "r3","r4","r5","r6","r7","r8","r9","r10","cc","memory");
    }
    return !blocks && (!(n&1) || !memcmp(p,q,8));
}
#ifdef NDS_DIRECT
static ITCM_CODE bool invalidate_tiles(const Quad *q,int l,int t,int r,int b) {
    if (!q->texture || q->texture>count || (q->flags&3) || r-l<128 || b-t<48) return false;
    Sheet *p=&sheets[q->texture-1];
    int x0=snap(q->pos.x*scale),y0=snap(q->pos.y*scale);
    int w=snap((q->pos.x+q->size.x)*scale)-x0,h=snap((q->pos.y+q->size.y)*scale)-y0;
    int u=q->uv[0]*p->desc.width*4096,v=q->uv[1]*p->desc.height*4096;
    int du=(q->uv[2]*p->desc.width*4096-u)/w,dv=(q->uv[3]*p->desc.height*4096-v)/h;
    if (u<0 || v<0 || du<=0 || dv<=0 ||
        ((u+du*(w-1)+du/2)>>12)>=p->desc.width ||
        ((v+dv*(h-1)+dv/2)>>12)>=p->desc.height) return false;
    u+=du*(l-x0)+du/2;
    v+=dv*(t-y0)+dv/2;
    unsigned first=u>>16,last=(u+du*(r-l-1))>>16;
    u32 offsets[32];
    const u32 *map=coverage_map(p);
    if (last-first>=32) return false;
    unsigned stride=(p->desc.width+15)/16;
    for (int y=t;y<b;) {
        int next=y,sy=v;
        do { next++; sy+=dv; } while (next<b && (sy>>16)==(v>>16));
        unsigned pos=12+4*((v>>16)*stride+first),bytes=4*(last-first+1);
        if (!map) {
            if (!nitroromReadFile(nitroromGetSelf(),p->file,pos,offsets,bytes)) return false;
            progress.bytes+=bytes;
        }
        u32 mask=0;
        int sx=u;
        for (int x=l;x<r;) {
            int end=x,tx=sx;
            do { end++; tx+=du; } while (end<r && (tx>>16)==(sx>>16));
            if (map?tile_state(map,(v>>16)*stride+(sx>>16)):offsets[(sx>>16)-first])
                mask|=band_mask(x,end);
            x=end;
            sx=tx;
        }
        for (int j=y/8;j<=(next-1)/8;j++) bands[j]|=mask;
        y=next;
        v=sy;
    }
    return true;
}
static ITCM_CODE bool backdrop(const Quad *q,u32 n) {
    if (geometry_active || !n || !q->texture || q->texture>count ||
        dynamic_pixels[q->texture-1] || q->flags || q->color.a<1 ||
        q->size.x*scale<240 || q->size.y*scale<128) return false;
    for (unsigned i=1;i<n;i++) if (q[i].layer<q->layer) return false;
    u32 start=tickGetCount();
    u16 file=sheets[q->texture-1].file;
    int shift=0;
    bool same=backdrop_valid && backdrop_file==file && backdrop_scale==scale;
    if (same && q->pos.x!=backdrop_quad.pos.x && !q->clip[2] && !q->clip[3]) {
        Quad moved=backdrop_quad;
        moved.pos.x=q->pos.x;
        int old=snap(backdrop_quad.pos.x*scale),now=snap(q->pos.x*scale);
        int delta=now-old;
        if (!memcmp(&moved,q,sizeof moved) && delta>=-32 && delta<=32 &&
            snap((q->pos.x+q->size.x)*scale)-snap((backdrop_quad.pos.x+q->size.x)*scale)==delta)
            shift=delta;
    }
    if (plane_visible) return false;
    if (!same || (!shift && memcmp(&backdrop_quad,q,sizeof *q))) {
        static Quad candidate;
        if (partial && memcmp(&candidate,q,sizeof *q)) {
            candidate=*q;
            return false;
        }
        bool clipped=partial;
        Bounds bounds=dirty;
        partial=false;
        dirty=(Bounds){0,0,256,192};
        vramSetBankB(VRAM_B_MAIN_BG_0x06040000);
        u16 *page=surface;
        surface=back_pixels;
        dmaFillHalfWords(0,surface,256*192*2);
        unsigned failures=ember_failed;
        draw_quad(q);
        surface=page;
        partial=clipped;
        dirty=bounds;
        backdrop_quad=*q;
        backdrop_file=file;
        backdrop_scale=scale;
        backdrop_valid=true;
        if (ember_failed!=failures) {
            backdrop_scale=0;
            return false;
        }
    } else ember_bg_hits++;
    if (!partial && !shift) dmaCopyWords(3,back_pixels,surface,256*192*2);
    else for (int y=dirty.t;y<dirty.b;y++) {
        u32 mask=partial?bands[y/8]:UINT32_MAX;
        while (mask) {
            int l,r;
            next_span(&mask,&l,&r);
            if (l<dirty.l) l=dirty.l;
            if (r>dirty.r) r=dirty.r;
            if (l<shift) l=shift;
            if (r>256+shift) r=256+shift;
            if (l<r) dmaCopyHalfWords(3,back_pixels+y*256+(l-shift),surface+y*256+l,(r-l)*2);
        }
    }
    if (shift) {
        Bounds bounds=dirty;
        if (shift>0) dirty.r=bound(shift,dirty.l,dirty.r);
        else dirty.l=bound(256+shift,dirty.l,dirty.r);
        if (dirty.l<dirty.r) draw_quad(q);
        dirty=bounds;
    }
    ember_bg_ticks+=tickGetCount()-start;
    return true;
}
static void invalidate_quad(const Quad *q) {
    int l=bound(snap(q->pos.x*scale),0,256),t=bound(snap(q->pos.y*scale),0,192);
    int r=bound(snap((q->pos.x+q->size.x)*scale),0,256);
    int b=bound(snap((q->pos.y+q->size.y)*scale),0,192);
    if (r<=l || b<=t) return;
    if (l<dirty.l) dirty.l=l;
    if (t<dirty.t) dirty.t=t;
    if (r>dirty.r) dirty.r=r;
    if (b>dirty.b) dirty.b=b;
    if (!invalidate_tiles(q,l,t,r,b))
        for (int i=t/8;i<=(b-1)/8;i++) bands[i]|=band_mask(l,r);
}
static ITCM_CODE bool covers_screen(const Quad *q) {
    if (q->flags || q->color.a<1 || q->clip[2] || q->clip[3] ||
        q->size.x*scale<255 || q->size.y*scale<191 || q->texture>count) return false;
    int x=snap(q->pos.x*scale),y=snap(q->pos.y*scale);
    int w=snap((q->pos.x+q->size.x)*scale)-x,h=snap((q->pos.y+q->size.y)*scale)-y;
    if (x>0 || y>0 || x+w<256 || y+h<192) return false;
    if (!q->texture) return true;
    if (dynamic_pixels[q->texture-1]) return false;
    Sheet *p=&sheets[q->texture-1];
    const u32 *map=coverage_map(p);
    if (!map) return false;
    int u=q->uv[0]*p->desc.width*4096,v=q->uv[1]*p->desc.height*4096;
    int du=(q->uv[2]*p->desc.width*4096-u)/w,dv=(q->uv[3]*p->desc.height*4096-v)/h;
    if (du<=0 || dv<=0 || u<0 || v<0) return false;
    u+=du/2-x*du;
    v+=dv/2-y*dv;
    int right=(u+255*du)>>12,bottom=(v+191*dv)>>12;
    if (right>=p->desc.width || bottom>=p->desc.height) return false;
    int stride=(p->desc.width+15)/16;
    for (int j=v>>16;j<=bottom/16;j++)
        for (int i=u>>16;i<=right/16;i++)
            if (tile_state(map,j*stride+i)!=2) return false;
    return true;
}
static ITCM_CODE void occlude(const Quad *q) {
    if (q->flags || q->color.a<1 || q->clip[2] || q->clip[3] ||
        q->size.x*scale<32 || q->size.y*scale<16 || q->texture>count) return;
    int x=snap(q->pos.x*scale),y=snap(q->pos.y*scale);
    int w=snap((q->pos.x+q->size.x)*scale)-x,h=snap((q->pos.y+q->size.y)*scale)-y;
    int l=(bound(x,0,256)+7)/8,t=(bound(y,0,192)+7)/8;
    int r=bound(x+w,0,256)/8,b=bound(y+h,0,192)/8;
    if (l>=r || t>=b) return;
    if (!q->texture) {
        for (int j=t;j<b;j++) bands[j]&=~band_mask(l*8,r*8);
        return;
    }
    Sheet *p=&sheets[q->texture-1];
    const u32 *map=coverage_map(p);
    if (!map) return;
    int u=q->uv[0]*p->desc.width*4096,v=q->uv[1]*p->desc.height*4096;
    int du=(q->uv[2]*p->desc.width*4096-u)/w,dv=(q->uv[3]*p->desc.height*4096-v)/h;
    if (du<=0 || dv<=0 || u<0 || v<0 ||
        ((u+du*(w-1)+du/2)>>12)>=p->desc.width ||
        ((v+dv*(h-1)+dv/2)>>12)>=p->desc.height) return;
    int stride=(p->desc.width+15)/16;
    for (int j=t;j<b;j++) {
        int sy=v+dv*(j*8-y)+dv/2;
        u32 bits=bands[j]&band_mask(l*8,r*8);
        while (bits) {
            int i=__builtin_ctz(bits);
            bits&=bits-1;
            int sx=u+du*(i*8-x)+du/2;
            bool opaque=true;
            for (int a=sy>>16;a<=(sy+7*dv)>>16 && opaque;a++)
                for (int c=sx>>16;c<=(sx+7*du)>>16;c++)
                    if (tile_state(map,a*stride+c)!=2) { opaque=false; break; }
            if (opaque) bands[j]&=~(1u<<i);
        }
    }
}
static bool reuse_top(const Quad *q,u32 n,bool isolated) {
    unsigned page=surface!=BG_GFX;
    dirty=(Bounds){0,0,256,192};
    partial=false;
    if (top_drawn) { top_count[page]=0; return false; }
    top_drawn=true;
    bool cache=isolated && n<=32768/sizeof *q;
    for (u32 i=0;cache && i<n;i++)
        if (q[i].texture && q[i].texture<=count && dynamic_pixels[q[i].texture-1]) cache=false;
    u16 *saved=surface+256*192;
    if (cache && n==top_count[page] && scale==top_scale[page] &&
        same_quads(saved,q,n)) return true;
    if (cache && plane_page[page]==plane_page[!page] && n==top_count[!page] && scale==top_scale[!page]) {
        u16 *front=page?BG_GFX:BG_GFX+65536;
        if (same_quads(front+256*192,q,n)) {
            dmaCopyWords(3,front,surface,256*192*2+n*sizeof *q);
            top_count[page]=n;
            top_scale[page]=scale;
            return true;
        }
    }
    if (cache && top_count[page] && scale==top_scale[page]) {
        const Quad *old=(const Quad *)saved;
        u32 a=0,b=top_count[page],c=n;
        while (a<b && a<c && !memcmp(old+a,q+a,sizeof *q)) a++;
        if (a==b && a==c) return true;
        while (b>a && c>a && !memcmp(old+b-1,q+c-1,sizeof *q)) { b--; c--; }
        dirty=(Bounds){256,192,0,0};
        partial=true;
        memset(bands,0,sizeof bands);
        for (;a<b && a<c;a++) {
            if (!memcmp(old+a,q+a,sizeof *q)) continue;
            invalidate_quad(old+a);
            invalidate_quad(q+a);
        }
        for (u32 i=a;i<b;i++) invalidate_quad(old+i);
        for (u32 i=a;i<c;i++) invalidate_quad(q+i);
        if (dirty.r-dirty.l>=128 && dirty.b-dirty.t>=48) {
            bool sorted=true;
            for (u32 i=1;i<top_count[page];i++) if (old[i].layer<old[i-1].layer) { sorted=false; break; }
            for (u32 i=1;i<n;i++) if (q[i].layer<q[i-1].layer) { sorted=false; break; }
            if (sorted) for (u32 i=c;i<n;i++) occlude(q+i);
        }
    }
    top_count[page]=cache?n:0;
    if (cache) {
        top_scale[page]=scale;
        swiCopy(q,saved,COPY_MODE_WORD|(n*sizeof *q/4));
    }
    if (dirty.l>=dirty.r || dirty.t>=dirty.b) return true;
    if (!partial)
        dmaFillHalfWords(0,surface+256*dirty.t,256*(dirty.b-dirty.t)*2);
    else
        for (int y=dirty.t;y<dirty.b;y++) {
            u32 mask=bands[y/8];
            while (mask) {
                int l,r;
                next_span(&mask,&l,&r);
                l=bound(dirty.l,l,r);
                r=bound(dirty.r,l,r);
                if (l<r) dmaFillHalfWords(0,surface+y*256+l,(r-l)*2);
            }
        }
    return false;
}
#endif
static bool sub_fill(const Quad *q) {
    return !q->texture && !(q->flags&2) && ((q->flags&1) || q->color.a==1) &&
           !q->clip[2] && !q->clip[3];
}
static ITCM_CODE __attribute__((optimize("O3"))) bool sub_panels(const Quad *q,unsigned n) {
    if (!n || !sub_fill(q) || q->pos.x!=0 || q->pos.y!=0 ||
        snap(q->size.x*scale)<256 || snap(q->size.y*scale)<192) return false;
    for (unsigned i=1;i<n;i++) if (q[i].layer<q[i-1].layer) return false;
#ifdef NDS_DIRECT
    u32 *save=touch_target && n<=16384/sizeof(Quad) ? page_bounds[!touch_front] : NULL;
#endif
    while (n) {
        if (!sub_fill(q)) {
#ifdef NDS_DIRECT
            draw_bounds=0;
#endif
            draw_quad(q++); n--;
#ifdef NDS_DIRECT
            if (save) *save++=draw_bounds;
#endif
            continue;
        }
        struct Box { u16 l,t,r,b,c; } box[32];
        int first=192;
        unsigned k=0;
        while (k<32 && k<n && sub_fill(q+k)) {
            const Quad *p=q+k;
            struct Box *a=box+k++;
#ifdef NDS_DIRECT
            int x0,y0,x1,y1;
            quad_bounds(p,&x0,&y0,&x1,&y1);
            a->l=bound(x0,0,256); a->r=bound(x1,0,256);
            a->t=bound(y0,0,192); a->b=bound(y1,0,192);
#else
            a->l=bound(snap(p->pos.x*scale),0,256);
            a->t=bound(snap(p->pos.y*scale),0,192);
            a->r=bound(snap((p->pos.x+p->size.x)*scale),0,256);
            a->b=bound(snap((p->pos.y+p->size.y)*scale),0,192);
#endif
            a->c=solid(p->color);
#ifdef NDS_DIRECT
            if (touch_target) a->c=touch_index(a->c);
            if (save) *save++=pack_bounds(a->l,a->t,a->r,a->b);
#endif
            if (a->t<first) first=a->t;
        }
        for (int y=first;y<192;) {
            int end=192;
            const struct Box *active[32];
            unsigned count=0;
            for (unsigned i=k;i>0;) {
                const struct Box *a=box+--i;
                if (a->b<=y) continue;
                if (a->t>y) {
                    if (a->t<end) end=a->t;
                    continue;
                }
                if (a->b<end) end=a->b;
                if (a->l<a->r) active[count++]=a;
            }
            if (!count) { y=end; continue; }
            for (int x=0;x<256;) {
                int next=256,color=-1;
                for (unsigned i=0;i<count;i++) {
                    const struct Box *a=active[i];
                    if (a->r<=x) continue;
                    if (a->l<=x) {
                        color=a->c;
                        if (a->r<next) next=a->r;
                        break;
                    }
                    if (a->l<next) next=a->l;
                }
#ifdef NDS_DIRECT
                if (touch_target) {
                    if (color>=0) touch_rect(x,next,y,end,color);
                } else
#endif
                if (color>=0) for (int j=y;j<end;j++) {
                    u16 *line=BG_GFX_SUB+j*256;
                    if (next-x>=32) dmaFillHalfWords(color,line+x,(next-x)*2);
                    else for (int u=x;u<next;u++) line[u]=color;
                }
                x=next;
            }
            y=end;
        }
        q+=k; n-=k;
    }
    return true;
}
#ifdef NDS_DIRECT
static struct {
    Quad quads[16384/sizeof(Quad)];
    unsigned count,colors;
    float scale;
} previous_panel;
volatile u32 panel_reuse,panel_cached,panel_replays;
static void panel_discard(void) {
    previous_panel.count=0;
}
static void include_quad(Bounds *box,const Quad *p) {
    int l,t,r,b;
    quad_bounds(p,&l,&t,&r,&b);
    if (l<box->l) box->l=l;
    if (t<box->t) box->t=t;
    if (r>box->r) box->r=r;
    if (b>box->b) box->b=b;
}
typedef struct { Bounds rect[4]; unsigned count; } SubChanges;
static bool panel_match(const Quad *q,unsigned n,const Quad *old,unsigned m,SubChanges *changes) {
    if (!n || !m || n>m+20 || m>n+20 || memcmp(q,old,sizeof *q)) return false;
    changes->count=0;
    for (unsigned i=1;i<n;i++) if (q[i].layer<q[i-1].layer) return false;
    u32 *bounds=page_bounds[!touch_front];
    if (m!=n) {
        unsigned first=1,left=m,right=n;
        while (first<left && first<right && !memcmp(q+first,old+first,sizeof *q)) first++;
        while (first<left && first<right && !memcmp(q+right-1,old+left-1,sizeof *q)) {
            left--;
            right--;
        }
        if (right-first>68 || left-first>68) return false;
        Bounds box={256,192,0,0};
        for (unsigned k=first;k<left;k++) include_quad(&box,old+k);
        for (unsigned k=first;k<right;k++) include_quad(&box,q+k);
        box=(Bounds){bound(box.l,0,256),bound(box.t,0,192),bound(box.r,0,256),bound(box.b,0,192)};
        if (box.r>box.l && box.b>box.t && (box.r-box.l)*(box.b-box.t)>5120) return false;
        memmove(bounds+right,bounds+left,(n-right)*sizeof *bounds);
        for (unsigned k=first;k<right;k++) {
            Bounds b={256,192,0,0};
            include_quad(&b,q+k);
            bounds[k]=pack_bounds(bound(b.l,0,256),bound(b.t,0,192),bound(b.r,0,256),bound(b.b,0,192));
        }
        changes->rect[0]=box;
        changes->count=1;
        return true;
    }
    for (unsigned i=1;i<n;i++) {
        const Quad *prior=old+i;
        if (!memcmp(prior,q+i,sizeof *q)) continue;
        Bounds box={256,192,0,0};
        include_quad(&box,q+i);
        bounds[i]=pack_bounds(bound(box.l,0,256),bound(box.t,0,192),bound(box.r,0,256),bound(box.b,0,192));
        include_quad(&box,prior);
        unsigned j=0;
        for (;j<changes->count;j++) {
            Bounds *r=changes->rect+j;
            if (r->r<box.l || r->b<box.t || r->l>box.r || r->t>box.b) continue;
            include_quad(r,prior);
            include_quad(r,q+i);
            break;
        }
        if (j==changes->count) {
            if (j==4) return false;
            changes->rect[changes->count++]=box;
        }
        Bounds r=changes->rect[j];
        if (r.r-r.l>192 || r.b-r.t>64 || (r.r-r.l)*(r.b-r.t)>4096) return false;
    }
    return true;
}
static bool panel_restore(const Quad *q,unsigned n,const SubChanges *changes,unsigned colors) {
    for (unsigned i=1;i<colors;i++) touch_index(touch_palette[i]);
    for (unsigned k=0;k<changes->count;k++) {
        Bounds box=changes->rect[k];
        sub_clip=(Bounds){bound(box.l,0,256),bound(box.t,0,192),bound(box.r,0,256),bound(box.b,0,192)};
        if (sub_clip.l<sub_clip.r && sub_clip.t<sub_clip.b)
            for (unsigned j=0;j<n;j++)
                if (intersects(page_bounds[!touch_front][j],sub_clip)) draw_quad(q+j);
        sub_clip=(Bounds){0,0,256,192};
        panel_replays++;
    }
    if (touch_overflow) return false;
    panel_reuse++;
    return true;
}
#endif
static bool uses_texture(const Quad *q,unsigned n,u64 id) {
    for (unsigned i=0;i<n;i++) if (q[i].texture==id) return true;
    return false;
}
static __attribute__((noinline,optimize("O3"))) void panel_copy(void *dst,const void *src,unsigned n) {
    u32 *out=__builtin_assume_aligned(dst,4);
    const u32 *in=__builtin_assume_aligned(src,4);
    unsigned words=n*(sizeof(Quad)/4);
    while (words>=8) {
        __builtin_memcpy(out,in,32);
        out+=8; in+=8; words-=8;
    }
    while (words) {
        __builtin_memcpy(out,in,8);
        out+=2; in+=2; words-=2;
    }
}
static bool reuse_sub(const Quad *q,u32 n,bool isolated) {
    if (sub_drawn) {
#ifdef NDS_DIRECT
        touch_expand();
        panel_discard();
#endif
        saved_count=0;
        return false;
    }
    sub_drawn=true;
    sub_visible=true;
    bool cache=isolated && n<=16384/sizeof *q;
    for (u32 i=0;cache && i<n;i++)
        if (q[i].texture && q[i].texture<=count && dynamic_pixels[q[i].texture-1]) cache=false;
    u16 color=solid(background);
    if (cache && n==saved_count && scale==saved_scale && color==saved_background &&
        same_quads(VRAM_I,q,n)) return true;
#ifdef NDS_DIRECT
    sprite_scale=scale<=1?snap(scale*65536):0;
    SubChanges changes;
    unsigned colors=previous_panel.colors;
    bool copy=false;
    bool recall=cache && scale==previous_panel.scale &&
                panel_match(q,n,previous_panel.quads,previous_panel.count,&changes);
    if (saved_count && touch_target) {
        previous_panel.count=saved_count;
        previous_panel.scale=saved_scale;
        previous_panel.colors=touch_colors;
        panel_copy(previous_panel.quads,VRAM_I,saved_count);
        panel_cached++;
        if (!recall && cache && n<=saved_count+20 && saved_count<=n+20 && scale==saved_scale) {
            memcpy(page_bounds[!touch_front],page_bounds[touch_front],saved_count*sizeof(u32));
            copy=recall=panel_match(q,n,previous_panel.quads,saved_count,&changes);
            colors=touch_colors;
        }
    } else panel_discard();
#endif
    saved_count=cache?n:0;
    if (cache) {
        saved_scale=scale; saved_background=color;
        panel_copy(VRAM_I,q,n);
    }
#ifdef NDS_DIRECT
    if (isolated && n && sub_fill(q)) {
        touch_begin();
        if (recall) {
            if (copy) {
                dmaCopyWords(3,BG_GFX_SUB+touch_front*256*96,touch_target,256*192);
                memcpy(touch_palette,touch_palettes[touch_front],colors*sizeof(u16));
            }
            if (panel_restore(q,n,&changes,colors)) {
                touch_changed=true;
                return true;
            }
            touch_begin();
        }
        if (sub_panels(q,n) && !touch_overflow) {
            touch_changed=true;
            return true;
        }
        touch_fallback++;
    }
    panel_discard();
    touch_direct();
#endif
    if (isolated && n && sub_panels(q,n)) return true;
    dmaFillHalfWords(color,BG_GFX_SUB,256*192*2);
    return false;
}
#endif
#ifdef NDS_DIRECT
#include "sprites.h"
#endif
static u32 Render_HudDraw(const Quad *q,u32 n) {
    if (!q || !n) return 0;
    if (!video) { begin_display(); clear_display(); }
    bool main=false,sub=false;
    for (u32 i=0;i<n;i++) {
        if (q[i].flags&4) sub=true;
        else main=true;
    }
#ifdef NDS_SCENE
    if (main && !rendered) {
#ifdef NDS_DIRECT
        sprite_overlay=!sub && !top_drawn && sprite_supported(q,n);
#endif
        draw_scene();
#ifdef NDS_DIRECT
        sprite_overlay=geometry_active && sprite_overlay;
#endif
    }
#endif
    u64 start=tickGetCount();
    u32 submitted_count=n;
    ember_draws+=n;
#ifdef NDS_DIRECT
    bool was_drawn=top_drawn;
    bool atlas=false;
    if (main && !sub && !geometry_active && !was_drawn) {
        for (u32 i=0;i<n;i++) if (q[i].texture && q[i].texture<=count &&
            sheets[q[i].texture-1].backdrop && q[i].size.x>=200) { atlas=true;break; }
    }
    if (!was_drawn && main && !sub && n>1) {
        bool ordered=true;
        for (u32 i=1;i<n;i++) if (q[i].layer<q[i-1].layer) { ordered=false; break; }
        if (ordered) for (u32 i=n-1;i;i--) {
            if (q[i].size.x<240 || q[i].size.y<180 || !covers_screen(q+i)) continue;
            q+=i;
            n-=i;
            break;
        }
    }
    if (!was_drawn && main && !sub && (sprite_overlay || !geometry_active) && sprite_batch(q,n,atlas)) {
        ember_hud_ticks+=tickGetCount()-start;
        return submitted_count;
    }
    if (main) sprite_end();
    if (!was_drawn && main && !sub && !geometry_active && backdrop_valid &&
        q->texture && q->texture<=count && !dynamic_pixels[q->texture-1] &&
        backdrop_scale==scale && backdrop_file==sheets[q->texture-1].file &&
        !memcmp(&backdrop_quad,q,sizeof *q)) {
        plane_pending=true;
        for (u32 i=1;i<n;i++) if (q[i].layer<q->layer) plane_pending=false;
    }
    if (!was_drawn && main) {
        unsigned page=surface!=BG_GFX;
        if (plane_page[page]!=plane_pending) top_count[page]=0;
        plane_page[page]=plane_pending;
    }
    if (main && reuse_top(q,n,!sub)) {
        ember_top_reused++;
        ember_hud_ticks+=tickGetCount()-start;
        return submitted_count;
    }
#endif
#ifdef NDS_HARDWARE
    if (sub && reuse_sub(q,n,!main)) {
        ember_reused++;
        ember_sub_ticks+=tickGetCount()-start;
        return submitted_count;
    }
#endif
#ifdef NDS_DIRECT
    if (main && !sub && !was_drawn && (plane_pending || backdrop(q,n))) { q++; n--; }
    if (main && !sub && partial) {
        u32 first=0;
        for (u32 i=0;i<n;i++) {
            if (i && q[i].layer<q[i-1].layer) { first=0; break; }
            if (q[i].texture || (q[i].flags&2) || q[i].clip[2] || q[i].clip[3] ||
                (!(q[i].flags&1) && q[i].color.a<1)) continue;
            if (snap(q[i].pos.x*scale)<=dirty.l && snap(q[i].pos.y*scale)<=dirty.t &&
                snap((q[i].pos.x+q[i].size.x)*scale)>=dirty.r &&
                snap((q[i].pos.y+q[i].size.y)*scale)>=dirty.b) first=i;
        }
        if (first) {
            for (u32 i=first;i<n;i++) draw_quad(q+i);
            ember_hud_ticks+=tickGetCount()-start;
            return submitted_count;
        }
    }
#endif
    int layer=INT32_MIN;
    while (true) {
        int next=INT32_MAX;
        bool more=false;
        for (u32 i=0;i<n;i++) {
            if (q[i].layer==layer) draw_quad(q+i);
            if (q[i].layer>layer) {
                if (q[i].layer<next) next=q[i].layer;
                more=true;
            }
        }
        if (!more) break;
        layer=next;
    }
    if (sub && !main) ember_sub_ticks+=tickGetCount()-start;
    else ember_hud_ticks+=tickGetCount()-start;
    return submitted_count;
}
