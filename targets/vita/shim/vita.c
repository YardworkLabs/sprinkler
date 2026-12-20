#include <psp2/appmgr.h>
#include <psp2/audioout.h>
#include <psp2/ctrl.h>
#include <psp2/display.h>
#include <psp2/gxm.h>
#include <psp2/kernel/clib.h>
#include <psp2/kernel/sysmem.h>
#include <psp2/kernel/threadmgr.h>
#include <psp2/touch.h>

#include <malloc.h>
#include <math.h>
#include <stddef.h>
#include <stdint.h>
#include <string.h>

#include "shaders.h"
#include "shim.h"

const SceSize sceUserMainThreadStackSize = 1024 * 1024;
int _newlib_heap_size_user = 96 * 1024 * 1024;
uint32_t _nativeaot_memory_size = 64 * 1024 * 1024;

#define WIDTH 960
#define HEIGHT 544
#define STRIDE 960
#define BUFFERS 3
#define MAX_PENDING_SWAPS (BUFFERS - 1)
#define MAX_QUADS 16384
#define VERTEX_POOL (4 * 1024 * 1024)
#define TEXTURE_POOL (64 * 1024 * 1024)
#define ALIGN(x, a) (((x) + ((a) - 1)) & ~((a) - 1))

typedef struct {
	float x, y, u, v;
	uint32_t color;
} EvVertex;

enum { READ_RGBA, READ_COVERAGE, READ_COVERAGE_PREMULTIPLIED, READ_CHANNEL };
enum { BLEND_ALPHA, BLEND_ADDITIVE, BLEND_OPAQUE, BLEND_PREMULTIPLIED, BLEND_SUBTRACT, BLEND_NOCOLOR, BLENDS };

typedef struct {
	uint8_t blend, scissored;
	uint16_t scissor[4];
	float wvp[16];
} EvState;

typedef struct {
	uint32_t buttons;
	uint8_t lx, ly, rx, ry;
	uint32_t touches;
	uint8_t ids[SCE_TOUCH_MAX_REPORT];
	int16_t x[SCE_TOUCH_MAX_REPORT], y[SCE_TOUCH_MAX_REPORT];
} EvInput;

typedef struct {
	uint32_t heap_used, heap_reserved, heap_size;
	uint32_t textures_used, textures_peak, textures_size;
	uint32_t free_user, free_cdram;
} EvMemory;

typedef struct {
	void* address;
} EvDisplay;

static SceGxmContext* ctx;
static SceGxmRenderTarget* target;
static SceGxmShaderPatcher* patcher;
static SceGxmShaderPatcherId vertex_id, fragment_id;
static SceGxmVertexProgram* vertex_program;
static SceGxmFragmentProgram* fragment_programs[BLENDS];
static const SceGxmProgramParameter* wvp_param;
static SceGxmColorSurface surfaces[BUFFERS];
static SceGxmSyncObject* syncs[BUFFERS];
static void* buffers[BUFFERS];
static SceGxmDepthStencilSurface depth_stencil;
static unsigned back, front;
static uint16_t* indices;
static uint8_t* vertex_pool;
static size_t vertices_used;
static SceClibMspace texture_pool;

static struct {
	uint8_t blend, scissored;
	uint16_t scissor[4];
	float wvp[16];
	unsigned stencil_ref, next_ref;
	int clip_unwritten;
	const EvTexture* white;
} state;

static const float ORTHO[16] = {
	2.0f / WIDTH, 0.0f, 0.0f, 0.0f,
	0.0f, -2.0f / HEIGHT, 0.0f, 0.0f,
	0.0f, 0.0f, 0.0f, 0.0f,
	-1.0f, 1.0f, 0.5f, 1.0f,
};

static void* gpu_alloc(SceKernelMemBlockType type, unsigned size, SceGxmMemoryAttribFlags attribs) {
	size = ALIGN(size, type == SCE_KERNEL_MEMBLOCK_TYPE_USER_CDRAM_RW ? 256 * 1024 : 4 * 1024);
	SceUID uid = sceKernelAllocMemBlock("ember gpu", type, size, NULL);
	void* mem;
	if (uid < 0) return NULL;
	if (sceKernelGetMemBlockBase(uid, &mem) < 0 || sceGxmMapMemory(mem, size, attribs) < 0) {
		sceKernelFreeMemBlock(uid);
		return NULL;
	}
	return mem;
}

static void* usse_alloc(unsigned size, unsigned* offset, int fragment) {
	size = ALIGN(size, 4 * 1024);
	SceUID uid = sceKernelAllocMemBlock("ember usse", SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE, size, NULL);
	void* mem;
	if (uid < 0) return NULL;
	int mapped = sceKernelGetMemBlockBase(uid, &mem) >= 0
		&& (fragment ? sceGxmMapFragmentUsseMemory(mem, size, offset) : sceGxmMapVertexUsseMemory(mem, size, offset)) >= 0;
	if (!mapped) {
		sceKernelFreeMemBlock(uid);
		return NULL;
	}
	return mem;
}

