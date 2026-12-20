#pragma once

#include <psp2/gxm.h>
#include <psp2/kernel/sysmem.h>

#include <stdint.h>

enum { FORMAT_RGBA8, FORMAT_A8, FORMAT_CHANNELS };

typedef struct {
	void* data;
	uint16_t width, height;
	uint8_t format, linear;
} EvTexture;

SceGxmContext* ev_gxm_context(void);
SceGxmShaderPatcher* ev_gxm_patcher(void);
void* ev_gpu_alloc(SceKernelMemBlockType type, unsigned size, SceGxmMemoryAttribFlags attribs);
void ev_quads_state(void);
