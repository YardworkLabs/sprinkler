static u16 touch_palettes[2][256],*touch_palette=touch_palettes[0],touch_lookup[512];
static unsigned touch_colors;
static u16 *touch_target;
static volatile bool touch_pending;
static bool touch_overflow,touch_changed;
static unsigned touch_front;
volatile u32 touch_swaps,touch_fallback;
static void touch_vblank(void) {
    if (!touch_pending) return;
    if (touch_target) {
        touch_front=!touch_front;
        dmaCopyHalfWords(3,touch_palette,BG_PALETTE_SUB,touch_colors*2);
        BGCTRL_SUB[3]=BG_BMP8_256x256|BG_BMP_BASE(3*touch_front);
        touch_swaps++;
    } else BGCTRL_SUB[3]=BG_BMP16_256x256;
    touch_pending=false;
}
static void touch_begin(void) {
    memset(touch_lookup,0,sizeof touch_lookup);
    touch_colors=1;
    touch_palette=touch_palettes[!touch_front];
    touch_palette[0]=0;
    touch_overflow=false;
    touch_target=BG_GFX_SUB+(!touch_front)*256*96;
}
static void touch_direct(void) {
    touch_target=NULL;
    touch_changed=true;
}
static void touch_submit(void) {
    if (!touch_changed) return;
    touch_changed=false;
    __asm__ volatile("":::"memory");
    touch_pending=true;
}
static ITCM_CODE unsigned touch_index(unsigned color) {
    unsigned h=(color*2654435761u)>>23;
    while (touch_lookup[h]) {
        unsigned i=touch_lookup[h];
        if (touch_palette[i]==color) return i;
        h=(h+1)&511;
    }
    if (touch_colors==256) { touch_overflow=true; return 0; }
    touch_palette[touch_colors]=color;
    touch_lookup[h]=touch_colors;
    return touch_colors++;
}
static inline __attribute__((always_inline)) u16 touch_read(const u16 *p) {
    if (!touch_target) return *p;
    unsigned x=p-BG_GFX_SUB;
    return touch_palette[(touch_target[x>>1]>>((x&1)*8))&255];
}
static void touch_expand(void) {
    if (!touch_target) return;
    if (touch_target==BG_GFX_SUB) {
        for (int i=256*192-1;i>=0;i--) BG_GFX_SUB[i]=touch_read(BG_GFX_SUB+i);
    } else {
        for (unsigned i=0;i<256*192;i++) BG_GFX_SUB[i]=touch_read(BG_GFX_SUB+i);
    }
    touch_direct();
}
static inline __attribute__((always_inline)) void touch_set(unsigned x,unsigned index) {
    u16 *d=touch_target+(x>>1);
    *d=x&1 ? (*d&255)|(index<<8) : (*d&0xff00)|index;
}
static inline void touch_pixel(u16 *p,u16 color) {
    if (touch_target) touch_set(p-BG_GFX_SUB,touch_index(color));
    else *p=color;
}
static inline __attribute__((always_inline)) void touch_emit(unsigned x,unsigned n,unsigned index) {
    if (x&1) { touch_set(x++,index); n--; }
    if (n>=2) sub_span(touch_target+(x>>1),n>>1,index*257);
    if (n&1) touch_set(x+n-1,index);
}
static ITCM_CODE __attribute__((noinline,optimize("O3"))) void touch_rect(
        unsigned l,unsigned r,unsigned y,unsigned end,unsigned index) {
    u16 *row=touch_target+(y<<7);
    if (!l && r==256) {
        dmaFillWords(index*0x01010101u,row,256*(end-y));
        return;
    }
    if (l&1) {
        u16 *d=row+(l>>1);
        for (unsigned j=y;j<end;j++,d+=128) *d=(*d&255)|(index<<8);
        l++;
    }
    if (r&1) {
        u16 *d=row+(r>>1);
        for (unsigned j=y;j<end;j++,d+=128) *d=(*d&0xff00)|index;
        r--;
    }
    if (r<=l) return;
    u16 pair=index*257;
    row+=l>>1;
    if (l&2) {
        for (unsigned j=y;j<end;j++) row[(j-y)*128]=pair;
        row++;l+=2;
    }
    if (r&2) {
        r-=2;
        for (unsigned j=y;j<end;j++) row[(j-y)*128+((r-l)>>1)]=pair;
    }
    if (r<=l) return;
    unsigned n=(r-l)>>2;
    u32 value=index*0x01010101u;
    for (;y<end;y++,row+=128) {
        u32 *out=(u32*)row;
        for (unsigned i=0;i<n;i++) out[i]=value;
    }
}
static ITCM_CODE void touch_run(u16 *p,unsigned n,u16 color) {
    if (!touch_target) { sub_span(p,n,color); return; }
    touch_emit(p-BG_GFX_SUB,n,touch_index(color));
}

