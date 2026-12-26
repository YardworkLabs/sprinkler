typedef struct { u32 key, format; u16 next, stamp; } SpritePage;
typedef struct {
    SpritePage pages[768];
    u16 buckets[1024];
    u32 offsets[128][32];
    u32 keys[128],empty[1024];
    u16 cue[256];
} SpriteCache;
_Static_assert(sizeof(SpriteCache)<=32768,"sprite cache fits VRAM F/G");
#define SPRITES ((SpriteCache *)VRAM_F)
static unsigned sprite_hand,opacity_slot,cold_limit;
enum { SCENE_BANKS=(1u<<1)|(1u<<2), UPLOAD_BATCH=26*1024 };
static unsigned drawing_banks,displayed_banks,displayed_scene_bank;
static unsigned scene_bank=1;
static inline u16 *scene_vram(void) {
    return scene_bank==1?VRAM_B:VRAM_D;
}
static u16 sprite_pass,displayed_pass,warm_tag;
static unsigned sprite_bytes,deferred_bytes;
static volatile bool sprite_ready;
volatile u32 sprite_shown,sprite_late,sprite_longest,sprite_vblanks;
static volatile u32 sprite_last;
volatile u32 sprite_wait;
volatile u32 sprite_misses,sprite_frames,sprite_overflow,sprite_quads,sprite_ticks,sprite_uploads;
typedef struct StagedPage {
    struct StagedPage *next;
    unsigned offset,bytes;
    u16 pixels[];
} StagedPage;
static StagedPage *pending_geometry;
volatile u32 sprite_peak_staged,sprite_upload_line,sprite_overruns,sprite_spills;
static unsigned staged_size;
static void release_geometry(void) {
    while (pending_geometry) {
        StagedPage *p=pending_geometry;
        pending_geometry=p->next;
        free(p);
    }
    staged_size=0;
}
static u16 *stage_geometry(unsigned offset,unsigned bytes) {
    if (sprite_bytes+deferred_bytes+bytes+4<=SPRITE_UPLOAD_BYTES-4096) {
        staged_size+=bytes;
        deferred_bytes+=bytes+4;
        u16 *p=VRAM_H+(SPRITE_UPLOAD_BYTES-deferred_bytes)/2;
        p[0]=0x4000|(offset>>2);
        p[1]=bytes/2;
        return p+2;
    }
    StagedPage *item=malloc(sizeof *item+bytes);
    if (!item) return NULL;
    staged_size+=bytes;
    sprite_spills++;
    *item=(StagedPage){pending_geometry,offset,bytes};
    pending_geometry=item;
    return item->pixels;
}
static void unstage_geometry(u16 *dst,unsigned bytes) {
    staged_size-=bytes;
    if (pending_geometry && pending_geometry->pixels==dst) {
        StagedPage *p=pending_geometry;
        pending_geometry=p->next;
        free(p);
    } else deferred_bytes-=bytes+4;
}
static ITCM_CODE void sprite_transfer(u16 *p,unsigned length) {
    u16 *end=p+length/2;
    while (p<end) {
        unsigned slot=*p++,blocks=*p++;
        if (slot&0x4000) {
            dmaCopyWords(3,p,scene_vram()+((slot&0x3fff)<<2),blocks*2);
            p+=blocks;
            continue;
        }
        if (slot&0x8000) {
            dmaCopyWords(3,p,VRAM_E+768*32+(slot&511)*16,blocks*2);
            p+=blocks;
            continue;
        }
        unsigned bytes=blocks*512,pal=blocks==4?0:blocks==2?128:32;
        u16 *v=slot<256?VRAM_A:slot<512?VRAM_B:VRAM_D;
        dmaCopyWords(3,p,v+(slot%256)*256,bytes);
        p+=bytes/2;
        if (pal) dmaCopyWords(3,p,VRAM_E+slot*32,pal);
        p+=pal/2;
    }
}
static ITCM_CODE void sprite_commit(bool final) {
    if (!sprite_bytes && !(final && (deferred_bytes || pending_geometry))) return;
    vramSetBankA(VRAM_A_LCD);
    vramSetBankB(VRAM_B_LCD);
    vramSetBankD(VRAM_D_LCD);
    vramSetBankE(VRAM_E_LCD);
    sprite_transfer(VRAM_H,sprite_bytes);
    if (final) {
        for (StagedPage *s=pending_geometry;s;s=s->next)
            dmaCopyWords(3,s->pixels,scene_vram()+s->offset,s->bytes);
        if (deferred_bytes)
            sprite_transfer(VRAM_H+(SPRITE_UPLOAD_BYTES-deferred_bytes)/2,deferred_bytes);
        deferred_bytes=0;
    }
    vramSetBankA(VRAM_A_TEXTURE_SLOT0);
    vramSetBankB(VRAM_B_TEXTURE_SLOT1);
    vramSetBankD(VRAM_D_TEXTURE_SLOT2);
    vramSetBankE(VRAM_E_TEX_PALETTE);
    sprite_bytes=0;
    if (sprite_last || final) {
        unsigned line=REG_VCOUNT;
        if (line>sprite_upload_line) sprite_upload_line=line;
        if (line<192 || line>=214) sprite_overruns++;
    }
    sprite_uploads++;
}
static bool sprite_palette(NitroRom *rom,unsigned file,unsigned offset,unsigned slot,unsigned bytes) {
    unsigned size=bytes+4;
    if (slot>512-bytes/32 || sprite_bytes+deferred_bytes+size>SPRITE_UPLOAD_BYTES) return false;
    u16 *dest=VRAM_H+(SPRITE_UPLOAD_BYTES-deferred_bytes-size)/2;
    if (!nitroromReadFile(rom,file,offset,dest+2,bytes)) return false;
    dest[0]=0x8000|slot;
    dest[1]=bytes/2;
    deferred_bytes+=size;
    return true;
}
static void sprite_vblank(void) {
    sprite_vblanks++;
    if (sprite_ready) {
        if (staged_size>sprite_peak_staged) sprite_peak_staged=staged_size;
        sprite_commit(true);
        if (sprite_last) {
            unsigned interval=sprite_vblanks-sprite_last;
            if (interval>2) sprite_late+=interval-2;
            if (interval>sprite_longest) sprite_longest=interval;
        }
        sprite_last=sprite_vblanks;
        sprite_shown++;
        ember_presented++;
        sprite_ready=false;
    }
}

