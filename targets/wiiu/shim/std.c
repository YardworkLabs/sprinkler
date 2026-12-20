#include <coreinit/condition.h>
#include <coreinit/core.h>
#include <coreinit/mutex.h>
#include <coreinit/spinlock.h>
#include <coreinit/thread.h>
#include <coreinit/time.h>
#include <errno.h>
#include <pwd.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <sys/iosupport.h>
#include <sys/lock.h>
#include <unistd.h>

static OSSpinLock lock;

#define RMW(name, expr)                                                     \
	uint64_t __atomic_##name##_8(volatile void* p, uint64_t v, int order) { \
		(void)order;                                                        \
		OSUninterruptibleSpinLock_Acquire(&lock);                           \
		uint64_t old = *(volatile uint64_t*)p;                              \
		*(volatile uint64_t*)p = (expr);                                    \
		OSUninterruptibleSpinLock_Release(&lock);                           \
		return old;                                                         \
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
	OSUninterruptibleSpinLock_Acquire(&lock);
	uint64_t v = *(const volatile uint64_t*)p;
	OSUninterruptibleSpinLock_Release(&lock);
	return v;
}

void __atomic_store_8(volatile void* p, uint64_t v, int order) {
	(void)order;
	OSUninterruptibleSpinLock_Acquire(&lock);
	*(volatile uint64_t*)p = v;
	OSUninterruptibleSpinLock_Release(&lock);
}

bool __atomic_compare_exchange_8(volatile void* p, void* expected, uint64_t desired, bool weak, int success, int failure) {
	(void)weak, (void)success, (void)failure;
	OSUninterruptibleSpinLock_Acquire(&lock);
	uint64_t old = *(volatile uint64_t*)p;
	bool ok = old == *(uint64_t*)expected;
	if (ok)
		*(volatile uint64_t*)p = desired;
	else
		*(uint64_t*)expected = old;
	OSUninterruptibleSpinLock_Release(&lock);
	return ok;
}

long sysconf(int name) {
	if (name == _SC_PAGESIZE) return 4096;
	if (name == _SC_NPROCESSORS_ONLN || name == _SC_NPROCESSORS_CONF) return OSGetCoreCount();
	errno = EINVAL;
	return -1;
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
	*result = NULL;
	return 0;
}

ssize_t getrandom(void* buf, size_t len, unsigned int flags) {
	(void)flags;
	static uint32_t calls;
	uint64_t s = (uint64_t)OSGetTime() ^ ((uint64_t)__atomic_fetch_add(&calls, 1, __ATOMIC_RELAXED) << 32);
	for (size_t i = 0; i < len; i++) {
		uint64_t z = (s += 0x9E3779B97F4A7C15ull);
		z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
		z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
		((uint8_t*)buf)[i] = (uint8_t)((z ^ (z >> 31)) >> 56);
	}
	return (ssize_t)len;
}

typedef struct {
	OSCondition cond;
	uint32_t signals;
} Cond;

#define UNTIMED_NS (1ull << 50)
#define POLL_TICKS OSMillisecondsToTicks(1)

#define MUTEX_POOL 128

static OSMutex mutex_pool[MUTEX_POOL];
static uint32_t mutex_pool_used;

static bool in_mutex_pool(const void* m) {
	return (const OSMutex*)m >= mutex_pool && (const OSMutex*)m < mutex_pool + MUTEX_POOL;
}

static OSMutex* mutex_of(_LOCK_T* slot) {
	OSMutex* m = (OSMutex*)__atomic_load_n(slot, __ATOMIC_ACQUIRE);
	if (m) return m;
	uint32_t index = __atomic_fetch_add(&mutex_pool_used, 1, __ATOMIC_RELAXED);
	OSMutex* fresh = index < MUTEX_POOL ? &mutex_pool[index] : malloc(sizeof *fresh);
	if (!fresh) abort();
	OSInitMutex(fresh);
	_LOCK_T expected = 0;
	if (__atomic_compare_exchange_n(slot, &expected, (_LOCK_T)fresh, false, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE))
		return fresh;
	if (!in_mutex_pool(fresh)) free(fresh);
	return (OSMutex*)expected;
}

static Cond* cond_of(_COND_T* slot) {
	Cond* c = (Cond*)__atomic_load_n(slot, __ATOMIC_ACQUIRE);
	if (c) return c;
	Cond* fresh = malloc(sizeof *fresh);
	if (!fresh) abort();
	OSInitCond(&fresh->cond);
	fresh->signals = 0;
	_COND_T expected = 0;
	if (__atomic_compare_exchange_n(slot, &expected, (_COND_T)fresh, false, __ATOMIC_ACQ_REL, __ATOMIC_ACQUIRE))
		return fresh;
	free(fresh);
	return (Cond*)expected;
}

static bool owned_by_me(OSMutex* m) {
	return __atomic_load_n(&m->owner, __ATOMIC_RELAXED) == OSGetCurrentThread();
}

void __wrap___syscall_lock_acquire(_LOCK_T* slot) {
	OSMutex* m = mutex_of(slot);
	if (owned_by_me(m)) abort();
	OSLockMutex(m);
}

int __wrap___syscall_lock_try_acquire(_LOCK_T* slot) {
	OSMutex* m = mutex_of(slot);
	return owned_by_me(m) || !OSTryLockMutex(m);
}

void __wrap___syscall_lock_release(_LOCK_T* slot) {
	OSUnlockMutex(mutex_of(slot));
}

void __wrap___syscall_lock_close(_LOCK_T* slot) {
	if (!in_mutex_pool((void*)*slot)) free((void*)*slot);
	*slot = 0;
}

void __wrap___syscall_lock_acquire_recursive(_LOCK_RECURSIVE_T* l) {
	OSLockMutex(mutex_of(&l->lock));
}

