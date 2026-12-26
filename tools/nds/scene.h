#include <stdlib.h>
#include <math.h>
typedef struct { float x,y,z; } V3;
typedef struct { float x,y,z,w; } Rotation;
typedef struct { V3 t; Rotation q; V3 s; } Local;
typedef struct { V3 pos; Rotation q; u32 ortho; float fov,height,near_z,far_z; } Camera;
typedef struct { u32 kind,n,offset,reserved; } Stream;
typedef struct { u64 mesh,material; } Primitive;
typedef struct {
    u32 size,reserved;
    Color4 color;
    float properties[14];
    u64 texture,other[4];
    u8 two_sided,unlit,vertex_color,flat,write_depth,test_depth,tone,fog;
    u8 tail[104];
} Params;
_Static_assert(sizeof(Params)==232 && offsetof(Params,texture)==80,"MaterialParams ABI");
typedef struct Part { Primitive p; bool hidden; struct Part *next; } Part;
typedef struct { u64 texture; Color4 tint; float opacity; u32 depth; int order; u32 flags; } Draw;
typedef struct {
    Local local;
    Draw draw;
    u64 parent;
    char *name;
    bool hidden;
    u16 children;
    Part *parts,*last;
#ifdef NDS_DIRECT
    Part *pending;
#endif
} Node;
#ifdef NDS_HARDWARE
typedef struct {
    union { struct { s16 x,y; }; u32 xy; };
    union { struct { s16 z; u16 color; }; u32 zc; };
    s32 u,v;
} Vertex;
static void discard_geometry(u32 id);
#else
typedef struct { V3 p; Vec uv; u16 color; } Vertex;
#endif
typedef struct {
    u32 n,ni; Vertex *v; u16 *indices; float extent;
#ifdef NDS_HARDWARE
    s32 min_u,min_v,max_u,max_v;
    s16 low[3], high[3];
    bool rectangles;
    bool has_alpha;
#endif
} Mesh;
volatile u32 ember_upload_ticks;
static Node *nodes[256] __attribute__((section(".sbss.ember_nodes")));
static Mesh *meshes[256] __attribute__((section(".sbss.ember_meshes")));
static Params *materials[64];
static u32 node_gen[256] __attribute__((section(".sbss.ember_nodes")));
static u32 mesh_gen[256] __attribute__((section(".sbss.ember_meshes")));
static u32 mat_gen[64];
static Camera camera;
static bool camera_on=true;
volatile u32 ember_triangles,ember_scene_frames,ember_scene_ticks,ember_scene_failed;
#define CAP(a) (sizeof(a)/sizeof(*(a)))
#define SLOT(id) ((u32)(id)-1)
#define LOOKUP(a,g,id) (SLOT(id)<CAP(a) && (id)>>32==(g)[SLOT(id)] ? (a)[SLOT(id)] : NULL)
#define NODE(id) LOOKUP(nodes,node_gen,id)
#define MESH(id) LOOKUP(meshes,mesh_gen,id)
#define MAT(id) LOOKUP(materials,mat_gen,id)
static u64 handle(u32 *gen,u32 i) { return ((u64)gen[i]<<32)|(i+1); }
static int valid_material(u64 id) { return MAT(id)!=NULL; }
static u64 failed_resource(void) { ember_scene_failed++; return 0; }