static void warm_start(void);
static void sprite_begin(void) {
    release_geometry();
    drawing_banks=0;
    if (!sprites) {
        sprites=true;
        coverage_dirty=true;
        warm_start();
        geometry_pages_dirty=true;
        bgHide(3);
        bgHide(2);
        plane_visible=backdrop_valid=false;
        top_count[0]=top_count[1]=0;
        dmaFillWords(0,SPRITES,sizeof *SPRITES);
        memset(tags,0,sizeof tags);
        sprite_hand=opacity_slot=0;
        displayed_pass=0;
        displayed_banks=displayed_scene_bank=0;
        shared_sprite_pages=false;
        glEnable(GL_BLEND);
    }
    cold_limit=5;
    if (++sprite_pass>=32000) {
        for (int i=0;i<768;i++) {
            SpritePage *page=SPRITES->pages+i;
            page->stamp=displayed_pass && page->stamp==displayed_pass;
        }
        displayed_pass=1;
        sprite_pass=2;
    }

}
static void sprite_end(void) {
    if (!sprites) return;
    sprite_ready=false;
    release_geometry();
    sprite_bytes=deferred_bytes=0;
    sprites=false;
    sprite_last=0;
    glDisable(GL_BLEND);
    vramSetBankA(VRAM_A_MAIN_BG);
    vramSetBankD(VRAM_D_MAIN_BG_0x06020000);
    vramSetBankB(VRAM_B_LCD);
    vramSetBankE(VRAM_E_LCD);
    memset(tags,0,sizeof tags);
    bgShow(3);
    bgHide(0);
    surface=BG_GFX;
    top_count[0]=top_count[1]=0;
}

