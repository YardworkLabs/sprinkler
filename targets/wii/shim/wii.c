#include <aesndlib.h>
#include <gccore.h>
#include <malloc.h>
#include <ogc/machine/processor.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#ifdef HW_RVL
#include <wiiuse/wpad.h>
#endif

#include "wii.h"

#define MAIN_STACK_SIZE (EWII_STACK_KB * 1024)
static u8 main_stack[MAIN_STACK_SIZE] __attribute__((aligned(64)));
void* __ppc_main_sp = main_stack + MAIN_STACK_SIZE - 64;
u32 _nativeaot_main_stack_size = MAIN_STACK_SIZE - 64;
u32 _nativeaot_memory_size = EWII_RUNTIME_KB * 1024;
static u32 runtime_placed;

#define FIFO_SIZE (EWII_FIFO_KB * 1024)

#ifdef HW_RVL
#define XFBS 2
#else
#define XFBS 1
#endif

enum { FORMAT_RGBA8, FORMAT_I8 };
enum { READ_RGBA, READ_COVERAGE, READ_COVERAGE_PREMULTIPLIED, READ_CHANNEL };
enum { BLEND_ALPHA, BLEND_ADDITIVE, BLEND_OPAQUE, BLEND_PREMULTIPLIED, BLEND_SUBTRACT };
enum { EXIT_NONE, EXIT_RESET, EXIT_POWER };

typedef struct {
	u32 width, height, refresh_hz;
} EwiiVideo;

typedef struct {
	float x, y;
	u32 color;
	float u, v;
} EwiiVertex;

typedef struct {
	u8 blend, scissored;
	u16 scissor[4];
	float matrix[16];
} EwiiState;

enum { PAD_NONE, PAD_WII_REMOTE, PAD_GAMECUBE };
typedef struct {
	u8 kind;
	u8 expansion;
	u8 ir_valid;
	u32 buttons;
	float sticks[4];
	float triggers[2];
	float ir[2];
} EwiiPad;

typedef struct {
	u32 heap_used, heap_reserved;
	u32 mem1_free, mem2_free;
	u32 stack_size;
	u32 runtime_size;
} EwiiMemory;

#include <stddef.h>

_Static_assert(sizeof(EwiiVideo) == 12, "EwiiVideo");
_Static_assert(sizeof(EwiiVertex) == 20 && offsetof(EwiiVertex, color) == 8, "EwiiVertex");
_Static_assert(sizeof(EwiiState) == 76 && offsetof(EwiiState, scissor) == 2 && offsetof(EwiiState, matrix) == 12, "EwiiState");
_Static_assert(sizeof(EwiiPad) == 40 && offsetof(EwiiPad, buttons) == 4 && offsetof(EwiiPad, ir) == 32, "EwiiPad");
_Static_assert(sizeof(EwiiMemory) == 24, "EwiiMemory");
_Static_assert(offsetof(EwiiTexture, data) == 0 && offsetof(EwiiTexture, size) == 4, "EwiiTexture");

static volatile int exit_requested;
static GXRModeObj* mode;
static void* xfb[XFBS];
#if XFBS == 2
static int fb;
#endif
static struct {
	u8 blend, empty, dirty;
	int tev;
	const EwiiTexture* tex;
} state;

static void on_reset(u32 irq, void* ctx) {
	(void)irq;
	(void)ctx;
	exit_requested = EXIT_RESET;
}

#ifdef HW_RVL
static void on_power(void) {
	exit_requested = EXIT_POWER;
}

static void on_remote_power(s32 chan) {
	(void)chan;
	exit_requested = EXIT_POWER;
}
#endif

#ifdef HW_RVL
static uintptr_t mem2_heap_start;

static bool heap_in_mem2(void) {
	return (u8*)sbrk(0) > (u8*)SYS_GetArena1Hi();
}

static void note_mem2_heap_start(void) {
	u32 level;
	_CPU_ISR_Disable(level);
	if (!heap_in_mem2()) mem2_heap_start = (uintptr_t)SYS_GetArena2Lo();
	_CPU_ISR_Restore(level);
}

