typedef struct {
    u16 id,offset;
    int x,y;
    u16 w,h,palette;
    u8 kind,shift;
} TexPage;
enum { BANK_PAGES=32 };
#ifdef NDS_DIRECT
enum { PAGE_SLOTS=2*BANK_PAGES };
static inline unsigned page_first(void) {
    return sprite_overlay && scene_bank==2?BANK_PAGES:0;
}
#else
enum { PAGE_SLOTS=BANK_PAGES };
static inline unsigned page_first(void) { return 0; }
#endif
static TexPage pages[PAGE_SLOTS] __attribute__((section(".sbss.ember_pages")));
static unsigned used[PAGE_SLOTS] __attribute__((section(".sbss.ember_used")));
static unsigned pass,submitted;
static TexPage *pass_atlas;
static u32 prepared[PAGE_SLOTS/BANK_PAGES];

static void discard_geometry(u32 id) {
    for (unsigned i=0;i<CAP(pages);i++) if (pages[i].id==id) pages[i].id=0;
}

static unsigned recency(unsigned i) {
    unsigned n=used[i];
    if ((prepared[i/32]&(1u<<(i%32))) && pass-n<512 && pass-n>6) return pass-6;
    return n;
}
static bool uploading;
static float view_projection[16];
static Node *transform_node;
static float transform_extent;
static m4x4 clip_matrix;
static struct { u32 scale; s32 rows[12]; } camera_basis[4];
volatile u32 ember_capture_ticks,ember_texture_ticks,ember_page_uploads;

static void begin_geometry(void) {
    pass_atlas=NULL;
#ifdef NDS_DIRECT
    if (sprite_overlay) sprite_scene_begin();
    if (geometry_pages_dirty || (sprites && !sprite_overlay)) {
        geometry_pages_dirty=false;
        if (!sprite_overlay) sprite_end();
        memset(pages,0,sizeof pages);
    }
    geometry_active=true;
    if (plane_visible) {
        u16 *front=surface==BG_GFX?BG_GFX+65536:BG_GFX;
        for (unsigned i=0;i<256*192;i++) if (!front[i]) front[i]=back_pixels[i];
        bgHide(2);
        plane_visible=false;
        top_count[0]=top_count[1]=0;
    }
    if (backdrop_valid) {
        memset(pages,0,sizeof pages);
        backdrop_valid=false;
    }
#endif
    Render_CameraViewProj(view_projection);
    if (!camera.ortho) {
        for (int i=0;i<16;i+=4) view_projection[i+1]-=view_projection[i+3]*(1.f/192);
    }
    transform_node=NULL;
    for (unsigned i=0;i<4;i++) camera_basis[i].scale=0;
    uploading=false;
    u16 c=solid(background);
    glClearColor(c&31,(c>>5)&31,(c>>10)&31,31);
    submitted=0;
    if (++pass==0) { memset(used,0,sizeof used); pass=1; }
}

