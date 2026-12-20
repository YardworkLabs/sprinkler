#include <pspgu.h>
#include <pspkernel.h>

#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include "psp.h"

#define LIGHTS 4

typedef struct {
	float position[3];
	float direction[3];
	float attenuation[3];
	float exponent, cutoff;
	uint8_t type, specular;
} EpLight3d;

typedef struct {
	float projection[16];
	float far_projection[16];
	const EpLight3d* lights;
	uint32_t light_count;
} EpScene3d;

enum { BLEND3D_OPAQUE, BLEND3D_ALPHA, BLEND3D_PREMULTIPLIED, BLEND3D_ADDITIVE, BLEND3D_MULTIPLY };
enum { CULL3D_NONE, CULL3D_BACK, CULL3D_FRONT };
enum { DEPTH_TEST = 1, DEPTH_WRITE = 2 };
enum { REPEAT_U = 1, REPEAT_V = 2 };

typedef struct {
	float model_view[16];
	const void* vertices;
	const uint16_t* indices;
	uint32_t count;
	uint32_t copied;
	const EpTexture* texture;
	float uv_scale[2];
	uint32_t ambient, emissive;
	uint32_t diffuse[LIGHTS], specular[LIGHTS];
	float shininess;
	uint8_t lights;
	uint8_t blend, cull, depth;
	uint8_t alpha_ref;
	uint8_t repeat;
	uint8_t vertex_colors;
	uint8_t far;
	uint8_t two_sided;
	uint8_t powered;
} EpDraw3d;

_Static_assert(GU_DIRECTIONAL == 0 && GU_POINTLIGHT == 1 && GU_SPOTLIGHT == 2, "the light kinds of src/sys.rs");
_Static_assert(sizeof(EpLight3d) == 48 && offsetof(EpLight3d, type) == 44, "EpLight3d");
_Static_assert(sizeof(EpScene3d) == 136 && offsetof(EpScene3d, lights) == 128, "EpScene3d");
_Static_assert(sizeof(EpDraw3d) == 148 && offsetof(EpDraw3d, shininess) == 132 && offsetof(EpDraw3d, powered) == 145, "EpDraw3d");

#define VERTEX_SIZE 36
#define VERTEX_TYPE (GU_TEXTURE_32BITF | GU_COLOR_8888 | GU_NORMAL_32BITF | GU_VERTEX_32BITF | GU_TRANSFORM_3D)
#define MAX_COUNT 65535
#define SCENE_BYTES (LIST_BYTES / 2)
#define DRAW_STATE_BYTES 512

static ScePspFMatrix4 projections[2];
static ScePspFMatrix4 identity;
static EpLight3d lights[LIGHTS];
static uint32_t light_count;
static uint8_t far, lights_on, powered;
static int full;
static int start;

void ep_writeback(const void* data, uint32_t bytes) {
	if (!data || bytes == 0) return;
	sceKernelDcacheWritebackRange(data, bytes);
}

void ep_r3d_begin(const EpScene3d* s) {
	start = sceGuCheckList();
	full = s == NULL;
	if (full) return;
	memcpy(&projections[0], s->projection, sizeof projections[0]);
	memcpy(&projections[1], s->far_projection, sizeof projections[1]);
	identity.x.x = identity.y.y = identity.z.z = identity.w.w = 1.0f;
	far = 0;
	sceGuSetMatrix(GU_PROJECTION, &projections[0]);
	sceGuClearDepth(0);
	sceGuClear(GU_DEPTH_BUFFER_BIT);
	sceGuEnable(GU_DEPTH_TEST);
	sceGuEnable(GU_LIGHTING);
	sceGuLightMode(GU_SEPARATE_SPECULAR_COLOR);
	sceGuMaterial(GU_AMBIENT | GU_DIFFUSE | GU_SPECULAR, 0xffffffff);
	light_count = s->lights ? (s->light_count < LIGHTS ? s->light_count : LIGHTS) : 0;
	if (light_count) memcpy(lights, s->lights, light_count * sizeof *lights);
	powered = 0;
	for (uint32_t i = 0; i < light_count; i++) {
		EpLight3d* l = &lights[i];
		if (l->type != GU_DIRECTIONAL && l->type != GU_POINTLIGHT && l->type != GU_SPOTLIGHT) l->type = GU_DIRECTIONAL;
		ScePspFVector3 position = { l->position[0], l->position[1], l->position[2] };
		sceGuLight(i, l->type, l->specular ? GU_DIFFUSE_AND_SPECULAR : GU_DIFFUSE, &position);
		sceGuLightColor(i, GU_AMBIENT, 0);
		if (l->type != GU_DIRECTIONAL) sceGuLightAtt(i, l->attenuation[0], l->attenuation[1], l->attenuation[2]);
		if (l->type == GU_SPOTLIGHT) {
			ScePspFVector3 direction = { l->direction[0], l->direction[1], l->direction[2] };
			sceGuLightSpot(i, &direction, l->exponent, l->cutoff);
		}
	}
	for (int i = 0; i < LIGHTS; i++) sceGuDisable(GU_LIGHT0 + i);
	lights_on = 0;
}