static u64 Scene_NodeSpawn(u64 parent) {
    Node *owner=NODE(parent);
    if (parent && !owner) return 0;
    for (u32 i=0;i<CAP(nodes);i++) if (!nodes[i]) {
        Node *n=calloc(1,sizeof *n);
        if (!n) break;
        n->local=(Local){{0,0,0},{0,0,0,1},{1,1,1}};
        n->parent=parent;
        if (owner) owner->children++;
        n->draw=(Draw){.tint={1,1,1,1},.opacity=1};
        nodes[i]=n;
        return handle(node_gen,i);
    }
    return failed_resource();
}
static int Scene_NodeIsAlive(u64 id) { return NODE(id)!=NULL; }
static int Scene_NodeDrawGet(u64 id,Draw *d) {
    Node *n=NODE(id);
    if (!n || !d) return 0;
    *d=n->draw;
    return 1;
}
static u32 Scene_NodeDrawSet(u64 id,const Draw *d,u32 mask,u32 subtree) {
    Node *n=NODE(id);
    if (!n || !d) return 0;
    if (mask&1) n->draw.tint=d->tint;
    if (mask&2) n->draw.opacity=d->opacity;
    if (mask&4) n->draw.texture=d->texture;
    if (mask&8) n->draw.depth=d->depth;
    if (mask&16) n->draw.order=d->order;
    u32 changes=1;
    if (subtree && n->children) for (unsigned i=0;i<CAP(nodes);i++)
        if (nodes[i] && nodes[i]->parent==id)
            changes+=Scene_NodeDrawSet(handle(node_gen,i),d,mask,1);
    return changes;
}
static u64 Scene_NodeParent(u64 id) { Node *n=NODE(id); return n?n->parent:0; }
static int Scene_NodeNameSet(u64 id,const char *s,size_t len) {
    Node *n=NODE(id);
    if (!n || len>4096 || (len && !s)) return 0;
    char *name=malloc(len+1);
    if (!name) return 0;
    if (len) memcpy(name,s,len);
    name[len]=0;
    free(n->name); n->name=name;
    return 1;
}
static u32 Scene_NodeNameLen(u64 id) { Node *n=NODE(id); return n && n->name?strlen(n->name):0; }
static u32 Scene_NodeName(u64 id,char *out,u32 len) {
    u32 size=Scene_NodeNameLen(id);
    if (size>len) size=len;
    if (size) memcpy(out,NODE(id)->name,size);
    return size;
}
static int Scene_NodeVisible(u64 id) { Node *n=NODE(id); return n && !n->hidden; }
static int Scene_NodeVisibleInTree(u64 id) {
    if (!id) return 0;
    while (id) {
        Node *n=NODE(id);
        if (!n || n->hidden) return 0;
        id=n->parent;
    }
    return 1;
}
static int Scene_NodeVisibleSet(u64 id,u32 v) { Node *n=NODE(id); if (!n) return 0; n->hidden=!v; return 1; }
static int Scene_NodeLocalSet(u64 id,const Local *v) { Node *n=NODE(id); if (!n || !v) return 0; n->local=*v; return 1; }
static int Scene_NodeLocalGet(u64 id,Local *v) { Node *n=NODE(id); if (!n || !v) return 0; *v=n->local; return 1; }
static int Scene_NodeTranslationSet(u64 id,const V3 *v) { Node *n=NODE(id); if (!n || !v) return 0; n->local.t=*v; return 1; }
static int Scene_NodeRotationSet(u64 id,const Rotation *v) { Node *n=NODE(id); if (!n || !v) return 0; n->local.q=*v; return 1; }
static int Scene_NodeScaleSet(u64 id,const V3 *v) { Node *n=NODE(id); if (!n || !v) return 0; n->local.s=*v; return 1; }
static Part **part_at(Node *n,u32 i) {
    Part **p=&n->parts;
    while (*p && i--) p=&(*p)->next;
    return p;
}
#ifdef NDS_DIRECT
static u64 pending_nodes[16];
static unsigned pending_in,pending_out;
#endif
static int Scene_NodeMeshAdd(u64 id,u64 mesh,u64 material) {
    Node *n=NODE(id);
    if (!n || !MESH(mesh) || !MAT(material)) return 0;
    Part *p=calloc(1,sizeof *p);
    if (!p) return failed_resource();
    p->p=(Primitive){mesh,material};
    if (n->last) n->last->next=p;
    else n->parts=p;
    n->last=p;
#ifdef NDS_DIRECT
    if (!n->pending && pending_in-pending_out<CAP(pending_nodes) && !Scene_NodeVisibleInTree(id)) {
        n->pending=p;
        pending_nodes[pending_in++%CAP(pending_nodes)]=id;
    }
#endif
    return 1;
}
static u32 Scene_NodeMeshCount(u64 id) {
    Node *n=NODE(id); u32 count=0;
    if (n) for (Part *p=n->parts;p;p=p->next) count++;
    return count;
}
static int Scene_NodeMeshSet(u64 id,u32 i,const Primitive *v) {
    Node *n=NODE(id); Part *p=n?*part_at(n,i):NULL;
    if (!p || !v || !MESH(v->mesh) || !MAT(v->material)) return 0;
    p->p=*v; return 1;
}
static int Scene_NodeMeshGet(u64 id,u32 i,Primitive *v) {
    Node *n=NODE(id); Part *p=n?*part_at(n,i):NULL;
    if (!p || !v) return 0;
    *v=p->p; return 1;
}
static int Scene_NodeMeshVisibleSet(u64 id,u32 i,u32 v) {
    Node *n=NODE(id); Part *p=n?*part_at(n,i):NULL;
    if (!p) return 0;
    p->hidden=!v; return 1;
}
static int Scene_NodeMeshClear(u64 id) {
    Node *n=NODE(id);
    if (!n) return 0;
    n->last=NULL;
#ifdef NDS_DIRECT
    n->pending=NULL;
#endif
    while (n->parts) {
        Part *p=n->parts; n->parts=p->next; free(p);
    }
    return 1;
}
static u32 Scene_NodeDespawn(u64 id) {
    Node *n=NODE(id);
    if (!n) return 0;
    u32 removed=1;
    for (u32 i=0;n->children && i<CAP(nodes);i++)
        if (nodes[i] && nodes[i]->parent==id)
            removed+=Scene_NodeDespawn(handle(node_gen,i));
    if (n->parent) NODE(n->parent)->children--;
    Scene_NodeMeshClear(id);
    free(n->name); free(n);
    nodes[SLOT(id)]=NULL; node_gen[SLOT(id)]++;
    return removed;
}