static void load_transform(Node *node,float extent) {
    if (node==transform_node && extent==transform_extent) return;
    transform_node=node;
    transform_extent=extent;
    static const Local identity={{0,0,0},{0,0,0,1},{1,1,1}};
    while (node && !memcmp(&node->local,&identity,sizeof identity)) node=NODE(node->parent);
    bool translated=true;
    V3 offset={0};
    for (Node *n=node;n;n=NODE(n->parent)) {
        if (memcmp(&n->local.q,&identity.q,sizeof(Rotation)) || memcmp(&n->local.s,&identity.s,sizeof(V3))) {
            translated=false;
            break;
        }
        offset.x+=n->local.t.x; offset.y+=n->local.t.y; offset.z+=n->local.t.z;
    }
    V3 basis[]={{extent,0,0},{0,extent,0},{0,0,extent},{0,0,0}};
    m4x4 *out=&clip_matrix;
    u32 scale;
    memcpy(&scale,&extent,sizeof scale);
    unsigned slot=(scale>>23)&3;
    bool reuse=translated && scale && camera_basis[slot].scale==scale;
    if (reuse) memcpy(out->m,camera_basis[slot].rows,sizeof camera_basis[slot].rows);
    for (int i=reuse?3:0;i<4;i++) {
        V3 a=translated?offset:basis[i];
        for (Node *n=translated?NULL:node;n;n=NODE(n->parent)) {
            Local t=n->local;
            a=rotate3((V3){a.x*t.s.x,a.y*t.s.y,a.z*t.s.z},t.q);
            if (i==3) { a.x+=t.t.x; a.y+=t.t.y; a.z+=t.t.z; }
        }
        float clip[4];
        for (int j=0;j<4;j++) {
            const float *p=view_projection+j;
            clip[j]=node && (!translated || i==3) ? a.x*p[0]+a.y*p[4]+a.z*p[8]+(i==3?p[12]:0)
                         : (i==3?p[12]:extent*p[i*4]);
        }
        clip[2]=2*clip[2]-clip[3];
#ifdef NDS_DIRECT
        if (sprite_overlay) clip[2]+=(clip[3]-clip[2])*.125f;
#endif
        for (int j=0;j<4;j++) out->m[4*i+j]=(s32)(clip[j]*4096);
    }
    if (translated && !reuse) {
        memcpy(camera_basis[slot].rows,out->m,sizeof camera_basis[slot].rows);
        camera_basis[slot].scale=scale;
    }
    glLoadMatrix4x4(out);
}

static bool outside_view(const Mesh *mesh) {
    unsigned sides=15;
    for (u32 i=0;i<mesh->n && sides;i++) {
        const Vertex *v=mesh->v+i;
        s64 p[3];
        for (int j=0;j<3;j++) {
            const int *m=clip_matrix.m+(j==2?3:j);
            p[j]=(s64)v->x*m[0]+(s64)v->y*m[4]+(s64)v->z*m[8]+(s64)4096*m[12];
        }
        s64 w=p[2]+4096;
        sides&=(p[0]<-w) | ((p[0]>w)<<1) | ((p[1]<-w)<<2) | ((p[1]>w)<<3);
    }
    return sides!=0;
}

static bool outside_bounds(const Mesh *mesh) {
    for (int axis=0;axis<2;axis++) {
        const int *p=clip_matrix.m+axis;
        for (int sign=-1;sign<=1;sign+=2) {
            s64 value=((s64)clip_matrix.m[15]+sign*(s64)p[12]+1)*4096;
            for (int k=0;k<3;k++) {
                s64 a=(s64)clip_matrix.m[k*4+3]+sign*(s64)p[k*4];
                value+=a*(a<0 ? mesh->low[k] : mesh->high[k]);
            }
            if (value<0) return true;
        }
    }
    return false;
}

static inline unsigned exponent(int size) {
    if (size<=8) return 0;
    if (size>=1024) return 7;
    return 29u-__builtin_clz((unsigned)size-1);
}

static int texel(int uv,u32 dim) {
    return (int)(((s64)uv*dim+32768)>>16);
}

static unsigned page_words(const TexPage *p) {
    return (p->w*p->h) >> (p->kind ? (p->kind&7)==1 ? 2 : 1 : 0);
}