int __wrap___syscall_lock_try_acquire_recursive(_LOCK_RECURSIVE_T* l) {
	return !OSTryLockMutex(mutex_of(&l->lock));
}

void __wrap___syscall_lock_release_recursive(_LOCK_RECURSIVE_T* l) {
	OSUnlockMutex(mutex_of(&l->lock));
}

void __wrap___syscall_lock_close_recursive(_LOCK_RECURSIVE_T* l) {
	__wrap___syscall_lock_close(&l->lock);
}

int __wrap___syscall_cond_signal(_COND_T* slot) {
	Cond* c = cond_of(slot);
	__atomic_fetch_add(&c->signals, 1, __ATOMIC_RELEASE);
	OSSignalCond(&c->cond);
	return 0;
}

int __wrap___syscall_cond_broadcast(_COND_T* slot) {
	return __wrap___syscall_cond_signal(slot);
}

static int cond_wait(Cond* c, OSMutex* m, uint64_t timeout_ns) {
	if (timeout_ns >= UNTIMED_NS) {
		OSWaitCond(&c->cond, m);
		return 0;
	}
	uint32_t seen = __atomic_load_n(&c->signals, __ATOMIC_ACQUIRE);
	int32_t depth = m->count;
	for (int32_t i = 0; i < depth; i++) OSUnlockMutex(m);
	OSTime end = OSGetSystemTime() + (OSTime)OSNanosecondsToTicks(timeout_ns);
	int result = 0;
	while (__atomic_load_n(&c->signals, __ATOMIC_ACQUIRE) == seen) {
		OSTime left = end - OSGetSystemTime();
		if (left <= 0) {
			result = ETIMEDOUT;
			break;
		}
		OSSleepTicks(left < (OSTime)POLL_TICKS ? left : (OSTime)POLL_TICKS);
	}
	for (int32_t i = 0; i < depth; i++) OSLockMutex(m);
	return result;
}

int __wrap___syscall_cond_wait(_COND_T* slot, _LOCK_T* l, uint64_t timeout_ns) {
	return cond_wait(cond_of(slot), mutex_of(l), timeout_ns);
}

int __wrap___syscall_cond_wait_recursive(_COND_T* slot, _LOCK_RECURSIVE_T* l, uint64_t timeout_ns) {
	return cond_wait(cond_of(slot), mutex_of(&l->lock), timeout_ns);
}

void __wrap___syscall_cond_close(_COND_T* slot) {
	free((void*)*slot);
	*slot = 0;
}

#define TLS_KEYS 64
#define TLS_SLOT OS_THREAD_SPECIFIC_13
#define TLS_DESTRUCTOR_PASSES 4

typedef void (*Destructor)(void*);

static bool tls_used[TLS_KEYS];
static Destructor tls_destructors[TLS_KEYS];

int __syscall_tls_create(uint32_t* key, void (*destructor)(void*)) {
	OSUninterruptibleSpinLock_Acquire(&lock);
	for (uint32_t i = 0; i < TLS_KEYS; i++) {
		if (!tls_used[i]) {
			tls_used[i] = true;
			tls_destructors[i] = destructor;
			OSUninterruptibleSpinLock_Release(&lock);
			*key = i;
			return 0;
		}
	}
	OSUninterruptibleSpinLock_Release(&lock);
	return EAGAIN;
}

int __syscall_tls_set(uint32_t key, const void* value) {
	if (key >= TLS_KEYS) return EINVAL;
	const void** values = OSGetThreadSpecific(TLS_SLOT);
	if (!values) {
		if (!value) return 0;
		values = calloc(TLS_KEYS, sizeof *values);
		if (!values) return ENOMEM;
		OSSetThreadSpecific(TLS_SLOT, values);
	}
	values[key] = value;
	return 0;
}

void* __syscall_tls_get(uint32_t key) {
	const void** values = OSGetThreadSpecific(TLS_SLOT);
	return key < TLS_KEYS && values ? (void*)values[key] : NULL;
}

int __syscall_tls_delete(uint32_t key) {
	if (key >= TLS_KEYS) return EINVAL;
	OSUninterruptibleSpinLock_Acquire(&lock);
	tls_used[key] = false;
	tls_destructors[key] = NULL;
	OSUninterruptibleSpinLock_Release(&lock);
	return 0;
}

int __real___syscall_thread_create(struct __pthread_t** thread, void* (*func)(void*), void* arg, void* stack_addr, size_t stack_size);

typedef struct {
	void* (*func)(void*);
	void* arg;
} ThreadStart;

static Destructor tls_destructor(int key) {
	OSUninterruptibleSpinLock_Acquire(&lock);
	Destructor d = tls_destructors[key];
	OSUninterruptibleSpinLock_Release(&lock);
	return d;
}

void* ewiiu_run_with_tls(void* (*func)(void*), void* arg) {
	const void* values[TLS_KEYS] = {0};
	OSSetThreadSpecific(TLS_SLOT, values);
	void* result = func(arg);
	for (int pass = 0; pass < TLS_DESTRUCTOR_PASSES; pass++) {
		bool ran = false;
		for (int k = 0; k < TLS_KEYS; k++) {
			void* v = (void*)values[k];
			if (!v) continue;
			Destructor d = tls_destructor(k);
			if (d) {
				values[k] = NULL;
				d(v);
				ran = true;
			}
		}
		if (!ran) break;
	}
	OSSetThreadSpecific(TLS_SLOT, NULL);
	return result;
}

static void* thread_entry(void* p) {
	ThreadStart start = *(ThreadStart*)p;
	free(p);
	return ewiiu_run_with_tls(start.func, start.arg);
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
