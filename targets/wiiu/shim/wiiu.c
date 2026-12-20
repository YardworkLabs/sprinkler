#include <coreinit/debug.h>
#include <coreinit/memdefaultheap.h>
#include <coreinit/memory.h>
#include <coreinit/title.h>
#include <coreinit/thread.h>
#include <coreinit/time.h>
#include <malloc.h>
#include <proc_ui/procui.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sysapp/launch.h>
#include <whb/proc.h>

void ewiiu_report(const char* text, size_t len) {
	OSConsoleWrite(text, len);
	OSConsoleWrite("\n", 1);
}

void ewiiu_fatal(const char* text) {
	OSFatal(text);
}

#define GAME_STACK_SIZE (1024 * 1024)

typedef struct {
	void (*body)(void*);
	void* context;
} GameStart;

void* ewiiu_run_with_tls(void* (*func)(void*), void* arg);

static void* game_body(void* p) {
	GameStart* start = p;
	start->body(start->context);
	return NULL;
}

static int game_entry(int argc, void* argv) {
	(void)argc;
	ewiiu_run_with_tls(game_body, argv);
	return 0;
}

bool ewiiu_run_game(void (*body)(void*), void* context) {
	OSThread* thread = memalign(16, sizeof *thread);
	uint8_t* stack = memalign(16, GAME_STACK_SIZE);
	GameStart start = {body, context};
	OSThread* self = OSGetCurrentThread();
	bool ok = thread && stack &&
	          OSCreateThread(thread, game_entry, 0, &start, stack + GAME_STACK_SIZE, GAME_STACK_SIZE, OSGetThreadPriority(self),
	                         OS_THREAD_ATTRIB_AFFINITY_CPU1);
	if (ok) {
		OSSetThreadName(thread, "ember game");
		OSResumeThread(thread);
		OSJoinThread(thread, NULL);
	}
	free(stack);
	free(thread);
	return ok;
}

void ewiiu_proc_init(void) {
	WHBProcInit();
}

bool ewiiu_proc_running(void) {
	return WHBProcIsRunning();
}

static bool from_launcher(void) {
	uint64_t id = OSGetTitleID();
	return id == 0x0005000013374842 || id == 0x000500101004A000 || id == 0x000500101004A100 ||
	       id == 0x000500101004A200;
}

void ewiiu_proc_leave(void) {
	if (from_launcher()) {
		ProcUIShutdown();
		return;
	}
	SYSLaunchMenu();
	while (WHBProcIsRunning()) OSSleepTicks(OSMillisecondsToTicks(16));
}

void ewiiu_proc_shutdown(void) {
	WHBProcShutdown();
}

typedef struct {
	uint32_t heap_used;
	uint32_t heap_reserved;
	uint32_t mem2_size;
} EwiiuMemory;

void ewiiu_memory(EwiiuMemory* out) {
	struct mallinfo mi = mallinfo();
	out->heap_used = mi.uordblks;
	out->heap_reserved = mi.arena;
	uint32_t addr;
	OSGetMemBound(OS_MEM2, &addr, &out->mem2_size);
}

void* twine_wasm2c_reserve(uint64_t bytes) {
	if (bytes > UINT32_MAX) return NULL;
	void* block = MEMAllocFromDefaultHeapEx((uint32_t)bytes, 64);
	if (block) memset(block, 0, (size_t)bytes);
	return block;
}