static TexPage *reserve_page_impl(unsigned pixels,bool ahead) {
    unsigned limit=ahead && pass>1?pass-1:pass;
    unsigned first=page_first();
    int slot=-1;
    for (unsigned i=first;i<first+BANK_PAGES;i++) {
        if (used[i]>=limit) continue;
        if (slot<0 || !pages[i].id || recency(i)<recency(slot)) slot=i;
        if (!pages[i].id) break;
    }
    if (slot<0) return NULL;
    bool reverse=pixels<=4096;
    unsigned best=0,age=limit,pos=0;
    while (pos+pixels<=65536) {
        if (reverse && pos>=49152 && age<limit) break;
        unsigned newest=0,end=pos;
        for (unsigned i=first;i<first+BANK_PAGES;i++) {
            TexPage *q=pages+i;
            if (!q->id) continue;
            unsigned size=page_words(q);
            unsigned start=reverse?65536-q->offset-size:q->offset;
            if (start>=pos+pixels || start+size<=pos) continue;
            unsigned stamp=recency(i);
            if (stamp>=newest) { newest=stamp;end=start+size; }
        }
        if (newest<age) {
            age=newest;
            best=reverse?65536-pos-pixels:pos;
            if (!newest) break;
        }
        pos=(end+pixels-1)&-pixels;
    }
    if (age==limit) return NULL;
    if (age) for (unsigned i=first;i<first+BANK_PAGES;i++) {
        TexPage *q=pages+i;
        if (q->id && q->offset<best+pixels && q->offset+page_words(q)>best) {
            q->id=0;
            slot=i;
        }
    }
    prepared[first/32]&=~(1u<<(slot%32));
    if (ahead) prepared[first/32]|=1u<<(slot%32);
    used[slot]=pass;
    pages[slot].offset=best;
    return pages+slot;
}

static TexPage *reserve_page(unsigned pixels) {
    return reserve_page_impl(pixels,false);
}

static unsigned cooked_page(const Sheet *sheet,TexPage *p) {
    NitroRom *rom=nitroromGetSelf();
    unsigned file=sheet->file,len=nitroromGetFileSize(rom,file);
    unsigned at=12+4*((sheet->desc.width+15)/16)*((sheet->desc.height+15)/16);
    unsigned count=0;
    if (at>len || len-at<4 || !nitroromReadFile(rom,file,at,&count,4)) return 0;
    at+=4;
    if (count>(len-at)/12) return 0;
    u32 pos=p->x|((u32)p->y<<16);
    u32 shape=exponent(p->w)|(exponent(p->h)<<3)|(p->shift<<6);
    unsigned lo=0,hi=count;
    while (lo<hi) {
        unsigned mid=(lo+hi)/2;
        u32 rec[3];
        if (!nitroromReadFile(rom,file,at+mid*12,rec,sizeof rec)) return 0;
        if (rec[0]==pos && rec[1]==shape) {
            unsigned off=rec[2]&~15,kind=rec[2]&15,bytes=p->w*p->h*2;
            if ((off&511) || off<at+count*12 || off>len) return 0;
            if (!kind) return len-off>=bytes ? off : 0;
#ifdef NDS_DIRECT
            if (sprite_overlay && ((kind&7)==1 || (kind&7)==2)) {
                p->kind=kind;
                if (len-off>=page_words(p)*2+((kind&7)==1?32:512)) return off;
                p->kind=0;
            }
#endif
            return 0;
        }
        if (rec[0]<pos || (rec[0]==pos && rec[1]<shape)) lo=mid+1;
        else hi=mid;
    }
    return 0;
}

#ifdef NDS_DIRECT
static bool reserve_palette(TexPage *p,bool ahead) {
    u16 blocks[32];
    bool small=(p->kind&7)==1;
    unsigned limit=ahead && pass>1?pass-1:pass;
    for (unsigned retry=0;retry<2;retry++) {
        memset(blocks,0,sizeof blocks);
        for (unsigned i=0;i<CAP(pages);i++) {
            TexPage *q=pages+i;
            if (q==p || !q->id || !q->kind || (retry && used[i]<limit)) continue;
            blocks[q->palette/16]|=(q->kind&7)==1?1u<<(q->palette%16):65535;
        }
        unsigned j=0;
        if (small) {
            for (j=32;j && blocks[j-1]==65535;j--);
            if (!j) continue;
            p->palette=(j-1)*16+__builtin_ctz(~(unsigned)blocks[j-1]);
        } else {
            for (;j<32 && blocks[j];j++);
            if (j==32) continue;
            p->palette=j*16;
        }
        if (retry) for (unsigned i=0;i<CAP(pages);i++) {
            TexPage *q=pages+i;
            if (p==q || !q->id || !q->kind || q->palette/16!=p->palette/16) continue;
            if (!small || (q->kind&7)!=1 || q->palette==p->palette) q->id=0;
        }
        return true;
    }
    return false;
}
#endif

