#include <gccore.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include "wii.h"

#define MAX_LIGHTS 8
#define VERTEX_SIZE 36

typedef struct {
	float position[3];
	float direction[3];
	float angle[3];
	float distance[3];
	u32 color;
} EwiiLight;

typedef struct {
	float projection[4][4];
	float far_projection[4][4];
	const EwiiLight* lights;
	u32 light_count;
	EwiiTexture* hemisphere;
	u8 orthographic;
} EwiiScene;

enum { BLEND3D_OPAQUE, BLEND3D_ALPHA, BLEND3D_PREMULTIPLIED, BLEND3D_ADDITIVE, BLEND3D_MULTIPLY };
enum { DEPTH_TEST = 1, DEPTH_WRITE = 2 };

typedef struct {
	float model_view[3][4];
	float normal[3][4];
	float uv[2][4];
	float hemisphere[2][4];
	u32 color, ambient, emissive;
	const void* vertices;
	const void* list;
	u32 list_size;
	EwiiTexture* texture;
	u8 blend, cull, depth, lit;
	u8 alpha_ref;
	u8 wrap[2];
	u8 vertex_colors;
	u8 far;
} EwiiDraw;

_Static_assert(sizeof(EwiiLight) == 52, "EwiiLight");
_Static_assert(sizeof(EwiiScene) == 144 && offsetof(EwiiScene, orthographic) == 140, "EwiiScene");
_Static_assert(sizeof(EwiiDraw) == 200 && offsetof(EwiiDraw, texture) == 184 && offsetof(EwiiDraw, far) == 196, "EwiiDraw");

static Mtx44 projections[2];
static u8 projection_type, far, hemisphere;
static u8 vertices_written;
static struct {
	int tev, blend, cull, depth, alpha_ref, vertex_colors;
} last;

static GXColor rgba(u32 c) {
	return (GXColor){ c >> 24, c >> 16 & 0xff, c >> 8 & 0xff, c & 0xff };
}

static void clear_depth(void) {
	Mtx44 back = { { 1.0f, 0.0f, 0.0f, 0.0f }, { 0.0f, 1.0f, 0.0f, 0.0f }, { 0.0f, 0.0f, 0.0f, 0.0f }, { 0.0f, 0.0f, 0.0f, 1.0f } };
	Mtx identity;
	guMtxIdentity(identity);
	GX_LoadProjectionMtx(back, GX_ORTHOGRAPHIC);
	GX_LoadPosMtxImm(identity, GX_PNMTX0);
	GX_SetZMode(GX_TRUE, GX_ALWAYS, GX_TRUE);
	GX_SetColorUpdate(GX_FALSE);
	GX_SetNumTexGens(0);
	GX_SetNumTevStages(1);
	GX_SetTevOrder(GX_TEVSTAGE0, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLOR0A0);
	GX_SetTevOp(GX_TEVSTAGE0, GX_PASSCLR);
	static const float corners[4][2] = { { -1.0f, 1.0f }, { 1.0f, 1.0f }, { 1.0f, -1.0f }, { -1.0f, -1.0f } };
	GX_Begin(GX_QUADS, GX_VTXFMT0, 4);
	for (int i = 0; i < 4; i++) {
		GX_Position2f32(corners[i][0], corners[i][1]);
		GX_Color1u32(0);
		GX_TexCoord2f32(0.0f, 0.0f);
	}
	GX_End();
	GX_SetColorUpdate(GX_TRUE);
}

