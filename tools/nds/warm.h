enum { CUE_OVERLAY=1, CUE_ONCE=2 };
typedef struct { u16 sheet,u,v,flags; u32 begin,end; } WarmCue;
static WarmCue cues[32];
static unsigned cue_count;
static u32 cue_mask[2][32];
static u16 warm_ids[32];
static int warm_file=-1;
static volatile unsigned warm_cursor,warm_end,warm_cue;
static u32 warm_buffer[64];
static unsigned warm_first,warm_limit,warm_seen;
static void warm_start(void) {
    if (warm_file<0) {
        warm_file=file_id("hud.pages",9);
        if (warm_file>=0) {
            NitroRom *rom=nitroromGetSelf();
            WarmCue first;
            if (!nitroromReadFile(rom,warm_file,0,&first,sizeof first) ||
                first.begin<sizeof first || first.begin>sizeof cues || first.begin%sizeof first ||
                !nitroromReadFile(rom,warm_file,0,cues,first.begin)) {
                warm_file=-1;
            } else {
                cue_count=first.begin/sizeof first;
                for (unsigned i=0;i<cue_count && cues[i].sheet;i++)
                    if (!(cues[i].flags&~(CUE_OVERLAY|CUE_ONCE)) && cues[i].sheet<32)
                        cue_mask[cues[i].flags&CUE_OVERLAY][cues[i].sheet]|=1u<<i;
            }
        }
    }
    warm_cue=warm_end=warm_cursor=0;
}
static void warm_trigger(const Quad *q,unsigned n) {
    if (warm_file<0) return;
    unsigned match=0;
    for (unsigned j=0;j<n;j++) {
        unsigned id=q[j].texture;
        if (!id || id>count) continue;
        const Sheet *s=sheets+id-1;
        unsigned mask=cue_mask[sprite_overlay][s->hint];
        if (!mask || (!sprite_overlay && !s->backdrop)) continue;
        int x=sprite_uv(q[j].uv[0],s->desc.width)>>12;
        int y=sprite_uv(q[j].uv[1],s->desc.height)>>12;
        while (mask) {
            unsigned k=31-__builtin_clz(mask);
            if (k<match) break;
            if (cues[k].u==x && cues[k].v==y) { match=k+1; break; }
            mask^=1u<<k;
        }
    }
    if (!match) return;
    unsigned gap=ember_frames-warm_seen;
    warm_seen=ember_frames;
    if (match==warm_cue && (!sprite_overlay || gap<=1 || warm_cursor<warm_end)) return;
    if (!sprite_overlay && match<warm_cue && match!=1 && !(cues[warm_cue-1].flags&CUE_OVERLAY)) return;
    WarmCue c=cues[match-1];
    if (c.end>nitroromGetFileSize(nitroromGetSelf(),warm_file) || ((c.end|c.begin)&3)) return;
    if (c.flags&CUE_ONCE) cue_mask[sprite_overlay][c.sheet]&=~(1u<<(match-1));
    warm_cue=match;
    warm_tag=0x8000|match;
    warm_cursor=c.begin;
    warm_end=c.end;
    memset(warm_ids,0,sizeof warm_ids);
    for (unsigned i=0;i<count;i++) if (sheets[i].hint) warm_ids[sheets[i].hint]=i+1;
}
static void warm_pages(void) {
    if (warm_cursor>=warm_end) return;
    u64 start=tickGetCount();
    unsigned limit=sprite_overlay?UPLOAD_BATCH-2052:7700;
    while (sprite_bytes<limit && sprite_bytes+deferred_bytes+2052<=SPRITE_UPLOAD_BYTES &&
           warm_cursor<warm_end && tickGetCount()-start<TICK_FREQ/180) {
        if (sprite_overlay && (u32)(tickGetCount()-frame_begin)>=TICK_FREQ*28/1000) break;
        if (warm_cursor<warm_first || warm_cursor>=warm_limit) {
            unsigned size=warm_end-warm_cursor;
            if (size>sizeof warm_buffer) size=sizeof warm_buffer;
            if (!nitroromReadFile(nitroromGetSelf(),warm_file,warm_cursor,warm_buffer,size)) {
                warm_end=0;
                break;
            }
            warm_first=warm_cursor;
            warm_limit=warm_first+size;
        }
        u32 word=warm_buffer[(warm_cursor-warm_first)/4];
        warm_cursor+=4;
        unsigned label=word&65535,index=word>>16;
        if (!label || label>31) continue;
        unsigned id=warm_ids[label];
        if (!id || id>count) continue;
        const Sheet *s=sheets+id-1;
        unsigned width=(s->desc.width+31)/32;
        if (s->hint!=label || !s->pages || index>=width*((s->desc.height+31)/32)) continue;
        if (!sprite_page(id,index%width,index/width,true)) break;
    }
}
