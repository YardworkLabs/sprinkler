#include <3ds.h>
#include <citro2d.h>

#include <errno.h>
#include <fcntl.h>
#include <malloc.h>
#include <math.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/iosupport.h>
#include <sys/stat.h>
#include <unistd.h>

u32 __stacksize__ = 1024 * 1024;

_Static_assert(EMBER3DS_HEAP_MIB > 0 && EMBER3DS_LINEAR_MIB > 0, "EMBER3DS_HEAP_MIB and EMBER3DS_LINEAR_MIB are positive");
_Static_assert(EMBER3DS_HEAP_MIB + EMBER3DS_LINEAR_MIB < 178, "the heaps fit in the largest memory mode");

u32 __ctru_heap_size = (u32)EMBER3DS_HEAP_MIB << 20;
u32 __ctru_linear_heap_size = (u32)EMBER3DS_LINEAR_MIB << 20;

#ifdef EMBER3DS_APP_MIB
_Static_assert(EMBER3DS_HEAP_MIB + EMBER3DS_LINEAR_MIB < EMBER3DS_APP_MIB, "the heaps fit in the memory mode");

__attribute__((weak)) bool e3ds_app_memory_too_small(void) {
	return osGetMemRegionSize(MEMREGION_APPLICATION) < ((u32)EMBER3DS_APP_MIB << 20);
}

extern void __real___system_allocateHeaps(void);

void __wrap___system_allocateHeaps(void) {
	if (e3ds_app_memory_too_small()) {
		__ctru_heap_size = 4u << 20;
		__ctru_linear_heap_size = 2u << 20;
	}
	__real___system_allocateHeaps();
}

#if EMBER3DS_APP_MIB > 96
#define EMBER3DS_SYSTEM_HINT "a New 3DS"
#else
#define EMBER3DS_SYSTEM_HINT "more app memory"
#endif

static int stop_when_app_memory_too_small(void) {
	if (!e3ds_app_memory_too_small()) return 0;
	gfxInitDefault();
	consoleInit(GFX_TOP, NULL);
	printf("\n  This version needs " EMBER3DS_SYSTEM_HINT "\n  (the %dMB memory mode; this system gives it %luMB).\n"
	       "  Install the version for this system instead.\n\n  Press any button to exit.\n",
	       EMBER3DS_APP_MIB, (unsigned long)(osGetMemRegionSize(MEMREGION_APPLICATION) >> 20));
	bool launch_buttons_released = false;
	while (aptMainLoop()) {
		hidScanInput();
		if (!launch_buttons_released) {
			launch_buttons_released = hidKeysHeld() == 0;
		} else if (hidKeysDown()) {
			break;
		}
		gfxFlushBuffers();
		gfxSwapBuffers();
		gspWaitForVBlank();
	}
	gfxExit();
	return 1;
}
#endif

#define MAX_OBJECTS 4096

typedef struct {
	u32 held;
	s16 circle_x, circle_y;
	u16 touch_x, touch_y;
} E3dsInput;

typedef struct {
	u32 heap_used, heap_reserved, heap_size, linear_free, linear_size, vram_free, app_used, app_size;
} E3dsMemory;

typedef struct {
	float x, y, w, h, angle;
	float left, top, right, bottom;
	u32 colors[4];
} E3dsQuad;

enum { BLEND_ALPHA, BLEND_ADDITIVE, BLEND_OPAQUE, BLEND_PREMULTIPLIED };
enum { COMBINE_TINT, COMBINE_ADJUST, COMBINE_COVERAGE };
enum { AUDIO_NO_MEMORY = -1, AUDIO_NO_THREAD = -2 };

typedef struct {
	u8 blend, combine, saturation, scissored;
	u32 add, sub;
	u16 scissor[4];
	float view[4][4];
} E3dsState;

_Static_assert(sizeof(E3dsInput) == 12 && offsetof(E3dsInput, touch_y) == 10, "E3dsInput");
_Static_assert(sizeof(E3dsMemory) == 32, "E3dsMemory");
_Static_assert(sizeof(E3dsQuad) == 52 && offsetof(E3dsQuad, colors) == 36, "E3dsQuad");
_Static_assert(sizeof(E3dsState) == 84 && offsetof(E3dsState, scissor) == 12 && offsetof(E3dsState, view) == 20, "E3dsState");