static u32 mem2_heap_gap(void) {
	note_mem2_heap_start();
	uintptr_t arena1_lo = (uintptr_t)SYS_GetArena1Lo();
	if (!heap_in_mem2() || mem2_heap_start == 0 || mem2_heap_start < arena1_lo) return 0;
	return (u32)(mem2_heap_start - arena1_lo);
}

static bool wpad_started;
#endif

static void audio_shutdown(void);

void __init(void);

void ewii_init(void) {
#ifdef HW_RVL
	note_mem2_heap_start();
#endif
	__init();
	SYS_STDIO_Report(true);
	SYS_SetResetCallback(on_reset);
#ifdef HW_RVL
	SYS_SetPowerCallback(on_power);
#endif
}

#define REPORT_MAX 4096

void ewii_report(const char* text, size_t len) {
	if (!text) return;
	SYS_Report("%.*s\n", (int)(len < REPORT_MAX ? len : REPORT_MAX), text);
}

int ewii_exit_requested(void) {
	return exit_requested;
}

void ewii_exit(void) {
	audio_shutdown();
#ifdef HW_RVL
	if (wpad_started) {
		WPAD_Shutdown();
		wpad_started = false;
	}
#endif
	if (mode) {
		VIDEO_SetBlack(true);
		VIDEO_Flush();
		VIDEO_WaitVSync();
	}
#ifdef HW_RVL
	if (exit_requested == EXIT_POWER) SYS_ResetSystem(SYS_POWEROFF, 0, 0);
#endif
	exit(0);
}

static void set_blend(int blend) {
	switch (blend) {
	case BLEND_OPAQUE: GX_SetBlendMode(GX_BM_NONE, GX_BL_ONE, GX_BL_ZERO, GX_LO_CLEAR); break;
	case BLEND_ALPHA: GX_SetBlendMode(GX_BM_BLEND, GX_BL_SRCALPHA, GX_BL_INVSRCALPHA, GX_LO_CLEAR); break;
	case BLEND_ADDITIVE: GX_SetBlendMode(GX_BM_BLEND, GX_BL_SRCALPHA, GX_BL_ONE, GX_LO_CLEAR); break;
	case BLEND_PREMULTIPLIED: GX_SetBlendMode(GX_BM_BLEND, GX_BL_ONE, GX_BL_INVSRCALPHA, GX_LO_CLEAR); break;
	case BLEND_SUBTRACT: GX_SetBlendMode(GX_BM_SUBTRACT, GX_BL_ONE, GX_BL_ONE, GX_LO_CLEAR); break;
	}
}

static void setup_2d(void) {
	GX_SetCullMode(GX_CULL_NONE);
	GX_SetZMode(GX_FALSE, GX_ALWAYS, GX_FALSE);
	GX_SetColorUpdate(GX_TRUE);
	GX_SetAlphaUpdate(GX_FALSE);
	GX_SetClipMode(GX_CLIP_ENABLE);

	GX_ClearVtxDesc();
	GX_SetVtxDesc(GX_VA_POS, GX_DIRECT);
	GX_SetVtxDesc(GX_VA_CLR0, GX_DIRECT);
	GX_SetVtxDesc(GX_VA_TEX0, GX_DIRECT);
	GX_SetVtxAttrFmt(GX_VTXFMT0, GX_VA_POS, GX_POS_XY, GX_F32, 0);
	GX_SetVtxAttrFmt(GX_VTXFMT0, GX_VA_CLR0, GX_CLR_RGBA, GX_RGBA8, 0);
	GX_SetVtxAttrFmt(GX_VTXFMT0, GX_VA_TEX0, GX_TEX_ST, GX_F32, 0);
	GX_SetNumChans(1);
	GX_SetChanCtrl(GX_COLOR0A0, GX_DISABLE, GX_SRC_REG, GX_SRC_VTX, GX_LIGHTNULL, GX_DF_NONE, GX_AF_NONE);
	GX_SetTexCoordGen(GX_TEXCOORD0, GX_TG_MTX2x4, GX_TG_TEX0, GX_IDENTITY);
	GX_SetCurrentMtx(GX_PNMTX0);
	Mtx44 projection;
	memset(projection, 0, sizeof projection);
	projection[0][0] = projection[1][1] = 1.0f;
	projection[2][2] = 0.5f;
	projection[3][2] = -1.0f;
	GX_LoadProjectionMtx(projection, GX_PERSPECTIVE);
}