static unsigned sprite_hash(u32 key) { return key*2654435761u>>22; }
static void sprite_remove(unsigned i) {
    SpritePage *p=SPRITES->pages+i;
    if (!p->format) return;
    u16 *link=&SPRITES->buckets[sprite_hash(p->key)];
    while (*link && *link!=i+1) link=&SPRITES->pages[*link-1].next;
    *link=p->next;
    unsigned type=(p->format>>26)&7;
    unsigned blocks=type==4?2:type==7?4:1;
    for (unsigned j=1;j<blocks;j++) SPRITES->pages[i+j].next=0;
    if (i<256) for (unsigned j=0;j<blocks;j++) SPRITES->cue[i+j]=0;
    p->next=0;
    p->format=0;
}
static void sprite_scene_begin(void) {
    sprite_begin();
    if (shared_sprite_pages) {
        for (unsigned i=256;i<768;i++) {
            if (SPRITES->pages[i].format) sprite_remove(i);
            SPRITES->pages[i].stamp=0;
        }
        shared_sprite_pages=false;
        geometry_pages_dirty=true;
    }
}
static int sprite_room(unsigned blocks,bool ahead,bool *defer) {
    unsigned slots=sprite_overlay?256:768;
    unsigned cursor=sprite_hand;
    for (unsigned attempt=blocks<cold_limit?0:slots;attempt<slots*(ahead?2:3);attempt++) {
        if (attempt==slots && blocks<cold_limit) cold_limit=blocks;
        if (cursor%256+blocks>256) cursor=(cursor+255)&~255u;
        if (cursor>=slots) cursor=0;
        unsigned i=cursor++;
        unsigned j=0;
        *defer=displayed_scene_bank && i/256==displayed_scene_bank;
        if (*defer && attempt<2*slots) continue;
        while (j<blocks) {
            u16 stamp=SPRITES->pages[i+j].stamp;
            if (stamp && (stamp==sprite_pass || (attempt<slots && (stamp&0x8000?stamp==warm_tag:stamp+4>sprite_pass)))) break;
            if (sprite_overlay && attempt<slots && warm_tag && SPRITES->cue[i+j]==warm_tag) break;
            if (stamp && stamp==displayed_pass) {
                if (attempt<2*slots) break;
                *defer=true;
            }
            j++;
        }
        if (j<blocks) continue;
        for (j=0;j<blocks;j++) {
            SpritePage *p=SPRITES->pages+i+j;
            if (p->format) sprite_remove(i+j);
            else if (p->next) sprite_remove(p->next-1);
            if (i+j+1==opacity_slot) opacity_slot=0;
            p->next=i+1;
            p->stamp=sprite_pass;
        }
        if (i>=256) shared_sprite_pages=true;
        sprite_hand=(i+blocks)%768;
        return i;
    }
    return -1;
}

static u32 opacity_texture(void) {
    if (!opacity_slot) {
        const unsigned bytes=4+512+32;
        if (sprite_bytes+deferred_bytes+bytes>SPRITE_UPLOAD_BYTES) return 0;
        bool defer;
        int i=sprite_room(1,false,&defer);
        if (i<0) return 0;
        deferred_bytes+=bytes;
        u16 *p=VRAM_H+(SPRITE_UPLOAD_BYTES-deferred_bytes)/2;
        p[0]=i;
        p[1]=1;
        for (unsigned j=0;j<256;j++) p[j+2]=0x0800+(j&15)*0x1010;
        for (unsigned j=0;j<16;j++) p[j+258]=0x7fff;
        SPRITES->pages[i].next=0;
        opacity_slot=i+1;
    }
    unsigned slot=opacity_slot-1;
    SPRITES->pages[slot].stamp=sprite_pass;
    GFX_PAL_FORMAT=slot*4;
    return (slot<<6)|(TEXTURE_SIZE_32<<20)|(TEXTURE_SIZE_16<<23)|(GL_RGB8_A5<<26);
}