static u64 Asset_MaterialCreateParams(const char *s,size_t len,const Params *p) {
    if (!p || p->size<sizeof *p) return 0;
    for (unsigned i=0;i<CAP(materials);i++) if (!materials[i]) {
        materials[i]=malloc(sizeof *p);
        if (!materials[i]) break;
        *materials[i]=*p;
        return handle(mat_gen,i);
    }
    return failed_resource();
}
static int Asset_MaterialParamsGet(u64 id,Params *out) {
    Params *p=MAT(id);
    if (!p || !out || out->size<sizeof *p) return 0;
    *out=*p; return 1;
}
static int Asset_MaterialParamsSet(u64 id,const Params *in) {
    Params *p=MAT(id);
    if (!p || !in || in->size<sizeof *p) return 0;
    *p=*in; return 1;
}
static int Asset_MaterialUniformsSet(u64 id,u32 first,const Color4 *v,u32 n) {
    return valid_material(id) && first<=16 && n<=16-first;
}
static int Asset_MaterialDestroy(u64 id) {
    Params *p=MAT(id);
    if (!p) return 0;
    free(p); materials[SLOT(id)]=NULL; mat_gen[SLOT(id)]++; return 1;
}

static int Asset_TextureWrite(u64 id,u32 x,u32 y,u32 w,u32 h,const u8 *data,u32 len) {
    if (!id || id>count || !dynamic_pixels[id-1] || !data) return 0;
    Desc d=sheets[id-1].desc;
    if (x>d.width || w>d.width-x || y>d.height || h>d.height-y || len!=w*h*4) return 0;
#ifdef NDS_HARDWARE
    discard_geometry(id);
#endif
    for (u32 j=0;j<h;j++) {
        u16 *dst=dynamic_pixels[id-1]+(y+j)*d.width+x;
        for (u32 i=0;i<w;i++,data+=4)
            dst[i]=(data[0]>>3)|((data[1]>>3)<<5)|((data[2]>>3)<<10)|((data[3]>>7)<<15);
    }
    return 1;
}
static u64 Asset_TextureCreate(const char *s,size_t len,const Desc *d,const u8 *data,u32 bytes) {
    if (!d || !d->width || !d->height || d->width>4096 || d->height>4096 ||
        (bytes && (!data || bytes!=d->width*d->height*4))) return 0;
    u32 i=0;
    while (i<count && (sheets[i].desc.width || sheets[i].pending)) i++;
    if (i>=CAP(sheets)) return failed_resource();
    u16 *buf=calloc(d->width*d->height,2);
    if (!buf) return failed_resource();
    if (i==count) count++;
    sheets[i]=(Sheet){.desc=*d}; dynamic_pixels[i]=buf;
    if (bytes) Asset_TextureWrite(i+1,0,0,d->width,d->height,data,bytes);
    return i+1;
}
static int Asset_TextureUpdate(u64 id,const Desc *d,const u8 *data,u32 bytes) {
    if (!d || !id || id>count || d->width!=sheets[id-1].desc.width || d->height!=sheets[id-1].desc.height) return 0;
    return Asset_TextureWrite(id,0,0,d->width,d->height,data,bytes);
}
static int Asset_TextureDestroy(u64 id) {
    if (!id || id>count || !sheets[id-1].desc.width || sheets[id-1].pending) return 0;
    for (unsigned i=0;i<CAP(tags);i++) if ((tags[i]>>24)==id) tags[i]=0;
#ifdef NDS_DIRECT
    top_count[0]=top_count[1]=0;
    if (uses_texture(previous_panel.quads,previous_panel.count,id)) panel_discard();
#endif
    free(dynamic_pixels[id-1]); dynamic_pixels[id-1]=NULL;
#ifdef NDS_HARDWARE
    if (uses_texture((const Quad*)VRAM_I,saved_count,id)) saved_count=0;
    discard_geometry(id);
#endif
    sheets[id-1]=(Sheet){0}; return 1;
}