static C3D_RenderTarget* top_target;
static C3D_RenderTarget* bottom_target;
static aptHookCookie apt_cookie;
static u8 resumed;
static u16 target_length = GSP_SCREEN_HEIGHT_TOP;

#define LOG_EARLY_SIZE 8192
#define LOG_BATCH_SIZE 8192
#define LOG_WRITER_STACK (16 * 1024)
#define LOG_WRITER_PRIORITY 0x3f

static LightLock log_lock;
static LightLock log_io;
static int log_fd = -1;
static bool log_open_tried;
static bool log_mid_line;
static char log_early[LOG_EARLY_SIZE];
static size_t log_early_len;
static char log_batches[2][LOG_BATCH_SIZE];
static unsigned log_filling;
static size_t log_batch_len;
static Thread log_writer;
static LightEvent log_wake;
static bool log_stop;

static void log_file_write(const char* text, size_t len) {
	if (log_fd >= 0) {
		if (write(log_fd, text, len) != (ssize_t)len) {
			close(log_fd);
			log_fd = -1;
		}
	} else if (!log_open_tried && log_early_len + len <= LOG_EARLY_SIZE) {
		memcpy(log_early + log_early_len, text, len);
		log_early_len += len;
	}
}

static void log_file_sync(void) {
	if (log_fd >= 0) {
		fsync(log_fd);
	}
}

static void log_drain(void) {
	if (log_batch_len > 0) {
		log_file_write(log_batches[log_filling], log_batch_len);
		log_batch_len = 0;
	}
}

static bool log_queue(const char* text, size_t len, bool line) {
	size_t lead = line && log_mid_line;
	if (!log_writer || log_batch_len + lead + len + line > LOG_BATCH_SIZE) {
		return false;
	}
	char* at = log_batches[log_filling] + log_batch_len;
	if (lead) {
		*at++ = '\n';
	}
	memcpy(at, text, len);
	at += len;
	if (line) {
		*at++ = '\n';
	}
	log_batch_len = (size_t)(at - log_batches[log_filling]);
	log_mid_line = !line && text[len - 1] != '\n';
	return true;
}

static void log_write_now(const char* text, size_t len, bool line) {
	log_drain();
	char joined[512];
	size_t extra = (line && log_mid_line) + line;
	if (len + extra <= sizeof joined) {
		size_t at = 0;
		if (line && log_mid_line) {
			joined[at++] = '\n';
		}
		memcpy(joined + at, text, len);
		at += len;
		if (line) {
			joined[at++] = '\n';
		}
		log_file_write(joined, at);
	} else {
		if (line && log_mid_line) {
			log_file_write("\n", 1);
		}
		log_file_write(text, len);
		if (line) {
			log_file_write("\n", 1);
		}
	}
	log_file_sync();
	log_mid_line = !line && text[len - 1] != '\n';
}

static void log_write(const char* text, size_t len, bool line, bool now) {
	if (len == 0) {
		return;
	}
	svcOutputDebugString(text, (s32)len);
	if (!now) {
		LightLock_Lock(&log_lock);
		bool queued = log_queue(text, len, line);
		LightLock_Unlock(&log_lock);
		if (queued) {
			LightEvent_Signal(&log_wake);
			return;
		}
	}
	LightLock_Lock(&log_io);
	LightLock_Lock(&log_lock);
	log_write_now(text, len, line);
	LightLock_Unlock(&log_lock);
	LightLock_Unlock(&log_io);
}

static void log_writer_main(void* unused) {
	(void)unused;
	while (!__atomic_load_n(&log_stop, __ATOMIC_ACQUIRE)) {
		LightEvent_Wait(&log_wake);
		LightLock_Lock(&log_io);
		LightLock_Lock(&log_lock);
		const char* batch = log_batches[log_filling];
		size_t len = log_batch_len;
		log_filling ^= 1;
		log_batch_len = 0;
		LightLock_Unlock(&log_lock);
		if (len > 0) {
			log_file_write(batch, len);
			log_file_sync();
		}
		LightLock_Unlock(&log_io);
	}
}