static u32 sprite_offset(const Sheet *s,unsigned index) {
    unsigned total=((s->desc.width+31)/32)*((s->desc.height+31)/32);
    unsigned start=index&~31;
    u32 key=(s->file<<16)|(start>>5),slot=(key*2654435761u)>>25;
    if (SPRITES->keys[slot]!=key+1) {
        u32 row[32],n=total-start;
        if (n>32) n=32;
        if (!nitroromReadFile(nitroromGetSelf(),s->file,s->pages+4*start,row,4*n)) return UINT32_MAX;
        memcpy(SPRITES->offsets[slot],row,4*n);
        SPRITES->keys[slot]=key+1;
    }
    return SPRITES->offsets[slot][index-start];
}

static ITCM_CODE u32 sprite_page(unsigned id,unsigned x,unsigned y,bool ahead) {
    Sheet *s=sheets+id-1;
    unsigned width=(s->desc.width+31)/32,index=y*width+x;
    u32 key=(s->file<<18)|index;
    unsigned h=sprite_hash(key);
    if (SPRITES->empty[h]==key+1) return 1;
    u16 *head=SPRITES->buckets+h;
    for (unsigned k=*head;k;) {
        SpritePage *p=SPRITES->pages+k-1;
        if (p->key==key) {
            unsigned n=(p->format>>26)&7;
            if (!ahead || (p->stamp!=sprite_pass && p->stamp!=displayed_pass)) {
                u16 stamp=ahead?warm_tag:sprite_pass;
                for (unsigned j=0;j<(n==4?2:n==7?4:1);j++) p[j].stamp=stamp;
            }
            if (ahead && sprite_overlay && k<=256)
                for (unsigned j=0;j<(n==4?2:n==7?4:1);j++) SPRITES->cue[k-1+j]=warm_tag;
            if (!ahead) drawing_banks|=1u<<((k-1)/256);
            return p->format;
        }
        k=p->next;
    }
    u64 t=tickGetCount();
    u32 offset=s->pages?sprite_offset(s,index):4;
    unsigned blocks=offset&7;
    if (offset && blocks!=1 && blocks!=2 && blocks!=4) return 0;
    if (!offset) { SPRITES->empty[h]=key+1;return 1; }
    bool defer;
    int slot=sprite_room(blocks,ahead,&defer);
    if (slot<0) return 0;
    u32 format=1;
    if (offset) {
        _Alignas(4) u16 buf[1024];
        unsigned bytes=blocks*512,pal=blocks==4?0:blocks==2?128:32;
        if (s->pages) {
            if (!nitroromReadFile(nitroromGetSelf(),s->file,offset&~15,buf,bytes+pal)) return 0;
        } else {
            unsigned w=(s->desc.width+15)/16,h=(s->desc.height+15)/16;
            for (unsigned j=0;j<4;j++) {
                unsigned a=x*2+(j&1),b=y*2+(j>>1);
                u16 tmp[256];
                if (a<w && b<h) {
                    if (!decode(s->file,a+b*w,w*h,tmp,NULL)) return 0;
                } else memset(tmp,0,sizeof tmp);
                for (int r=0;r<16;r++) memcpy(buf+32*r+16*(j&1)+512*(j>>1),tmp+r*16,32);
            }
        }
        unsigned size=4+bytes+pal;
        if (deferred_bytes+size>SPRITE_UPLOAD_BYTES) return 0;
        if (sprite_bytes+size>UPLOAD_BATCH || sprite_bytes+deferred_bytes+size>SPRITE_UPLOAD_BYTES) {
            if (sprite_frames) swiWaitForVBlank();
            sprite_commit(false);
        }
        u16 *dest=VRAM_H+sprite_bytes/2;
        if (defer) {
            deferred_bytes+=size;
            dest=VRAM_H+(SPRITE_UPLOAD_BYTES-deferred_bytes)/2;
        } else sprite_bytes+=size;
        dest[0]=slot;
        dest[1]=blocks;
        memcpy(dest+2,buf,bytes+pal);
        format=(slot<<6)|(2<<20)|(2<<23)|((blocks==1?GL_RGB16:blocks==2?GL_RGB256:GL_RGBA)<<26);
        if (offset&8) format|=GL_TEXTURE_COLOR0_TRANSPARENT;
    }
    if (ahead) for (unsigned j=0;j<blocks;j++) {
        SPRITES->pages[slot+j].stamp=warm_tag;
        if (sprite_overlay) SPRITES->cue[slot+j]=warm_tag;
    }
    SPRITES->pages[slot]=(SpritePage){key,format,*head,SPRITES->pages[slot].stamp};
    *head=slot+1;
    if (!ahead) drawing_banks|=1u<<((unsigned)slot/256);
    sprite_misses++;
    sprite_ticks+=tickGetCount()-t;
    return format;
}

