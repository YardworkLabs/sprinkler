#include <3ds.h>
#include <citro2d.h>
#include <stddef.h>

#define MAX_LIGHTS 8

typedef struct {
	float position[4];
	float direction[3];
	float color[3];
	C3D_LightLut* spot;
	C3D_LightLutDA* distance;
} E3dsLight;

typedef struct {
	float projection[4][4];
	float far_projection[4][4];
	float hemisphere[4];
	const E3dsLight* lights;
	u32 light_count;
	C3D_Tex* hemisphere_texture;
} E3dsScene;

enum { BLEND3D_OPAQUE, BLEND3D_ALPHA, BLEND3D_PREMULTIPLIED, BLEND3D_ADDITIVE, BLEND3D_MULTIPLY };
enum { DEPTH_TEST = 1, DEPTH_WRITE = 2 };

typedef struct {
	float model_view[4][4];
	float normal[3][4];
	float color[4];
	float uv[4];
	u32 specular, emissive;
	const void* vertices;
	const u16* indices;
	u32 count;
	C3D_Tex* texture;
	C3D_LightLut* specular_lut;
	u8 blend, cull, depth, lit;
	u8 alpha_ref;
	u8 wrap[2];
	u8 vertex_colors;
	u8 far;
} E3dsDraw;

_Static_assert(sizeof(E3dsLight) == 48 && offsetof(E3dsLight, distance) == 44, "E3dsLight");
_Static_assert(sizeof(E3dsScene) == 156 && offsetof(E3dsScene, hemisphere_texture) == 152, "E3dsScene");
_Static_assert(sizeof(E3dsDraw) == 184 && offsetof(E3dsDraw, specular_lut) == 168 && offsetof(E3dsDraw, far) == 180, "E3dsDraw");
_Static_assert(sizeof(C3D_LightLut) == 1024, "C3D_LightLut");
_Static_assert(sizeof(C3D_LightLutDA) == 1032 && offsetof(C3D_LightLutDA, bias) == 1024 && offsetof(C3D_LightLutDA, scale) == 1028, "C3D_LightLutDA");

#define VERTEX_SIZE 28
#define CMDBUF_LIMIT 0.75f

static DVLB_s* shader;
static shaderProgram_s program;
static s8 u_projection, u_model_view, u_normal, u_color, u_uv, u_hemisphere;
static C3D_LightEnv env;
static C3D_Light lights[MAX_LIGHTS];
static const C3D_LightLut* bound_specular;
static C3D_Mtx projections[2];
static u8 far;
static u8 attributes;
static struct {
	u8 lit, textured;
	u32 specular, emissive;
} combined;

int e3ds_r3d_init(u32* shbin, u32 size) {
	shader = DVLB_ParseFile(shbin, size);
	if (!shader) return 1;
	if (R_FAILED(shaderProgramInit(&program)) || R_FAILED(shaderProgramSetVsh(&program, &shader->DVLE[0]))) return 2;
	u_projection = shaderInstanceGetUniformLocation(program.vertexShader, "projection");
	u_model_view = shaderInstanceGetUniformLocation(program.vertexShader, "modelView");
	u_normal = shaderInstanceGetUniformLocation(program.vertexShader, "normalMatrix");
	u_color = shaderInstanceGetUniformLocation(program.vertexShader, "color");
	u_uv = shaderInstanceGetUniformLocation(program.vertexShader, "uv");
	u_hemisphere = shaderInstanceGetUniformLocation(program.vertexShader, "hemisphere");

	C3D_LightEnvInit(&env);
	C3D_Material material = { .diffuse = { 1.0f, 1.0f, 1.0f }, .specular0 = { 1.0f, 1.0f, 1.0f } };
	C3D_LightEnvMaterial(&env, &material);
	C3D_LightEnvAmbient(&env, 0.0f, 0.0f, 0.0f);
	C3D_LightEnvFresnel(&env, GPU_NO_FRESNEL);
	C3D_LightEnvClampHighlights(&env, true);
	for (int i = 0; i < MAX_LIGHTS; i++) {
		if (C3D_LightInit(&lights[i], &env) < 0) return 3;
		C3D_LightEnable(&lights[i], false);
	}
	return 0;
}

static void to_mtx(C3D_Mtx* m, const float (*rows)[4], int count) {
	for (int i = 0; i < count; i++) m->r[i] = FVec4_New(rows[i][0], rows[i][1], rows[i][2], rows[i][3]);
}

static void upload_rows(int id, const float (*rows)[4], int count) {
	C3D_Mtx m;
	to_mtx(&m, rows, count);
	C3D_FVUnifMtxNx4(GPU_VERTEX_SHADER, id, &m, count);
}

