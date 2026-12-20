#include <coreinit/cache.h>
#include <coreinit/time.h>
#include <gfd.h>
#include <gx2.h>
#include <malloc.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <whb/gfx.h>

#include "shaders/colorShader.inc"
#include "shaders/textureShader.inc"
#include "texture.h"

enum { FORMAT_RGBA8, FORMAT_A8 };
enum { BLEND_ALPHA, BLEND_ADDITIVE, BLEND_OPAQUE, BLEND_PREMULTIPLIED, BLEND_SUBTRACT };
enum { READ_RGBA, READ_COVERAGE, READ_COVERAGE_PREMULTIPLIED, READ_PLANE };

typedef struct {
	float x, y, u, v;
	uint8_t color[4];
} EwiiuVertex;

typedef struct {
	uint8_t blend;
	uint8_t scissored;
	uint16_t scissor[4];
	float wvp[16];
} EwiiuState;

#define MAX_QUADS_PER_DRAW 16384
#define VERTEX_BYTES (4u << 20)

static WHBGfxShaderGroup color_shader, texture_shader;
static GX2Sampler samplers[2];
static uint16_t* indices;
static uint8_t* vertices;
static uint32_t vertex_used;
static GX2Surface readback;

static bool load_shader(WHBGfxShaderGroup* group, const void* file, bool textured) {
	if (!WHBGfxLoadGFDShaderGroup(group, 0, file)) return false;
	WHBGfxInitShaderAttribute(group, "a_position", 0, offsetof(EwiiuVertex, x), GX2_ATTRIB_FORMAT_FLOAT_32_32);
	WHBGfxInitShaderAttribute(group, "a_color", 0, offsetof(EwiiuVertex, color), GX2_ATTRIB_FORMAT_UNORM_8_8_8_8);
	if (textured)
		WHBGfxInitShaderAttribute(group, "a_texcoord", 0, offsetof(EwiiuVertex, u), GX2_ATTRIB_FORMAT_FLOAT_32_32);
	return WHBGfxInitFetchShader(group);
}

static bool shares_wvp_register(const WHBGfxShaderGroup* a, const WHBGfxShaderGroup* b) {
	return a->vertexShader->uniformVarCount > 0 && b->vertexShader->uniformVarCount > 0 &&
	       a->vertexShader->uniformVars[0].offset == b->vertexShader->uniformVars[0].offset;
}

bool ewiiu_gfx_init(void) {
	return WHBGfxInit();
}

bool ewiiu_draw_init(void) {
	indices = memalign(GX2_INDEX_BUFFER_ALIGNMENT, MAX_QUADS_PER_DRAW * 6 * sizeof *indices);
	vertices = memalign(GX2_VERTEX_BUFFER_ALIGNMENT, VERTEX_BYTES);
	if (!indices || !vertices || !load_shader(&color_shader, colorShader_gsh, false) ||
	    !load_shader(&texture_shader, textureShader_gsh, true) || !shares_wvp_register(&color_shader, &texture_shader))
		return false;
	for (uint32_t q = 0; q < MAX_QUADS_PER_DRAW; q++) {
		uint16_t v = q * 4, *i = indices + q * 6;
		i[0] = v, i[1] = v + 1, i[2] = v + 2, i[3] = v + 2, i[4] = v + 1, i[5] = v + 3;
	}
	GX2Invalidate(GX2_INVALIDATE_MODE_CPU_ATTRIBUTE_BUFFER, indices, MAX_QUADS_PER_DRAW * 6 * sizeof *indices);
	GX2InitSampler(&samplers[0], GX2_TEX_CLAMP_MODE_CLAMP, GX2_TEX_XY_FILTER_MODE_POINT);
	GX2InitSampler(&samplers[1], GX2_TEX_CLAMP_MODE_CLAMP, GX2_TEX_XY_FILTER_MODE_LINEAR);
	return true;
}

void ewiiu_gfx_size(uint32_t* width, uint32_t* height) {
	GX2ColorBuffer* tv = WHBGfxGetTVColourBuffer();
	*width = tv->surface.width;
	*height = tv->surface.height;
}

void ewiiu_gfx_shutdown(void) {
	WHBGfxFreeShaderGroup(&color_shader);
	WHBGfxFreeShaderGroup(&texture_shader);
	free(indices);
	free(vertices);
	free(readback.image);
	WHBGfxShutdown();
}

