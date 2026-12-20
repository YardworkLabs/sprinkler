#include <errno.h>
#include <pthread.h>
#include <pwd.h>
#include <stddef.h>
#include <sys/types.h>
#include <unistd.h>

static pthread_mutex_t pread_lock = PTHREAD_MUTEX_INITIALIZER;

ssize_t pread(int fd, void* buf, size_t count, off_t offset) {
	pthread_mutex_lock(&pread_lock);
	ssize_t n = -1;
	off_t at = lseek(fd, 0, SEEK_CUR);
	if (at >= 0 && lseek(fd, offset, SEEK_SET) >= 0) {
		n = read(fd, buf, count);
		int saved = errno;
		lseek(fd, at, SEEK_SET);
		errno = saved;
	}
	pthread_mutex_unlock(&pread_lock);
	return n;
}

int getpwuid_r(uid_t uid, struct passwd* pwd, char* buf, size_t len, struct passwd** result) {
	(void)uid;
	(void)pwd;
	(void)buf;
	(void)len;
	*result = NULL;
	return 0;
}
