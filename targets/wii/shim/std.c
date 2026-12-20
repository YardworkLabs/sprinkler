#include <errno.h>
#include <gccore.h>
#include <ogc/lwp.h>
#include <ogc/lwp_watchdog.h>
#include <pwd.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/iosupport.h>
#include <sys/lock.h>
#include <sys/stat.h>
#include <tuxedo/ppc/spr.h>
#include <tuxedo/thread.h>
#include <unistd.h>

static inline uint32_t irq_off(void) {
	uint32_t msr, off;
	__asm__ volatile("mfmsr %0\n\trlwinm %1,%0,0,17,15\n\tmtmsr %1\n\tisync" : "=r"(msr), "=r"(off)::"memory");
	return msr;
}

static inline void irq_restore(uint32_t msr) {
	__asm__ volatile("mtmsr %0\n\tisync" ::"r"(msr) : "memory");
}

#define RMW(name, expr)                                                         \
	uint64_t __atomic_##name##_8(volatile void* p, uint64_t v, int order) {     \
		(void)order;                                                            \
		uint32_t msr = irq_off();                                               \
		uint64_t old = *(volatile uint64_t*)p;                                  \
		*(volatile uint64_t*)p = (expr);                                        \
		irq_restore(msr);                                                       \
		return old;                                                             \
	}

RMW(exchange, v)
RMW(fetch_add, old + v)
RMW(fetch_sub, old - v)
RMW(fetch_and, old & v)
RMW(fetch_or, old | v)
RMW(fetch_xor, old ^ v)
RMW(fetch_nand, ~(old & v))

uint64_t __atomic_load_8(const volatile void* p, int order) {
	(void)order;
	uint32_t msr = irq_off();
	uint64_t v = *(const volatile uint64_t*)p;
	irq_restore(msr);
	return v;
}

void __atomic_store_8(volatile void* p, uint64_t v, int order) {
	(void)order;
	uint32_t msr = irq_off();
	*(volatile uint64_t*)p = v;
	irq_restore(msr);
}

bool __atomic_compare_exchange_8(volatile void* p, void* expected, uint64_t desired, int success, int failure) {
	(void)success, (void)failure;
	uint32_t msr = irq_off();
	uint64_t old = *(volatile uint64_t*)p;
	bool ok = old == *(uint64_t*)expected;
	if (ok)
		*(volatile uint64_t*)p = desired;
	else
		*(uint64_t*)expected = old;
	irq_restore(msr);
	return ok;
}

long sysconf(int name) {
	switch (name) {
	case _SC_NPROCESSORS_ONLN:
	case _SC_NPROCESSORS_CONF:
		return 1;
	case _SC_PAGESIZE:
		return 4096;
	default:
		errno = EINVAL;
		return -1;
	}
}

int chown(const char* path, uid_t owner, gid_t group) {
	(void)path, (void)owner, (void)group;
	errno = ENOSYS;
	return -1;
}

int lchown(const char* path, uid_t owner, gid_t group) {
	(void)path, (void)owner, (void)group;
	errno = ENOSYS;
	return -1;
}

int chroot(const char* path) {
	(void)path;
	errno = ENOSYS;
	return -1;
}

int mkfifo(const char* path, mode_t mode) {
	(void)path, (void)mode;
	errno = ENOSYS;
	return -1;
}

__LOCK_INIT(static, pread_lock)

ssize_t pread(int fd, void* buf, size_t count, off_t offset) {
	__libc_lock_acquire(&pread_lock);
	ssize_t n = -1;
	off_t at = lseek(fd, 0, SEEK_CUR);
	if (at >= 0 && lseek(fd, offset, SEEK_SET) >= 0) {
		n = read(fd, buf, count);
		int saved = errno;
		lseek(fd, at, SEEK_SET);
		errno = saved;
	}
	__libc_lock_release(&pread_lock);
	return n;
}

uid_t getuid(void) {
	return 0;
}

int getpwuid_r(uid_t uid, struct passwd* pwd, char* buf, size_t len, struct passwd** result) {
	(void)uid, (void)pwd, (void)buf, (void)len;
	if (!result) return EINVAL;
	*result = NULL;
	return 0;
}

#define GETRANDOM_MAX_CHUNK 256

ssize_t getrandom(void* buf, size_t len, unsigned int flags) {
	(void)flags;
	if (!buf && len) {
		errno = EFAULT;
		return -1;
	}
	if (len > GETRANDOM_MAX_CHUNK) len = GETRANDOM_MAX_CHUNK;
	static uint64_t s;
	uint32_t msr = irq_off();
	if (!s) s = gettime() | 1;
	for (size_t i = 0; i < len; i++) {
		s ^= s >> 12, s ^= s << 25, s ^= s >> 27;
		((uint8_t*)buf)[i] = (uint8_t)((s * 0x2545F4914F6CDD1Dull) >> 56);
	}
	irq_restore(msr);
	return (ssize_t)len;
}

