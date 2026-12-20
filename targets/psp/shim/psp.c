#include <pspaudio.h>
#include <pspctrl.h>
#include <pspdisplay.h>
#include <pspge.h>
#include <pspgu.h>
#include <pspkernel.h>
#include <pspsysmem.h>
#include <psputils.h>

#include <malloc.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include "psp.h"

PSP_MODULE_INFO("Ember", 0, 1, 0);
PSP_MAIN_THREAD_ATTR(PSP_THREAD_ATTR_USER);
PSP_MAIN_THREAD_STACK_SIZE_KB(EMBERPSP_STACK_KB);
PSP_HEAP_SIZE_KB(EMBERPSP_HEAP_KB);
unsigned int _nativeaot_memory_size = EMBERPSP_RUNTIME_KB * 1024u;

#define WIDTH 480
#define HEIGHT 272
#define STRIDE 512
#define FRAME_BYTES (STRIDE * HEIGHT * 4)
#define LIST_RESERVE 1024
#define INDEX_QUADS 512
#define VERTEX_TYPE (GU_TEXTURE_32BITF | GU_COLOR_8888 | GU_VERTEX_32BITF | GU_INDEX_16BIT | GU_TRANSFORM_3D)
#define AUDIO_PRIORITY 0x18
#define TEXTURE_MAX_SIDE 512
#define AUDIO_FRAMES_MIN 64
#define AUDIO_FRAMES_MAX 65472

typedef struct {
	float u, v;
	uint32_t color;
	float x, y, z;
} EpVertex;

enum { FORMAT_RGBA8, FORMAT_A8 };
enum { READ_RGBA, READ_COVERAGE, READ_COVERAGE_PREMULTIPLIED, READ_CHANNEL };
enum { BLEND_ALPHA, BLEND_ADDITIVE, BLEND_OPAQUE, BLEND_PREMULTIPLIED, BLEND_SUBTRACT };
enum { CLUT_COVERAGE, CLUT_SPREAD, CLUT_GREY, CLUTS };

typedef struct {
	uint8_t blend, scissored;
	uint16_t scissor[4];
	float matrix[16];
} EpState;

typedef struct {
	uint32_t buttons;
	uint8_t lx, ly;
} EpInput;

typedef struct {
	uint32_t heap_used, heap_taken, heap_size;
	uint32_t runtime_size;
	uint32_t free_total, free_largest;
} EpMemory;

_Static_assert(sizeof(EpTexture) == 12 && offsetof(EpTexture, width) == 4 && offsetof(EpTexture, format) == 8, "EpTexture");
_Static_assert(sizeof(EpVertex) == 24 && offsetof(EpVertex, color) == 8 && offsetof(EpVertex, x) == 12, "EpVertex");
_Static_assert(sizeof(EpState) == 76 && offsetof(EpState, scissor) == 2 && offsetof(EpState, matrix) == 12, "EpState");
_Static_assert(sizeof(EpInput) == 8 && offsetof(EpInput, lx) == 4, "EpInput");
_Static_assert(sizeof(EpMemory) == 24 && offsetof(EpMemory, free_largest) == 20, "EpMemory");

static uint32_t __attribute__((aligned(64))) list[LIST_BYTES / 4];
static uint16_t __attribute__((aligned(16))) indices[INDEX_QUADS * 6];
static uint32_t __attribute__((aligned(64))) cluts[CLUTS][256];
static ScePspFMatrix4 identity;
static volatile int exit_requested;
static int audio_frames;

static struct {
	uint8_t blend, scissored, empty, full;
	int textured;
	const uint32_t* clut;
	unsigned shift;
	const void* image;
	uint16_t image_width, image_height;
	int psm, filter;
	int open;
	ScePspFMatrix4 matrix;
} state;

static int room(size_t bytes);

static void forget_image(const void* data) {
	if (!data || data != state.image) return;
	state.image = NULL;
	if (state.open && room(0)) sceGuTexFlush();
}

static int exit_callback(int arg1, int arg2, void* common) {
	(void)arg1;
	(void)arg2;
	(void)common;
	exit_requested = 1;
	return 0;
}

static int callback_thread(SceSize args, void* argp) {
	(void)args;
	(void)argp;
	int callback = sceKernelCreateCallback("ember exit", exit_callback, NULL);
	sceKernelRegisterExitCallback(callback);
	sceKernelSleepThreadCB();
	return 0;
}