void ewii_r3d_begin(const EwiiScene* s) {
	if (!s) return;
	clear_depth();
	GX_ClearVtxDesc();
	GX_SetVtxDesc(GX_VA_POS, GX_INDEX16);
	GX_SetVtxDesc(GX_VA_NRM, GX_INDEX16);
	GX_SetVtxDesc(GX_VA_CLR0, GX_INDEX16);
	GX_SetVtxDesc(GX_VA_TEX0, GX_INDEX16);
	GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_POS, GX_POS_XYZ, GX_F32, 0);
	GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_NRM, GX_NRM_XYZ, GX_F32, 0);
	GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_CLR0, GX_CLR_RGBA, GX_RGBA8, 0);
	GX_SetVtxAttrFmt(GX_VTXFMT1, GX_VA_TEX0, GX_TEX_ST, GX_F32, 0);

	memcpy(projections[0], s->projection, sizeof(Mtx44));
	memcpy(projections[1], s->far_projection, sizeof(Mtx44));
	projection_type = s->orthographic ? GX_ORTHOGRAPHIC : GX_PERSPECTIVE;
	far = 0;
	GX_LoadProjectionMtx(projections[0], projection_type);

	u8 mask = GX_LIGHTNULL;
	u32 lights = s->lights ? s->light_count : 0;
	for (u32 i = 0; i < lights && i < MAX_LIGHTS; i++) {
		const EwiiLight* l = &s->lights[i];
		GXLightObj light;
		GX_InitLightPos(&light, l->position[0], l->position[1], l->position[2]);
		GX_InitLightDir(&light, l->direction[0], l->direction[1], l->direction[2]);
		GX_InitLightColor(&light, rgba(l->color));
		GX_InitLightAttn(&light, l->angle[0], l->angle[1], l->angle[2], l->distance[0], l->distance[1], l->distance[2]);
		GX_LoadLightObj(&light, 1 << i);
		mask |= 1 << i;
	}
	GX_SetNumChans(2);
	GX_SetChanMatColor(GX_COLOR0A0, (GXColor){ 255, 255, 255, 255 });
	GX_SetChanAmbColor(GX_COLOR1A1, (GXColor){ 0, 0, 0, 0 });
	GX_SetChanMatColor(GX_COLOR1A1, (GXColor){ 255, 255, 255, 255 });
	GX_SetChanCtrl(GX_COLOR1, GX_ENABLE, GX_SRC_REG, GX_SRC_REG, mask, GX_DF_CLAMP, GX_AF_SPOT);
	GX_SetChanCtrl(GX_ALPHA1, GX_DISABLE, GX_SRC_REG, GX_SRC_REG, GX_LIGHTNULL, GX_DF_NONE, GX_AF_NONE);
	GX_SetTexCoordGen(GX_TEXCOORD0, GX_TG_MTX2x4, GX_TG_TEX0, GX_TEXMTX0);
	GX_SetTexCoordGen(GX_TEXCOORD1, GX_TG_MTX2x4, GX_TG_NRM, GX_TEXMTX1);
	hemisphere = s->hemisphere != NULL;
	if (hemisphere) GX_LoadTexObj(&s->hemisphere->obj, GX_TEXMAP1);
	last.tev = last.blend = last.cull = last.depth = last.alpha_ref = last.vertex_colors = -1;
}

static void load_tex_mtx(const float rows[2][4], u32 id) {
	Mtx m = { { 0.0f } };
	memcpy(m, rows, 2 * sizeof m[0]);
	GX_LoadTexMtxImm(m, id, GX_MTX2x4);
}

static void tev_op(u8 stage, u8 scale, u8 out) {
	GX_SetTevColorOp(stage, GX_TEV_ADD, GX_TB_ZERO, scale, GX_TRUE, out);
	GX_SetTevAlphaOp(stage, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, out);
	GX_SetTevSwapMode(stage, GX_TEV_SWAP0, GX_TEV_SWAP0);
}