#define TLS_KEYS 64
#define TLS_THREADS 32
#define TLS_DESTRUCTOR_PASSES 4

typedef void (*Destructor)(void*);

typedef struct {
	lwp_t thread;
	bool used;
	const void* values[TLS_KEYS];
} TlsSlot;

static bool tls_keys[TLS_KEYS];
static Destructor tls_destructors[TLS_KEYS];
static TlsSlot tls_slots[TLS_THREADS];

static TlsSlot* tls_slot(bool create) {
	lwp_t self = LWP_GetSelf();
	TlsSlot* free_slot = NULL;
	uint32_t msr = irq_off();
	for (int i = 0; i < TLS_THREADS; i++) {
		TlsSlot* s = &tls_slots[i];
		if (s->used && s->thread == self) {
			irq_restore(msr);
			return s;
		}
		if (!s->used && !free_slot) free_slot = s;
	}
	if (create && free_slot) {
		free_slot->used = true;
		free_slot->thread = self;
		for (int k = 0; k < TLS_KEYS; k++) free_slot->values[k] = NULL;
	}
	irq_restore(msr);
	return create ? free_slot : NULL;
}

static void tls_discard(TlsSlot* s) {
	uint32_t msr = irq_off();
	s->used = false;
	irq_restore(msr);
}

static void tls_release(void) {
	TlsSlot* s = tls_slot(false);
	if (!s) return;
	for (int pass = 0; pass < TLS_DESTRUCTOR_PASSES; pass++) {
		bool ran = false;
		for (int k = 0; k < TLS_KEYS; k++) {
			uint32_t msr = irq_off();
			void* value = (void*)s->values[k];
			Destructor d = tls_keys[k] ? tls_destructors[k] : NULL;
			if (value && d) s->values[k] = NULL;
			irq_restore(msr);
			if (value && d) {
				d(value);
				ran = true;
			}
		}
		if (!ran) break;
	}
	tls_discard(s);
}

int __syscall_tls_create(uint32_t* key, void (*destructor)(void*)) {
	if (!key) return EINVAL;
	uint32_t msr = irq_off();
	for (uint32_t i = 0; i < TLS_KEYS; i++) {
		if (!tls_keys[i]) {
			tls_keys[i] = true;
			tls_destructors[i] = destructor;
			irq_restore(msr);
			*key = i;
			return 0;
		}
	}
	irq_restore(msr);
	return EAGAIN;
}

int __syscall_tls_set(uint32_t key, const void* value) {
	if (key >= TLS_KEYS || !tls_keys[key]) return EINVAL;
	TlsSlot* s = tls_slot(value != NULL);
	if (s) s->values[key] = value;
	else if (value) return ENOMEM;
	return 0;
}

void* __syscall_tls_get(uint32_t key) {
	if (key >= TLS_KEYS || !tls_keys[key]) return NULL;
	TlsSlot* s = tls_slot(false);
	return s ? (void*)s->values[key] : NULL;
}

int __syscall_tls_delete(uint32_t key) {
	if (key >= TLS_KEYS) return EINVAL;
	uint32_t msr = irq_off();
	tls_keys[key] = false;
	tls_destructors[key] = NULL;
	for (int i = 0; i < TLS_THREADS; i++) tls_slots[i].values[key] = NULL;
	irq_restore(msr);
	return 0;
}

int __real___syscall_thread_create(struct __pthread_t** thread, void* (*func)(void*), void* arg, void* stack_addr, size_t stack_size);

typedef struct {
	void* (*func)(void*);
	void* arg;
} ThreadStart;

static void release_fpu_ownership_until_libogc_7d4b8b3(void) {
	PPCIrqState irq = PPCIrqLockByMsr();
	if (PPCMfspr(SPRG3) == (u32)KThreadGetSelf()) PPCMtspr(SPRG3, 0);
	PPCIrqUnlockByMsr(irq);
}

static void* thread_entry(void* p) {
	ThreadStart start = *(ThreadStart*)p;
	free(p);
	TlsSlot* stale = tls_slot(false);
	if (stale) tls_discard(stale);
	void* result = start.func(start.arg);
	tls_release();
	release_fpu_ownership_until_libogc_7d4b8b3();
	return result;
}

int __wrap___syscall_thread_create(struct __pthread_t** thread, void* (*func)(void*), void* arg, void* stack_addr, size_t stack_size) {
	ThreadStart* start = malloc(sizeof *start);
	if (!start) return ENOMEM;
	start->func = func;
	start->arg = arg;
	int r = __real___syscall_thread_create(thread, thread_entry, start, stack_addr, stack_size);
	if (r) free(start);
	return r;
}