#ifdef NDS_HARDWARE
static inline __attribute__((always_inline)) u32 stream_word(const u8 *p) {
    if ((uintptr_t)p&3)
        return p[0]|((u32)p[1]<<8)|((u32)p[2]<<16)|((u32)p[3]<<24);
    u32 value;
    memcpy(&value,__builtin_assume_aligned(p,4),sizeof value);
    return value;
}
static inline __attribute__((always_inline)) int vertex_fixed(const u8 *p,unsigned power) {
    u32 value=stream_word(p);
    int shift=150-(int)power-(int)((value>>23)&255);
    if (shift>=24) return 0;
    u32 m=(value&0x7fffff)|0x800000;
    int a=shift>=0 ? m>>shift : m<<-shift;
    return value>>31 ? -a : a;
}
#endif
static int upload(Mesh *m,const Stream *streams,u32 n,const u8 *data,u32 len) {
    if (!streams || !data || n>9) return 0;
    u32 nv=m->n,ni=m->ni;
    u32 seen=0;
    bool indexed=m->indices!=NULL;
    for (u32 i=0;i<n;i++) {
        Stream s=streams[i];
        u32 stride=s.kind==1?12:s.kind==4?8:s.kind==8?16:s.kind==64?4:0;
        if (!stride) continue;
        if (seen&s.kind) return 0;
        seen|=s.kind;
        if (s.offset>len || s.n>(len-s.offset)/stride || (s.offset&3)) return 0;
        if (s.kind==1) nv=s.n;
        if (s.kind==64) { ni=s.n; indexed=true; }
    }
    if (!nv || nv>65535 || ni>65535*3) return 0;
    if (!(seen&64) && nv<m->n)
        for (u32 j=0;j<ni;j++) if (m->indices[j]>=nv) return 0;
#ifdef NDS_HARDWARE
    unsigned power=12;
#endif
#ifdef NDS_DIRECT
    bool fade=m->has_alpha && nv==m->n;
#endif
    for (u32 i=0;i<n;i++) {
        Stream s=streams[i];
#ifdef NDS_HARDWARE
        if (s.kind==1 || s.kind==4) {
            u32 peak=0;
            for (u32 j=0;j<s.n*(s.kind==1?3:2);j++) {
                u32 a=stream_word(data+s.offset+j*4)&0x7fffffffu;
                if (a>peak) peak=a;
            }
            const u32 limit=0x46fffe00u;
            if (peak>limit) return 0;
            if (s.kind==1) while (power && peak>limit-(power<<23)) power--;
        }
#endif
        if ((s.kind==4 || s.kind==8) && s.n && s.n!=nv) return 0;
#ifdef NDS_DIRECT
        if (s.kind==8 && s.n) {
            fade=false;
            for (u32 j=0;j<s.n;j++) {
                if (stream_word(data+s.offset+j*16+12)!=0x3f800000u) { fade=true; break; }
            }
        }
#endif
        if (s.kind==64) {
            const u32 *idx=(const u32 *)(data+s.offset);
            for (u32 j=0;j<ni;j++) if (idx[j]>=nv) return 0;
        }
    }
    Vertex *v=m->v;
    unsigned stride=sizeof *v;
    bool allocate=nv!=m->n;
#ifdef NDS_DIRECT
    stride+=fade;
    allocate|=fade && !m->has_alpha;
#endif
    if (allocate) {
        v=calloc(nv,stride);
        if (!v) return failed_resource();
        if (nv==m->n) memcpy(v,m->v,nv*sizeof *v);
        else for (u32 i=0;i<nv;i++) v[i].color=0xffff;
    }
    if (indexed && (!m->indices || ni!=m->ni)) {
        u16 *idx=malloc((ni?ni:1)*2);
        if (!idx) { if (v!=m->v) free(v); return failed_resource(); }
        free(m->indices); m->indices=idx;
    }
    if (v!=m->v) {
        free(m->v); m->v=v;
#ifdef NDS_HARDWARE
        if (nv!=m->n) m->min_u=m->min_v=m->max_u=m->max_v=0;
#endif
    }
#ifdef NDS_DIRECT
    m->has_alpha=fade;
#endif
    m->n=nv; m->ni=ni;
    for (u32 i=0;i<n;i++) {
        Stream s=streams[i];
        if (s.kind!=1 && s.kind!=4 && s.kind!=8 && s.kind!=64) continue;
        const u8 *p=data+s.offset;
#ifdef NDS_HARDWARE
        if (s.kind==1) m->extent=4096u>>power;
#endif
        for (u32 j=0;j<s.n;j++) switch (s.kind) {
#ifdef NDS_HARDWARE
            case 1: {
                const u8 *a=p+j*12;
                v[j].x=vertex_fixed(a,power);
                v[j].y=vertex_fixed(a+4,power);
                v[j].z=vertex_fixed(a+8,power);
                if (nv>12) {
                    const s16 coords[]={v[j].x,v[j].y,v[j].z};
                    for (int k=0;k<3;k++) {
                        if (!j || coords[k]<m->low[k]) m->low[k]=coords[k];
                        if (!j || coords[k]>m->high[k]) m->high[k]=coords[k];
                    }
                }
                break;
            }
            case 4: {
                v[j].u=vertex_fixed(p+j*8,16);
                v[j].v=vertex_fixed(p+j*8+4,16);
                if (!j || v[j].u<m->min_u) m->min_u=v[j].u;
                if (!j || v[j].u>m->max_u) m->max_u=v[j].u;
                if (!j || v[j].v<m->min_v) m->min_v=v[j].v;
                if (!j || v[j].v>m->max_v) m->max_v=v[j].v;
                break;
            }
#else
            case 1: memcpy(&v[j].p,p+j*12,12); break;
            case 4: memcpy(&v[j].uv,p+j*8,8); break;
#endif
            case 8: {
                const Color4 *colors=(const Color4*)p;
#ifdef NDS_DIRECT
                if (fade) ((u8*)(v+nv))[j]=sprite_channel(colors[j].a);
#endif
                v[j].color=j && !memcmp(colors+j,colors+j-1,12) ? v[j-1].color : solid(colors[j]);
                break;
            }
            case 64: m->indices[j]=((const u32 *)p)[j]; break;
        }
    }
#ifdef NDS_HARDWARE
    bool indexed_quad=false;
    if (m->indices && nv==4 && ni==6) {
        const u16 *i=m->indices;
        indexed_quad=i[0]==0 && i[1]==1 && i[2]==2 &&
            ((i[3]==0 && i[4]==2 && i[5]==3) || (i[3]==2 && i[4]==3 && i[5]==0));
    }
    if (indexed_quad && (seen&1) && power) {
        unsigned bits=0;
        for (u32 j=0;j<4;j++) bits|=v[j].x|v[j].y|v[j].z;
        if (!(bits&((1u<<power)-1))) {
            for (u32 j=0;j<4;j++) {
                v[j].x>>=power;
                v[j].y>>=power;
                v[j].z>>=power;
            }
            m->extent=4096;
        }
    }
    m->rectangles=!m->has_alpha && (indexed_quad || (!m->indices && nv%6==0));
    for (u32 j=0;m->rectangles && j<nv;j+=6) {
        Vertex *p=v+j, *last=p+(indexed_quad?3:5);
        m->rectangles=(indexed_quad || (!memcmp(p,p+3,sizeof *p) && !memcmp(p+2,p+4,sizeof *p))) &&
            p[0].x==last->x && p[1].x==p[2].x && p[0].y==p[1].y && p[2].y==last->y &&
            p[0].z==p[1].z && p[2].z==last->z &&
            p[0].u==last->u && p[1].u==p[2].u && p[0].v==p[1].v && p[2].v==last->v &&
            p[0].color==0xffff && p[1].color==0xffff && p[2].color==0xffff && last->color==0xffff;
    }
#endif
    return 1;
}
static u64 Asset_MeshCreateStreams(const char *name,size_t size,u32 topology,const Stream *s,u32 n,const u8 *p,u32 len) {
    if (topology) return 0;
    for (u32 i=0;i<CAP(meshes);i++) if (!meshes[i]) {
        Mesh *m=calloc(1,sizeof *m);
        if (!m) break;
        u64 start=tickGetCount();
        int ok=upload(m,s,n,p,len);
        ember_upload_ticks+=tickGetCount()-start;
        if (!ok) { free(m); return 0; }
        meshes[i]=m;
        return handle(mesh_gen,i);
    }
    return failed_resource();
}
static int Asset_MeshUpdateStreams(u64 id,const Stream *s,u32 n,const u8 *p,u32 len) {
    u64 start=tickGetCount();
    Mesh *m=MESH(id);
    int ok=m && upload(m,s,n,p,len);
    ember_upload_ticks+=tickGetCount()-start;
    return ok;
}
static int Asset_MeshDestroy(u64 id) {
    Mesh *m=MESH(id); if (!m) return 0;
    free(m->v); free(m->indices); free(m);
    meshes[SLOT(id)]=NULL; mesh_gen[SLOT(id)]++; return 1;
}
static void Render_CameraSet(const Camera *v) {
    if (!v) return;
    camera=*v;
    if (!camera.fov) camera.fov=1.04719755f;
    if (!camera.height) camera.height=10;
    if (!camera.near_z) camera.near_z=.1f;
    if (!camera.far_z) camera.far_z=1000;
    if (!camera.q.x && !camera.q.y && !camera.q.z && !camera.q.w) camera.q.w=1;
}
static void Render_CameraGet(Camera *v) { if (v) *v=camera; }
static void Render_CameraEnabledSet(u32 v) { camera_on=v!=0; }
static u32 Render_CameraEnabledGet(void) { return camera_on; }
static void Render_CameraReset(void) { Render_CameraSet(&(Camera){0}); }
static int Render_PostEffectUniformsSet(u64 id,u32 first,const Color4 *v,u32 n) { return 0; }