static void* patcher_alloc(void* user, SceSize size) {
	(void)user;
	return malloc(size);
}

static void patcher_free(void* user, void* mem) {
	(void)user;
	free(mem);
}

static void display_callback(const void* data) {
	const EvDisplay* display = data;
	SceDisplayFrameBuf frame;
	memset(&frame, 0, sizeof frame);
	frame.size = sizeof frame;
	frame.base = display->address;
	frame.pitch = STRIDE;
	frame.pixelformat = SCE_DISPLAY_PIXELFORMAT_A8B8G8R8;
	frame.width = WIDTH;
	frame.height = HEIGHT;
	sceDisplaySetFrameBuf(&frame, SCE_DISPLAY_SETBUF_NEXTFRAME);
	sceDisplayWaitVblankStart();
}

static int create_programs(void) {
	const SceGxmProgram* vertex_gxp = (const SceGxmProgram*)ev_texture_v_gxp;
	const SceGxmProgram* fragment_gxp = (const SceGxmProgram*)ev_texture_f_gxp;
	if (sceGxmProgramCheck(vertex_gxp) < 0 || sceGxmProgramCheck(fragment_gxp) < 0) return 0;
	if (sceGxmShaderPatcherRegisterProgram(patcher, vertex_gxp, &vertex_id) < 0) return 0;
	if (sceGxmShaderPatcherRegisterProgram(patcher, fragment_gxp, &fragment_id) < 0) return 0;
	const SceGxmProgramParameter* position = sceGxmProgramFindParameterByName(vertex_gxp, "aPosition");
	const SceGxmProgramParameter* texcoord = sceGxmProgramFindParameterByName(vertex_gxp, "aTexcoord");
	const SceGxmProgramParameter* color = sceGxmProgramFindParameterByName(vertex_gxp, "aColor");
	wvp_param = sceGxmProgramFindParameterByName(vertex_gxp, "wvp");
	if (!position || !texcoord || !color || !wvp_param) return 0;
	SceGxmVertexAttribute attributes[3] = {
		{ 0, offsetof(EvVertex, x), SCE_GXM_ATTRIBUTE_FORMAT_F32, 2, sceGxmProgramParameterGetResourceIndex(position) },
		{ 0, offsetof(EvVertex, u), SCE_GXM_ATTRIBUTE_FORMAT_F32, 2, sceGxmProgramParameterGetResourceIndex(texcoord) },
		{ 0, offsetof(EvVertex, color), SCE_GXM_ATTRIBUTE_FORMAT_U8N, 4, sceGxmProgramParameterGetResourceIndex(color) },
	};
	SceGxmVertexStream stream = { sizeof(EvVertex), SCE_GXM_INDEX_SOURCE_INDEX_16BIT };
	if (sceGxmShaderPatcherCreateVertexProgram(patcher, vertex_id, attributes, 3, &stream, 1, &vertex_program) < 0) return 0;

	static const SceGxmBlendInfo blends[BLENDS] = {
		[BLEND_ALPHA] = { SCE_GXM_COLOR_MASK_ALL, SCE_GXM_BLEND_FUNC_ADD, SCE_GXM_BLEND_FUNC_ADD,
			SCE_GXM_BLEND_FACTOR_SRC_ALPHA, SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
			SCE_GXM_BLEND_FACTOR_SRC_ALPHA, SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA },
		[BLEND_ADDITIVE] = { SCE_GXM_COLOR_MASK_ALL, SCE_GXM_BLEND_FUNC_ADD, SCE_GXM_BLEND_FUNC_ADD,
			SCE_GXM_BLEND_FACTOR_SRC_ALPHA, SCE_GXM_BLEND_FACTOR_ONE,
			SCE_GXM_BLEND_FACTOR_SRC_ALPHA, SCE_GXM_BLEND_FACTOR_ONE },
		[BLEND_PREMULTIPLIED] = { SCE_GXM_COLOR_MASK_ALL, SCE_GXM_BLEND_FUNC_ADD, SCE_GXM_BLEND_FUNC_ADD,
			SCE_GXM_BLEND_FACTOR_ONE, SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA,
			SCE_GXM_BLEND_FACTOR_ONE, SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA },
		[BLEND_SUBTRACT] = { SCE_GXM_COLOR_MASK_ALL, SCE_GXM_BLEND_FUNC_REVERSE_SUBTRACT, SCE_GXM_BLEND_FUNC_REVERSE_SUBTRACT,
			SCE_GXM_BLEND_FACTOR_SRC_ALPHA, SCE_GXM_BLEND_FACTOR_ONE,
			SCE_GXM_BLEND_FACTOR_SRC_ALPHA, SCE_GXM_BLEND_FACTOR_ONE },
		[BLEND_NOCOLOR] = { SCE_GXM_COLOR_MASK_NONE, SCE_GXM_BLEND_FUNC_NONE, SCE_GXM_BLEND_FUNC_NONE,
			SCE_GXM_BLEND_FACTOR_ONE, SCE_GXM_BLEND_FACTOR_ZERO, SCE_GXM_BLEND_FACTOR_ONE, SCE_GXM_BLEND_FACTOR_ZERO },
	};
	for (int i = 0; i < BLENDS; i++) {
		const SceGxmBlendInfo* blend = i == BLEND_OPAQUE ? NULL : &blends[i];
		int result = sceGxmShaderPatcherCreateFragmentProgram(patcher, fragment_id, SCE_GXM_OUTPUT_REGISTER_FORMAT_UCHAR4,
			SCE_GXM_MULTISAMPLE_NONE, blend, vertex_gxp, &fragment_programs[i]);
		if (result < 0) return 0;
	}
	return 1;
}