static ssize_t log_stderr_write(struct _reent* r, void* fd, const char* text, size_t len) {
	(void)r;
	(void)fd;
	log_write(text, len, false, true);
	return (ssize_t)len;
}

static const devoptab_t log_stderr_tab = {
	.name = "e3ds-stderr",
	.write_r = log_stderr_write,
};

void e3ds_log_init(void) {
	LightLock_Init(&log_lock);
	LightLock_Init(&log_io);
	LightEvent_Init(&log_wake, RESET_ONESHOT);
	devoptab_list[STD_ERR] = &log_stderr_tab;
	setvbuf(stderr, NULL, _IONBF, 0);
}

static bool log_path(char* out, size_t size, const char* dir, const char* name) {
	int len = snprintf(out, size, "%s/%s", dir, name);
	return len >= 0 && (size_t)len < size;
}

void e3ds_log_open(const char* dir) {
	char path[256], previous[256];
	struct stat existing;
	LightLock_Lock(&log_io);
	LightLock_Lock(&log_lock);
	if (log_fd < 0 && !log_open_tried) {
		log_open_tried = true;
		mkdir("sdmc:/3ds", 0777);
		mkdir(dir, 0777);
		if (log_path(path, sizeof path, dir, "log.txt") && log_path(previous, sizeof previous, dir, "log-previous.txt")) {
			if (stat(path, &existing) == 0) {
				unlink(previous);
				rename(path, previous);
			}
			log_fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0666);
			if (log_fd >= 0) {
				size_t early = log_early_len;
				log_early_len = 0;
				log_file_write(log_early, early);
				log_file_sync();
				log_writer = threadCreate(log_writer_main, NULL, LOG_WRITER_STACK, LOG_WRITER_PRIORITY, 0, false);
			}
		}
	}
	LightLock_Unlock(&log_lock);
	LightLock_Unlock(&log_io);
}

void e3ds_log_flush(void) {
	LightLock_Lock(&log_io);
	LightLock_Lock(&log_lock);
	log_drain();
	log_file_sync();
	LightLock_Unlock(&log_lock);
	LightLock_Unlock(&log_io);
}

static void log_close(void) {
	LightLock_Lock(&log_lock);
	Thread writer = log_writer;
	log_writer = NULL;
	LightLock_Unlock(&log_lock);
	if (writer) {
		__atomic_store_n(&log_stop, true, __ATOMIC_RELEASE);
		LightEvent_Signal(&log_wake);
		threadJoin(writer, U64_MAX);
		threadFree(writer);
	}
	LightLock_Lock(&log_io);
	LightLock_Lock(&log_lock);
	if (log_fd >= 0) {
		log_drain();
		if (log_mid_line) {
			log_file_write("\n", 1);
		}
		log_file_sync();
		if (log_fd >= 0) {
			close(log_fd);
			log_fd = -1;
		}
	}
	LightLock_Unlock(&log_lock);
	LightLock_Unlock(&log_io);
}

static C3D_RenderTarget* create_top_target(void) {
#ifdef EMBER3DS_RENDER3D
	C3D_RenderTarget* target = C3D_RenderTargetCreate(GSP_SCREEN_WIDTH, GSP_SCREEN_HEIGHT_TOP, GPU_RB_RGBA8, GPU_RB_DEPTH24_STENCIL8);
	if (target) {
		C3D_RenderTargetSetOutput(target, GFX_TOP, GFX_LEFT,
			GX_TRANSFER_FLIP_VERT(0) | GX_TRANSFER_OUT_TILED(0) | GX_TRANSFER_RAW_COPY(0) | GX_TRANSFER_IN_FORMAT(GX_TRANSFER_FMT_RGBA8) |
				GX_TRANSFER_OUT_FORMAT((GX_TRANSFER_FORMAT)gfxGetScreenFormat(GFX_TOP)) | GX_TRANSFER_SCALING(GX_TRANSFER_SCALE_NO));
	}
	return target;
#else
	return C2D_CreateScreenTarget(GFX_TOP, GFX_LEFT);
#endif
}