#ifdef EWII_RENDER3D
void ewii_resume_2d(void) {
	setup_2d();
	state.blend = 0xff;
	state.tev = -1;
	state.tex = NULL;
}

void ewii_textures_sync(void) {
	if (state.dirty) {
		GX_InvalidateTexAll();
		state.dirty = 0;
	}
}
#endif

int ewii_start(EwiiVideo* out) {
	VIDEO_Init();
	PAD_Init();
	mode = VIDEO_GetPreferredMode(NULL);
	for (int i = 0; i < XFBS; i++) {
		void* framebuffer = SYS_AllocateFramebuffer(mode);
		if (!framebuffer) return 1;
		xfb[i] = MEM_K0_TO_K1(framebuffer);
		VIDEO_ClearFrameBuffer(mode, xfb[i], COLOR_BLACK);
	}
	VIDEO_Configure(mode);
	VIDEO_SetNextFramebuffer(xfb[0]);
	VIDEO_SetBlack(false);
	VIDEO_Flush();
	VIDEO_WaitVSync();
	if (mode->viTVMode & VI_NON_INTERLACE) VIDEO_WaitVSync();
#if XFBS == 2
	fb = 1;
#endif

	void* fifo = memalign(32, FIFO_SIZE);
	if (!fifo) return 2;
	memset(fifo, 0, FIFO_SIZE);
	GX_Init(fifo, FIFO_SIZE);
	GX_SetViewport(0, 0, mode->fbWidth, mode->efbHeight, 0, 1);
	GX_SetScissor(0, 0, mode->fbWidth, mode->efbHeight);
	u32 xfb_height = GX_SetDispCopyYScale(GX_GetYScaleFactor(mode->efbHeight, mode->xfbHeight));
	GX_SetDispCopySrc(0, 0, mode->fbWidth, mode->efbHeight);
	GX_SetDispCopyDst(mode->fbWidth, xfb_height);
	GX_SetCopyFilter(mode->aa, mode->sample_pattern, GX_TRUE, mode->vfilter);
	GX_SetFieldMode(mode->field_rendering, mode->viHeight == 2 * mode->xfbHeight ? GX_ENABLE : GX_DISABLE);
	GX_SetPixelFmt(mode->aa ? GX_PF_RGB565_Z16 : GX_PF_RGB8_Z24, GX_ZC_LINEAR);
	GX_SetDispCopyGamma(GX_GM_1_0);
	setup_2d();

#ifdef HW_RVL
	WPAD_Init();
	WPAD_SetDataFormat(WPAD_CHAN_ALL, WPAD_FMT_BTNS_ACC_IR);
	WPAD_SetVRes(WPAD_CHAN_ALL, mode->fbWidth, mode->efbHeight);
	WPAD_SetPowerButtonCallback(on_remote_power);
	wpad_started = true;
#endif
	out->width = mode->fbWidth;
	out->height = mode->efbHeight;
	out->refresh_hz = VIDEO_GetCurrentTvMode() == VI_PAL ? 50 : 60;
	return 0;
}

#define TEXTURE_MIN_SIDE 8
#define TEXTURE_MAX_SIDE 1024

static bool texture_side_ok(u32 side) {
	return side >= TEXTURE_MIN_SIDE && side <= TEXTURE_MAX_SIDE && (side & (side - 1)) == 0;
}