int ev_init(void) {
	SceGxmInitializeParams init;
	memset(&init, 0, sizeof init);
	init.displayQueueMaxPendingCount = MAX_PENDING_SWAPS;
	init.displayQueueCallback = display_callback;
	init.displayQueueCallbackDataSize = sizeof(EvDisplay);
	init.parameterBufferSize = SCE_GXM_DEFAULT_PARAMETER_BUFFER_SIZE;
	if (sceGxmInitialize(&init) < 0) return 1;

	SceGxmContextParams params;
	memset(&params, 0, sizeof params);
	params.hostMem = malloc(SCE_GXM_MINIMUM_CONTEXT_HOST_MEM_SIZE);
	params.hostMemSize = SCE_GXM_MINIMUM_CONTEXT_HOST_MEM_SIZE;
	params.vdmRingBufferMem = gpu_alloc(SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE, SCE_GXM_DEFAULT_VDM_RING_BUFFER_SIZE, SCE_GXM_MEMORY_ATTRIB_READ);
	params.vdmRingBufferMemSize = SCE_GXM_DEFAULT_VDM_RING_BUFFER_SIZE;
	params.vertexRingBufferMem = gpu_alloc(SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE, SCE_GXM_DEFAULT_VERTEX_RING_BUFFER_SIZE, SCE_GXM_MEMORY_ATTRIB_READ);
	params.vertexRingBufferMemSize = SCE_GXM_DEFAULT_VERTEX_RING_BUFFER_SIZE;
	params.fragmentRingBufferMem = gpu_alloc(SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE, SCE_GXM_DEFAULT_FRAGMENT_RING_BUFFER_SIZE, SCE_GXM_MEMORY_ATTRIB_READ);
	params.fragmentRingBufferMemSize = SCE_GXM_DEFAULT_FRAGMENT_RING_BUFFER_SIZE;
	params.fragmentUsseRingBufferMem = usse_alloc(SCE_GXM_DEFAULT_FRAGMENT_USSE_RING_BUFFER_SIZE, &params.fragmentUsseRingBufferOffset, 1);
	params.fragmentUsseRingBufferMemSize = SCE_GXM_DEFAULT_FRAGMENT_USSE_RING_BUFFER_SIZE;
	if (!params.hostMem || !params.vdmRingBufferMem || !params.vertexRingBufferMem || !params.fragmentRingBufferMem || !params.fragmentUsseRingBufferMem) return 2;
	if (sceGxmCreateContext(&params, &ctx) < 0) return 2;

	SceGxmRenderTargetParams target_params;
	memset(&target_params, 0, sizeof target_params);
	target_params.width = WIDTH;
	target_params.height = HEIGHT;
	target_params.scenesPerFrame = 1;
	target_params.multisampleMode = SCE_GXM_MULTISAMPLE_NONE;
	target_params.driverMemBlock = -1;
	if (sceGxmCreateRenderTarget(&target_params, &target) < 0) return 3;

	for (int i = 0; i < BUFFERS; i++) {
		buffers[i] = gpu_alloc(SCE_KERNEL_MEMBLOCK_TYPE_USER_CDRAM_RW, 4 * STRIDE * HEIGHT, SCE_GXM_MEMORY_ATTRIB_RW);
		if (!buffers[i]) return 4;
		memset(buffers[i], 0, 4 * STRIDE * HEIGHT);
		if (sceGxmColorSurfaceInit(&surfaces[i], SCE_GXM_COLOR_FORMAT_A8B8G8R8, SCE_GXM_COLOR_SURFACE_LINEAR, SCE_GXM_COLOR_SURFACE_SCALE_NONE,
				SCE_GXM_OUTPUT_REGISTER_SIZE_32BIT, WIDTH, HEIGHT, STRIDE, buffers[i]) < 0)
			return 4;
		if (sceGxmSyncObjectCreate(&syncs[i]) < 0) return 4;
	}

	unsigned samples_x = ALIGN(WIDTH, SCE_GXM_TILE_SIZEX), samples_y = ALIGN(HEIGHT, SCE_GXM_TILE_SIZEY);
	void* depth = gpu_alloc(SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE, 4 * samples_x * samples_y, SCE_GXM_MEMORY_ATTRIB_RW);
	if (!depth) return 5;
	if (sceGxmDepthStencilSurfaceInit(&depth_stencil, SCE_GXM_DEPTH_STENCIL_FORMAT_S8D24, SCE_GXM_DEPTH_STENCIL_SURFACE_TILED, samples_x, depth, NULL) < 0)
		return 5;
	sceGxmDepthStencilSurfaceSetBackgroundStencil(&depth_stencil, 0);
	sceGxmDepthStencilSurfaceSetBackgroundDepth(&depth_stencil, 1.0f);

#ifdef EMBERVITA_RENDER3D
	const unsigned patcher_size = 64 * 1024, usse_size = 64 * 1024, fragment_usse_size = 512 * 1024;
#else
	const unsigned patcher_size = 64 * 1024, usse_size = 64 * 1024, fragment_usse_size = usse_size;
#endif
	SceGxmShaderPatcherParams patcher_params;
	memset(&patcher_params, 0, sizeof patcher_params);
	patcher_params.hostAllocCallback = patcher_alloc;
	patcher_params.hostFreeCallback = patcher_free;
	patcher_params.bufferMem = gpu_alloc(SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE, patcher_size, SCE_GXM_MEMORY_ATTRIB_READ);
	patcher_params.bufferMemSize = patcher_size;
	patcher_params.vertexUsseMem = usse_alloc(usse_size, &patcher_params.vertexUsseOffset, 0);
	patcher_params.vertexUsseMemSize = usse_size;
	patcher_params.fragmentUsseMem = usse_alloc(fragment_usse_size, &patcher_params.fragmentUsseOffset, 1);
	patcher_params.fragmentUsseMemSize = fragment_usse_size;
	if (!patcher_params.bufferMem || !patcher_params.vertexUsseMem || !patcher_params.fragmentUsseMem) return 6;
	if (sceGxmShaderPatcherCreate(&patcher_params, &patcher) < 0) return 6;
	if (!create_programs()) return 7;

	indices = gpu_alloc(SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE, MAX_QUADS * 6 * sizeof(uint16_t), SCE_GXM_MEMORY_ATTRIB_READ);
	vertex_pool = gpu_alloc(SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE, VERTEX_POOL, SCE_GXM_MEMORY_ATTRIB_READ);
	void* textures = gpu_alloc(SCE_KERNEL_MEMBLOCK_TYPE_USER_CDRAM_RW, TEXTURE_POOL, SCE_GXM_MEMORY_ATTRIB_READ);
	if (!indices || !vertex_pool || !textures) return 8;
	texture_pool = sceClibMspaceCreate(textures, TEXTURE_POOL);
	if (!texture_pool) return 8;
	for (uint16_t q = 0; q < MAX_QUADS; q++) {
		uint16_t v = q * 4, *out = indices + q * 6;
		out[0] = v, out[1] = v + 1, out[2] = v + 2, out[3] = v + 2, out[4] = v + 1, out[5] = v + 3;
	}

	sceCtrlSetSamplingMode(SCE_CTRL_MODE_ANALOG_WIDE);
	sceTouchSetSamplingState(SCE_TOUCH_PORT_FRONT, SCE_TOUCH_SAMPLING_STATE_START);
	back = 0;
	front = BUFFERS - 1;
	return 0;
}

