/* emit-c must also expose lstat under strict C11 without launcher flags. */
#if defined(__linux__) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include "fs_mutation.h"
#include "c_fs_is_file.c"

bool KuBootstrapFsIsFile(const KuProjectionString *path) {
    return ku_fs_is_file(*path);
}