static u16 *page_buffer(TexPage *p) {
#ifdef NDS_DIRECT
    if (sprite_overlay) {
        if (!(displayed_banks&(1u<<scene_bank))) {
            if (scene_bank==1) vramSetBankB(VRAM_B_LCD);
            else vramSetBankD(VRAM_D_LCD);
            return scene_vram()+p->offset;
        }
        u16 *dst=stage_geometry(p->offset,page_words(p)*2);
        if (!dst) { p->id=0; used[p-pages]=0; }
        return dst;
    }
#endif
    if (!uploading) {
        vramSetBankB(VRAM_B_LCD);
        uploading=true;
    }
    return VRAM_B+p->offset;
}
static void cancel_page(TexPage *p,u16 *dst) {
#ifdef NDS_DIRECT
    if (sprite_overlay && (displayed_banks&(1u<<scene_bank))) unstage_geometry(dst,page_words(p)*2);
#endif
    p->id=0;
    used[p-pages]=0;
}

static TexPage *bind_page(u32 id,const Mesh *mesh,bool shared,bool ahead) {
    Sheet *sheet=sheets+id-1;
    const u16 *raw=dynamic_pixels[id-1];
    Desc d=sheet->desc;
    bool wide=shared && !raw && sheet->geometry && d.width<=1024 && d.height<=1024 &&
              d.width*d.height==32768;
retry:
    ;
    int left=texel(mesh->min_u,d.width),top=texel(mesh->min_v,d.height);
    int right=bound(texel(mesh->max_u,d.width),0,d.width);
    int bottom=bound(texel(mesh->max_v,d.height),0,d.height);
    if (wide || (shared && exponent(d.width)+exponent(d.height)<=8 && d.width<=1024 && d.height<=1024)) {
        left=top=0; right=d.width; bottom=d.height;
    }
    left=bound(left,0,d.width-1); top=bound(top,0,d.height-1);
    int w=right>left?right-left:1,h=bottom>top?bottom-top:1;
    unsigned ex=exponent(w),ey=exponent(h),shift=0;
    while (((!wide && ex+ey>8) || w>1024 || h>1024) && shift<12) {
        w=(w+1)/2; h=(h+1)/2; shift++;
        ex=exponent(w); ey=exponent(h);
    }
#ifdef NDS_DIRECT
    if (!ahead && sprite_overlay && !(drawing_banks&SCENE_BANKS)) {
        unsigned next=(displayed_banks&(1u<<scene_bank))?scene_bank^3:scene_bank;
        for (unsigned i=0;i<CAP(pages);i++) {
            if (pages[i].id!=id) continue;
            if (i/32==page_first()/32) { next=scene_bank;break; }
            next=scene_bank^3;
        }
        scene_bank=next;
    }
#endif
    unsigned first=page_first();
    for (unsigned i=first;i<first+BANK_PAGES;i++) {
        TexPage *p=&pages[i];
        if (p->id==id && p->x==left && p->y==top && p->w==(8<<ex) &&
            p->h==(8<<ey) && p->shift==(int)shift) {
            if (!ahead) prepared[first/32]&=~(1u<<(i%32));
            used[i]=pass;
            return p;
        }
    }
    unsigned pixels=64u<<(ex+ey);
    TexPage request={.id=id,.x=left,.y=top,.w=8<<ex,.h=8<<ey,.shift=shift};
    unsigned off=!raw && sheet->geometry ? cooked_page(sheet,&request) : 0;
    u16 *dst;
    if (ahead && !off) return NULL;
#ifdef NDS_DIRECT
    if (ahead && (drawing_banks&(1u<<scene_bank)) &&
        (page_words(&request)>2048 || sprite_bytes+deferred_bytes+4616>SPRITE_UPLOAD_BYTES-4096))
        return NULL;
#endif
    TexPage *p=wide && !request.kind ? NULL : reserve_page_impl(page_words(&request),ahead);
    if (p) {
        request.offset=p->offset;
        *p=request;
        dst=page_buffer(p);
        if (!dst) return NULL;
        if (off) {
            unsigned bytes=page_words(p)*2;
            NitroRom *rom=nitroromGetSelf();
            bool loaded=nitroromReadFile(rom,sheet->file,off,dst,bytes);
#ifdef NDS_DIRECT
            if (loaded && p->kind)
                loaded=reserve_palette(p,ahead) && sprite_palette(rom,sheet->file,off+bytes,p->palette,(p->kind&7)==1?32:512);
#endif
            if (loaded) {
                ember_page_uploads++;
                return p;
            }
            if (p->kind || ahead) {
                cancel_page(p,dst);
                p=NULL;
            }
        }
    }
    if (!p) {
        if (ahead) return NULL;
        if (wide) {
            wide=false;
            goto retry;
        }
        if (!request.kind || !(p=reserve_page(pixels))) return NULL;
        request.offset=p->offset;
        request.kind=0;
        *p=request;
        dst=page_buffer(p);
        if (!dst) return NULL;
    }
    {
        if (raw && !shift && !left && !top && p->w==d.width && p->h==d.height) {
            memcpy(dst,raw,pixels*sizeof *dst);
            ember_page_uploads++;
            return p;
        }
        int step=1<<shift;
        for (int y=0;y<p->h;) {
            int sy=bound(top+(y<<shift),0,d.height-1);
            int next=sy/16==(d.height-1)/16?p->h:y+((16-(sy&15)+step-1)>>shift);
            if (next>p->h) next=p->h;
            for (int x=0;x<p->w;) {
                int sx=bound(left+(x<<shift),0,d.width-1);
                int end=sx/16==(d.width-1)/16?p->w:x+((16-(sx&15)+step-1)>>shift);
                if (end>p->w) end=p->w;
                const u16 *tile=raw?raw:sheet_tile(id,sx,sy);
                if (!tile) { cancel_page(p,dst); return NULL; }
                int stride=raw?d.width:16,mask=raw?-1:15;
                int width=end-x;
                for (int j=y,ty=sy;j<next;j++,ty+=step) {
                    if (ty>=d.height) ty=d.height-1;
                    const u16 *row=tile+(ty&mask)*stride;
                    u16 *out=dst+j*p->w+x;
                    if (!shift && sx+width<=d.width) {
                        const u16 *in=row+(sx&mask);
                        if (!(((uintptr_t)out|(uintptr_t)in|(width*2))&3))
                            memcpy(out,in,width*2);
                        else for (int i=0;i<width;i++) ((volatile u16*)out)[i]=in[i];
                    } else {
                        int tx=sx;
                        for (int i=0;i<width;i++,tx+=step) {
                            if (tx>=d.width) tx=d.width-1;
                            out[i]=row[tx&mask];
                        }
                    }
                }
                x=end;
            }
            y=next;
        }
        ember_page_uploads++;
    }
    return p;
}