void ev_exit(void) {
	sceGxmFinish(ctx);
	sceGxmDisplayQueueFinish();
}

void ev_debug(const char* text, size_t len) {
	sceClibPrintf("%.*s\n", (int)len, text);
}

int ev_title_id(char* out, unsigned size) {
	return sceAppMgrAppParamGetString(0, 12, out, size) >= 0;
}

void ev_memory(EvMemory* out) {
	struct mallinfo heap = mallinfo();
	out->heap_used = heap.uordblks;
	out->heap_reserved = heap.arena;
	out->heap_size = _newlib_heap_size_user;
	SceClibMspaceStats stats;
	memset(&stats, 0, sizeof stats);
	sceClibMspaceMallocStats(texture_pool, &stats);
	out->textures_used = stats.current_in_use;
	out->textures_peak = stats.peak_in_use;
	out->textures_size = TEXTURE_POOL;
	SceKernelFreeMemorySizeInfo free_memory = { sizeof free_memory, 0, 0, 0 };
	sceKernelGetFreeMemorySize(&free_memory);
	out->free_user = free_memory.size_user;
	out->free_cdram = free_memory.size_cdram;
}

#define STACK_PAINT 0xa5

static int stack_bounds(uint8_t** low, uint8_t** high) {
	SceKernelThreadInfo info;
	memset(&info, 0, sizeof info);
	info.size = sizeof info;
	if (sceKernelGetThreadInfo(0, &info) < 0) return 0;
	*low = info.stack;
	*high = *low + info.stackSize;
	return 1;
}

