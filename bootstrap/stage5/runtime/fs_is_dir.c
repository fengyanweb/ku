#if defined(__linux__) && !defined(_POSIX_C_SOURCE)
#define _POSIX_C_SOURCE 200809L
#endif
#include "fs_mutation.h"
#include "c_fs_kind.c"

bool KuBootstrapFsIsDir(const KuProjectionString *path) {
    /* The shared source also exposes an error constructor for mutators. */
    (void)ku_fs_op_error;
    return ku_fs_is_dir(*path);
}