#ifdef NDS_DIRECT
volatile u32 ember_prefetch_textures;
static __attribute__((unused)) void prepare_geometry(void) {
    if (!sprite_overlay || !geometry_active || geometry_pages_dirty || sprite_ready || pass<2) return;
    unsigned active=scene_bank,spare=active^3;
    if ((displayed_banks|drawing_banks)&(1u<<spare)) return;
    while (pending_out!=pending_in && (u32)tickGetCount()-frame_begin<TICK_FREQ*26/1000) {
        u64 key=pending_nodes[pending_out%CAP(pending_nodes)];
        Node *node=NODE(key);
        if (!node || !node->pending || Scene_NodeVisibleInTree(key)) {
            if (node) node->pending=NULL;
            pending_out++;
            continue;
        }
        Part *p=node->pending;
        Mesh *mesh=MESH(p->p.mesh);
        Params *m=MAT(p->p.material);
        u64 id=node->draw.texture?node->draw.texture:m?m->texture:0;
        bool shared=node->draw.texture && node->parts->next;
        if (!p->hidden && mesh && m && id && id<=count && !dynamic_pixels[id-1] &&
            sheets[id-1].geometry && sheets[id-1].desc.width) {
            Desc d=sheets[id-1].desc;
            if (shared && d.width*d.height==32768 &&
                (u32)tickGetCount()-frame_begin>=TICK_FREQ*19/1000) break;
        } else mesh=NULL;
        node->pending=p->next;
        if (!p->next) pending_out++;
        if (!mesh) continue;
        u64 start=tickGetCount();
        unsigned before=ember_page_uploads;
        unsigned first=page_first();
        scene_bank=spare;
        for (unsigned i=first;i<first+BANK_PAGES;i++)
            if (used[i]==pass && pages[i].id==id) { scene_bank=active;break; }
        bind_page(id,mesh,shared,true);
        if (scene_bank==1) vramSetBankB(VRAM_B_TEXTURE_SLOT1);
        else vramSetBankD(VRAM_D_TEXTURE_SLOT2);
        scene_bank=active;
        ember_prefetch_textures+=ember_page_uploads-before;
        ember_texture_ticks+=tickGetCount()-start;
    }
}
#endif