static void on_apt(APT_HookType hook, void* param) {
	(void)param;
	if (hook == APTHOOK_ONRESTORE || hook == APTHOOK_ONWAKEUP) {
		__atomic_store_n(&resumed, 1, __ATOMIC_RELEASE);
	}
}

int e3ds_take_resumed(void) {
	return __atomic_exchange_n(&resumed, 0, __ATOMIC_ACQ_REL);
}

int e3ds_init(void) {
	int step;
#ifdef EMBER3DS_APP_MIB
	if (stop_when_app_memory_too_small()) return 5;
#endif
	osSetSpeedupEnable(true);
	gfxInit(GSP_BGR8_OES, GSP_BGR8_OES, true);
	if (!C3D_Init(C3D_DEFAULT_CMDBUF_SIZE)) {
		step = 1;
		goto gfx;
	}
	if (!C2D_Init(MAX_OBJECTS)) {
		step = 2;
		goto c3d;
	}
	C2D_SetTintMode(C2D_TintMult);
	top_target = create_top_target();
	bottom_target = C2D_CreateScreenTarget(GFX_BOTTOM, GFX_LEFT);
	if (!top_target || !bottom_target) {
		step = 3;
		goto c2d;
	}
	C3D_FrameBegin(C3D_FRAME_SYNCDRAW);
	C2D_Prepare();
	C2D_TargetClear(bottom_target, 0xff000000);
	C2D_TargetClear(top_target, 0xff000000);
	C2D_SceneBegin(bottom_target);
	C2D_SceneBegin(top_target);
	C3D_FrameEnd(0);
	aptHook(&apt_cookie, on_apt, NULL);
	return R_SUCCEEDED(romfsInit()) ? 0 : 4;
c2d:
	C2D_Fini();
c3d:
	C3D_Fini();
gfx:
	gfxExit();
	return step;
}

void e3ds_exit(void) {
	aptUnhook(&apt_cookie);
	log_close();
	romfsExit();
	C2D_Fini();
	C3D_Fini();
	gfxExit();
}

int e3ds_main_loop(void) {
	return aptMainLoop();
}

void e3ds_debug(const char* text, size_t len) {
	log_write(text, len, true, false);
}

void e3ds_memory(E3dsMemory* out) {
	struct mallinfo heap = mallinfo();
	out->heap_used = heap.uordblks;
	out->heap_reserved = heap.arena;
	out->heap_size = __ctru_heap_size;
	out->linear_free = linearSpaceFree();
	out->linear_size = __ctru_linear_heap_size;
	out->vram_free = vramSpaceFree();
	out->app_used = osGetMemRegionUsed(MEMREGION_APPLICATION);
	out->app_size = osGetMemRegionSize(MEMREGION_APPLICATION);
}

void e3ds_input(E3dsInput* out) {
	hidScanInput();
	out->held = hidKeysHeld();
	circlePosition circle;
	hidCircleRead(&circle);
	out->circle_x = circle.dx;
	out->circle_y = circle.dy;
	touchPosition touch;
	hidTouchRead(&touch);
	out->touch_x = touch.px;
	out->touch_y = touch.py;
}

void e3ds_frame_begin(u32 top_clear, C3D_Tex* white) {
	static u32 refresh;
	C3D_FrameBegin(0);
	svcSleepThread(0);
	while (gspIsPresentPending(GSP_SCREEN_TOP) || gspIsPresentPending(GSP_SCREEN_BOTTOM) || C3D_FrameCounter(0) == refresh)
		gspWaitForAnyEvent();
	refresh = C3D_FrameCounter(0);
	C2D_Prepare();
	C2D_TargetClear(top_target, top_clear);
	C2D_SceneBegin(top_target);
	target_length = GSP_SCREEN_HEIGHT_TOP;
	Tex3DS_SubTexture sub = { 0, 0, 0.0f, 1.0f, 1.0f, 0.0f };
	C2D_DrawParams params = { { 0.0f, 0.0f, 0.0f, 0.0f }, { 0.0f, 0.0f }, 0.0f, 0.0f };
	C2D_DrawImage((C2D_Image){ white, &sub }, &params, NULL);
}