void ev_stack_paint(void) {
	uint8_t *low, *high, *here = __builtin_frame_address(0);
	if (stack_bounds(&low, &high) && here - low > 8192) memset(low, STACK_PAINT, here - 4096 - low);
}

void ev_stack(uint32_t* size, uint32_t* used) {
	uint8_t *low, *high, *p;
	*size = *used = 0;
	if (!stack_bounds(&low, &high)) return;
	for (p = low; p < high && *p == STACK_PAINT; p++) {}
	*size = high - low;
	*used = high - p;
}

void ev_input(EvInput* out) {
	SceCtrlData pad;
	memset(&pad, 0, sizeof pad);
	sceCtrlPeekBufferPositive(0, &pad, 1);
	out->buttons = pad.buttons;
	out->lx = pad.lx, out->ly = pad.ly, out->rx = pad.rx, out->ry = pad.ry;
	SceTouchData touch;
	memset(&touch, 0, sizeof touch);
	sceTouchPeek(SCE_TOUCH_PORT_FRONT, &touch, 1);
	out->touches = touch.reportNum < SCE_TOUCH_MAX_REPORT ? touch.reportNum : SCE_TOUCH_MAX_REPORT;
	for (unsigned i = 0; i < out->touches; i++) {
		out->ids[i] = touch.report[i].id;
		out->x[i] = touch.report[i].x;
		out->y[i] = touch.report[i].y;
	}
}

EvTexture* ev_texture_new(uint16_t width, uint16_t height, int format, int linear) {
	EvTexture* tex = malloc(sizeof *tex);
	if (!tex) return NULL;
	unsigned size = width * height * (format == FORMAT_RGBA8 ? 4 : format == FORMAT_A8 ? 1 : 8);
	tex->data = sceClibMspaceMemalign(texture_pool, SCE_GXM_TEXTURE_ALIGNMENT, size);
	if (!tex->data) {
		free(tex);
		return NULL;
	}
	tex->width = width;
	tex->height = height;
	tex->format = format;
	tex->linear = linear;
	return tex;
}

void ev_texture_free(EvTexture* tex) {
	sceClibMspaceFree(texture_pool, tex->data);
	free(tex);
}

static void texture_view(const EvTexture* tex, int read, int plane, SceGxmTexture* out) {
	const uint8_t* data = tex->data;
	SceGxmTextureFormat format;
	if (tex->format == FORMAT_RGBA8) {
		format = SCE_GXM_TEXTURE_FORMAT_U8U8U8U8_ABGR;
	} else if (tex->format == FORMAT_A8) {
		format = read == READ_COVERAGE_PREMULTIPLIED ? SCE_GXM_TEXTURE_FORMAT_U8_RRRR : SCE_GXM_TEXTURE_FORMAT_U8_R111;
	} else {
		format = SCE_GXM_TEXTURE_FORMAT_U8U8_GRRR;
		data += plane * tex->width * tex->height * 2;
	}
	sceGxmTextureInitLinear(out, data, format, tex->width, tex->height, 0);
	SceGxmTextureFilter filter = tex->linear ? SCE_GXM_TEXTURE_FILTER_LINEAR : SCE_GXM_TEXTURE_FILTER_POINT;
	sceGxmTextureSetMinFilter(out, filter);
	sceGxmTextureSetMagFilter(out, filter);
	sceGxmTextureSetUAddrMode(out, SCE_GXM_TEXTURE_ADDR_CLAMP);
	sceGxmTextureSetVAddrMode(out, SCE_GXM_TEXTURE_ADDR_CLAMP);
}

#ifdef EMBERVITA_DUMP
static uint32_t* reference;

void ev_reference(uint32_t* pixels) {
	reference = pixels;
}

