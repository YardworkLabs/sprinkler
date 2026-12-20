#ifndef EWII_H
#define EWII_H

#include <gccore.h>

typedef struct {
	void* data;
	u32 size;
	GXTexObj obj;
} EwiiTexture;

#ifdef EWII_RENDER3D
void ewii_resume_2d(void);
void ewii_textures_sync(void);
#endif

#endif