void e3ds_second_begin(u32 clear) {
	C2D_TargetClear(bottom_target, clear);
	C2D_SceneBegin(bottom_target);
	target_length = GSP_SCREEN_HEIGHT_BOTTOM;
}

void e3ds_frame_end(void) {
	C3D_FrameEnd(0);
}

C3D_Tex* e3ds_texture_new(u16 width, u16 height, int magnify, int minify, int format) {
	C3D_Tex* tex = malloc(sizeof *tex);
	if (!tex) return NULL;
	if (!C3D_TexInit(tex, width, height, (GPU_TEXCOLOR)format)) {
		free(tex);
		return NULL;
	}
	C3D_TexSetFilter(tex, magnify ? GPU_LINEAR : GPU_NEAREST, minify ? GPU_LINEAR : GPU_NEAREST);
	C3D_TexSetWrap(tex, GPU_CLAMP_TO_EDGE, GPU_CLAMP_TO_EDGE);
	return tex;
}

void* e3ds_texture_data(C3D_Tex* tex) {
	return tex->data;
}

void e3ds_texture_flush(C3D_Tex* tex) {
	C3D_TexFlush(tex);
}

void e3ds_texture_free(C3D_Tex* tex) {
	C3D_TexDelete(tex);
	free(tex);
}

int e3ds_draw(C3D_Tex* tex, const E3dsQuad* q) {
	Tex3DS_SubTexture sub = { 0, 0, q->left, q->top, q->right, q->bottom };
	C2D_Image image = { tex, &sub };
	C2D_DrawParams params = { { q->x, q->y, q->w, q->h }, { fabsf(q->w) * 0.5f, fabsf(q->h) * 0.5f }, 0.0f, q->angle };
	C2D_ImageTint tint;
	for (int i = 0; i < 4; i++) tint.corners[i] = (C2D_Tint){ q->colors[i], 1.0f };
	return C2D_DrawImage(image, &params, &tint);
}