static void blend(int mode) {
	if (mode == BLEND3D_OPAQUE) {
		sceGuDisable(GU_BLEND);
		return;
	}
	sceGuEnable(GU_BLEND);
	switch (mode) {
	case BLEND3D_ALPHA: sceGuBlendFunc(GU_ADD, GU_SRC_ALPHA, GU_ONE_MINUS_SRC_ALPHA, 0, 0); break;
	case BLEND3D_PREMULTIPLIED: sceGuBlendFunc(GU_ADD, GU_FIX, GU_ONE_MINUS_SRC_ALPHA, 0xffffff, 0); break;
	case BLEND3D_ADDITIVE: sceGuBlendFunc(GU_ADD, GU_SRC_ALPHA, GU_FIX, 0, 0xffffff); break;
	case BLEND3D_MULTIPLY: sceGuBlendFunc(GU_ADD, GU_SRC_COLOR, GU_FIX, 0, 0); break;
	}
}

static void triangles(const uint8_t* vertices, const uint16_t* indices, uint32_t count) {
	for (uint32_t done = 0; done < count;) {
		uint32_t n = count - done < MAX_COUNT ? count - done : MAX_COUNT;
		if (indices) {
			sceGuDrawArray(GU_TRIANGLES, VERTEX_TYPE | GU_INDEX_16BIT, n, indices + done, vertices);
		} else {
			sceGuDrawArray(GU_TRIANGLES, VERTEX_TYPE, n, NULL, vertices + (size_t)done * VERTEX_SIZE);
		}
		done += n;
	}
}

uint32_t ep_r3d_room(void) {
	size_t used = (size_t)(sceGuCheckList() - start) + DRAW_STATE_BYTES;
	return full || used >= SCENE_BYTES ? 0 : SCENE_BYTES - used;
}

