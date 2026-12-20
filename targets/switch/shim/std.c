// What Rust std needs from libnx 4.12.0 that it leaves out or gets wrong. Linked whole into every NRO
// with -Wl,--wrap=pthread_attr_setstacksize (build.rs, tools/switch/build-std-nro.sh).
#include <errno.h>
#include <pthread.h>
#include <pwd.h>
#include <stdlib.h>
#include <sys/types.h>
#include <unistd.h>
#include <switch.h>

// libnx runs the destructors of its 12 TLS slots once, in slot order, as a thread exits. std runs
// thread_local destructors from a key destructor and they read thread_locals, which emulated TLS keeps
// under libgcc's key; if that key's slot comes first, the storage is freed before they run. So take
// every free slot, give libgcc's key the last one, and free the rest.
struct emutls_object {
    size_t size, align;
    uintptr_t index;
    void *templ;
};

void *__emutls_get_address(struct emutls_object *obj);

__attribute__((constructor(101))) static void emutls_takes_last_slot(void)
{
    static struct emutls_object probe = { 1, 1, 0, NULL };
    pthread_key_t keys[16];
    int taken = 0;
    while (taken < 16 && pthread_key_create(&keys[taken], NULL) == 0)
        taken++;
    if (taken)
        pthread_key_delete(keys[--taken]);
    __emutls_get_address(&probe);
    while (taken)
        pthread_key_delete(keys[--taken]);
}

// libnx only takes stacks of whole pages and fails in pthread_create. std rounds the size up when
// pthread_attr_setstacksize says EINVAL.
int __real_pthread_attr_setstacksize(pthread_attr_t *attr, size_t size);

int __wrap_pthread_attr_setstacksize(pthread_attr_t *attr, size_t size)
{
    return size & 0xfff ? EINVAL : __real_pthread_attr_setstacksize(attr, size);
}

// libnx's pthread_t, from source/runtime/newlib.c.
struct __pthread_t {
    Thread thr;
    void *rc;
};

#define THRD_MAIN_HANDLE ((struct __pthread_t *)~(uintptr_t)0)

void __libnx_free(void *p);

// A detached thread cannot free its own stack, so pthread_detach (std calls it when a JoinHandle is
// dropped) parks a running thread here, and every later detach frees the parked threads that have ended.
struct detached {
    struct __pthread_t *thread;
    struct detached *next;
};

static Mutex detached_lock;
static struct detached *detached;

static bool reap(struct __pthread_t *thread)
{
    if (R_FAILED(svcWaitSynchronizationSingle(thread->thr.handle, 0)))
        return false;
    threadClose(&thread->thr);
    __libnx_free(thread);
    return true;
}

int __syscall_thread_detach(struct __pthread_t *thread)
{
    if (thread == THRD_MAIN_HANDLE)
        return EINVAL;
    struct detached *node = malloc(sizeof *node);
    int rc = 0;
    mutexLock(&detached_lock);
    for (struct detached **link = &detached; *link;) {
        struct detached *parked = *link;
        if (reap(parked->thread)) {
            *link = parked->next;
            free(parked);
        } else {
            link = &parked->next;
        }
    }
    if (!reap(thread)) {
        if (node) {
            node->thread = thread;
            node->next = detached;
            detached = node;
            node = NULL;
        } else {
            rc = ENOMEM;
        }
    }
    mutexUnlock(&detached_lock);
    free(node);
    return rc;
}

ssize_t getrandom(void *buf, size_t len, unsigned int flags)
{
    (void)flags;
    randomGet(buf, len);
    return len;
}

long sysconf(int name)
{
    u64 cores = 0;
    switch (name) {
    case _SC_PAGESIZE:
        return 0x1000;
    case _SC_NPROCESSORS_CONF:
    case _SC_NPROCESSORS_ONLN:
        if (R_FAILED(svcGetInfo(&cores, InfoType_CoreMask, CUR_PROCESS_HANDLE, 0)))
            return 1;
        return __builtin_popcountll(cores);
    }
    errno = EINVAL;
    return -1;
}

// Horizon has no dynamic loader. wgpu-hal asks for optional libraries (RenderDoc) through libloading,
// which then reports them missing.
void *dlopen(const char *file, int mode)
{
    (void)file;
    (void)mode;
    return NULL;
}

void *dlsym(void *handle, const char *name)
{
    (void)handle;
    (void)name;
    return NULL;
}

int dlclose(void *handle)
{
    (void)handle;
    return 0;
}

char *dlerror(void)
{
    return "no dynamic loader on Horizon";
}

int dladdr(const void *addr, void *info)
{
    (void)addr;
    (void)info;
    return 0;
}

// newlib has no positioned read. The lock keeps two preads on one descriptor from moving each other's
// offset; std's read_at is the only caller.
static Mutex pread_lock;

ssize_t pread(int fd, void *buf, size_t len, off_t offset)
{
    ssize_t n = -1;
    mutexLock(&pread_lock);
    off_t at = lseek(fd, 0, SEEK_CUR);
    if (at >= 0 && lseek(fd, offset, SEEK_SET) >= 0) {
        n = read(fd, buf, len);
        int e = errno;
        lseek(fd, at, SEEK_SET);
        errno = e;
    }
    mutexUnlock(&pread_lock);
    return n;
}

// There are no user accounts behind the process: home and cache lookups find no entry and fall back.
uid_t getuid(void)
{
    return 0;
}

int getpwuid_r(uid_t uid, struct passwd *pwd, char *buf, size_t len, struct passwd **result)
{
    (void)uid;
    (void)pwd;
    (void)buf;
    (void)len;
    *result = NULL;
    return ENOENT;
}