#ifdef NDS_DIRECT
static u32 mesh_cell(const Mesh *mesh,u32 id,u32 w,u32 h,TexPage *cell) {
    if (!sprite_overlay || dynamic_pixels[id-1]) return 0;
    int x=texel(mesh->min_u,w),y=texel(mesh->min_v,h);
    if ((unsigned)x>=w || (unsigned)y>=h) return 0;
    int right=texel(mesh->max_u,w),bottom=texel(mesh->max_v,h);
    if (right<=x || bottom<=y || right>(int)w || bottom>(int)h ||
        ((x^(right-1))|(y^(bottom-1)))>>5) return 0;
    x&=~31;
    y&=~31;
    u32 format=sprite_page(id,x/32,y/32,false);
    if (format>1) {
        GFX_PAL_FORMAT=(format&65535)>>4;
        *cell=(TexPage){.x=x,.y=y,.w=32,.h=32};
    }
    return format;
}
#endif

static u32 page_format(const TexPage *page) {
    u32 format=(page->offset>>2)|(exponent(page->w)<<20)|(exponent(page->h)<<23)|(GL_RGBA<<26);
#ifdef NDS_DIRECT
    if (sprite_overlay) {
        format|=scene_bank<<14;
        drawing_banks|=1u<<scene_bank;
        if (page->kind) {
            unsigned type=(page->kind&7)==1?GL_RGB16:GL_RGB256;
            format=(format&~(7u<<26))|(type<<26);
            if (page->kind&8) format|=GL_TEXTURE_COLOR0_TRANSPARENT;
            GFX_PAL_FORMAT=(768*64+page->palette*32)>>4;
        }
    }
#endif
    return format;
}

static inline bool can_submit_quad(const Mesh *mesh,const TexPage *page,bool ortho) {
    if (!mesh->rectangles || page->shift) return false;
    if (ortho) return true;
    if (!mesh->indices) return !page->x && !page->y;
    return mesh->v[0].y==mesh->v[2].y;
}

static inline u32 inset_first_row(u32 top,u32 bottom) {
    int span=(s16)(bottom>>16)-(s16)(top>>16);
    if (span>=16) return top+(8u<<16);
    if (span<=-16) return top-(8u<<16);
    return top;
}

