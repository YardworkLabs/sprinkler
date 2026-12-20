#include <gx2/draw.h>
#include <gx2/mem.h>
#include <gx2/registers.h>
#include <gx2/sampler.h>
#include <gx2/shaders.h>
#include <malloc.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>
#include <whb/gfx.h>

#include "texture.h"

typedef struct {
	float projection[2][16];
	float lights[32][4];
	float scene[4][4];
} EwiiuScene;

enum { BLEND3D_OPAQUE, BLEND3D_ALPHA, BLEND3D_PREMULTIPLIED, BLEND3D_ADDITIVE, BLEND3D_MULTIPLY };
enum { CULL3D_BACK, CULL3D_FRONT, CULL3D_NONE };
enum { DEPTH_TEST = 1, DEPTH_WRITE = 2 };

typedef struct {
	float vertex[9][4];
	float material[3][4];
	const void* vertices;
	const uint32_t* indices;
	uint32_t vertex_count;
	uint32_t count;
	const EwiiuTexture* texture;
	uint8_t blend, cull, depth, far;
	uint8_t wrap[2];
} EwiiuDraw;

_Static_assert(sizeof(EwiiuScene) == 704, "EwiiuScene");
_Static_assert(sizeof(EwiiuDraw) == 220 && offsetof(EwiiuDraw, texture) == 208 && offsetof(EwiiuDraw, wrap) == 216, "EwiiuDraw");
_Static_assert(GX2_TEX_CLAMP_MODE_WRAP == 0 && GX2_TEX_CLAMP_MODE_MIRROR == 1 && GX2_TEX_CLAMP_MODE_CLAMP == 2, "WRAP_*");

#define VERTEX_SIZE 36

static WHBGfxShaderGroup group;
static uint32_t u_projection, u_draw, u_lights, u_scene, u_material, sampler;
static float projections[2][16];
static uint8_t far;

static bool offset(const GX2UniformVar* var, uint32_t* out) {
	if (var) *out = var->offset;
	return var != NULL;
}

bool ewiiu_r3d_init(const void* gsh) {
	if (!WHBGfxLoadGFDShaderGroup(&group, 0, gsh)) return false;
	bool ok = WHBGfxInitShaderAttribute(&group, "a_position", 0, 0, GX2_ATTRIB_FORMAT_FLOAT_32_32_32) &&
	          WHBGfxInitShaderAttribute(&group, "a_normal", 0, 12, GX2_ATTRIB_FORMAT_FLOAT_32_32_32) &&
	          WHBGfxInitShaderAttribute(&group, "a_uv", 0, 24, GX2_ATTRIB_FORMAT_FLOAT_32_32) &&
	          WHBGfxInitShaderAttribute(&group, "a_color", 0, 32, GX2_ATTRIB_FORMAT_UNORM_8_8_8_8) &&
	          WHBGfxInitFetchShader(&group) && group.pixelShader->samplerVarCount == 1 &&
	          offset(GX2GetVertexUniformVar(group.vertexShader, "u_projection"), &u_projection) &&
	          offset(GX2GetVertexUniformVar(group.vertexShader, "u_draw"), &u_draw) &&
	          offset(GX2GetPixelUniformVar(group.pixelShader, "u_lights"), &u_lights) &&
	          offset(GX2GetPixelUniformVar(group.pixelShader, "u_scene"), &u_scene) &&
	          offset(GX2GetPixelUniformVar(group.pixelShader, "u_material"), &u_material);
	if (ok) {
		sampler = group.pixelShader->samplerVars[0].location;
	} else {
		WHBGfxFreeShaderGroup(&group);
	}
	return ok;
}

void ewiiu_r3d_shutdown(void) {
	WHBGfxFreeShaderGroup(&group);
}

void* ewiiu_r3d_alloc(uint32_t size) {
	return memalign(GX2_VERTEX_BUFFER_ALIGNMENT, size);
}

void ewiiu_r3d_free(void* p) {
	free(p);
}

void ewiiu_r3d_flush(const void* p, uint32_t size) {
	GX2Invalidate(GX2_INVALIDATE_MODE_CPU_ATTRIBUTE_BUFFER, (void*)p, size);
}