int ep_r3d_draw(const EpDraw3d* d) {
	if (full) return 0;
	if (!d || !d->vertices || d->count == 0) return 1;
	if (d->copied > SCENE_BYTES / VERTEX_SIZE || d->count > SCENE_BYTES / 2) {
		full = 1;
		return 0;
	}
	size_t copied = d->copied ? (size_t)d->copied * VERTEX_SIZE + (d->indices ? (size_t)d->count * 2 : 0) : 0;
	if ((size_t)(sceGuCheckList() - start) + copied + DRAW_STATE_BYTES > SCENE_BYTES) {
		full = 1;
		return 0;
	}
	uint8_t layer = d->far ? 1 : 0;
	if (layer != far) {
		far = layer;
		sceGuSetMatrix(GU_PROJECTION, &projections[far]);
	}
	ScePspFMatrix4 model_view;
	memcpy(&model_view, d->model_view, sizeof model_view);
	sceGuSetMatrix(GU_MODEL, &model_view);

	const EpTexture* t = d->texture;
	if (t && t->data) {
		sceGuEnable(GU_TEXTURE_2D);
		sceGuTexMode(GU_PSM_8888, 0, 0, GU_TRUE);
		sceGuTexImage(0, t->width, t->height, t->width, t->data);
		int filter = t->linear ? GU_LINEAR : GU_NEAREST;
		sceGuTexFilter(filter, filter);
		sceGuTexScale(d->uv_scale[0], d->uv_scale[1]);
		sceGuTexWrap(d->repeat & REPEAT_U ? GU_REPEAT : GU_CLAMP, d->repeat & REPEAT_V ? GU_REPEAT : GU_CLAMP);
	} else {
		sceGuDisable(GU_TEXTURE_2D);
	}

	for (int i = 0; i < LIGHTS; i++) {
		int on = d->lights >> i & 1;
		if (on != (lights_on >> i & 1)) {
			if (on) sceGuEnable(GU_LIGHT0 + i);
			else sceGuDisable(GU_LIGHT0 + i);
		}
		if (on) {
			sceGuLightColor(i, GU_DIFFUSE, d->diffuse[i]);
			sceGuLightColor(i, GU_SPECULAR, d->specular[i]);
		}
	}
	lights_on = d->lights;
	if (d->powered != powered) {
		powered = d->powered;
		for (uint32_t i = 0; i < light_count; i++) {
			const EpLight3d* l = &lights[i];
			if (!l->specular) continue;
			ScePspFVector3 position = { l->position[0], l->position[1], l->position[2] };
			sceGuLight(i, l->type, powered ? GU_POWERED_DIFFUSE : GU_DIFFUSE_AND_SPECULAR, &position);
		}
	}
	sceGuAmbient(d->ambient);
	sceGuModelColor(d->emissive, 0xffffff, 0xffffff, 0xffffff);
	sceGuColorMaterial(d->vertex_colors ? GU_AMBIENT | GU_DIFFUSE : 0);
	sceGuSpecular(d->shininess);

	blend(d->blend);
	if (d->alpha_ref) {
		sceGuEnable(GU_ALPHA_TEST);
		sceGuAlphaFunc(GU_GEQUAL, d->alpha_ref, 0xff);
	} else {
		sceGuDisable(GU_ALPHA_TEST);
	}
	sceGuDepthFunc(d->depth & DEPTH_TEST ? GU_GEQUAL : GU_ALWAYS);
	sceGuDepthMask(d->depth & DEPTH_WRITE ? GU_FALSE : GU_TRUE);
	if (d->cull == CULL3D_NONE && !d->two_sided) {
		sceGuDisable(GU_CULL_FACE);
	} else {
		sceGuEnable(GU_CULL_FACE);
		sceGuFrontFace(d->cull == CULL3D_BACK ? GU_CCW : GU_CW);
	}

	const uint8_t* vertices = d->vertices;
	const uint16_t* indices = d->indices;
	if (d->copied) {
		void* v = sceGuGetMemory((int)(d->copied * VERTEX_SIZE));
		if (!v) {
			full = 1;
			return 0;
		}
		memcpy(v, vertices, (size_t)d->copied * VERTEX_SIZE);
		vertices = v;
		if (indices) {
			void* i = sceGuGetMemory((int)(d->count * 2));
			if (!i) {
				full = 1;
				return 0;
			}
			memcpy(i, indices, (size_t)d->count * 2);
			indices = i;
		}
	}
	if (d->two_sided) {
		sceGuEnable(GU_FACE_NORMAL_REVERSE);
		triangles(vertices, indices, d->count);
		sceGuDisable(GU_FACE_NORMAL_REVERSE);
		if (d->cull == CULL3D_FRONT) return 1;
		sceGuFrontFace(GU_CCW);
	}
	triangles(vertices, indices, d->count);
	return 1;
}

uint32_t ep_r3d_end(void) {
	for (int i = 0; i < LIGHTS; i++) sceGuDisable(GU_LIGHT0 + i);
	sceGuDisable(GU_LIGHTING);
	sceGuDisable(GU_DEPTH_TEST);
	sceGuDepthMask(GU_TRUE);
	sceGuDisable(GU_CULL_FACE);
	sceGuDisable(GU_ALPHA_TEST);
	sceGuDisable(GU_BLEND);
	sceGuDisable(GU_TEXTURE_2D);
	sceGuTexScale(1.0f, 1.0f);
	sceGuTexWrap(GU_CLAMP, GU_CLAMP);
	sceGuSetMatrix(GU_MODEL, &identity);
	return sceGuCheckList() - start;
}
