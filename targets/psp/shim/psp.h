#ifndef EMBERPSP_H
#define EMBERPSP_H

#include <stdint.h>

#ifdef EMBERPSP_RENDER3D
#define LIST_BYTES (256 * 1024)
#else
#define LIST_BYTES (128 * 1024)
#endif

typedef struct {
	void* data;
	uint16_t width, height;
	uint8_t format, linear;
} EpTexture;

#endif