static void combine(const E3dsState* s) {
	C3D_TexEnv* env = C3D_GetTexEnv(0);
	C3D_TexEnvInit(env);
	if (s->combine == COMBINE_COVERAGE) {
		if (s->blend == BLEND_PREMULTIPLIED) {
			C3D_TexEnvSrc(env, C3D_RGB, GPU_PRIMARY_COLOR, GPU_TEXTURE0, 0);
			C3D_TexEnvOpRgb(env, GPU_TEVOP_RGB_SRC_COLOR, GPU_TEVOP_RGB_SRC_ALPHA, GPU_TEVOP_RGB_SRC_COLOR);
			C3D_TexEnvFunc(env, C3D_RGB, GPU_MODULATE);
		} else {
			C3D_TexEnvSrc(env, C3D_RGB, GPU_PRIMARY_COLOR, 0, 0);
		}
		C3D_TexEnvSrc(env, C3D_Alpha, GPU_TEXTURE0, GPU_PRIMARY_COLOR, 0);
		C3D_TexEnvFunc(env, C3D_Alpha, GPU_MODULATE);
	} else {
		C3D_TexEnvSrc(env, C3D_Both, GPU_TEXTURE0, GPU_PRIMARY_COLOR, 0);
		C3D_TexEnvFunc(env, C3D_Both, GPU_MODULATE);
	}
	for (int i = 1; i < 6; i++) C3D_TexEnvInit(C3D_GetTexEnv(i));
	C3D_TexEnvBufUpdate(C3D_Both, 0);
	if (s->combine != COMBINE_ADJUST) return;

	C3D_TexEnvBufUpdate(C3D_RGB, BIT(0));
	env = C3D_GetTexEnv(1);
	C3D_TexEnvSrc(env, C3D_RGB, GPU_PREVIOUS, GPU_CONSTANT, GPU_CONSTANT);
	C3D_TexEnvFunc(env, C3D_RGB, GPU_MULTIPLY_ADD);
	C3D_TexEnvColor(env, 0x808080);
	env = C3D_GetTexEnv(2);
	C3D_TexEnvSrc(env, C3D_RGB, GPU_PREVIOUS, GPU_CONSTANT, 0);
	C3D_TexEnvFunc(env, C3D_RGB, GPU_DOT3_RGB);
	C3D_TexEnvColor(env, 0x89db9b);
	env = C3D_GetTexEnv(3);
	C3D_TexEnvSrc(env, C3D_RGB, GPU_PREVIOUS_BUFFER, GPU_PREVIOUS, GPU_CONSTANT);
	C3D_TexEnvOpRgb(env, GPU_TEVOP_RGB_SRC_COLOR, GPU_TEVOP_RGB_SRC_COLOR, GPU_TEVOP_RGB_SRC_ALPHA);
	C3D_TexEnvFunc(env, C3D_RGB, GPU_INTERPOLATE);
	C3D_TexEnvColor(env, (u32)s->saturation << 24);
	env = C3D_GetTexEnv(4);
	C3D_TexEnvSrc(env, C3D_RGB, GPU_CONSTANT, GPU_PREVIOUS, GPU_PREVIOUS);
	C3D_TexEnvOpRgb(env, GPU_TEVOP_RGB_SRC_COLOR, GPU_TEVOP_RGB_SRC_ALPHA, GPU_TEVOP_RGB_ONE_MINUS_SRC_COLOR);
	C3D_TexEnvFunc(env, C3D_RGB, GPU_MULTIPLY_ADD);
	C3D_TexEnvColor(env, s->sub);
	env = C3D_GetTexEnv(5);
	C3D_TexEnvSrc(env, C3D_RGB, GPU_CONSTANT, GPU_PREVIOUS, GPU_PREVIOUS);
	C3D_TexEnvOpRgb(env, GPU_TEVOP_RGB_SRC_COLOR, GPU_TEVOP_RGB_SRC_ALPHA, GPU_TEVOP_RGB_ONE_MINUS_SRC_COLOR);
	C3D_TexEnvFunc(env, C3D_RGB, GPU_MULTIPLY_ADD);
	C3D_TexEnvColor(env, s->add);
}

void e3ds_state(const E3dsState* s) {
	C2D_Flush();
	static const GPU_BLENDFACTOR factors[][2] = {
		[BLEND_ALPHA] = { GPU_SRC_ALPHA, GPU_ONE_MINUS_SRC_ALPHA },
		[BLEND_ADDITIVE] = { GPU_SRC_ALPHA, GPU_ONE },
		[BLEND_OPAQUE] = { GPU_ONE, GPU_ZERO },
		[BLEND_PREMULTIPLIED] = { GPU_ONE, GPU_ONE_MINUS_SRC_ALPHA },
	};
	const GPU_BLENDFACTOR* f = factors[s->blend];
	C3D_AlphaBlend(GPU_BLEND_ADD, GPU_BLEND_ADD, f[0], f[1], f[0], f[1]);
	combine(s);
	const u16* r = s->scissor;
	if (s->scissored) {
		C3D_SetScissor(GPU_SCISSOR_NORMAL, GSP_SCREEN_WIDTH - r[3], target_length - r[2], GSP_SCREEN_WIDTH - r[1], target_length - r[0]);
	} else {
		C3D_SetScissor(GPU_SCISSOR_DISABLE, 0, 0, 0, 0);
	}
	C3D_Mtx view;
	for (int i = 0; i < 4; i++) view.r[i] = FVec4_New(s->view[i][0], s->view[i][1], s->view[i][2], s->view[i][3]);
	C2D_ViewRestore(&view);
}

#define AUDIO_BUFFERS 3
#define AUDIO_FRAMES 512
#define AUDIO_STACK (128 * 1024)

typedef void (*E3dsAudioFill)(void* ctx, s16* out, u32 frames);

static struct {
	Thread thread;
	LightEvent wake;
	ndspWaveBuf bufs[AUDIO_BUFFERS];
	s16* data;
	E3dsAudioFill fill;
	void* ctx;
	int stop;
	u32 queued, underruns;
} audio;