typedef struct { int x,end,u,v,page; } SpriteSpan;
static ITCM_CODE int sprite_spans(SpriteSpan *out,int x,int end,int u,int step) {
    int n=0;
    while (x<end) {
        int p=(u+step/2)>>17;
        int k=end-x;
        if (((u+step/2+step*(k-1))>>17)!=p)
            k=step>0?(((p+1)*131072-u-step/2+step-1)/step):
            step<0?(u+step/2-p*131072)/(-step)+1:end-x;
        if (k>end-x) k=end-x;
        if (n==32 || k<1) return -1;
        int local=u-p*131072;
        int a=local+step/2;
        out[n++]=(SpriteSpan){x,x+k,(a+128)>>8,(a+step*k+128)>>8,p};
        x+=k;u+=k*step;
    }
    return n;
}
static ITCM_CODE void sprite_rect(int l,int t,int r,int b,int z,int u,int v,int s,int w) {
    glBegin(GL_QUADS);
    glTexCoord2t16(u,v); glVertex3v16(l*16,t*16,z);
    glTexCoord2t16(s,v); GFX_VERTEX_XY=VERTEX_PACK(r*16,t*16);
    glTexCoord2t16(s,w); GFX_VERTEX_XY=VERTEX_PACK(r*16,b*16);
    glTexCoord2t16(u,w); GFX_VERTEX_XY=VERTEX_PACK(l*16,b*16);
    glEnd();
}
static ITCM_CODE bool sprite_draw(const Quad *q,unsigned z,unsigned *submitted) {
    unsigned alpha=sprite_channel(q->color.a);
    if (!alpha || (s32)sprite_bits(q->size.x)<=0 || (s32)sprite_bits(q->size.y)<=0) return true;
    int x,y,w,h;
    quad_bounds(q,&x,&y,&w,&h);
    w-=x; h-=y;
    int l=0,r=256,t=0,b=192;
    if ((sprite_bits(q->clip[2])|sprite_bits(q->clip[3]))<<1) {
        l=bound(q->clip[0]*scale,0,r);
        t=bound(q->clip[1]*scale,0,b);
        r=bound((q->clip[0]+q->clip[2])*scale,l,r);
        b=bound((q->clip[1]+q->clip[3])*scale,t,b);
    }
    l=bound(x,l,r);r=bound(x+w,l,r);
    t=bound(y,t,b);b=bound(y+h,t,b);
    if (r<=l || b<=t) return true;
    glPolyFmt(POLY_ALPHA(alpha)|POLY_CULL_NONE|POLY_ID(1+z%62));
    glColor(solid(q->color));
    if (!q->texture) {
        GFX_TEX_FORMAT=0;
        sprite_rect(l,t,r,b,z,0,0,0,0);
        return ++*submitted<1500;
    }
    Desc *d=&sheets[q->texture-1].desc;
    bool full=!((sprite_bits(q->uv[0])|sprite_bits(q->uv[1])|sprite_bits(q->uv[2])|sprite_bits(q->uv[3]))<<1);
    int u=sprite_uv(q->uv[0],d->width),v=sprite_uv(q->uv[1],d->height);
    int du=div32(sprite_uv(full?1:q->uv[2],d->width)-u,w);
    int dv=div32(sprite_uv(full?1:q->uv[3],d->height)-v,h);
    int a0=u+(l-x)*du+du/2,b0=v+(t-y)*dv+dv/2;
    int a1=a0+du*(r-l-1),b1=b0+dv*(b-t-1);
    if (!(((a0^a1)|(b0^b1))>>17)) {
        int px=a0>>17,py=b0>>17;
        if ((unsigned)px*32>=d->width || (unsigned)py*32>=d->height) return true;
        u32 format=sprite_page(q->texture,px,py,false);
        if (!format) return false;
        if (format==1) return true;
        GFX_TEX_FORMAT=format;
        GFX_PAL_FORMAT=(format&65535)>>4;
        sprite_rect(l,t,r,b,z,((a0&131071)+128)>>8,((b0&131071)+128)>>8,
                    ((a1&131071)+du+128)>>8,((b1&131071)+dv+128)>>8);
        return ++*submitted<1500;
    }
    SpriteSpan sx[32],sy[32];
    int nx=sprite_spans(sx,l,r,u+(l-x)*du,du);
    int ny=sprite_spans(sy,t,b,v+(t-y)*dv,dv);
    if (nx<0 || ny<0) return false;
    for (int j=0;j<ny;j++) for (int i=0;i<nx;i++) {
        SpriteSpan *a=sx+i,*c=sy+j;
        if ((unsigned)a->page*32>=d->width || (unsigned)c->page*32>=d->height) continue;
        u32 format=sprite_page(q->texture,a->page,c->page,false);
        if (!format) return false;
        if (format==1) continue;
        GFX_TEX_FORMAT=format;
        GFX_PAL_FORMAT=(format&65535)>>4;
        sprite_rect(a->x,c->x,a->end,c->end,z,a->u,c->u,a->v,c->v);
        if (++*submitted>=1500) return false;
    }
    return true;
}
#include "warm.h"
static bool sprite_supported(const Quad *q,u32 n) {
    if (n>1024) return false;
    for (unsigned i=0;i<n;i++) {
        u64 id=q[i].texture;
        if ((q[i].flags&7) || id>count || (id && dynamic_pixels[id-1])) return false;

    }
    return true;
}
static bool sprite_batch(const Quad *q,u32 n,bool atlas) {
    if (!sprite_overlay) {
        if (!atlas || !sprite_supported(q,n)) return false;
        sprite_begin();
    }
    warm_trigger(q,n);
    sprite_scale=scale<=1?snap(scale*65536):0;
    u16 c=solid(background);
    glClearColor(c&31,(c>>5)&31,(c>>10)&31,31);
    enum { unit=1<<12 };
    static const m4x4 projection={{
         6*unit,       0,       0,      0,
              0, -8*unit,       0,      0,
              0,       0, -3*unit,      0,
        -3*unit,  3*unit,       0, 3*unit
    }};
    glLoadMatrix4x4(&projection);
    int layer=INT32_MIN;
    unsigned submitted=0,z=sprite_overlay?3071:0;
    bool ok=true;
    do {
        int next=INT32_MAX;
        for (u32 i=0;i<n;i++) {
            if (q[i].layer==layer && !sprite_draw(q+i,++z,&submitted)) { ok=false;break; }
            if (q[i].layer>layer && q[i].layer<next) next=q[i].layer;
        }
        layer=next;
    } while (ok && layer!=INT32_MAX);
    if (ok && (!sprite_overlay || (warm_cue && (cues[warm_cue-1].flags&CUE_OVERLAY)))) warm_pages();
    if (!ok) { glFlush(GL_TRANS_MANUALSORT);sprite_overflow++;return false; }
    sprite_frames++;
    sprite_quads+=submitted;
    top_drawn=true;
    return true;
}
static void sprite_submit(void) {
    for (StagedPage *s=pending_geometry;s;s=s->next) DC_FlushRange(s->pixels,s->bytes);
#ifdef NDS_HALF_RATE
    u32 presented=sprite_last;
    if (presented && sprite_vblanks==presented) {
        u64 start=tickGetCount();
        do threadIrqWait(false,IRQ_VBLANK); while (sprite_vblanks==presented);
        sprite_wait+=tickGetCount()-start;
    }
#endif
    int state=enterCriticalSection();
    displayed_pass=sprite_pass;
    displayed_banks=drawing_banks;
    displayed_scene_bank=sprite_overlay && (drawing_banks&SCENE_BANKS)?scene_bank:0;
    sprite_ready=true;
    glFlush(GL_TRANS_MANUALSORT);
    leaveCriticalSection(state);
    bgShow(0);
}