int ep_init(void) {
	int thread = sceKernelCreateThread("ember exit", callback_thread, 0x11, 4096, PSP_THREAD_ATTR_USER, NULL);
	if (thread < 0 || sceKernelStartThread(thread, 0, NULL) < 0) return 1;

	for (uint16_t q = 0; q < INDEX_QUADS; q++) {
		uint16_t v = q * 4, *out = indices + q * 6;
		out[0] = v, out[1] = v + 1, out[2] = v + 2, out[3] = v + 2, out[4] = v + 1, out[5] = v + 3;
	}
	for (uint32_t i = 0; i < 256; i++) {
		cluts[CLUT_COVERAGE][i] = i << 24 | 0xffffff;
		cluts[CLUT_SPREAD][i] = i * 0x01010101u;
		cluts[CLUT_GREY][i] = 0xff000000u | i * 0x010101u;
	}
	identity.x.x = identity.y.y = identity.z.z = identity.w.w = 1.0f;
	sceKernelDcacheWritebackAll();

	sceCtrlSetSamplingCycle(0);
	sceCtrlSetSamplingMode(PSP_CTRL_MODE_ANALOG);

	if (sceGuInit() < 0) return 2;
	sceGuStart(GU_DIRECT, list);
	sceGuDrawBuffer(GU_PSM_8888, (void*)0, STRIDE);
	sceGuDispBuffer(WIDTH, HEIGHT, (void*)FRAME_BYTES, STRIDE);
	sceGuDepthBuffer((void*)(2 * FRAME_BYTES), STRIDE);
	sceGuOffset(2048 - WIDTH / 2, 2048 - HEIGHT / 2);
	sceGuViewport(2048, 2048, WIDTH, HEIGHT);
	sceGuDepthRange(65535, 0);
	sceGuDisable(GU_DEPTH_TEST);
	sceGuDepthMask(GU_TRUE);
	sceGuDisable(GU_CULL_FACE);
	sceGuEnable(GU_CLIP_PLANES);
	sceGuShadeModel(GU_SMOOTH);
	sceGuTexFunc(GU_TFX_MODULATE, GU_TCC_RGBA);
	sceGuTexWrap(GU_CLAMP, GU_CLAMP);
	sceGuTexScale(1.0f, 1.0f);
	sceGuTexOffset(0.0f, 0.0f);
	sceGuFinish();
	sceGuSync(GU_SYNC_FINISH, GU_SYNC_WAIT);
	sceDisplayWaitVblankStart();
	sceGuDisplay(GU_TRUE);
	return 0;
}

void ep_exit(void) {
	sceGuTerm();
}

void ep_exit_game(void) {
	sceKernelExitGame();
	for (;;) sceKernelSleepThread();
}

int ep_exit_requested(void) {
	return exit_requested;
}

void ep_memory(EpMemory* out) {
	if (!out) return;
	struct mallinfo heap = mallinfo();
	out->heap_used = heap.uordblks;
	out->heap_taken = heap.arena;
	out->heap_size = EMBERPSP_HEAP_KB * 1024u;
	out->runtime_size = _nativeaot_memory_size;
	out->free_total = sceKernelTotalFreeMemSize();
	out->free_largest = sceKernelMaxFreeMemSize();
}

#define STACK_PAINT 0xa5
#define STACK_KERNEL 16

static int stack_bounds(uint8_t** low, uint8_t** high) {
	SceKernelThreadInfo info;
	memset(&info, 0, sizeof info);
	info.size = sizeof info;
	if (sceKernelReferThreadStatus(sceKernelGetThreadId(), &info) < 0) return 0;
	if (!info.stack || info.stackSize <= STACK_KERNEL) return 0;
	uintptr_t base = (uintptr_t)info.stack;
	if (base > UINTPTR_MAX - (uintptr_t)info.stackSize) return 0;
	*low = info.stack;
	*high = *low + info.stackSize;
	return 1;
}

void ep_stack_paint(void) {
	uint8_t *low, *high, *here = __builtin_frame_address(0);
	if (!stack_bounds(&low, &high)) return;
	uintptr_t bottom = (uintptr_t)low + STACK_KERNEL, top = (uintptr_t)here;
	if (top <= (uintptr_t)low || top > (uintptr_t)high || top - (uintptr_t)low <= 8192) return;
	memset((void*)bottom, STACK_PAINT, top - 4096 - bottom);
}

void ep_stack(uint32_t* size, uint32_t* used) {
	uint8_t *low, *high, *p;
	if (!size || !used) return;
	*size = *used = 0;
	if (!stack_bounds(&low, &high)) return;
	for (p = low + STACK_KERNEL; p < high && *p == STACK_PAINT; p++) {}
	*size = high - low;
	*used = high - p;
}