EwiiuTexture* ewiiu_texture_new(uint32_t width, uint32_t height, int format, int linear) {
	EwiiuTexture* t = calloc(1, sizeof *t);
	if (!t) return NULL;
	GX2Surface* s = &t->texture.surface;
	s->dim = GX2_SURFACE_DIM_TEXTURE_2D;
	s->width = width;
	s->height = height;
	s->depth = 1;
	s->mipLevels = 1;
	s->format = format == FORMAT_A8 ? GX2_SURFACE_FORMAT_UNORM_R8 : GX2_SURFACE_FORMAT_UNORM_R8_G8_B8_A8;
	s->aa = GX2_AA_MODE1X;
	s->use = GX2_SURFACE_USE_TEXTURE;
	s->tileMode = GX2_TILE_MODE_LINEAR_ALIGNED;
	t->texture.viewNumMips = 1;
	t->texture.viewNumSlices = 1;
	t->texture.compMap = GX2_COMP_MAP(GX2_SQ_SEL_R, GX2_SQ_SEL_G, GX2_SQ_SEL_B, GX2_SQ_SEL_A);
	GX2CalcSurfaceSizeAndAlignment(s);
	s->image = memalign(s->alignment, s->imageSize);
	if (!s->image) {
		free(t);
		return NULL;
	}
	GX2InitTextureRegs(&t->texture);
	t->format = format;
	t->linear = linear != 0;
	return t;
}

void ewiiu_texture_free(EwiiuTexture* t) {
	free(t->texture.surface.image);
	free(t);
}

void ewiiu_texture_write(EwiiuTexture* t, uint32_t x, uint32_t y, uint32_t width, uint32_t height, const uint8_t* src,
                         uint32_t stride) {
	GX2Surface* s = &t->texture.surface;
	uint32_t bpp = t->format == FORMAT_A8 ? 1 : 4, pitch = s->pitch * bpp;
	uint8_t* dst = (uint8_t*)s->image + y * pitch + x * bpp;
	for (uint32_t row = 0; row < height; row++) memcpy(dst + row * pitch, src + row * stride, width * bpp);
	GX2Invalidate(GX2_INVALIDATE_MODE_CPU_TEXTURE, (uint8_t*)s->image + y * pitch, height * pitch);
}

uint32_t ewiiu_frame_begin(uint32_t clear) {
	OSTick start = OSGetSystemTick();
	WHBGfxBeginRender();
	uint32_t waited = (uint32_t)OSTicksToMicroseconds(OSGetSystemTick() - start);
	WHBGfxBeginRenderTV();
	WHBGfxClearColor((clear & 0xff) / 255.0f, (clear >> 8 & 0xff) / 255.0f, (clear >> 16 & 0xff) / 255.0f,
	                 (clear >> 24) / 255.0f);
	GX2SetDepthOnlyControl(FALSE, FALSE, GX2_COMPARE_FUNC_ALWAYS);
	GX2SetCullOnlyControl(GX2_FRONT_FACE_CCW, FALSE, FALSE);
	vertex_used = 0;
	return waited;
}

void ewiiu_state(const EwiiuState* state) {
	GX2ColorBuffer* target = WHBGfxGetTVColourBuffer();
	if (state->scissored)
		GX2SetScissor(state->scissor[0], state->scissor[1], state->scissor[2] - state->scissor[0],
		              state->scissor[3] - state->scissor[1]);
	else
		GX2SetScissor(0, 0, target->surface.width, target->surface.height);
	if (state->blend == BLEND_OPAQUE) {
		GX2SetColorControl(GX2_LOGIC_OP_COPY, 0x00, FALSE, TRUE);
	} else {
		GX2BlendMode src = state->blend == BLEND_PREMULTIPLIED ? GX2_BLEND_MODE_ONE : GX2_BLEND_MODE_SRC_ALPHA;
		GX2BlendMode dst = state->blend == BLEND_ALPHA || state->blend == BLEND_PREMULTIPLIED ? GX2_BLEND_MODE_INV_SRC_ALPHA
		                                                                                       : GX2_BLEND_MODE_ONE;
		GX2BlendCombineMode op = state->blend == BLEND_SUBTRACT ? GX2_BLEND_COMBINE_MODE_REV_SUB : GX2_BLEND_COMBINE_MODE_ADD;
		GX2SetColorControl(GX2_LOGIC_OP_COPY, 0xff, FALSE, TRUE);
		GX2SetBlendControl(GX2_RENDER_TARGET_0, src, dst, op, TRUE, GX2_BLEND_MODE_ONE, GX2_BLEND_MODE_INV_SRC_ALPHA,
		                   GX2_BLEND_COMBINE_MODE_ADD);
	}
	GX2SetVertexUniformReg(texture_shader.vertexShader->uniformVars[0].offset, 16, state->wvp);
}

