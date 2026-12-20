#include <psp2/gxm.h>
#include <psp2/kernel/clib.h>

#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include "shim.h"

enum { TONE_MAPS = 4 };

typedef struct {
	float projection[2][16];
	float lights[24][4];
	float scene[3][4];
	uint32_t tone;
} EvScene;

enum { BLEND3D_OPAQUE, BLEND3D_ALPHA, BLEND3D_PREMULTIPLIED, BLEND3D_ADDITIVE, BLEND3D_MULTIPLY, BLENDS3D };
enum { CULL3D_BACK, CULL3D_FRONT, CULL3D_NONE };
enum { DEPTH_TEST = 1, DEPTH_WRITE = 2 };

typedef struct {
	float vertex[9][4];
	float material[3][4];
	const void* vertices;
	const uint32_t* indices;
	uint32_t count;
	const EvTexture* texture;
	uint8_t blend, cull, depth, far;
	uint8_t wrap[2];
} EvDraw;

_Static_assert(sizeof(EvScene) == 564, "EvScene");
_Static_assert(sizeof(EvDraw) == 216 && offsetof(EvDraw, texture) == 204 && offsetof(EvDraw, wrap) == 212, "EvDraw");
_Static_assert(SCE_GXM_TEXTURE_ADDR_REPEAT == 0 && SCE_GXM_TEXTURE_ADDR_MIRROR == 1 && SCE_GXM_TEXTURE_ADDR_CLAMP == 2, "WRAP_*");

#define VERTEX_SIZE 36
#define MESH_POOL (16 * 1024 * 1024)

static SceGxmContext* ctx;
static SceGxmShaderPatcher* patcher;
static const SceGxmProgram* vertex_gxp;
static SceGxmVertexProgram* vertex_program;
static const SceGxmProgramParameter *u_projection, *u_draw;
static struct {
	SceGxmShaderPatcherId id;
	const SceGxmProgramParameter *u_lights, *u_scene, *u_material;
	SceGxmFragmentProgram* programs[BLENDS3D];
} fragments[TONE_MAPS];
static SceClibMspace pool;
static EvScene scene;
static unsigned tone;

int ev_r3d_init(const void* vertex, const void* const fragment[TONE_MAPS]) {
	ctx = ev_gxm_context();
	patcher = ev_gxm_patcher();
	vertex_gxp = vertex;
	SceGxmShaderPatcherId vertex_id;
	if (sceGxmProgramCheck(vertex_gxp) < 0 || sceGxmShaderPatcherRegisterProgram(patcher, vertex_gxp, &vertex_id) < 0) return 0;
	static const struct {
		const char* name;
		uint16_t offset;
		uint8_t format, components;
	} inputs[] = {
		{ "aPosition", 0, SCE_GXM_ATTRIBUTE_FORMAT_F32, 3 },
		{ "aNormal", 12, SCE_GXM_ATTRIBUTE_FORMAT_F32, 3 },
		{ "aTexcoord", 24, SCE_GXM_ATTRIBUTE_FORMAT_F32, 2 },
		{ "aColor", 32, SCE_GXM_ATTRIBUTE_FORMAT_U8N, 4 },
	};
	SceGxmVertexAttribute attributes[4];
	for (int i = 0; i < 4; i++) {
		const SceGxmProgramParameter* input = sceGxmProgramFindParameterByName(vertex_gxp, inputs[i].name);
		if (!input) return 0;
		attributes[i] = (SceGxmVertexAttribute){ 0, inputs[i].offset, inputs[i].format, inputs[i].components, sceGxmProgramParameterGetResourceIndex(input) };
	}
	SceGxmVertexStream stream = { VERTEX_SIZE, SCE_GXM_INDEX_SOURCE_INDEX_32BIT };
	u_projection = sceGxmProgramFindParameterByName(vertex_gxp, "u_projection");
	u_draw = sceGxmProgramFindParameterByName(vertex_gxp, "u_draw");
	if (!u_projection || !u_draw || sceGxmShaderPatcherCreateVertexProgram(patcher, vertex_id, attributes, 4, &stream, 1, &vertex_program) < 0) return 0;
	for (int t = 0; t < TONE_MAPS; t++) {
		const SceGxmProgram* gxp = fragment[t];
		if (sceGxmProgramCheck(gxp) < 0 || sceGxmShaderPatcherRegisterProgram(patcher, gxp, &fragments[t].id) < 0) return 0;
		fragments[t].u_lights = sceGxmProgramFindParameterByName(gxp, "u_lights");
		fragments[t].u_scene = sceGxmProgramFindParameterByName(gxp, "u_scene");
		fragments[t].u_material = sceGxmProgramFindParameterByName(gxp, "u_material");
		if (!fragments[t].u_lights || !fragments[t].u_scene || !fragments[t].u_material) return 0;
	}
	void* mem = ev_gpu_alloc(SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE, MESH_POOL, SCE_GXM_MEMORY_ATTRIB_READ);
	pool = mem ? sceClibMspaceCreate(mem, MESH_POOL) : NULL;
	return pool != NULL;
}

void* ev_r3d_alloc(uint32_t size) {
	return sceClibMspaceMemalign(pool, 16, size);
}

void ev_r3d_free(void* p) {
	sceClibMspaceFree(pool, p);
}

void ev_r3d_memory(uint32_t* used, uint32_t* peak, uint32_t* size) {
	SceClibMspaceStats stats;
	memset(&stats, 0, sizeof stats);
	sceClibMspaceMallocStats(pool, &stats);
	*used = stats.current_in_use;
	*peak = stats.peak_in_use;
	*size = MESH_POOL;
}