static void combine(u8 lit, u8 textured) {
	int key = lit | textured << 1;
	if (key == last.tev) return;
	last.tev = key;
	u8 stage = GX_TEVSTAGE0;
	u8 emissive = textured ? GX_CC_ZERO : GX_CC_C2;
	if (lit) {
		GX_SetTevOrder(stage, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLOR1A1);
		GX_SetTevKColorSel(stage, GX_TEV_KCSEL_K0);
		GX_SetTevColorIn(stage, GX_CC_ZERO, GX_CC_RASC, GX_CC_KONST, GX_CC_ZERO);
		GX_SetTevAlphaIn(stage, GX_CA_ZERO, GX_CA_ZERO, GX_CA_ZERO, GX_CA_ZERO);
		tev_op(stage++, GX_CS_SCALE_2, hemisphere ? GX_TEVREG0 : GX_TEVPREV);
		if (hemisphere) {
			GX_SetTevOrder(stage, GX_TEXCOORD1, GX_TEXMAP1, GX_COLORNULL);
			GX_SetTevKColorSel(stage, GX_TEV_KCSEL_K1);
			GX_SetTevColorIn(stage, GX_CC_ZERO, GX_CC_TEXC, GX_CC_KONST, GX_CC_ZERO);
			GX_SetTevAlphaIn(stage, GX_CA_ZERO, GX_CA_ZERO, GX_CA_ZERO, GX_CA_ZERO);
			tev_op(stage++, GX_CS_SCALE_1, GX_TEVPREV);
			GX_SetTevOrder(stage, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLORNULL);
			GX_SetTevColorIn(stage, GX_CC_C0, GX_CC_ONE, GX_CC_CPREV, GX_CC_ZERO);
			GX_SetTevAlphaIn(stage, GX_CA_ZERO, GX_CA_ZERO, GX_CA_ZERO, GX_CA_ZERO);
			tev_op(stage++, GX_CS_SCALE_1, GX_TEVPREV);
		}
		GX_SetTevOrder(stage, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLOR0A0);
		GX_SetTevColorIn(stage, GX_CC_ZERO, GX_CC_CPREV, GX_CC_RASC, emissive);
	} else {
		GX_SetTevOrder(stage, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLOR0A0);
		GX_SetTevColorIn(stage, GX_CC_ZERO, GX_CC_RASC, GX_CC_KONST, emissive);
	}
	GX_SetTevKColorSel(stage, GX_TEV_KCSEL_K0);
	GX_SetTevKAlphaSel(stage, GX_TEV_KASEL_K0_A);
	GX_SetTevAlphaIn(stage, GX_CA_ZERO, GX_CA_RASA, GX_CA_KONST, GX_CA_ZERO);
	tev_op(stage++, GX_CS_SCALE_1, GX_TEVPREV);
	if (textured) {
		GX_SetTevOrder(stage, GX_TEXCOORD0, GX_TEXMAP0, GX_COLORNULL);
		GX_SetTevColorIn(stage, GX_CC_ZERO, GX_CC_CPREV, GX_CC_TEXC, GX_CC_C2);
		GX_SetTevAlphaIn(stage, GX_CA_ZERO, GX_CA_APREV, GX_CA_TEXA, GX_CA_ZERO);
		tev_op(stage++, GX_CS_SCALE_1, GX_TEVPREV);
	}
	GX_SetNumTevStages(stage);
	GX_SetNumTexGens(lit && hemisphere ? 2 : textured);
}

static void set_blend(u8 blend) {
	switch (blend) {
	case BLEND3D_OPAQUE: GX_SetBlendMode(GX_BM_NONE, GX_BL_ONE, GX_BL_ZERO, GX_LO_CLEAR); break;
	case BLEND3D_ALPHA: GX_SetBlendMode(GX_BM_BLEND, GX_BL_SRCALPHA, GX_BL_INVSRCALPHA, GX_LO_CLEAR); break;
	case BLEND3D_PREMULTIPLIED: GX_SetBlendMode(GX_BM_BLEND, GX_BL_ONE, GX_BL_INVSRCALPHA, GX_LO_CLEAR); break;
	case BLEND3D_ADDITIVE: GX_SetBlendMode(GX_BM_BLEND, GX_BL_SRCALPHA, GX_BL_ONE, GX_LO_CLEAR); break;
	case BLEND3D_MULTIPLY: GX_SetBlendMode(GX_BM_BLEND, GX_BL_DSTCLR, GX_BL_ZERO, GX_LO_CLEAR); break;
	}
}