void ewiiu_r3d_begin(const EwiiuScene* s) {
	GX2ColorBuffer* tv = WHBGfxGetTVColourBuffer();
	GX2SetScissor(0, 0, tv->surface.width, tv->surface.height);
	GX2SetFetchShader(&group.fetchShader);
	GX2SetVertexShader(group.vertexShader);
	GX2SetPixelShader(group.pixelShader);
	memcpy(projections, s->projection, sizeof projections);
	far = 0;
	GX2SetVertexUniformReg(u_projection, 16, projections[0]);
	GX2SetPixelUniformReg(u_lights, 32 * 4, s->lights);
	GX2SetPixelUniformReg(u_scene, 4 * 4, s->scene);
}

void ewiiu_r3d_draw(const EwiiuDraw* d) {
	if (d->far != far) {
		far = d->far;
		GX2SetVertexUniformReg(u_projection, 16, projections[far]);
	}
	GX2SetVertexUniformReg(u_draw, 9 * 4, d->vertex);
	GX2SetPixelUniformReg(u_material, 3 * 4, d->material);
	GX2Texture view = d->texture->texture;
	view.surface.format = GX2_SURFACE_FORMAT_SRGB_R8_G8_B8_A8;
	GX2InitTextureRegs(&view);
	GX2SetPixelTexture(&view, sampler);
	GX2Sampler s;
	GX2InitSampler(&s, GX2_TEX_CLAMP_MODE_CLAMP, d->texture->linear ? GX2_TEX_XY_FILTER_MODE_LINEAR : GX2_TEX_XY_FILTER_MODE_POINT);
	GX2InitSamplerClamping(&s, (GX2TexClampMode)d->wrap[0], (GX2TexClampMode)d->wrap[1], GX2_TEX_CLAMP_MODE_CLAMP);
	GX2SetPixelSampler(&s, sampler);
	static const GX2BlendMode factors[][2] = {
		[BLEND3D_ALPHA] = {GX2_BLEND_MODE_SRC_ALPHA, GX2_BLEND_MODE_INV_SRC_ALPHA},
		[BLEND3D_PREMULTIPLIED] = {GX2_BLEND_MODE_ONE, GX2_BLEND_MODE_INV_SRC_ALPHA},
		[BLEND3D_ADDITIVE] = {GX2_BLEND_MODE_SRC_ALPHA, GX2_BLEND_MODE_ONE},
		[BLEND3D_MULTIPLY] = {GX2_BLEND_MODE_DST_COLOR, GX2_BLEND_MODE_ZERO},
	};
	if (d->blend == BLEND3D_OPAQUE) {
		GX2SetColorControl(GX2_LOGIC_OP_COPY, 0x00, FALSE, TRUE);
	} else {
		GX2SetColorControl(GX2_LOGIC_OP_COPY, 0xff, FALSE, TRUE);
		GX2SetBlendControl(GX2_RENDER_TARGET_0, factors[d->blend][0], factors[d->blend][1], GX2_BLEND_COMBINE_MODE_ADD, TRUE,
		                   GX2_BLEND_MODE_ONE, GX2_BLEND_MODE_INV_SRC_ALPHA, GX2_BLEND_COMBINE_MODE_ADD);
	}
	GX2SetDepthOnlyControl((d->depth & (DEPTH_TEST | DEPTH_WRITE)) != 0, (d->depth & DEPTH_WRITE) != 0,
	                       d->depth & DEPTH_TEST ? GX2_COMPARE_FUNC_LEQUAL : GX2_COMPARE_FUNC_ALWAYS);
	GX2SetCullOnlyControl(GX2_FRONT_FACE_CCW, d->cull == CULL3D_FRONT, d->cull == CULL3D_BACK);
	GX2SetAttribBuffer(0, d->vertex_count * VERTEX_SIZE, VERTEX_SIZE, d->vertices);
	if (d->indices) {
		GX2DrawIndexedEx(GX2_PRIMITIVE_MODE_TRIANGLES, d->count, GX2_INDEX_TYPE_U32, d->indices, 0, 1);
	} else {
		GX2DrawEx(GX2_PRIMITIVE_MODE_TRIANGLES, d->count, 0, 1);
	}
}

void ewiiu_r3d_end(void) {
	GX2SetDepthOnlyControl(FALSE, FALSE, GX2_COMPARE_FUNC_ALWAYS);
	GX2SetCullOnlyControl(GX2_FRONT_FACE_CCW, FALSE, FALSE);
}