void ev_r3d_begin(const EvScene* s) {
	scene = *s;
	tone = s->tone < TONE_MAPS ? s->tone : 0;
	sceGxmSetVertexProgram(ctx, vertex_program);
}

static SceGxmFragmentProgram* fragment_program(unsigned blend) {
	SceGxmFragmentProgram** program = &fragments[tone].programs[blend];
	if (*program) return *program;
	static const SceGxmBlendInfo blends[BLENDS3D] = {
		[BLEND3D_ALPHA] = { SCE_GXM_COLOR_MASK_ALL, SCE_GXM_BLEND_FUNC_ADD, SCE_GXM_BLEND_FUNC_ADD,
			SCE_GXM_BLEND_FACTOR_SRC_ALPHA, SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
			SCE_GXM_BLEND_FACTOR_ONE, SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA },
		[BLEND3D_PREMULTIPLIED] = { SCE_GXM_COLOR_MASK_ALL, SCE_GXM_BLEND_FUNC_ADD, SCE_GXM_BLEND_FUNC_ADD,
			SCE_GXM_BLEND_FACTOR_ONE, SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
			SCE_GXM_BLEND_FACTOR_ONE, SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA },
		[BLEND3D_ADDITIVE] = { SCE_GXM_COLOR_MASK_ALL, SCE_GXM_BLEND_FUNC_ADD, SCE_GXM_BLEND_FUNC_ADD,
			SCE_GXM_BLEND_FACTOR_SRC_ALPHA, SCE_GXM_BLEND_FACTOR_ONE,
			SCE_GXM_BLEND_FACTOR_ONE, SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA },
		[BLEND3D_MULTIPLY] = { SCE_GXM_COLOR_MASK_ALL, SCE_GXM_BLEND_FUNC_ADD, SCE_GXM_BLEND_FUNC_ADD,
			SCE_GXM_BLEND_FACTOR_DST_COLOR, SCE_GXM_BLEND_FACTOR_ZERO,
			SCE_GXM_BLEND_FACTOR_ONE, SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA },
	};
	sceGxmShaderPatcherCreateFragmentProgram(patcher, fragments[tone].id, SCE_GXM_OUTPUT_REGISTER_FORMAT_UCHAR4, SCE_GXM_MULTISAMPLE_NONE,
		blend == BLEND3D_OPAQUE ? NULL : &blends[blend], vertex_gxp, program);
	return *program;
}

int ev_r3d_draw(const EvDraw* d) {
	SceGxmFragmentProgram* program = d->blend < BLENDS3D ? fragment_program(d->blend) : NULL;
	if (!program) return 0;
	sceGxmSetFragmentProgram(ctx, program);
	void* uniforms;
	if (sceGxmReserveVertexDefaultUniformBuffer(ctx, &uniforms) < 0) return 0;
	sceGxmSetUniformDataF(uniforms, u_projection, 0, 16, scene.projection[d->far != 0]);
	sceGxmSetUniformDataF(uniforms, u_draw, 0, 9 * 4, d->vertex[0]);
	if (sceGxmReserveFragmentDefaultUniformBuffer(ctx, &uniforms) < 0) return 0;
	sceGxmSetUniformDataF(uniforms, fragments[tone].u_lights, 0, 24 * 4, scene.lights[0]);
	sceGxmSetUniformDataF(uniforms, fragments[tone].u_scene, 0, 3 * 4, scene.scene[0]);
	sceGxmSetUniformDataF(uniforms, fragments[tone].u_material, 0, 3 * 4, d->material[0]);
	const EvTexture* tex = d->texture;
	SceGxmTexture texture;
	sceGxmTextureInitLinear(&texture, tex->data, SCE_GXM_TEXTURE_FORMAT_U8U8U8U8_ABGR, tex->width, tex->height, 0);
	sceGxmTextureSetGammaMode(&texture, SCE_GXM_TEXTURE_GAMMA_BGR);
	SceGxmTextureFilter filter = tex->linear ? SCE_GXM_TEXTURE_FILTER_LINEAR : SCE_GXM_TEXTURE_FILTER_POINT;
	sceGxmTextureSetMinFilter(&texture, filter);
	sceGxmTextureSetMagFilter(&texture, filter);
	sceGxmTextureSetUAddrMode(&texture, d->wrap[0]);
	sceGxmTextureSetVAddrMode(&texture, d->wrap[1]);
	sceGxmSetFragmentTexture(ctx, 0, &texture);
	sceGxmSetFrontDepthFunc(ctx, d->depth & DEPTH_TEST ? SCE_GXM_DEPTH_FUNC_LESS_EQUAL : SCE_GXM_DEPTH_FUNC_ALWAYS);
	sceGxmSetFrontDepthWriteEnable(ctx, d->depth & DEPTH_WRITE ? SCE_GXM_DEPTH_WRITE_ENABLED : SCE_GXM_DEPTH_WRITE_DISABLED);
	static const SceGxmCullMode culls[] = { [CULL3D_BACK] = SCE_GXM_CULL_CW, [CULL3D_FRONT] = SCE_GXM_CULL_CCW, [CULL3D_NONE] = SCE_GXM_CULL_NONE };
	sceGxmSetCullMode(ctx, culls[d->cull <= CULL3D_NONE ? d->cull : CULL3D_NONE]);
	sceGxmSetVertexStream(ctx, 0, d->vertices);
	sceGxmDraw(ctx, SCE_GXM_PRIMITIVE_TRIANGLES, SCE_GXM_INDEX_FORMAT_U32, d->indices, d->count);
	return 1;
}

void ev_r3d_end(void) {
	ev_quads_state();
}