static V3 cross3(V3 a,V3 b) {
    return (V3){a.y*b.z-a.z*b.y,a.z*b.x-a.x*b.z,a.x*b.y-a.y*b.x};
}
static V3 rotate3(V3 v,Rotation r) {
    V3 axis={r.x,r.y,r.z};
    V3 t=cross3(axis,v),s=cross3(axis,t);
    return (V3){v.x+2*(r.w*t.x+s.x),v.y+2*(r.w*t.y+s.y),v.z+2*(r.w*t.z+s.z)};
}
static void Render_CameraViewProj(float *out) {
    if (!camera.far_z) Render_CameraReset();
    float sy=camera.ortho?2/camera.height:1/tanf(.5f*camera.fov);
    float range=camera.near_z-camera.far_z;
    Rotation inv=camera.q; inv.w=-inv.w;
    V3 basis[]={{1,0,0},{0,1,0},{0,0,1},{-camera.pos.x,-camera.pos.y,-camera.pos.z}};
    for (int i=0;i<4;i++) {
        V3 p=rotate3(basis[i],inv);
        float w=i==3;
        out[4*i]=p.x*sy*.75f;
        out[4*i+1]=p.y*sy;
        out[4*i+2]=(p.z+w*camera.near_z)*(camera.ortho?1:camera.far_z)/range;
        out[4*i+3]=camera.ortho?w:-p.z;
    }
}
static int Render_WorldToScreen(const V3 *point,V3 *screen) {
    if (!point || !screen) return 0;
    float m[16],clip[4];
    Render_CameraViewProj(m);
    for (int i=0;i<4;i++)
        clip[i]=point->x*m[i]+point->y*m[4+i]+point->z*m[8+i]+m[12+i];
    if (clip[3]<=0) return 0;
    *screen=(V3){128*(1+clip[0]/clip[3]),96*(1-clip[1]/clip[3]),clip[2]/clip[3]};
    return 1;
}
#ifndef NDS_HARDWARE
typedef struct { int x,y,z; float u,v; u16 color; } Point;
static bool project(Node *node,Vertex v,float factor,Point *p) {
    V3 a=v.p;
    for (Node *n=node;n;n=NODE(n->parent)) {
        Local t=n->local;
        a=rotate3((V3){a.x*t.s.x,a.y*t.s.y,a.z*t.s.z},t.q);
        a.x+=t.t.x; a.y+=t.t.y; a.z+=t.t.z;
    }
    Rotation inv=camera.q; inv.w=-inv.w;
    a=rotate3((V3){a.x-camera.pos.x,a.y-camera.pos.y,a.z-camera.pos.z},inv);
    float depth=-a.z;
    if (!(depth>=camera.near_z && depth<=camera.far_z)) return false;
    if (!camera.ortho) factor/=depth;
    float x=128+a.x*factor,y=96-a.y*factor;
    if (!(fabsf(x)<8192 && fabsf(y)<8192)) return false;
    *p=(Point){x,y,(depth-camera.near_z)*65534/(camera.far_z-camera.near_z),v.uv.x,v.uv.y,v.color};
    return true;
}