void e3ds_r3d_begin(const E3dsScene* s) {
	C2D_Flush();
	C3D_BindProgram(&program);
	attributes = 0xFF;
	to_mtx(&projections[0], s->projection, 4);
	to_mtx(&projections[1], s->far_projection, 4);
	far = 0;
	C3D_FVUnifMtx4x4(GPU_VERTEX_SHADER, u_projection, &projections[0]);
	C3D_FVUnifSet(GPU_VERTEX_SHADER, u_hemisphere, s->hemisphere[0], s->hemisphere[1], s->hemisphere[2], s->hemisphere[3]);

	static const E3dsLight dark = { .position = { 0.0f, 0.0f, 1.0f, 0.0f } };
	for (u32 i = 0; i < MAX_LIGHTS; i++) {
		C3D_Light* light = &lights[i];
		const E3dsLight* l = i < s->light_count ? &s->lights[i] : i == 0 ? &dark : NULL;
		C3D_LightEnable(light, l != NULL);
		if (!l) continue;
		C3D_FVec position = FVec4_New(l->position[0], l->position[1], l->position[2], l->position[3]);
		C3D_LightPosition(light, &position);
		C3D_LightDiffuse(light, l->color[0], l->color[1], l->color[2]);
		C3D_LightSpecular0(light, l->color[0], l->color[1], l->color[2]);
		if (l->spot) {
			C3D_LightSpotLut(light, l->spot);
			C3D_LightSpotDir(light, l->direction[0], l->direction[1], l->direction[2]);
		}
		C3D_LightSpotEnable(light, l->spot != NULL);
		if (l->distance) C3D_LightDistAttn(light, l->distance);
		C3D_LightDistAttnEnable(light, l->distance != NULL);
	}
	C3D_LightEnvBind(&env);
	bound_specular = NULL;
	C3D_TexBind(1, s->hemisphere_texture);
	C3D_SetScissor(GPU_SCISSOR_DISABLE, 0, 0, 0, 0);
	C3D_DepthMap(true, -1.0f, 0.0f);
	C3D_TexEnvBufUpdate(C3D_Both, 0);
	combined.lit = 0xFF;
}

static void combine(const E3dsDraw* d) {
	u8 textured = d->texture != NULL;
	if (combined.lit == d->lit && combined.textured == textured && combined.specular == d->specular && combined.emissive == d->emissive) return;
	combined.lit = d->lit;
	combined.textured = textured;
	combined.specular = d->specular;
	combined.emissive = d->emissive;
	C3D_TexEnv* env = C3D_GetTexEnv(0);
	C3D_TexEnvInit(env);
	if (d->lit) {
		C3D_TexEnvSrc(env, C3D_RGB, GPU_FRAGMENT_PRIMARY_COLOR, GPU_TEXTURE1, 0);
		C3D_TexEnvFunc(env, C3D_RGB, GPU_ADD);
	} else {
		C3D_TexEnvSrc(env, C3D_RGB, GPU_CONSTANT, 0, 0);
	}
	C3D_TexEnvSrc(env, C3D_Alpha, GPU_PRIMARY_COLOR, 0, 0);
	env = C3D_GetTexEnv(1);
	C3D_TexEnvInit(env);
	C3D_TexEnvSrc(env, C3D_RGB, GPU_PREVIOUS, GPU_PRIMARY_COLOR, 0);
	C3D_TexEnvFunc(env, C3D_RGB, GPU_MODULATE);
	env = C3D_GetTexEnv(2);
	C3D_TexEnvInit(env);
	if (textured) {
		C3D_TexEnvSrc(env, C3D_Both, GPU_PREVIOUS, GPU_TEXTURE0, 0);
		C3D_TexEnvFunc(env, C3D_Both, GPU_MODULATE);
	}
	env = C3D_GetTexEnv(3);
	C3D_TexEnvInit(env);
	if (d->lit) {
		C3D_TexEnvSrc(env, C3D_RGB, GPU_FRAGMENT_SECONDARY_COLOR, GPU_CONSTANT, GPU_PREVIOUS);
		C3D_TexEnvFunc(env, C3D_RGB, GPU_MULTIPLY_ADD);
		C3D_TexEnvColor(env, d->specular);
	}
	env = C3D_GetTexEnv(4);
	C3D_TexEnvInit(env);
	C3D_TexEnvSrc(env, C3D_RGB, GPU_PREVIOUS, GPU_CONSTANT, 0);
	C3D_TexEnvFunc(env, C3D_RGB, GPU_ADD);
	C3D_TexEnvColor(env, d->emissive);
	C3D_TexEnvInit(C3D_GetTexEnv(5));
}

static void set_attributes(u8 colored) {
	if (attributes == colored) return;
	attributes = colored;
	C3D_AttrInfo* attr = C3D_GetAttrInfo();
	AttrInfo_Init(attr);
	AttrInfo_AddLoader(attr, 0, GPU_FLOAT, 3);
	AttrInfo_AddLoader(attr, 1, GPU_BYTE, 4);
	AttrInfo_AddLoader(attr, 2, GPU_FLOAT, 2);
	if (colored) {
		AttrInfo_AddLoader(attr, 3, GPU_UNSIGNED_BYTE, 4);
	} else {
		C3D_FixedAttribSet(AttrInfo_AddFixed(attr, 3), 255.0f, 255.0f, 255.0f, 255.0f);
	}
}

