#include <3ds.h>

#include <errno.h>
#include <fcntl.h>
#include <pwd.h>
#include <stdarg.h>
#include <sys/iosupport.h>
#include <sys/types.h>
#include <unistd.h>

#define TLS_KEYS 64

struct tls_slot {
	const void* value;
	uint32_t generation;
};

static int tls_used[TLS_KEYS];
static uint32_t tls_generation[TLS_KEYS];
static _Thread_local struct tls_slot tls_slots[TLS_KEYS];

int __syscall_tls_create(uint32_t* key, void (*destructor)(void*)) {
	(void)destructor;
	for (uint32_t i = 0; i < TLS_KEYS; i++) {
		if (!__atomic_exchange_n(&tls_used[i], 1, __ATOMIC_ACQ_REL)) {
			__atomic_add_fetch(&tls_generation[i], 1, __ATOMIC_ACQ_REL);
			*key = i;
			return 0;
		}
	}
	return EAGAIN;
}

int __syscall_tls_set(uint32_t key, const void* value) {
	if (key >= TLS_KEYS || !__atomic_load_n(&tls_used[key], __ATOMIC_ACQUIRE)) return EINVAL;
	tls_slots[key].value = value;
	tls_slots[key].generation = __atomic_load_n(&tls_generation[key], __ATOMIC_ACQUIRE);
	return 0;
}

void* __syscall_tls_get(uint32_t key) {
	if (key >= TLS_KEYS) return NULL;
	struct tls_slot* slot = &tls_slots[key];
	if (slot->generation != __atomic_load_n(&tls_generation[key], __ATOMIC_ACQUIRE)) return NULL;
	return (void*)slot->value;
}

int __syscall_tls_delete(uint32_t key) {
	if (key >= TLS_KEYS) return EINVAL;
	tls_slots[key].value = NULL;
	__atomic_add_fetch(&tls_generation[key], 1, __ATOMIC_ACQ_REL);
	__atomic_store_n(&tls_used[key], 0, __ATOMIC_RELEASE);
	return 0;
}

ssize_t getrandom(void* buf, size_t len, unsigned int flags) {
	(void)flags;
	static LightLock lock;
	static bool ready;
	if (!__atomic_load_n(&ready, __ATOMIC_ACQUIRE)) {
		LightLock_Lock(&lock);
		if (!ready && R_SUCCEEDED(psInit())) __atomic_store_n(&ready, true, __ATOMIC_RELEASE);
		LightLock_Unlock(&lock);
	}
	if (!__atomic_load_n(&ready, __ATOMIC_ACQUIRE) || R_FAILED(PS_GenerateRandomBytes(buf, len))) {
		errno = ENOSYS;
		return -1;
	}
	return (ssize_t)len;
}

static LightLock pread_lock;

ssize_t pread(int fd, void* buf, size_t count, off_t offset) {
	LightLock_Lock(&pread_lock);
	ssize_t n = -1;
	off_t at = lseek(fd, 0, SEEK_CUR);
	if (at >= 0 && lseek(fd, offset, SEEK_SET) >= 0) {
		n = read(fd, buf, count);
		int saved = errno;
		lseek(fd, at, SEEK_SET);
		errno = saved;
	}
	LightLock_Unlock(&pread_lock);
	return n;
}

uid_t getuid(void) {
	return 0;
}

int getpwuid_r(uid_t uid, struct passwd* pwd, char* buf, size_t len, struct passwd** result) {
	(void)uid;
	(void)pwd;
	(void)buf;
	(void)len;
	*result = NULL;
	return 0;
}

#ifdef EMBER3DS_NET
int __real_fcntl(int fd, int cmd, ...);

int __wrap_fcntl(int fd, int cmd, ...) {
	if (cmd == F_DUPFD || cmd == F_DUPFD_CLOEXEC) return dup(fd);
	switch (cmd) {
	case F_SETFD:
	case F_SETFL:
	case F_SETOWN: {
		va_list ap;
		va_start(ap, cmd);
		int arg = va_arg(ap, int);
		va_end(ap);
		return __real_fcntl(fd, cmd, arg);
	}
	default:
		return __real_fcntl(fd, cmd);
	}
}
#endif