static void reference_texel(const EvTexture* tex, int read, int plane, float u, float v, float out[4]) {
	int x = (int)(u * tex->width), y = (int)(v * tex->height);
	x = x < 0 ? 0 : x >= tex->width ? tex->width - 1 : x;
	y = y < 0 ? 0 : y >= tex->height ? tex->height - 1 : y;
	size_t i = (size_t)y * tex->width + x;
	const uint8_t* data = tex->data;
	if (tex->format == FORMAT_RGBA8) {
		for (int k = 0; k < 4; k++) out[k] = data[i * 4 + k] / 255.0f;
	} else if (tex->format == FORMAT_A8) {
		float c = data[i] / 255.0f;
		out[0] = out[1] = out[2] = read == READ_COVERAGE_PREMULTIPLIED ? c : 1.0f;
		out[3] = c;
	} else {
		const uint8_t* pair = data + ((size_t)plane * tex->width * tex->height + i) * 2;
		out[0] = out[1] = out[2] = pair[0] / 255.0f;
		out[3] = pair[1] / 255.0f;
	}
}

static void reference_blend(int blend, const float src[4], uint8_t* dst) {
	for (int k = 0; k < 3; k++) {
		float under = dst[k] / 255.0f, out;
		switch (blend) {
		case BLEND_ALPHA: out = src[k] * src[3] + under * (1.0f - src[3]); break;
		case BLEND_ADDITIVE: out = src[k] * src[3] + under; break;
		case BLEND_PREMULTIPLIED: out = src[k] + under * (1.0f - src[3]); break;
		case BLEND_SUBTRACT: out = under - src[k] * src[3]; break;
		default: out = src[k]; break;
		}
		dst[k] = (uint8_t)(fminf(fmaxf(out, 0.0f), 1.0f) * 255.0f + 0.5f);
	}
	dst[3] = 0xff;
}

static void reference_draw(const EvTexture* tex, int read, int plane, int blend, const float* wvp, const EvVertex* vertices, uint32_t quads) {
	int clip[4] = { 0, 0, WIDTH, HEIGHT };
	if (state.scissored)
		for (int k = 0; k < 4; k++) clip[k] = state.scissor[k];
	float hw = WIDTH * 0.5f, hh = HEIGHT * 0.5f;
	float cx = 0.5f * wvp[8] + wvp[12], cy = 0.5f * wvp[9] + wvp[13], cw = 0.5f * wvp[11] + wvp[15];
	const float m[9] = {
		hw * (wvp[0] + wvp[3]), hw * (wvp[4] + wvp[7]), hw * (cx + cw),
		hh * (wvp[3] - wvp[1]), hh * (wvp[7] - wvp[5]), hh * (cw - cy),
		wvp[3], wvp[7], cw,
	};
	const float inv[9] = {
		m[4] * m[8] - m[5] * m[7], m[2] * m[7] - m[1] * m[8], m[1] * m[5] - m[2] * m[4],
		m[5] * m[6] - m[3] * m[8], m[0] * m[8] - m[2] * m[6], m[2] * m[3] - m[0] * m[5],
		m[3] * m[7] - m[4] * m[6], m[1] * m[6] - m[0] * m[7], m[0] * m[4] - m[1] * m[3],
	};
	for (uint32_t q = 0; q < quads; q++) {
		const EvVertex* v = vertices + q * 4;
		float ax = v[1].x - v[0].x, ay = v[1].y - v[0].y, bx = v[2].x - v[0].x, by = v[2].y - v[0].y;
		float det = ax * by - ay * bx;
		if (fabsf(det) < 1e-6f) continue;
		float min_x = INFINITY, max_x = -INFINITY, min_y = INFINITY, max_y = -INFINITY;
		int behind = 0;
		for (int k = 0; k < 4; k++) {
			float w = m[6] * v[k].x + m[7] * v[k].y + m[8];
			behind |= w <= 0.0f;
			float sx = (m[0] * v[k].x + m[1] * v[k].y + m[2]) / w, sy = (m[3] * v[k].x + m[4] * v[k].y + m[5]) / w;
			min_x = fminf(min_x, sx), max_x = fmaxf(max_x, sx);
			min_y = fminf(min_y, sy), max_y = fmaxf(max_y, sy);
		}
		if (behind) continue;
		int x0 = (int)fmaxf(floorf(min_x), clip[0]), x1 = (int)fminf(ceilf(max_x), clip[2]);
		int y0 = (int)fmaxf(floorf(min_y), clip[1]), y1 = (int)fminf(ceilf(max_y), clip[3]);
		for (int y = y0; y < y1; y++) {
			for (int x = x0; x < x1; x++) {
				float sx = x + 0.5f, sy = y + 0.5f;
				float w = inv[6] * sx + inv[7] * sy + inv[8];
				if (w == 0.0f) continue;
				float dx = (inv[0] * sx + inv[1] * sy + inv[2]) / w - v[0].x, dy = (inv[3] * sx + inv[4] * sy + inv[5]) / w - v[0].y;
				float s = (dx * by - dy * bx) / det, t = (ax * dy - ay * dx) / det;
				if (s < 0.0f || s >= 1.0f || t < 0.0f || t >= 1.0f) continue;
				float weight[4] = { (1 - s) * (1 - t), s * (1 - t), (1 - s) * t, s * t };
				float u = 0, tv = 0, color[4] = { 0, 0, 0, 0 };
				for (int k = 0; k < 4; k++) {
					u += weight[k] * v[k].u;
					tv += weight[k] * v[k].v;
					for (int c = 0; c < 4; c++) color[c] += weight[k] * ((v[k].color >> (8 * c)) & 0xff) / 255.0f;
				}
				float texel[4];
				reference_texel(tex, read, plane, u, tv, texel);
				for (int c = 0; c < 4; c++) texel[c] *= color[c];
				reference_blend(blend, texel, (uint8_t*)&reference[y * STRIDE + x]);
			}
		}
	}
}

