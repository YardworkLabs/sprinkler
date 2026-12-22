#include <stddef.h>
#include <stdint.h>

typedef uint32_t __attribute__((may_alias)) word;

static inline uint32_t texel(const uint8_t* rgba, const uint16_t channels[3][256]) {
	return channels[0][rgba[0]] | channels[1][rgba[1]] | channels[2][rgba[2]];
}

static inline uint32_t pair(const uint8_t* rgba, const uint16_t channels[3][256]) {
	return texel(rgba, channels) | texel(rgba + 4, channels) << 16;
}

void e3ds_tile_opaque(const uint8_t* rgba, size_t width, size_t rows, const uint16_t channels[3][256], word* out) {
	for (size_t y = 0; y < rows; y++) {
		word* row = out + y / 8 * width * 4 + ((y & 1) | (y & 2) << 1 | (y & 4) << 2);
		for (size_t x = 0; x < width; x += 8, rgba += 32, row += 32) {
			row[0] = pair(rgba, channels);
			row[2] = pair(rgba + 8, channels);
			row[8] = pair(rgba + 16, channels);
			row[10] = pair(rgba + 24, channels);
		}
	}
}