static __attribute__((noinline)) void draw_quads(const Mesh *mesh,const TexPage *page,u32 tw,u32 th) {
    u32 du=2048u-((u32)page->x<<16),dv=2048u-((u32)page->y<<16);
    unsigned last=mesh->indices?3:5;
    u32 n=mesh->indices ? 1 : mesh->n/6;
    if (n>2048-submitted) { failed_resource(); n=2048-submitted; }
    glBegin(GL_QUADS);
    for (u32 j=0;j<n;j++) {
        const Vertex *v=mesh->v+j*6;
        u32 l=(((u32)v[0].u*tw+du)>>12)&65535,r=(((u32)v[2].u*tw+du)>>12)&65535;
        u32 a=((u32)v[0].v*th+dv)<<4,b=((u32)v[2].v*th+dv)<<4;
        a&=0xffff0000u;
        b&=0xffff0000u;
        if (!camera.ortho) {
            if (mesh->indices) {
                if (!l && r==page->w*16u) { l+=4; r+=4; }
                if (!b && a==((u32)page->h<<20)) { a+=5u<<16; b+=5u<<16; }
            } else if (v[2].y>v[0].y) b=inset_first_row(b,a);
            else if (v[0].y>v[2].y) a=inset_first_row(a,b);
        }
        GFX_TEX_COORD=l|a;
        GFX_VERTEX16=v[0].xy;
        GFX_VERTEX16=v[0].zc;
        GFX_TEX_COORD=r|a;
        GFX_VERTEX16=v[1].xy;
        GFX_VERTEX16=v[1].zc;
        GFX_TEX_COORD=r|b;
        GFX_VERTEX16=v[2].xy;
        GFX_VERTEX16=v[2].zc;
        GFX_TEX_COORD=l|b;
        GFX_VERTEX16=v[last].xy;
        GFX_VERTEX16=v[last].zc;
    }
    glEnd();
    submitted+=n;
    ember_triangles+=2*n;
}

static __attribute__((noinline)) void draw_textured(const Mesh *mesh,const TexPage *page,u32 tw,u32 th,u32 tint) {
    u32 du=2048u-((u32)page->x<<16),dv=2048u-((u32)page->y<<16);
    u32 n=mesh->n/3;
    if (n>2048-submitted) { failed_resource(); n=2048-submitted; }
    u32 color=~0u;
    for (const Vertex *v=mesh->v,*end=v+3*n;v<end;v++) {
        u32 zc=v->zc;
        if (tint && color!=(zc>>16)) {
            color=zc>>16;
            glColor(modulate(color,tint));
        }
        u32 u=((u32)v->u*tw+du)>>12;
        u32 t=((u32)v->v*th+dv)>>12;
        GFX_TEX_COORD=(t<<16)|(u&65535);
        GFX_VERTEX16=v->xy;
        GFX_VERTEX16=zc;
    }
    submitted+=n;
    ember_triangles+=n;
}

static inline bool whole_page(const TexPage *page,u32 w,u32 h) {
    return page && !page->shift && !page->x && !page->y && page->w==w && page->h==h;
}