typedef struct { u16 label,x,y,w,h,size;u32 offset; } TouchRegion;
static TouchRegion touch_regions[64];
static int touch_file=-2;
static unsigned touch_count,touch_previous,touch_length;
static _Alignas(4) u16 touch_storage[7680];
static u16 *touch_atlas=touch_storage;
static unsigned touch_filled;
static u32 touch_valid[2];
static bool touch_resident;
volatile u32 touch_hits,touch_reads;
static bool touch_load(const TouchRegion *p) {
    if (p->offset<4+touch_count*sizeof *p || (p->offset&3) ||
        p->offset>touch_length || p->size>touch_length-p->offset) return false;
    unsigned i=p-touch_regions;
    if (touch_resident) {
        touch_atlas=touch_storage+p->offset/2;
        if (touch_valid[i>>5]&(1u<<(i&31))) return true;
    } else {
        if (touch_previous==i+1) return true;
        touch_previous=0;
        touch_atlas=touch_storage;
    }
    if (p->size>2048 || p->size&3 || !p->w || p->w>255 || !p->h || p->h>255 ||
        p->size<2*(p->h+3)) return false;
    if (!touch_resident) {
        if (!nitroromReadFile(nitroromGetSelf(),touch_file,p->offset,touch_atlas,p->size)) return false;
        touch_reads++;
    }
    unsigned colors=*touch_atlas;
    if (!colors || colors>256 || 2*(colors+p->h+2)>p->size) return false;
    const u16 *rows=touch_atlas+1+colors,*runs=rows+1+p->h;
    if (*rows!=0 || rows[p->h]>p->size/2-(colors+p->h+2)) return false;
    unsigned off=0;
    for (unsigned y=0;y<p->h;y++) {
        unsigned last=0;
        if (rows[y+1]<off || rows[y+1]>rows[p->h]) return false;
        while (off<rows[y+1]) {
            unsigned next=runs[off++];
            if ((next&255)<=last || (next>>8)>=colors) return false;
            last=next&255;
        }
        if (last!=p->w) return false;
    }
    if (touch_resident) touch_valid[i>>5]|=1u<<(i&31);
    else touch_previous=i+1;
    return true;
}
static ITCM_CODE __attribute__((optimize("O3"))) void touch_mix(u16 *dst,unsigned n,unsigned src,unsigned alpha) {
    unsigned stop=(dst-BG_GFX_SUB)+n;
    for (unsigned x=dst-BG_GFX_SUB;x<stop;) {
        unsigned from=x,old;
        if (touch_target) {
            unsigned index=(touch_target[x>>1]>>((x&1)*8))&255;
            old=touch_palette[index];
            if (x&1) x++;
            u16 pair=index*257;
            while (x+2<=stop && touch_target[x>>1]==pair) x+=2;
            if (x<stop && (touch_target[x>>1]&255)==index) x++;
        } else {
            old=BG_GFX_SUB[x];
            while (++x<stop && BG_GFX_SUB[x]==old);
        }
        unsigned rb=(src&0x7c1f)*alpha+(old&0x7c1f)*(31-alpha)+0x3c0f;
        unsigned g=((src>>5)&31)*alpha+((old>>5)&31)*(31-alpha)+15;
        unsigned color=0x8000|div31(rb&1023)|(div31(g)<<5)|(div31(rb>>10)<<10);
        touch_run(BG_GFX_SUB+from,x-from,color);
    }
}
static void touch_init(void) {
    if (touch_file==-2) {
        touch_file=file_id("hud.runs",8);
        NitroRom *rom=nitroromGetSelf();
        touch_length=touch_file<0?0:nitroromGetFileSize(rom,touch_file);
        if (touch_length<4 || !nitroromReadFile(rom,touch_file,0,&touch_count,4) ||
            !touch_count || touch_count>64 || 4+touch_count*sizeof(TouchRegion)>touch_length ||
            !nitroromReadFile(rom,touch_file,4,touch_regions,touch_count*sizeof(TouchRegion))) touch_file=-1;
    }
}
static __attribute__((unused)) void touch_warm(void) {
    if (touch_file==-2) touch_init();
    if (touch_file<0 || touch_length>sizeof touch_storage || touch_filled>=touch_count) return;
    if (!touch_resident) {
        touch_previous=0;
        if (!nitroromReadFile(nitroromGetSelf(),touch_file,0,touch_storage,touch_length)) {
            touch_filled=touch_count;
            return;
        }
        touch_resident=true;
        touch_reads++;
    }
    touch_load(touch_regions+touch_filled++);
}
static inline __attribute__((always_inline)) void touch_row(
        const u16 *runs,const u16 *stop,const u16 *palette,unsigned y,bool twice) {
    u16 *dst=touch_target+(y<<7);
    unsigned x=stop[0],end=stop[255],carry=256;
    do {
        unsigned run=*runs++,right=stop[run&255];
        if (right==x) continue;
        if (!(run>>8)) {
            if (carry!=256) {
                unsigned j=x>>1;
                dst[j]=(dst[j]&0xff00)|carry;
                if (twice) dst[128+j]=(dst[128+j]&0xff00)|carry;
                carry=256;
            }
        } else {
            unsigned index=palette[run>>8];
            if (x&1) {
                unsigned j=x>>1;
                dst[j]=((carry==256?dst[j]:carry)&255)|(index<<8);
                if (twice) dst[128+j]=((carry==256?dst[128+j]:carry)&255)|(index<<8);
                carry=256;
                ++x;
            }
            unsigned pairs=(right-x)>>1;
            if (pairs) {
                u16 word=index*257;
                unsigned j=x>>1;
                if (twice) {
                    do { dst[j]=dst[128+j]=word; j++; } while (--pairs);
                } else sub_span(dst+j,pairs,word);
            }
            if (right&1) carry=index;
        }
        x=right;
    } while (x<end);
    if (carry!=256) {
        unsigned j=x>>1;
        dst[j]=(dst[j]&0xff00)|carry;
        if (twice) dst[128+j]=(dst[128+j]&0xff00)|carry;
    }
}
static ITCM_CODE __attribute__((noinline,optimize("O3"))) void touch_opaque(
        const u16 *runs,const u16 *stop,const u16 *palette,unsigned y,bool twice) {
    if (twice) touch_row(runs,stop,palette,y,true);
    else touch_row(runs,stop,palette,y,false);
}
static ITCM_CODE __attribute__((optimize("O3"))) bool touch_blit(unsigned id,int l,int t,int r,int b,int u,int v,int du,int dv,unsigned tint,unsigned alpha) {
    if (touch_file==-2) touch_init();
    if (touch_file<0 || r-l<8 || b-t<6) return false;
    unsigned label=sheets[id-1].hint;
    int x0=u>>12,y0=v>>12,x1=(u+(r-l-1)*du)>>12,y1=(v+(b-t-1)*dv)>>12;
    const TouchRegion *p=touch_regions;
    for (unsigned i=0;;i++,p++) {
        if (i>=touch_count) return false;
        if (label==p->label && x0>=p->x && y0>=p->y && x1<p->x+p->w && y1<p->y+p->h) break;
    }
    if (!touch_load(p)) return false;
    u16 stop[256],palette[256];
    const u16 *rows=touch_atlas+1+*touch_atlas,*runs=rows+1+p->h;
    for (int i=1;i<*touch_atlas;i++) {
        unsigned c=touch_atlas[i+1];
        if (tint!=0xffff) {
            unsigned color=0x8000;
            for (int k=0;k<15;k+=5)color|=div31(((c>>k)&31)*((tint>>k)&31))<<k;
            c=color;
        }
        palette[i]=alpha==31?touch_index(c):c;
    }
    int dx=l;
    for (int i=0;i<=x0-p->x;i++) stop[i]=l;
    for (int x=x0;x<=x1;x++) {
        while (dx<r && (u>>12)<=x) { dx++;u+=du; }
        stop[x-p->x+1]=dx;
    }
    for (int i=x1-p->x+2;i<=p->w;i++) stop[i]=r;
    stop[255]=r;
    for (int y=t;y<b;y++,v+=dv) {
        int row=(v>>12)-p->y;
        if (alpha==31) {
            if (y+1<b && ((v+dv)>>12)-p->y==row) {
                touch_opaque(runs+rows[row],stop,palette,y,true);
                y++; v+=dv;
            } else touch_opaque(runs+rows[row],stop,palette,y,false);
            continue;
        }
        int left=l;
        for (int j=rows[row];j<rows[row+1] && left<r;j++) {
            unsigned run=runs[j];
            int right=stop[run&255];
            if (run>>8 && right>left)
                touch_mix(BG_GFX_SUB+y*256+left,right-left,palette[run>>8],alpha);
            left=right;
        }
    }
    touch_hits++;
    return true;
}