int e3ds_r3d_draw(const E3dsDraw* d) {
	if (C3D_GetCmdBufUsage() > CMDBUF_LIMIT) return 0;
	set_attributes(d->vertex_colors != 0);
	C3D_BufInfo* buf = C3D_GetBufInfo();
	BufInfo_Init(buf);
	BufInfo_Add(buf, d->vertices, VERTEX_SIZE, 4, d->vertex_colors ? 0x1320 : 0x1C20);
	if (d->far != far) {
		far = d->far;
		C3D_FVUnifMtx4x4(GPU_VERTEX_SHADER, u_projection, &projections[far]);
	}
	upload_rows(u_model_view, d->model_view, 4);
	upload_rows(u_normal, d->normal, 3);
	C3D_FVUnifSet(GPU_VERTEX_SHADER, u_color, d->color[0], d->color[1], d->color[2], d->color[3]);
	C3D_FVUnifSet(GPU_VERTEX_SHADER, u_uv, d->uv[0], d->uv[1], d->uv[2], d->uv[3]);
	if (d->texture) {
		C3D_TexSetWrap(d->texture, (GPU_TEXTURE_WRAP_PARAM)d->wrap[0], (GPU_TEXTURE_WRAP_PARAM)d->wrap[1]);
		C3D_TexBind(0, d->texture);
	}
	if (d->specular_lut && d->specular_lut != bound_specular) {
		C3D_LightEnvLut(&env, GPU_LUT_D0, GPU_LUTINPUT_NH, false, d->specular_lut);
		bound_specular = d->specular_lut;
	}
	combine(d);
	static const GPU_BLENDFACTOR factors[][2] = {
		[BLEND3D_OPAQUE] = { GPU_ONE, GPU_ZERO },
		[BLEND3D_ALPHA] = { GPU_SRC_ALPHA, GPU_ONE_MINUS_SRC_ALPHA },
		[BLEND3D_PREMULTIPLIED] = { GPU_ONE, GPU_ONE_MINUS_SRC_ALPHA },
		[BLEND3D_ADDITIVE] = { GPU_SRC_ALPHA, GPU_ONE },
		[BLEND3D_MULTIPLY] = { GPU_DST_COLOR, GPU_ZERO },
	};
	const GPU_BLENDFACTOR* f = factors[d->blend];
	C3D_AlphaBlend(GPU_BLEND_ADD, GPU_BLEND_ADD, f[0], f[1], f[0], f[1]);
	C3D_AlphaTest(d->alpha_ref != 0, GPU_GEQUAL, d->alpha_ref);
	C3D_DepthTest(true, d->depth & DEPTH_TEST ? GPU_GEQUAL : GPU_ALWAYS, d->depth & DEPTH_WRITE ? GPU_WRITE_ALL : GPU_WRITE_COLOR);
	C3D_CullFace((GPU_CULLMODE)d->cull);
	if (d->indices) {
		C3D_DrawElements(GPU_TRIANGLES, d->count, C3D_UNSIGNED_SHORT, d->indices);
	} else {
		C3D_DrawArrays(GPU_TRIANGLES, 0, d->count);
	}
	if (d->texture && (d->wrap[0] || d->wrap[1])) C3D_TexSetWrap(d->texture, GPU_CLAMP_TO_EDGE, GPU_CLAMP_TO_EDGE);
	return 1;
}

int e3ds_r3d_draw_part(const E3dsDraw* d) {
	if (C3D_GetCmdBufUsage() > CMDBUF_LIMIT) return 0;
	C3D_BufInfo* buf = C3D_GetBufInfo();
	BufInfo_Init(buf);
	BufInfo_Add(buf, d->vertices, VERTEX_SIZE, 4, d->vertex_colors ? 0x1320 : 0x1C20);
	C3D_FVUnifSet(GPU_VERTEX_SHADER, u_uv, d->uv[0], d->uv[1], d->uv[2], d->uv[3]);
	if (d->texture) {
		C3D_TexSetWrap(d->texture, (GPU_TEXTURE_WRAP_PARAM)d->wrap[0], (GPU_TEXTURE_WRAP_PARAM)d->wrap[1]);
		C3D_TexBind(0, d->texture);
	}
	if (d->indices) {
		C3D_DrawElements(GPU_TRIANGLES, d->count, C3D_UNSIGNED_SHORT, d->indices);
	} else {
		C3D_DrawArrays(GPU_TRIANGLES, 0, d->count);
	}
	if (d->texture && (d->wrap[0] || d->wrap[1])) C3D_TexSetWrap(d->texture, GPU_CLAMP_TO_EDGE, GPU_CLAMP_TO_EDGE);
	return 1;
}

void e3ds_r3d_end(C3D_Tex* white) {
	C3D_LightEnvBind(NULL);
	C3D_AlphaTest(false, GPU_ALWAYS, 0);
	C2D_Prepare();
	C3D_DepthTest(true, GPU_ALWAYS, GPU_WRITE_COLOR);
	Tex3DS_SubTexture sub = { 0, 0, 0.0f, 1.0f, 1.0f, 0.0f };
	C2D_DrawParams params = { { 0.0f, 0.0f, 0.0f, 0.0f }, { 0.0f, 0.0f }, 0.0f, 0.0f };
	C2D_DrawImage((C2D_Image){ white, &sub }, &params, NULL);
}