void ep_input(EpInput* out) {
	static unsigned int seen;
	static int has_seen;
	SceCtrlData pads[8];
	if (!out) return;
	int n = sceCtrlPeekBufferPositive(pads, 8);
	if (n > 8) n = 8;
	if (n <= 0) {
		out->buttons = 0;
		out->lx = out->ly = 128;
		return;
	}
	out->buttons = pads[n - 1].Buttons;
	for (int i = 0; i < n - 1; i++)
		if (has_seen && (int)(pads[i].TimeStamp - seen) > 0) out->buttons |= pads[i].Buttons;
	seen = pads[n - 1].TimeStamp;
	has_seen = 1;
	out->lx = pads[n - 1].Lx;
	out->ly = pads[n - 1].Ly;
}

static size_t texture_bytes(uint16_t width, uint16_t height, int format) {
	return (size_t)width * height * (format == FORMAT_A8 ? 1 : 4);
}

EpTexture* ep_texture_new(uint16_t width, uint16_t height, int format, int linear) {
	if (width == 0 || height == 0 || width > TEXTURE_MAX_SIDE || height > TEXTURE_MAX_SIDE) return NULL;
	if (format != FORMAT_RGBA8 && format != FORMAT_A8) return NULL;
	EpTexture* tex = malloc(sizeof *tex);
	if (!tex) return NULL;
	tex->data = memalign(16, texture_bytes(width, height, format));
	if (!tex->data) {
		free(tex);
		return NULL;
	}
	tex->width = width;
	tex->height = height;
	tex->format = format;
	tex->linear = linear != 0;
	return tex;
}

void ep_texture_free(EpTexture* tex) {
	if (!tex) return;
	forget_image(tex->data);
	free(tex->data);
	free(tex);
}

void ep_texture_written(const EpTexture* tex) {
	if (!tex) return;
	sceKernelDcacheWritebackRange(tex->data, texture_bytes(tex->width, tex->height, tex->format));
	forget_image(tex->data);
}

static void blend(int mode) {
	if (mode == BLEND_OPAQUE) {
		sceGuDisable(GU_BLEND);
		return;
	}
	sceGuEnable(GU_BLEND);
	switch (mode) {
	case BLEND_ALPHA: sceGuBlendFunc(GU_ADD, GU_SRC_ALPHA, GU_ONE_MINUS_SRC_ALPHA, 0, 0); break;
	case BLEND_ADDITIVE: sceGuBlendFunc(GU_ADD, GU_SRC_ALPHA, GU_FIX, 0, 0xffffff); break;
	case BLEND_PREMULTIPLIED: sceGuBlendFunc(GU_ADD, GU_FIX, GU_ONE_MINUS_SRC_ALPHA, 0xffffff, 0); break;
	case BLEND_SUBTRACT: sceGuBlendFunc(GU_REVERSE_SUBTRACT, GU_SRC_ALPHA, GU_FIX, 0, 0xffffff); break;
	}
}

void ep_frame_begin(uint32_t clear) {
	sceGuStart(GU_DIRECT, list);
	state.open = 1;
	sceGuSetMatrix(GU_VIEW, &identity);
	sceGuSetMatrix(GU_MODEL, &identity);
	sceGuDisable(GU_SCISSOR_TEST);
	sceGuDisable(GU_TEXTURE_2D);
	blend(BLEND_OPAQUE);
	sceGuClearColor(clear);
	sceGuClear(GU_COLOR_BUFFER_BIT);
	state.blend = BLEND_OPAQUE;
	state.scissored = 0;
	state.empty = 0;
	state.full = 0;
	state.textured = 0;
	state.clut = NULL;
	state.image = NULL;
	memset(&state.matrix, 0, sizeof state.matrix);
}

static int room(size_t bytes) {
	if (!state.full && sceGuCheckList() + bytes + LIST_RESERVE > LIST_BYTES) state.full = 1;
	return !state.full;
}

void ep_state(const EpState* s) {
	if (!s || !room(0)) return;
	if (s->blend != state.blend) {
		state.blend = s->blend;
		blend(s->blend);
	}
	if (!s->scissored) {
		if (state.scissored) sceGuDisable(GU_SCISSOR_TEST);
		state.scissored = 0;
		state.empty = 0;
	} else {
		int x0 = s->scissor[0], y0 = s->scissor[1];
		int x1 = s->scissor[2] < WIDTH ? s->scissor[2] : WIDTH, y1 = s->scissor[3] < HEIGHT ? s->scissor[3] : HEIGHT;
		state.empty = x1 <= x0 || y1 <= y0;
		if (!state.empty) {
			sceGuScissor(x0, y0, x1 - x0, y1 - y0);
			if (!state.scissored) sceGuEnable(GU_SCISSOR_TEST);
			state.scissored = 1;
		}
	}
	if (memcmp(&state.matrix, s->matrix, sizeof s->matrix) != 0) {
		memcpy(&state.matrix, s->matrix, sizeof s->matrix);
		sceGuSetMatrix(GU_PROJECTION, &state.matrix);
	}
}