EwiiTexture* ewii_texture_new(u16 width, u16 height, int format, int linear) {
	if (!texture_side_ok(width) || !texture_side_ok(height)) return NULL;
	if (format != FORMAT_I8 && format != FORMAT_RGBA8) return NULL;
	EwiiTexture* tex = malloc(sizeof *tex);
	if (!tex) return NULL;
	tex->size = (u32)width * height * (format == FORMAT_I8 ? 1 : 4);
	tex->data = memalign(32, tex->size);
	if (!tex->data) {
		free(tex);
		return NULL;
	}
	GX_InitTexObj(&tex->obj, tex->data, width, height, format == FORMAT_I8 ? GX_TF_I8 : GX_TF_RGBA8, GX_CLAMP, GX_CLAMP, GX_FALSE);
	GX_InitTexObjFilterMode(&tex->obj, linear ? GX_LINEAR : GX_NEAR, linear ? GX_LINEAR : GX_NEAR);
	return tex;
}

void ewii_texture_free(EwiiTexture* tex) {
	if (!tex) return;
	if (state.tex == tex) state.tex = NULL;
	free(tex->data);
	free(tex);
}

void ewii_texture_written(const EwiiTexture* tex) {
	if (!tex) return;
	DCFlushRange(tex->data, tex->size);
	state.dirty = 1;
}

void ewii_frame_begin(void) {
	state.blend = 0xff;
	state.empty = 0;
	state.dirty = 1;
	state.tev = -1;
	state.tex = NULL;
	GX_SetScissor(0, 0, mode->fbWidth, mode->efbHeight);
}

void ewii_state(const EwiiState* s) {
	if (!s) return;
	if (s->blend != state.blend) {
		state.blend = s->blend;
		set_blend(s->blend);
	}
	if (!s->scissored) {
		GX_SetScissor(0, 0, mode->fbWidth, mode->efbHeight);
		state.empty = 0;
	} else {
		int x0 = s->scissor[0], y0 = s->scissor[1];
		int x1 = s->scissor[2] < mode->fbWidth ? s->scissor[2] : mode->fbWidth;
		int y1 = s->scissor[3] < mode->efbHeight ? s->scissor[3] : mode->efbHeight;
		state.empty = x1 <= x0 || y1 <= y0;
		if (!state.empty) GX_SetScissor(x0, y0, x1 - x0, y1 - y0);
	}
	const float* m = s->matrix;
	Mtx position = {
		{m[0], m[4], 0.0f, m[12]},
		{m[1], m[5], 0.0f, m[13]},
		{-m[3], -m[7], 0.0f, -m[15]},
	};
	GX_LoadPosMtxImm(position, GX_PNMTX0);
}