#endif

static int draw(const EvTexture* tex, int read, int plane, int blend, const float* wvp, const EvVertex* vertices, uint32_t quads) {
	size_t bytes = quads * 4 * sizeof *vertices;
	if (quads > MAX_QUADS || vertices_used + bytes > VERTEX_POOL) return 0;
	void* uniforms;
	if (sceGxmReserveVertexDefaultUniformBuffer(ctx, &uniforms) < 0) return 0;
#ifdef EMBERVITA_DUMP
	if (reference && blend != BLEND_NOCOLOR) reference_draw(tex, read, plane, blend, wvp, vertices, quads);
#else
	(void)blend;
#endif
	void* stream = vertex_pool + vertices_used;
	memcpy(stream, vertices, bytes);
	vertices_used += bytes;
	SceGxmTexture texture;
	texture_view(tex, read, plane, &texture);
	sceGxmSetFragmentTexture(ctx, 0, &texture);
	sceGxmSetUniformDataF(uniforms, wvp_param, 0, 16, wvp);
	sceGxmSetVertexStream(ctx, 0, stream);
	sceGxmDraw(ctx, SCE_GXM_PRIMITIVE_TRIANGLES, SCE_GXM_INDEX_FORMAT_U16, indices, quads * 6);
	return 1;
}

static int rect(const uint16_t r[4], uint32_t color, int blend) {
	EvVertex v[4] = {
		{ r[0], r[1], 0.0f, 0.0f, color }, { r[2], r[1], 1.0f, 0.0f, color },
		{ r[0], r[3], 0.0f, 1.0f, color }, { r[2], r[3], 1.0f, 1.0f, color },
	};
	sceGxmSetFragmentProgram(ctx, fragment_programs[blend]);
	int drawn = draw(state.white, READ_RGBA, 0, blend, ORTHO, v, 1);
	sceGxmSetFragmentProgram(ctx, fragment_programs[state.blend]);
	return drawn;
}

static void scissor(int on, const uint16_t r[4]) {
	state.clip_unwritten = 0;
	if (!on) {
		sceGxmSetFrontStencilFunc(ctx, SCE_GXM_STENCIL_FUNC_ALWAYS, SCE_GXM_STENCIL_OP_KEEP, SCE_GXM_STENCIL_OP_KEEP, SCE_GXM_STENCIL_OP_KEEP, 0xff, 0xff);
		return;
	}
	if (state.next_ref > 0xff) {
		static const uint16_t screen[4] = { 0, 0, WIDTH, HEIGHT };
		sceGxmSetFrontStencilRef(ctx, 0);
		sceGxmSetFrontStencilFunc(ctx, SCE_GXM_STENCIL_FUNC_ALWAYS, SCE_GXM_STENCIL_OP_REPLACE, SCE_GXM_STENCIL_OP_REPLACE, SCE_GXM_STENCIL_OP_REPLACE, 0xff, 0xff);
		if (!rect(screen, 0, BLEND_NOCOLOR)) {
			state.clip_unwritten = 1;
			return;
		}
		state.next_ref = 1;
	}
	state.stencil_ref = state.next_ref++;
	sceGxmSetFrontStencilRef(ctx, state.stencil_ref);
	sceGxmSetFrontStencilFunc(ctx, SCE_GXM_STENCIL_FUNC_ALWAYS, SCE_GXM_STENCIL_OP_REPLACE, SCE_GXM_STENCIL_OP_REPLACE, SCE_GXM_STENCIL_OP_REPLACE, 0xff, 0xff);
	state.clip_unwritten = !rect(r, 0, BLEND_NOCOLOR);
	sceGxmSetFrontStencilFunc(ctx, SCE_GXM_STENCIL_FUNC_EQUAL, SCE_GXM_STENCIL_OP_KEEP, SCE_GXM_STENCIL_OP_KEEP, SCE_GXM_STENCIL_OP_KEEP, 0xff, 0xff);
}