static void bind(const EpTexture* tex, int read, int plane) {
	if (!tex) {
		if (state.textured) sceGuDisable(GU_TEXTURE_2D);
		state.textured = 0;
		return;
	}
	if (!state.textured) sceGuEnable(GU_TEXTURE_2D);
	state.textured = 1;
	int psm = GU_PSM_8888;
	if (read != READ_RGBA) {
		const uint32_t* clut = cluts[CLUT_SPREAD];
		unsigned shift = 0;
		if (read == READ_COVERAGE) {
			clut = cluts[CLUT_COVERAGE];
			psm = GU_PSM_T8;
		} else if (read == READ_COVERAGE_PREMULTIPLIED) {
			psm = GU_PSM_T8;
		} else {
			if (plane < 0 || plane > 3) plane = 3;
			if (plane < 3) clut = cluts[CLUT_GREY];
			shift = plane * 8;
			psm = GU_PSM_T32;
		}
		if (clut != state.clut || shift != state.shift) {
			sceGuClutMode(GU_PSM_8888, shift, 0xff, 0);
			sceGuClutLoad(256 / 8, clut);
			sceGuTexFlush();
			state.clut = clut;
			state.shift = shift;
		}
	}
	int filter = tex->linear ? GU_LINEAR : GU_NEAREST;
	if (state.image == tex->data && state.image_width == tex->width && state.image_height == tex->height && state.psm == psm && state.filter == filter) return;
	sceGuTexMode(psm, 0, 0, GU_TRUE);
	sceGuTexImage(0, tex->width, tex->height, tex->width, tex->data);
	sceGuTexFilter(filter, filter);
	state.image = tex->data;
	state.image_width = tex->width;
	state.image_height = tex->height;
	state.psm = psm;
	state.filter = filter;
}

int ep_draw(const EpTexture* tex, int read, int plane, const EpVertex* vertices, uint32_t quads) {
	if (state.full) return 0;
	if (state.empty || quads == 0) return 1;
	if (!vertices || (read != READ_RGBA && read != READ_COVERAGE && read != READ_COVERAGE_PREMULTIPLIED && read != READ_CHANNEL)) return 1;
	if (!room((quads < INDEX_QUADS ? quads : INDEX_QUADS) * 4 * sizeof *vertices)) return 0;
	bind(tex, read, plane);
	while (quads > 0) {
		uint32_t n = quads < INDEX_QUADS ? quads : INDEX_QUADS;
		size_t bytes = n * 4 * sizeof *vertices;
		if (!room(bytes)) return 0;
		void* out = sceGuGetMemory(bytes);
		if (!out) return 0;
		memcpy(out, vertices, bytes);
		sceGuDrawArray(GU_TRIANGLES, VERTEX_TYPE, n * 6, indices, out);
		vertices += n * 4;
		quads -= n;
	}
	return 1;
}

void ep_frame_end(void) {
	state.open = 0;
	sceGuFinish();
	sceGuSync(GU_SYNC_FINISH, GU_SYNC_WAIT);
}

void ep_present(void) {
	sceDisplayWaitVblankStart();
	sceGuSwapBuffers();
}

int ep_audio_open(int frames) {
	if (frames < AUDIO_FRAMES_MIN || frames > AUDIO_FRAMES_MAX || frames % 64 != 0) return -1;
	audio_frames = frames;
	return sceAudioChReserve(PSP_AUDIO_NEXT_CHANNEL, frames, PSP_AUDIO_FORMAT_STEREO);
}

int ep_audio_output(int channel, const int16_t* samples) {
	if (!samples || audio_frames == 0) return -1;
	sceKernelDcacheWritebackRange(samples, (size_t)audio_frames * 4);
	return sceAudioOutputBlocking(channel, PSP_AUDIO_VOLUME_MAX, (void*)samples);
}

void ep_audio_close(int channel) {
	while (sceAudioGetChannelRestLen(channel) > 0) sceKernelDelayThread(1000);
	sceAudioChRelease(channel);
}

void ep_audio_thread_priority(void) {
	sceKernelChangeThreadPriority(0, AUDIO_PRIORITY);
}