typedef struct { u16 label,x,y,w,h,offset; } MonoStrip;
static _Alignas(4) u8 masks[1536];
static int mask_count=-1;
static void load_masks(void) {
    mask_count=0;
    int file=file_id("hud.mask",8);
    if (file<0) return;
    NitroRom *rom=nitroromGetSelf();
    unsigned size=nitroromGetFileSize(rom,file);
    if (size<4 || size>sizeof masks || !nitroromReadFile(rom,file,0,masks,size)) return;
    unsigned n;
    memcpy(&n,masks,4);
    if (n>8 || 4+n*sizeof(MonoStrip)>size) return;
    const MonoStrip *p=(const MonoStrip*)(masks+4);
    for (unsigned i=0;i<n;i++,p++)
        if (!p->label || p->label>31 || !p->w || !p->h || (p->w&7) ||
            p->offset<4+n*sizeof *p ||
            (p->w/8)*p->h+p->offset>size) return;
    mask_count=n;
}
static ITCM_CODE __attribute__((optimize("O3"))) bool mask_blit(
        unsigned id,int l,int t,int r,int b,int u,int v,int du,int dv,unsigned tint) {
    if (mask_count<0) load_masks();
    unsigned label=sheets[id-1].hint;
    const MonoStrip *p=(const MonoStrip*)(masks+4);
    for (int i=0;i<mask_count;i++,p++) {
        if (p->label!=label || (u>>12)<p->x || (v>>12)<p->y ||
            ((u+du*(r-l-1))>>12)>=p->x+p->w || ((v+dv*(b-t-1))>>12)>=p->y+p->h) continue;
        unsigned index=touch_index(tint);
        v-=p->y*4096; u-=p->x*4096;
        if (du==2048 && !(u&2048) && !((r-l)&1) && r-l<=16) {
            unsigned start=u>>12,n=(r-l)>>1,keep=(1u<<n)-1;
            unsigned last=(start+n-1)>>3;
            u16 pair=index*257;
            for (int j=t;j<b;j++,v+=dv) {
                unsigned source=v>>12;
                const u8 *row=masks+p->offset+source*(p->w>>3);
                unsigned bits=((row[start>>3]|(row[last]<<8))>>(start&7))&keep;
                u16 *dst=touch_target+(j<<7)+(l>>1);
                bool twice=j+1<b && (unsigned)((v+dv)>>12)==source;
                if (l&1) {
                    while (bits) {
                        unsigned i=31-__builtin_clz(bits);
                        bits^=1u<<i;
                        dst[i]=(dst[i]&255)|(index<<8);
                        dst[i+1]=(dst[i+1]&0xff00)|index;
                        if (twice) {
                            dst[i+128]=(dst[i+128]&255)|(index<<8);
                            dst[i+129]=(dst[i+129]&0xff00)|index;
                        }
                    }
                } else {
                    while (bits) {
                        unsigned i=31-__builtin_clz(bits);
                        bits^=1u<<i;
                        dst[i]=pair;
                        if (twice) dst[i+128]=pair;
                    }
                }
                if (twice) { j++;v+=dv; }
            }
            return true;
        }
        for (int j=t;j<b;j++,v+=dv) {
            const u8 *row=masks+p->offset+(v>>12)*(p->w>>3);
            int k=u;
            for (int x=l;x<r;x++,k+=du)
                if (row[k>>15]&(1<<((k>>12)&7))) touch_set(j*256+x,index);
        }
        return true;
    }
    return false;
}
