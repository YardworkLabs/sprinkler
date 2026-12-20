#include <pwd.h>
#include <stddef.h>

int getpwuid_r(uid_t uid, struct passwd* pwd, char* buf, size_t len, struct passwd** result) {
	(void)uid;
	(void)pwd;
	(void)buf;
	(void)len;
	*result = NULL;
	return 0;
}