static uint32_t read_map(const EwiiuTexture* t, int read, int plane) {
	static const uint32_t channel[4] = {GX2_SQ_SEL_R, GX2_SQ_SEL_G, GX2_SQ_SEL_B, GX2_SQ_SEL_A};
	switch (read) {
	case READ_COVERAGE:
		return GX2_COMP_MAP(GX2_SQ_SEL_1, GX2_SQ_SEL_1, GX2_SQ_SEL_1, GX2_SQ_SEL_R);
	case READ_COVERAGE_PREMULTIPLIED:
		return GX2_COMP_MAP(GX2_SQ_SEL_R, GX2_SQ_SEL_R, GX2_SQ_SEL_R, GX2_SQ_SEL_R);
	case READ_PLANE:
		return GX2_COMP_MAP(channel[plane & 3], channel[plane & 3], channel[plane & 3], GX2_SQ_SEL_A);
	default:
		return t->texture.compMap;
	}
}

bool ewiiu_draw(const EwiiuTexture* t, int read, int plane, const EwiiuVertex* v, uint32_t quads) {
	for (uint32_t done = 0; done < quads;) {
		uint32_t n = quads - done < MAX_QUADS_PER_DRAW ? quads - done : MAX_QUADS_PER_DRAW;
		uint32_t bytes = n * 4 * sizeof *v;
		if (vertex_used + bytes > VERTEX_BYTES) return false;
		uint8_t* at = vertices + vertex_used;
		memcpy(at, v + done * 4, bytes);
		GX2Invalidate(GX2_INVALIDATE_MODE_CPU_ATTRIBUTE_BUFFER, at, bytes);
		vertex_used += (bytes + GX2_VERTEX_BUFFER_ALIGNMENT - 1) & ~(GX2_VERTEX_BUFFER_ALIGNMENT - 1);
		WHBGfxShaderGroup* shader = t ? &texture_shader : &color_shader;
		GX2SetFetchShader(&shader->fetchShader);
		GX2SetVertexShader(shader->vertexShader);
		GX2SetPixelShader(shader->pixelShader);
		if (t) {
			GX2Texture view = t->texture;
			view.compMap = read_map(t, read, plane);
			GX2InitTextureRegs(&view);
			GX2SetPixelTexture(&view, shader->pixelShader->samplerVars[0].location);
			GX2SetPixelSampler(&samplers[t->linear], shader->pixelShader->samplerVars[0].location);
		}
		GX2SetAttribBuffer(0, bytes, sizeof *v, at);
		GX2DrawIndexedEx(GX2_PRIMITIVE_MODE_TRIANGLES, n * 6, GX2_INDEX_TYPE_U16, indices, 0, 1);
		done += n;
	}
	return true;
}

static const uint8_t* read_frame(uint32_t* width, uint32_t* height, uint32_t* pitch) {
	GX2ColorBuffer* target = WHBGfxGetTVColourBuffer();
	if (!readback.image) {
		readback = target->surface;
		readback.use = GX2_SURFACE_USE_TEXTURE;
		readback.tileMode = GX2_TILE_MODE_LINEAR_ALIGNED;
		readback.swizzle = 0;
		GX2CalcSurfaceSizeAndAlignment(&readback);
		readback.image = memalign(readback.alignment, readback.imageSize);
		if (!readback.image) return NULL;
		GX2Invalidate(GX2_INVALIDATE_MODE_CPU, readback.image, readback.imageSize);
	}
	GX2Invalidate(GX2_INVALIDATE_MODE_COLOR_BUFFER, target->surface.image, target->surface.imageSize);
	GX2CopySurface(&target->surface, 0, 0, &readback, 0, 0);
	GX2DrawDone();
	DCInvalidateRange(readback.image, readback.imageSize);
	*width = readback.width;
	*height = readback.height;
	*pitch = readback.pitch;
	return readback.image;
}

void ewiiu_frame_end(const uint8_t** dump, uint32_t* width, uint32_t* height, uint32_t* pitch) {
	if (dump) *dump = read_frame(width, height, pitch);
	WHBGfxFinishRenderTV();
	GX2CopyColorBufferToScanBuffer(WHBGfxGetTVColourBuffer(), GX2_SCAN_TARGET_DRC);
	WHBGfxFinishRender();
}
