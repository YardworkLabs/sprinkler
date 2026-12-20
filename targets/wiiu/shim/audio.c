#include <coreinit/cache.h>
#include <coreinit/memorymap.h>
#include <coreinit/thread.h>
#include <malloc.h>
#include <sndcore2/core.h>
#include <sndcore2/voice.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>

#define RING 4096
#define RING_BYTES (RING * sizeof(int16_t))
#define DEVICE_CHANNELS 6

static AXVoice* voices[2];
static int16_t* rings;
static uint32_t position;
static int32_t game_priority;

static bool dsp_reachable(const void* p, size_t size) {
	uint32_t start = OSEffectiveToPhysical((uint32_t)p) & 0x1fffffff;
	return ((start + size) & 0xe0000000) == 0;
}

static int16_t* alloc_rings(void) {
	void* rejected[8];
	int count = 0;
	int16_t* found = NULL;
	while (count < 8) {
		void* p = memalign(64, 2 * RING_BYTES);
		if (!p) break;
		if (dsp_reachable(p, 2 * RING_BYTES)) {
			found = p;
			break;
		}
		rejected[count++] = p;
	}
	while (count--) free(rejected[count]);
	return found;
}

static void frame(void) {
	AXVoiceOffsets offsets;
	AXGetVoiceOffsets(voices[0], &offsets);
	__atomic_store_n(&position, offsets.currentOffset, __ATOMIC_RELEASE);
}

static void free_voices(void) {
	for (int i = 0; i < 2; i++) {
		if (voices[i]) AXFreeVoice(voices[i]);
		voices[i] = NULL;
	}
}

bool ewiiu_audio_open(void) {
	game_priority = OSGetThreadPriority(OSGetCurrentThread());
	AXInitParams params = {.renderer = AX_INIT_RENDERER_48KHZ, .pipeline = AX_INIT_PIPELINE_SINGLE};
	AXInitWithParams(&params);
	rings = alloc_rings();
	if (!rings) {
		AXQuit();
		return false;
	}
	memset(rings, 0, 2 * RING_BYTES);
	DCStoreRange(rings, 2 * RING_BYTES);
	for (int i = 0; i < 2; i++) {
		voices[i] = AXAcquireVoice(31, NULL, NULL);
		if (!voices[i]) {
			free_voices();
			free(rings);
			AXQuit();
			return false;
		}
	}
	AXVoiceBegin(voices[0]);
	AXVoiceBegin(voices[1]);
	for (int i = 0; i < 2; i++) {
		AXVoice* v = voices[i];
		AXSetVoiceType(v, 0);
		AXVoiceVeData volume = {.volume = 0x8000};
		AXSetVoiceVe(v, &volume);
		AXVoiceDeviceMixData mix[DEVICE_CHANNELS];
		memset(mix, 0, sizeof mix);
		mix[i].bus[0].volume = 0x8000;
		AXSetVoiceDeviceMix(v, AX_DEVICE_TYPE_TV, 0, mix);
		AXSetVoiceDeviceMix(v, AX_DEVICE_TYPE_DRC, 0, mix);
		AXSetVoiceSrcRatio(v, 1.0f);
		AXSetVoiceSrcType(v, AX_VOICE_SRC_TYPE_LINEAR);
		AXVoiceOffsets offsets = {
			.dataType = AX_VOICE_FORMAT_LPCM16,
			.loopingEnabled = AX_VOICE_LOOP_ENABLED,
			.loopOffset = 0,
			.endOffset = RING - 1,
			.currentOffset = 0,
			.data = rings + i * RING,
		};
		AXSetVoiceOffsets(v, &offsets);
		AXSetVoiceState(v, AX_VOICE_STATE_PLAYING);
	}
	AXVoiceEnd(voices[1]);
	AXVoiceEnd(voices[0]);
	AXRegisterAppFrameCallback(frame);
	return true;
}

uint32_t ewiiu_audio_position(void) {
	return __atomic_load_n(&position, __ATOMIC_ACQUIRE);
}

void ewiiu_audio_write(uint32_t at, const int16_t* left, const int16_t* right, uint32_t frames) {
	const int16_t* sides[2] = {left, right};
	for (int i = 0; i < 2; i++) {
		int16_t* ring = rings + i * RING;
		uint32_t start = at % RING;
		uint32_t first = frames < RING - start ? frames : RING - start;
		memcpy(ring + start, sides[i], first * sizeof(int16_t));
		DCStoreRange(ring + start, first * sizeof(int16_t));
		if (first < frames) {
			memcpy(ring, sides[i] + first, (frames - first) * sizeof(int16_t));
			DCStoreRange(ring, (frames - first) * sizeof(int16_t));
		}
	}
}

void ewiiu_audio_close(void) {
	AXDeregisterAppFrameCallback(frame);
	free_voices();
	AXQuit();
	free(rings);
	rings = NULL;
}

void ewiiu_audio_thread_priority(void) {
	OSSetThreadPriority(OSGetCurrentThread(), game_priority > 2 ? game_priority - 2 : 0);
}
