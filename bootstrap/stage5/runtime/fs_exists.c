#if defined(__linux__) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include "fs_mutation.h"
#include "c_fs_exists.c"

/* Existence follows the native path predicate, including a valid link. */
bool KuBootstrapFsExists(const KuProjectionString *path) {
    return ku_fs_exists(*path);
}
