#include <stddef.h>
#include <stdint.h>
#include <string.h>

typedef uint16_t __attribute__((may_alias)) half;
typedef uint32_t __attribute__((may_alias)) word;

enum { WHOLE_COPY = 32 };

static const uint8_t* extend(const uint8_t* in, const uint8_t* in_end, size_t limit, size_t* length) {
	size_t n = *length;
	uint8_t more;
	do {
		if (in == in_end || n > limit) return NULL;
		more = *in++;
		n += more;
	} while (more == 255);
	*length = n;
	return in;
}

static inline void copy_bytes(uint8_t* restrict out, const uint8_t* restrict from, size_t n) {
	while (n--) *out++ = *from++;
}

static inline void repeat(uint8_t* out, size_t distance, size_t n) {
	const uint8_t* from = out - distance;
	if (n >= WHOLE_COPY && distance >= n) {
		memcpy(out, from, n);
		return;
	}
	uint8_t* end = out + n;
	if (distance % sizeof(word) == 0) {
		while ((uintptr_t)out % sizeof(word)) *out++ = *from++;
		for (; end - out >= (ptrdiff_t)sizeof(word); out += sizeof(word), from += sizeof(word)) *(word*)out = *(const word*)from;
	} else if (distance == 1) {
		memset(out, *from, n);
		return;
	} else if (distance % sizeof(half) == 0) {
		if ((uintptr_t)out % sizeof(half)) *out++ = *from++;
		for (; end - out >= (ptrdiff_t)sizeof(half); out += sizeof(half), from += sizeof(half)) *(half*)out = *(const half*)from;
	}
	while (out < end) *out++ = *from++;
}

int e3ds_lz4_decode(const uint8_t* in, size_t in_length, uint8_t* out, size_t out_length) {
	const uint8_t* in_end = in + in_length;
	const uint8_t* start = out;
	const uint8_t* end = out + out_length;
	for (;;) {
		if (in == in_end) return 0;
		unsigned token = *in++;
		size_t n = token >> 4;
		if (n == 15 && !(in = extend(in, in_end, out_length, &n))) return 0;
		if (n > (size_t)(in_end - in) || n > (size_t)(end - out)) return 0;
		if (n >= WHOLE_COPY) {
			memcpy(out, in, n);
		} else {
			copy_bytes(out, in, n);
		}
		in += n;
		out += n;
		if (in == in_end) return out == end;
		if (in_end - in < 2) return 0;
		size_t distance = in[0] | (size_t)in[1] << 8;
		in += 2;
		n = token & 15;
		if (n == 15 && !(in = extend(in, in_end, out_length, &n))) return 0;
		n += 4;
		if (distance == 0 || distance > (size_t)(out - start) || n > (size_t)(end - out)) return 0;
		repeat(out, distance, n);
		out += n;
	}
}