void ev_frame_begin(uint32_t clear, const EvTexture* white) {
	sceGxmFinish(ctx);
	vertices_used = 0;
	sceGxmBeginScene(ctx, 0, target, NULL, NULL, syncs[back], &surfaces[back], &depth_stencil);
	sceGxmSetViewport(ctx, WIDTH * 0.5f, WIDTH * 0.5f, HEIGHT * 0.5f, -HEIGHT * 0.5f, 0.5f, 0.5f);
	sceGxmSetCullMode(ctx, SCE_GXM_CULL_NONE);
	sceGxmSetFrontDepthFunc(ctx, SCE_GXM_DEPTH_FUNC_ALWAYS);
	sceGxmSetFrontDepthWriteEnable(ctx, SCE_GXM_DEPTH_WRITE_DISABLED);
	sceGxmSetVertexProgram(ctx, vertex_program);
	state.white = white;
	state.blend = BLEND_OPAQUE;
	state.scissored = 0;
	state.next_ref = 1;
	scissor(0, NULL);
	static const uint16_t screen[4] = { 0, 0, WIDTH, HEIGHT };
	sceGxmSetFragmentProgram(ctx, fragment_programs[BLEND_OPAQUE]);
	rect(screen, clear, BLEND_OPAQUE);
}

void ev_state(const EvState* s) {
	if (s->blend != state.blend) {
		state.blend = s->blend;
		sceGxmSetFragmentProgram(ctx, fragment_programs[s->blend]);
	}
	if (s->scissored != state.scissored || (s->scissored && memcmp(s->scissor, state.scissor, sizeof s->scissor) != 0)) {
		state.scissored = s->scissored;
		memcpy(state.scissor, s->scissor, sizeof s->scissor);
		scissor(s->scissored, s->scissor);
	}
	memcpy(state.wvp, s->wvp, sizeof s->wvp);
}

#ifdef EMBERVITA_RENDER3D
SceGxmContext* ev_gxm_context(void) {
	return ctx;
}

SceGxmShaderPatcher* ev_gxm_patcher(void) {
	return patcher;
}

void* ev_gpu_alloc(SceKernelMemBlockType type, unsigned size, SceGxmMemoryAttribFlags attribs) {
	return gpu_alloc(type, size, attribs);
}

void ev_quads_state(void) {
	sceGxmSetCullMode(ctx, SCE_GXM_CULL_NONE);
	sceGxmSetFrontDepthFunc(ctx, SCE_GXM_DEPTH_FUNC_ALWAYS);
	sceGxmSetFrontDepthWriteEnable(ctx, SCE_GXM_DEPTH_WRITE_DISABLED);
	sceGxmSetVertexProgram(ctx, vertex_program);
	sceGxmSetFragmentProgram(ctx, fragment_programs[state.blend]);
}
#endif

int ev_draw(const EvTexture* tex, int read, int plane, const EvVertex* vertices, uint32_t quads) {
	if (state.clip_unwritten) scissor(1, state.scissor);
	if (state.clip_unwritten) return 0;
	return draw(tex, read, plane, state.blend, state.wvp, vertices, quads);
}

void ev_frame_end(void) {
	sceGxmEndScene(ctx, NULL, NULL);
	sceGxmPadHeartbeat(&surfaces[back], syncs[back]);
	EvDisplay display = { buffers[back] };
	sceGxmDisplayQueueAddEntry(syncs[front], syncs[back], &display);
	front = back;
	back = (back + 1) % BUFFERS;
}

#ifdef EMBERVITA_DUMP
const uint32_t* ev_frame_pixels(void) {
	sceGxmFinish(ctx);
	return buffers[front];
}
#endif

int ev_audio_open(unsigned rate, unsigned frames) {
	int port = sceAudioOutOpenPort(SCE_AUDIO_OUT_PORT_TYPE_BGM, frames, rate, SCE_AUDIO_OUT_MODE_STEREO);
	if (port < 0) return port;
	int volume[2] = { SCE_AUDIO_VOLUME_0DB, SCE_AUDIO_VOLUME_0DB };
	sceAudioOutSetVolume(port, SCE_AUDIO_VOLUME_FLAG_L_CH | SCE_AUDIO_VOLUME_FLAG_R_CH, volume);
	return port;
}

int ev_audio_output(int port, const int16_t* samples) {
	return sceAudioOutOutput(port, samples);
}

void ev_audio_close(int port) {
	sceAudioOutReleasePort(port);
}

void ev_audio_thread_priority(void) {
	sceKernelChangeThreadPriority(SCE_KERNEL_THREAD_ID_SELF, sceKernelGetThreadCurrentPriority() - 10);
}
