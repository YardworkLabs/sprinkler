#pragma once

#include <gx2/texture.h>
#include <stdint.h>

typedef struct {
	GX2Texture texture;
	uint8_t format;
	uint8_t linear;
} EwiiuTexture;