static void submit_mesh(Node *node,Mesh *mesh,const Params *m) {
    TexPage *page=NULL;
#ifdef NDS_DIRECT
    TexPage cell;
#endif
    u32 format=0,tw=0,th=0;
    load_transform(node,mesh->extent);
    if (m->texture) {
        if (m->texture>count || !sheets[m->texture-1].desc.width) { failed_resource(); return; }
        if (mesh->n<=12 ? outside_view(mesh) : outside_bounds(mesh)) return;
        tw=sheets[m->texture-1].desc.width;
        th=sheets[m->texture-1].desc.height;
        bool shared=node->draw.texture && node->parts && node->parts->next;
        if (shared && pass_atlas && pass_atlas->id==m->texture) {
            page=pass_atlas;
            format=page_format(page);
        } else {
            u64 start=tickGetCount();
#ifdef NDS_DIRECT
            if (!shared || !sheets[m->texture-1].geometry ||
                (tw*th!=32768 && exponent(tw)+exponent(th)>8))
                format=mesh_cell(mesh,m->texture,tw,th,&cell);
            if (format) page=&cell;
#endif
            if (!page) {
                page=bind_page(m->texture,mesh,shared,false);
                if (page) {
                    format=page_format(page);
                    if (shared && whole_page(page,tw,th)) pass_atlas=page;
                }
            }
            ember_texture_ticks+=tickGetCount()-start;
            if (format==1) return;
            if (!page) { failed_resource(); return; }
        }
    }
    unsigned attributes=POLY_ALPHA(31)|POLY_CULL_NONE;
#ifdef NDS_DIRECT
    const u8 *fade=NULL;
    if (sprite_overlay) {
        unsigned alpha=sprite_channel(m->color.a);
        if (!alpha) return;
        if (!page && m->vertex_color && mesh->has_alpha) {
            format=opacity_texture();
            if (!format) { failed_resource(); return; }
            fade=(const u8*)(mesh->v+mesh->n);
        }
        if (fade || alpha<31) {
            attributes=POLY_ALPHA(alpha)|POLY_CULL_NONE|POLY_ID(63);
            if (m->write_depth) attributes|=1u<<11;
        }
    }
#endif
    GFX_TEX_FORMAT=format;
    glPolyFmt(attributes);
    u16 tint=solid(m->color);
    glColor(tint);
    if (page && can_submit_quad(mesh,page,camera.ortho)) {
        draw_quads(mesh,page,tw,th);
        return;
    }
    glBegin(GL_TRIANGLES);
    unsigned first=submitted;
    if (page && !mesh->indices && !page->shift) {
        draw_textured(mesh,page,tw,th,m->vertex_color?tint:0);
        glEnd();
        return;
    }
    u32 len=mesh->indices?mesh->ni:mesh->n;
    for (u32 j=0;j+2<len;j+=3) {
        if (submitted>=2048) { failed_resource(); break; }
        for (unsigned k=j;k<j+3;k++) {
            Vertex *v=&mesh->v[mesh->indices?mesh->indices[k]:k];
            if (m->vertex_color) glColor(modulate(v->color,tint));
            if (page) {
                int u=(((s64)v->u*tw+2048)>>12)-page->x*16;
                int t=(((s64)v->v*th+2048)>>12)-page->y*16;
                glTexCoord2t16(u>>page->shift,t>>page->shift);
            }
#ifdef NDS_DIRECT
            else if (fade) glTexCoord2t16(8+16*fade[v-mesh->v],8);
#endif
            glVertex3v16(v->x,v->y,v->z);
        }
        submitted++;
    }
    glEnd();
    ember_triangles+=submitted-first;
}

static void capture_geometry(void) {
    u64 start=tickGetCount();
#ifdef NDS_DIRECT
    if (sprite_overlay) {
        if (scene_bank==1) vramSetBankB(VRAM_B_TEXTURE_SLOT1);
        else vramSetBankD(VRAM_D_TEXTURE_SLOT2);
        return;
    }
#endif
    if (uploading) vramSetBankB(VRAM_B_TEXTURE_SLOT0);
    glFlush(0);
#ifdef NDS_DIRECT
    bgShow(0);
#else
    swiWaitForVBlank();
    REG_DISPCAPCNT=DCAP_ENABLE|DCAP_SIZE(DCAP_SIZE_256x192)|DCAP_SRC_A(DCAP_SRC_A_3DONLY)|
        DCAP_BANK(surface==VRAM_A?DCAP_BANK_VRAM_A:DCAP_BANK_VRAM_D);
    swiWaitForVBlank();
#endif
    ember_capture_ticks+=tickGetCount()-start;
}