static bool draw_ok(const EwiiDraw* d) {
	if (!d || !d->vertices || !d->list || d->list_size == 0 || d->list_size % 32 != 0) return false;
	if (((uintptr_t)d->vertices | (uintptr_t)d->list) % 32 != 0) return false;
	if (d->far > 1 || d->cull > GX_CULL_ALL || d->blend > BLEND3D_MULTIPLY) return false;
	return d->wrap[0] <= GX_MIRROR && d->wrap[1] <= GX_MIRROR;
}

void ewii_r3d_draw(const EwiiDraw* d) {
	if (!draw_ok(d)) return;
	ewii_textures_sync();
	if (vertices_written) {
		GX_InvVtxCache();
		vertices_written = 0;
	}
	u8* v = (u8*)d->vertices;
	GX_SetArray(GX_VA_POS, v, VERTEX_SIZE);
	GX_SetArray(GX_VA_NRM, v + 12, VERTEX_SIZE);
	GX_SetArray(GX_VA_TEX0, v + 24, VERTEX_SIZE);
	GX_SetArray(GX_VA_CLR0, v + 32, VERTEX_SIZE);
	if (d->far != far) {
		far = d->far;
		GX_LoadProjectionMtx(projections[far], projection_type);
	}
	GX_LoadPosMtxImm((f32(*)[4])d->model_view, GX_PNMTX0);
	GX_LoadNrmMtxImm((f32(*)[4])d->normal, GX_PNMTX0);
	if (d->vertex_colors != last.vertex_colors) {
		last.vertex_colors = d->vertex_colors;
		GX_SetChanCtrl(GX_COLOR0A0, GX_DISABLE, GX_SRC_REG, d->vertex_colors ? GX_SRC_VTX : GX_SRC_REG, GX_LIGHTNULL, GX_DF_NONE, GX_AF_NONE);
	}
	if (d->texture) {
		GX_InitTexObjWrapMode(&d->texture->obj, d->wrap[0], d->wrap[1]);
		GX_LoadTexObj(&d->texture->obj, GX_TEXMAP0);
		load_tex_mtx(d->uv, GX_TEXMTX0);
	}
	if (d->lit && hemisphere) load_tex_mtx(d->hemisphere, GX_TEXMTX1);
	combine(d->lit, d->texture != NULL);
	GX_SetTevKColor(GX_KCOLOR0, rgba(d->color));
	GX_SetTevKColor(GX_KCOLOR1, rgba(d->ambient));
	GX_SetTevColor(GX_TEVREG2, rgba(d->emissive));
	if (d->blend != last.blend) {
		last.blend = d->blend;
		set_blend(d->blend);
	}
	if (d->alpha_ref != last.alpha_ref) {
		last.alpha_ref = d->alpha_ref;
		GX_SetAlphaCompare(d->alpha_ref ? GX_GEQUAL : GX_ALWAYS, d->alpha_ref, GX_AOP_AND, GX_ALWAYS, 0);
		GX_SetZCompLoc(d->alpha_ref ? GX_FALSE : GX_TRUE);
	}
	if (d->depth != last.depth) {
		last.depth = d->depth;
		GX_SetZMode(d->depth ? GX_TRUE : GX_FALSE, d->depth & DEPTH_TEST ? GX_LEQUAL : GX_ALWAYS, d->depth & DEPTH_WRITE ? GX_TRUE : GX_FALSE);
	}
	if (d->cull != last.cull) {
		last.cull = d->cull;
		GX_SetCullMode(d->cull);
	}
	GX_CallDispList((void*)d->list, d->list_size);
	if (d->texture && (d->wrap[0] != GX_CLAMP || d->wrap[1] != GX_CLAMP)) GX_InitTexObjWrapMode(&d->texture->obj, GX_CLAMP, GX_CLAMP);
}

void ewii_r3d_end(void) {
	GX_SetAlphaCompare(GX_ALWAYS, 0, GX_AOP_AND, GX_ALWAYS, 0);
	GX_SetZCompLoc(GX_TRUE);
	ewii_resume_2d();
}

void ewii_r3d_flush(const void* data, u32 size) {
	if (!data || size == 0) return;
	DCFlushRange((void*)data, size);
	vertices_written = 1;
}