static int edge(Point a,Point b,int x,int y) {
    return (b.x-a.x)*(y-a.y)-(b.y-a.y)*(x-a.x);
}
#endif
static inline unsigned product5(unsigned a,unsigned b) {
    return (a*b*33+31)>>10;
}
static u16 modulate(u16 a,u16 b) {
    if (b==0xffff) return a;
    return 0x8000|product5(a&31,b&31)|(product5((a>>5)&31,(b>>5)&31)<<5)|
        (product5((a>>10)&31,(b>>10)&31)<<10);
}
#ifdef NDS_HARDWARE
#include "geometry.h"
#else
static int interpolate(int a,int b,int c,int w1,int w2) {
    return a+(((b-a)*w1+(c-a)*w2)>>14);
}
static inline int MIN(int a,int b) { return a<b?a:b; }
static inline int MAX(int a,int b) { return a>b?a:b; }
static void triangle(Point a,Point b,Point c,const Params *m) {
    int area=edge(a,b,c.x,c.y);
    if (!area) return;
    if (area<0) { Point tmp=b; b=c; c=tmp; area=-area; }
    int l=bound(MIN(a.x,MIN(b.x,c.x)),0,256),r=bound(MAX(a.x,MAX(b.x,c.x)),0,256);
    int top=bound(MIN(a.y,MIN(b.y,c.y)),0,192),bottom=bound(MAX(a.y,MAX(b.y,c.y)),0,192);
    if (l>=r || top>=bottom) return;
    u32 texture=m->texture<=count?m->texture:0;
    Desc d=texture?sheets[texture-1].desc:(Desc){0};
    if (texture && (!d.width || !d.height)) return;
    int u[3]={a.u*d.width,b.u*d.width,c.u*d.width};
    int v[3]={a.v*d.height,b.v*d.height,c.v*d.height};
    u64 reciprocal=((1ULL<<44)+area-1)/area;
    u16 tint=solid(m->color);
    ember_triangles++;
    for (int y=top;y<bottom;y++) {
        int f=edge(c,a,l,y),g=edge(a,b,l,y);
        for (int x=l;x<r;x++,f+=c.y-a.y,g+=a.y-b.y) {
            if (f<0 || g<0 || f+g>area) continue;
            int w1=(f*reciprocal)>>30,w2=(g*reciprocal)>>30;
            int z=interpolate(a.z,b.z,c.z,w1,w2);
            int k=y*256+x;
            if (m->test_depth && z>VRAM_E[k]) continue;
            u16 color=0xffff;
            if (texture) {
                int tx=bound(interpolate(u[0],u[1],u[2],w1,w2),0,d.width-1);
                int ty=bound(interpolate(v[0],v[1],v[2],w1,w2),0,d.height-1);
                color=pixel(texture,tx,ty);
                if (!(color&0x8000)) continue;
            }
            if (m->vertex_color) {
                u16 shade=0x8000;
                for (int j=0;j<15;j+=5)
                    shade|=interpolate((a.color>>j)&31,(b.color>>j)&31,(c.color>>j)&31,w1,w2)<<j;
                color=modulate(color,shade);
            }
            if (m->write_depth) VRAM_E[k]=z;
            surface[k]=modulate(color,tint);
        }
    }
}
#endif
static void draw_scene(void) {
    rendered=true;
    if (!camera_on || !(camera.far_z>camera.near_z)) return;
    u64 start=tickGetCount();
    if (!video) { begin_display(); clear_display(); }
#ifdef NDS_HARDWARE
    begin_geometry();
#else
    dmaFillHalfWords(0xffff,VRAM_E,256*192*2);
    float factor=camera.ortho?192/camera.height:96/tanf(camera.fov*.5f);
#endif
    for (u32 i=0;i<CAP(nodes);i++) {
        Node *n=nodes[i];
        if (!n || !n->parts || !Scene_NodeVisibleInTree(handle(node_gen,i))) continue;
        if (n->draw.opacity<=0 || n->draw.tint.a<=0) continue;
        const Params *last_material=NULL;
        Params local={0};
        for (Part *part=n->parts;part;part=part->next) {
            Mesh *mesh=MESH(part->p.mesh);
            Params *m=MAT(part->p.material);
            if (part->hidden || !mesh || !m || m->color.a<=0) continue;
            if (last_material!=m) {
                last_material=m;
                local=*m;
                if (n->draw.texture) local.texture=n->draw.texture;
                if (n->draw.depth) local.write_depth=n->draw.depth==1;
                if (n->draw.tint.r!=1) local.color.r*=n->draw.tint.r;
                if (n->draw.tint.g!=1) local.color.g*=n->draw.tint.g;
                if (n->draw.tint.b!=1) local.color.b*=n->draw.tint.b;
                if (n->draw.opacity!=1 || n->draw.tint.a!=1) local.color.a*=n->draw.opacity*n->draw.tint.a;
            }
            if (local.color.a<=0) continue;
#ifdef NDS_HARDWARE
            submit_mesh(n,mesh,&local);
#else
            u32 len=mesh->indices?mesh->ni:mesh->n;
            for (u32 j=0;j+2<len;j+=3) {
                Point p[3];
                unsigned k=0;
                for (;k<3;k++) {
                    unsigned idx=mesh->indices?mesh->indices[j+k]:j+k;
                    if (idx>=mesh->n || !project(n,mesh->v[idx],factor,p+k)) break;
                }
                if (k==3) triangle(p[0],p[1],p[2],&local);
            }
#endif
        }
    }
#ifdef NDS_HARDWARE
    capture_geometry();
#endif
    ember_scene_frames++;
    ember_scene_ticks+=tickGetCount()-start;
}