static void set_tev(const EwiiTexture* tex, int read, int plane) {
	int subtract = state.blend == BLEND_SUBTRACT;
	int key = !tex ? subtract : 2 | subtract | read << 2 | plane << 4;
	if (key == state.tev) return;
	state.tev = key;
	GX_SetNumTevStages(subtract ? 2 : 1);
	if (!tex) {
		GX_SetNumTexGens(0);
		GX_SetTevOrder(GX_TEVSTAGE0, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLOR0A0);
		GX_SetTevOp(GX_TEVSTAGE0, GX_PASSCLR);
	} else {
		GX_SetNumTexGens(1);
		GX_SetTevOrder(GX_TEVSTAGE0, GX_TEXCOORD0, GX_TEXMAP0, GX_COLOR0A0);
		if (read == READ_COVERAGE) {
			GX_SetTevColorIn(GX_TEVSTAGE0, GX_CC_ZERO, GX_CC_ZERO, GX_CC_ZERO, GX_CC_RASC);
			GX_SetTevAlphaIn(GX_TEVSTAGE0, GX_CA_ZERO, GX_CA_TEXA, GX_CA_RASA, GX_CA_ZERO);
			GX_SetTevColorOp(GX_TEVSTAGE0, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
			GX_SetTevAlphaOp(GX_TEVSTAGE0, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
		} else {
			GX_SetTevOp(GX_TEVSTAGE0, GX_MODULATE);
		}
		if (read == READ_CHANNEL) {
			GX_SetTevSwapModeTable(GX_TEV_SWAP1, plane, plane, plane, GX_CH_ALPHA);
			GX_SetTevSwapMode(GX_TEVSTAGE0, GX_TEV_SWAP0, GX_TEV_SWAP1);
		} else {
			GX_SetTevSwapMode(GX_TEVSTAGE0, GX_TEV_SWAP0, GX_TEV_SWAP0);
		}
	}
	if (subtract) {
		GX_SetTevOrder(GX_TEVSTAGE1, GX_TEXCOORDNULL, GX_TEXMAP_NULL, GX_COLORNULL);
		GX_SetTevColorIn(GX_TEVSTAGE1, GX_CC_ZERO, GX_CC_CPREV, GX_CC_APREV, GX_CC_ZERO);
		GX_SetTevAlphaIn(GX_TEVSTAGE1, GX_CA_ZERO, GX_CA_ZERO, GX_CA_ZERO, GX_CA_APREV);
		GX_SetTevColorOp(GX_TEVSTAGE1, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
		GX_SetTevAlphaOp(GX_TEVSTAGE1, GX_TEV_ADD, GX_TB_ZERO, GX_CS_SCALE_1, GX_TRUE, GX_TEVPREV);
	}
}

#define DRAW_MAX_QUADS 16383

void ewii_draw(const EwiiTexture* tex, int read, int plane, const EwiiVertex* v, u32 quads) {
	if (state.empty || !v || quads == 0 || quads > DRAW_MAX_QUADS) return;
	if (read < READ_RGBA || read > READ_CHANNEL || plane < 0 || plane > 3) return;
	set_tev(tex, read, plane);
	if (tex) {
		if (state.dirty) {
			GX_InvalidateTexAll();
			state.dirty = 0;
		}
		if (tex != state.tex) {
			GX_LoadTexObj((GXTexObj*)&tex->obj, GX_TEXMAP0);
			state.tex = tex;
		}
	}
	GX_Begin(GX_QUADS, GX_VTXFMT0, quads * 4);
	for (u32 i = 0; i < quads * 4; i++) {
		GX_Position2f32(v[i].x, v[i].y);
		GX_Color1u32(v[i].color);
		GX_TexCoord2f32(v[i].u, v[i].v);
	}
	GX_End();
}

#if XFBS == 2
void ewii_frame_end(void) {
	GX_CopyDisp(xfb[fb], GX_FALSE);
	GX_DrawDone();
}

void ewii_present(void) {
	VIDEO_SetNextFramebuffer(xfb[fb]);
	VIDEO_Flush();
	VIDEO_WaitVSync();
	fb ^= 1;
}
#else
void ewii_frame_end(void) {
	GX_DrawDone();
}

void ewii_present(void) {
	VIDEO_WaitVSync();
	GX_CopyDisp(xfb[0], GX_FALSE);
	GX_DrawDone();
}
#endif

#ifdef HW_RVL
static float stick_axis(u8 pos, u8 min, u8 center, u8 max) {
	float range = pos >= center ? (float)(max - center) : (float)(center - min);
	if (range <= 0.0f) return 0.0f;
	float v = ((float)pos - (float)center) / range;
	return v < -1.0f ? -1.0f : v > 1.0f ? 1.0f : v;
}

static void stick(const joystick_t* js, float* out) {
	out[0] = stick_axis(js->pos.x, js->min.x, js->center.x, js->max.x);
	out[1] = stick_axis(js->pos.y, js->min.y, js->center.y, js->max.y);
}
#endif

static float gamecube_axis(s8 v, float range) {
	float x = (float)v / range;
	return x < -1.0f ? -1.0f : x > 1.0f ? 1.0f : x;
}

void ewii_pads(EwiiPad out[8]) {
	if (!out) return;
	memset(out, 0, 8 * sizeof *out);
#ifdef HW_RVL
	WPAD_ScanPads();
	for (int chan = 0; chan < 4; chan++) {
		u32 type;
		if (WPAD_Probe(chan, &type) != WPAD_ERR_NONE) continue;
		WPADData* data = WPAD_Data(chan);
		EwiiPad* pad = &out[chan];
		pad->kind = PAD_WII_REMOTE;
		pad->buttons = data->btns_h;
		pad->expansion = data->exp.type;
		if (data->exp.type == WPAD_EXP_NUNCHUK) {
			stick(&data->exp.nunchuk.js, pad->sticks);
		} else if (data->exp.type == WPAD_EXP_CLASSIC) {
			stick(&data->exp.classic.ljs, pad->sticks);
			stick(&data->exp.classic.rjs, pad->sticks + 2);
			pad->triggers[0] = data->exp.classic.l_shoulder;
			pad->triggers[1] = data->exp.classic.r_shoulder;
		}
		pad->ir_valid = data->ir.valid != 0;
		pad->ir[0] = data->ir.x;
		pad->ir[1] = data->ir.y;
	}
#endif
	u32 connected = PAD_ScanPads();
	for (int chan = 0; chan < 4; chan++) {
		if (!(connected & (1u << chan))) continue;
		EwiiPad* pad = &out[4 + chan];
		pad->kind = PAD_GAMECUBE;
		pad->buttons = PAD_ButtonsHeld(chan);
		pad->sticks[0] = gamecube_axis(PAD_StickX(chan), 100.0f);
		pad->sticks[1] = gamecube_axis(PAD_StickY(chan), 100.0f);
		pad->sticks[2] = gamecube_axis(PAD_SubStickX(chan), 90.0f);
		pad->sticks[3] = gamecube_axis(PAD_SubStickY(chan), 90.0f);
		pad->triggers[0] = PAD_TriggerL(chan) >= 200 ? 1.0f : PAD_TriggerL(chan) / 200.0f;
		pad->triggers[1] = PAD_TriggerR(chan) >= 200 ? 1.0f : PAD_TriggerR(chan) / 200.0f;
	}
}

#define AUDIO_BUFFERS 4
static s16* audio_ring;
static u8* audio_silence;
static u32 audio_bytes;
static volatile u32 audio_queued, audio_played, audio_starved;
static volatile int audio_stopping;
static lwpq_t audio_queue;
static AESNDPB* audio_voice;

static void audio_callback(AESNDPB* pb, u32 state) {
	if (state != VOICE_STATE_STREAM) return;
	if (audio_played != audio_queued) {
		AESND_SetVoiceBuffer(pb, (u8*)audio_ring + (audio_played % AUDIO_BUFFERS) * audio_bytes, audio_bytes);
		audio_played++;
	} else {
		AESND_SetVoiceBuffer(pb, audio_silence, audio_bytes);
		audio_starved++;
	}
	LWP_ThreadSignal(audio_queue);
}

#define AUDIO_MAX_FRAMES 8192

int ewii_audio_open(u32 rate, u32 frames) {
	if (audio_ring || rate == 0 || frames == 0 || frames > AUDIO_MAX_FRAMES || frames % 8 != 0) return 4;
	audio_bytes = frames * 4;
	audio_ring = memalign(32, AUDIO_BUFFERS * audio_bytes);
	audio_silence = memalign(32, audio_bytes);
	int step = 0;
	if (!audio_ring || !audio_silence) {
		step = 1;
	} else {
		memset(audio_silence, 0, audio_bytes);
		DCFlushRange(audio_silence, audio_bytes);
		if (LWP_InitQueue(&audio_queue) < 0) {
			step = 2;
		} else {
			AESND_Init();
			audio_voice = AESND_AllocateVoice(audio_callback);
			if (!audio_voice) {
				LWP_CloseQueue(audio_queue);
				step = 3;
			}
		}
	}
	if (step) {
		free(audio_ring);
		free(audio_silence);
		audio_ring = NULL;
		audio_silence = NULL;
		return step;
	}
	AESND_SetVoiceFormat(audio_voice, VOICE_STEREO16);
	AESND_SetVoiceFrequency(audio_voice, (f32)rate);
	AESND_SetVoiceVolume(audio_voice, 255, 255);
	AESND_SetVoiceStream(audio_voice, true);
	AESND_SetVoiceBuffer(audio_voice, audio_silence, audio_bytes);
	AESND_Pause(false);
	return 0;
}

s16* ewii_audio_next(void) {
	if (!audio_voice) return NULL;
	u32 level;
	_CPU_ISR_Disable(level);
	while (!audio_stopping && audio_queued - audio_played >= AUDIO_BUFFERS - 1) LWP_ThreadSleep(audio_queue);
	_CPU_ISR_Restore(level);
	if (audio_stopping) return NULL;
	return (s16*)((u8*)audio_ring + (audio_queued % AUDIO_BUFFERS) * audio_bytes);
}

void ewii_audio_queue(void) {
	if (!audio_voice) return;
	DCFlushRange((u8*)audio_ring + (audio_queued % AUDIO_BUFFERS) * audio_bytes, audio_bytes);
	audio_queued++;
	if (audio_queued == 1) AESND_SetVoiceStop(audio_voice, false);
}

u32 ewii_audio_starved(void) {
	return audio_starved;
}

void ewii_audio_stop(void) {
	audio_stopping = 1;
	LWP_ThreadSignal(audio_queue);
}

static void audio_shutdown(void) {
	if (!audio_voice) return;
	audio_stopping = 1;
	LWP_ThreadSignal(audio_queue);
	AESND_SetVoiceStop(audio_voice, true);
	AESND_FreeVoice(audio_voice);
	AESND_Pause(true);
	audio_voice = NULL;
}

void ewii_audio_close(void) {
	if (!audio_voice) return;
	audio_shutdown();
	LWP_CloseQueue(audio_queue);
	free(audio_ring);
	free(audio_silence);
	audio_ring = NULL;
	audio_silence = NULL;
}

void ewii_audio_thread_priority(void) {
	LWP_SetThreadPriority(LWP_GetSelf(), 100);
}

void ewii_memory(EwiiMemory* out) {
	if (!out) return;
	struct mallinfo mi = mallinfo();
	u32 gap = 0;
#ifdef HW_RVL
	gap = mem2_heap_gap();
#endif
	out->heap_used = (u32)mi.uordblks > gap ? (u32)mi.uordblks - gap : 0;
	out->heap_reserved = (u32)mi.arena > gap ? (u32)mi.arena - gap : 0;
	out->mem1_free = (u32)SYS_GetArena1Hi() - (u32)SYS_GetArena1Lo();
#ifdef HW_RVL
	out->mem2_free = (u32)SYS_GetArena2Hi() - (u32)SYS_GetArena2Lo();
#else
	out->mem2_free = 0;
#endif
	out->stack_size = MAIN_STACK_SIZE;
	out->runtime_size = runtime_placed;
}

#define STACK_PAINT 0xa5
void ewii_stack_paint(void) {
	uintptr_t here = (uintptr_t)__builtin_frame_address(0), base = (uintptr_t)main_stack;
	if (here > base + 8192 && here <= base + MAIN_STACK_SIZE) memset(main_stack, STACK_PAINT, here - 4096 - base);
}

u32 ewii_stack_used(void) {
	u8* p = main_stack;
	while (p < main_stack + MAIN_STACK_SIZE && *p == STACK_PAINT) p++;
	return main_stack + MAIN_STACK_SIZE - p;
}

void* _nativeaot_memory_reserve(size_t size, size_t alignment) {
	if (size == 0 || alignment == 0 || (alignment & (alignment - 1)) != 0) return NULL;
	u32 level;
	_CPU_ISR_Disable(level);
#ifdef HW_RVL
	uintptr_t lo = (uintptr_t)SYS_GetArena2Lo(), hi = (uintptr_t)SYS_GetArena2Hi();
#else
	uintptr_t lo = (uintptr_t)SYS_GetArena1Lo(), hi = (uintptr_t)SYS_GetArena1Hi();
#endif
	uintptr_t base = 0;
	if (hi >= lo && hi - lo >= size) {
		base = (hi - size) & ~(uintptr_t)(alignment - 1);
		if (base < lo) base = 0;
	}
	if (base) {
#ifdef HW_RVL
		SYS_SetArena2Hi((void*)base);
#else
		SYS_SetArena1Hi((void*)base);
#endif
		runtime_placed = size;
	}
	_CPU_ISR_Restore(level);
	return (void*)base;
}