static void audio_frame(void* unused) {
	(void)unused;
	LightEvent_Signal(&audio.wake);
}

static bool audio_buffer_done(const ndspWaveBuf* buf) {
	u8 status = __atomic_load_n(&buf->status, __ATOMIC_ACQUIRE);
	return status == NDSP_WBUF_FREE || status == NDSP_WBUF_DONE;
}

static void audio_main(void* unused) {
	(void)unused;
	unsigned next = 0;
	while (!__atomic_load_n(&audio.stop, __ATOMIC_ACQUIRE)) {
		ndspWaveBuf* buf = &audio.bufs[next];
		if (!audio_buffer_done(buf)) {
			LightEvent_Wait(&audio.wake);
			continue;
		}
		bool starved = audio.queued >= AUDIO_BUFFERS;
		for (unsigned i = 0; i < AUDIO_BUFFERS; i++) starved &= audio_buffer_done(&audio.bufs[i]);
		audio.fill(audio.ctx, buf->data_pcm16, AUDIO_FRAMES);
		DSP_FlushDataCache(buf->data_pcm16, AUDIO_FRAMES * 2 * sizeof(s16));
		ndspChnWaveBufAdd(0, buf);
		__atomic_store_n(&audio.queued, audio.queued + 1, __ATOMIC_RELAXED);
		if (starved) __atomic_store_n(&audio.underruns, audio.underruns + 1, __ATOMIC_RELAXED);
		next = (next + 1) % AUDIO_BUFFERS;
	}
}

int e3ds_audio_start(u32 rate, E3dsAudioFill fill, void* ctx) {
	Result result = ndspInit();
	if (R_FAILED(result)) return result;
	audio.data = linearAlloc(AUDIO_BUFFERS * AUDIO_FRAMES * 2 * sizeof(s16));
	if (!audio.data) {
		ndspExit();
		return AUDIO_NO_MEMORY;
	}
	audio.fill = fill;
	audio.ctx = ctx;
	audio.stop = 0;
	audio.queued = audio.underruns = 0;
	ndspSetOutputMode(NDSP_OUTPUT_STEREO);
	ndspChnReset(0);
	ndspChnSetFormat(0, NDSP_FORMAT_STEREO_PCM16);
	ndspChnSetRate(0, (float)rate);
	float mix[12] = { 1.0f, 1.0f };
	ndspChnSetMix(0, mix);
	memset(audio.bufs, 0, sizeof audio.bufs);
	for (unsigned i = 0; i < AUDIO_BUFFERS; i++) {
		audio.bufs[i].data_pcm16 = audio.data + i * AUDIO_FRAMES * 2;
		audio.bufs[i].nsamples = AUDIO_FRAMES;
	}
	LightEvent_Init(&audio.wake, RESET_ONESHOT);
	ndspSetCallback(audio_frame, NULL);
	s32 priority = 0x30;
	svcGetThreadPriority(&priority, CUR_THREAD_HANDLE);
	audio.thread = threadCreate(audio_main, NULL, AUDIO_STACK, priority > 0x18 ? priority - 1 : 0x18, 0, false);
	if (!audio.thread) {
		ndspSetCallback(NULL, NULL);
		ndspExit();
		linearFree(audio.data);
		return AUDIO_NO_THREAD;
	}
	return 0;
}

void e3ds_audio_stop(void) {
	__atomic_store_n(&audio.stop, 1, __ATOMIC_RELEASE);
	LightEvent_Signal(&audio.wake);
	threadJoin(audio.thread, U64_MAX);
	threadFree(audio.thread);
	ndspSetCallback(NULL, NULL);
	ndspChnWaveBufClear(0);
	ndspExit();
	linearFree(audio.data);
}

void e3ds_audio_stats(u32* queued, u32* underruns) {
	*queued = __atomic_load_n(&audio.queued, __ATOMIC_RELAXED);
	*underruns = __atomic_load_n(&audio.underruns, __ATOMIC_RELAXED);
}
